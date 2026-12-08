use super::{
    Dashboard,
    appearance::{Appearance, Column, DESIGNS, Design, Menu, PALETTES, Palette},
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
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Wrap},
};
use std::num::NonZeroU16;

pub(super) struct Layout {
    pub sidebar: Rect,
    pub pane: Rect,
    footer: Rect,
    design: Design,
}

impl Layout {
    pub fn new(area: Rect, appearance: Appearance) -> Option<Self> {
        if area.width < 34 || area.height < 6 {
            return None;
        }
        let left = (area.width / 3).clamp(12, 29);
        let height = area.height - 1;
        Some(Self {
            sidebar: Rect::new(area.x, area.y, left, height),
            pane: Rect::new(area.x + left, area.y, area.width - left, height),
            footer: Rect::new(area.x, area.y + height, area.width, 1),
            design: appearance.design,
        })
    }

    fn session_rows(&self) -> Rect {
        let area = self.sidebar;
        Rect::new(area.x, area.y + 2, area.width - 1, area.height - 2)
    }

    fn sessions_that_fit<'a>(&self, sessions: impl Iterator<Item = &'a SessionInfo>) -> usize {
        let capacity = u32::from(self.session_rows().height);
        let mut used = 0;
        sessions.take_while(|_| {
            let end = used + u32::from(session_height(self.design));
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
        for index in (offset..sessions.len()).take(visible) {
            let height = session_height(self.design);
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
    pub fn entry_at(&self, position: Position, appearance: &Appearance) -> Option<(Column, usize)> {
        let (column, rows, count, chosen) = if self.designs.contains(position) {
            (Column::Design, self.designs, DESIGNS.len(), design_index(appearance.design))
        } else if self.colors.contains(position) {
            (Column::Colors, self.colors, PALETTES.len(), appearance.palette)
        } else {
            return None;
        };
        let index = first_shown(chosen, count, rows.height) + usize::from(position.y - rows.y);
        (index < count).then_some((column, index))
    }
}

fn design_index(design: Design) -> usize {
    DESIGNS.iter().position(|option| *option == design).unwrap_or_default()
}

/// The first entry a menu list shows when it is too long to show whole. The chosen entry stays in
/// view, near the middle.
fn first_shown(chosen: usize, count: usize, height: u16) -> usize {
    let height = usize::from(height);
    if count <= height {
        return 0;
    }
    chosen.saturating_sub(height / 2).min(count - height)
}

pub(super) fn pane_size(area: Rect) -> Size {
    Layout::new(area, Appearance::default()).map_or_else(Size::default, |layout| {
        Size {
            cols: NonZeroU16::new(layout.pane.width).unwrap(),
            rows: NonZeroU16::new(layout.pane.height).unwrap(),
        }
        .bounded()
    })
}

pub(super) fn draw(frame: &mut Frame<'_>, dashboard: &mut Dashboard, direct_attach: bool) {
    let Some(layout) = Layout::new(frame.area(), dashboard.appearance) else {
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
        draw_menu(frame, &layout, menu, dashboard.appearance);
    }

    let restore = if dashboard.restorable > 0 { "  R Restore" } else { "" };
    let keys = match (dashboard.pane.is_some(), direct_attach, layout.footer.width >= 64) {
        _ if dashboard.menu.is_some() => " ↑/↓ Choose  ←/→ Design or colors  Enter Keep  Esc Undo".into(),
        (true, true, true) => " Ctrl+G Detach    Shift+Page Up/Down Scroll".into(),
        (true, true, false) => " Ctrl+G Detach".into(),
        (true, false, true) => " Ctrl+G Sidebar    Shift+Page Up/Down Scroll".into(),
        (true, false, false) => " Ctrl+G Sidebar".into(),
        (false, _, _) => [
            format!(" ↑/↓ Preview  Shift+↑/↓ Move  Enter Open  N Shell  C Claude  M Mark{restore}  S Look  X Clean  Q Quit"),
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
    // The session in the pane: the open one, or the one under the cursor.
    let current = match active {
        Some(name) => sessions.iter().position(|session| session.name == name),
        None => selected,
    };
    let visible = layout.visible_sessions(sessions, offset);
    let design = layout.design;
    let rows = layout.session_rows();
    let prefix = marker(design).width();
    let width = rows.width.saturating_sub(prefix);
    if design == Design::Table {
        let room = usize::from(width.saturating_sub(1));
        let headings = format!("{}{:<room$}STATE", " ".repeat(usize::from(prefix)), "SESSION", room = room.saturating_sub(5));
        frame.render_widget(
            Paragraph::new(headings).style(Style::new().fg(palette.dim).add_modifier(Modifier::BOLD)),
            Rect::new(inner.x, inner.y + 1, inner.width, 1),
        );
    }
    let line = |count: usize| "─".repeat(count);
    let mut entries = Vec::new();
    let mut y = rows.y;
    let mut current_rows = None;
    for (index, session) in sessions.iter().enumerate().skip(offset).take(visible) {
        if index > offset && design.gap() > 0 {
            let rule = |color| Style::new().fg(color);
            let gap = match design {
                Design::Dividers => {
                    // The lines above and below the current session take the accent color.
                    let beside = current == Some(index) || current == Some(index - 1);
                    let color = if beside { palette.accent } else { palette.rule };
                    Line::from(vec![
                        Span::raw(" ".repeat(usize::from(prefix))),
                        Span::styled(line(usize::from(width.saturating_sub(1))), rule(color)),
                    ])
                }
                Design::Tree => Line::styled("│", rule(palette.faint)),
                Design::Numbered => {
                    Line::styled(format!("───┼{}", line(usize::from(width.saturating_sub(5)))), rule(palette.faint))
                }
                _ => Line::default(),
            };
            entries.push(ListItem::new(vec![gap; usize::from(design.gap())]));
            y += design.gap();
        }
        let height = session_height(design);
        if current == Some(index) {
            current_rows = Some(y..y + height);
        }
        y += height;
        let place = Place { number: index + 1, first: index == 0, last: index + 1 == sessions.len() };
        entries.push(session_item(session, place, current == Some(index), design, palette, width));
    }
    frame.render_widget(List::new(entries).style(Style::new().fg(palette.secondary)), rows);
    // The sidebar's edge beside the current session lights up, like the edge of an open tab.
    if let Some(current_rows) = current_rows {
        let edge = area.right() - 1;
        for y in current_rows.filter(|y| *y < rows.bottom()) {
            frame.buffer_mut()[(edge, y)].set_symbol("┃").set_fg(palette.accent);
        }
    }
    *dashboard.selection.offset_mut() = offset;
}

fn draw_menu(frame: &mut Frame<'_>, layout: &Layout, menu: &Menu, appearance: Appearance) {
    let Appearance { design, palette: palette_index } = appearance;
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
    let chosen_design = design_index(design);
    // A list too long for the menu scrolls, and its heading counts where the choice is.
    let heading = |text: &'static str, column, chosen: usize, count: usize, rows: Rect| {
        let style = if menu.column == column {
            Style::new().fg(palette.accent).add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::new().fg(palette.secondary).add_modifier(Modifier::BOLD)
        };
        let mut spans = vec![Span::styled(text, style)];
        if count > usize::from(rows.height) {
            spans.push(Span::styled(format!("  {}/{count}", chosen + 1), Style::new().fg(palette.dim)));
        }
        Paragraph::new(Line::from(spans))
    };
    let designs = geometry.designs;
    let colors = geometry.colors;
    frame.render_widget(
        heading("Design", Column::Design, chosen_design, DESIGNS.len(), designs),
        Rect::new(designs.x, inner.y + 2, designs.width, 1),
    );
    frame.render_widget(
        heading("Colors", Column::Colors, palette_index, PALETTES.len(), colors),
        Rect::new(colors.x, inner.y + 2, colors.width, 1),
    );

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
    let entries: Vec<_> = DESIGNS
        .iter()
        .skip(first_shown(chosen_design, DESIGNS.len(), designs.height))
        .map(|option| entry(option.name(), *option == design, menu.column == Column::Design, Vec::new()))
        .collect();
    frame.render_widget(Paragraph::new(entries).style(base), designs);
    let first = first_shown(palette_index, PALETTES.len(), colors.height);
    let entries: Vec<_> = PALETTES
        .iter()
        .enumerate()
        .skip(first)
        .map(|(index, option)| {
            // A swatch of each palette's status colors.
            let swatch = [option.working, option.waiting, option.done, option.error, option.marked]
                .into_iter()
                .map(|color| Span::styled("■", Style::new().fg(color).bg(option.background)))
                .collect();
            let chosen = index == palette_index;
            let name = format!("{:<17}", option.name);
            entry(&name, chosen, menu.column == Column::Colors, swatch)
        })
        .collect();
    frame.render_widget(Paragraph::new(entries).style(base), colors);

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

/// How a design marks the current session, besides its background and the lit edge.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    /// An arrow before the first line.
    Arrow,
    /// A bar down the session's left side.
    Bar,
    /// The design marks it in its own way: a wider rail, a heavy frame or branch, or a lit number.
    Own,
}

impl Marker {
    /// The columns every session gives up for the marker.
    fn width(self) -> u16 {
        if self == Self::Own { 0 } else { 2 }
    }
}

fn marker(design: Design) -> Marker {
    match design {
        Design::Classic | Design::Compact | Design::Dots | Design::Table | Design::Minimal => Marker::Arrow,
        Design::Hierarchy
        | Design::Cards
        | Design::Dividers
        | Design::Badges
        | Design::Tinted
        | Design::Symbols
        | Design::Banners
        | Design::Fields => Marker::Bar,
        Design::Rail | Design::Boxes | Design::Tree | Design::Numbered => Marker::Own,
    }
}

/// Rows for each session. Every session in a design takes the same rows: one outside git shows
/// that it has no branch.
fn session_height(design: Design) -> u16 {
    match design {
        Design::Dots | Design::Table => 1,
        Design::Compact | Design::Minimal => 2,
        Design::Boxes | Design::Fields => 4,
        _ => 3,
    }
}

/// Where a session sits in the whole list.
#[derive(Clone, Copy)]
struct Place {
    number: usize,
    first: bool,
    last: bool,
}

/// `width` is the room for text, after the marker. The current session is the one in the pane.
fn session_item<'a>(
    session: &'a SessionInfo,
    place: Place,
    current: bool,
    design: Design,
    palette: &'static Palette,
    width: u16,
) -> ListItem<'a> {
    let look = Look::of(session, palette);
    let title = look.title;
    let width = usize::from(width);
    let heading = if current { palette.accent } else { palette.text };
    let mut lines = match design {
        Design::Classic => classic_lines(session, title, heading, &look, palette),
        Design::Compact => compact_lines(session, title, heading, &look, palette, width),
        Design::Dots => vec![dot_line(session, title, heading, &look, palette, width)],
        Design::Boxes => box_lines(session, title, heading, &look, palette, width, current),
        // The current session's rail is twice as wide.
        Design::Rail => clear_lines(session, title, heading, &look, palette, Some(if current { "▌ " } else { "▎ " }), false),
        Design::Badges => clear_lines(session, title, heading, &look, palette, None, true),
        Design::Hierarchy | Design::Cards | Design::Dividers | Design::Tinted => {
            clear_lines(session, title, heading, &look, palette, None, false)
        }
        Design::Tree => tree_lines(session, title, heading, &look, palette, place, current),
        Design::Numbered => numbered_lines(session, title, heading, &look, palette, place, current),
        Design::Table => vec![title_with_status(session, title, heading, &look, palette, width.saturating_sub(1), "● ")],
        Design::Symbols => symbol_lines(session, title, heading, &look, palette),
        Design::Banners => banner_lines(session, title, heading, &look, palette, width),
        Design::Fields => field_lines(session, title, heading, &look, palette),
        Design::Minimal => minimal_lines(session, title, heading, &look, palette),
    };
    // Names and branches can run long. Text stops a column short of the sidebar's edge, with an
    // ellipsis where it was cut.
    for line in &mut lines {
        fit_line(line, width.saturating_sub(1));
    }
    let mut item = Style::new();
    match design {
        Design::Cards => item = item.bg(palette.card),
        // Stripes on every other row.
        Design::Table if place.number.is_multiple_of(2) => item = item.bg(palette.card),
        Design::Tinted if look.needs_attention => item = item.bg(tint(look.color, palette)),
        _ => {}
    }
    if current {
        item = item.bg(palette.selected).add_modifier(Modifier::BOLD);
        // The terminal's 16 colors draw dim text in the highlight's own color, which would hide it.
        for line in &mut lines {
            let styles = std::iter::once(&mut line.style).chain(line.spans.iter_mut().map(|span| &mut span.style));
            for style in styles.filter(|style| style.fg == Some(palette.selected)) {
                style.fg = Some(palette.secondary);
            }
        }
    }
    let marker = marker(design);
    if marker != Marker::Own {
        for (row, line) in lines.iter_mut().enumerate() {
            let edge = Style::new().fg(palette.accent).add_modifier(Modifier::BOLD);
            let mark = match marker {
                Marker::Bar if current => Span::styled("▌ ", edge),
                Marker::Arrow if current && row == 0 => Span::styled("› ", edge),
                _ => Span::raw("  "),
            };
            line.spans.insert(0, mark);
        }
    }
    ListItem::new(lines).style(item)
}

fn classic_lines<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
    look: &Look<'a>,
    palette: &Palette,
) -> Vec<Line<'a>> {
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
    let mut lines = vec![Line::styled(title, Style::new().fg(heading))];
    lines.push(Line::from(look.branch_span(palette.secondary, palette)));
    lines.push(Line::from(details));
    lines
}

