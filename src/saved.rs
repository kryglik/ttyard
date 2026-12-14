//! Remembers where sessions ran and what they ran, so sessions lost with the server can start again.
//!
//! The running server keeps `sessions.json` up to date. A server that stops cleanly has no running
//! sessions left and removes it. If the server dies instead (a crash, a logout, or a reboot), the
//! file stays behind. The next server moves it to `previous-sessions.json`, and `yd restore` starts
//! those sessions again.

use crate::{agents, protocol};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSession {
    /// The name the user chose. Sessions named by TTYard get a new name when restored.
    pub name: Option<String>,
    pub cwd: PathBuf,
    /// The session's own program. Empty for the user's shell.
    pub command: Vec<String>,
    #[serde(default)]
    pub claude: bool,
    #[serde(default)]
    pub agent: Option<String>,
    /// The last program the user started inside the shell, typed again after restoring.
    #[serde(default)]
    pub typed: Option<String>,
}

/// Restorable sessions, including those of a server that died since it last ran.
pub fn restorable(server_running: bool) -> Result<Vec<SavedSession>> {
    let mut sessions = read(&previous_path()?)?;
    if !server_running {
        merge(&mut sessions, read(&live_path()?)?);
    }
    Ok(sessions)
}

/// Keeps the sessions that could not be restored, or forgets all of them.
pub fn keep_restorable(sessions: &[SavedSession], server_running: bool) -> Result<()> {
    if !server_running {
        write(&live_path()?, &[])?;
    }
    write(&previous_path()?, sessions)
}

/// Called by a starting server: sessions in the live list belonged to a server that died.
pub fn rotate() -> Result<()> {
    let live = read(&live_path()?)?;
    if !live.is_empty() {
        let mut previous = read(&previous_path()?)?;
        merge(&mut previous, live);
        write(&previous_path()?, &previous)?;
    }
    write(&live_path()?, &[])
}

pub fn write_live(sessions: &[SavedSession]) -> Result<()> {
    write(&live_path()?, sessions)
}

fn merge(sessions: &mut Vec<SavedSession>, more: Vec<SavedSession>) {
    for session in more {
        if !sessions.contains(&session) {
            sessions.push(session);
        }
    }
}

fn read(path: &Path) -> Result<Vec<SavedSession>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("read {}", path.display())),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err).with_context(|| format!("read {}", path.display())),
    }
}

fn write(path: &Path, sessions: &[SavedSession]) -> Result<()> {
    if sessions.is_empty() {
        return match fs::remove_file(path) {
            Err(err) if err.kind() != ErrorKind::NotFound => Err(err.into()),
            _ => Ok(()),
        };
    }
    replace(path, &serde_json::to_vec_pretty(sessions)?)
}

/// Writes a new file and renames it, so a reader never sees half of it.
fn replace(path: &Path, contents: &[u8]) -> Result<()> {
    protocol::create_state_dir(path.parent().context("saved files need a folder")?)?;
    let temporary = path.with_added_extension("new");
    let mut file = protocol::private_file().write(true).truncate(true).open(&temporary)?;
    file.write_all(contents)?;
    drop(file);
    fs::rename(&temporary, path)?;
    Ok(())
}

/// A small file for a setting the user picks in the dashboard.
pub fn preference_path(name: &str) -> Result<PathBuf> {
    Ok(dir()?.join(name))
}

pub fn write_preference(name: &str, value: &str) -> Result<()> {
    replace(&preference_path(name)?, value.as_bytes())
}

fn live_path() -> Result<PathBuf> {
    Ok(dir()?.join("sessions.json"))
}

fn previous_path() -> Result<PathBuf> {
    Ok(dir()?.join("previous-sessions.json"))
}

/// The default state folder is cleared when the user logs out, so the lists live in a lasting one.
/// A custom state folder, as tests use, keeps its own lists.
fn dir() -> Result<PathBuf> {
    let state = protocol::state_dir()?;
    if state != protocol::default_state_dir()? {
        return Ok(state);
    }
    #[cfg(windows)]
    let base = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(unix)]
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::home_dir().map(|home| home.join(".local").join("state")));
    Ok(base.context("could not locate your user state directory")?.join("ttyard"))
}

