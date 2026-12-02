use super::{
    Dashboard,
    appearance::{Column, DESIGNS, Design, Menu, PALETTES, Palette},
};
use crate::{
    agents::CLAUDE_CODE,
    protocol::{SessionInfo, Size},
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, HighlightSpacing, List, ListItem, ListState, Paragraph, Wrap},
};
use std::num::NonZeroU16;

pub(super) struct Layout {
    pub sidebar: Rect,
    pub pane: Rect,
    footer: Rect,
    design: Design,
}

impl Layout {
    pub fn new(area: Rect, design: Design) -> Option<Self> {
        if area.width < 34 || area.height < 6 {
            return None;
        }
        let left = (area.width / 3).clamp(12, 29);
        let height = area.height - 1;
        Some(Self {
            sidebar: Rect::new(area.x, area.y, left, height),
            pane: Rect::new(area.x + left, area.y, area.width - left, height),
            footer: Rect::new(area.x, area.y + height, area.width, 1),
            design,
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
            let end = used + u32::from(session_height(session, self.design));
            used = end + u32::from(self.design.gap());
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
            let height = session_height(session, self.design);
            if row < height {
                return Some(index);
            }
            row = row.checked_sub(height + self.design.gap())?;
        }
        None
    }

    /// Where the appearance menu sits: over the terminal pane, so the sidebar shows each choice.
    pub fn menu(&self) -> MenuLayout {
        let width = self.pane.width.saturating_sub(2).min(58);
        let rows = DESIGNS.len().max(PALETTES.len()) as u16;
        let height = self.pane.height.saturating_sub(2).min(rows + 9);
        let area = Rect::new(
            self.pane.x + (self.pane.width - width) / 2,
            self.pane.y + (self.pane.height - height) / 2,
            width,
            height,
        );
        let inner = Rect::new(area.x + 2, area.y + 1, area.width.saturating_sub(4), area.height.saturating_sub(2));
        let half = inner.width / 2;
        let list_height = rows.min(inner.height.saturating_sub(6));
        MenuLayout {
            area,
            designs: Rect::new(inner.x, inner.y + 3, half.saturating_sub(1), list_height),
            colors: Rect::new(inner.x + half + 1, inner.y + 3, inner.width - half - 1, list_height),
            inner,
        }
    }
}

pub(super) struct MenuLayout {
    pub area: Rect,
    inner: Rect,
    designs: Rect,
    colors: Rect,
}

impl MenuLayout {
    /// The entry under the mouse.
    pub fn entry_at(&self, position: Position) -> Option<(Column, usize)> {
        let (column, rows, count) = if self.designs.contains(position) {
            (Column::Design, self.designs, DESIGNS.len())
        } else if self.colors.contains(position) {
            (Column::Colors, self.colors, PALETTES.len())
        } else {
            return None;
        };
        let index = usize::from(position.y - rows.y);
        (index < count).then_some((column, index))
    }
}

pub(super) fn pane_size(area: Rect) -> Size {
    Layout::new(area, Design::default()).map_or_else(Size::default, |layout| {
        Size {
            cols: NonZeroU16::new(layout.pane.width).unwrap(),
            rows: NonZeroU16::new(layout.pane.height).unwrap(),
        }
        .bounded()
    })
}

pub(super) fn draw(frame: &mut Frame<'_>, dashboard: &mut Dashboard, direct_attach: bool) {
    let Some(layout) = Layout::new(frame.area(), dashboard.appearance.design) else {
        frame.render_widget(Paragraph::new("Resize the terminal."), frame.area());
        return;
    };
    let palette = dashboard.appearance.palette();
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
    if let Some(menu) = &dashboard.menu {
        draw_menu(frame, &layout, menu, dashboard.appearance.design, dashboard.appearance.palette);
    }

    let restore = if dashboard.restorable > 0 { "  R Restore" } else { "" };
    let keys = match (dashboard.pane.is_some(), direct_attach, layout.footer.width >= 64) {
        _ if dashboard.menu.is_some() => " ↑/↓ Choose  ←/→ Design or colors  Enter Keep  Esc Undo".into(),
        (true, true, true) => " Ctrl+G Detach    Shift+Page Up/Down Scroll".into(),
        (true, true, false) => " Ctrl+G Detach".into(),
        (true, false, true) => " Ctrl+G Sidebar    Shift+Page Up/Down Scroll".into(),
        (true, false, false) => " Ctrl+G Sidebar".into(),
        (false, _, _) => [
            format!(" ↑/↓ Preview  Enter Open  N Shell  C Claude  M Mark{restore}  S Look  X Clean  Q Quit"),
            format!(" ↑/↓ Preview  Enter Open  N Shell  C Claude  M Mark{restore}  S Look  Q Quit"),
            format!(" ↑↓ Preview  ↵ Open  N New  M Mark{restore}  S Look  Q Quit"),
            " ↑↓ Preview  ↵ Open  N New  Q Quit".to_string(),
        ]
        .into_iter()
        .find(|keys| keys.chars().count() <= usize::from(layout.footer.width))
        .unwrap_or_else(|| " ↵ Open  Q Quit".into()),
    };
    let footer_style = Style::new().bg(palette.background);
    let footer = if let Some(notice) = dashboard.notice.as_deref() {
        Paragraph::new(notice.replace(char::is_control, " ")).style(footer_style.fg(palette.waiting))
    } else {
        Paragraph::new(keys).style(footer_style.fg(palette.text))
    };
    frame.render_widget(footer, layout.footer);
}

fn draw_sidebar(frame: &mut Frame<'_>, layout: &Layout, dashboard: &mut Dashboard) {
    let palette = dashboard.appearance.palette();
    let area = layout.sidebar;
    let border = Block::new()
        .style(Style::new().bg(palette.background))
        .borders(Borders::RIGHT)
        .border_style(Style::new().fg(palette.divider));
    let inner = border.inner(area);
    frame.render_widget(border, area);
    frame.render_widget(
        Paragraph::new(" TTYard").style(Style::new().fg(palette.accent).add_modifier(Modifier::BOLD)),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let sessions = &dashboard.sessions;
    if sessions.is_empty() {
        frame.render_widget(
            Paragraph::new(" No sessions").style(Style::new().fg(palette.secondary)),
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
    let design = layout.design;
    // The rail and the frames mark each session themselves, so they need no selection arrow.
    let (symbol, spacing) = match design {
        Design::Rail | Design::Boxes => ("", HighlightSpacing::Never),
        _ => ("› ", HighlightSpacing::Always),
    };
    let width = layout.session_rows().width.saturating_sub(symbol.chars().count() as u16);
    let gap = match design {
        Design::Dividers => {
            Line::styled("─".repeat(usize::from(width.saturating_sub(1))), Style::new().fg(palette.rule))
        }
        _ => Line::default(),
    };
    let mut entries = Vec::new();
    for (index, session) in sessions.iter().enumerate().skip(offset).take(visible) {
        if !entries.is_empty() && design.gap() > 0 {
            entries.push(ListItem::new(vec![gap.clone(); usize::from(design.gap())]));
        }
        let state = if active == Some(session.name.as_str()) {
            ItemState::Open
        } else if selected == Some(index) {
            ItemState::Selected
        } else {
            ItemState::Plain
        };
        entries.push(session_item(session, state, design, palette, width));
    }
    let selected_background = if design == Design::Cards { palette.card_selected } else { palette.selected };
    let list = List::new(entries)
        .highlight_symbol(symbol)
        .highlight_spacing(spacing)
        .highlight_style(Style::new().bg(selected_background).add_modifier(Modifier::BOLD))
        .style(Style::new().fg(palette.secondary));
    // With a gap, the rendered list alternates session entries and separators.
    let stride = if design.gap() > 0 { 2 } else { 1 };
    let mut state = ListState::default().with_selected(selected.map(|index| stride * (index - offset)));
    frame.render_stateful_widget(list, layout.session_rows(), &mut state);
    *dashboard.selection.offset_mut() = offset;
}

fn draw_menu(frame: &mut Frame<'_>, layout: &Layout, menu: &Menu, design: Design, palette_index: usize) {
    let palette = &PALETTES[palette_index];
    let geometry = layout.menu();
    let base = Style::new().bg(palette.background).fg(palette.text);
    frame.render_widget(Clear, geometry.area);
    frame.render_widget(
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(palette.accent))
            .title(" Look ")
            .title_style(Style::new().fg(palette.accent).add_modifier(Modifier::BOLD))
            .style(base),
        geometry.area,
    );
    let inner = geometry.inner;
    frame.render_widget(
        Paragraph::new("Design and colors change independently.").style(base.fg(palette.dim)),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let heading = |text, column| {
        let style = if menu.column == column {
            Style::new().fg(palette.accent).add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::new().fg(palette.secondary).add_modifier(Modifier::BOLD)
        };
        Paragraph::new(text).style(style)
    };
    frame.render_widget(heading("Design", Column::Design), Rect::new(geometry.designs.x, inner.y + 2, geometry.designs.width, 1));
    frame.render_widget(heading("Colors", Column::Colors), Rect::new(geometry.colors.x, inner.y + 2, geometry.colors.width, 1));

    let entry = |text: &str, chosen: bool, focused: bool, extra: Vec<Span<'static>>| {
        let marker = if chosen { "● " } else { "  " };
        let mut style = Style::new().fg(if chosen { palette.text } else { palette.secondary });
        if chosen && focused {
            style = style.bg(palette.selected).add_modifier(Modifier::BOLD);
        }
        let mut spans = vec![Span::styled(format!("{marker}{text}"), style)];
        spans.extend(extra);
        Line::from(spans)
    };
    let designs: Vec<_> = DESIGNS
        .iter()
        .map(|option| entry(option.name(), *option == design, menu.column == Column::Design, Vec::new()))
        .collect();
    frame.render_widget(Paragraph::new(designs).style(base), geometry.designs);
    let colors: Vec<_> = PALETTES
        .iter()
        .enumerate()
        .map(|(index, option)| {
            // A swatch of each palette's status colors.
            let swatch = [option.working, option.waiting, option.done, option.error, option.marked]
                .into_iter()
                .map(|color| Span::styled("■", Style::new().fg(color).bg(option.background)))
                .collect();
            let chosen = index == palette_index;
            let name = format!("{:<15}", option.name);
            entry(&name, chosen, menu.column == Column::Colors, swatch)
        })
        .collect();
    frame.render_widget(Paragraph::new(colors).style(base), geometry.colors);

    let description = match menu.column {
        Column::Design => design.description(),
        Column::Colors => palette.description,
    };
    let below = geometry.designs.y + geometry.designs.height + 1;
    if below < inner.y + inner.height {
        frame.render_widget(
            Paragraph::new(description).style(base.fg(palette.dim)).wrap(Wrap { trim: true }),
            Rect::new(inner.x, below, inner.width, inner.y + inner.height - below),
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemState {
    Plain,
    Selected,
    Open,
}

fn session_height(session: &SessionInfo, design: Design) -> u16 {
    let branch = u16::from(session.git_branch.is_some());
    match design {
        Design::Dots => 1,
        Design::Compact => 2,
        Design::Boxes => 3 + branch,
        _ => 2 + branch,
    }
}

/// `width` is the room for text, after the selection arrow.
fn session_item<'a>(
    session: &'a SessionInfo,
    state: ItemState,
    design: Design,
    palette: &'static Palette,
    width: u16,
) -> ListItem<'a> {
    let title = session.directory_name.as_deref().unwrap_or(&session.name);
    let width = usize::from(width);
    let look = Look::of(session, palette);
    let lines = match design {
        Design::Classic => classic_lines(session, title, palette),
        Design::Compact => compact_lines(session, title, &look, palette, width),
        Design::Dots => vec![dot_line(session, title, &look, palette, width)],
        Design::Boxes => box_lines(session, title, &look, palette, width, state == ItemState::Selected),
        Design::Rail => clear_lines(session, title, &look, palette, true, false),
        Design::Badges => clear_lines(session, title, &look, palette, false, true),
        Design::Hierarchy | Design::Cards | Design::Dividers | Design::Tinted => {
            clear_lines(session, title, &look, palette, false, false)
        }
    };
    let mut item = Style::new();
    match design {
        Design::Cards => item = item.bg(palette.card),
        Design::Tinted if look.needs_attention => item = item.bg(tint(look.color, palette)),
        _ => {}
    }
    if state == ItemState::Open {
        item = item.bg(if design == Design::Cards { palette.card_open } else { palette.attached }).add_modifier(Modifier::BOLD);
    }
    ListItem::new(lines).style(item)
}

fn classic_lines<'a>(session: &'a SessionInfo, title: &'a str, palette: &Palette) -> Vec<Line<'a>> {
    let status = session.status.as_str();
    let label = match status {
        "Waiting for you" => "Waiting",
        "Done" => "DONE",
        "Idle" => "IDLE",
        _ if session.exited => "Exited",
        _ => status,
    };
    let color = match status {
        "Working" | "Output" => palette.working,
        "Waiting for you" => palette.waiting,
        "Done" => palette.done,
        "Error" => palette.error,
        _ => palette.secondary,
    };
    let status = Span::styled(label, Style::new().fg(color));
    let separator = Span::styled(" · ", Style::new().fg(palette.secondary));
    let mut details = match session.agent.as_deref() {
        Some(CLAUDE_CODE) if matches!(label, "DONE" | "IDLE") => {
            vec![status, separator, Span::raw("Claude")]
        }
        Some(CLAUDE_CODE) if !session.exited => vec![Span::raw("Claude"), separator, status],
        Some(agent) => vec![status, separator, Span::raw(agent)],
        None => vec![status],
    };
    if session.marked {
        let mark = Span::styled("MARKED", Style::new().fg(palette.marked).add_modifier(Modifier::BOLD));
        details.splice(0..0, [mark, Span::styled(" · ", Style::new().fg(palette.secondary))]);
    }
    let mut lines = vec![Line::styled(title, Style::new().fg(palette.text))];
    if let Some(branch) = &session.git_branch {
        lines.push(Line::styled(branch, Style::new().fg(palette.secondary)));
    }
    lines.push(Line::from(details));
    lines
}

/// Bold title, dim branch, and the status first. Statuses that need no attention fade back.
fn clear_lines<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    look: &Look<'a>,
    palette: &Palette,
    rail: bool,
    badge: bool,
) -> Vec<Line<'a>> {
    let edge = |mut spans: Vec<Span<'a>>| {
        if rail {
            spans.insert(0, Span::styled("▎ ", Style::new().fg(look.rail)));
        }
        Line::from(spans)
    };
    let mut lines = vec![edge(vec![Span::styled(title, Style::new().fg(palette.text).add_modifier(Modifier::BOLD))])];
    if let Some(branch) = &session.git_branch {
        lines.push(edge(vec![Span::styled(branch.as_str(), Style::new().fg(palette.dim))]));
    }
    let mut details = Vec::new();
    if session.marked {
        details.push(mark_badge(palette));
        details.push(Span::raw(" "));
    }
    if badge {
        let style = if look.needs_attention {
            Style::new().fg(palette.background).bg(look.color).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(palette.secondary).bg(palette.card)
        };
        details.push(Span::styled(format!(" {} ", look.label.to_uppercase()), style));
    } else {
        details.push(Span::styled(look.label, look.style()));
    }
    if let Some(agent) = agent_label(session) {
        let separator = if badge { " " } else { " · " };
        details.push(Span::styled(separator, Style::new().fg(palette.faint)));
        details.push(Span::styled(agent, Style::new().fg(palette.dim)));
    }
    lines.push(edge(details));
    lines
}

fn mark_badge(palette: &Palette) -> Span<'static> {
    Span::styled(" MARKED ", Style::new().fg(palette.marked_ink).bg(palette.marked).add_modifier(Modifier::BOLD))
}

