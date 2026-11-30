use super::Dashboard;
use crate::{
    agents::CLAUDE_CODE,
    protocol::{SessionInfo, Size},
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, HighlightSpacing, List, ListItem, ListState, Paragraph, Wrap},
};
use std::num::NonZeroU16;

const BACKGROUND: Color = Color::Rgb(24, 26, 30);
const TEXT: Color = Color::Rgb(240, 240, 240);
const SECONDARY: Color = Color::Rgb(192, 192, 192);
const DIVIDER: Color = Color::Rgb(104, 109, 117);
const SELECTED: Color = Color::Rgb(52, 62, 76);
const ATTACHED: Color = Color::Rgb(36, 44, 55);
const ACCENT: Color = Color::Rgb(133, 221, 236);
const WAITING: Color = Color::Rgb(255, 216, 136);
const DONE: Color = Color::Rgb(155, 226, 177);
const ERROR: Color = Color::Rgb(255, 155, 155);
const MARKED: Color = Color::Rgb(240, 150, 230);
const SESSION_GAP: u16 = 1;

pub(super) struct Layout {
    pub sidebar: Rect,
    pub pane: Rect,
    footer: Rect,
}

impl Layout {
    pub fn new(area: Rect) -> Option<Self> {
        if area.width < 34 || area.height < 6 {
            return None;
        }
        let left = (area.width / 3).clamp(12, 29);
        let height = area.height - 1;
        Some(Self {
            sidebar: Rect::new(area.x, area.y, left, height),
            pane: Rect::new(area.x + left, area.y, area.width - left, height),
            footer: Rect::new(area.x, area.y + height, area.width, 1),
        })
    }

    fn session_rows(&self) -> Rect {
        let area = self.sidebar;
        Rect::new(area.x, area.y + 2, area.width - 1, area.height - 2)
    }

    fn sessions_that_fit<'a>(&self, sessions: impl Iterator<Item = &'a SessionInfo>) -> usize {
        let capacity = u32::from(self.session_rows().height);
        let mut used = 0;
        sessions.take_while(|session| {
            let end = used + u32::from(session_height(session));
            used = end + u32::from(SESSION_GAP);
            end <= capacity
        }).count()
    }

    pub fn visible_sessions(&self, sessions: &[SessionInfo], offset: usize) -> usize {
        self.sessions_that_fit(sessions.iter().skip(offset))
    }

    pub fn scroll_limit(&self, sessions: &[SessionInfo]) -> usize {
        sessions.len() - self.sessions_that_fit(sessions.iter().rev())
    }

    pub fn session_at(&self, position: Position, sessions: &[SessionInfo], offset: usize) -> Option<usize> {
        let rows = self.session_rows();
        if !rows.contains(position) {
            return None;
        }
        let visible = self.visible_sessions(sessions, offset);
        let mut row = position.y - rows.y;
        for (index, session) in sessions.iter().enumerate().skip(offset).take(visible) {
            let height = session_height(session);
            if row < height {
                return Some(index);
            }
            row = row.checked_sub(height + SESSION_GAP)?;
        }
        None
    }
}

pub(super) fn pane_size(area: Rect) -> Size {
    Layout::new(area).map_or_else(Size::default, |layout| {
        Size {
            cols: NonZeroU16::new(layout.pane.width).unwrap(),
            rows: NonZeroU16::new(layout.pane.height).unwrap(),
        }
        .bounded()
    })
}

