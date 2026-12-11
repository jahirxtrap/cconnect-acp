use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthChar;

use super::style::{Role, Style};
use super::text::{Line, Span, truncate};

const PROMPT: &str = "❯\u{a0}";
const HANG: &str = "  ";
const NAME_MARGIN: usize = 6;
const LABEL_LEAD: usize = 3;

#[derive(Default)]
pub struct Editor {
    pub text: String,
    cursor: usize,
    history: Vec<String>,
    recalled: Option<usize>,
    draft: String,
    search: Option<Search>,
}

struct Search {
    query: String,
    found: Option<usize>,
    original: String,
    failed: bool,
}

#[derive(PartialEq, Eq)]
pub enum Searched {
    Stay,
    Done,
    Submit,
}

impl Editor {
    pub fn with_history(history: Vec<String>) -> Self {
        Self { history, ..Self::default() }
    }

    pub fn recalled(&self) -> Option<(usize, usize)> {
        self.recalled.or(self.search.as_ref().and_then(|search| search.found)).map(|index| (index + 1, self.history.len()))
    }

    pub fn searching(&self) -> Option<(&str, bool)> {
        self.search.as_ref().map(|search| (search.query.as_str(), search.failed))
    }

    pub fn begin_search(&mut self) {
        if self.search.is_none() {
            self.search = Some(Search { query: String::new(), found: None, original: self.text.clone(), failed: false });
        }
    }

