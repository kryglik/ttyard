use super::{Dashboard, style::SidebarStyle};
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
const MARKED_INK: Color = Color::Rgb(42, 21, 48);
// For the newer sidebar styles: dimmer text levels, gap rules, and card backgrounds.
const DIM: Color = Color::Rgb(132, 138, 148);
const FAINT: Color = Color::Rgb(90, 96, 106);
const RULE: Color = Color::Rgb(46, 50, 57);
const CARD: Color = Color::Rgb(32, 35, 41);
const CARD_SELECTED: Color = Color::Rgb(50, 59, 72);
const CARD_OPEN: Color = Color::Rgb(40, 48, 60);
const SESSION_GAP: u16 = 1;

pub(super) struct Layout {
    pub sidebar: Rect,
    pub pane: Rect,
    footer: Rect,
    style: SidebarStyle,
}

impl Layout {
    pub fn new(area: Rect, style: SidebarStyle) -> Option<Self> {
        if area.width < 34 || area.height < 6 {
            return None;
        }
        let left = (area.width / 3).clamp(12, 29);
        let height = area.height - 1;
        Some(Self {
            sidebar: Rect::new(area.x, area.y, left, height),
            pane: Rect::new(area.x + left, area.y, area.width - left, height),
            footer: Rect::new(area.x, area.y + height, area.width, 1),
            style,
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
            let end = used + u32::from(session_height(session, self.style));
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
            let height = session_height(session, self.style);
            if row < height {
                return Some(index);
            }
            row = row.checked_sub(height + SESSION_GAP)?;
        }
        None
    }
}

pub(super) fn pane_size(area: Rect) -> Size {
    Layout::new(area, SidebarStyle::default()).map_or_else(Size::default, |layout| {
        Size {
            cols: NonZeroU16::new(layout.pane.width).unwrap(),
            rows: NonZeroU16::new(layout.pane.height).unwrap(),
        }
        .bounded()
    })
}

pub(super) fn draw(frame: &mut Frame<'_>, dashboard: &mut Dashboard, direct_attach: bool) {
    let Some(layout) = Layout::new(frame.area(), dashboard.style) else {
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
            format!(" ↑/↓ Preview  Enter Open  N Shell  C Claude  M Mark{restore}  S Style  X Clean  Q Quit"),
            format!(" ↑/↓ Preview  Enter Open  N Shell  C Claude  M Mark{restore}  S Style  Q Quit"),
            format!(" ↑↓ Preview  ↵ Open  N New  M Mark{restore}  S Style  Q Quit"),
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
    let style = layout.style;
    // The rail marks each session itself, so it needs no selection arrow.
    let (symbol, spacing) = match style {
        SidebarStyle::Rail => ("", HighlightSpacing::Never),
        _ => ("› ", HighlightSpacing::Always),
    };
    let width = layout.session_rows().width.saturating_sub(symbol.chars().count() as u16);
    let gap = match style {
        SidebarStyle::Dividers => {
            Line::styled("─".repeat(usize::from(width.saturating_sub(1))), Style::new().fg(RULE))
        }
        _ => Line::default(),
    };
    let mut entries = Vec::new();
    for session in &sessions[offset..offset + visible] {
        if !entries.is_empty() {
            entries.push(ListItem::new(vec![gap.clone(); usize::from(SESSION_GAP)]));
        }
        entries.push(session_item(session, active == Some(session.name.as_str()), style, width));
    }
    let selected_background = if style == SidebarStyle::Cards { CARD_SELECTED } else { SELECTED };
    let list = List::new(entries)
        .highlight_symbol(symbol)
        .highlight_spacing(spacing)
        .highlight_style(Style::new().bg(selected_background).add_modifier(Modifier::BOLD))
        .style(Style::new().fg(SECONDARY));
    // The rendered list alternates session entries and blank separators.
    let mut state = ListState::default().with_selected(selected.map(|index| 2 * (index - offset)));
    frame.render_stateful_widget(list, layout.session_rows(), &mut state);
    *dashboard.selection.offset_mut() = offset;
}

fn session_height(session: &SessionInfo, style: SidebarStyle) -> u16 {
    match style {
        SidebarStyle::Compact => 2,
        _ => 2 + u16::from(session.git_branch.is_some()),
    }
}

/// `width` is the room for text, after the selection arrow.
fn session_item(session: &SessionInfo, active: bool, style: SidebarStyle, width: u16) -> ListItem<'_> {
    let title = session.directory_name.as_deref().unwrap_or(&session.name);
    let lines = match style {
        SidebarStyle::Classic => classic_lines(session, title),
        SidebarStyle::Compact => compact_lines(session, title, usize::from(width)),
        SidebarStyle::Rail => clear_lines(session, title, true),
        SidebarStyle::Hierarchy | SidebarStyle::Cards | SidebarStyle::Dividers => clear_lines(session, title, false),
    };
    let mut item = Style::new();
    if style == SidebarStyle::Cards {
        item = item.bg(CARD);
    }
    if active {
        item = item.bg(if style == SidebarStyle::Cards { CARD_OPEN } else { ATTACHED }).add_modifier(Modifier::BOLD);
    }
    ListItem::new(lines).style(item)
}

fn classic_lines<'a>(session: &'a SessionInfo, title: &'a str) -> Vec<Line<'a>> {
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
    let mut lines = vec![Line::styled(title, Style::new().fg(TEXT))];
    if let Some(branch) = &session.git_branch {
        lines.push(Line::styled(branch, Style::new().fg(SECONDARY)));
    }
    lines.push(Line::from(details));
    lines
}

/// Bold title, dim branch, and the status first. Statuses that need no attention fade back.
fn clear_lines<'a>(session: &'a SessionInfo, title: &'a str, rail: bool) -> Vec<Line<'a>> {
    let look = Look::of(session);
    let edge = |mut spans: Vec<Span<'a>>| {
        if rail {
            spans.insert(0, Span::styled("▎ ", Style::new().fg(look.rail)));
        }
        Line::from(spans)
    };
    let mut lines = vec![edge(vec![Span::styled(title, Style::new().fg(TEXT).add_modifier(Modifier::BOLD))])];
    if let Some(branch) = &session.git_branch {
        lines.push(edge(vec![Span::styled(branch.as_str(), Style::new().fg(DIM))]));
    }
    let mut details = Vec::new();
    if session.marked {
        details.push(Span::styled(" MARKED ", Style::new().fg(MARKED_INK).bg(MARKED).add_modifier(Modifier::BOLD)));
        details.push(Span::raw(" "));
    }
    details.push(Span::styled(look.label, look.style()));
    if let Some(agent) = agent_label(session) {
        details.push(Span::styled(" · ", Style::new().fg(FAINT)));
        details.push(Span::styled(agent, Style::new().fg(DIM)));
    }
    lines.push(edge(details));
    lines
}