/// Bold title, dim branch, and the status first. Statuses that need no attention fade back.
fn clear_lines<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
    look: &Look<'a>,
    palette: &Palette,
    rail: Option<&'static str>,
    badge: bool,
) -> Vec<Line<'a>> {
    let edge = |mut spans: Vec<Span<'a>>| {
        if let Some(rail) = rail {
            spans.insert(0, Span::styled(rail, Style::new().fg(look.rail)));
        }
        Line::from(spans)
    };
    let mut lines = vec![edge(vec![Span::styled(title, Style::new().fg(heading).add_modifier(Modifier::BOLD))])];
    lines.push(edge(vec![look.branch_span(palette.dim, palette)]));
    lines.push(edge(status_details(session, look, palette, badge)));
    lines
}

/// The mark, the status, and the agent.
fn status_details<'a>(session: &'a SessionInfo, look: &Look<'a>, palette: &Palette, badge: bool) -> Vec<Span<'a>> {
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
    details
}

/// The title, the branch and the details, each line led by a gutter.
fn guttered<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
    look: &Look<'a>,
    palette: &Palette,
    first: Vec<Span<'a>>,
    rest: Vec<Span<'a>>,
) -> Vec<Line<'a>> {
    let line = |mut gutter: Vec<Span<'a>>, content: Vec<Span<'a>>| {
        gutter.extend(content);
        Line::from(gutter)
    };
    let mut lines = vec![line(first, vec![Span::styled(title, Style::new().fg(heading).add_modifier(Modifier::BOLD))])];
    lines.push(line(rest.clone(), vec![look.branch_span(palette.dim, palette)]));
    lines.push(line(rest, status_details(session, look, palette, false)));
    lines
}

