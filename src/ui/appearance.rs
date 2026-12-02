//! How the dashboard looks: the design of the session list and its colors, chosen separately.
//! Press S in the sidebar to open the menu that picks them.

use crate::saved;
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::Color;
use std::fs;

/// How each session in the sidebar is laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Design {
    #[default]
    Classic,
    Hierarchy,
    Rail,
    Cards,
    Compact,
    Dividers,
    Badges,
    Tinted,
    Boxes,
    Dots,
}

pub const DESIGNS: [Design; 10] = [
    Design::Classic,
    Design::Hierarchy,
    Design::Rail,
    Design::Cards,
    Design::Compact,
    Design::Dividers,
    Design::Badges,
    Design::Tinted,
    Design::Boxes,
    Design::Dots,
];

impl Design {
    pub fn name(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Hierarchy => "Clear hierarchy",
            Self::Rail => "Status rail",
            Self::Cards => "Cards",
            Self::Compact => "Compact rows",
            Self::Dividers => "Divider lines",
            Self::Badges => "Status badges",
            Self::Tinted => "Tinted",
            Self::Boxes => "Boxes",
            Self::Dots => "One line",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Classic => "Title, branch and status in similar light colors.",
            Self::Hierarchy => "Bold title, dim branch, and the status first. Quiet sessions fade back.",
            Self::Rail => "A bar in the status color down each session's left edge.",
            Self::Cards => "A raised background behind each session.",
            Self::Compact => "Two lines per session, with the status at the right of the title.",
            Self::Dividers => "A faint line between sessions.",
            Self::Badges => "The status as a filled label.",
            Self::Tinted => "Sessions that need you get a background tinted with their status color.",
            Self::Boxes => "Each session in a frame drawn in its status color, with the title in the top edge.",
            Self::Dots => "One line per session: a status dot, the title and the status. Fits the most sessions.",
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
            Self::Badges => "badges",
            Self::Tinted => "tinted",
            Self::Boxes => "boxes",
            Self::Dots => "dots",
        }
    }

    /// Blank rows between sessions. Frames and one-line rows need none.
    pub fn gap(self) -> u16 {
        match self {
            Self::Boxes | Self::Dots => 0,
            _ => 1,
        }
    }
}

/// The dashboard's colors. Everything outside the terminal pane takes its color from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    key: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub background: Color,
    pub text: Color,
    pub secondary: Color,
    pub dim: Color,
    pub faint: Color,
    pub divider: Color,
    pub rule: Color,
    pub selected: Color,
    pub attached: Color,
    pub card: Color,
    pub card_selected: Color,
    pub card_open: Color,
    pub accent: Color,
    pub working: Color,
    pub waiting: Color,
    pub done: Color,
    pub error: Color,
    pub marked: Color,
    pub marked_ink: Color,
}

const fn rgb(red: u8, green: u8, blue: u8) -> Color {
    Color::Rgb(red, green, blue)
}

