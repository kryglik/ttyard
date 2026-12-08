//! The order the user gave the sessions in the list.
//!
//! The order is a file beside the dashboard's other settings, so all windows and `yd ls` share it,
//! and moving sessions works with a server from before an upgrade. Until the user moves a session,
//! there is no file and the list is sorted by name.

use crate::{protocol::SessionInfo, saved};
use anyhow::Result;
use std::fs;

/// Holds one session name per line.
const FILE: &str = "session-order";

/// Puts sessions in the user's order.
pub fn sort<T>(sessions: &mut [T], name: impl Fn(&T) -> &str) {
    // The order only affects how the list looks, so a file that can't be read must not hide it.
    if let Some(order) = saved::preference_path(FILE).ok().and_then(|path| fs::read_to_string(path).ok()) {
        arrange(sessions, &order, name);
    }
}

/// Whether the user has moved a session.
pub fn is_custom() -> Result<bool> {
    Ok(saved::preference_path(FILE)?.exists())
}

/// Keeps the sessions in the order they are in now.
pub fn save(sessions: &[SessionInfo]) -> Result<()> {
    let names: Vec<_> = sessions.iter().map(|session| session.name.as_str()).collect();
    saved::write_preference(FILE, &names.join("\n"))
}

/// Sessions missing from the order go last and stay as they were among themselves.
fn arrange<T>(sessions: &mut [T], order: &str, name: impl Fn(&T) -> &str) {
    sessions.sort_by_cached_key(|session| {
        order.lines().position(|line| line == name(session)).unwrap_or(usize::MAX)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_sessions_come_first_and_others_keep_their_order() {
        let mut sessions = ["dev", "notes", "shell-1", "shell-10", "shell-2"];
        arrange(&mut sessions, "shell-2\nclosed\nshell-1", |name| name);
        assert_eq!(sessions, ["shell-2", "shell-1", "dev", "notes", "shell-10"]);
        arrange(&mut sessions, "", |name| name);
        assert_eq!(sessions, ["shell-2", "shell-1", "dev", "notes", "shell-10"]);
    }
}
