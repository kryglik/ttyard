mod appearance;
mod mouse;
mod view;

use crate::{
    clean_exited,
    launch,
    order,
    protocol::{self, ClipboardCopy, Connection, Frame, Input, Reply, Request, ScreenSnapshot, SessionInfo, Size},
    restore,
    saved,
    sessions,
};
use anyhow::{Context, Result, bail, ensure};
use crossterm::{
    cursor::{Hide, Show},
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    },
    execute,
    style::ResetColor,
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, layout::{Position, Rect}, widgets::ListState};
use std::{
    io::{self, IsTerminal, Write},
    time::{Duration, Instant},
};

const REFRESH: Duration = Duration::from_millis(500);
const FRAME_INTERVAL: Duration = Duration::from_millis(28);
/// An open pane that has been quiet for `ACTIVE_PERIOD` asks for new output less often.
const IDLE_FRAME_INTERVAL: Duration = Duration::from_millis(125);
const ACTIVE_PERIOD: Duration = Duration::from_secs(2);

struct Terminal;

impl Terminal {
    fn enter() -> Result<Self> {
        ensure!(
            io::stdin().is_terminal() && io::stdout().is_terminal(),
            "this command needs an interactive terminal. Use yd ls or yd peek for text output"
        );
        terminal::enable_raw_mode()?;
        let guard = Self;
        execute!(io::stdout(), EnterAlternateScreen, Hide, Clear(ClearType::All))?;
        let _ = execute!(io::stdout(), EnableBracketedPaste);
        let _ = execute!(io::stdout(), EnableMouseCapture);
        Ok(guard)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableMouseCapture);
        let _ = execute!(io::stdout(), DisableBracketedPaste);
        let _ = execute!(io::stdout(), ResetColor, LeaveAlternateScreen, Show);
        let _ = terminal::disable_raw_mode();
    }
}

pub fn dashboard() -> Result<()> {
    run(None)
}

pub fn attach(name: &str) -> Result<()> {
    run(Some(name))
}

fn run(initial_session: Option<&str>) -> Result<()> {
    let _restore = Terminal::enter()?;
    let mut terminal = ratatui::Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let size = terminal.size()?;
    let mut area = Rect::new(0, 0, size.width, size.height);
    let mut dashboard = Dashboard::new()?;
    let direct_attach = initial_session.is_some();
    if let Some(name) = initial_session {
        dashboard.open(name, area)?;
    } else {
        dashboard.refresh_preview(view::pane_size(area), true);
    }
    let mut refresh = Instant::now() + REFRESH;
    let mut poll_pane_at = Instant::now();
    let mut pane_active_at = Instant::now();
    let mut redraw = true;
    let mut refresh_failed = false;

    loop {
        if redraw {
            terminal.draw(|frame| view::draw(frame, &mut dashboard, direct_attach))?;
        }
        redraw = false;
        let until_refresh = refresh.saturating_duration_since(Instant::now());
        let wait = if dashboard.pane.is_some() {
            poll_pane_at.saturating_duration_since(Instant::now()).min(until_refresh)
        } else {
            until_refresh
        };

        let mut input = Input::default();
        let mut paste = None;
        let mut refresh_preview = false;
        if event::poll(wait)? {
            pane_active_at = Instant::now();
            match event::read()? {
                Event::Resize(_, _) => {
                    let size = terminal.size()?;
                    area = Rect::new(0, 0, size.width, size.height);
                    refresh_preview = true;
                    redraw = true;
                }
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if let Some(pane) = &dashboard.pane {
                        if key.code == KeyCode::Char('g') && key.modifiers == KeyModifiers::CONTROL {
                            dashboard.detach(!direct_attach)?;
                            if direct_attach {
                                return Ok(());
                            }
                            redraw = true;
                        } else {
                            input = terminal_input(key, pane.size, pane.frame.application_cursor);
                        }
                    } else {
                        if dashboard.menu_key(key, area) {
                            return Ok(());
                        }
                        redraw = true;
                    }
                }
                Event::Paste(text) => paste = Some(text),
                Event::Mouse(event) => (input, redraw) = dashboard.mouse_input(event, area),
                _ => {}
            }
        }

        if Instant::now() >= refresh {
            match dashboard.refresh() {
                Ok(changed) => {
                    redraw |= changed;
                    refresh_failed = false;
                }
                // A stopping server drops its clients, and the next refresh finds it gone.
                Err(_) if !refresh_failed => refresh_failed = true,
                Err(err) => return Err(err),
            }
            if dashboard.pane_exited() {
                dashboard.detach(!direct_attach)?;
                if direct_attach {
                    return Ok(());
                }
                redraw = true;
            }
            refresh_preview = true;
            refresh = Instant::now() + REFRESH;
        }

        if let Some(pane) = &mut dashboard.pane {
            let size = view::pane_size(area);
            if Instant::now() < poll_pane_at
                && input.bytes.is_empty()
                && input.scroll == 0
                && !input.acknowledge
                && paste.is_none()
                && size == pane.size
            {
                continue;
            }
            match pane.update(size, input, paste) {
                Ok(changed) => {
                    redraw |= changed;
                    if changed {
                        pane_active_at = Instant::now();
                    }
                    let interval = if pane_active_at.elapsed() < ACTIVE_PERIOD {
                        FRAME_INTERVAL
                    } else {
                        IDLE_FRAME_INTERVAL
                    };
                    poll_pane_at = Instant::now() + interval;
                }
                Err(err) if direct_attach => return Err(err),
                Err(err) => {
                    dashboard.preview = dashboard.pane.take().map(Preview::from_pane);
                    dashboard.notice = Some(format!("{err:#}"));
                    redraw = true;
                }
            }
        } else {
            redraw |= dashboard.refresh_preview(view::pane_size(area), refresh_preview);
        }
    }
}