/// Branches from one trunk, like a file tree. The current session's branch is heavy.
fn tree_lines<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
    look: &Look<'a>,
    palette: &Palette,
    place: Place,
    current: bool,
) -> Vec<Line<'a>> {
    let [only, top, bottom, middle, trunk] = if current {
        ["╺━ ", "┏━ ", "┗━ ", "┣━ ", "┃  "]
    } else {
        ["╶─ ", "┌─ ", "└─ ", "├─ ", "│  "]
    };
    let branch = match (place.first, place.last) {
        (true, true) => only,
        (true, false) => top,
        (false, true) => bottom,
        (false, false) => middle,
    };
    let trunk = if place.last { "   " } else { trunk };
    let style = Style::new().fg(if current { palette.accent } else { palette.faint });
    guttered(session, title, heading, look, palette, vec![Span::styled(branch, style)], vec![Span::styled(trunk, style)])
}

/// A numbered gutter. The current session's number is lit and its gutter line is heavy.
fn numbered_lines<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
    look: &Look<'a>,
    palette: &Palette,
    place: Place,
    current: bool,
) -> Vec<Line<'a>> {
    let number = format!("{:>2}", place.number);
    let (number, line) = if current {
        let lit = Style::new().fg(palette.background).bg(palette.accent).add_modifier(Modifier::BOLD);
        (Span::styled(number, lit), Span::styled(" ┃ ", Style::new().fg(palette.accent)))
    } else {
        let color = if look.needs_attention { look.color } else { palette.dim };
        (Span::styled(number, Style::new().fg(color)), Span::styled(" │ ", Style::new().fg(palette.faint)))
    };
    guttered(session, title, heading, look, palette, vec![number, line.clone()], vec![Span::raw("  "), line])
}

