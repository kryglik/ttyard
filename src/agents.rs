use anyhow::{Result, ensure};
use serde_json::{Map, json};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub const CLAUDE_CODE: &str = "Claude Code";
pub const ANTIGRAVITY: &str = "Antigravity";

pub fn agent_name(command: &str) -> Option<&'static str> {
    let mut components = command.rsplit(['/', '\\']);
    let name = components.next()?.to_ascii_lowercase();
    let stem = name
        .rsplit_once('.')
        .filter(|(_, extension)| matches!(*extension, "exe" | "cmd" | "ps1" | "js" | "mjs" | "py"))
        .map_or(name.as_str(), |(stem, _)| stem);
    match stem {
        "claude" | "claude-code" => Some(CLAUDE_CODE),
        "agy" | "antigravity" | "antigravity-cli" => Some(ANTIGRAVITY),
        "codex" => Some("Codex"),
        "gemini" | "gemini-cli" => Some("Gemini CLI"),
        "opencode" => Some("OpenCode"),
        "copilot" => Some("GitHub Copilot"),
        "aider" => Some("Aider"),
        "qwen" | "qwen-code" => Some("Qwen Code"),
        // The native installer can run a versioned binary through the claude symlink.
        _ if is_version_name(stem)
            && components.next().is_some_and(|part| part.eq_ignore_ascii_case("versions"))
            && components.next().is_some_and(|part| part.eq_ignore_ascii_case("claude")) =>
        {
            Some(CLAUDE_CODE)
        }
        _ => None,
    }
}

