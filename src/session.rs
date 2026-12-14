use crate::{
    agents, agy, claude, location,
    saved::{self, SavedSession},
    protocol::{self, AgentState, ClipboardCopy, Frame, Input, Launch, MouseTracking, ScreenSnapshot, SessionInfo, Size},
};
use anyhow::{Context, Result, ensure};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

/// Claude writes output in many small chunks, so read its screen at most this often while it writes.
/// The process watcher reads the screen again on its next pass.
const SCREEN_CHECK_INTERVAL: Duration = Duration::from_millis(200);

pub struct Session {
    pub name: String,
    pub id: String,
    pinned_agent: Option<String>,
    directory_title: bool,
    process: Mutex<Option<PtyProcess>>,
    terminal: Arc<Mutex<Terminal>>,
    input: Arc<Mutex<Option<SyncSender<Vec<u8>>>>>,
    /// The window that has the session open, or 0 when none has.
    attachment: AtomicU64,
    marked: AtomicBool,
    /// How the session was started, to start it again after the server stops unexpectedly.
    launch: SavedSession,
    /// The last program seen running inside the shell.
    typed: Mutex<Option<String>>,
}

struct PtyProcess {
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
}

struct Terminal {
    parser: vt100::Parser<TerminalQueries>,
    cwd: PathBuf,
    git_branch: Option<String>,
    size: Size,
    revision: u64,
    last_output: Option<Instant>,
    detected_agent: Option<agents::DetectedAgent>,
    observed: Option<AgentState>,
    activity: claude::Activity,
    screen_checked: Option<Instant>,
    reported: Option<AgentState>,
    exit_code: Option<u32>,
    closed: bool,
}

#[derive(Default)]
pub struct View {
    scrollback: usize,
    revision: Option<u64>,
    size: Option<Size>,
    rendered: Option<vt100::Parser>,
    /// How many copies the session had made when this window last looked.
    copies: Option<u64>,
}

static NEXT_ATTACHMENT: AtomicU64 = AtomicU64::new(1);

/// One window's hold on a session. Opening the session in another window takes it over.
pub struct Attachment<'a> {
    owner: &'a AtomicU64,
    id: u64,
}

impl Attachment<'_> {
    /// False once another window has opened the session.
    pub fn is_current(&self) -> bool {
        self.owner.load(Ordering::Acquire) == self.id
    }
}

