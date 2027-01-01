use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers as M};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default, Clone, Debug)]
pub struct Editor {
    pub text: String,
    /// Byte offset at a grapheme boundary, not a terminal column.
    pub cursor: usize,
    preferred_col: Option<usize>,
}

impl Editor {
    pub fn new(text: String) -> Self {
        let mut editor = Self::default();
        editor.insert(&text);
        editor
    }

    pub fn insert(&mut self, s: &str) {
        let normalized;
        let s = if s.contains('\r') {
            normalized = s.replace("\r\n", "\n").replace('\r', "\n");
            &normalized
        } else {
            s
        };
        self.cursor = replace(&mut self.text, self.cursor..self.cursor, s);
        self.preferred_col = None;
    }

    /// Return false for submit, application shortcuts and other unhandled keys.
    pub fn key(&mut self, key: KeyEvent) -> bool {
        use KeyCode::*;

        if key.kind == KeyEventKind::Release {
            return false;
        }
        let before = &self.text[..self.cursor];
        let after = &self.text[self.cursor..];
        match (key.code, key.modifiers) {
            (Enter, M::SHIFT) | (Char('j' | 'J'), M::CONTROL) => self.insert("\n"),
            (Char(c), M::NONE | M::SHIFT) if !c.is_control() => {
                self.insert(c.encode_utf8(&mut [0; 4]));
            }
            (Left, M::CONTROL | M::ALT) => {
                self.cursor = before.unicode_word_indices().next_back().map_or(0, |w| w.0);
            }
            (Right, M::CONTROL | M::ALT) => {
                self.cursor = self
                    .text
                    .unicode_word_indices()
                    .find(|&(i, _)| i > self.cursor)
                    .map_or(self.text.len(), |w| w.0);
            }
            (Left | Backspace, M::NONE) => {
                let prev = before.grapheme_indices(true).next_back().map_or(0, |g| g.0);
                self.cursor = if key.code == Backspace {
                    replace(&mut self.text, prev..self.cursor, "")
                } else {
                    prev
                };
            }
            (Right | Delete, M::NONE) => {
                let next = self.cursor + after.graphemes(true).next().map_or(0, str::len);
                self.cursor = if key.code == Delete {
                    replace(&mut self.text, self.cursor..next, "")
                } else {
                    next
                };
            }
            (Home, M::NONE) => self.cursor = before.rfind('\n').map_or(0, |i| i + 1),
            (End, M::NONE) => self.cursor += after.find('\n').unwrap_or(after.len()),
            (Up | Down, M::NONE) => {
                // Navigate logical lines, retaining the target cell across short lines.
                let start = before.rfind('\n').map_or(0, |i| i + 1);
                let col = *self
                    .preferred_col
                    .get_or_insert_with(|| before[start..].graphemes(true).map(cell_width).sum());
                let target = if key.code == Up {
                    if start == 0 {
                        return true;
                    }
                    before[..start - 1].rfind('\n').map_or(0, |i| i + 1)
                } else if let Some(i) = after.find('\n') {
                    self.cursor + i + 1
                } else {
                    return true;
                };
                self.cursor = target;
                let mut cells = 0;
                for g in self.text[target..].graphemes(true) {
                    cells += cell_width(g);
                    if g == "\n" || cells > col {
                        break;
                    }
                    self.cursor += g.len();
                }
                return true;
            }
            _ => return false,
        }
        self.preferred_col = None;
        true
    }

    /// Soft-wrap whole clusters, positioning the caret in terminal cells.
    pub fn layout(&self, width: usize) -> (Vec<String>, usize, usize) {
        let width = width.max(1);
        let mut rows = Vec::new();
        let mut line = String::new();
        let mut col = 0;
        let mut caret = (0, 0);
        // Include the final insertion point: an exact fill needs a fresh row
        // for the cursor even when there is no further text to wrap.
        let end = std::iter::once((self.text.len(), ""));
        for (i, g) in self.text.grapheme_indices(true).chain(end) {
            let rendered = display(g);
            let cells = rendered.width();
            let overflow = col != 0 && g != "\n" && col + cells > width;
            if overflow || (i == self.cursor && col >= width) {
                rows.push(std::mem::take(&mut line));
                col = 0;
            }
            if i == self.cursor {
                caret = (rows.len(), col);
            }
            if g == "\n" {
                rows.push(std::mem::take(&mut line));
                col = 0;
            } else {
                line.push_str(rendered);
                col += cells;
            }
        }
        rows.push(line);
        (rows, caret.0, caret.1)
    }

    pub fn query(&self) -> Option<(char, String)> {
        token(&self.text, self.cursor).map(|t| (t.marker, t.prefix.to_owned()))
    }

