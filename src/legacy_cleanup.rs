use crate::protocol::{self, ServerId, SessionInfo};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, io::ErrorKind, path::Path};

const FILE_NAME: &str = "dismissed-exits.json";

#[derive(Serialize, Deserialize)]
struct DismissedExits {
    server: ServerId,
    names: BTreeSet<String>,
}

impl DismissedExits {
    fn filter(&self, server: ServerId, attached: Option<&str>, sessions: &mut Vec<SessionInfo>) {
        if self.server == server {
            sessions.retain(|session| {
                !session.exited
                    || attached == Some(session.name.as_str())
                    || !self.names.contains(&session.name)
            });
        }
    }
}

pub fn filter(server: ServerId, attached: Option<&str>, sessions: &mut Vec<SessionInfo>) -> Result<()> {
    if let Some(dismissed) = read(&protocol::state_dir()?.join(FILE_NAME))? {
        dismissed.filter(server, attached, sessions);
    }
    Ok(())
}

pub fn dismiss(server: ServerId, sessions: &[SessionInfo]) -> Result<()> {
    update(server, |names| {
        names.extend(sessions.iter().filter(|session| session.exited).map(|session| session.name.clone()));
    })
}

pub fn forget(server: ServerId, name: &str) -> Result<()> {
    let path = protocol::state_dir()?.join(FILE_NAME);
    if read(&path)?.is_some_and(|dismissed| dismissed.server == server && dismissed.names.contains(name)) {
        update(server, |names| {
            names.remove(name);
        })?;
    }
    Ok(())
}

fn read(path: &Path) -> Result<Option<DismissedExits>> {
    match fs::read(path) {
        Ok(data) => Ok(serde_json::from_slice(&data).ok()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).context("read dismissed sessions"),
    }
}

fn update(server: ServerId, edit: impl FnOnce(&mut BTreeSet<String>)) -> Result<()> {
    let dir = protocol::state_dir()?;
    let lock = protocol::private_file().read(true).write(true).open(dir.join("dismissed-exits.lock"))?;
    lock.lock()?;
    let path = dir.join(FILE_NAME);
    let mut names = read(&path)?
        .filter(|dismissed| dismissed.server == server)
        .map(|dismissed| dismissed.names)
        .unwrap_or_default();
    edit(&mut names);
    let pending = dir.join("dismissed-exits.pending");
    let file = protocol::private_file().write(true).truncate(true).open(&pending)?;
    serde_json::to_writer(file, &DismissedExits { server, names })?;
    fs::rename(pending, path).context("save dismissed sessions")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dismissal_applies_only_to_exited_sessions_on_the_same_server() {
        let dismissed = DismissedExits {
            server: [1; 32],
            names: ["shell".into(), "finished".into()].into(),
        };
        let mut sessions = vec![
            SessionInfo { name: "shell".into(), directory_name: None, git_branch: None, agent: None, status: "Ready".into(), attached: false, exited: false, marked: false },
            SessionInfo { name: "finished".into(), directory_name: None, git_branch: None, agent: None, status: "Exited (0)".into(), attached: false, exited: true, marked: false },
        ];
        dismissed.filter([2; 32], None, &mut sessions);
        assert_eq!(sessions.len(), 2);
        dismissed.filter([1; 32], Some("finished"), &mut sessions);
        assert_eq!(sessions.len(), 2);
        dismissed.filter([1; 32], None, &mut sessions);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].name, "shell");
    }
}