/// The title with its status at the right edge, then the branch and agent on one dim line.
fn compact_lines<'a>(session: &'a SessionInfo, title: &'a str, width: usize) -> Vec<Line<'a>> {
    // Keep the status off the sidebar's border.
    let width = width.saturating_sub(1);
    let look = Look::of(session);
    let label = look.label.to_uppercase();
    let mut first = Vec::new();
    if session.marked {
        first.push(Span::styled("● ", Style::new().fg(MARKED)));
    }
    let used: usize = first.iter().map(|span| span.content.chars().count()).sum();
    let room = width.saturating_sub(used + label.chars().count() + 1);
    let title = fit(title, room);
    let gap = room.saturating_sub(title.chars().count()) + 1;
    first.push(Span::styled(title, Style::new().fg(TEXT).add_modifier(Modifier::BOLD)));
    first.push(Span::raw(" ".repeat(gap)));
    first.push(Span::styled(label, look.style()));
    let details = [session.git_branch.as_deref(), agent_label(session)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let details = if details.is_empty() { "shell".to_string() } else { details };
    vec![Line::from(first), Line::styled(fit(&details, width), Style::new().fg(DIM))]
}

/// How a status reads in the newer styles.
struct Look<'a> {
    label: &'a str,
    color: Color,
    rail: Color,
    needs_attention: bool,
}

impl<'a> Look<'a> {
    fn of(session: &'a SessionInfo) -> Self {
        let (label, color, needs_attention) = match session.status.as_str() {
            _ if session.exited => ("Exited", FAINT, false),
            "Working" => ("Working", ACCENT, true),
            "Output" => ("Output", ACCENT, true),
            "Waiting for you" => ("Waiting", WAITING, true),
            "Done" => ("Done", DONE, true),
            "Error" => ("Error", ERROR, true),
            status => (status, DIM, false),
        };
        let rail = match (session.exited, needs_attention) {
            (true, _) => RULE,
            (false, true) => color,
            (false, false) => FAINT,
        };
        Self { label, color, rail, needs_attention }
    }

    fn style(&self) -> Style {
        let style = Style::new().fg(self.color);
        if self.needs_attention { style.add_modifier(Modifier::BOLD) } else { style }
    }
}

fn agent_label(session: &SessionInfo) -> Option<&str> {
    match session.agent.as_deref()? {
        CLAUDE_CODE => Some("Claude"),
        agent => Some(agent),
    }
}