struct Dashboard {
    sessions: Vec<SessionInfo>,
    selection: ListState,
    pane: Option<Pane>,
    preview: Option<Preview>,
    notice: Option<String>,
    /// Sessions that the last server left running, for `R` to start again.
    restorable: usize,
    appearance: appearance::Appearance,
    /// The open appearance menu, which previews each choice on the sidebar.
    menu: Option<appearance::Menu>,
    /// The session in the sidebar that the mouse button is down on.
    held: Option<Held>,
}

struct Held {
    name: String,
    /// Once the session has been dragged to another place, releasing the button no longer opens it.
    moved: bool,
}

impl Dashboard {
    fn new() -> Result<Self> {
        let mut dashboard = Self {
            sessions: Vec::new(),
            selection: ListState::default(),
            pane: None,
            preview: None,
            notice: None,
            restorable: 0,
            appearance: appearance::Appearance::load(),
            menu: None,
            held: None,
        };
        dashboard.count_restorable();
        dashboard.refresh()?;
        Ok(dashboard)
    }

    fn refresh(&mut self) -> Result<bool> {
        let attached = self.pane.as_ref().map(|pane| pane.name.as_str());
        let updated = sessions(attached)?;
        if updated == self.sessions {
            return Ok(false);
        }
        let old_index = self.selection.selected().unwrap_or_default();
        let index = self.sessions.get(old_index)
            .and_then(|current| updated.iter().position(|entry| entry.name == current.name))
            .unwrap_or_else(|| old_index.min(updated.len().saturating_sub(1)));
        self.selection.select((!updated.is_empty()).then_some(index));
        self.sessions = updated;
        self.count_restorable();
        Ok(true)
    }

    /// The list changes when a server starts, which is also when restorable sessions appear.
    fn count_restorable(&mut self) {
        // A server with no sessions has nothing in its live list, so this matches either way.
        self.restorable = saved::restorable(!self.sessions.is_empty()).map_or(0, |sessions| sessions.len());
    }