    /// `value` is a command name or workspace path, without the trigger.
    pub fn complete(&mut self, value: &str) {
        let Some(t) = token(&self.text, self.cursor) else {
            return;
        };
        let quote = t.marker == '@'
            && (value.contains(char::is_whitespace)
                || value.contains('@')
                || value.ends_with(['.', ',', ';', ':', '!', '?', ')', ']', '}', '>']));
        // Core has no escape syntax for a literal double quote in a quoted path.
        if quote && value.contains('"') {
            return;
        }
        let mut replacement = if quote {
            format!("@\"{value}\"")
        } else {
            format!("{}{value}", t.marker)
        };
        replacement.push(' ');
        let end = t.end + usize::from(self.text[t.end..].starts_with(' '));
        let range = t.start..end;
        self.cursor = replace(&mut self.text, range, &replacement);
        self.preferred_col = None;
    }
}

// An edit can join the two sides into one cluster (e.g. inserting a ZWJ).
// Return the first grapheme boundary at or after the inserted text.
fn replace(text: &mut String, range: Range<usize>, value: &str) -> usize {
    let end = range.start + value.len();
    text.replace_range(range, value);
    if end == text.len() {
        return end;
    }
    text.grapheme_indices(true)
        .find(|&(i, _)| i >= end)
        .map_or(text.len(), |(i, _)| i)
}

fn display(g: &str) -> &str {
    match g {
        "\t" => "    ",
        _ if g.contains(char::is_control) => "�",
        _ => g,
    }
}

fn cell_width(g: &str) -> usize {
    display(g).width()
}

struct Token<'a> {
    marker: char,
    prefix: &'a str,
    start: usize,
    end: usize,
}

// Match the trigger before the caret, but replace the entire token when editing
// in the middle, including the closing quote of an existing mention.
fn token(text: &str, cursor: usize) -> Option<Token<'_>> {
    let before = &text[..cursor];
    let after = &text[cursor..];
    let word_end = cursor + after.find(char::is_whitespace).unwrap_or(after.len());
    if let Some(prefix) = before.strip_prefix('/')
        && !prefix.contains(char::is_whitespace)
    {
        return Some(Token {
            marker: '/',
            prefix,
            start: 0,
            end: word_end,
        });
    }
    if let Some((left, prefix)) = before.rsplit_once("@\"")
        && (left.is_empty() || left.ends_with(char::is_whitespace))
        && !prefix.contains(['"', '\n'])
    {
        let line = after.split('\n').next().unwrap_or_default();
        let end = cursor + line.find('"').map_or(0, |i| i + 1);
        return Some(Token {
            marker: '@',
            prefix,
            start: left.len(),
            end,
        });
    }
    let (left, prefix) = before.rsplit_once('@')?;
    if (!left.is_empty() && !left.ends_with(char::is_whitespace))
        || prefix.contains(char::is_whitespace)
        || text[left.len() + 1..word_end].contains(['@', '"'])
    {
        return None;
    }
    Some(Token {
        marker: '@',
        prefix,
        start: left.len(),
        end: word_end,
    })
}

