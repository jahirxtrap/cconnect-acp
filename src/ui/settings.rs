use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthStr;

use super::menu::{more, window};
use super::panel::{tab_bar, top_border};
use super::style::{BOLD, Role, SECONDARY, Style};
use super::text::{Line, Span, truncate};

const TITLE: &str = "Settings";
const SEARCH_GLYPH: &str = "⌕";
const PLACEHOLDER: &str = "Search settings…";
const INDENT: &str = "  ";
const ROW_LEAD: usize = 4;
const COLUMN_GAP: usize = 2;
const OPENS: &str = " ›";
const FIXED_ROWS: usize = 9;
const SELECTED: Style = Style::new().fg(Role::Suggestion);

pub enum Value {
    Toggle(bool),
    Pick(String),
}

pub struct Entry {
    pub id: &'static str,
    pub label: String,
    pub value: Value,
}

pub enum Page {
    Facts(Vec<(String, String)>),
    Entries(Vec<Entry>),
}

pub struct Tab {
    pub name: &'static str,
    pub page: Page,
}

#[derive(Clone, Copy, PartialEq)]
enum Focus {
    Tabs,
    Search,
    List,
}

pub enum Outcome {
    Stay,
    Close,
    Change(&'static str),
}

pub struct Settings {
    pub tabs: Vec<Tab>,
    tab: usize,
    focus: Focus,
    query: String,
    selected: usize,
}

impl Settings {
    pub fn new(tabs: Vec<Tab>, tab: usize) -> Self {
        let focus = if matches!(tabs[tab].page, Page::Entries(_)) { Focus::Search } else { Focus::Tabs };
        Self { tabs, tab, focus, query: String::new(), selected: 0 }
    }

    pub fn refresh(&mut self, tabs: Vec<Tab>) {
        self.tabs = tabs;
        self.selected = self.selected.min(self.matching().len().saturating_sub(1));
    }

    fn entries(&self) -> &[Entry] {
        match &self.tabs[self.tab].page {
            Page::Entries(entries) => entries,
            Page::Facts(_) => &[],
        }
    }

    fn matching(&self) -> Vec<&Entry> {
        let needle = self.query.to_lowercase();
        self.entries().iter().filter(|entry| entry.label.to_lowercase().contains(&needle)).collect()
    }

    fn switch(&mut self, forward: bool) {
        let count = self.tabs.len();
        self.tab = if forward { (self.tab + 1) % count } else { (self.tab + count - 1) % count };
        self.query.clear();
        self.selected = 0;
    }

    pub fn key(&mut self, key: KeyEvent) -> Outcome {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let count = self.matching().len();
        let chosen = |settings: &Self| settings.matching().get(settings.selected).map(|entry| entry.id);
        let listed = matches!(self.tabs[self.tab].page, Page::Entries(_));
        match (self.focus, key.code) {
            (Focus::Search, KeyCode::Esc) if !self.query.is_empty() => {
                self.query.clear();
                self.selected = 0;
            }
            (_, KeyCode::Esc) => return Outcome::Close,
            (Focus::Tabs, KeyCode::Left | KeyCode::BackTab) => self.switch(false),
            (Focus::Tabs, KeyCode::Right | KeyCode::Tab) => self.switch(true),
            (Focus::Tabs, KeyCode::Down) if listed => self.focus = Focus::Search,
            (Focus::Search, KeyCode::Up) => self.focus = Focus::Tabs,
            (Focus::Search, KeyCode::Down) if count > 0 => {
                self.focus = Focus::List;
                self.selected = 0;
            }
            (Focus::Search, KeyCode::Enter) => return chosen(self).map_or(Outcome::Stay, Outcome::Change),
            (Focus::Search, KeyCode::Backspace) => {
                self.query.pop();
                self.selected = 0;
            }
            (Focus::Search, KeyCode::Char(character)) if !control => {
                self.query.push(character);
                self.selected = 0;
            }
            (Focus::List, KeyCode::Up) if self.selected == 0 => self.focus = Focus::Search,
            (Focus::List, KeyCode::Up) => self.selected -= 1,
            (Focus::List, KeyCode::Down) => self.selected = (self.selected + 1).min(count.saturating_sub(1)),
            (Focus::List, KeyCode::Char('/')) => self.focus = Focus::Search,
            (Focus::List, KeyCode::Enter | KeyCode::Char(' ')) => return chosen(self).map_or(Outcome::Stay, Outcome::Change),
            _ => {}
        }
        Outcome::Stay
    }