    fn refresh_preview(&mut self, size: Size, poll: bool) -> bool {
        let Some(session) = self.selection.selected().and_then(|index| self.sessions.get(index)) else {
            return self.preview.take().is_some();
        };
        let name = &session.name;
        let current = self.preview.as_ref().filter(|preview| preview.name == *name);
        if current.is_some() && !poll {
            return false;
        }
        let request = Request::Peek { name: name.clone(), formatted: true };
        let snapshot = match protocol::request(request, false) {
            Ok(Some(Reply::Snapshot(snapshot))) => snapshot,
            Ok(Some(Reply::Screen(contents))) => ScreenSnapshot {
                size,
                contents: contents.replace('\n', "\r\n"),
            },
            _ if current.is_some() => return false,
            _ => return self.preview.take().is_some(),
        };
        if current.is_some_and(|preview| preview.snapshot == snapshot) {
            return false;
        }
        self.preview = Some(Preview::new(name.clone(), snapshot));
        true
    }

    fn open(&mut self, name: &str, area: Rect) -> Result<()> {
        if self.pane.as_ref().is_some_and(|pane| pane.name == name) {
            return Ok(());
        }
        let index = self.sessions.iter().position(|session| session.name == name)
            .with_context(|| format!("no session named {name}"))?;
        let session = &self.sessions[index];
        let next = Pane::open(session, view::pane_size(area))?;
        self.detach(false)?;
        self.pane = Some(next);
        self.preview = None;
        self.selection.select(Some(index));
        let first = view::Layout::new(area, self.appearance)
            .map_or(index, |layout| layout.scroll_limit(&self.sessions[..=index]));
        let offset = self.selection.offset().clamp(first, index);
        *self.selection.offset_mut() = offset;
        self.notice = None;
        Ok(())
    }

    fn detach(&mut self, keep_preview: bool) -> Result<()> {
        if let Some(mut pane) = self.pane.take() {
            pane.connection.send(&Input { detach: true, ..Input::default() })?;
            pane.connection.reply()?;
            if keep_preview {
                self.preview = Some(Preview::from_pane(pane));
            }
        }
        Ok(())
    }

    fn pane_exited(&self) -> bool {
        self.pane.as_ref().is_some_and(|pane| {
            pane.was_running && self.sessions.iter().any(|session| {
                session.name == pane.name && session.exited
            })
        })
    }