/// Split /attach arguments. Backslashes are always literal, including those
/// in UNC prefixes and just before the closing quote of a Windows directory.
pub fn paths(raw: &str) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    let mut path = String::new();
    let mut quote = None;
    for c in raw.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => path.push(c),
            None if c == '"' || (c == '\'' && path.is_empty()) => quote = Some(c),
            None if c.is_whitespace() => {
                if !path.is_empty() {
                    result.push(std::mem::take(&mut path));
                }
            }
            None => path.push(c),
        }
    }
    if quote.is_some() {
        return Err("Незакрытая кавычка в пути к файлу".into());
    }
    if !path.is_empty() {
        result.push(path);
    }
    if result.is_empty() {
        return Err("Укажите путь к файлу: /attach <путь>".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyCode::*;

    fn press(editor: &mut Editor, code: KeyCode) {
        assert!(editor.key(KeyEvent::new(code, M::NONE)));
    }

    #[test]
    fn edits_whole_graphemes_in_both_directions() {
        let mut e = Editor::new("яe\u{301}👩‍💻🇷🇺".into());
        press(&mut e, Left);
        assert_eq!(e.cursor, "яe\u{301}👩‍💻".len());
        press(&mut e, Backspace);
        press(&mut e, Left);
        assert_eq!(e.cursor, "я".len());
        press(&mut e, Delete);
        assert_eq!(e.text, "я🇷🇺");
        press(&mut e, Right);
        assert_eq!(e.cursor, e.text.len());
        press(&mut e, Backspace);
        assert_eq!(e.text, "я");
    }

    #[test]
    fn insertion_can_join_existing_clusters() {
        let mut e = Editor::new("👩💻".into());
        press(&mut e, Left);
        e.insert("\u{200d}");
        assert_eq!(e.cursor, e.text.len());
        press(&mut e, Backspace);
        assert_eq!(e.text, "");
    }

    #[test]
    fn multiline_paste_and_shortcuts_leave_submit_to_the_caller() {
        let mut e = Editor::new("[]".into());
        press(&mut e, Left);
        e.insert("a\r\nб\rc");
        assert!(e.key(KeyEvent::new(Enter, M::SHIFT)));
        assert!(e.key(KeyEvent::new(Char('j'), M::CONTROL)));
        assert!(e.key(KeyEvent::new(Char('Я'), M::SHIFT)));
        assert!(!e.key(KeyEvent::new(Enter, M::NONE)));
        assert!(!e.key(KeyEvent::new(Tab, M::NONE)));
        assert!(!e.key(KeyEvent::new(Char('c'), M::CONTROL)));
        let release = KeyEvent::new_with_kind(Backspace, M::NONE, KeyEventKind::Release);
        assert!(!e.key(release));
        assert_eq!(e.text, "[a\nб\nc\n\nЯ]");
        assert_eq!(e.cursor, e.text.len() - 1);
    }

    #[test]
    fn logical_lines_keep_a_preferred_cell_column() {
        let mut e = Editor::new("界abc\nя\n123".into());
        press(&mut e, Up);
        assert_eq!(&e.text[..e.cursor], "界abc\nя");
        press(&mut e, Up);
        assert_eq!(&e.text[..e.cursor], "界a");
        press(&mut e, End);
        assert_eq!(&e.text[..e.cursor], "界abc");
        press(&mut e, Down);
        press(&mut e, Home);
        assert_eq!(&e.text[..e.cursor], "界abc\n");
        press(&mut e, Down);
        assert_eq!(&e.text[e.cursor..], "123");
    }

    #[test]
    fn moves_over_unicode_words_and_separators() {
        let mut e = Editor::new("раз, два\nтри".into());
        assert!(e.key(KeyEvent::new(Left, M::CONTROL)));
        assert_eq!(&e.text[e.cursor..], "три");
        assert!(e.key(KeyEvent::new(Left, M::ALT)));
        assert_eq!(&e.text[e.cursor..], "два\nтри");
        assert!(e.key(KeyEvent::new(Right, M::ALT)));
        assert_eq!(&e.text[e.cursor..], "три");
        assert!(e.key(KeyEvent::new(Right, M::CONTROL)));
        assert_eq!(e.cursor, e.text.len());
    }

    #[test]
    fn wraps_in_cells_and_reserves_an_end_caret() {
        let mut e = Editor::new("a界e\u{301}\n👩‍💻".into());
        let (rows, row, col) = e.layout(2);
        assert_eq!(rows, ["a", "界", "e\u{301}", "👩‍💻", ""]);
        assert_eq!((row, col), (4, 0));
        e.cursor = 1;
        let (_, row, col) = e.layout(2);
        assert_eq!((row, col), (1, 0));
        assert_eq!(Editor::default().layout(0), (vec![String::new()], 0, 0));
        let (rows, row, col) = Editor::new("ab\n".into()).layout(2);
        assert_eq!(rows, ["ab", ""]);
        assert_eq!((row, col), (1, 0));
    }

    #[test]
    fn slash_completion_only_at_the_start_and_preserves_arguments() {
        let mut e = Editor::new("/mod аргумент".into());
        assert!(e.query().is_none());
        e.cursor = 3;
        assert_eq!(e.query(), Some(('/', "mo".into())));
        e.complete("model");
        assert_eq!(e.text, "/model аргумент");
        assert_eq!(e.cursor, "/model ".len());
        assert!(Editor::new("текст /he".into()).query().is_none());
    }

    #[test]
    fn quoted_and_plain_mentions_match_core_boundaries() {
        for s in ["john@example", "@john@example", "@@", "@\"done\"", "@a b"] {
            assert!(Editor::new(s.into()).query().is_none(), "{s}");
        }
        let mut e = Editor::new("см.\n@\"путь с".into());
        assert_eq!(e.query(), Some(('@', "путь с".into())));
        e.complete("путь с пробелом.rs");
        assert_eq!(e.text, "см.\n@\"путь с пробелом.rs\" ");
        e.insert("@");
        assert_eq!(e.query(), Some(('@', String::new())));
        e.complete("src/a@b.rs");
        assert!(e.text.ends_with("@\"src/a@b.rs\" "));
        e.cursor = "см.\n@\"путь".len();
        e.complete("src/main.rs");
        assert_eq!(e.text, "см.\n@src/main.rs @\"src/a@b.rs\" ");
    }

    #[test]
    fn attach_preserves_windows_paths_and_rejects_unclosed_quotes() {
        let raw = r#" "C:\My Files\a.png" '\\share\a b' C:\files\one.txt O'Brien.md "D:\" "#;
        assert_eq!(
            paths(raw).unwrap(),
            [
                r"C:\My Files\a.png",
                r"\\share\a b",
                r"C:\files\one.txt",
                "O'Brien.md",
                r"D:\",
            ]
        );
        assert!(paths("one \"two").is_err());
        assert!(paths("  ").is_err());
    }
}
