use super::Dashboard;
use crate::protocol::{SessionInfo, Size};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph, Wrap},
};
use std::num::NonZeroU16;

struct Layout {
    sidebar: Rect,
    pane: Rect,
    footer: Rect,
}

impl Layout {
    fn new(area: Rect) -> Option<Self> {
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
    draw_sidebar(frame, layout.sidebar, dashboard);
    if let Some(pane) = &dashboard.pane {
        draw_screen(frame, layout.pane, pane.screen.screen());
    } else {
        let prompt = match dashboard.notice.as_deref() {
            Some(notice) => Paragraph::new(notice.replace(char::is_control, " "))
                .style(Style::new().fg(Color::Yellow)),
            None if dashboard.sessions.is_empty() => Paragraph::new("Press N to start a shell."),
            None => Paragraph::new("Select a session and press Enter."),
        };
        frame.render_widget(
            prompt.wrap(Wrap { trim: true }),
            Rect::new(layout.pane.x + 1, layout.pane.y + 1, layout.pane.width - 1, layout.pane.height - 1),
        );
    }

    let keys = match (dashboard.pane.is_some(), direct_attach, layout.footer.width >= 64) {
        (true, true, true) => " Ctrl+G Detach    Shift+Page Up/Down Scroll",
        (true, true, false) => " Ctrl+G Detach",
        (true, false, true) => " Ctrl+G Sessions    Shift+Page Up/Down Scroll",
        (true, false, false) => " Ctrl+G Sessions",
        (false, _, true) => " ↑/↓ Select  Enter Open  N Shell  C Claude  X Clear exited  Q Quit",
        (false, _, false) => " N Shell  C AI  X Clean  Q Quit",
    };
    frame.render_widget(Paragraph::new(keys).style(Style::new().fg(Color::Cyan)), layout.footer);
}

fn draw_sidebar(frame: &mut Frame<'_>, area: Rect, dashboard: &mut Dashboard) {
    let border = Block::new().borders(Borders::RIGHT).border_style(Style::new().fg(Color::DarkGray));
    let inner = border.inner(area);
    frame.render_widget(border, area);
    frame.render_widget(
        Paragraph::new(" TTYard").style(Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let entries = dashboard.sessions.iter().map(session_item);
    let highlight = if dashboard.pane.is_some() { Color::Indexed(236) } else { Color::Indexed(24) };
    let list = List::new(entries)
        .highlight_symbol("› ")
        .highlight_style(Style::new().bg(highlight).add_modifier(Modifier::BOLD));
    if dashboard.sessions.is_empty() {
        frame.render_widget(
            Paragraph::new(" No sessions").style(Style::new().fg(Color::DarkGray)),
            Rect::new(inner.x, inner.y + 2, inner.width, 1),
        );
    } else {
        frame.render_stateful_widget(
            list.style(Style::new().fg(Color::Gray)),
            Rect::new(inner.x, inner.y + 2, inner.width, inner.height - 2),
            &mut dashboard.selection,
        );
    }
}

fn session_item(session: &SessionInfo) -> ListItem<'_> {
    let status = session.status.as_str();
    let label = match status {
        "Waiting for you" => "Waiting",
        _ if session.exited => "Exited",
        _ => status,
    };
    let color = match status {
        "Working" | "Output" => Color::Cyan,
        "Waiting for you" => Color::Yellow,
        "Done" => Color::Green,
        "Error" => Color::Red,
        _ => Color::Gray,
    };
    let mut details = vec![Span::styled(label, Style::new().fg(color))];
    if let Some(agent) = &session.agent {
        details.push(Span::styled(" · ", Style::new().fg(Color::DarkGray)));
        details.push(Span::styled(agent, Style::new().fg(Color::Gray)));
    }
    ListItem::new(vec![
        Line::styled(&session.name, Style::new().fg(Color::White)),
        Line::from(details),
    ])
}

fn draw_screen(frame: &mut Frame<'_>, area: Rect, screen: &vt100::Screen) {
    let (rows, cols) = screen.size();
    for row in 0..rows.get().min(area.height) {
        for col in 0..cols.get().min(area.width) {
            if let Some(cell) = screen.cell(row, col) {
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
    if !screen.hide_cursor() {
        let (row, col) = screen.cursor_position();
        if row < area.height {
            frame.set_cursor_position((area.x + col.min(area.width - 1), area.y + row));
        }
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
            draw_screen(frame, Rect::new(13, 0, 27, 9), screen.screen());
        }).unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 0)].symbol(), "T");
        assert_eq!(buffer[(13, 0)].symbol(), "h");
        assert_eq!(buffer[(13, 0)].fg, Color::Indexed(1));
    }
}