/// The title with its status at the right edge, then the branch and agent on one dim line.
fn compact_lines<'a>(session: &'a SessionInfo, title: &'a str, look: &Look<'a>, palette: &Palette, width: usize) -> Vec<Line<'a>> {
    // Keep the status off the sidebar's border.
    let width = width.saturating_sub(1);
    let first = title_with_status(session, title, look, palette, width, "● ");
    let details = [session.git_branch.as_deref(), agent_label(session)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let details = if details.is_empty() { "shell".to_string() } else { details };
    vec![first, Line::styled(fit(&details, width), Style::new().fg(palette.dim))]
}

/// One line: a dot in the status color, the title, and the status at the right edge.
fn dot_line<'a>(session: &'a SessionInfo, title: &'a str, look: &Look<'a>, palette: &Palette, width: usize) -> Line<'a> {
    let width = width.saturating_sub(1);
    let dot = Span::styled("● ", Style::new().fg(if session.marked { palette.marked } else { look.rail }));
    let mut line = title_with_status(session, title, look, palette, width.saturating_sub(2), "");
    line.spans.insert(0, dot);
    line
}

/// The title, padding, and the status label so that the label ends at `width`.
fn title_with_status<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    look: &Look<'a>,
    palette: &Palette,
    width: usize,
    mark: &'static str,
) -> Line<'a> {
    let label = look.label.to_uppercase();
    let mut spans = Vec::new();
    if session.marked && !mark.is_empty() {
        spans.push(Span::styled(mark, Style::new().fg(palette.marked)));
    }
    let used: usize = spans.iter().map(|span| span.content.chars().count()).sum();
    let room = width.saturating_sub(used + label.chars().count() + 1);
    let title = fit(title, room);
    let gap = room.saturating_sub(title.chars().count()) + 1;
    let title_style = if session.marked && mark.is_empty() {
        Style::new().fg(palette.marked).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(palette.text).add_modifier(Modifier::BOLD)
    };
    spans.push(Span::styled(title, title_style));
    spans.push(Span::raw(" ".repeat(gap)));
    spans.push(Span::styled(label, look.style()));
    Line::from(spans)
}