    fn menu_key(&mut self, key: KeyEvent, area: Rect) -> bool {
        if let Some(menu) = &mut self.menu {
            match menu.key(key, &mut self.appearance) {
                appearance::MenuResult::Open => {}
                appearance::MenuResult::Keep => self.close_menu(true),
                appearance::MenuResult::Cancel => self.close_menu(false),
            }
            return false;
        }
        let index = self.selection.selected().unwrap_or_default();
        let last = self.sessions.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'Q') => return true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return true,
            KeyCode::Up | KeyCode::Char('K') if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.move_session(index, index.saturating_sub(1));
            }
            KeyCode::Down | KeyCode::Char('J') if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.move_session(index, (index + 1).min(last));
            }
            KeyCode::Up | KeyCode::Char('k') => self.select(index.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.select((index + 1).min(last)),
            KeyCode::Home => self.select(0),
            KeyCode::End => self.select(last),
            KeyCode::Char('x' | 'X') => {
                let result = clean_exited().and_then(|message| self.refresh().map(|_| message));
                self.notice = Some(match result {
                    Ok(message) => message.into(),
                    Err(err) => format!("{err:#}"),
                });
            }
            KeyCode::Enter => {
                self.open_selected(index, area);
            }
            KeyCode::Char('m' | 'M') => {
                if let Some(session) = self.sessions.get(index) {
                    let request = Request::Mark { name: session.name.clone(), marked: !session.marked };
                    let result = protocol::request(request, false).and_then(|_| self.refresh());
                    if let Err(err) = result {
                        self.notice = Some(format!("{err:#}"));
                    }
                }
            }
            KeyCode::Char('s' | 'S') => {
                self.menu = Some(appearance::Menu::new(self.appearance));
                self.notice = None;
            }
            KeyCode::Char('r' | 'R') if self.restorable > 0 => {
                let result = restore();
                self.notice = Some(match &result {
                    Ok(names) => format!("Restored {} sessions.", names.len()),
                    Err(err) => format!("{err:#}").replace('\n', " "),
                });
                if let Err(err) = self.refresh() {
                    self.notice = Some(format!("{err:#}"));
                }
                self.count_restorable();
            }
            KeyCode::Char('n' | 'N' | 'c' | 'C') => {
                let claude = matches!(key.code, KeyCode::Char('c' | 'C'));
                let result = launch(None, None, Vec::new(), claude, None).and_then(|name| {
                    self.refresh()?;
                    self.open(&name, area)
                });
                if let Err(err) = result {
                    self.notice = Some(format!("{err:#}"));
                }
            }
            _ => {}
        }
        false
    }

    /// Closes the appearance menu, saving the choice or going back to the one before.
    fn close_menu(&mut self, keep: bool) {
        self.menu = None;
        if !keep {
            return;
        }
        let design = self.appearance.design.name();
        let colors = self.appearance.palette().name;
        self.notice = Some(match self.appearance.save() {
            Ok(()) => format!("Look: {design} design, {colors} colors."),
            Err(err) => format!("Look: {design}, {colors}, not saved: {err:#}"),
        });
    }

    fn open_selected(&mut self, index: usize, area: Rect) {
        if let Some(name) = self.sessions.get(index).map(|session| session.name.clone())
            && let Err(err) = self.open(&name, area)
        {
            self.notice = Some(format!("{err:#}"));
        }
    }

    fn mouse_input(&mut self, event: MouseEvent, area: Rect) -> (Input, bool) {
        let Some(layout) = view::Layout::new(area, self.appearance) else {
            return (Input::default(), false);
        };
        if let Some(menu) = &mut self.menu {
            // A click picks an entry, and a click outside the menu keeps the choice and closes it.
            if let MouseEventKind::Down(MouseButton::Left) = event.kind {
                let menu_layout = layout.menu();
                let position = Position::new(event.column, event.row);
                if let Some((column, index)) = menu_layout.entry_at(position, &self.appearance) {
                    menu.choose(column, index, &mut self.appearance);
                } else if !menu_layout.area.contains(position) {
                    self.close_menu(true);
                }
                return (Input::default(), true);
            }
            return (Input::default(), false);
        }
        if let Some(mut held) = self.held.take() {
            let index = self.sessions.iter().position(|session| session.name == held.name);
            match event.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    // Only the row counts, so the pointer may stray into the pane.
                    let position = Position::new(layout.sidebar.x, event.row);
                    let target = layout.session_at(position, &self.sessions, self.selection.offset());
                    let moved = index.zip(target).is_some_and(|(from, to)| self.move_session(from, to));
                    held.moved |= moved;
                    self.held = Some(held);
                    return (Input::default(), moved);
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    if let Some(index) = index.filter(|_| !held.moved) {
                        self.open_selected(index, area);
                    }
                    return (Input::default(), true);
                }
                // The wheel can bring other places into view during a drag.
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => self.held = Some(held),
                _ => {}
            }
        }
        if let Some(pane) = &mut self.pane
            && let Some(input) = pane.mouse.input(event, layout.pane, pane.size, &pane.frame)
        {
            return (
                Input { acknowledge: matches!(event.kind, MouseEventKind::Down(_)), ..input },
                false,
            );
        }
        let position = Position::new(event.column, event.row);
        if !layout.sidebar.contains(position) {
            return (Input::default(), false);
        }
        let changed = match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                // Releasing the button opens the session, unless it was dragged.
                self.held = layout
                    .session_at(position, &self.sessions, self.selection.offset())
                    .map(|index| Held { name: self.sessions[index].name.clone(), moved: false });
                false
            }
            MouseEventKind::ScrollUp => self.scroll_sidebar(-1, &layout),
            MouseEventKind::ScrollDown => self.scroll_sidebar(1, &layout),
            _ => false,
        };
        (Input::default(), changed)
    }

    fn scroll_sidebar(&mut self, amount: isize, layout: &view::Layout) -> bool {
        let previous = self.selection.offset();
        let offset = previous.saturating_add_signed(amount).min(layout.scroll_limit(&self.sessions));
        if previous == offset {
            return false;
        }
        if self.pane.is_none()
            && let Some(selected) = self.selection.selected()
        {
            let visible = layout.visible_sessions(&self.sessions, offset);
            self.select(selected.clamp(offset, offset + visible.saturating_sub(1)));
        }
        *self.selection.offset_mut() = offset;
        true
    }

    /// Moves a session to another place in the list. Other windows follow at their next refresh.
    fn move_session(&mut self, from: usize, to: usize) -> bool {
        if from == to || from.max(to) >= self.sessions.len() {
            return false;
        }
        let selected = self.selection.selected().map(|index| self.sessions[index].name.clone());
        let session = self.sessions.remove(from);
        self.sessions.insert(to, session);
        // The cursor stays on its session, whichever one moved.
        if let Some(index) = self.sessions.iter().position(|session| Some(&session.name) == selected.as_ref()) {
            self.select(index);
        }
        if let Err(err) = order::save(&self.sessions) {
            self.notice = Some(format!("The new order was not saved: {err:#}"));
        }
        true
    }

    fn select(&mut self, index: usize) {
        if !self.sessions.is_empty() {
            self.selection.select(Some(index));
            self.notice = None;
        }
    }
}