/// A symbol for the status before the title.
fn symbol_lines<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
    look: &Look<'a>,
    palette: &Palette,
) -> Vec<Line<'a>> {
    let symbol = match session.status.as_str() {
        _ if session.exited => "× ",
        "Working" | "Output" => "● ",
        "Waiting for you" => "◆ ",
        "Done" => "✓ ",
        "Error" => "✗ ",
        _ => "○ ",
    };
    let symbol = Span::styled(symbol, Style::new().fg(look.color).add_modifier(Modifier::BOLD));
    guttered(session, title, heading, look, palette, vec![symbol], vec![Span::raw("  ")])
}

/// The title on a band in the status color, with the status at its end.
fn banner_lines<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
    look: &Look<'a>,
    palette: &Palette,
    width: usize,
) -> Vec<Line<'a>> {
    // Keep the band off the sidebar's border.
    let width = width.saturating_sub(1);
    let label = look.label.to_uppercase();
    let title = fit(title, width.saturating_sub(label.chars().count() + 3));
    let fill = width.saturating_sub(title.chars().count() + label.chars().count() + 2);
    let (band, title_style, label_style) = if look.needs_attention {
        let band = Style::new().fg(palette.background).bg(look.color).add_modifier(Modifier::BOLD);
        (band, band, band)
    } else {
        let band = Style::new().bg(palette.card);
        (band, band.fg(heading).add_modifier(Modifier::BOLD), band.fg(look.color))
    };
    let mut lines = vec![Line::from(vec![
        Span::styled(" ", band),
        Span::styled(title, title_style),
        Span::styled(" ".repeat(fill), band),
        Span::styled(label, label_style),
        Span::styled(" ", band),
    ])];
    lines.push(Line::from(vec![Span::raw(" "), look.branch_span(palette.dim, palette)]));
    let mut details = vec![Span::raw(" ")];
    if session.marked {
        details.push(mark_badge(palette));
        details.push(Span::raw(" "));
    }
    details.push(Span::styled(agent_label(session).unwrap_or("shell"), Style::new().fg(palette.dim)));
    lines.push(Line::from(details));
    lines
}

/// The title, then the branch, status and agent on labeled lines.
fn field_lines<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
    look: &Look<'a>,
    palette: &Palette,
) -> Vec<Line<'a>> {
    let field = |name: &str, mut value: Vec<Span<'a>>| {
        value.insert(0, Span::styled(format!(" {name:<7}"), Style::new().fg(palette.dim)));
        Line::from(value)
    };
    let mut lines = vec![Line::styled(title, Style::new().fg(heading).add_modifier(Modifier::BOLD))];
    let none = || Span::styled("none", Style::new().fg(palette.dim).add_modifier(Modifier::ITALIC));
    let branch = look.branch.map_or_else(none, |branch| Span::styled(branch, Style::new().fg(palette.secondary)));
    lines.push(field("branch", vec![branch]));
    let mut status = vec![Span::styled(look.label, look.style())];
    if session.marked {
        status.push(Span::raw(" "));
        status.push(mark_badge(palette));
    }
    lines.push(field("status", status));
    let agent = agent_label(session).map_or_else(none, |agent| Span::styled(agent, Style::new().fg(palette.secondary)));
    lines.push(field("agent", vec![agent]));
    lines
}

/// The title in its status color, and one dim line. No status words.
fn minimal_lines<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
    look: &Look<'a>,
    palette: &Palette,
) -> Vec<Line<'a>> {
    let color = if look.needs_attention || session.exited { look.color } else { heading };
    let mut details = Vec::new();
    if session.marked {
        details.push(Span::styled("● ", Style::new().fg(palette.marked)));
    }
    let words = [look.branch, agent_label(session)].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    details.push(Span::styled(if words.is_empty() { "shell".to_string() } else { words }, Style::new().fg(palette.dim)));
    vec![Line::styled(title, Style::new().fg(color).add_modifier(Modifier::BOLD)), Line::from(details)]
}