pub const PALETTES: [Palette; 8] = [
    Palette {
        key: "slate",
        name: "Slate",
        description: "Blue-gray with a cyan accent. The original colors.",
        background: rgb(24, 26, 30),
        text: rgb(240, 240, 240),
        secondary: rgb(192, 192, 192),
        dim: rgb(132, 138, 148),
        faint: rgb(90, 96, 106),
        divider: rgb(104, 109, 117),
        rule: rgb(46, 50, 57),
        selected: rgb(52, 62, 76),
        attached: rgb(36, 44, 55),
        card: rgb(32, 35, 41),
        card_selected: rgb(50, 59, 72),
        card_open: rgb(40, 48, 60),
        accent: rgb(133, 221, 236),
        working: rgb(133, 221, 236),
        waiting: rgb(255, 216, 136),
        done: rgb(155, 226, 177),
        error: rgb(255, 155, 155),
        marked: rgb(240, 150, 230),
        marked_ink: rgb(42, 21, 48),
    },
    Palette {
        key: "graphite",
        name: "Graphite",
        description: "Neutral grays with orange for work in progress.",
        background: rgb(28, 28, 28),
        text: rgb(236, 236, 236),
        secondary: rgb(190, 190, 190),
        dim: rgb(140, 140, 140),
        faint: rgb(98, 98, 98),
        divider: rgb(92, 92, 92),
        rule: rgb(52, 52, 52),
        selected: rgb(66, 66, 66),
        attached: rgb(44, 44, 44),
        card: rgb(37, 37, 37),
        card_selected: rgb(70, 70, 70),
        card_open: rgb(52, 52, 52),
        accent: rgb(255, 159, 67),
        working: rgb(255, 159, 67),
        waiting: rgb(246, 214, 92),
        done: rgb(140, 214, 140),
        error: rgb(255, 105, 105),
        marked: rgb(225, 140, 255),
        marked_ink: rgb(36, 16, 44),
    },
    Palette {
        key: "ocean",
        name: "Ocean",
        description: "Deep navy with a teal accent.",
        background: rgb(16, 24, 34),
        text: rgb(226, 236, 246),
        secondary: rgb(170, 190, 210),
        dim: rgb(118, 140, 162),
        faint: rgb(78, 98, 120),
        divider: rgb(60, 84, 110),
        rule: rgb(32, 46, 62),
        selected: rgb(28, 62, 96),
        attached: rgb(22, 40, 60),
        card: rgb(22, 33, 46),
        card_selected: rgb(32, 70, 106),
        card_open: rgb(26, 48, 70),
        accent: rgb(94, 234, 212),
        working: rgb(94, 234, 212),
        waiting: rgb(255, 203, 107),
        done: rgb(126, 231, 135),
        error: rgb(255, 123, 114),
        marked: rgb(199, 146, 234),
        marked_ink: rgb(30, 16, 40),
    },
    Palette {
        key: "forest",
        name: "Forest",
        description: "Green-tinted grays with soft blue for work in progress.",
        background: rgb(20, 26, 22),
        text: rgb(232, 240, 230),
        secondary: rgb(182, 196, 180),
        dim: rgb(128, 146, 128),
        faint: rgb(86, 104, 88),
        divider: rgb(72, 92, 74),
        rule: rgb(38, 50, 40),
        selected: rgb(44, 68, 50),
        attached: rgb(32, 46, 36),
        card: rgb(28, 37, 30),
        card_selected: rgb(50, 76, 56),
        card_open: rgb(36, 52, 40),
        accent: rgb(176, 222, 120),
        working: rgb(110, 200, 230),
        waiting: rgb(240, 200, 100),
        done: rgb(176, 222, 120),
        error: rgb(240, 120, 100),
        marked: rgb(230, 150, 210),
        marked_ink: rgb(40, 18, 34),
    },
    Palette {
        key: "ember",
        name: "Ember",
        description: "Warm dark brown with an orange accent.",
        background: rgb(30, 24, 22),
        text: rgb(242, 234, 228),
        secondary: rgb(200, 186, 176),
        dim: rgb(150, 134, 124),
        faint: rgb(106, 92, 84),
        divider: rgb(96, 78, 68),
        rule: rgb(52, 42, 38),
        selected: rgb(78, 52, 40),
        attached: rgb(52, 38, 32),
        card: rgb(40, 32, 29),
        card_selected: rgb(84, 56, 42),
        card_open: rgb(56, 42, 35),
        accent: rgb(255, 138, 76),
        working: rgb(255, 138, 76),
        waiting: rgb(250, 206, 100),
        done: rgb(160, 210, 130),
        error: rgb(255, 100, 100),
        marked: rgb(240, 140, 200),
        marked_ink: rgb(40, 16, 30),
    },
    Palette {
        key: "paper",
        name: "Paper",
        description: "Light background with dark text, for light terminal themes.",
        background: rgb(245, 246, 248),
        text: rgb(28, 32, 38),
        secondary: rgb(70, 76, 86),
        dim: rgb(110, 116, 126),
        faint: rgb(150, 156, 165),
        divider: rgb(196, 200, 207),
        rule: rgb(222, 225, 230),
        selected: rgb(210, 224, 240),
        attached: rgb(228, 234, 242),
        card: rgb(234, 237, 241),
        card_selected: rgb(206, 221, 238),
        card_open: rgb(222, 230, 240),
        accent: rgb(0, 118, 150),
        working: rgb(0, 118, 150),
        waiting: rgb(170, 105, 0),
        done: rgb(28, 128, 68),
        error: rgb(196, 48, 48),
        marked: rgb(170, 56, 146),
        marked_ink: rgb(255, 255, 255),
    },
    Palette {
        key: "contrast",
        name: "High contrast",
        description: "Black background with bright, saturated status colors.",
        background: rgb(0, 0, 0),
        text: rgb(255, 255, 255),
        secondary: rgb(220, 220, 220),
        dim: rgb(170, 170, 170),
        faint: rgb(125, 125, 125),
        divider: rgb(160, 160, 160),
        rule: rgb(90, 90, 90),
        selected: rgb(0, 72, 150),
        attached: rgb(40, 40, 40),
        card: rgb(22, 22, 22),
        card_selected: rgb(0, 72, 150),
        card_open: rgb(48, 48, 48),
        accent: rgb(0, 215, 255),
        working: rgb(0, 215, 255),
        waiting: rgb(255, 215, 0),
        done: rgb(0, 230, 118),
        error: rgb(255, 82, 82),
        marked: rgb(255, 110, 220),
        marked_ink: rgb(0, 0, 0),
    },
    Palette {
        key: "terminal",
        name: "Terminal",
        description: "Your terminal's own 16 colors, so the sidebar follows its theme.",
        background: Color::Reset,
        text: Color::Reset,
        secondary: Color::Gray,
        dim: Color::DarkGray,
        faint: Color::DarkGray,
        divider: Color::DarkGray,
        rule: Color::DarkGray,
        selected: Color::DarkGray,
        attached: Color::Black,
        card: Color::Black,
        card_selected: Color::DarkGray,
        card_open: Color::Black,
        accent: Color::Cyan,
        working: Color::Cyan,
        waiting: Color::Yellow,
        done: Color::Green,
        error: Color::Red,
        marked: Color::Magenta,
        marked_ink: Color::Black,
    },
];