    pub fn search_key(&mut self, key: KeyEvent) -> Searched {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('r') if control => self.seek(true),
            KeyCode::Char('c') if control => {
                if let Some(search) = self.search.take() {
                    self.set(search.original);
                }
                return Searched::Done;
            }
            KeyCode::Esc | KeyCode::Tab => return self.accept(Searched::Done),
            KeyCode::Enter => return self.accept(Searched::Submit),
            KeyCode::Backspace => {
                if let Some(search) = self.search.as_mut() {
                    search.query.pop();
                }
                self.seek(false);
            }
            KeyCode::Char(character) if inserts(&key) => {
                if let Some(search) = self.search.as_mut() {
                    search.query.push(character);
                }
                self.seek(false);
            }
            _ => {}
        }
        Searched::Stay
    }

    fn accept(&mut self, outcome: Searched) -> Searched {
        self.search = None;
        self.recalled = None;
        self.cursor = self.text.len();
        outcome
    }

    fn seek(&mut self, older: bool) {
        let Some(search) = self.search.as_mut() else { return };
        if search.query.is_empty() {
            search.found = None;
            search.failed = false;
            self.text = search.original.clone();
            self.cursor = self.text.len();
            return;
        }
        let below = match (older, search.found) {
            (true, Some(index)) => index,
            _ => self.history.len(),
        };
        let wanted = search.query.to_lowercase();
        match (0..below).rev().find(|index| self.history[*index].to_lowercase().contains(&wanted)) {
            Some(index) => {
                search.found = Some(index);
                search.failed = false;
                self.text = self.history[index].clone();
                self.cursor = self.text.len();
            }
            None => search.failed = true,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn set(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
        self.recalled = None;
    }

    pub fn take(&mut self) -> String {
        let text = std::mem::take(&mut self.text);
        self.cursor = 0;
        self.recalled = None;
        if !text.trim().is_empty() && self.history.last() != Some(&text) {
            self.history.push(text.clone());
        }
        text
    }

    pub fn remember(&mut self, text: &str) {
        if self.history.last().map(String::as_str) != Some(text) {
            self.history.push(text.to_owned());
        }
    }

    pub fn insert(&mut self, piece: &str) {
        let piece = piece.replace("\r\n", "\n").replace('\r', "\n");
        self.text.insert_str(self.cursor, &piece);
        self.cursor += piece.len();
    }

    pub fn edit(&mut self, key: KeyEvent) -> bool {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('a') if control && !alt => self.home(),
            KeyCode::Char('e') if control && !alt => self.end(),
            KeyCode::Char('u') if control && !alt => self.kill_before(),
            KeyCode::Char('k') if control && !alt => self.kill_after(),
            KeyCode::Char('w') if control && !alt => self.delete_word(),
            KeyCode::Char('b') if alt && !control => self.word_left(),
            KeyCode::Char('f') if alt && !control => self.word_right(),
            KeyCode::Char(character) if inserts(&key) => self.insert(character.encode_utf8(&mut [0; 4])),
            KeyCode::Backspace if control || alt => self.delete_word(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Left if control || alt => self.word_left(),
            KeyCode::Right if control || alt => self.word_right(),
            KeyCode::Left => self.left(),
            KeyCode::Right => self.right(),
            KeyCode::Home => self.home(),
            KeyCode::End => self.end(),
            _ => return false,
        }
        true
    }

    pub fn backspace(&mut self) {
        if let Some(previous) = self.before().chars().next_back() {
            self.cursor -= previous.len_utf8();
            self.text.remove(self.cursor);
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.text.len() {
            self.text.remove(self.cursor);
        }
    }

    pub fn left(&mut self) {
        if let Some(previous) = self.before().chars().next_back() {
            self.cursor -= previous.len_utf8();
        }
    }

    pub fn right(&mut self) {
        if let Some(next) = self.text[self.cursor..].chars().next() {
            self.cursor += next.len_utf8();
        }
    }

    pub fn word_left(&mut self) {
        let before = self.before().trim_end();
        self.cursor = before.rfind(char::is_whitespace).map_or(0, |space| space + 1);
    }

    pub fn word_right(&mut self) {
        let after = &self.text[self.cursor..];
        let skipped = after.len() - after.trim_start().len();
        self.cursor += skipped + after.trim_start().find(char::is_whitespace).unwrap_or(after.trim_start().len());
    }

    pub fn delete_word(&mut self) {
        let end = self.cursor;
        self.word_left();
        self.text.drain(self.cursor..end);
    }

    pub fn home(&mut self) {
        self.cursor = self.before().rfind('\n').map_or(0, |newline| newline + 1);
    }

    pub fn end(&mut self) {
        self.cursor += self.text[self.cursor..].find('\n').unwrap_or(self.text.len() - self.cursor);
    }

    pub fn kill_before(&mut self) {
        let end = self.cursor;
        self.home();
        self.text.drain(self.cursor..end);
    }

    pub fn kill_after(&mut self) {
        let start = self.cursor;
        self.end();
        self.text.drain(start..self.cursor);
        self.cursor = start;
    }

    pub fn up(&mut self) -> bool {
        let Some(newline) = self.before().rfind('\n') else { return self.recall(true) };
        let column = self.column();
        let start = self.text[..newline].rfind('\n').map_or(0, |previous| previous + 1);
        self.cursor = start + offset_at(&self.text[start..newline], column);
        true
    }

    pub fn down(&mut self) -> bool {
        let Some(newline) = self.text[self.cursor..].find('\n').map(|found| self.cursor + found) else {
            return self.recall(false);
        };
        let column = self.column();
        let start = newline + 1;
        let end = self.text[start..].find('\n').map_or(self.text.len(), |found| start + found);
        self.cursor = start + offset_at(&self.text[start..end], column);
        true
    }

    fn recall(&mut self, older: bool) -> bool {
        let next = match (self.recalled, older) {
            (None, true) if !self.history.is_empty() => Some(self.history.len() - 1),
            (Some(index), true) if index > 0 => Some(index - 1),
            (Some(index), false) if index + 1 < self.history.len() => Some(index + 1),
            (Some(_), false) => None,
            _ => return false,
        };
        if self.recalled.is_none() {
            self.draft = self.text.clone();
        }
        self.text = next.map_or_else(|| std::mem::take(&mut self.draft), |index| self.history[index].clone());
        self.cursor = self.text.len();
        self.recalled = next;
        true
    }

    pub fn before(&self) -> &str {
        &self.text[..self.cursor]
    }

    fn column(&self) -> usize {
        let line = self.before().rfind('\n').map_or(self.before(), |newline| &self.before()[newline + 1..]);
        line.chars().count()
    }

    pub fn token(&self) -> Option<(usize, &str)> {
        let before = self.before();
        let start = before.rfind(char::is_whitespace).map_or(0, |space| space + 1);
        let token = &before[start..];
        (token.starts_with('/') && start == 0 || token.starts_with('@')).then_some((start, token))
    }

    pub fn replace_token(&mut self, start: usize, with: &str) {
        let end = self.text[self.cursor..].find(char::is_whitespace).map_or(self.text.len(), |found| self.cursor + found);
        self.text.replace_range(start..end, with);
        self.cursor = start + with.len();
    }

    pub fn at_end(&self) -> bool {
        self.cursor == self.text.len()
    }

    pub fn lines(&self, width: usize, placeholder: Option<&str>, command: usize, argument_hint: Option<&str>) -> (Vec<Line>, (usize, usize)) {
        let (mut lines, cursor) = self.plain_lines(width, placeholder);
        if let Some(first) = lines.first_mut().filter(|_| command > 0 && !self.text.is_empty()) {
            let typed = first.spans.pop().map(|span| span.text).unwrap_or_default();
            let cut = typed.char_indices().nth(command).map_or(typed.len(), |(offset, _)| offset);
            first.spans.push(Span::new(&typed[..cut], Style::new().fg(Role::Suggestion)));
            first.spans.push(Span::plain(&typed[cut..]));
        }
        if let Some(hint) = argument_hint.filter(|_| self.at_end() && lines.len() == 1) {
            lines[0].spans.push(Span::plain(" "));
            lines[0].spans.push(Span::new(hint, Style::new().fg(Role::Inactive)));
        }
        (lines, cursor)
    }

    pub fn place(&mut self, line: usize, column: usize, width: usize) {
        let (rows, stops) = self.layout(width);
        let line = line.min(rows.len().saturating_sub(1));
        let column = column.saturating_sub(HANG.len());
        if let Some(&(offset, _, _)) = stops.iter().rfind(|(_, row, at)| *row == line && *at <= column) {
            self.cursor = offset;
        }
    }

    fn layout(&self, width: usize) -> (Vec<String>, Vec<(usize, usize, usize)>) {
        let available = width.saturating_sub(HANG.len()).max(1);
        let mut rows = Vec::new();
        let mut stops = Vec::new();
        let mut current = String::new();
        let mut used = 0;
        for (index, character) in self.text.char_indices().chain(std::iter::once((self.text.len(), ' '))) {
            let size = if character == '\n' { 0 } else { character.width().unwrap_or(0) };
            if used + size > available {
                rows.push(std::mem::take(&mut current));
                used = 0;
            }
            stops.push((index, rows.len(), used));
            if index == self.text.len() {
                break;
            }
            if character == '\n' {
                rows.push(std::mem::take(&mut current));
                used = 0;
                continue;
            }
            current.push(character);
            used += size;
        }
        rows.push(current);
        (rows, stops)
    }

    fn plain_lines(&self, width: usize, placeholder: Option<&str>) -> (Vec<Line>, (usize, usize)) {
        let margin = HANG.len();
        if self.text.is_empty() {
            let hint = Span::new(placeholder.unwrap_or_default(), Style::new().dim());
            return (vec![Line::new(vec![Span::plain(PROMPT), hint])], (0, margin));
        }
        let (rows, stops) = self.layout(width);
        let cursor = stops.iter().find(|(offset, _, _)| *offset == self.cursor).map_or((0, margin), |&(_, row, at)| (row, margin + at));
        let lines = rows
            .into_iter()
            .enumerate()
            .map(|(index, text)| Line::new(vec![Span::plain(if index == 0 { PROMPT } else { HANG }), Span::plain(text)]))
            .collect();
        (lines, cursor)
    }
}

fn offset_at(line: &str, column: usize) -> usize {
    line.char_indices().nth(column).map_or(line.len(), |(offset, _)| offset)
}

pub fn inserts(key: &KeyEvent) -> bool {
    !key.modifiers.contains(KeyModifiers::CONTROL) || key.modifiers.contains(KeyModifiers::ALT)
}

pub fn rule(width: usize, role: Option<Role>) -> Line {
    Line::new(vec![Span::new("─".repeat(width), Style { fg: role, ..Style::new() })])
}

pub fn prompt_rule(width: usize, name: Option<&str>, color: Option<Role>, label: Option<&str>) -> Line {
    let border = Style::new().fg(color.unwrap_or(Role::PromptBorder));
    let mut spans = Vec::new();
    if let Some(label) = label {
        spans.push(Span::new(format!("{} ", "─".repeat(LABEL_LEAD)), border));
        spans.push(Span::new(format!("{label} "), Style::new().fg(Role::Inactive)));
    }
    let used: usize = spans.iter().map(Span::width).sum();
    let tail = name.map_or_else(Vec::new, |name| {
        let chip = format!(" {} ", truncate(name, width.saturating_sub(NAME_MARGIN + used)));
        let shown = color.map_or(border, |role| Style::new().fg(Role::InverseText).bg(role));
        vec![Span::new(chip, shown), Span::new("─", border)]
    });
    let fill = width.saturating_sub(used + tail.iter().map(Span::width).sum::<usize>());
    spans.push(Span::new("─".repeat(fill), border));
    spans.extend(tail);
    Line::new(spans)
}