/// A frame in the status color with the title in its top edge.
fn box_lines<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    look: &Look<'a>,
    palette: &Palette,
    width: usize,
    selected: bool,
) -> Vec<Line<'a>> {
    // Keep the frame off the sidebar's border.
    let width = width.saturating_sub(1).max(6);
    let frame = Style::new().fg(if selected { palette.accent } else { look.rail });
    let inside = width - 4;
    let title = fit(title, width.saturating_sub(6));
    let fill = width.saturating_sub(5 + title.chars().count());
    let title_style = if session.marked {
        Style::new().fg(palette.marked).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(palette.text).add_modifier(Modifier::BOLD)
    };
    let mut lines = vec![Line::from(vec![
        Span::styled("╭─ ", frame),
        Span::styled(title, title_style),
        Span::styled(format!(" {}╮", "─".repeat(fill)), frame),
    ])];
    let row = |content: Vec<Span<'a>>| {
        let used: usize = content.iter().map(|span| span.content.chars().count()).sum();
        let mut spans = vec![Span::styled("│ ", frame)];
        spans.extend(content);
        spans.push(Span::raw(" ".repeat(inside.saturating_sub(used))));
        spans.push(Span::styled(" │", frame));
        Line::from(spans)
    };
    if let Some(branch) = &session.git_branch {
        lines.push(row(vec![Span::styled(fit(branch, inside), Style::new().fg(palette.dim))]));
    }
    let mut details = vec![Span::styled(look.label, look.style())];
    if let Some(agent) = agent_label(session) {
        details.push(Span::styled(" · ", Style::new().fg(palette.faint)));
        details.push(Span::styled(agent, Style::new().fg(palette.dim)));
    }
    if session.marked {
        details.push(Span::styled(" · ", Style::new().fg(palette.faint)));
        details.push(Span::styled("MARKED", Style::new().fg(palette.marked).add_modifier(Modifier::BOLD)));
    }
    let used: usize = details.iter().map(|span| span.content.chars().count()).sum();
    if used > inside {
        details = vec![Span::styled(fit(look.label, inside), look.style())];
    }
    lines.push(row(details));
    lines.push(Line::styled(format!("╰{}╯", "─".repeat(width - 2)), frame));
    lines
}