/// The chosen design and colors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Appearance {
    pub design: Design,
    pub palette: usize,
}

const DESIGN_FILE: &str = "sidebar-design";
const COLORS_FILE: &str = "sidebar-colors";
/// Where the first version kept the design.
const OLD_DESIGN_FILE: &str = "sidebar-style";

impl Appearance {
    pub fn palette(&self) -> &'static Palette {
        &PALETTES[self.palette.min(PALETTES.len() - 1)]
    }

    /// The design and colors chosen last time.
    pub fn load() -> Self {
        let read = |name| saved::preference_path(name).ok().and_then(|path| fs::read_to_string(path).ok());
        let design = read(DESIGN_FILE)
            .or_else(|| read(OLD_DESIGN_FILE))
            .and_then(|key| DESIGNS.into_iter().find(|design| design.key() == key.trim()))
            .unwrap_or_default();
        let palette = read(COLORS_FILE)
            .and_then(|key| PALETTES.iter().position(|palette| palette.key == key.trim()))
            .unwrap_or_default();
        Self { design, palette }
    }

    pub fn save(&self) -> Result<()> {
        saved::write_preference(DESIGN_FILE, self.design.key())?;
        saved::write_preference(COLORS_FILE, self.palette().key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Design,
    Colors,
}

/// The appearance menu. Choices apply at once, so the sidebar previews them.
#[derive(Clone, Copy, Debug)]
pub struct Menu {
    pub column: Column,
    /// What to go back to when the menu is cancelled.
    pub before: Appearance,
}

/// What a key or click in the menu did.
#[derive(Debug, PartialEq, Eq)]
pub enum MenuResult {
    Open,
    Keep,
    Cancel,
}

impl Menu {
    pub fn new(appearance: Appearance) -> Self {
        Self { column: Column::Design, before: appearance }
    }

    pub fn key(&mut self, key: KeyEvent, appearance: &mut Appearance) -> MenuResult {
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.step(appearance, -1),
            KeyCode::Down | KeyCode::Char('j') => self.step(appearance, 1),
            KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('h' | 'l') => {
                self.column = match self.column {
                    Column::Design => Column::Colors,
                    Column::Colors => Column::Design,
                };
            }
            KeyCode::Enter | KeyCode::Char(' ' | 's' | 'S') => return MenuResult::Keep,
            KeyCode::Esc | KeyCode::Char('q' | 'Q') => {
                *appearance = self.before;
                return MenuResult::Cancel;
            }
            _ => {}
        }
        MenuResult::Open
    }

    /// Chooses an entry directly, as a click does.
    pub fn choose(&mut self, column: Column, index: usize, appearance: &mut Appearance) {
        self.column = column;
        match column {
            Column::Design => appearance.design = DESIGNS[index.min(DESIGNS.len() - 1)],
            Column::Colors => appearance.palette = index.min(PALETTES.len() - 1),
        }
    }

    fn step(&self, appearance: &mut Appearance, amount: isize) {
        let wrap = |index: usize, count: usize| (index as isize + amount).rem_euclid(count as isize) as usize;
        match self.column {
            Column::Design => {
                let index = DESIGNS.iter().position(|design| *design == appearance.design).unwrap_or_default();
                appearance.design = DESIGNS[wrap(index, DESIGNS.len())];
            }
            Column::Colors => appearance.palette = wrap(appearance.palette, PALETTES.len()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn press(menu: &mut Menu, appearance: &mut Appearance, code: KeyCode) -> MenuResult {
        menu.key(KeyEvent::new(code, KeyModifiers::NONE), appearance)
    }

    #[test]
    fn the_menu_changes_design_and_colors_separately() {
        let mut appearance = Appearance::default();
        let mut menu = Menu::new(appearance);
        assert_eq!(press(&mut menu, &mut appearance, KeyCode::Down), MenuResult::Open);
        assert_eq!(appearance, Appearance { design: Design::Hierarchy, palette: 0 });
        press(&mut menu, &mut appearance, KeyCode::Right);
        press(&mut menu, &mut appearance, KeyCode::Up);
        assert_eq!(appearance, Appearance { design: Design::Hierarchy, palette: PALETTES.len() - 1 });
        assert_eq!(press(&mut menu, &mut appearance, KeyCode::Esc), MenuResult::Cancel);
        assert_eq!(appearance, Appearance::default());

        let mut menu = Menu::new(appearance);
        menu.choose(Column::Colors, 2, &mut appearance);
        assert_eq!(press(&mut menu, &mut appearance, KeyCode::Enter), MenuResult::Keep);
        assert_eq!(appearance.palette().name, "Ocean");
    }

    #[test]
    fn every_design_and_palette_has_its_own_key() {
        let mut keys: Vec<_> = DESIGNS.iter().map(|design| design.key()).collect();
        keys.extend(PALETTES.iter().map(|palette| palette.key));
        let count = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), count);
    }
}
