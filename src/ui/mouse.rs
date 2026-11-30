use crate::protocol::{Frame, Input, MouseTracking, Size};
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use vt100::{MouseProtocolEncoding, MouseProtocolMode};

#[derive(Default)]
pub(super) struct PaneMouse {
    pressed: u8,
}

impl PaneMouse {
    pub fn input(&mut self, event: MouseEvent, area: Rect, size: Size, frame: &Frame) -> Option<Input> {
        let area = Rect::new(area.x, area.y, area.width.min(size.cols.get()), area.height.min(size.rows.get()));
        let inside = area.contains(Position::new(event.column, event.row));
        let captured = match event.kind {
            MouseEventKind::Up(button) | MouseEventKind::Drag(button) => {
                self.pressed & (1 << button_code(button)) != 0
            }
            _ => false,
        };
        if !inside && !captured {
            return None;
        }
        if let MouseEventKind::Up(button) = event.kind {
            self.pressed &= !(1 << button_code(button));
        }
        if frame.in_scrollback || frame.mouse.mode == MouseProtocolMode::None {
            let scroll = match event.kind {
                MouseEventKind::ScrollUp => 3,
                MouseEventKind::ScrollDown => -3,
                _ => 0,
            };
            return Some(Input { scroll, ..Input::default() });
        }
        // A drag or release belongs to the pane where its press was sent.
        if matches!(event.kind, MouseEventKind::Up(_) | MouseEventKind::Drag(_)) && !captured {
            return Some(Input::default());
        }
        let column = event.column.clamp(area.left(), area.right() - 1) - area.x + 1;
        let row = event.row.clamp(area.top(), area.bottom() - 1) - area.y + 1;
        let bytes = encode(frame.mouse, event, column, row);
        if let MouseEventKind::Down(button) = event.kind
            && !bytes.is_empty()
        {
            self.pressed |= 1 << button_code(button);
        }
        Some(Input { bytes, ..Input::default() })
    }
}

fn button_code(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    }
}

fn encode(tracking: MouseTracking, event: MouseEvent, column: u16, row: u16) -> Vec<u8> {
    use MouseEventKind::{Down, Drag, Moved, ScrollDown, ScrollLeft, ScrollRight, ScrollUp, Up};
    use MouseProtocolMode::{AnyMotion, ButtonMotion, Press};

    let (button, release) = match event.kind {
        Down(button) => (button_code(button), false),
        Up(button) if tracking.mode != Press => (button_code(button), true),
        Drag(button) if matches!(tracking.mode, ButtonMotion | AnyMotion) => (32 + button_code(button), false),
        Moved if tracking.mode == AnyMotion => (35, false),
        ScrollUp => (64, false),
        ScrollDown => (65, false),
        ScrollLeft => (66, false),
        ScrollRight => (67, false),
        _ => return Vec::new(),
    };
    let modifiers = 4 * u8::from(event.modifiers.contains(KeyModifiers::SHIFT))
        + 8 * u8::from(event.modifiers.contains(KeyModifiers::ALT))
        + 16 * u8::from(event.modifiers.contains(KeyModifiers::CONTROL));
    let button = button + modifiers;
    if tracking.encoding == MouseProtocolEncoding::Sgr {
        let suffix = if release { 'm' } else { 'M' };
        return format!("\x1b[<{button};{column};{row}{suffix}").into_bytes();
    }
    let button = if release { 3 + modifiers } else { button };
    let payload = [u16::from(button) + 32, column + 32, row + 32];
    if tracking.encoding == MouseProtocolEncoding::Utf8 {
        let mut report = String::from("\x1b[M");
        report.extend(payload.map(|value| char::from_u32(value.into()).unwrap()));
        return report.into_bytes();
    }
    if column > 223 || row > 223 {
        return Vec::new();
    }
    let mut report = b"\x1b[M".to_vec();
    report.extend(payload.map(|value| value as u8));
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE }
    }

    #[test]
    fn mouse_reports_pane_coordinates_and_releases_across_the_border() {
        let mut mouse = PaneMouse::default();
        let pane = Rect::new(25, 0, 55, 23);
        let frame = Frame {
            screen: None,
            application_cursor: false,
            bracketed_paste: false,
            mouse: MouseTracking { mode: MouseProtocolMode::ButtonMotion, encoding: MouseProtocolEncoding::Sgr },
            in_scrollback: false,
            clipboard: None,
        };
        let left = MouseButton::Left;
        let click = mouse.input(event(MouseEventKind::Down(left), 28, 4), pane, Size::default(), &frame).unwrap();
        assert_eq!(click.bytes, b"\x1b[<0;4;5M");
        let release = mouse.input(event(MouseEventKind::Up(left), 22, 5), pane, Size::default(), &frame).unwrap();
        assert_eq!(release.bytes, b"\x1b[<0;1;6m");
    }

    #[test]
    fn wheel_scrolls_history_when_mouse_tracking_is_inactive() {
        let mut mouse = PaneMouse::default();
        let frame: Frame = serde_json::from_str(r#"{"screen":null,"application_cursor":false,"bracketed_paste":false}"#).unwrap();
        let wheel = event(MouseEventKind::ScrollUp, 28, 4);
        let input = mouse.input(wheel, Rect::new(25, 0, 55, 23), Size::default(), &frame).unwrap();
        assert_eq!(input.scroll, 3);
        assert!(input.bytes.is_empty());
    }
}
