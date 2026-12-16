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
    Tree,
    Numbered,
    Table,
    Symbols,
    Banners,
    Fields,
    Minimal,
}

pub const DESIGNS: [Design; 17] = [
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
    Design::Tree,
    Design::Numbered,
    Design::Table,
    Design::Symbols,
    Design::Banners,
    Design::Fields,
    Design::Minimal,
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
            Self::Tree => "Tree",
            Self::Numbered => "Numbered",
            Self::Table => "Table",
            Self::Symbols => "Symbols",
            Self::Banners => "Banners",
            Self::Fields => "Labeled fields",
            Self::Minimal => "Minimal",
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
            Self::Tree => "Sessions hang off one line like a file tree, with their details as branches.",
            Self::Numbered => "A numbered gutter and grid lines, like a ledger.",
            Self::Table => "One striped row per session under column headings.",
            Self::Symbols => "A status symbol beside each title: ● working, ◆ waiting, ✓ done, ✗ error, ○ quiet.",
            Self::Banners => "Each title on a band in its status color, with the status at the band's end.",
            Self::Fields => "Branch, status and agent on labeled lines.",
            Self::Minimal => "The title in its status color and one dim line. No status words.",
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
            Self::Tree => "tree",
            Self::Numbered => "numbered",
            Self::Table => "table",
            Self::Symbols => "symbols",
            Self::Banners => "banners",
            Self::Fields => "fields",
            Self::Minimal => "minimal",
        }
    }

    /// Rows between sessions. Frames and one-line rows need none.
    pub fn gap(self) -> u16 {
        match self {
            Self::Boxes | Self::Dots | Self::Table => 0,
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
    /// Behind the current session, and the chosen entries in the menu.
    pub selected: Color,
    pub card: Color,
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

pub const PALETTES: [Palette; 17] = [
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
        card: rgb(32, 35, 41),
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
        dim: rgb(146, 146, 146),
        faint: rgb(98, 98, 98),
        divider: rgb(92, 92, 92),
        rule: rgb(52, 52, 52),
        selected: rgb(66, 66, 66),
        card: rgb(37, 37, 37),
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
        card: rgb(22, 33, 46),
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
        card: rgb(28, 37, 30),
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
        card: rgb(40, 32, 29),
        accent: rgb(255, 138, 76),
        working: rgb(255, 138, 76),
        waiting: rgb(250, 206, 100),
        done: rgb(160, 210, 130),
        error: rgb(255, 100, 100),
        marked: rgb(240, 140, 200),
        marked_ink: rgb(40, 16, 30),
    },
    Palette {
        key: "midnight",
        name: "Midnight",
        description: "Blue-black with a violet accent.",
        background: rgb(13, 15, 26),
        text: rgb(230, 232, 245),
        secondary: rgb(184, 188, 214),
        dim: rgb(128, 134, 168),
        faint: rgb(82, 88, 118),
        divider: rgb(70, 76, 112),
        rule: rgb(34, 38, 58),
        selected: rgb(50, 46, 98),
        card: rgb(22, 25, 42),
        accent: rgb(176, 150, 255),
        working: rgb(125, 172, 255),
        waiting: rgb(250, 206, 112),
        done: rgb(112, 222, 162),
        error: rgb(255, 116, 136),
        marked: rgb(240, 136, 220),
        marked_ink: rgb(40, 14, 40),
    },
    Palette {
        key: "plum",
        name: "Plum",
        description: "Purple-gray with a pink accent.",
        background: rgb(30, 22, 34),
        text: rgb(242, 232, 244),
        secondary: rgb(204, 188, 210),
        dim: rgb(158, 138, 166),
        faint: rgb(108, 90, 116),
        divider: rgb(100, 78, 108),
        rule: rgb(52, 40, 58),
        selected: rgb(86, 52, 94),
        card: rgb(41, 31, 47),
        accent: rgb(255, 128, 204),
        working: rgb(140, 200, 255),
        waiting: rgb(255, 210, 122),
        done: rgb(150, 226, 160),
        error: rgb(255, 118, 118),
        marked: rgb(196, 164, 255),
        marked_ink: rgb(30, 16, 48),
    },
    Palette {
        key: "mint",
        name: "Mint",
        description: "Dark teal with a mint accent.",
        background: rgb(14, 28, 28),
        text: rgb(226, 244, 240),
        secondary: rgb(176, 208, 202),
        dim: rgb(122, 156, 150),
        faint: rgb(78, 110, 106),
        divider: rgb(62, 98, 94),
        rule: rgb(28, 50, 50),
        selected: rgb(24, 74, 70),
        card: rgb(20, 39, 39),
        accent: rgb(110, 240, 190),
        working: rgb(120, 205, 255),
        waiting: rgb(255, 210, 120),
        done: rgb(160, 230, 110),
        error: rgb(255, 128, 120),
        marked: rgb(240, 152, 220),
        marked_ink: rgb(40, 18, 34),
    },
    Palette {
        key: "neon",
        name: "Neon",
        description: "Near black with bright neon colors.",
        background: rgb(12, 8, 20),
        text: rgb(246, 242, 255),
        secondary: rgb(208, 198, 232),
        dim: rgb(156, 140, 190),
        faint: rgb(104, 90, 138),
        divider: rgb(96, 64, 146),
        rule: rgb(42, 30, 64),
        selected: rgb(72, 28, 112),
        card: rgb(25, 17, 40),
        accent: rgb(255, 72, 206),
        working: rgb(0, 230, 255),
        waiting: rgb(255, 232, 0),
        done: rgb(60, 255, 140),
        error: rgb(255, 86, 104),
        marked: rgb(255, 150, 30),
        marked_ink: rgb(32, 12, 0),
    },
    Palette {
        key: "amber",
        name: "Amber",
        description: "Amber on black, like an old terminal monitor.",
        background: rgb(16, 12, 6),
        text: rgb(255, 204, 120),
        secondary: rgb(226, 166, 78),
        dim: rgb(178, 126, 52),
        faint: rgb(118, 82, 32),
        divider: rgb(112, 78, 30),
        rule: rgb(52, 38, 15),
        selected: rgb(74, 50, 14),
        card: rgb(29, 22, 11),
        accent: rgb(255, 180, 0),
        working: rgb(255, 180, 0),
        waiting: rgb(255, 238, 168),
        done: rgb(204, 218, 104),
        error: rgb(255, 104, 70),
        marked: rgb(255, 152, 192),
        marked_ink: rgb(40, 14, 24),
    },
    Palette {
        key: "cga",
        name: "CGA",
        description: "Cyan, pink and white on black, like a classic CGA monitor.",
        background: rgb(0, 0, 0),
        text: rgb(255, 255, 255),
        secondary: rgb(170, 170, 170),
        dim: rgb(0, 170, 170),
        faint: rgb(170, 0, 170),
        divider: rgb(170, 0, 170),
        rule: rgb(72, 0, 72),
        selected: rgb(102, 0, 102),
        card: rgb(22, 12, 26),
        accent: rgb(85, 255, 255),
        working: rgb(255, 85, 255),
        waiting: rgb(255, 255, 85),
        done: rgb(85, 255, 85),
        error: rgb(255, 85, 85),
        marked: rgb(255, 255, 85),
        marked_ink: rgb(0, 0, 0),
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
        divider: rgb(174, 180, 189),
        rule: rgb(222, 225, 230),
        selected: rgb(196, 214, 238),
        card: rgb(234, 237, 241),
        accent: rgb(0, 118, 150),
        working: rgb(0, 118, 150),
        waiting: rgb(170, 105, 0),
        done: rgb(28, 128, 68),
        error: rgb(196, 48, 48),
        marked: rgb(170, 56, 146),
        marked_ink: rgb(255, 255, 255),
    },
    Palette {
        key: "sand",
        name: "Sand",
        description: "Warm light background, for light terminal themes.",
        background: rgb(250, 246, 236),
        text: rgb(50, 40, 28),
        secondary: rgb(90, 76, 60),
        dim: rgb(120, 104, 84),
        faint: rgb(166, 150, 128),
        divider: rgb(188, 172, 144),
        rule: rgb(230, 220, 198),
        selected: rgb(226, 202, 154),
        card: rgb(242, 235, 219),
        accent: rgb(166, 66, 26),
        working: rgb(26, 104, 156),
        waiting: rgb(156, 96, 0),
        done: rgb(46, 120, 40),
        error: rgb(184, 42, 34),
        marked: rgb(150, 54, 132),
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
        selected: rgb(0, 60, 130),
        card: rgb(22, 22, 22),
        accent: rgb(0, 215, 255),
        working: rgb(0, 215, 255),
        waiting: rgb(255, 215, 0),
        done: rgb(0, 230, 118),
        error: rgb(255, 82, 82),
        marked: rgb(255, 110, 220),
        marked_ink: rgb(0, 0, 0),
    },
    Palette {
        key: "colorblind",
        name: "Color-blind safe",
        description: "Okabe-Ito colors, which stay distinct with color blindness.",
        background: rgb(22, 24, 28),
        text: rgb(240, 240, 240),
        secondary: rgb(198, 198, 198),
        dim: rgb(146, 148, 154),
        faint: rgb(98, 100, 108),
        divider: rgb(102, 104, 112),
        rule: rgb(46, 48, 54),
        selected: rgb(38, 58, 88),
        card: rgb(32, 34, 40),
        accent: rgb(86, 180, 233),
        working: rgb(86, 180, 233),
        waiting: rgb(240, 228, 66),
        done: rgb(0, 178, 130),
        error: rgb(230, 110, 20),
        marked: rgb(214, 136, 178),
        marked_ink: rgb(30, 10, 24),
    },
    Palette {
        key: "calm",
        name: "Calm",
        description: "Mostly gray. Only waiting, done and errors are in color.",
        background: rgb(26, 27, 30),
        text: rgb(228, 228, 232),
        secondary: rgb(182, 184, 190),
        dim: rgb(136, 138, 146),
        faint: rgb(90, 92, 100),
        divider: rgb(88, 90, 98),
        rule: rgb(44, 46, 50),
        selected: rgb(56, 62, 76),
        card: rgb(35, 36, 40),
        accent: rgb(150, 178, 226),
        working: rgb(184, 188, 198),
        waiting: rgb(240, 200, 90),
        done: rgb(130, 204, 140),
        error: rgb(244, 116, 104),
        marked: rgb(204, 156, 224),
        marked_ink: rgb(36, 18, 44),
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
        card: Color::Black,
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

    /// The contrast ratio between two colors, from 1 to 21, as WCAG defines it.
    fn contrast(one: Color, other: Color) -> f64 {
        let luminance = |color| {
            let Color::Rgb(red, green, blue) = color else { panic!("{color:?} is not an RGB color") };
            let channel = |value: u8| {
                let value = f64::from(value) / 255.0;
                if value <= 0.039_28 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * channel(red) + 0.7152 * channel(green) + 0.0722 * channel(blue)
        };
        let (one, other) = (luminance(one), luminance(other));
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    #[test]
    fn every_palette_keeps_its_text_readable() {
        // The Terminal palette uses the terminal's own colors, which only its theme knows.
        for palette in PALETTES.iter().filter(|palette| palette.background != Color::Reset) {
            let backgrounds = [palette.background, palette.card, palette.selected];
            let check = |colors: &[Color], behind: &[Color], least: f64| {
                for (&color, &back) in colors.iter().flat_map(|color| behind.iter().map(move |back| (color, back))) {
                    let ratio = contrast(color, back);
                    assert!(ratio >= least, "{}: {color:?} on {back:?} is {ratio:.2}", palette.name);
                }
            };
            check(&[palette.text, palette.secondary], &backgrounds, 4.5);
            let status = [palette.working, palette.waiting, palette.done, palette.error];
            check(&[palette.dim, palette.accent, palette.marked], &backgrounds, 3.0);
            check(&status, &backgrounds, 3.0);
            // Badges and banners put the background color on the status colors.
            check(&[palette.background], &status, 3.0);
            check(&[palette.marked_ink], &[palette.marked], 4.5);
            // The current session's highlight stands out from plain rows and from cards.
            check(&[palette.selected], &[palette.background, palette.card], 1.25);
        }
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