impl Drop for Attachment<'_> {
    fn drop(&mut self) {
        // A window that was taken over must not release the session for the new one.
        let _ = self.owner.compare_exchange(self.id, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

impl Session {
    pub fn start(name: String, launch: Launch) -> Result<Self> {
        let id: String = protocol::random_token()?.iter().map(|byte| format!("{byte:02x}")).collect();
        let size = launch.size.bounded();
        let cwd = launch.cwd.clone();
        let directory_title = launch.name.is_none();
        let saved_launch = SavedSession {
            name: launch.name.clone(),
            cwd: cwd.clone(),
            command: launch.command.clone(),
            claude: launch.claude,
            agent: launch.agent.clone(),
            typed: launch.input.clone(),
        };
        let typed = launch.input.clone();
        if let Some(line) = &typed {
            ensure!(line.len() <= 4096 && !line.contains(char::is_control), "typed input must be one line of text");
        }
        let (command, pinned_agent) = prepare_command(launch, &name, &id)?;
        let pair = native_pty_system().openpty(pty_size(size)).context("open terminal")?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let terminal = Arc::new(Mutex::new(Terminal {
            parser: vt100::Parser::new_with_callbacks(size.rows, size.cols, 500, TerminalQueries::default()),
            git_branch: location::git_branch(&cwd),
            cwd,
            size,
            revision: 0,
            last_output: None,
            detected_agent: None,
            observed: None,
            activity: claude::Activity::default(),
            screen_checked: None,
            reported: None,
            exit_code: None,
            closed: false,
        }));
        let (sender, receiver) = sync_channel::<Vec<u8>>(32);
        let input = Arc::new(Mutex::new(Some(sender)));
        thread::spawn(move || {
            while let Ok(bytes) = receiver.recv() {
                if writer.write_all(&bytes).is_err() {
                    break;
                }
            }
        });

        // ConPTY can request the cursor position while the child is starting.
        let terminal_reader = Arc::clone(&terminal);
        let replies = Arc::downgrade(&input);
        thread::spawn(move || {
            let mut buffer = [0_u8; 8192];
            loop {
                let count = match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => count,
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                let response = {
                    let mut terminal = terminal_reader.lock().unwrap();
                    terminal.parser.process(&buffer[..count]);
                    terminal.revision += 1;
                    terminal.last_output = Some(Instant::now());
                    terminal.update_activity(false, true);
                    std::mem::take(&mut terminal.parser.callbacks_mut().response)
                };
                if let Some(input) = replies.upgrade().filter(|_| !response.is_empty()) {
                    if let Some(sender) = input.lock().unwrap().as_ref() {
                        let _ = sender.try_send(response);
                    }
                }
            }
        });

        let child = pair.slave.spawn_command(command).context("start terminal command")?;
        drop(pair.slave);
        if let Some(line) = typed {
            type_when_ready(&terminal, &input, line);
        }
        Ok(Self {
            name,
            id,
            pinned_agent,
            directory_title,
            process: Mutex::new(Some(PtyProcess { child, master: pair.master })),
            terminal,
            input,
            attachment: AtomicU64::new(0),
            marked: AtomicBool::new(false),
            typed: Mutex::new(saved_launch.typed.clone()),
            launch: saved_launch,
        })
    }

    /// Opening a session in a window also clears its mark.
    pub fn attach(&self) -> Attachment<'_> {
        let id = NEXT_ATTACHMENT.fetch_add(1, Ordering::Relaxed);
        self.attachment.store(id, Ordering::Release);
        self.marked.store(false, Ordering::Release);
        Attachment { owner: &self.attachment, id }
    }

    pub fn set_marked(&self, marked: bool) {
        self.marked.store(marked, Ordering::Release);
    }

    /// What `yd restore` needs to start this session again, or `None` once it has exited.
    /// `typed` is a program running inside the shell. `claude_session` is the conversation when
    /// Claude is the session's own program.
    pub fn saved(&self, typed: Option<String>, claude_session: Option<&str>) -> Option<SavedSession> {
        let terminal = self.terminal.lock().unwrap();
        if terminal.exit_code.is_some() || terminal.closed {
            return None;
        }
        let mut saved = self.launch.clone();
        saved.cwd = terminal.cwd.clone();
        drop(terminal);
        if self.launch.claude {
            saved.command = saved::resume_args(claude_session);
        } else if let Some(program) = saved.command.first() {
            match agents::agent_name(program) {
                Some(agents::CLAUDE_CODE) => {
                    saved.command.truncate(1);
                    saved.command.extend(saved::resume_args(claude_session));
                }
                Some(agents::ANTIGRAVITY) => {
                    saved.command.truncate(1);
                    saved.command.push("--continue".into());
                }
                _ => {}
            }
        }
        // Remember the last program after it exits too: shutting down can stop it before the server.
        let mut last = self.typed.lock().unwrap();
        if typed.is_some() {
            *last = typed;
        }
        saved.typed = last.clone();
        Some(saved)
    }

    pub fn info(&self) -> SessionInfo {
        let terminal = self.terminal.lock().unwrap();
        let agent = self.pinned_agent.clone().or_else(|| {
            terminal.detected_agent.map(|agent| agent.name.to_owned())
        });
        let status = if let Some(code) = terminal.exit_code {
            format!("Exited ({code})")
        } else if let Some(state) = terminal.reported {
            state.label().to_string()
        } else if terminal.tracks_activity() {
            terminal.activity.state()
                .map_or("Running", AgentState::label)
                .into()
        } else if agent.is_none() {
            "Ready".into()
        } else if terminal.last_output.is_some_and(|last| last.elapsed() < Duration::from_secs(3)) {
            "Output".into()
        } else {
            "Quiet".into()
        };
        SessionInfo {
            name: self.name.clone(),
            directory_name: self.directory_title.then(|| {
                terminal.cwd.file_name().unwrap_or(terminal.cwd.as_os_str())
                    .to_string_lossy().replace(char::is_control, " ")
            }),
            git_branch: terminal.git_branch.clone(),
            agent,
            status,
            attached: self.attachment.load(Ordering::Acquire) != 0,
            marked: self.marked.load(Ordering::Acquire),
            exited: terminal.exit_code.is_some(),
        }
    }

    pub fn peek(&self) -> String {
        self.terminal.lock().unwrap().parser.screen().contents()
    }

    pub fn snapshot(&self) -> ScreenSnapshot {
        ScreenSnapshot::from_screen(self.terminal.lock().unwrap().parser.screen())
    }

    pub fn report(&self, state: AgentState) {
        self.terminal.lock().unwrap().reported = Some(state);
    }

    /// Hooks report the state of sessions started with `yd claude`.
    pub fn reports_status(&self) -> bool {
        self.terminal.lock().unwrap().reported.is_some()
    }

    pub fn last_output(&self) -> Option<Instant> {
        self.terminal.lock().unwrap().last_output
    }

    pub fn detect(&self, agent: Option<agents::DetectedAgent>, state: Option<AgentState>) {
        let mut terminal = self.terminal.lock().unwrap();
        let agent_changed = terminal.detected_agent != agent;
        let status_changed = agent_changed || terminal.observed != state;
        if agent_changed {
            terminal.activity = claude::Activity::default();
        }
        terminal.detected_agent = agent;
        terminal.observed = state;
        terminal.update_activity(status_changed, false);
    }

    pub fn refresh_location(&self, process_cwd: Option<&Path>) {
        let cwd = {
            let terminal = self.terminal.lock().unwrap();
            let process_cwd = process_cwd.filter(|cwd| cwd.is_absolute());
            let reported = terminal.parser.callbacks().cwd.as_deref();
            #[cfg(windows)]
            let cwd = reported.or(process_cwd);
            #[cfg(unix)]
            let cwd = process_cwd.or(reported);
            cwd.unwrap_or(&terminal.cwd).to_path_buf()
        };
        let git_branch = location::git_branch(&cwd);
        let mut terminal = self.terminal.lock().unwrap();
        if !terminal.closed {
            terminal.cwd = cwd;
            terminal.git_branch = git_branch;
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.process.lock().unwrap().as_ref()?.child.process_id()
    }

    pub fn reap(&self) -> Result<()> {
        let mut slot = self.process.lock().unwrap();
        if let Some(process) = slot.as_mut() {
            if let Some(status) = process.child.try_wait()? {
                self.input.lock().unwrap().take();
                drop(slot.take());
                self.terminal.lock().unwrap().exit_code = Some(status.exit_code());
            }
        }
        Ok(())
    }

    pub fn close(&self) -> Result<()> {
        let mut slot = self.process.lock().unwrap();
        if let Some(process) = slot.as_mut() {
            if process.child.try_wait()?.is_none() {
                if let Err(err) = process.child.kill() {
                    if process.child.try_wait()?.is_none() {
                        return Err(err).context("end terminal process");
                    }
                }
            }
            let status = process.child.wait()?;
            self.input.lock().unwrap().take();
            drop(slot.take());
            self.terminal.lock().unwrap().exit_code = Some(status.exit_code());
        }
        self.terminal.lock().unwrap().closed = true;
        Ok(())
    }

    pub fn mark_closed_if_exited(&self) -> bool {
        let mut terminal = self.terminal.lock().unwrap();
        if terminal.exit_code.is_none() {
            return false;
        }
        terminal.closed = true;
        true
    }

    pub fn apply(&self, view: &mut View, input: Input) -> Result<Frame> {
        if let Some(size) = input.size {
            self.resize(size.bounded())?;
        }
        let mut terminal = self.terminal.lock().unwrap();
        ensure!(!terminal.closed, "session {} was closed", self.name);
        if !input.bytes.is_empty() {
            ensure!(input.bytes.len() <= 8192, "terminal input chunk is too large");
            if let Some(sender) = self.input.lock().unwrap().as_ref() {
                sender.try_send(input.bytes).context("queue terminal input")?;
            }
            if view.scrollback != 0 {
                view.scrollback = 0;
                view.revision = None;
            }
        }

        // A finished turn stays marked while the user only looks at the session.
        if input.acknowledge {
            terminal.acknowledge();
        }
        let scrollback = view
            .scrollback
            .saturating_add_signed(input.scroll as isize)
            .min(terminal.parser.screen().scrollback_len());
        let changed = view.revision != Some(terminal.revision) || view.scrollback != scrollback;
        let screen = if changed {
            let size = terminal.size;
            let screen = terminal.parser.screen_mut();
            let formatted = view.render(screen, size, scrollback);
            view.revision = Some(terminal.revision);
            view.scrollback = scrollback;
            (!formatted.is_empty()).then_some(formatted)
        } else {
            None
        };
        let screen_state = terminal.parser.screen();
        Ok(Frame {
            screen,
            application_cursor: screen_state.application_cursor(),
            bracketed_paste: screen_state.bracketed_paste(),
            mouse: MouseTracking {
                mode: screen_state.mouse_protocol_mode(),
                encoding: screen_state.mouse_protocol_encoding(),
            },
            in_scrollback: view.scrollback != 0,
            clipboard: view.new_copy(terminal.parser.callbacks()),
        })
    }

    fn resize(&self, size: Size) -> Result<()> {
        let slot = self.process.lock().unwrap();
        let mut terminal = self.terminal.lock().unwrap();
        if size == terminal.size {
            return Ok(());
        }
        terminal.parser.set_size(size.rows, size.cols);
        terminal.size = size;
        terminal.revision += 1;
        drop(terminal);
        // Keep the output reader free to answer the terminal during the resize.
        if let Some(process) = slot.as_ref() {
            process.master.resize(pty_size(size)).context("resize terminal")?;
        }
        Ok(())
    }
}

impl Terminal {
    fn tracks_activity(&self) -> bool {
        self.detected_agent
            .is_some_and(|agent| matches!(agent.name, agents::CLAUDE_CODE | agents::ANTIGRAVITY))
    }

    fn update_activity(&mut self, status_changed: bool, from_output: bool) {
        if self.reported.is_some() {
            return;
        }
        let Some(agent) = self.detected_agent else {
            return;
        };
        let state = match agent.name {
            agents::CLAUDE_CODE => match self.observed {
                None | Some(AgentState::Idle) => {
                    if from_output && self.screen_checked.is_some_and(|at| at.elapsed() < SCREEN_CHECK_INTERVAL) {
                        return;
                    }
                    self.screen_checked = Some(Instant::now());
                    let cue = claude::screen_state(self.parser.screen());
                    // A turn can start between queries, so an unchanged idle sample needs a screen cue.
                    if self.observed.is_some() && !status_changed && cue.is_none() {
                        return;
                    }
                    cue.or(self.observed)
                }
                state => state,
            },
            agents::ANTIGRAVITY => {
                if from_output && self.screen_checked.is_some_and(|at| at.elapsed() < SCREEN_CHECK_INTERVAL) {
                    return;
                }
                self.screen_checked = Some(Instant::now());
                let cue = agy::screen_state(self.parser.screen());
                // Ignore partial redraw frames while streaming output.
                if from_output && cue.is_none() {
                    return;
                }
                cue
            }
            _ => return,
        };
        self.activity.observe(state);
    }

    fn acknowledge(&mut self) {
        if self.reported == Some(AgentState::Done) {
            self.reported = Some(AgentState::Idle);
        }
        self.activity.acknowledge();
    }
}

impl View {
    /// A window gets only what programs copy while it has the session open.
    fn new_copy(&mut self, queries: &TerminalQueries) -> Option<ClipboardCopy> {
        match self.copies.replace(queries.copies) {
            Some(seen) if seen != queries.copies => queries.clipboard.clone(),
            _ => None,
        }
    }

    fn render(&mut self, screen: &mut vt100::Screen, size: Size, scrollback: usize) -> String {
        if scrollback != 0 {
            self.rendered = None;
            screen.set_scrollback(scrollback);
            let mut formatted = screen.contents_formatted();
            screen.set_scrollback(0);
            formatted.push_str("\x1b[?25l");
            return formatted;
        }
        if self.size == Some(size) {
            if let Some(rendered) = &mut self.rendered {
                let diff = screen.contents_diff(rendered.screen());
                rendered.process(diff.as_bytes());
                return diff;
            }
        }
        let formatted = screen.contents_formatted();
        let mut rendered = vt100::Parser::new(size.rows, size.cols, 0);
        rendered.process(formatted.as_bytes());
        self.rendered = Some(rendered);
        self.size = Some(size);
        formatted
    }
}

/// Types a line once the program has drawn something, so a shell's own startup cannot swallow it.
fn type_when_ready(terminal: &Arc<Mutex<Terminal>>, input: &Arc<Mutex<Option<SyncSender<Vec<u8>>>>>, line: String) {
    let terminal = Arc::downgrade(terminal);
    let input = Arc::downgrade(input);
    thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let Some(terminal) = terminal.upgrade() else {
                return;
            };
            if terminal.lock().unwrap().last_output.is_some() {
                break;
            }
            drop(terminal);
            thread::sleep(Duration::from_millis(20));
        }
        // Give the shell a moment to finish its prompt after the first output.
        thread::sleep(Duration::from_millis(200));
        if let Some(input) = input.upgrade()
            && let Some(sender) = input.lock().unwrap().as_ref()
        {
            let _ = sender.try_send(format!("{line}\r").into_bytes());
        }
    });
}