    pub fn lines(&self, width: usize, height: usize, fullscreen: bool) -> Vec<Line> {
        let mut lines = vec![top_border(width, fullscreen)];
        lines.push(tab_bar(TITLE, self.tabs.iter().map(|tab| tab.name), self.tab, self.focus == Focus::Tabs));
        lines.push(Line::blank());
        match &self.tabs[self.tab].page {
            Page::Facts(facts) => {
                let column = facts.iter().map(|(label, _)| label.width() + 1).max().unwrap_or(0) + COLUMN_GAP;
                for (label, value) in facts {
                    let head = format!("{label}:");
                    let pad = " ".repeat(column.saturating_sub(head.width()));
                    let room = width.saturating_sub(INDENT.len() + column);
                    lines.push(Line::new(vec![Span::plain(INDENT), Span::new(head, BOLD), Span::plain(format!("{pad}{}", truncate(value, room)))]));
                }
                lines.push(Line::blank());
                lines.push(footer("←/→ to switch · esc to close"));
            }
            Page::Entries(_) => self.entry_lines(&mut lines, width, height),
        }
        lines
    }

    fn entry_lines(&self, lines: &mut Vec<Line>, width: usize, height: usize) {
        let searching = self.focus == Focus::Search;
        let glyph = if searching { SELECTED } else { SECONDARY };
        let search = match self.query.is_empty() {
            true => vec![Span::plain(INDENT), Span::new(SEARCH_GLYPH, glyph), Span::new(format!(" {PLACEHOLDER}"), SECONDARY)],
            false => vec![Span::plain(INDENT), Span::new(SEARCH_GLYPH, glyph), Span::new(format!(" {}", self.query), if searching { Style::new() } else { SECONDARY })],
        };
        lines.push(Line::new(search));
        lines.push(Line::blank());
        let matching = self.matching();
        let room = height.saturating_sub(FIXED_ROWS).max(1);
        let first = window(self.selected, matching.len(), room);
        let column = (matching.iter().map(|entry| entry.label.width()).max().unwrap_or(0) + COLUMN_GAP).min(width / 2);
        if first > 0 {
            lines.push(more(ROW_LEAD, "↑", first));
        }
        for (index, entry) in matching.iter().enumerate().skip(first).take(room) {
            let listed = self.focus == Focus::List && index == self.selected;
            let pointer = if listed || (searching && index == 0) { "❯" } else { " " };
            let pointer_style = if listed { SELECTED } else { SECONDARY };
            let text = if listed { SELECTED } else { Style::new() };
            let label = truncate(&entry.label, column.saturating_sub(COLUMN_GAP));
            let pad = " ".repeat(column.saturating_sub(label.width()));
            let (value, opens) = match &entry.value {
                Value::Toggle(on) => ((if *on { "on" } else { "off" }).to_owned(), false),
                Value::Pick(value) => (value.clone(), true),
            };
            let mut spans = vec![Span::plain(INDENT), Span::new(pointer, pointer_style), Span::new(format!(" {label}{pad}{value}"), text)];
            if opens {
                spans.push(Span::new(OPENS, SECONDARY));
            }
            lines.push(Line::new(spans));
        }
        if matching.is_empty() {
            lines.push(Line::new(vec![Span::new(format!("{INDENT}No settings match \"{}\"", self.query), SECONDARY)]));
        }
        let rest = matching.len().saturating_sub(first + room);
        if rest > 0 {
            lines.push(more(ROW_LEAD, "↓", rest));
        }
        lines.push(Line::blank());
        let hint = match (self.focus, self.query.is_empty()) {
            (Focus::Tabs, _) => "↓ to navigate · ←/→ to switch · esc to close",
            (Focus::Search, true) => "↓ to navigate · ↑ to switch tabs · esc to close",
            (Focus::Search, false) => "↓ to navigate · ↑ to switch tabs · esc to clear",
            (Focus::List, _) => match matching.get(self.selected).map(|entry| &entry.value) {
                Some(Value::Pick(_)) => "↑/↓ to navigate · / to search · enter to open · esc to close",
                _ => "↑/↓ to navigate · / to search · enter to change · esc to close",
            },
        };
        lines.push(footer(hint));
    }
}

fn footer(text: &str) -> Line {
    Line::new(vec![Span::new(format!("{INDENT}{text}"), SECONDARY)])
}
