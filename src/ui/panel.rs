use std::collections::BTreeSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthStr;

use super::editor::rule;
use super::menu::{more, window};
use super::style::{BOLD, Role, SECONDARY, Style};
use super::text::{Line, Span, truncate, wrap};

const SELECTED: Style = Style::new().fg(Role::Suggestion);
const SEARCH_GLYPH: &str = "⌕ ";
const INDENT: &str = "  ";
const ROW_LEAD: usize = 4;
const DETAIL_INDENT: usize = 8;
const COLUMN_GAP: usize = 2;
const VISIBLE_ROWS: usize = 6;
const CLEAR_HINT: &str = "esc to clear";

const FULLSCREEN_EDGE: &str = "▔";
const FOCUSED_TAB: Style = Style::new().fg(Role::InverseText).bg(Role::Suggestion).bold();

pub fn top_border(width: usize, fullscreen: bool) -> Line {
    if fullscreen { Line::new(vec![Span::plain(FULLSCREEN_EDGE.repeat(width))]) } else { rule(width, None) }
}

pub fn tab_bar<'a>(title: &str, names: impl Iterator<Item = &'a str>, active: usize, focused: bool) -> Line {
    let mut bar = vec![Span::plain(INDENT), Span::new(title, BOLD), Span::plain(" ")];
    for (index, name) in names.enumerate() {
        let style = match (index == active, focused) {
            (true, true) => FOCUSED_TAB,
            (true, false) => BOLD.inverse(),
            _ => Style::new(),
        };
        bar.push(Span::new(format!(" {name} "), style));
        bar.push(Span::plain(" "));
    }
    Line::new(bar)
}

pub struct Row {
    pub key: String,
    pub label: String,
    pub glyph: Option<(&'static str, Role)>,
    pub kind: Option<&'static str>,
    pub meta: String,
    pub detail: Option<String>,
    pub group: usize,
}

pub struct Tab {
    pub name: &'static str,
    pub summary: String,
    pub placeholder: &'static str,
    pub noun: &'static str,
    pub groups: Vec<(String, String)>,
    pub rows: Vec<Row>,
    pub checkable: bool,
    pub footer: &'static str,
}

pub enum Outcome {
    Stay,
    Close,
    Enter(String),
    Letter(char, String),
}

pub struct Panel {
    pub title: &'static str,
    pub tabs: Vec<Tab>,
    pub tab: usize,
    selected: usize,
    query: String,
    searching: bool,
    checked: BTreeSet<String>,
}

impl Panel {
    pub fn new(title: &'static str, tabs: Vec<Tab>, tab: usize) -> Self {
        Self { title, tabs, tab, selected: 0, query: String::new(), searching: false, checked: BTreeSet::new() }
    }

    fn current(&self) -> &Tab {
        &self.tabs[self.tab]
    }

    fn visible(&self) -> Vec<&Row> {
        let needle = self.query.to_lowercase();
        let tab = self.current();
        let rank = |row: &Row| {
            if row.label.to_lowercase().contains(&needle) || row.key.contains(&needle) {
                Some(0)
            } else {
                row.detail.as_ref().filter(|detail| detail.to_lowercase().contains(&needle)).map(|_| 1)
            }
        };
        let mut ranked: Vec<(usize, &Row)> = tab.rows.iter().filter_map(|row| rank(row).map(|rank| (rank, row))).collect();
        ranked.sort_by_key(|(rank, row)| (*rank, row.group));
        ranked.into_iter().map(|(_, row)| row).collect()
    }

    pub fn checked(&self) -> Vec<String> {
        self.checked.iter().cloned().collect()
    }

    pub fn key(&mut self, key: KeyEvent) -> Outcome {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let count = self.visible().len();
        let chosen = || self.visible().get(self.selected).map(|row| row.key.clone());
        if self.searching {
            match key.code {
                KeyCode::Esc => {
                    self.query.clear();
                    self.searching = false;
                }
                KeyCode::Enter | KeyCode::Down => self.searching = false,
                KeyCode::Backspace => {
                    self.query.pop();
                }
                KeyCode::Char(character) if !control => self.query.push(character),
                _ => return Outcome::Stay,
            }
            self.selected = 0;
            return Outcome::Stay;
        }
        match key.code {
            KeyCode::Esc if !self.query.is_empty() => {
                self.query.clear();
                self.selected = 0;
            }
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Up => self.selected = self.selected.checked_sub(1).unwrap_or(count.saturating_sub(1)),
            KeyCode::Down => self.selected = if self.selected + 1 >= count { 0 } else { self.selected + 1 },
            KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab => {
                let step = if matches!(key.code, KeyCode::Left | KeyCode::BackTab) { self.tabs.len() - 1 } else { 1 };
                self.tab = (self.tab + step) % self.tabs.len();
                self.selected = 0;
                self.query.clear();
            }
            KeyCode::Char('/') => self.searching = true,
            KeyCode::Char(' ') if self.current().checkable => {
                if let Some(key) = chosen()
                    && !self.checked.remove(&key)
                {
                    self.checked.insert(key);
                }
            }
            KeyCode::Enter => return chosen().map_or(Outcome::Stay, Outcome::Enter),
            KeyCode::Char(letter) if !control => return chosen().map_or(Outcome::Stay, |key| Outcome::Letter(letter, key)),
            _ => {}
        }
        Outcome::Stay
    }