fn pty_size(size: Size) -> PtySize {
    PtySize {
        rows: size.rows.get(),
        cols: size.cols.get(),
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn prepare_command(launch: Launch, name: &str, id: &str) -> Result<(CommandBuilder, Option<String>)> {
    ensure!(launch.cwd.is_absolute() && launch.cwd.is_dir(), "working directory is unavailable");
    if let Some(agent) = &launch.agent {
        ensure!(
            !agent.trim().is_empty() && agent.len() <= 24
                && agent.bytes().all(|byte| byte.is_ascii_alphanumeric() || b" -_.".contains(&byte)),
            "agent labels can have up to 24 letters, numbers, spaces, dots, hyphens, or underscores"
        );
    }
    let mut argv = if launch.claude { agents::claude_command(launch.command)? } else { launch.command };
    let pinned_agent = launch.agent.or_else(|| {
        argv.first().and_then(|arg| agents::agent_name(arg)).map(str::to_owned)
    });
    if argv.is_empty() {
        #[cfg(windows)]
        argv.extend([
            "powershell.exe".into(),
            "-NoLogo".into(),
            "-NoExit".into(),
            "-Command".into(),
            location::POWERSHELL_PROMPT.into(),
        ]);
        #[cfg(unix)]
        argv.push(
            launch.env.iter().find(|(key, value)| key == "SHELL" && !value.is_empty())
                .map_or("/bin/sh", |(_, value)| value.as_str())
                .to_string()
        );
    }
    ensure!(
        !argv[0].is_empty() && argv.iter().all(|arg| !arg.contains('\0')),
        "invalid terminal command"
    );
    let mut command = CommandBuilder::from_argv(argv.into_iter().map(Into::into).collect());
    command.cwd(&launch.cwd);
    command.env_clear();
    for (key, value) in launch.env {
        if !key.is_empty() && !key.contains(['=', '\0']) && !value.contains('\0') {
            command.env(key, value);
        }
    }
    command.env("TERM", "xterm-256color");
    command.env("SHELLKEEP_SESSION", name);
    command.env("SHELLKEEP_SESSION_ID", id);
    command.env("SHELLKEEP_STATE_DIR", protocol::state_dir()?);
    command.env("SHELLKEEP_EXE", protocol::current_executable()?);
    #[cfg(windows)]
    prepare_windows_command(&mut command, &launch.cwd);
    Ok((command, pinned_agent))
}

#[cfg(windows)]
fn prepare_windows_command(command: &mut CommandBuilder, cwd: &std::path::Path) {
    use std::path::Path;

    let argv = command.get_argv();
    let program = Path::new(&argv[0]);
    let extensions = command.get_env("PATHEXT").unwrap_or(std::ffi::OsStr::new(".EXE;.CMD;.BAT"));
    let extensions: Vec<_> = std::env::split_paths(extensions).collect();
    let paths = command.get_env("PATH").into_iter().flat_map(std::env::split_paths);
    let locations = std::iter::once(cwd.to_path_buf()).chain(paths.map(|path| cwd.join(path)));
    let resolved = locations.map(|path| path.join(program)).find_map(|candidate| {
        if candidate.is_file() {
            Some(candidate)
        } else if program.extension().is_none() {
            extensions
                .iter()
                .filter_map(|ext| ext.to_str()?.strip_prefix('.'))
                .map(|ext| candidate.with_extension(ext))
                .find(|path| path.is_file())
        } else {
            None
        }
    });
    let Some(path) = resolved else {
        return;
    };
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    if matches!(extension.as_str(), "cmd" | "bat" | "ps1") {
        let args: Vec<_> = argv.iter().skip(1).map(|arg| arg.to_string_lossy()).collect();
        let spec = serde_json::json!({ "program": path, "args": args });
        command.env("SHELLKEEP_COMMAND", spec.to_string());
        *command.get_argv_mut() = [
            "powershell.exe",
            "-NoLogo",
            "-NoProfile",
            "-Command",
            "$spec = ConvertFrom-Json $env:SHELLKEEP_COMMAND; Remove-Item Env:SHELLKEEP_COMMAND; \
             $arguments = @($spec.args); & $spec.program @arguments; $ok = $?; \
             if ($null -ne $LASTEXITCODE) { exit $LASTEXITCODE }; if (-not $ok) { exit 1 }",
        ].into_iter().map(Into::into).collect();
    } else {
        command.get_argv_mut()[0] = path.into_os_string();
    }
}

/// Frames must stay below the protocol's message limit, so larger copies are dropped.
const MAX_CLIPBOARD_COPY: usize = 1024 * 1024;

#[derive(Default)]
struct TerminalQueries {
    response: Vec<u8>,
    cwd: Option<PathBuf>,
    copies: u64,
    clipboard: Option<ClipboardCopy>,
}

impl vt100::Callbacks for TerminalQueries {
    fn copy_to_clipboard(&mut self, _: &mut vt100::Screen, selection: &[u8], data: &[u8]) {
        if data.len() > MAX_CLIPBOARD_COPY {
            return;
        }
        self.copies += 1;
        self.clipboard = Some(ClipboardCopy {
            selection: String::from_utf8_lossy(selection).into_owned(),
            data: String::from_utf8_lossy(data).into_owned(),
        });
    }

    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        let [b"9", b"9", parts @ ..] = params else {
            return;
        };
        let bytes = parts.join(&b';');
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return;
        };
        let text = text.strip_prefix('"').and_then(|text| text.strip_suffix('"')).unwrap_or(text);
        let cwd = Path::new(text);
        if cwd.is_absolute() {
            self.cwd = Some(cwd.to_path_buf());
        }
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        prefix: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        command: char,
    ) {
        let parameter = params.first().and_then(|part| part.first().copied()).unwrap_or(0);
        match (prefix, command, parameter) {
            (None, 'n', 5) => self.response.extend_from_slice(b"\x1b[0n"),
            (None | Some(b'?'), 'n', 6) => {
                let (row, col) = screen.cursor_position();
                let marker = if prefix == Some(b'?') { "?" } else { "" };
                self.response.extend_from_slice(format!("\x1b[{marker}{};{}R", row + 1, col + 1).as_bytes());
            }
            (None, 'c', 0) => self.response.extend_from_slice(b"\x1b[?1;2c"),
            (Some(b'>'), 'c', 0) => self.response.extend_from_slice(b"\x1b[>0;0;0c"),
            (None, 't', 18) => {
                let (rows, cols) = screen.size();
                self.response.extend_from_slice(format!("\x1b[8;{rows};{cols}t").as_bytes());
            }
            _ => {}
        }
    }
}