/// Shortens text to `width` characters, ending with an ellipsis when it had to cut.
fn fit(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut short: String = text.chars().take(width.saturating_sub(1)).collect();
    if width > 0 {
        short.push('…');
    }
    short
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
                frame.render_widget(List::new([session_item(&session, false, SidebarStyle::Classic, 20)]), frame.area());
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
            .draw(|frame| frame.render_widget(List::new([session_item(&marked, false, SidebarStyle::Classic, 30)]), frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = (0..30).map(|x| buffer[(x, 2)].symbol()).collect::<String>();
        assert_eq!(row.trim_end(), "MARKED · Claude · Waiting");
        assert_eq!(buffer[(0, 2)].fg, MARKED);
    }

    #[test]
    fn sidebar_clicks_match_the_scrolled_session_rows() {
        let layout = Layout::new(Rect::new(0, 0, 80, 10), SidebarStyle::Classic).unwrap();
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

        let short = Layout::new(Rect::new(0, 0, 80, 6), SidebarStyle::Classic).unwrap();
        assert_eq!(short.visible_sessions(&sessions, offset), 1);

        let mut dashboard = Dashboard {
            sessions,
            selection: ListState::default().with_selected(Some(offset)),
            pane: None,
            preview: None,
            notice: None,
            restorable: 0,
            style: SidebarStyle::Classic,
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

    fn draw_styled(style: SidebarStyle, sessions: Vec<SessionInfo>, selected: usize) -> Vec<Vec<(String, Color, Color)>> {
        let area = Rect::new(0, 0, 90, 14);
        let layout = Layout::new(area, style).unwrap();
        let mut dashboard = Dashboard {
            sessions,
            selection: ListState::default().with_selected(Some(selected)),
            pane: None,
            preview: None,
            notice: None,
            restorable: 0,
            style,
        };
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|frame| draw_sidebar(frame, &layout, &mut dashboard)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..area.height)
            .map(|y| {
                (0..layout.sidebar.width - 1)
                    .map(|x| {
                        let cell = &buffer[(x, y)];
                        (cell.symbol().to_string(), cell.fg, cell.bg)
                    })
                    .collect()
            })
            .collect()
    }

    fn text(row: &[(String, Color, Color)]) -> String {
        row.iter().map(|(symbol, _, _)| symbol.as_str()).collect::<String>().trim_end().to_string()
    }

    fn example_sessions() -> Vec<SessionInfo> {
        let session = |name: &str, branch: Option<&str>, status: &str, marked| SessionInfo {
            name: name.to_string(),
            directory_name: None,
            git_branch: branch.map(str::to_string),
            agent: Some(CLAUDE_CODE.to_string()),
            status: status.to_string(),
            attached: false,
            exited: false,
            marked,
        };
        vec![
            session("billing-service", Some("main"), "Waiting for you", false),
            session("infra", None, "Idle", true),
        ]
    }

    #[test]
    fn newer_styles_put_the_status_first_and_dim_quiet_sessions() {
        let rows = draw_styled(SidebarStyle::Hierarchy, example_sessions(), 0);
        assert_eq!(text(&rows[2]), "› billing-service");
        assert_eq!(text(&rows[3]), "  main");
        assert_eq!(text(&rows[4]), "  Waiting · Claude");
        assert_eq!(rows[3][2].1, DIM);
        assert_eq!(rows[4][2].1, WAITING);
        assert_eq!(text(&rows[7]), "   MARKED  Idle · Claude");
        assert_eq!(rows[7][3].2, MARKED);
        assert_eq!(rows[7][11].1, DIM);
    }

    #[test]
    fn the_rail_runs_down_each_session_in_its_status_color() {
        let rows = draw_styled(SidebarStyle::Rail, example_sessions(), 1);
        for row in &rows[2..5] {
            assert_eq!((row[0].0.as_str(), row[0].1), ("▎", WAITING));
        }
        assert_eq!(text(&rows[5]), "");
        assert_eq!(text(&rows[6]), "▎ infra");
        assert_eq!(rows[6][0].1, FAINT);
        assert_eq!(rows[6][0].2, SELECTED);
    }

    #[test]
    fn cards_and_dividers_set_sessions_apart() {
        let cards = draw_styled(SidebarStyle::Cards, example_sessions(), 1);
        assert_eq!(cards[2][5].2, CARD);
        assert_eq!(cards[5][5].2, BACKGROUND);
        assert_eq!(cards[6][5].2, CARD_SELECTED);

        let dividers = draw_styled(SidebarStyle::Dividers, example_sessions(), 0);
        assert_eq!(dividers[5][2].0, "─");
        assert_eq!(dividers[5][2].1, RULE);
    }

    #[test]
    fn compact_rows_show_the_status_at_the_right_edge() {
        let rows = draw_styled(SidebarStyle::Compact, example_sessions(), 0);
        let width = rows[2].len();
        assert_eq!(text(&rows[2]), format!("› billing-service{}WAITING", " ".repeat(width - 2 - 15 - 7 - 1)));
        assert_eq!(text(&rows[3]), "  main · Claude");
        assert_eq!(text(&rows[4]), "");
        assert!(text(&rows[5]).starts_with("  ● infra"));
        assert!(text(&rows[5]).ends_with("IDLE"));

        let layout = Layout::new(Rect::new(0, 0, 90, 14), SidebarStyle::Compact).unwrap();
        let sessions = example_sessions();
        assert_eq!(layout.session_at(Position::new(3, 3), &sessions, 0), Some(0));
        assert_eq!(layout.session_at(Position::new(3, 4), &sessions, 0), None);
        assert_eq!(layout.session_at(Position::new(3, 5), &sessions, 0), Some(1));
        assert_eq!(layout.session_at(Position::new(3, 7), &sessions, 0), None);
    }
}
