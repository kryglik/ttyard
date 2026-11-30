use crate::{
    agents::DetectedAgent,
    protocol::AgentState,
};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    env,
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const QUERY_INTERVAL: Duration = Duration::from_secs(3);
const QUERY_TIMEOUT: Duration = Duration::from_secs(8);
const QUERY_BACKOFF: Duration = Duration::from_secs(30);
const MAX_RESPONSE: u64 = 1024 * 1024;

#[derive(Default)]
pub struct Activity {
    state: Option<AgentState>,
    turn: Turn,
}

#[derive(Default, PartialEq)]
enum Turn {
    #[default]
    Idle,
    Working,
    Done,
}

impl Activity {
    pub fn observe(&mut self, state: Option<AgentState>) {
        match state {
            Some(AgentState::Working) => self.turn = Turn::Working,
            Some(AgentState::Idle) if self.turn == Turn::Working => self.turn = Turn::Done,
            _ => {}
        }
        if state.is_some() || self.state != Some(AgentState::Idle) {
            self.state = state;
        }
    }

    pub fn state(&self) -> Option<AgentState> {
        if self.turn == Turn::Done && matches!(self.state, None | Some(AgentState::Idle)) {
            Some(AgentState::Done)
        } else {
            self.state
        }
    }

    pub fn acknowledge(&mut self) {
        if self.turn == Turn::Done {
            self.turn = Turn::Idle;
            self.state = self.state.or(Some(AgentState::Idle));
        }
    }
}

#[derive(Default)]
pub struct StatusMonitor {
    queries: Vec<StatusQuery>,
    next_query: Option<Instant>,
    last_query: Option<Instant>,
    states: HashMap<DetectedAgent, AgentState>,
    conversations: HashMap<DetectedAgent, String>,
}

impl StatusMonitor {
    /// `agents` lists Claude processes with their `CLAUDE_CONFIG_DIR`, since Claude lists only the
    /// sessions that share its config folder. `last_output` is the latest output from any of them.
    pub fn update(&mut self, agents: &[(DetectedAgent, Option<String>)], last_output: Option<Instant>, state_dir: &Path) {
        if agents.is_empty() {
            *self = Self::default();
            return;
        }

        if !self.queries.is_empty() {
            let now = Instant::now();
            if self.queries.iter_mut().any(|query| matches!(query.child.try_wait(), Ok(None)) && now < query.deadline) {
                return;
            }
            let mut answered = false;
            self.states.clear();
            for mut query in self.queries.drain(..) {
                let finished = matches!(query.child.try_wait(), Ok(Some(status)) if status.success());
                let Some(listed) = finished.then(|| query.read().ok()).flatten() else {
                    continue;
                };
                answered = true;
                for (agent, listed) in listed {
                    if let Some(state) = listed.state {
                        self.states.insert(agent, state);
                    }
                    if let Some(id) = listed.conversation {
                        self.conversations.insert(agent, id);
                    }
                }
            }
            self.conversations.retain(|agent, _| agents.iter().any(|(running, _)| running == agent));
            self.next_query = Some(now + if answered { QUERY_INTERVAL } else { QUERY_BACKOFF });
        } else if self.next_query.is_none_or(|time| Instant::now() >= time)
            && self.query_is_stale(last_output)
        {
            let mut folders = BTreeMap::<Option<&str>, Vec<DetectedAgent>>::new();
            for (agent, folder) in agents {
                folders.entry(folder.as_deref()).or_default().push(*agent);
            }
            self.queries = folders
                .into_iter()
                .filter_map(|(folder, agents)| StatusQuery::start(agents, folder, state_dir).ok())
                .collect();
            self.last_query = Some(Instant::now());
            self.next_query = Some(Instant::now() + QUERY_BACKOFF);
        }
    }

    pub fn state(&self, agent: DetectedAgent) -> Option<AgentState> {
        self.states.get(&agent).copied()
    }

    /// The conversation a Claude process has open, from the last query that listed it.
    pub fn conversation(&self, agent: DetectedAgent) -> Option<&str> {
        self.conversations.get(&agent).map(String::as_str)
    }

    /// Each query starts a new Claude process, which uses about 0.15 s of CPU.
    /// Claude redraws its terminal whenever its state changes, so a silent terminal keeps its last state.
    fn query_is_stale(&self, last_output: Option<Instant>) -> bool {
        self.last_query
            .is_none_or(|query| last_output.is_some_and(|output| output > query))
    }
}

struct StatusQuery {
    child: Child,
    output: File,
    agents: Vec<DetectedAgent>,
    deadline: Instant,
}