/// The shell line that starts an agent again. Claude and Antigravity come back in their
/// conversations (`--resume` or `--continue`).
pub fn typed_command(
    argv: &[String],
    agent: &str,
    claude_config_dir: Option<&str>,
    claude_session: Option<&str>,
) -> Option<String> {
    if argv.is_empty() {
        return None;
    }
    match agent {
        agents::CLAUDE_CODE => {
            let mut words = Vec::new();
            if let Some(dir) = claude_config_dir {
                words.push(format!("CLAUDE_CONFIG_DIR={}", quote(dir)));
            }
            // Keep the program, and the script for a Node install or a wrapper script. Other arguments
            // could repeat a prompt, so only the conversation comes back.
            let length = argv.iter().position(|word| is_claude_program(word)).map_or(1, |index| index + 1);
            words.extend(argv.iter().take(length).map(|word| quote(word)));
            words.extend(resume_args(claude_session).iter().map(|word| quote(word)));
            Some(words.join(" "))
        }
        agents::ANTIGRAVITY => {
            let length = argv
                .iter()
                .position(|word| agents::agent_name(word) == Some(agents::ANTIGRAVITY))
                .map_or(1, |index| index + 1);
            let mut words: Vec<_> = argv.iter().take(length).map(|word| quote(word)).collect();
            words.push("--continue".into());
            Some(words.join(" "))
        }
        _ => Some(argv.iter().map(|word| quote(word)).collect::<Vec<_>>().join(" ")),
    }
}

fn is_claude_program(word: &str) -> bool {
    agents::agent_name(word) == Some(agents::CLAUDE_CODE)
        || ((word.ends_with(".js") || word.ends_with(".mjs")) && word.contains("claude"))
}

/// Claude arguments that open the same conversation, or the latest one in the folder.
pub fn resume_args(claude_session: Option<&str>) -> Vec<String> {
    match claude_session {
        Some(id) => vec!["--resume".into(), id.into()],
        None => vec!["--continue".into()],
    }
}

/// Quotes a word for POSIX shells.
fn quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"%+,-./:=@_^~".contains(&byte));
    if plain && !word.starts_with('~') {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn claude_comes_back_in_the_same_conversation() {
        let argv = words(&["claude", "-c", "--model", "opus"]);
        assert_eq!(
            typed_command(&argv, agents::CLAUDE_CODE, Some("/home/me/.claude work"), Some("1b2c")).unwrap(),
            "CLAUDE_CONFIG_DIR='/home/me/.claude work' claude --resume 1b2c"
        );
        assert_eq!(typed_command(&argv, agents::CLAUDE_CODE, None, None).unwrap(), "claude --continue");
        let node = words(&["node", "/opt/claude/cli.js", "fix it"]);
        assert_eq!(typed_command(&node, agents::CLAUDE_CODE, None, None).unwrap(), "node /opt/claude/cli.js --continue");
        let script = words(&["/bin/sh", "/home/me/bin/claude", "-c"]);
        assert_eq!(typed_command(&script, agents::CLAUDE_CODE, None, None).unwrap(), "/bin/sh /home/me/bin/claude --continue");
    }

    #[test]
    fn antigravity_comes_back_with_continue() {
        let argv = words(&["agy", "-i", "fix it"]);
        assert_eq!(typed_command(&argv, agents::ANTIGRAVITY, None, None).unwrap(), "agy --continue");
        let script = words(&["/bin/sh", "/home/me/bin/agy", "--model", "pro"]);
        assert_eq!(typed_command(&script, agents::ANTIGRAVITY, None, None).unwrap(), "/bin/sh /home/me/bin/agy --continue");
    }

    #[test]
    fn other_programs_start_with_the_same_arguments() {
        let argv = words(&["codex", "--full-auto", "it's ok", "~"]);
        assert_eq!(typed_command(&argv, "Codex", None, None).unwrap(), r"codex --full-auto 'it'\''s ok' '~'");
        assert_eq!(typed_command(&[], agents::CLAUDE_CODE, None, None), None);
    }
}