fn mark_badge(palette: &Palette) -> Span<'static> {
    Span::styled(" MARKED ", Style::new().fg(palette.marked_ink).bg(palette.marked).add_modifier(Modifier::BOLD))
}

/// The title with its status at the right edge, then the branch and agent on one dim line.
fn compact_lines<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
    look: &Look<'a>,
    palette: &Palette,
    width: usize,
) -> Vec<Line<'a>> {
    // Keep the status off the sidebar's border.
    let width = width.saturating_sub(1);
    let first = title_with_status(session, title, heading, look, palette, width, "● ");
    let details = [look.branch, agent_label(session)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let details = if details.is_empty() { "shell".to_string() } else { details };
    vec![first, Line::styled(fit(&details, width), Style::new().fg(palette.dim))]
}

/// One line: a dot in the status color, the title, and the status at the right edge.
fn dot_line<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
    look: &Look<'a>,
    palette: &Palette,
    width: usize,
) -> Line<'a> {
    let width = width.saturating_sub(1);
    let dot = Span::styled("● ", Style::new().fg(if session.marked { palette.marked } else { look.rail }));
    let mut line = title_with_status(session, title, heading, look, palette, width.saturating_sub(2), "");
    line.spans.insert(0, dot);
    line
}

/// The title, padding, and the status label so that the label ends at `width`.
fn title_with_status<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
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
        Style::new().fg(heading).add_modifier(Modifier::BOLD)
    };
    spans.push(Span::styled(title, title_style));
    spans.push(Span::raw(" ".repeat(gap)));
    spans.push(Span::styled(label, look.style()));
    Line::from(spans)
}

/// A frame in the status color with the title in its top edge. The current session's frame is
/// heavy and in the accent color.
fn box_lines<'a>(
    session: &'a SessionInfo,
    title: &'a str,
    heading: Color,
    look: &Look<'a>,
    palette: &Palette,
    width: usize,
    current: bool,
) -> Vec<Line<'a>> {
    let [top_left, top_right, bottom_left, bottom_right, across, down] = if current {
        ["┏", "┓", "┗", "┛", "━", "┃"]
    } else {
        ["╭", "╮", "╰", "╯", "─", "│"]
    };
    // Keep the frame off the sidebar's border.
    let width = width.saturating_sub(1).max(6);
    let frame = Style::new().fg(if current { palette.accent } else { look.rail });
    let inside = width - 4;
    let title = fit(title, width.saturating_sub(6));
    let fill = width.saturating_sub(5 + title.chars().count());
    let title_style = if session.marked {
        Style::new().fg(palette.marked).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(heading).add_modifier(Modifier::BOLD)
    };
    let mut lines = vec![Line::from(vec![
        Span::styled(format!("{top_left}{across} "), frame),
        Span::styled(title, title_style),
        Span::styled(format!(" {}{top_right}", across.repeat(fill)), frame),
    ])];
    let row = |content: Vec<Span<'a>>| {
        let used: usize = content.iter().map(|span| span.content.chars().count()).sum();
        let mut spans = vec![Span::styled(format!("{down} "), frame)];
        spans.extend(content);
        spans.push(Span::raw(" ".repeat(inside.saturating_sub(used))));
        spans.push(Span::styled(format!(" {down}"), frame));
        Line::from(spans)
    };
    let mut branch = look.branch_span(palette.dim, palette);
    branch.content = fit(&branch.content, inside).into();
    lines.push(row(vec![branch]));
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
    lines.push(Line::styled(format!("{bottom_left}{}{bottom_right}", across.repeat(width - 2)), frame));
    lines
}

/// How a session reads: its names, and how its status looks in the newer designs.
struct Look<'a> {
    title: &'a str,
    branch: Option<&'a str>,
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
        let title = session.directory_name.as_deref().unwrap_or(&session.name);
        let branch = session.git_branch.as_deref();
        Self { title, branch, label, color, rail, needs_attention }
    }

    /// The branch line, which every session has: the branch in `color`, or a note that there is
    /// none, so sessions outside git take as many rows as the others.
    fn branch_span(&self, color: Color, palette: &Palette) -> Span<'a> {
        match self.branch {
            Some(branch) => Span::styled(branch, Style::new().fg(color)),
            None => Span::styled("no branch", Style::new().fg(palette.dim).add_modifier(Modifier::ITALIC)),
        }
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

