use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};

struct TestServer {
    state: tempfile::TempDir,
}

impl TestServer {
    fn command(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yd"))
            .args(args)
            .env("SHELLKEEP_STATE_DIR", self.state.path())
            .env("SHELLKEEP_TEST_CONTINUE", self.signal_path())
            .output()
            .expect("run yd")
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
        let _ = self.command(&["close", "shell"]);
        let _ = self.command(&["close", "agent"]);
        let _ = self.command(&["close", "finished"]);
        let _ = self.command(&["stop"]);
    }
}

#[test]
fn detached_shells_keep_output_and_agent_state() {
    let server = TestServer {
        state: tempfile::Builder::new().prefix("ttyard-").tempdir().unwrap(),
    };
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