/// How a status reads in the newer designs.
struct Look<'a> {
    label: &'a str,
    color: Color,
    rail: Color,
    needs_attention: bool,
}

impl<'a> Look<'a> {
    fn of(session: &'a SessionInfo, palette: &Palette) -> Self {
        let (label, color, needs_attention) = match session.status.as_str() {
            _ if session.exited => ("Exited", palette.faint, false),
            "Working" => ("Working", palette.working, true),
            "Output" => ("Output", palette.working, true),
            "Waiting for you" => ("Waiting", palette.waiting, true),
            "Done" => ("Done", palette.done, true),
            "Error" => ("Error", palette.error, true),
            status => (status, palette.dim, false),
        };
        let rail = match (session.exited, needs_attention) {
            (true, _) => palette.rule,
            (false, true) => color,
            (false, false) => palette.faint,
        };
        Self { label, color, rail, needs_attention }
    }

    fn style(&self) -> Style {
        let style = Style::new().fg(self.color);
        if self.needs_attention { style.add_modifier(Modifier::BOLD) } else { style }
    }
}

/// A dark wash of a status color over the sidebar background.
fn tint(color: Color, palette: &Palette) -> Color {
    match (color, palette.background) {
        (Color::Rgb(red, green, blue), Color::Rgb(base_red, base_green, base_blue)) => {
            let mix = |over: u8, under: u8| ((u16::from(over) * 3 + u16::from(under) * 13) / 16) as u8;
            Color::Rgb(mix(red, base_red), mix(green, base_green), mix(blue, base_blue))
        }
        _ => palette.card,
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
    use crate::ui::appearance::Appearance;
    use ratatui::{Terminal, backend::TestBackend};

    const SLATE: Palette = PALETTES[0];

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
                frame.render_widget(List::new([session_item(&session, ItemState::Plain, Design::Classic, &PALETTES[0], 20)]), frame.area());
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| (0..20).map(|x| buffer[(x, y)].symbol()).collect::<String>();
        assert_eq!(row(0).trim_end(), "project");
        assert_eq!(row(1).trim_end(), "feature/sidebar");
        assert_eq!(row(2).trim_end(), "Claude · Waiting");
        assert_eq!(buffer[(0, 1)].fg, SLATE.secondary);
        assert_eq!(buffer[(9, 2)].fg, SLATE.waiting);

        let marked = SessionInfo { marked: true, ..session };
        let mut terminal = Terminal::new(TestBackend::new(30, 3)).unwrap();
        terminal
            .draw(|frame| frame.render_widget(List::new([session_item(&marked, ItemState::Plain, Design::Classic, &PALETTES[0], 30)]), frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = (0..30).map(|x| buffer[(x, 2)].symbol()).collect::<String>();
        assert_eq!(row.trim_end(), "MARKED · Claude · Waiting");
        assert_eq!(buffer[(0, 2)].fg, SLATE.marked);
    }

    #[test]
    fn sidebar_clicks_match_the_scrolled_session_rows() {
        let layout = Layout::new(Rect::new(0, 0, 80, 10), Design::Classic).unwrap();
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

        let short = Layout::new(Rect::new(0, 0, 80, 6), Design::Classic).unwrap();
        assert_eq!(short.visible_sessions(&sessions, offset), 1);

        let mut dashboard = Dashboard {
            sessions,
            selection: ListState::default().with_selected(Some(offset)),
            pane: None,
            preview: None,
            notice: None,
            restorable: 0,
            appearance: Appearance::default(),
            menu: None,
        };
        *dashboard.selection.offset_mut() = offset;
        let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
        terminal.draw(|frame| draw_sidebar(frame, &layout, &mut dashboard)).unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 2)].symbol(), "›");
        assert_eq!(buffer[(2, 5)].symbol(), " ");
        assert_eq!(buffer[(2, 5)].bg, SLATE.background);
        assert_eq!(buffer[(2, 6)].symbol(), "s");

        dashboard.selection.select(Some(3));
        terminal.draw(|frame| draw_sidebar(frame, &layout, &mut dashboard)).unwrap();
        assert_eq!(dashboard.selection.offset(), 2);
        assert_eq!(terminal.backend().buffer()[(0, 5)].symbol(), "›");
    }

    fn draw_styled(design: Design, sessions: Vec<SessionInfo>, selected: usize) -> Vec<Vec<(String, Color, Color)>> {
        draw_with(design, 0, sessions, selected)
    }

    fn draw_with(design: Design, palette: usize, sessions: Vec<SessionInfo>, selected: usize) -> Vec<Vec<(String, Color, Color)>> {
        let area = Rect::new(0, 0, 90, 14);
        let layout = Layout::new(area, design).unwrap();
        let mut dashboard = Dashboard {
            sessions,
            selection: ListState::default().with_selected(Some(selected)),
            pane: None,
            preview: None,
            notice: None,
            restorable: 0,
            appearance: Appearance { design, palette },
            menu: None,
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
        let rows = draw_styled(Design::Hierarchy, example_sessions(), 0);
        assert_eq!(text(&rows[2]), "› billing-service");
        assert_eq!(text(&rows[3]), "  main");
        assert_eq!(text(&rows[4]), "  Waiting · Claude");
        assert_eq!(rows[3][2].1, SLATE.dim);
        assert_eq!(rows[4][2].1, SLATE.waiting);
        assert_eq!(text(&rows[7]), "   MARKED  Idle · Claude");
        assert_eq!(rows[7][3].2, SLATE.marked);
        assert_eq!(rows[7][11].1, SLATE.dim);
    }

    #[test]
    fn the_rail_runs_down_each_session_in_its_status_color() {
        let rows = draw_styled(Design::Rail, example_sessions(), 1);
        for row in &rows[2..5] {
            assert_eq!((row[0].0.as_str(), row[0].1), ("▎", SLATE.waiting));
        }
        assert_eq!(text(&rows[5]), "");
        assert_eq!(text(&rows[6]), "▎ infra");
        assert_eq!(rows[6][0].1, SLATE.faint);
        assert_eq!(rows[6][0].2, SLATE.selected);
    }

    #[test]
    fn cards_and_dividers_set_sessions_apart() {
        let cards = draw_styled(Design::Cards, example_sessions(), 1);
        assert_eq!(cards[2][5].2, SLATE.card);
        assert_eq!(cards[5][5].2, SLATE.background);
        assert_eq!(cards[6][5].2, SLATE.card_selected);

        let dividers = draw_styled(Design::Dividers, example_sessions(), 0);
        assert_eq!(dividers[5][2].0, "─");
        assert_eq!(dividers[5][2].1, SLATE.rule);
    }

    #[test]
    fn compact_rows_show_the_status_at_the_right_edge() {
        let rows = draw_styled(Design::Compact, example_sessions(), 0);
        let width = rows[2].len();
        assert_eq!(text(&rows[2]), format!("› billing-service{}WAITING", " ".repeat(width - 2 - 15 - 7 - 1)));
        assert_eq!(text(&rows[3]), "  main · Claude");
        assert_eq!(text(&rows[4]), "");
        assert!(text(&rows[5]).starts_with("  ● infra"));
        assert!(text(&rows[5]).ends_with("IDLE"));

        let layout = Layout::new(Rect::new(0, 0, 90, 14), Design::Compact).unwrap();
        let sessions = example_sessions();
        assert_eq!(layout.session_at(Position::new(3, 3), &sessions, 0), Some(0));
        assert_eq!(layout.session_at(Position::new(3, 4), &sessions, 0), None);
        assert_eq!(layout.session_at(Position::new(3, 5), &sessions, 0), Some(1));
        assert_eq!(layout.session_at(Position::new(3, 7), &sessions, 0), None);
    }

    #[test]
    fn badges_tints_boxes_and_one_line_rows() {
        let badges = draw_styled(Design::Badges, example_sessions(), 1);
        assert_eq!(text(&badges[4]), "   WAITING  Claude");
        assert_eq!((badges[4][3].1, badges[4][3].2), (SLATE.background, SLATE.waiting));

        let tinted = draw_styled(Design::Tinted, example_sessions(), 1);
        let wash = tint(SLATE.waiting, &SLATE);
        assert!(tinted[2..5].iter().all(|row| row[5].2 == wash));
        assert_eq!(tinted[5][5].2, SLATE.background);

        let boxes = draw_styled(Design::Boxes, example_sessions(), 1);
        assert!(text(&boxes[2]).starts_with("╭─ billing-service ─"));
        assert!(text(&boxes[2]).ends_with('╮'));
        assert_eq!(boxes[2][0].1, SLATE.waiting);
        assert_eq!(text(&boxes[3]), format!("│ main{}│", " ".repeat(boxes[3].len() - 8)));
        assert!(text(&boxes[5]).starts_with('╰'));
        assert!(text(&boxes[6]).starts_with("╭─ infra"));
        assert_eq!(boxes[6][0].1, SLATE.accent);
        let layout = Layout::new(Rect::new(0, 0, 90, 14), Design::Boxes).unwrap();
        assert_eq!(layout.session_at(Position::new(3, 5), &example_sessions(), 0), Some(0));
        assert_eq!(layout.session_at(Position::new(3, 6), &example_sessions(), 0), Some(1));

        let dots = draw_styled(Design::Dots, example_sessions(), 0);
        assert!(text(&dots[2]).starts_with("› ● billing-service"));
        assert!(text(&dots[2]).ends_with("WAITING"));
        assert!(text(&dots[3]).starts_with("  ● infra"));
        assert_eq!(dots[3][4].1, SLATE.marked);
    }

    #[test]
    fn colors_change_without_changing_the_design() {
        let paper = PALETTES.iter().position(|palette| palette.name == "Paper").unwrap();
        let slate = draw_with(Design::Hierarchy, 0, example_sessions(), 0);
        let light = draw_with(Design::Hierarchy, paper, example_sessions(), 0);
        let texts = |rows: &[Vec<(String, Color, Color)>]| rows.iter().map(|row| text(row)).collect::<Vec<_>>();
        assert_eq!(texts(&slate), texts(&light));
        assert_eq!(light[0][1].1, PALETTES[paper].accent);
        assert_eq!(light[6][5].2, PALETTES[paper].background);
        assert_eq!(light[4][2].1, PALETTES[paper].waiting);
    }

    #[test]
    fn the_menu_lists_both_choices_and_maps_clicks() {
        let area = Rect::new(0, 0, 100, 24);
        let layout = Layout::new(area, Design::Classic).unwrap();
        let menu_layout = layout.menu();
        let mut dashboard = Dashboard {
            sessions: example_sessions(),
            selection: ListState::default().with_selected(Some(0)),
            pane: None,
            preview: None,
            notice: None,
            restorable: 0,
            appearance: Appearance { design: Design::Rail, palette: 2 },
            menu: Some(Menu::new(Appearance::default())),
        };
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|frame| draw(frame, &mut dashboard, false)).unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y: u16| (menu_layout.area.x..menu_layout.area.right()).map(|x| buffer[(x, y)].symbol()).collect::<String>();
        let screen: Vec<_> = (menu_layout.area.y..menu_layout.area.bottom()).map(row).collect();
        assert!(screen[0].contains(" Look "), "{screen:#?}");
        assert!(screen.iter().any(|line| line.contains("● Status rail")), "{screen:#?}");
        assert!(screen.iter().any(|line| line.contains("● Ocean")), "{screen:#?}");
        assert!(screen.iter().any(|line| line.contains("Tinted") && line.contains("Terminal")), "{screen:#?}");

        let designs = menu_layout.entry_at(Position::new(menu_layout.area.x + 3, menu_layout.area.y + 6));
        assert_eq!(designs, Some((Column::Design, 2)));
        let colors = menu_layout.entry_at(Position::new(menu_layout.area.right() - 5, menu_layout.area.y + 4));
        assert_eq!(colors, Some((Column::Colors, 0)));
        assert_eq!(menu_layout.entry_at(Position::new(menu_layout.area.x + 3, menu_layout.area.y + 1)), None);
    }
}
