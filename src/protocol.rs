use crate::ipc;
use anyhow::{Context, Result, bail, ensure};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    num::NonZeroU16,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const MAX_MESSAGE: u64 = 2 * 1024 * 1024;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Serialize, Deserialize)]
pub struct Endpoint {
    pub address: PathBuf,
    pub token: [u8; 32],
}

#[derive(Serialize, Deserialize)]
struct Challenge {
    nonce: [u8; 32],
    proof: [u8; 32],
}

#[derive(Serialize, Deserialize)]
pub enum Request {
    Create(Launch),
    List,
    Peek {
        name: String,
        #[serde(default)]
        formatted: bool,
    },
    Attach { name: String },
    Close { name: String },
    Clean,
    Report { id: String, state: AgentState },
    Stop,
    /// Marks a session for the user to come back to. Opening the session clears the mark.
    Mark { name: String, marked: bool },
}

#[derive(Serialize, Deserialize)]
pub struct Launch {
    pub name: Option<String>,
    pub agent: Option<String>,
    pub command: Vec<String>,
    pub claude: bool,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub size: Size,
    /// A command line typed into the session once its program is ready.
    #[serde(default)]
    pub input: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, clap::ValueEnum)]
pub enum AgentState {
    Idle,
    Working,
    Waiting,
    Done,
    Error,
}

impl AgentState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Working => "Working",
            Self::Waiting => "Waiting for you",
            Self::Done => "Done",
            Self::Error => "Error",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: NonZeroU16,
    pub rows: NonZeroU16,
}

impl Size {
    pub fn current() -> Self {
        crossterm::terminal::size()
            .map(|(cols, rows)| Self {
                cols: NonZeroU16::new(cols.max(1)).unwrap(),
                rows: NonZeroU16::new(rows.max(1)).unwrap(),
            })
            .unwrap_or_default()
    }

    pub fn bounded(self) -> Self {
        Self {
            cols: self.cols.min(NonZeroU16::new(400).unwrap()),
            rows: self.rows.min(NonZeroU16::new(160).unwrap()),
        }
    }
}

