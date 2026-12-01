//! The look of the dashboard's session list. Press S in the sidebar to try the next one.

use crate::saved;
use anyhow::Result;
use std::fs;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarStyle {
    /// Title, branch and status line in similar light colors.
    #[default]
    Classic,
    /// A bold title, a dim branch, and the status first in its own color.
    Hierarchy,
    /// Hierarchy with a bar in the status color down each session's left edge.
    Rail,
    /// Hierarchy with a raised background behind each session.
    Cards,
    /// Two lines per session, with the status at the right of the title.
    Compact,
    /// Hierarchy with a faint line between sessions.
    Dividers,
}

const ALL: [SidebarStyle; 6] = [
    SidebarStyle::Classic,
    SidebarStyle::Hierarchy,
    SidebarStyle::Rail,
    SidebarStyle::Cards,
    SidebarStyle::Compact,
    SidebarStyle::Dividers,
];

const FILE: &str = "sidebar-style";

impl SidebarStyle {
    pub fn name(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Hierarchy => "Clear hierarchy",
            Self::Rail => "Status rail",
            Self::Cards => "Cards",
            Self::Compact => "Compact rows",
            Self::Dividers => "Divider lines",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Hierarchy => "hierarchy",
            Self::Rail => "rail",
            Self::Cards => "cards",
            Self::Compact => "compact",
            Self::Dividers => "dividers",
        }
    }

    pub fn next(self) -> Self {
        let index = ALL.iter().position(|style| *style == self).unwrap_or_default();
        ALL[(index + 1) % ALL.len()]
    }

    /// The style chosen last time, or the classic one.
    pub fn load() -> Self {
        saved::preference_path(FILE)
            .ok()
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|key| ALL.into_iter().find(|style| style.key() == key.trim()))
            .unwrap_or_default()
    }

    pub fn save(self) -> Result<()> {
        saved::write_preference(FILE, self.key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycling_visits_every_style_once() {
        let mut style = SidebarStyle::default();
        let mut keys = Vec::new();
        for _ in ALL {
            keys.push(style.key());
            style = style.next();
        }
        assert_eq!(style, SidebarStyle::default());
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), ALL.len());
    }
}