impl StatusQuery {
    fn start(agents: Vec<DetectedAgent>, config_dir: Option<&str>, state_dir: &Path) -> Result<Self> {
        #[cfg(windows)]
        let names = ["claude.exe", "claude.cmd", "claude.bat"];
        #[cfg(unix)]
        let names = ["claude"];
        let paths = env::var_os("PATH").unwrap_or_default();
        let program = env::split_paths(&paths)
            .filter(|dir| dir.is_absolute())
            .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
            .find(|path| path.is_file())
            .context("find Claude on PATH")?;

        // Anonymous output avoids blocking the process watcher on a full pipe.
        let output = tempfile::tempfile()?;
        let mut command = Command::new(program);
        command
            .args(["agents", "--json"])
            .current_dir(state_dir)
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .stdin(Stdio::null())
            .stdout(output.try_clone()?)
            .stderr(Stdio::null());
        match config_dir {
            Some(dir) => command.env("CLAUDE_CONFIG_DIR", dir),
            None => command.env_remove("CLAUDE_CONFIG_DIR"),
        };
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        Ok(Self {
            child: command.spawn()?,
            output,
            agents,
            deadline: Instant::now() + QUERY_TIMEOUT,
        })
    }

    fn read(&mut self) -> Result<HashMap<DetectedAgent, Listed>> {
        self.output.seek(SeekFrom::Start(0))?;
        read_states(
            BufReader::new((&mut self.output).take(MAX_RESPONSE)),
            &self.agents,
        )
    }
}

impl Drop for StatusQuery {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[derive(Debug, PartialEq)]
struct Listed {
    state: Option<AgentState>,
    conversation: Option<String>,
}

#[derive(Deserialize)]
struct ListedSession {
    pid: Option<u32>,
    status: Option<String>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
}

fn read_states(reader: impl Read, agents: &[DetectedAgent]) -> Result<HashMap<DetectedAgent, Listed>> {
    let listed: Vec<ListedSession> = serde_json::from_reader(reader)?;
    let mut by_pid: HashMap<_, _> = listed
        .into_iter()
        .filter_map(|session| {
            // Claude reports an idle session with background shells as busy.
            let state = match session.status.as_deref() {
                Some("busy") => Some(AgentState::Working),
                Some("waiting") => Some(AgentState::Waiting),
                Some("idle") => Some(AgentState::Idle),
                _ => None,
            };
            let conversation = session.session_id.filter(|id| {
                !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            });
            Some((session.pid?, Listed { state, conversation }))
        })
        .collect();
    Ok(agents
        .iter()
        .filter_map(|agent| Some((*agent, by_pid.remove(&agent.pid)?)))
        .collect())
}

/// A footer item such as "1 shell" or "2 shells".
fn is_shell_count(item: &str) -> bool {
    item.split_once(' ').is_some_and(|(count, noun)| {
        !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit()) && matches!(noun, "shell" | "shells")
    })
}

