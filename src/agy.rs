use crate::protocol::AgentState;

/// Reads Antigravity CLI (`agy`) status from the visible terminal screen.
///
/// The CLI draws its prompt box between two `──` dividers, with a `>` prompt line inside.
/// While a turn is running, the footer below the bottom divider shows `esc to cancel` and a
/// Braille spinner line appears just above the top divider. When the turn finishes, both
/// disappear while the prompt box stays on screen.
pub fn screen_state(screen: &vt100::Screen) -> Option<AgentState> {
    let contents = screen.contents();
    let lines: Vec<_> = contents
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(20)
        .collect();

    if let Some((bottom_rule, top_rule)) = find_prompt_box(&lines) {
        let footer = &lines[..bottom_rule];
        if footer.iter().any(|line| is_selector_footer(line)) {
            return Some(AgentState::Waiting);
        }
        if footer.iter().any(|line| is_working_footer(line)) {
            return Some(AgentState::Working);
        }
        if lines
            .get(top_rule + 1..)
            .unwrap_or_default()
            .iter()
            .take(3)
            .any(|line| is_spinner_line(line))
        {
            return Some(AgentState::Working);
        }
        return Some(AgentState::Idle);
    }

    if is_waiting_dialog(&lines) {
        return Some(AgentState::Waiting);
    }
    if lines
        .iter()
        .take(4)
        .any(|line| is_working_footer(line) || is_spinner_line(line))
    {
        return Some(AgentState::Working);
    }
    None
}

fn is_rule(line: &str) -> bool {
    line.starts_with("──")
}

fn is_prompt_line(line: &str) -> bool {
    line.starts_with('>') || line.starts_with('❯')
}

/// Returns `(bottom_rule, top_rule)` indices in bottom-up `lines` when the composer box is shown.
fn find_prompt_box(lines: &[&str]) -> Option<(usize, usize)> {
    for bottom in 0..lines.len().min(5) {
        if !is_rule(lines[bottom]) {
            continue;
        }
        let end = lines.len().min(bottom + 10);
        if let Some(top) = ((bottom + 2)..end)
            .find(|&index| is_rule(lines[index]) && is_prompt_line(lines[index - 1]))
        {
            return Some((bottom, top));
        }
    }
    None
}

fn is_working_footer(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("esc to cancel") || lower.contains("esc to interrupt")
}

fn is_selector_footer(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let confirm = lower.contains("enter to select")
        || lower.contains("enter to confirm")
        || lower.contains("enter to submit");
    let nav = lower.contains("esc") || lower.contains("cancel") || line.contains('↑') || line.contains('↓');
    confirm && nav
}

fn is_spinner_line(line: &str) -> bool {
    let mut chars = line.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    // Non-blank Unicode Braille Patterns (U+2801..=U+28FF), used by CLI spinners.
    ('\u{2801}'..='\u{28FF}').contains(&first) && chars.next().is_none_or(char::is_whitespace)
}

fn is_waiting_dialog(lines: &[&str]) -> bool {
    let mut choice = false;
    let mut dialog = false;
    let mut yes_no = false;
    for (index, line) in lines.iter().enumerate() {
        if index < 8 && is_selector_footer(line) {
            return true;
        }
        let lower = line.to_ascii_lowercase();
        if index < 8 && (lower.contains("[y/n]") || lower.contains("(y/n)")) {
            yes_no = true;
        }
        if let Some(selected) = line
            .strip_prefix('❯')
            .or_else(|| line.strip_prefix('>'))
            .or_else(|| line.strip_prefix('▸'))
        {
            let rest = selected.trim_start();
            let numbered = rest
                .split_once('.')
                .is_some_and(|(number, _)| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()));
            let lower_rest = rest.to_ascii_lowercase();
            let approval = lower_rest.starts_with("allow")
                || lower_rest.starts_with("yes")
                || lower_rest.starts_with("approve")
                || lower_rest.starts_with("deny")
                || lower_rest.starts_with("no");
            choice |= numbered || approval;
        }
        dialog |= lower.contains("do you want to")
            || lower.contains("would you like to")
            || lower.contains("allow once")
            || lower.contains("always allow")
            || lower.contains("trust this folder")
            || lower.contains("select login")
            || lower.contains("approve this")
            || lower.contains("permission");
    }
    (choice && dialog) || (yes_no && dialog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_agy_working_waiting_and_idle_screens() {
        let cases = [
            // Live working screen with spinner and footer.
            (
                "● Explored 1 file (main.rs)\r\n\
                 ⣻  Thinking about the change... 4s\r\n\
                 ──────────\r\n\
                 >\r\n\
                 ──────────\r\n\
                 esc to cancel                                   Gemini 4 Neon · high",
                Some(AgentState::Working),
            ),
            // Working screen with a tip line between spinner and prompt box, and custom footer.
            (
                "⣻  Running tests... 15s\r\n\
                 └ Tip: Press shift+tab to cycle modes.\r\n\
                 ──────────\r\n\
                 >\r\n\
                 ──────────\r\n\
                 custom status line",
                Some(AgentState::Working),
            ),
            // Idle screen, even when previous assistant reply mentions "esc to cancel" and "Allow once".
            (
                "  The footer shows esc to cancel while working, or Allow once on approval.\r\n\
                 ──────────\r\n\
                 >\r\n\
                 ──── ctx 42% ────\r\n\
                 ? for shortcuts                                 Gemini 4 Neon · high",
                Some(AgentState::Idle),
            ),
            // Multi-line draft inside idle composer.
            (
                "──────────\r\n\
                 > first line of prompt\r\n\
                   second line of prompt\r\n\
                 ──────────\r\n\
                 ? for shortcuts",
                Some(AgentState::Idle),
            ),
            // Interactive selector / ask_question waiting for user input.
            (
                "Which palette do you prefer?\r\n\
                 ❯ 1. CGA\r\n\
                   2. Amber\r\n\
                 ↑/↓ navigate · Enter to select · Esc to cancel",
                Some(AgentState::Waiting),
            ),
            // Permission approval prompt without the composer box.
            (
                "Do you want to run this command?\r\n\
                 > Allow once\r\n\
                   Always allow\r\n\
                   Deny",
                Some(AgentState::Waiting),
            ),
            // Yes/no confirmation dialog.
            (
                "Allow this tool permission? [y/n]",
                Some(AgentState::Waiting),
            ),
            // Ambiguous startup output before TUI draws.
            ("Loading Antigravity CLI...", None),
        ];
        for (text, expected) in cases {
            let mut parser = vt100::Parser::default();
            parser.process(text.as_bytes());
            assert_eq!(screen_state(parser.screen()), expected, "{text:?}");
        }
    }
}