/// Shortens a line to `width` characters, ending with an ellipsis when it had to cut.
fn fit_line(line: &mut Line<'_>, width: usize) {
    let length: usize = line.spans.iter().map(|span| span.content.chars().count()).sum();
    if length <= width {
        return;
    }
    let mut room = width.saturating_sub(1);
    let mut kept = Vec::new();
    for span in line.spans.drain(..) {
        let count = span.content.chars().count();
        if count <= room {
            room -= count;
            kept.push(span);
        } else {
            kept.push(Span::styled(span.content.chars().take(room).collect::<String>(), span.style));
            break;
        }
    }
    let style = kept.last().map(|span| span.style).unwrap_or_default();
    kept.push(Span::styled("…", style));
    line.spans = kept;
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
    use ratatui::{Terminal, backend::TestBackend, widgets::ListState};

    const SLATE: Palette = PALETTES[0];
    const ALONE: Place = Place { number: 1, first: true, last: true };

    fn layout_for(area: Rect, design: Design) -> Layout {
        Layout::new(area, Appearance { design, ..Appearance::default() }).unwrap()
    }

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
        let mut terminal = Terminal::new(TestBackend::new(22, 3)).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(List::new([session_item(&session, ALONE, false, Design::Classic, &PALETTES[0], 20)]), frame.area());
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| (0..22).map(|x| buffer[(x, y)].symbol()).collect::<String>();
        assert_eq!(row(0).trim_end(), "  project");
        assert_eq!(row(1).trim_end(), "  feature/sidebar");
        assert_eq!(row(2).trim_end(), "  Claude · Waiting");
        assert_eq!(buffer[(2, 0)].fg, SLATE.text);
        assert_eq!(buffer[(2, 1)].fg, SLATE.secondary);
        assert_eq!(buffer[(11, 2)].fg, SLATE.waiting);

        let marked = SessionInfo { marked: true, ..session };
        let mut terminal = Terminal::new(TestBackend::new(32, 3)).unwrap();
        terminal
            .draw(|frame| frame.render_widget(List::new([session_item(&marked, ALONE, false, Design::Classic, &PALETTES[0], 30)]), frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = (0..32).map(|x| buffer[(x, 2)].symbol()).collect::<String>();
        assert_eq!(row.trim_end(), "  MARKED · Claude · Waiting");
        assert_eq!(buffer[(2, 2)].fg, SLATE.marked);
    }

    #[test]
    fn sidebar_clicks_match_the_scrolled_session_rows() {
        let layout = layout_for(Rect::new(0, 0, 80, 10), Design::Classic);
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
        assert_eq!(layout.session_at(Position::new(3, 8), &sessions, offset), Some(2));

        let short = layout_for(Rect::new(0, 0, 80, 6), Design::Classic);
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
            dragged: None,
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
        assert_eq!(terminal.backend().buffer()[(0, 6)].symbol(), "›");
    }

    fn draw_styled(design: Design, sessions: Vec<SessionInfo>, selected: usize) -> Vec<Vec<(String, Color, Color)>> {
        draw_with(design, 0, sessions, selected)
    }

    fn draw_with(design: Design, palette: usize, sessions: Vec<SessionInfo>, selected: usize) -> Vec<Vec<(String, Color, Color)>> {
        let area = Rect::new(0, 0, 90, 14);
        let layout = layout_for(area, design);
        let mut dashboard = Dashboard {
            sessions,
            selection: ListState::default().with_selected(Some(selected)),
            pane: None,
            preview: None,
            notice: None,
            restorable: 0,
            appearance: Appearance { design, palette },
            menu: None,
            dragged: None,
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
        assert_eq!(text(&rows[2]), "▌ billing-service");
        assert_eq!(text(&rows[3]), "▌ main");
        assert_eq!(text(&rows[4]), "▌ Waiting · Claude");
        assert_eq!(rows[3][2].1, SLATE.dim);
        assert_eq!(rows[4][2].1, SLATE.waiting);
        assert_eq!(text(&rows[7]), "  no branch");
        assert_eq!(text(&rows[8]), "   MARKED  Idle · Claude");
        assert_eq!(rows[8][3].2, SLATE.marked);
        assert_eq!(rows[8][11].1, SLATE.dim);
    }

    #[test]
    fn the_rail_runs_down_each_session_in_its_status_color() {
        let rows = draw_styled(Design::Rail, example_sessions(), 1);
        for row in &rows[2..5] {
            assert_eq!((row[0].0.as_str(), row[0].1), ("▎", SLATE.waiting));
        }
        assert_eq!(text(&rows[5]), "");
        assert_eq!(text(&rows[6]), "▌ infra");
        assert_eq!(rows[6][0].1, SLATE.faint);
        assert_eq!(rows[6][0].2, SLATE.selected);
    }

    #[test]
    fn cards_and_dividers_set_sessions_apart() {
        let cards = draw_styled(Design::Cards, example_sessions(), 1);
        assert_eq!(cards[2][5].2, SLATE.card);
        assert_eq!(cards[5][5].2, SLATE.background);
        assert_eq!(cards[6][5].2, SLATE.selected);

        let mut sessions = example_sessions();
        sessions.push(SessionInfo {
            name: "docs".into(),
            directory_name: None,
            git_branch: None,
            agent: None,
            status: "Idle".into(),
            attached: false,
            exited: false,
            marked: false,
        });
        let dividers = draw_styled(Design::Dividers, sessions, 0);
        assert_eq!(dividers[5][2].0, "─");
        // The line below the current session is lit, and the next one is not.
        assert_eq!(dividers[5][2].1, SLATE.accent);
        assert_eq!(text(&dividers[10]), "  docs");
        assert_eq!(dividers[9][2].0, "─");
        assert_eq!(dividers[9][2].1, SLATE.rule);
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

        let layout = layout_for(Rect::new(0, 0, 90, 14), Design::Compact);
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
        assert!(text(&boxes[6]).starts_with("┏━ infra"));
        assert_eq!(text(&boxes[7]), format!("┃ no branch{}┃", " ".repeat(boxes[7].len() - 13)));
        assert!(text(&boxes[9]).starts_with('┗'));
        assert_eq!(boxes[6][0].1, SLATE.accent);
        let layout = layout_for(Rect::new(0, 0, 90, 14), Design::Boxes);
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
    fn the_current_session_stands_out_in_every_design_and_palette() {
        let area = Rect::new(0, 0, 90, 14);
        for design in DESIGNS {
            for (index, palette) in PALETTES.iter().enumerate() {
                let appearance = Appearance { design, palette: index };
                let layout = Layout::new(area, appearance).unwrap();
                let mut dashboard = Dashboard {
                    sessions: example_sessions(),
                    selection: ListState::default().with_selected(Some(1)),
                    pane: None,
                    preview: None,
                    notice: None,
                    restorable: 0,
                    appearance,
                    menu: None,
                    dragged: None,
                };
                let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
                terminal.draw(|frame| draw_sidebar(frame, &layout, &mut dashboard)).unwrap();
                let buffer = terminal.backend().buffer();
                let context = format!("{} in {}", design.name(), palette.name);

                // The second session is current: the sidebar's edge is lit beside it and nowhere else.
                let first = layout.session_rows().y + session_height(design) + design.gap();
                let rows: Vec<u16> = (first..first + session_height(design)).collect();
                let edge = layout.sidebar.width - 1;
                let lit: Vec<u16> = (0..area.height).filter(|y| buffer[(edge, *y)].symbol() == "┃").collect();
                assert_eq!(lit, rows, "{context}");
                assert!(rows.iter().all(|y| buffer[(edge, *y)].fg == palette.accent), "{context}");

                // Its rows have the highlight behind them, and every glyph on them can be read.
                for &y in &rows {
                    assert_eq!(buffer[(edge - 1, y)].bg, palette.selected, "{context}, row {y}");
                    for x in 0..edge {
                        let cell = &buffer[(x, y)];
                        let blank = cell.symbol().trim().is_empty();
                        assert!(blank || cell.fg != cell.bg || cell.fg == Color::Reset, "{context}, {x},{y}");
                    }
                }

                // Each design also marks it at its left.
                let (x, expected) = match design {
                    Design::Classic | Design::Compact | Design::Dots | Design::Table | Design::Minimal => (0, "›"),
                    Design::Boxes => (0, "┏"),
                    Design::Tree => (0, "┗"),
                    Design::Numbered => (3, "┃"),
                    _ => (0, "▌"),
                };
                let mark = &buffer[(x, first)];
                assert_eq!(mark.symbol(), expected, "{context}");
                if design != Design::Rail {
                    assert_eq!(mark.fg, palette.accent, "{context}");
                }
            }
        }
    }

    #[test]
    fn every_session_takes_the_same_rows_with_or_without_a_branch() {
        let rows = draw_styled(Design::Hierarchy, example_sessions(), 0);
        assert_eq!(text(&rows[3]), "▌ main");
        assert_eq!(text(&rows[7]), "  no branch");
        assert_eq!(rows[7][2].1, SLATE.dim);
        assert!(rows[7][2].2 == SLATE.background && rows[3][2].1 == SLATE.dim);
        let layout = layout_for(Rect::new(0, 0, 90, 14), Design::Hierarchy);
        let sessions = example_sessions();
        assert_eq!(layout.session_at(Position::new(3, 4), &sessions, 0), Some(0));
        assert_eq!(layout.session_at(Position::new(3, 8), &sessions, 0), Some(1));

        // Labeled fields always list the branch and the agent.
        let mut sessions = example_sessions();
        sessions[1].agent = None;
        let fields = draw_styled(Design::Fields, sessions, 0);
        assert_eq!(text(&fields[8]), "   branch none");
        assert_eq!(text(&fields[10]), "   agent  none");

        // A long branch is cut with an ellipsis, a column short of the sidebar's edge.
        let mut sessions = example_sessions();
        sessions[0].git_branch = Some("feature/login-rate-limit-for-the-api".into());
        let tree = draw_styled(Design::Tree, sessions, 1);
        let line = text(&tree[3]);
        assert_eq!(line.chars().count(), tree[3].len() - 1, "{line}");
        assert!(line.starts_with("│  feature/login") && line.ends_with('…'), "{line}");
    }

    #[test]
    fn the_menu_lists_both_choices_and_maps_clicks() {
        let area = Rect::new(0, 0, 100, 24);
        let layout = layout_for(area, Design::Classic);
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
            dragged: None,
        };
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal.draw(|frame| draw(frame, &mut dashboard, false)).unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y: u16| (menu_layout.area.x..menu_layout.area.right()).map(|x| buffer[(x, y)].symbol()).collect::<String>();
        let screen: Vec<_> = (menu_layout.area.y..menu_layout.area.bottom()).map(row).collect();
        assert!(screen[0].contains(" Look "), "{screen:#?}");
        assert!(screen.iter().any(|line| line.contains("● Status rail")), "{screen:#?}");
        assert!(screen.iter().any(|line| line.contains("● Ocean")), "{screen:#?}");
        assert!(screen.iter().any(|line| line.contains("Tinted") && line.contains("Mint")), "{screen:#?}");
        // The lists are longer than the menu, so their headings count where the choice is.
        assert!(screen[3].contains("Design  3/17") && screen[3].contains("Colors  3/16"), "{screen:#?}");

        let appearance = dashboard.appearance;
        let designs = menu_layout.entry_at(Position::new(menu_layout.area.x + 3, menu_layout.area.y + 6), &appearance);
        assert_eq!(designs, Some((Column::Design, 2)));
        let colors = menu_layout.entry_at(Position::new(menu_layout.area.right() - 5, menu_layout.area.y + 4), &appearance);
        assert_eq!(colors, Some((Column::Colors, 0)));
        assert_eq!(menu_layout.entry_at(Position::new(menu_layout.area.x + 3, menu_layout.area.y + 1), &appearance), None);

        // Choosing an entry near the end scrolls its list, and clicks follow.
        dashboard.appearance.design = Design::Minimal;
        terminal.draw(|frame| draw(frame, &mut dashboard, false)).unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y: u16| (menu_layout.area.x..menu_layout.area.right()).map(|x| buffer[(x, y)].symbol()).collect::<String>();
        let screen: Vec<_> = (menu_layout.area.y..menu_layout.area.bottom()).map(row).collect();
        assert!(screen.iter().any(|line| line.contains("● Minimal")), "{screen:#?}");
        assert!(!screen.iter().any(|line| line.contains("Classic")), "{screen:#?}");
        let top = menu_layout.entry_at(Position::new(menu_layout.area.x + 3, menu_layout.area.y + 4), &dashboard.appearance);
        assert_eq!(top, Some((Column::Design, DESIGNS.len() - 13)));
    }

    #[test]
    fn structured_designs_draw_trees_ledgers_tables_and_labels() {
        let sessions = || {
            let mut sessions = example_sessions();
            sessions.push(SessionInfo {
                name: "docs".into(),
                directory_name: None,
                git_branch: None,
                agent: None,
                status: "Done".into(),
                attached: false,
                exited: false,
                marked: false,
            });
            sessions
        };
        let texts = |rows: &[Vec<(String, Color, Color)>]| rows[2..].iter().map(|row| text(row)).collect::<Vec<_>>();

        let tree = draw_styled(Design::Tree, sessions(), 1);
        assert_eq!(texts(&tree)[..11], [
            "┌─ billing-service", "│  main", "│  Waiting · Claude", "│",
            "┣━ infra", "┃  no branch", "┃   MARKED  Idle · Claude", "│",
            "└─ docs", "   no branch", "   Done",
        ]);
        assert_eq!(tree[2][0].1, SLATE.faint);
        assert_eq!(tree[6][0].1, SLATE.accent);

        let numbered = draw_styled(Design::Numbered, sessions(), 1);
        assert_eq!(texts(&numbered)[..3], [" 1 │ billing-service", "   │ main", "   │ Waiting · Claude"]);
        assert!(text(&numbered[5]).starts_with("───┼──"));
        assert_eq!(text(&numbered[6]), " 2 ┃ infra");
        assert_eq!((numbered[6][1].1, numbered[6][1].2), (SLATE.background, SLATE.accent));
        assert_eq!(numbered[2][1].1, SLATE.waiting);

        let table = draw_styled(Design::Table, sessions(), 0);
        let width = table[2].len();
        assert_eq!(text(&table[1]), format!("  SESSION{}STATE", " ".repeat(width - 2 - 7 - 5 - 1)));
        assert!(text(&table[2]).ends_with("WAITING") && text(&table[3]).ends_with("IDLE"));
        assert_eq!(table[3][5].2, SLATE.card);
        assert_eq!(table[4][5].2, SLATE.background);

        let symbols = draw_styled(Design::Symbols, sessions(), 0);
        assert_eq!(text(&symbols[2]), "▌ ◆ billing-service");
        assert_eq!(symbols[2][2].1, SLATE.waiting);
        assert_eq!(text(&symbols[6]), "  ○ infra");
        assert_eq!(text(&symbols[10]), "  ✓ docs");

        let banners = draw_styled(Design::Banners, sessions(), 2);
        assert!(text(&banners[2]).starts_with("   billing-service") && text(&banners[2]).ends_with("WAITING"));
        assert_eq!((banners[2][3].1, banners[2][3].2), (SLATE.background, SLATE.waiting));
        assert_eq!(text(&banners[4]), "   Claude");
        assert_eq!(banners[6][3].2, SLATE.card);

        let fields = draw_styled(Design::Fields, sessions(), 0);
        assert_eq!(texts(&fields)[..5], ["▌ billing-service", "▌  branch main", "▌  status Waiting", "▌  agent  Claude", ""]);
        let layout = layout_for(Rect::new(0, 0, 90, 14), Design::Fields);
        assert_eq!(layout.session_at(Position::new(3, 5), &sessions(), 0), Some(0));
        assert_eq!(layout.session_at(Position::new(3, 7), &sessions(), 0), Some(1));

        let minimal = draw_styled(Design::Minimal, sessions(), 2);
        assert_eq!(texts(&minimal)[..5], ["  billing-service", "  main · Claude", "", "  infra", "  ● Claude"]);
        assert_eq!(minimal[2][2].1, SLATE.waiting);
        assert_eq!(minimal[5][2].1, SLATE.text);
    }
}