pub fn screen_state(screen: &vt100::Screen) -> Option<AgentState> {
    let contents = screen.contents();
    let lines: Vec<_> = contents
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(20)
        .collect();
    let mut prompt = false;
    let mut choice = false;
    let mut dialog = false;
    let mut selector = false;
    let mut working = false;
    let mut footer = false;
    for (index, line) in lines.iter().enumerate() {
        if let Some(selected) = line.strip_prefix('❯') {
            prompt = true;
            choice |= selected
                .trim_start()
                .split_once('.')
                .is_some_and(|(number, _)| {
                    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                });
        }
        dialog |= line.starts_with("Choose the text style")
            || line.starts_with("Select login method")
            || line.starts_with("Do you want to proceed?")
            || line.starts_with("Would you like to proceed?")
            || line.contains("trust this folder");
        if index < 8 {
            // Newer footers add items after this one, such as "2 shells · ↓ to manage".
            // Claude counts background shells as busy too, since it continues when they finish.
            working |= line
                .split(" · ")
                .map(|item| item.trim_end_matches(')'))
                .any(|item| item.ends_with("esc to interrupt") || is_shell_count(item));
            footer |= line.ends_with("? for shortcuts") || line.contains("(shift+tab to cycle)");
            selector |= line.contains("Enter to select") && line.contains("Esc to cancel");
        }
    }
    let input_box = lines[..lines.len().min(8)].windows(3).any(|rows| {
        rows[0].starts_with("──") && rows[1].starts_with('❯') && rows[2].starts_with("──")
    });
    if (choice && dialog) || (prompt && selector) {
        Some(AgentState::Waiting)
    } else if prompt && working {
        Some(AgentState::Working)
    } else if input_box || (prompt && footer) {
        Some(AgentState::Idle)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::CLAUDE_CODE;

    #[test]
    fn completion_waits_for_acknowledgement() {
        let mut activity = Activity::default();
        activity.observe(Some(AgentState::Waiting));
        activity.observe(Some(AgentState::Idle));
        assert_eq!(activity.state(), Some(AgentState::Idle));

        activity.observe(Some(AgentState::Working));
        activity.acknowledge();
        activity.observe(Some(AgentState::Waiting));
        activity.observe(None);
        activity.observe(Some(AgentState::Idle));
        assert_eq!(activity.state(), Some(AgentState::Done));

        activity.observe(Some(AgentState::Idle));
        activity.observe(None);
        assert_eq!(activity.state(), Some(AgentState::Done));
        activity.acknowledge();
        activity.observe(Some(AgentState::Idle));
        assert_eq!(activity.state(), Some(AgentState::Idle));

        activity.observe(Some(AgentState::Working));
        activity.observe(Some(AgentState::Idle));
        assert_eq!(activity.state(), Some(AgentState::Done));
    }

    #[test]
    fn asks_claude_again_only_after_new_output() {
        let mut monitor = StatusMonitor::default();
        assert!(monitor.query_is_stale(None));
        let query = Instant::now();
        monitor.last_query = Some(query);
        assert!(!monitor.query_is_stale(None));
        assert!(!monitor.query_is_stale(Some(query - Duration::from_millis(1))));
        assert!(monitor.query_is_stale(Some(query + Duration::from_millis(1))));
    }

    #[test]
    fn uses_reported_status_for_only_the_detected_processes() {
        let agents = [47, 48, 49, 50].map(|pid| DetectedAgent {
            name: CLAUDE_CODE,
            pid,
            start_time: 1,
        });
        let states = read_states(
            br#"[
                {"pid":47,"status":"waiting","waitingFor":"permission prompt"},
                {"pid":48,"status":"busy","sessionId":"0c4e-11"},
                {"pid":49,"status":"idle"},
                {"pid":50,"status":"unknown"},
                {"pid":51,"status":"idle"},
                {"kind":"background","state":"done"}
            ]"#
            .as_slice(),
            &agents,
        )
        .unwrap();
        let state = |agent| states.get(agent).and_then(|listed: &Listed| listed.state);
        assert_eq!(states.len(), 4);
        assert_eq!(state(&agents[0]), Some(AgentState::Waiting));
        assert_eq!(state(&agents[1]), Some(AgentState::Working));
        assert_eq!(state(&agents[2]), Some(AgentState::Idle));
        assert_eq!(state(&agents[3]), None);
        let replaced = DetectedAgent {
            start_time: 2,
            ..agents[0]
        };
        assert_eq!(states.get(&replaced), None);
        assert_eq!(states[&agents[1]].conversation.as_deref(), Some("0c4e-11"));
        assert!(read_states(b"invalid".as_slice(), &agents).is_err());
    }

    #[test]
    fn recognizes_activity_in_older_claude_screens() {
        let cases = [
            (
                "✻ Thinking… (esc to interrupt)\r\n──────────\r\n❯\r\n──────────",
                Some(AgentState::Working),
            ),
            (
                "Do you want to proceed?\r\n❯ 1. Yes\r\n  2. No\r\n",
                Some(AgentState::Waiting),
            ),
            (
                "Choose the text style that looks best with your terminal\r\n❯ 1. Dark mode",
                Some(AgentState::Waiting),
            ),
            (
                "❯ Use a local checkout\r\n  Enter to select · Esc to cancel",
                Some(AgentState::Waiting),
            ),
            (
                "──────────\r\n❯\r\n──────────\r\n  ? for shortcuts",
                Some(AgentState::Idle),
            ),
            (
                "──────────\r\n❯ text in the composer\r\n──────────",
                Some(AgentState::Idle),
            ),
            (
                "* Unfurling… (15m 6s · ↓ 77.5k tokens)\r\n──────────\r\n❯\r\n──────────\r\n\
                  ⏵⏵ auto mode on · 2 shells · esc to interrupt · ↓ to manage",
                Some(AgentState::Working),
            ),
            (
                "✻ Cogitated for 1m 1s · done 8:53 · 1 shell still running\r\n──────────\r\n❯\r\n──────────\r\n\
                  ⏵⏵ auto mode on · 1 shell · ↓ to manage",
                Some(AgentState::Working),
            ),
            ("Installing dependencies…", None),
        ];
        for (text, expected) in cases {
            let mut parser = vt100::Parser::default();
            parser.process(text.as_bytes());
            assert_eq!(screen_state(parser.screen()), expected, "{text:?}");
        }
    }
}