fn is_version_name(name: &str) -> bool {
    let stem = name.strip_suffix(".exe").unwrap_or(name);
    let version = stem.split('-').next().unwrap_or(stem);
    version.split('.').count() == 3
        && version.split('.').all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

pub fn claude_command(mut args: Vec<String>) -> Result<Vec<String>> {
    ensure!(
        !args.iter().any(|arg| arg == "--settings" || arg.starts_with("--settings=")),
        "use yd new NAME -- claude --settings ... to provide your own settings file"
    );
    let events = [
        ("SessionStart", "", "idle"),
        ("UserPromptSubmit", "", "working"),
        ("PreToolUse", "", "working"),
        ("PermissionRequest", "", "waiting"),
        ("Notification", "permission_prompt|elicitation_dialog", "waiting"),
        ("PostToolUse", "", "working"),
        ("PostToolUseFailure", "", "working"),
        ("Stop", "", "done"),
        ("StopFailure", "", "error"),
    ];
    let hooks: Map<_, _> = events
        .into_iter()
        .map(|(event, matcher, status)| {
            #[cfg(windows)]
            let command = json!({
                "type": "command",
                "shell": "powershell",
                "command": format!("& $env:SHELLKEEP_EXE __hook {status}"),
                "timeout": 2
            });
            #[cfg(unix)]
            let command = json!({
                "type": "command",
                "command": format!("\"$SHELLKEEP_EXE\" __hook {status}"),
                "timeout": 2
            });
            (event.to_string(), json!([{ "matcher": matcher, "hooks": [command] }]))
        })
        .collect();
    let mut command = vec!["claude".into(), "--settings".into(), json!({ "hooks": hooks }).to_string()];
    command.append(&mut args);
    Ok(command)
}

#[derive(Default)]
pub struct AgentProcesses {
    system: Option<System>,
    cwds: HashMap<u32, PathBuf>,
    commands: HashMap<DetectedAgent, AgentCommand>,
}

/// How an agent process was started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentCommand {
    pub argv: Vec<String>,
    /// Claude keeps its settings and its list of sessions here instead of `~/.claude`.
    pub claude_config_dir: Option<String>,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct DetectedAgent {
    pub name: &'static str,
    pub pid: u32,
    pub start_time: u64,
}

impl AgentProcesses {
    pub fn detect(&mut self, roots: &[u32]) -> HashMap<u32, DetectedAgent> {
        self.cwds.clear();
        if roots.is_empty() {
            return HashMap::new();
        }
        #[cfg(target_os = "linux")]
        if procfs::available() {
            let mut agents = HashMap::new();
            for &root in roots {
                if let Some(cwd) = procfs::cwd(root) {
                    self.cwds.insert(root, cwd);
                }
                if let Some(agent) = procfs::find_agent(root) {
                    agents.insert(root, agent);
                }
            }
            return agents;
        }
        self.detect_with_sysinfo(roots)
    }

    pub fn cwd(&self, pid: u32) -> Option<&Path> {
        self.cwds.get(&pid).map(PathBuf::as_path)
    }

    /// Reads an agent's command once and keeps it while the process runs. Only Linux can read
    /// another process's environment cheaply, so other systems return `None`.
    pub fn command(&mut self, agent: DetectedAgent) -> Option<&AgentCommand> {
        // A process that is just starting has its name before its arguments, so try again later.
        #[cfg(target_os = "linux")]
        if !self.commands.contains_key(&agent)
            && let Some(command) = procfs::command(agent.pid)
        {
            self.commands.insert(agent, command);
        }
        self.commands.get(&agent)
    }

    /// Forgets the commands of agents that have exited.
    pub fn keep_commands(&mut self, agents: &[DetectedAgent]) {
        self.commands.retain(|agent, _| agents.contains(agent));
    }

    fn detect_with_sysinfo(&mut self, roots: &[u32]) -> HashMap<u32, DetectedAgent> {
        if self.system.is_none() {
            self.system = System::new().ok();
        }
        let Some(system) = self.system.as_mut() else {
            return HashMap::new();
        };
        // Threads would be listed as processes, which multiplies the work on every scan.
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().without_tasks(),
        );
        let root_pids: Vec<_> = roots.iter().copied().map(Pid::from_u32).collect();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&root_pids),
            false,
            ProcessRefreshKind::nothing().without_tasks().with_cwd(UpdateKind::Always),
        );
        for pid in &root_pids {
            if let Some(cwd) = system.process(*pid).and_then(Process::cwd) {
                self.cwds.insert(pid.as_u32(), cwd.to_path_buf());
            }
        }

        let mut descendants = HashMap::<Pid, Vec<Pid>>::new();
        for (pid, process) in system.processes() {
            if let Some(parent) = process.parent().and_then(|pid| system.process(pid))
                && parent.start_time() <= process.start_time()
                && parent.pid() != *pid
            {
                descendants.entry(parent.pid()).or_default().push(*pid);
            }
        }

        let trees: Vec<_> = roots
            .iter()
            .map(|root| {
                let mut pids = vec![Pid::from_u32(*root)];
                let mut index = 0;
                while index < pids.len() {
                    if let Some(children) = descendants.get(&pids[index]) {
                        pids.extend(children);
                    }
                    index += 1;
                }
                (*root, pids)
            })
            .collect();
        let candidates: Vec<_> = trees
            .iter()
            .flat_map(|(_, pids)| pids)
            .copied()
            .filter(|pid| {
                system
                    .process(*pid)
                    .is_some_and(|process| is_candidate(&process.name().to_string_lossy()))
            })
            .collect();
        if !candidates.is_empty() {
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&candidates),
                false,
                ProcessRefreshKind::nothing()
                    .without_tasks()
                    .with_cmd(UpdateKind::OnlyIfNotSet)
                    .with_exe(UpdateKind::OnlyIfNotSet),
            );
        }

        trees
            .into_iter()
            .filter_map(|(root, pids)| {
                pids.into_iter()
                    .filter_map(|pid| system.process(pid))
                    .find_map(|process| {
                        let agent = DetectedAgent {
                            name: process_agent(&process.name().to_string_lossy(), process.exe(), process.cmd())?,
                            pid: process.pid().as_u32(),
                            start_time: process.start_time(),
                        };
                        Some((root, agent))
                    })
            })
            .collect()
    }
}