impl Default for Size {
    fn default() -> Self {
        Self {
            cols: NonZeroU16::new(100).unwrap(),
            rows: NonZeroU16::new(30).unwrap(),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub name: String,
    #[serde(default)]
    pub directory_name: Option<String>,
    #[serde(default)]
    pub git_branch: Option<String>,
    pub agent: Option<String>,
    pub status: String,
    pub attached: bool,
    pub exited: bool,
    #[serde(default)]
    pub marked: bool,
}

impl SessionInfo {
    pub fn view(&self) -> &'static str {
        if self.attached { "Attached" } else { "Detached" }
    }
}

#[derive(Serialize, Deserialize)]
pub enum Reply {
    Ok,
    Created(String),
    Sessions(Vec<SessionInfo>),
    Screen(String),
    Snapshot(ScreenSnapshot),
    Frame(Frame),
    Error(String),
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenSnapshot {
    pub size: Size,
    pub contents: String,
}

impl ScreenSnapshot {
    pub fn from_screen(screen: &vt100::Screen) -> Self {
        let (rows, cols) = screen.size();
        Self {
            size: Size { rows, cols },
            contents: screen.contents_formatted(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Input {
    pub detach: bool,
    pub size: Option<Size>,
    pub bytes: Vec<u8>,
    pub scroll: i32,
    #[serde(default)]
    pub acknowledge: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Frame {
    pub screen: Option<String>,
    pub application_cursor: bool,
    pub bracketed_paste: bool,
    #[serde(default)]
    pub mouse: MouseTracking,
    #[serde(default)]
    pub in_scrollback: bool,
    /// Text that a program in the session copied since the previous frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipboard: Option<ClipboardCopy>,
}

/// A program's request to put text on the clipboard (OSC 52), passed on to the window's terminal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardCopy {
    /// Which clipboard to set, such as `c` for the clipboard or `p` for the primary selection.
    pub selection: String,
    /// The copied text, encoded as base64.
    pub data: String,
}

impl ClipboardCopy {
    /// The escape sequence that asks a terminal to set its clipboard.
    /// Returns `None` for characters that could end the sequence early.
    pub fn escape_sequence(&self) -> Option<String> {
        let selection = self.selection.bytes().all(|byte| b"cpqs01234567".contains(&byte));
        let data = self.data.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte));
        (selection && data).then(|| format!("\x1b]52;{};{}\x07", self.selection, self.data))
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct MouseTracking {
    #[serde(with = "MouseMode")]
    pub mode: vt100::MouseProtocolMode,
    #[serde(with = "MouseEncoding")]
    pub encoding: vt100::MouseProtocolEncoding,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "vt100::MouseProtocolMode")]
enum MouseMode {
    None,
    Press,
    PressRelease,
    ButtonMotion,
    AnyMotion,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "vt100::MouseProtocolEncoding")]
enum MouseEncoding {
    Default,
    Utf8,
    Sgr,
}

pub type ServerId = [u8; 32];

pub struct Connection {
    stream: BufReader<ipc::Stream>,
    server_id: Option<ServerId>,
}

impl Connection {
    pub fn new(stream: ipc::Stream) -> std::io::Result<Self> {
        #[cfg(unix)]
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        #[cfg(unix)]
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        Ok(Self { stream: BufReader::new(stream), server_id: None })
    }

    pub fn server_id(&self) -> Result<ServerId> {
        self.server_id.context("session server identity is unavailable")
    }

    pub fn allow_idle(&mut self) -> std::io::Result<()> {
        self.stream.get_mut().set_read_timeout(Some(Duration::from_secs(30)))
    }

    pub fn send(&mut self, value: &impl Serialize) -> Result<()> {
        let mut encoded = serde_json::to_vec(value)?;
        ensure!(encoded.len() < MAX_MESSAGE as usize, "message is too large");
        encoded.push(b'\n');
        self.stream.get_mut().write_all(&encoded)?;
        Ok(())
    }

    pub fn receive<T: DeserializeOwned>(&mut self) -> Result<Option<T>> {
        let mut line = Vec::new();
        if (&mut self.stream).take(MAX_MESSAGE).read_until(b'\n', &mut line)? == 0 {
            return Ok(None);
        }
        ensure!(line.last() == Some(&b'\n'), "incomplete or oversized message");
        Ok(Some(serde_json::from_slice(&line)?))
    }

    pub fn reply(&mut self) -> Result<Reply> {
        match self.receive()?.context("session server disconnected")? {
            Reply::Error(message) => bail!("{message}"),
            reply => Ok(reply),
        }
    }

    fn authenticate_as_client(&mut self, token: &[u8; 32]) -> Result<()> {
        let client = random_token()?;
        self.send(&client)?;
        let Challenge { nonce: server, proof } = self.receive()?.context("server challenge missing")?;
        authentication(token, b"server", &client, &server)
            .verify_slice(&proof)
            .context("invalid session server proof")?;
        let proof: [u8; 32] = authentication(token, b"client", &client, &server).finalize().into_bytes().into();
        self.send(&proof)
    }

    pub fn authenticate_as_server(&mut self, token: &[u8; 32]) -> Result<()> {
        let client: [u8; 32] = self.receive()?.context("client challenge missing")?;
        let server = random_token()?;
        self.send(&Challenge {
            nonce: server,
            proof: authentication(token, b"server", &client, &server).finalize().into_bytes().into(),
        })?;
        let proof: [u8; 32] = self.receive()?.context("client proof missing")?;
        authentication(token, b"client", &client, &server)
            .verify_slice(&proof)
            .context("invalid session client proof")
    }
}

fn authentication(token: &[u8; 32], role: &[u8], client: &[u8; 32], server: &[u8; 32]) -> Hmac<Sha256> {
    let mut mac = Hmac::new_from_slice(token).expect("SHA-256 accepts a 32-byte key");
    mac.update(role);
    mac.update(client);
    mac.update(server);
    mac
}

pub fn state_dir() -> Result<PathBuf> {
    if let Some(path) = env::var_os("SHELLKEEP_STATE_DIR") {
        return Ok(std::path::absolute(path)?);
    }
    default_state_dir()
}

pub fn default_state_dir() -> Result<PathBuf> {
    #[cfg(windows)]
    let base = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(unix)]
    let base = env::var_os("XDG_RUNTIME_DIR")
        .or_else(|| env::var_os("XDG_STATE_HOME"))
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|home| home.join(".local").join("state")));
    // Use Shellkeep's state directory so TTYard can reconnect to its running shells.
    Ok(base.context("could not locate your user state directory")?.join("shellkeep"))
}

pub fn create_state_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

pub fn private_file() -> fs::OpenOptions {
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.create(true);
    options
}

pub fn random_token() -> Result<[u8; 32]> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|err| anyhow::anyhow!("generate session token: {err}"))?;
    Ok(bytes)
}