struct Preview {
    name: String,
    snapshot: ScreenSnapshot,
    screen: vt100::Parser,
}

impl Preview {
    fn new(name: String, snapshot: ScreenSnapshot) -> Self {
        let mut screen = vt100::Parser::new(snapshot.size.rows, snapshot.size.cols, 0);
        screen.process(snapshot.contents.as_bytes());
        Self { name, snapshot, screen }
    }

    fn from_pane(pane: Pane) -> Self {
        Self {
            name: pane.name,
            snapshot: ScreenSnapshot::from_screen(pane.screen.screen()),
            screen: pane.screen,
        }
    }
}

struct Pane {
    name: String,
    was_running: bool,
    connection: Connection,
    size: Size,
    screen: vt100::Parser,
    frame: Frame,
    mouse: mouse::PaneMouse,
}

impl Pane {
    fn open(session: &SessionInfo, size: Size) -> Result<Self> {
        let name = session.name.clone();
        let request = Request::Attach { name: name.clone() };
        let mut connection = protocol::open(request, false)?.context("no session server is running")?;
        ensure!(matches!(connection.reply()?, Reply::Ok), "unexpected attach response");
        let mut screen = vt100::Parser::new(size.rows, size.cols, 0);
        let frame = read_screen(&mut connection, &mut screen, Input {
            size: Some(size),
            ..Input::default()
        })?;
        Ok(Self {
            name,
            was_running: !session.exited,
            connection,
            size,
            screen,
            frame,
            mouse: mouse::PaneMouse::default(),
        })
    }

    fn update(&mut self, size: Size, mut input: Input, paste: Option<String>) -> Result<bool> {
        if size != self.size {
            self.screen = vt100::Parser::new(size.rows, size.cols, 0);
            self.size = size;
            input.size = Some(size);
        }
        let mut changed = self.read(input)?;
        if let Some(text) = paste {
            let bytes = if self.frame.bracketed_paste {
                format!("\x1b[200~{text}\x1b[201~").into_bytes()
            } else {
                text.into_bytes()
            };
            for (index, chunk) in bytes.chunks(4096).enumerate() {
                changed |= self.read(Input {
                    bytes: chunk.to_vec(),
                    acknowledge: index == 0,
                    ..Input::default()
                })?;
            }
        }
        Ok(changed)
    }