/// Reads only the session process trees from /proc instead of every process on the machine.
#[cfg(target_os = "linux")]
mod procfs {
    use super::{DetectedAgent, is_candidate, process_agent};
    use std::{
        collections::VecDeque,
        ffi::OsString,
        fs,
        os::unix::ffi::OsStringExt,
        path::PathBuf,
        sync::OnceLock,
    };

    // Agents run close to the shell. The limit keeps a large build tree cheap to search.
    const MAX_VISITED: usize = 512;

    pub fn available() -> bool {
        static AVAILABLE: OnceLock<bool> = OnceLock::new();
        *AVAILABLE.get_or_init(|| fs::metadata("/proc/thread-self/children").is_ok())
    }

    pub fn cwd(pid: u32) -> Option<PathBuf> {
        fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }

    pub fn command(pid: u32) -> Option<super::AgentCommand> {
        let argv = cmdline(pid).into_iter().map(OsString::into_string).collect::<Result<Vec<_>, _>>().ok()?;
        let environment = fs::read(format!("/proc/{pid}/environ")).ok()?;
        let claude_config_dir = environment
            .split(|byte| *byte == 0)
            .find_map(|entry| entry.strip_prefix(b"CLAUDE_CONFIG_DIR="))
            .filter(|dir| !dir.is_empty())
            .and_then(|dir| String::from_utf8(dir.to_vec()).ok());
        (!argv.is_empty()).then_some(super::AgentCommand { argv, claude_config_dir })
    }

    /// Searches breadth first so the agent closest to the shell wins.
    pub fn find_agent(root: u32) -> Option<DetectedAgent> {
        let mut queue = VecDeque::from([root]);
        let mut visited = 0;
        while let Some(pid) = queue.pop_front() {
            visited += 1;
            if visited > MAX_VISITED {
                break;
            }
            let Some((name, start_time)) = stat(pid) else {
                continue;
            };
            let (exe, cmd) = if is_candidate(&name) {
                (fs::read_link(format!("/proc/{pid}/exe")).ok(), cmdline(pid))
            } else {
                (None, Vec::new())
            };
            if let Some(name) = process_agent(&name, exe.as_deref(), &cmd) {
                return Some(DetectedAgent { name, pid, start_time });
            }
            queue.extend(children(pid));
        }
        None
    }

    fn stat(pid: u32) -> Option<(String, u64)> {
        let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
        let stat = String::from_utf8_lossy(&stat);
        // The name is in parentheses and can itself contain spaces or parentheses.
        let (head, rest) = stat.rsplit_once(')')?;
        let name = head.split_once('(')?.1.to_string();
        // The fields after the name start with field 3. The start time is field 22.
        let start_time = rest.split_whitespace().nth(19)?.parse().ok()?;
        Some((name, start_time))
    }

    fn cmdline(pid: u32) -> Vec<OsString> {
        let Ok(bytes) = fs::read(format!("/proc/{pid}/cmdline")) else {
            return Vec::new();
        };
        let bytes = bytes.strip_suffix(&[0]).unwrap_or(&bytes);
        if bytes.is_empty() {
            return Vec::new();
        }
        bytes.split(|byte| *byte == 0).map(|arg| OsString::from_vec(arg.to_vec())).collect()
    }

    fn children(pid: u32) -> Vec<u32> {
        let Ok(tasks) = fs::read_dir(format!("/proc/{pid}/task")) else {
            return Vec::new();
        };
        // Any thread can start a child, so each thread keeps its own list.
        tasks
            .flatten()
            .filter_map(|task| fs::read_to_string(task.path().join("children")).ok())
            .flat_map(|list| list.split_whitespace().filter_map(|pid| pid.parse().ok()).collect::<Vec<_>>())
            .collect()
    }
}

fn is_wrapper(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let stem = name.strip_suffix(".exe").unwrap_or(&name);
    matches!(stem, "node" | "nodejs" | "bun" | "python" | "python3")
}

/// Only these processes need their command line and executable path to identify an agent.
fn is_candidate(name: &str) -> bool {
    is_wrapper(name) || is_version_name(&name.to_ascii_lowercase())
}