pub fn request(req: Request, start: bool) -> Result<Option<Reply>> {
    let Some(mut conn) = open(req, start)? else {
        return Ok(None);
    };
    Ok(Some(conn.reply()?))
}

pub fn stop_server() -> Result<()> {
    let endpoint_path = state_dir()?.join("endpoint.json");
    let previous = fs::read(&endpoint_path).ok();
    if request(Request::Stop, false)?.is_some() {
        let deadline = Instant::now() + Duration::from_secs(2);
        while let Ok(current) = fs::read(&endpoint_path)
            && previous.as_ref() == Some(&current)
        {
            ensure!(Instant::now() < deadline, "the session server is still shutting down");
            thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(())
}

pub fn open(request: Request, start: bool) -> Result<Option<Connection>> {
    let dir = state_dir()?;
    let mut conn = match connect(&dir)? {
        Some(conn) => conn,
        None if start => start_server(&dir)?,
        None => return Ok(None),
    };
    conn.send(&request)?;
    Ok(Some(conn))
}

fn connect(dir: &Path) -> Result<Option<Connection>> {
    let bytes = match fs::read(dir.join("endpoint.json")) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err).context("read session server endpoint"),
    };
    let Ok(endpoint) = serde_json::from_slice::<Endpoint>(&bytes) else {
        return Ok(None);
    };
    let Some(stream) = ipc::connect(&endpoint.address).context("connect to the session server")? else {
        return Ok(None);
    };
    let mut conn = Connection::new(stream)?;
    if conn.authenticate_as_client(&endpoint.token).is_ok() {
        conn.server_id = Some(Sha256::digest(endpoint.token).into());
        Ok(Some(conn))
    } else {
        Ok(None)
    }
}

/// The path of this program, for starting the server, hooks, and `yd report`.
pub fn current_executable() -> Result<PathBuf> {
    let exe = env::current_exe()?;
    // An upgrade replaces the file while the server and dashboards keep running, and Linux
    // then adds this suffix to the old path. The new file at that path speaks the same protocol.
    #[cfg(target_os = "linux")]
    if let Some(path) = exe.to_str().and_then(|path| path.strip_suffix(" (deleted)"))
        && Path::new(path).is_file()
    {
        return Ok(PathBuf::from(path));
    }
    Ok(exe)
}

fn start_server(dir: &Path) -> Result<Connection> {
    create_state_dir(dir).context("create session state directory")?;
    let log = private_file().append(true).open(dir.join("server.log"))?;
    let mut command = Command::new(current_executable()?);
    command
        .arg("__serve")
        .env("SHELLKEEP_STATE_DIR", dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::{
            Foundation::{HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation},
            System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
        };
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        // A captured invocation must reach EOF as soon as the client exits.
        for stdio in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let handle = unsafe { GetStdHandle(stdio) };
            if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                let ok = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
                if ok == 0 {
                    return Err(std::io::Error::last_os_error()).context("isolate the background server's standard handles");
                }
            }
        }
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // setsid is async-signal-safe between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut process = command.spawn().context("start background session server")?;
    let start = Instant::now();
    loop {
        if let Some(endpoint) = connect(dir)? {
            return Ok(endpoint);
        }
        if let Some(status) = process.try_wait()? {
            ensure!(
                status.success(),
                "session server exited with {status}. See {}",
                dir.join("server.log").display()
            );
        }
        ensure!(
            start.elapsed() < STARTUP_TIMEOUT,
            "session server did not start. See {}",
            dir.join("server.log").display()
        );
        thread::sleep(Duration::from_millis(35));
    }
}