    pub fn lines(&self, width: usize, height: usize, fullscreen: bool) -> Vec<Line> {
        let tab = self.current();
        let mut lines = vec![top_border(width, fullscreen)];
        lines.push(tab_bar(self.title, self.tabs.iter().map(|tab| tab.name), self.tab, false));
        lines.push(Line::blank());
        lines.push(Line::new(vec![Span::new(format!("{INDENT}{}", truncate(&tab.summary, width.saturating_sub(2))), SECONDARY)]));
        lines.push(Line::blank());
        let search = match (self.query.is_empty(), self.searching) {
            (true, false) => vec![Span::new(format!("{INDENT}{SEARCH_GLYPH}{}", tab.placeholder), SECONDARY)],
            (true, true) => vec![
                Span::new(format!("{INDENT}{SEARCH_GLYPH}"), SECONDARY),
                Span::new(" ", Style::new().inverse()),
                Span::new(tab.placeholder, SECONDARY),
            ],
            (false, searching) => {
                let mut spans = vec![Span::new(format!("{INDENT}{SEARCH_GLYPH}"), SECONDARY), Span::plain(&self.query)];
                if searching {
                    spans.push(Span::new(" ", Style::new().inverse()));
                }
                spans
            }
        };
        lines.push(Line::new(search));
        lines.push(Line::blank());
        let visible = self.visible();
        if visible.is_empty() {
            let message = if self.query.is_empty() {
                format!("No {}", tab.noun)
            } else {
                format!("No {} match \"{}\"", tab.noun, self.query)
            };
            lines.push(Line::new(vec![Span::new(format!("{INDENT}{message}"), SECONDARY)]));
            lines.push(Line::blank());
            lines.push(Line::new(vec![Span::new(format!("{INDENT}{CLEAR_HINT}"), SECONDARY)]));
            return lines;
        }
        let per_row = if visible.iter().any(|row| row.detail.is_some()) { 2 } else { 1 };
        let room = (height.saturating_sub(lines.len() + 6) / per_row).clamp(2, VISIBLE_ROWS * 2 / per_row);
        let first = window(self.selected, visible.len(), room);
        let shown = &visible[first..(first + room).min(visible.len())];
        let lead = |row: &Row| row.glyph.map_or(0, |(glyph, _)| glyph.width() + 1) + if tab.checkable { 4 } else { 0 };
        let label_width = visible.iter().map(|row| lead(row) + row.label.width()).max().unwrap_or(0);
        let column = (ROW_LEAD + label_width + COLUMN_GAP).min(width * 2 / 3);
        if first > 0 {
            lines.push(more(ROW_LEAD, "↑", first));
        }
        let kind_width = visible.iter().filter_map(|row| row.kind).map(UnicodeWidthStr::width).max().map_or(0, |width| width + COLUMN_GAP);
        let mut group = None;
        for (offset, row) in shown.iter().enumerate() {
            let chosen = first + offset == self.selected;
            if group != Some(row.group) {
                if let Some((title, note)) = tab.groups.get(row.group).filter(|(title, _)| !title.is_empty()) {
                    if group.is_some() {
                        lines.push(Line::blank());
                    }
                    let mut heading = vec![Span::new(format!("{}{title}", " ".repeat(ROW_LEAD)), BOLD)];
                    if !note.is_empty() {
                        heading.push(Span::new(format!("  {note}"), SECONDARY));
                    }
                    lines.push(Line::new(heading));
                }
                group = Some(row.group);
            }
            let mut spans = vec![Span::new(if chosen { "  ❯ " } else { "    " }, SELECTED)];
            if tab.checkable {
                spans.push(Span::plain(if self.checked.contains(&row.key) { "[✔] " } else { "[ ] " }));
            }
            if let Some((glyph, role)) = row.glyph {
                spans.push(Span::new(format!("{glyph} "), Style::new().fg(role)));
            }
            let label = truncate(&row.label, column.saturating_sub(ROW_LEAD + lead(row) + 1));
            let pad = column.saturating_sub(ROW_LEAD + lead(row) + label.width());
            spans.push(Span::new(label, if chosen { SELECTED } else { Style::new() }));
            let kind = row.kind.map(|kind| format!("{kind:<0$}", kind_width)).unwrap_or_else(|| " ".repeat(kind_width));
            let meta = truncate(&row.meta, width.saturating_sub(column + kind_width));
            spans.push(Span::new(format!("{}{kind}{meta}", " ".repeat(pad)), SECONDARY));
            lines.push(Line::new(spans));
            if let Some(detail) = &row.detail {
                let text = truncate(detail, width.saturating_sub(DETAIL_INDENT));
                lines.push(Line::new(vec![Span::new(format!("{}{text}", " ".repeat(DETAIL_INDENT)), SECONDARY)]));
            }
        }
        let rest = visible.len().saturating_sub(first + room);
        if rest > 0 {
            if per_row > 1 {
                lines.push(Line::blank());
            }
            lines.push(more(ROW_LEAD, "↓", rest));
        }
        lines.push(Line::blank());
        lines.extend(wrap(&[Span::new(tab.footer, SECONDARY)], width, &[Span::plain(INDENT)], &[Span::plain(INDENT)]));
        lines
    }
}