fn process_agent(name: &str, exe: Option<&Path>, cmd: &[OsString]) -> Option<&'static str> {
    agent_name(name)
        .or_else(|| exe.and_then(Path::to_str).and_then(agent_name))
        .or_else(|| {
            if !is_wrapper(name) {
                return cmd.first()?.to_str().and_then(agent_name);
            }
            if cmd.get(1).and_then(|arg| arg.to_str()) == Some("-m") {
                return cmd.get(2)?.to_str().and_then(agent_name);
            }
            let script = cmd.iter().skip(1).find(|arg| !arg.to_string_lossy().starts_with('-'))?;
            script_agent(script)
        })
}

fn script_agent(script: &OsStr) -> Option<&'static str> {
    let path = script.to_str()?.replace('\\', "/").to_ascii_lowercase();
    agent_name(&path).or_else(|| {
        [
            ("/@anthropic-ai/claude-code/", CLAUDE_CODE),
            ("/@openai/codex/", "Codex"),
            ("/@google/gemini-cli/", "Gemini CLI"),
            ("/@github/copilot/", "GitHub Copilot"),
            ("/@qwen-code/qwen-code/", "Qwen Code"),
            ("/opencode-ai/", "OpenCode"),
        ]
        .into_iter()
        .find_map(|(package, name)| path.contains(package).then_some(name))
    })
}

#[cfg(test)]
mod tests {
    use super::agent_name;

    #[test]
    fn recognizes_native_claude_install_paths() {
        assert_eq!(
            agent_name("/home/user/.local/share/claude/versions/2.1.330"),
            Some("Claude Code"),
        );
        assert_eq!(
            agent_name(r"C:\Users\User\.local\share\Claude\versions\2.1.330.EXE"),
            Some("Claude Code"),
        );
        assert_eq!(agent_name("/tools/other/versions/2.1.330"), None);
        assert_eq!(agent_name("/tools/claude/versions/helper"), None);
    }

    #[test]
    fn recognizes_antigravity_cli_names() {
        assert_eq!(agent_name("agy"), Some("Antigravity"));
        assert_eq!(agent_name("/home/user/.local/bin/agy"), Some("Antigravity"));
        assert_eq!(agent_name(r"C:\Users\User\.local\bin\agy.exe"), Some("Antigravity"));
        assert_eq!(agent_name("antigravity-cli"), Some("Antigravity"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn finds_an_agent_below_the_session_shell() {
        use super::AgentProcesses;
        use std::{
            fs,
            os::unix::{fs::PermissionsExt, process::CommandExt},
            process::Command,
            thread,
            time::{Duration, Instant},
        };

        let dir = tempfile::tempdir().unwrap();
        let agent = dir.path().join("claude");
        // A script keeps its own name as the process name while it runs.
        fs::write(&agent, "#!/bin/sh\nsleep 30\n").unwrap();
        fs::set_permissions(&agent, fs::Permissions::from_mode(0o755)).unwrap();
        // The shell stays the parent because it runs another command after the agent.
        let mut shell = Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("'{}' 30; true", agent.display()))
            .current_dir(dir.path())
            .process_group(0)
            .spawn()
            .unwrap();
        let root = shell.id();
        let mut processes = AgentProcesses::default();
        let deadline = Instant::now() + Duration::from_secs(5);
        let found = loop {
            if let Some(found) = processes.detect(&[root]).remove(&root) {
                break Some(found);
            }
            if Instant::now() > deadline {
                break None;
            }
            thread::sleep(Duration::from_millis(20));
        };
        let cwd = processes.cwd(root).map(|path| path.to_path_buf());
        // The shell leads its own process group, so this also ends the agent and its sleep.
        unsafe { libc::kill(-(root as i32), libc::SIGKILL) };
        let _ = shell.wait();

        let found = found.expect("the agent below the shell was not detected");
        assert_eq!(found.name, "Claude Code");
        assert_ne!(found.pid, root);
        assert_eq!(cwd.as_deref(), Some(dir.path().canonicalize().unwrap().as_path()));
    }
}