    fn read(&mut self, input: Input) -> Result<bool> {
        self.frame = read_screen(&mut self.connection, &mut self.screen, input)?;
        if let Some(sequence) = self.frame.clipboard.take().as_ref().and_then(ClipboardCopy::escape_sequence) {
            // The terminal this window runs in owns the real clipboard.
            let mut stdout = io::stdout();
            let _ = stdout.write_all(sequence.as_bytes()).and_then(|()| stdout.flush());
        }
        Ok(self.frame.screen.is_some())
    }
}

fn read_screen(connection: &mut Connection, screen: &mut vt100::Parser, input: Input) -> Result<Frame> {
    connection.send(&input)?;
    let Reply::Frame(frame) = connection.reply()? else {
        bail!("unexpected terminal response");
    };
    if let Some(output) = &frame.screen {
        screen.process(output.as_bytes());
    }
    Ok(frame)
}

fn terminal_input(key: KeyEvent, size: Size, application_cursor: bool) -> Input {
    if key.modifiers == KeyModifiers::SHIFT && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown) {
        let page = i32::from(size.rows.get().saturating_sub(1).max(1));
        return Input {
            scroll: if key.code == KeyCode::PageUp { page } else { -page },
            ..Input::default()
        };
    }
    let bytes = key_bytes(key, application_cursor);
    Input { acknowledge: !bytes.is_empty(), bytes, ..Input::default() }
}

fn key_bytes(key: KeyEvent, application_cursor: bool) -> Vec<u8> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let modifiers = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    match key.code {
        KeyCode::Char(ch) => {
            let mut bytes = Vec::with_capacity(5);
            if alt {
                bytes.push(27);
            }
            let upper = ch.to_ascii_uppercase();
            if ctrl && ('@'..='_').contains(&upper) {
                bytes.push(upper as u8 & 0x1f);
            } else if ctrl && ch == ' ' {
                bytes.push(0);
            } else {
                let mut utf8 = [0; 4];
                bytes.extend_from_slice(ch.encode_utf8(&mut utf8).as_bytes());
            }
            bytes
        }
        KeyCode::Enter => with_alt(b'\r', alt),
        KeyCode::Tab => with_alt(b'\t', alt),
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => with_alt(if ctrl { 8 } else { 127 }, alt),
        KeyCode::Esc => vec![27],
        KeyCode::Up => cursor_key('A', modifiers, application_cursor),
        KeyCode::Down => cursor_key('B', modifiers, application_cursor),
        KeyCode::Right => cursor_key('C', modifiers, application_cursor),
        KeyCode::Left => cursor_key('D', modifiers, application_cursor),
        KeyCode::Home => cursor_key('H', modifiers, application_cursor),
        KeyCode::End => cursor_key('F', modifiers, application_cursor),
        KeyCode::F(number @ 1..=4) => cursor_key(char::from(b'P' + number - 1), modifiers, true),
        KeyCode::F(number @ 5..=12) => tilde_key([15, 17, 18, 19, 20, 21, 23, 24][usize::from(number - 5)], modifiers),
        KeyCode::Insert => tilde_key(2, modifiers),
        KeyCode::Delete => tilde_key(3, modifiers),
        KeyCode::PageUp => tilde_key(5, modifiers),
        KeyCode::PageDown => tilde_key(6, modifiers),
        _ => Vec::new(),
    }
}

fn with_alt(byte: u8, alt: bool) -> Vec<u8> {
    if alt { vec![27, byte] } else { vec![byte] }
}

fn cursor_key(suffix: char, modifiers: u8, application: bool) -> Vec<u8> {
    if modifiers != 1 {
        format!("\x1b[1;{modifiers}{suffix}").into_bytes()
    } else {
        let prefix = if application { 'O' } else { '[' };
        format!("\x1b{prefix}{suffix}").into_bytes()
    }
}

fn tilde_key(number: u8, modifiers: u8) -> Vec<u8> {
    if modifiers == 1 {
        format!("\x1b[{number}~").into_bytes()
    } else {
        format!("\x1b[{number};{modifiers}~").into_bytes()
    }
}