pub(super) fn draw(frame: &mut Frame<'_>, dashboard: &mut Dashboard, direct_attach: bool) {
    let Some(layout) = Layout::new(frame.area()) else {
        frame.render_widget(Paragraph::new("Resize the terminal."), frame.area());
        return;
    };
    draw_sidebar(frame, &layout, dashboard);
    if let Some(pane) = &dashboard.pane {
        draw_screen(frame, layout.pane, pane.screen.screen(), true);
    } else if let Some(preview) = &dashboard.preview {
        draw_screen(frame, layout.pane, preview.screen.screen(), false);
    } else {
        let prompt = if dashboard.restorable > 0 {
            Paragraph::new(format!(
                "Press R to restore {} sessions from the last server, or N to start a shell.",
                dashboard.restorable
            ))
        } else if dashboard.sessions.is_empty() {
            Paragraph::new("Press N to start a shell.")
        } else {
            Paragraph::new("Click a session or press Enter to open it.")
        };
        frame.render_widget(
            prompt.wrap(Wrap { trim: true }),
            Rect::new(layout.pane.x + 1, layout.pane.y + 1, layout.pane.width - 1, layout.pane.height - 1),
        );
    }

    let restore = if dashboard.restorable > 0 { "  R Restore" } else { "" };
    let keys = match (dashboard.pane.is_some(), direct_attach, layout.footer.width >= 64) {
        (true, true, true) => " Ctrl+G Detach    Shift+Page Up/Down Scroll".into(),
        (true, true, false) => " Ctrl+G Detach".into(),
        (true, false, true) => " Ctrl+G Sidebar    Shift+Page Up/Down Scroll".into(),
        (true, false, false) => " Ctrl+G Sidebar".into(),
        (false, _, _) => [
            format!(" ↑/↓ Preview  Enter Open  N Shell  C Claude  M Mark{restore}  X Clean  Q Quit"),
            format!(" ↑/↓ Preview  Enter Open  N Shell  C Claude  M Mark{restore}  Q Quit"),
            format!(" ↑↓ Preview  ↵ Open  N New  M Mark{restore}  Q Quit"),
            " ↑↓ Preview  ↵ Open  N New  Q Quit".to_string(),
        ]
        .into_iter()
        .find(|keys| keys.chars().count() <= usize::from(layout.footer.width))
        .unwrap_or_else(|| " ↵ Open  Q Quit".into()),
    };
    let footer_style = Style::new().bg(BACKGROUND);
    let footer = if let Some(notice) = dashboard.notice.as_deref() {
        Paragraph::new(notice.replace(char::is_control, " ")).style(footer_style.fg(WAITING))
    } else {
        Paragraph::new(keys).style(footer_style.fg(TEXT))
    };
    frame.render_widget(footer, layout.footer);
}

