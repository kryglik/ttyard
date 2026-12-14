use std::{
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::{PoisonError, RwLock},
    thread,
    time::{Duration, Instant},
};
#[cfg(unix)]
use std::{
    io::{Read, Write},
    sync::{Arc, Mutex},
};

/// Starting a program forks this process, and until the child runs its program, it holds a copy of
/// every file this process has open. Linux refuses to run a program that any process has open for
/// writing ("Text file busy"), so a test that writes a program would make another test's start
/// fail now and then. Tests therefore start programs (shared) and write them (exclusive) in turns.
static STARTING: RwLock<()> = RwLock::new(());

/// Starts a program while no test is writing one.
fn start<T>(spawn: impl FnOnce() -> T) -> T {
    let _no_writer = STARTING.read().unwrap_or_else(PoisonError::into_inner);
    spawn()
}

/// Copies a program while no test is starting one.
#[cfg(target_os = "linux")]
fn copy_program(from: &str, to: &std::path::Path) {
    let _no_starts = STARTING.write().unwrap_or_else(PoisonError::into_inner);
    fs::copy(from, to).unwrap();
}

/// Writes a script and makes it runnable, while no test is starting a program.
#[cfg(target_os = "linux")]
fn write_script(path: &std::path::Path, script: &str) {
    let _no_starts = STARTING.write().unwrap_or_else(PoisonError::into_inner);
    fs::write(path, script).unwrap();
    fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

struct TestServer {
    state: tempfile::TempDir,
    exe: PathBuf,
    /// Folders searched before the usual PATH, for stand-in programs.
    path: Option<PathBuf>,
}

impl TestServer {
    fn new() -> Self {
        Self::with_executable(PathBuf::from(env!("CARGO_BIN_EXE_yd")))
    }

    fn with_executable(exe: PathBuf) -> Self {
        Self {
            state: tempfile::Builder::new().prefix("ttyard-").tempdir().unwrap(),
            exe,
            path: None,
        }
    }

    fn search_path(&self) -> Option<std::ffi::OsString> {
        let first = self.path.as_ref()?;
        let rest = std::env::var_os("PATH").unwrap_or_default();
        std::env::join_paths(std::iter::once(first.clone()).chain(std::env::split_paths(&rest))).ok()
    }

    fn command(&self, args: &[&str]) -> Output {
        let mut command = Command::new(&self.exe);
        command
            .args(args)
            .env("SHELLKEEP_STATE_DIR", self.state.path())
            .env("SHELLKEEP_TEST_CONTINUE", self.signal_path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(path) = self.search_path() {
            command.env("PATH", path);
        }
        start(|| command.spawn()).expect("run yd").wait_with_output().expect("run yd")
    }

    fn run(&self, args: &[&str]) -> String {
        let output = self.command(args);
        assert!(
            output.status.success(),
            "{args:?} failed: {}\nServer log: {}",
            String::from_utf8_lossy(&output.stderr),
            fs::read_to_string(self.state.path().join("server.log")).unwrap_or_default()
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn signal_path(&self) -> PathBuf {
        self.state.path().join("continue")
    }

    fn wait_for(&self, args: &[&str], text: &str) -> String {
        let start = Instant::now();
        loop {
            let output = self.run(args);
            if output.contains(text) {
                return output;
            }
            assert!(start.elapsed() < Duration::from_secs(8), "missing {text:?} in {output:?}");
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let listing = String::from_utf8_lossy(&self.command(&["ls"]).stdout).into_owned();
        for name in listing.lines().skip(1).filter_map(|line| line.split_whitespace().next()) {
            let _ = self.command(&["close", name]);
        }
        let _ = self.command(&["stop"]);
    }
}

/// A client running in its own terminal, like a dashboard or `yd attach`.
#[cfg(unix)]
struct Window {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    input: Box<dyn Write + Send>,
    output: Arc<Mutex<Vec<u8>>>,
    _terminal: Box<dyn portable_pty::MasterPty + Send>,
}

#[cfg(unix)]
impl Window {
    fn open(server: &TestServer, args: &[&str]) -> Self {
        let size = portable_pty::PtySize { rows: 24, cols: 100, pixel_width: 0, pixel_height: 0 };
        let pair = portable_pty::native_pty_system().openpty(size).unwrap();
        let mut command = portable_pty::CommandBuilder::new(&server.exe);
        command.args(args);
        command.env("SHELLKEEP_STATE_DIR", server.state.path());
        let child = start(|| pair.slave.spawn_command(command)).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let output = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&output);
        thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(read @ 1..) = reader.read(&mut buffer) {
                sink.lock().unwrap().extend_from_slice(&buffer[..read]);
            }
        });
        let input = pair.master.take_writer().unwrap();
        Self { child, input, output, _terminal: pair.master }
    }

    fn press(&mut self, keys: &[u8]) {
        self.input.write_all(keys).unwrap();
        self.input.flush().unwrap();
    }

    fn wait_for_exit(&mut self) -> portable_pty::ExitStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(start.elapsed() < Duration::from_secs(8), "the window is still open: {}", self.output());
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn wait_for_output(&self, text: &str) {
        let start = Instant::now();
        while !self.output().contains(text) {
            assert!(start.elapsed() < Duration::from_secs(8), "missing {text:?} in {:?}", self.output());
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn is_open(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    fn output(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }
}

#[cfg(unix)]
impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn detached_shells_keep_output_and_agent_state() {
    let server = TestServer::new();
    #[cfg(windows)]
    let shell = ["cmd.exe", "/d", "/q", "/k", "echo FIRST_SHELL"];
    #[cfg(unix)]
    let shell = ["/bin/sh", "-c", "printf 'FIRST_SHELL\n'; exec /bin/sh"];

    #[cfg(windows)]
    let agent = [
        "powershell.exe",
        "-NoLogo",
        "-NoProfile",
        "-Command",
        "& $env:SHELLKEEP_EXE __hook waiting; \
        while (-not (Test-Path -LiteralPath $env:SHELLKEEP_TEST_CONTINUE)) { Start-Sleep -Milliseconds 50 }; \
        Write-Output SECOND_DETACHED; & $env:SHELLKEEP_EXE __hook done; Start-Sleep -Seconds 20",
    ];
    #[cfg(unix)]
    let agent = [
        "/bin/sh",
        "-c",
        "\"$SHELLKEEP_EXE\" __hook waiting; \
        while [ ! -f \"$SHELLKEEP_TEST_CONTINUE\" ]; do sleep 0.05; done; \
        printf 'SECOND_DETACHED\n'; \"$SHELLKEEP_EXE\" __hook done; sleep 20",
    ];
    let mut start_shell = vec!["new", "shell", "--"];
    start_shell.extend(shell);
    let mut start_agent = vec!["new", "agent", "--agent", "Test Agent", "--"];
    start_agent.extend(agent);

    assert_eq!(server.run(&start_shell).trim(), "shell");
    assert_eq!(server.run(&start_agent).trim(), "agent");
    server.wait_for(&["peek", "shell"], "FIRST_SHELL");
    let waiting = server.wait_for(&["ls"], "Waiting for you");
    assert!(waiting.lines().any(|line| line.starts_with("agent") && line.contains("Detached")));
    assert!(!server.command(&start_shell).status.success());
    assert!(!server.command(&["stop"]).status.success());

    fs::write(server.signal_path(), []).unwrap();
    server.wait_for(&["peek", "agent"], "SECOND_DETACHED");
    let done = server.wait_for(&["ls"], "Done");
    assert!(done.lines().any(|line| line.starts_with("agent") && line.contains("Detached")));

    #[cfg(windows)]
    let finished = ["new", "finished", "--", "cmd.exe", "/d", "/q", "/c", "echo FINISHED"];
    #[cfg(unix)]
    let finished = ["new", "finished", "--", "/bin/sh", "-c", "printf FINISHED"];
    server.run(&finished);
    server.wait_for(&["ls"], "Exited (0)");
    server.wait_for(&["peek", "finished"], "FINISHED");
    server.run(&["clean"]);
    server.run(&["clean"]);
    let remaining = server.run(&["ls"]);
    assert!(!remaining.contains("finished"));
    assert!(remaining.lines().any(|line| line.starts_with("agent") && line.contains("Done")));
    server.wait_for(&["peek", "shell"], "FIRST_SHELL");

    server.run(&["close", "agent"]);
    assert!(!server.run(&["ls"]).contains("Test Agent"));

    // The server waits for clients without polling, so stopping must wake it.
    server.run(&["close", "shell"]);
    server.run(&["stop"]);
    assert!(!server.state.path().join("endpoint.json").exists());
    assert!(server.run(&["ls"]).contains("No sessions"));
}

#[cfg(unix)]
#[test]
fn opening_a_session_in_a_second_window_takes_it_over() {
    let server = TestServer::new();
    server.run(&["new", "shared", "--", "/bin/sh", "-c", "sleep 30"]);
    let mut first = Window::open(&server, &["attach", "shared"]);
    server.wait_for(&["ls"], "Attached");

    let mut second = Window::open(&server, &["attach", "shared"]);
    assert!(!first.wait_for_exit().success());
    // The window's last output can arrive just after it exits.
    first.wait_for_output("shared was opened in another window");
    assert!(second.is_open());
    assert!(server.run(&["ls"]).contains("Attached"));

    // The first window closing must not release the session from the second one.
    thread::sleep(Duration::from_millis(300));
    assert!(server.run(&["ls"]).contains("Attached"));
    second.press(b"\x07");
    assert!(second.wait_for_exit().success());
    server.wait_for(&["ls"], "Detached");
}

#[cfg(unix)]
#[test]
fn programs_can_copy_to_the_clipboard_of_the_open_window() {
    let server = TestServer::new();
    // Copies "old" before any window has the session open, then "new" once the test continues.
    let program = "printf '\\033]52;c;b2xk\\007READY'; \
        while [ ! -f \"$SHELLKEEP_TEST_CONTINUE\" ]; do sleep 0.05; done; \
        printf '\\033]52;c;bmV3\\007COPIED'; sleep 30";
    server.run(&["new", "copier", "--", "/bin/sh", "-c", program]);
    server.wait_for(&["peek", "copier"], "READY");
    let window = Window::open(&server, &["attach", "copier"]);
    window.wait_for_output("READY");

    fs::write(server.signal_path(), []).unwrap();
    window.wait_for_output("\x1b]52;c;bmV3\x07");
    window.wait_for_output("COPIED");
    assert!(!window.output().contains("b2xk"), "a copy from before the window opened was replayed");
}

#[cfg(unix)]
#[test]
fn a_mark_stays_until_the_session_is_opened() {
    let server = TestServer::new();
    server.run(&["new", "later", "--", "/bin/sh", "-c", "sleep 30"]);
    server.run(&["mark", "later"]);
    assert!(server.run(&["ls"]).contains("MARKED"));
    server.run(&["unmark", "later"]);
    assert!(!server.run(&["ls"]).contains("MARKED"));

    server.run(&["mark", "later"]);
    let _window = Window::open(&server, &["attach", "later"]);
    server.wait_for(&["ls"], "Attached");
    assert!(!server.run(&["ls"]).contains("MARKED"));
}

#[cfg(unix)]
#[test]
fn a_finished_turn_stays_done_until_the_user_responds() {
    let server = TestServer::new();
    server.run(&["new", "a", "--", "/bin/sh", "-c", "echo FIRST; sleep 30"]);
    server.run(&["new", "b", "--", "/bin/sh", "-c", "\"$SHELLKEEP_EXE\" report done; echo SECOND; sleep 30"]);
    server.wait_for(&["ls"], "Done");

    // Preview the session, open it, scroll it, and go back to the sidebar.
    let mut dashboard = Window::open(&server, &[]);
    dashboard.wait_for_output("FIRST");
    dashboard.press(b"\x1b[B");
    dashboard.wait_for_output("SECOND");
    assert!(server.run(&["ls"]).contains("Done"));
    dashboard.press(b"\r");
    server.wait_for(&["ls"], "Attached");
    dashboard.press(b"\x1b[5;2~\x1b[<64;60;5M");
    thread::sleep(Duration::from_millis(300));
    dashboard.press(b"\x07");
    server.wait_for(&["ls"], "Done              Detached");

    dashboard.press(b"\r");
    server.wait_for(&["ls"], "Attached");
    dashboard.press(b"x");
    server.wait_for(&["ls"], "Idle");
}

/// The names in `yd ls`, from top to bottom.
#[cfg(unix)]
fn listed(server: &TestServer) -> Vec<String> {
    let listing = server.run(&["ls"]);
    listing.lines().skip(1).filter_map(|line| Some(line.split_whitespace().next()?.to_owned())).collect()
}

#[cfg(unix)]
fn wait_for_order(server: &TestServer, names: &[&str]) {
    let start = Instant::now();
    while listed(server) != names {
        assert!(start.elapsed() < Duration::from_secs(8), "expected {names:?}, got {:?}", listed(server));
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(unix)]
#[test]
fn sessions_can_be_moved_in_the_list() {
    let server = TestServer::new();
    for name in ["c", "a", "b"] {
        server.run(&["new", name, "--", "/bin/sh", "-c", "sleep 30"]);
    }
    assert_eq!(listed(&server), ["a", "b", "c"]);

    // The cursor starts on the first session and stays on it as it moves.
    let mut dashboard = Window::open(&server, &[]);
    dashboard.wait_for_output("Shift+↑/↓ Move");
    dashboard.press(b"\x1b[1;2B");
    wait_for_order(&server, &["b", "a", "c"]);
    dashboard.press(b"J");
    wait_for_order(&server, &["b", "c", "a"]);
    dashboard.press(b"\x1b[1;2A");
    wait_for_order(&server, &["b", "a", "c"]);
    dashboard.press(b"KK");
    wait_for_order(&server, &["a", "b", "c"]);

    // Drag the first session onto the last one. Each takes three rows and a gap, from the third row.
    dashboard.press(b"\x1b[<0;5;3M\x1b[<32;5;11M");
    wait_for_order(&server, &["b", "c", "a"]);
    // The pointer may leave the sidebar, and after the release it holds nothing.
    dashboard.press(b"\x1b[<32;60;7M");
    wait_for_order(&server, &["b", "a", "c"]);
    dashboard.press(b"\x1b[<0;60;7m\x1b[<32;5;3M");
    thread::sleep(Duration::from_millis(300));
    assert_eq!(listed(&server), ["b", "a", "c"]);
    // Dragging doesn't open the session. A click does.
    assert!(!server.run(&["ls"]).contains("Attached"));
    dashboard.press(b"\x1b[<0;5;11M\x1b[<0;5;11m");
    let listing = server.wait_for(&["ls"], "Attached");
    assert!(listing.lines().any(|line| line.starts_with("c ") && line.contains("Attached")), "{listing}");

    // New sessions go last, also when they reuse a name.
    server.run(&["close", "b"]);
    server.run(&["new", "b", "--", "/bin/sh", "-c", "sleep 30"]);
    server.run(&["new", "0", "--", "/bin/sh", "-c", "sleep 30"]);
    assert_eq!(listed(&server), ["a", "c", "b", "0"]);
}

#[cfg(target_os = "linux")]
#[test]
fn restored_sessions_keep_their_order() {
    let server = TestServer::new();
    // TTYard names these, so only their folders tell them apart once they have new names.
    let folders = ["one", "two", "three"].map(|name| {
        let folder = server.state.path().join(name);
        fs::create_dir(&folder).unwrap();
        folder
    });
    for folder in &folders {
        server.run(&["new", "--cwd", folder.to_str().unwrap(), "--", "/bin/sh", "-c", "pwd; sleep 30"]);
    }
    let mut dashboard = Window::open(&server, &[]);
    dashboard.wait_for_output("Shift+↑/↓ Move");
    dashboard.press(b"JJ");
    wait_for_order(&server, &["shell-2", "shell-3", "shell-1"]);
    let saved = server.state.path().join("sessions.json");
    let start = Instant::now();
    loop {
        let contents = fs::read_to_string(&saved).unwrap_or_default();
        let places = folders.each_ref().map(|folder| contents.find(&format!("\"{}\"", folder.display())));
        if let [Some(one), Some(two), Some(three)] = places
            && two < three
            && three < one
        {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(8), "the order was not saved: {contents}");
        thread::sleep(Duration::from_millis(50));
    }

    drop(dashboard);
    kill_server(&server);
    server.run(&["restore"]);
    assert_eq!(listed(&server), ["shell-1", "shell-2", "shell-3"]);
    server.wait_for(&["peek", "shell-1"], "/two");
    server.wait_for(&["peek", "shell-2"], "/three");
    server.wait_for(&["peek", "shell-3"], "/one");
}

#[cfg(target_os = "linux")]
#[test]
fn sessions_of_a_server_that_died_can_be_restored() {
    // A stand-in for Claude that shows its arguments and folder.
    let bin = tempfile::Builder::new().prefix("ttyard-bin-").tempdir().unwrap();
    let claude = bin.path().join("claude");
    write_script(
        &claude,
        "#!/bin/sh\nif [ \"$1\" = agents ]; then echo '[]'; exit 0; fi\necho \"FAKE CLAUDE $* IN $(pwd)\"\nsleep 30\n",
    );
    let project = tempfile::Builder::new().prefix("ttyard-project-").tempdir().unwrap();
    let project = project.path().canonicalize().unwrap();
    let mut server = TestServer::new();
    server.path = Some(bin.path().to_path_buf());

    // Start a shell, then Claude inside it, the way people usually do.
    server.run(&["new", "--cwd", project.to_str().unwrap(), "--", "/bin/sh"]);
    let mut window = Window::open(&server, &["attach", "shell-1"]);
    server.wait_for(&["ls"], "Attached");
    window.press(b"claude --model opus\r");
    server.wait_for(&["peek", "shell-1"], "FAKE CLAUDE --model opus");
    let saved = server.state.path().join("sessions.json");
    let start = Instant::now();
    while !fs::read_to_string(&saved).unwrap_or_default().contains("claude --continue") {
        assert!(start.elapsed() < Duration::from_secs(8), "the session was not saved");
        thread::sleep(Duration::from_millis(50));
    }

    kill_server(&server);
    drop(window);
    assert!(server.run(&["ls"]).contains("No sessions"));
    let restored = server.run(&["restore"]);
    assert_eq!(restored.trim(), "shell-1");
    let screen = server.wait_for(&["peek", "shell-1"], "FAKE CLAUDE --continue");
    assert!(screen.contains(&format!("IN {}", project.display())), "{screen}");
    assert!(server.run(&["restore"]).contains("No sessions to restore"));
}

/// Claude lists only the sessions in its own config folder, which `CLAUDE_CONFIG_DIR` can move.
#[cfg(target_os = "linux")]
#[test]
fn claude_status_comes_from_its_own_config_folder() {
    let bin = tempfile::Builder::new().prefix("ttyard-bin-").tempdir().unwrap();
    let config = tempfile::Builder::new().prefix("ttyard-claude-").tempdir().unwrap();
    let claude = bin.path().join("claude");
    // The stand-in registers itself in its config folder, like Claude, and reports itself busy.
    write_script(
        &claude,
        "#!/bin/sh\n\
         if [ \"$1\" = agents ]; then\n\
           if [ -f \"$CLAUDE_CONFIG_DIR/pid\" ]; then echo \"[{\\\"pid\\\":$(cat \"$CLAUDE_CONFIG_DIR/pid\"),\\\"status\\\":\\\"busy\\\"}]\"; else echo '[]'; fi\n\
           exit 0\n\
         fi\n\
         echo $$ > \"$CLAUDE_CONFIG_DIR/pid\"\n\
         while :; do echo working; sleep 0.5; done\n",
    );
    let mut server = TestServer::new();
    server.path = Some(bin.path().to_path_buf());
    let program = format!("CLAUDE_CONFIG_DIR='{}' claude", config.path().display());
    server.run(&["new", "work", "--", "/bin/sh", "-c", &program]);
    let listing = server.wait_for(&["ls"], "Working");
    assert!(listing.lines().any(|line| line.starts_with("work") && line.contains("Claude Code")), "{listing}");
}

#[cfg(target_os = "linux")]
#[test]
fn agy_status_follows_its_terminal_screen_and_restores_with_continue() {
    let bin = tempfile::Builder::new().prefix("ttyard-bin-").tempdir().unwrap();
    let agy = bin.path().join("agy");
    write_script(
        &agy,
        "#!/bin/sh\n\
         if [ \"$1\" = --continue ]; then\n\
           echo \"RESTORED AGY $*\"\n\
           sleep 30\n\
         fi\n\
         printf '\\033[2J\\033[H⣻  Working on task... 2s\\r\\n──────────\\r\\n>\\r\\n──────────\\r\\nesc to cancel\\r\\n'\n\
         while [ ! -f \"$SHELLKEEP_TEST_CONTINUE.wait\" ]; do sleep 0.05; done\n\
         printf '\\033[2J\\033[HDo you want to proceed?\\r\\n> Allow once\\r\\n  Deny\\r\\n'\n\
         while [ ! -f \"$SHELLKEEP_TEST_CONTINUE.done\" ]; do sleep 0.05; done\n\
         printf '\\033[2J\\033[HAll set.\\r\\n──────────\\r\\n>\\r\\n──────────\\r\\n? for shortcuts\\r\\n'\n\
         sleep 30\n",
    );
    let mut server = TestServer::new();
    server.path = Some(bin.path().to_path_buf());
    server.run(&["new", "antigrav", "--", "/bin/sh"]);
    let mut window = Window::open(&server, &["attach", "antigrav"]);
    server.wait_for(&["ls"], "Attached");
    window.press(b"agy -i 'hello'\r");

    let working = server.wait_for(&["ls"], "Working");
    assert!(working.lines().any(|line| line.starts_with("antigrav") && line.contains("Antigravity")), "{working}");

    fs::write(server.state.path().join("continue.wait"), []).unwrap();
    let waiting = server.wait_for(&["ls"], "Waiting for you");
    assert!(waiting.lines().any(|line| line.starts_with("antigrav") && line.contains("Antigravity")), "{waiting}");

    fs::write(server.state.path().join("continue.done"), []).unwrap();
    let done = server.wait_for(&["ls"], "Done");
    assert!(done.lines().any(|line| line.starts_with("antigrav") && line.contains("Antigravity")), "{done}");

    // Typing acknowledges DONE -> Idle.
    window.press(b"x");
    server.wait_for(&["ls"], "Idle");

    // Restoring after an unexpected server stop runs `agy --continue`.
    let saved = server.state.path().join("sessions.json");
    let start = Instant::now();
    while !fs::read_to_string(&saved).unwrap_or_default().contains("agy --continue") {
        assert!(start.elapsed() < Duration::from_secs(8), "agy restore command was not saved");
        thread::sleep(Duration::from_millis(50));
    }
    drop(window);
    kill_server(&server);
    server.run(&["restore"]);
    server.wait_for(&["peek", "antigrav"], "RESTORED AGY --continue");
}

#[cfg(target_os = "linux")]
fn kill_server(server: &TestServer) {
    let marker = format!("SHELLKEEP_STATE_DIR={}", server.state.path().display());
    let pid = fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<i32>().ok())
        .find(|pid| {
            let cmdline = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let environ = fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
            cmdline.split(|byte| *byte == 0).any(|arg| arg == b"__serve")
                && environ.split(|byte| *byte == 0).any(|entry| entry == marker.as_bytes())
        })
        .expect("find the test server");
    unsafe { libc::kill(pid, libc::SIGKILL) };
    let start = Instant::now();
    while fs::metadata(format!("/proc/{pid}")).is_ok() {
        assert!(start.elapsed() < Duration::from_secs(5), "the server is still running");
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn clients_keep_working_after_the_binary_is_upgraded() {
    let bin = tempfile::Builder::new().prefix("ttyard-bin-").tempdir().unwrap();
    let exe = bin.path().join("yd");
    copy_program(env!("CARGO_BIN_EXE_yd"), &exe);
    let server = TestServer::with_executable(exe.clone());
    server.run(&["new", "before", "--", "/bin/sh", "-c", "sleep 30"]);
    let mut dashboard = Window::open(&server, &[]);

    // Installing a new build renames a new file over the one the server runs from.
    let next = bin.path().join("yd.next");
    copy_program(env!("CARGO_BIN_EXE_yd"), &next);
    fs::rename(&next, &exe).unwrap();

    let report = "\"$SHELLKEEP_EXE\" report working; sleep 30";
    server.run(&["new", "after", "--", "/bin/sh", "-c", report]);
    let listing = server.wait_for(&["ls"], "Working");
    assert!(listing.lines().any(|line| line.starts_with("after") && line.contains("Working")));

    // A dashboard that was open during the upgrade can start the next server.
    server.run(&["close", "before"]);
    server.run(&["close", "after"]);
    server.run(&["stop"]);
    dashboard.press(b"n");
    server.wait_for(&["ls"], "shell-1");
    assert!(dashboard.is_open(), "{}", dashboard.output());
}
