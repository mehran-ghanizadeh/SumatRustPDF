use gpui::Keystroke;

/// Lightweight, self-contained single-line text input state for Find, Command Palette,
/// Password modal, and inline page-number jumping.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextInputState {
    pub value: String,
    /// Cursor position as a UTF-8 byte index on a valid char boundary.
    pub cursor: usize,
    /// When true, the entire string is selected (e.g. after Ctrl+A).
    pub select_all: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextInputOutcome {
    Ignored,
    Changed,
    CursorMoved,
    Submit,
    SubmitPrev,
    Cancel,
}

impl TextInputState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_value(value: impl Into<String>) -> Self {
        let value = value.into();
        let cursor = value.len();
        Self {
            value,
            cursor,
            select_all: false,
        }
    }

    pub fn set_value(&mut self, value: impl Into<String>) {
        self.value = value.into();
        self.cursor = self.value.len();
        self.select_all = false;
    }

    pub fn clear(&mut self) {
        self.value.clear();
        self.cursor = 0;
        self.select_all = false;
    }

    pub fn select_all(&mut self) {
        self.select_all = !self.value.is_empty();
        self.cursor = self.value.len();
    }

    pub fn insert_str(&mut self, s: &str) {
        if self.select_all {
            self.value.clear();
            self.cursor = 0;
            self.select_all = false;
        }
        self.value.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    pub fn backspace(&mut self) -> bool {
        if self.select_all {
            self.clear();
            return true;
        }
        if self.cursor == 0 {
            return false;
        }
        let prev = prev_char_boundary(&self.value, self.cursor);
        self.value.replace_range(prev..self.cursor, "");
        self.cursor = prev;
        true
    }

    pub fn delete(&mut self) -> bool {
        if self.select_all {
            self.clear();
            return true;
        }
        if self.cursor >= self.value.len() {
            return false;
        }
        let next = next_char_boundary(&self.value, self.cursor);
        self.value.replace_range(self.cursor..next, "");
        true
    }

    pub fn move_left(&mut self) {
        self.select_all = false;
        self.cursor = prev_char_boundary(&self.value, self.cursor);
    }

    pub fn move_right(&mut self) {
        self.select_all = false;
        self.cursor = next_char_boundary(&self.value, self.cursor);
    }

    pub fn move_home(&mut self) {
        self.select_all = false;
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.select_all = false;
        self.cursor = self.value.len();
    }

    /// Returns text split around cursor for rendering a crisp caret.
    pub fn display_parts(&self, masked: bool) -> (String, String) {
        if masked {
            let before_chars = self.value[..self.cursor].chars().count();
            let after_chars = self.value[self.cursor..].chars().count();
            ("•".repeat(before_chars), "•".repeat(after_chars))
        } else {
            (
                self.value[..self.cursor].to_string(),
                self.value[self.cursor..].to_string(),
            )
        }
    }

    /// Processes a GPUI Keystroke. Returns what happened so the caller can react.
    pub fn handle_keystroke(&mut self, ks: &Keystroke, digits_only: bool) -> TextInputOutcome {
        let key = ks.key.as_str();
        let ctrl = ks.modifiers.control || ks.modifiers.platform;

        if key == "escape" {
            return TextInputOutcome::Cancel;
        }
        if key == "enter" {
            return if ks.modifiers.shift {
                TextInputOutcome::SubmitPrev
            } else {
                TextInputOutcome::Submit
            };
        }
        if ctrl && key.eq_ignore_ascii_case("a") {
            self.select_all();
            return TextInputOutcome::CursorMoved;
        }
        if key == "backspace" {
            return if self.backspace() {
                TextInputOutcome::Changed
            } else {
                TextInputOutcome::CursorMoved
            };
        }
        if key == "delete" {
            return if self.delete() {
                TextInputOutcome::Changed
            } else {
                TextInputOutcome::CursorMoved
            };
        }
        if key == "left" {
            self.move_left();
            return TextInputOutcome::CursorMoved;
        }
        if key == "right" {
            self.move_right();
            return TextInputOutcome::CursorMoved;
        }
        if key == "home" {
            self.move_home();
            return TextInputOutcome::CursorMoved;
        }
        if key == "end" {
            self.move_end();
            return TextInputOutcome::CursorMoved;
        }

        if ctrl || ks.modifiers.alt {
            return TextInputOutcome::Ignored;
        }

        if let Some(ch) = &ks.key_char {
            let filtered: String = ch
                .chars()
                .filter(|c| !c.is_control() && (!digits_only || c.is_ascii_digit()))
                .collect();
            if !filtered.is_empty() {
                self.insert_str(&filtered);
                return TextInputOutcome::Changed;
            }
        } else if key == "space" && !digits_only {
            self.insert_str(" ");
            return TextInputOutcome::Changed;
        }

        TextInputOutcome::Ignored
    }
}

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    if idx == 0 {
        return 0;
    }
    let mut i = idx - 1;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    let mut i = idx + 1;
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_backspace_utf8() {
        let mut input = TextInputState::new();
        input.insert_str("hello");
        assert_eq!(input.value, "hello");
        input.move_left();
        input.move_left();
        input.insert_str("X");
        assert_eq!(input.value, "helXlo");
        assert!(input.backspace());
        assert_eq!(input.value, "hello");
        input.move_home();
        assert!(input.delete());
        assert_eq!(input.value, "ello");
    }

    #[test]
    fn select_all_replaces_text() {
        let mut input = TextInputState::with_value("previous");
        input.select_all();
        input.insert_str("new");
        assert_eq!(input.value, "new");
        assert_eq!(input.cursor, 3);
    }

    #[test]
    fn masked_display_uses_bullets() {
        let mut input = TextInputState::with_value("secret");
        input.move_left();
        input.move_left();
        let (before, after) = input.display_parts(true);
        assert_eq!(before, "••••");
        assert_eq!(after, "••");
    }
}
