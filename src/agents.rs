use anyhow::{Result, ensure};
use serde_json::{Map, json};
use std::{collections::HashMap, ffi::OsStr};
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub fn agent_name(command: &str) -> Option<&'static str> {
    let name = command.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    let stem = name
        .rsplit_once('.')
        .filter(|(_, extension)| matches!(*extension, "exe" | "cmd" | "ps1" | "js" | "mjs" | "py"))
        .map_or(name.as_str(), |(stem, _)| stem);
    match stem {
        "claude" | "claude-code" => Some("Claude Code"),
        "codex" => Some("Codex"),
        "gemini" | "gemini-cli" => Some("Gemini CLI"),
        "opencode" => Some("OpenCode"),
        "copilot" => Some("GitHub Copilot"),
        "aider" => Some("Aider"),
        "qwen" | "qwen-code" => Some("Qwen Code"),
        _ => None,
    }
}

pub fn claude_command(mut args: Vec<String>) -> Result<Vec<String>> {
    ensure!(
        !args.iter().any(|arg| arg == "--settings" || arg.starts_with("--settings=")),
        "use ty new NAME -- claude --settings ... to provide your own settings file"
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
}

impl AgentProcesses {
    pub fn detect(&mut self, roots: &[u32]) -> HashMap<u32, &'static str> {
        if self.system.is_none() {
            self.system = System::new().ok();
        }
        let Some(system) = self.system.as_mut() else {
            return HashMap::new();
        };
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );

        let mut descendants = HashMap::<Pid, Vec<Pid>>::new();
        for (pid, process) in system.processes() {
            if let Some(parent) = process.parent().and_then(|pid| system.process(pid)) {
                if parent.start_time() <= process.start_time() && parent.pid() != *pid {
                    descendants.entry(parent.pid()).or_default().push(*pid);
                }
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
        let wrappers: Vec<_> = trees
            .iter()
            .flat_map(|(_, pids)| pids)
            .copied()
            .filter(|pid| system.process(*pid).is_some_and(is_wrapper))
            .collect();
        if !wrappers.is_empty() {
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&wrappers),
                false,
                ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet),
            );
        }

        trees
            .into_iter()
            .filter_map(|(root, pids)| {
                let agent = pids.iter().filter_map(|pid| system.process(*pid)).find_map(process_agent)?;
                Some((root, agent))
            })
            .collect()
    }
}

fn is_wrapper(process: &Process) -> bool {
    let name = process.name().to_string_lossy().to_ascii_lowercase();
    let stem = name.strip_suffix(".exe").unwrap_or(&name);
    matches!(stem, "node" | "nodejs" | "bun" | "python" | "python3")
}

fn process_agent(process: &Process) -> Option<&'static str> {
    agent_name(process.name().to_str()?).or_else(|| {
        if !is_wrapper(process) {
            return None;
        }
        let args = process.cmd();
        if args.get(1).and_then(|arg| arg.to_str()) == Some("-m") {
            return args.get(2)?.to_str().and_then(agent_name);
        }
        let script = args.iter().skip(1).find(|arg| !arg.to_string_lossy().starts_with('-'))?;
        script_agent(script)
    })
}

fn script_agent(script: &OsStr) -> Option<&'static str> {
    let path = script.to_str()?.replace('\\', "/").to_ascii_lowercase();
    agent_name(&path).or_else(|| {
        [
            ("/@anthropic-ai/claude-code/", "Claude Code"),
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