fn draw_sidebar(frame: &mut Frame<'_>, layout: &Layout, dashboard: &mut Dashboard) {
    let area = layout.sidebar;
    let border = Block::new()
        .style(Style::new().bg(BACKGROUND))
        .borders(Borders::RIGHT)
        .border_style(Style::new().fg(DIVIDER));
    let inner = border.inner(area);
    frame.render_widget(border, area);
    frame.render_widget(
        Paragraph::new(" TTYard").style(Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let sessions = &dashboard.sessions;
    if sessions.is_empty() {
        frame.render_widget(
            Paragraph::new(" No sessions").style(Style::new().fg(SECONDARY)),
            Rect::new(inner.x, inner.y + 2, inner.width, 1),
        );
        return;
    }
    let active = dashboard.pane.as_ref().map(|pane| pane.name.as_str());
    let selected = dashboard.selection.selected().filter(|_| active.is_none());
    let mut offset = dashboard.selection.offset().min(layout.scroll_limit(sessions));
    if let Some(index) = selected {
        let first = layout.scroll_limit(&sessions[..=index]);
        offset = offset.clamp(first, index);
    }
    let visible = layout.visible_sessions(sessions, offset);
    let mut entries = Vec::new();
    for session in &sessions[offset..offset + visible] {
        if !entries.is_empty() {
            entries.push(ListItem::new(vec![Line::default(); usize::from(SESSION_GAP)]));
        }
        entries.push(session_item(session, active == Some(session.name.as_str())));
    }
    let list = List::new(entries)
        .highlight_symbol("› ")
        .highlight_spacing(HighlightSpacing::Always)
        .highlight_style(Style::new().bg(SELECTED).add_modifier(Modifier::BOLD))
        .style(Style::new().fg(SECONDARY));
    // The rendered list alternates session entries and blank separators.
    let mut state = ListState::default().with_selected(selected.map(|index| 2 * (index - offset)));
    frame.render_stateful_widget(list, layout.session_rows(), &mut state);
    *dashboard.selection.offset_mut() = offset;
}

fn session_height(session: &SessionInfo) -> u16 {
    2 + u16::from(session.git_branch.is_some())
}

fn session_item(session: &SessionInfo, active: bool) -> ListItem<'_> {
    let status = session.status.as_str();
    let label = match status {
        "Waiting for you" => "Waiting",
        "Done" => "DONE",
        "Idle" => "IDLE",
        _ if session.exited => "Exited",
        _ => status,
    };
    let color = match status {
        "Working" | "Output" => ACCENT,
        "Waiting for you" => WAITING,
        "Done" => DONE,
        "Error" => ERROR,
        _ => SECONDARY,
    };
    let status = Span::styled(label, Style::new().fg(color));
    let separator = Span::styled(" · ", Style::new().fg(SECONDARY));
    let mut details = match session.agent.as_deref() {
        Some(CLAUDE_CODE) if matches!(label, "DONE" | "IDLE") => {
            vec![status, separator, Span::raw("Claude")]
        }
        Some(CLAUDE_CODE) if !session.exited => vec![Span::raw("Claude"), separator, status],
        Some(agent) => vec![status, separator, Span::raw(agent)],
        None => vec![status],
    };
    if session.marked {
        let mark = Span::styled("MARKED", Style::new().fg(MARKED).add_modifier(Modifier::BOLD));
        details.splice(0..0, [mark, Span::styled(" · ", Style::new().fg(SECONDARY))]);
    }
    let title = session.directory_name.as_deref().unwrap_or(&session.name);
    let mut lines = Vec::with_capacity(usize::from(session_height(session)));
    lines.push(Line::styled(title, Style::new().fg(TEXT)));
    if let Some(branch) = &session.git_branch {
        lines.push(Line::styled(branch, Style::new().fg(SECONDARY)));
    }
    lines.push(Line::from(details));
    let item = ListItem::new(lines);
    if active {
        item.style(Style::new().bg(ATTACHED).add_modifier(Modifier::BOLD))
    } else {
        item
    }
}

fn draw_screen(frame: &mut Frame<'_>, area: Rect, screen: &vt100::Screen, show_cursor: bool) {
    let (rows, cols) = screen.size();
    let (cursor_row, cursor_col) = screen.cursor_position();
    let top = if show_cursor { 0 } else { cursor_row.saturating_sub(area.height.saturating_sub(1)) };
    for row in 0..rows.get().saturating_sub(top).min(area.height) {
        for col in 0..cols.get().min(area.width) {
            if let Some(cell) = screen.cell(top + row, col) {
                if cell.is_wide_continuation() {
                    continue;
                }
                if let Some(target) = frame.buffer_mut().cell_mut((area.x + col, area.y + row)) {
                    target.set_style(cell_style(cell));
                    if cell.has_contents() {
                        target.set_symbol(cell.contents());
                    }
                }
            }
        }
    }
    if show_cursor && !screen.hide_cursor() && cursor_row < area.height {
        frame.set_cursor_position((area.x + cursor_col.min(area.width - 1), area.y + cursor_row));
    }
}

fn cell_style(cell: &vt100::Cell) -> Style {
    let mut modifiers = Modifier::empty();
    modifiers.set(Modifier::BOLD, cell.bold());
    modifiers.set(Modifier::DIM, cell.dim());
    modifiers.set(Modifier::ITALIC, cell.italic());
    modifiers.set(Modifier::UNDERLINED, cell.underline());
    modifiers.set(Modifier::REVERSED, cell.inverse());
    Style::new()
        .fg(color(cell.fgcolor()))
        .bg(color(cell.bgcolor()))
        .add_modifier(modifiers)
}

fn color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(index) => Color::Indexed(index),
        vt100::Color::Rgb(red, green, blue) => Color::Rgb(red, green, blue),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn terminal_output_stays_inside_its_pane() {
        let mut terminal = Terminal::new(TestBackend::new(40, 10)).unwrap();
        let mut screen = vt100::Parser::default();
        screen.process(b"old\x1b[2J\x1b[H\x1b[31mhello");
        terminal.draw(|frame| {
            frame.render_widget(Paragraph::new("TTYard"), Rect::new(0, 0, 12, 1));
            draw_screen(frame, Rect::new(13, 0, 27, 9), screen.screen(), true);
        }).unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 0)].symbol(), "T");
        assert_eq!(buffer[(13, 0)].symbol(), "h");
        assert_eq!(buffer[(13, 0)].fg, Color::Indexed(1));
    }

    #[test]
    fn preview_shows_recent_output_in_a_shorter_pane() {
        let mut terminal = Terminal::new(TestBackend::new(40, 5)).unwrap();
        let mut screen = vt100::Parser::default();
        screen.process(b"earlier\x1b[20;1H\x1b[32mrecent");
        terminal.draw(|frame| {
            draw_screen(frame, frame.area(), screen.screen(), false);
        }).unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 4)].symbol(), "r");
        assert_eq!(buffer[(0, 4)].fg, Color::Indexed(2));
    }

    #[test]
    fn sidebar_item_shows_folder_branch_and_agent_status() {
        let session = SessionInfo {
            name: "shell-1".to_string(),
            directory_name: Some("project".to_string()),
            git_branch: Some("feature/sidebar".to_string()),
            agent: Some(CLAUDE_CODE.to_string()),
            status: "Waiting for you".to_string(),
            attached: false,
            exited: false,
            marked: false,
        };
        let mut terminal = Terminal::new(TestBackend::new(20, 3)).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(List::new([session_item(&session, false)]), frame.area());
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| (0..20).map(|x| buffer[(x, y)].symbol()).collect::<String>();
        assert_eq!(row(0).trim_end(), "project");
        assert_eq!(row(1).trim_end(), "feature/sidebar");
        assert_eq!(row(2).trim_end(), "Claude · Waiting");
        assert_eq!(buffer[(0, 1)].fg, SECONDARY);
        assert_eq!(buffer[(9, 2)].fg, WAITING);

        let marked = SessionInfo { marked: true, ..session };
        let mut terminal = Terminal::new(TestBackend::new(30, 3)).unwrap();
        terminal
            .draw(|frame| frame.render_widget(List::new([session_item(&marked, false)]), frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = (0..30).map(|x| buffer[(x, 2)].symbol()).collect::<String>();
        assert_eq!(row.trim_end(), "MARKED · Claude · Waiting");
        assert_eq!(buffer[(0, 2)].fg, MARKED);
    }

    #[test]
    fn sidebar_clicks_match_the_scrolled_session_rows() {
        let layout = Layout::new(Rect::new(0, 0, 80, 10)).unwrap();
        let sessions: Vec<_> = (0..4).map(|index| SessionInfo {
            name: format!("shell-{index}"),
            directory_name: None,
            git_branch: (index % 2 == 1).then(|| "main".to_string()),
            agent: None,
            status: "Ready".to_string(),
            attached: false,
            exited: false,
            marked: false,
        }).collect();
        let offset = 1;
        assert_eq!(layout.visible_sessions(&sessions, offset), 2);
        assert_eq!(layout.scroll_limit(&sessions), 2);
        assert_eq!(layout.session_at(Position::new(3, 1), &sessions, offset), None);
        assert_eq!(layout.session_at(Position::new(3, 2), &sessions, offset), Some(1));
        assert_eq!(layout.session_at(Position::new(3, 3), &sessions, offset), Some(1));
        assert_eq!(layout.session_at(Position::new(3, 4), &sessions, offset), Some(1));
        assert_eq!(layout.session_at(Position::new(3, 5), &sessions, offset), None);
        assert_eq!(layout.session_at(Position::new(3, 6), &sessions, offset), Some(2));
        assert_eq!(layout.session_at(Position::new(3, 7), &sessions, offset), Some(2));
        assert_eq!(layout.session_at(Position::new(30, 6), &sessions, offset), None);
        assert_eq!(layout.session_at(Position::new(3, 8), &sessions, offset), None);

        let short = Layout::new(Rect::new(0, 0, 80, 6)).unwrap();
        assert_eq!(short.visible_sessions(&sessions, offset), 1);

        let mut dashboard = Dashboard {
            sessions,
            selection: ListState::default().with_selected(Some(offset)),
            pane: None,
            preview: None,
            notice: None,
            restorable: 0,
        };
        *dashboard.selection.offset_mut() = offset;
        let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
        terminal.draw(|frame| draw_sidebar(frame, &layout, &mut dashboard)).unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 2)].symbol(), "›");
        assert_eq!(buffer[(2, 5)].symbol(), " ");
        assert_eq!(buffer[(2, 5)].bg, BACKGROUND);
        assert_eq!(buffer[(2, 6)].symbol(), "s");

        dashboard.selection.select(Some(3));
        terminal.draw(|frame| draw_sidebar(frame, &layout, &mut dashboard)).unwrap();
        assert_eq!(dashboard.selection.offset(), 2);
        assert_eq!(terminal.backend().buffer()[(0, 5)].symbol(), "›");
    }
}
