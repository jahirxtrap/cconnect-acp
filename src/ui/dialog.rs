use unicode_width::UnicodeWidthStr;

use super::editor::{Editor, rule};
use super::menu::{more, window};
use super::style::{Role, SECONDARY, Style};
use super::text::{Line, Span, truncate, wrap};

const SELECTED: Style = Style::new().fg(Role::Suggestion);
const CURRENT: &str = " ✔";
const VISIBLE: usize = 10;
const LEAD: usize = 3;
const FIELD_LEAD: &str = " ❯ ";

pub struct Choice {
    pub label: String,
    pub detail: Option<String>,
}

impl Choice {
    pub fn new(label: impl Into<String>, detail: Option<String>) -> Self {
        Self { label: label.into(), detail }
    }
}

pub struct Dialog {
    pub title: String,
    pub subtitle: Option<String>,
    pub body: Vec<Line>,
    pub question: Option<String>,
    pub choices: Vec<Choice>,
    pub selected: usize,
    pub current: Option<usize>,
    pub field: Option<Editor>,
    pub footer: &'static str,
}

impl Dialog {
    pub fn new(title: impl Into<String>, choices: Vec<Choice>, footer: &'static str) -> Self {
        Self { title: title.into(), subtitle: None, body: Vec::new(), question: None, choices, selected: 0, current: None, field: None, footer }
    }

    pub fn pick(title: impl Into<String>, choices: Vec<Choice>, current: Option<usize>) -> Self {
        let mut dialog = Self::new(title, choices, "enter to select · esc to cancel");
        dialog.current = current;
        dialog.selected = current.unwrap_or(0);
        dialog
    }

    pub fn up(&mut self) {
        self.selected = self.selected.checked_sub(1).unwrap_or(self.choices.len().saturating_sub(1));
    }

    pub fn down(&mut self) {
        self.selected = if self.selected + 1 >= self.choices.len() { 0 } else { self.selected + 1 };
    }

    pub fn number(&mut self, digit: u32) -> bool {
        let index = digit as usize;
        if (1..=self.choices.len()).contains(&index) {
            self.selected = index - 1;
            return true;
        }
        false
    }

    pub fn render(&self, width: usize, height: usize) -> (Vec<Line>, Option<(usize, usize)>) {
        let inner = width.saturating_sub(1).max(1);
        let mut lines = vec![rule(width, Some(Role::Suggestion))];
        lines.extend(wrap(&[Span::new(&self.title, SELECTED.bold())], inner, &[Span::plain(" ")], &[Span::plain(" ")]));
        if let Some(subtitle) = &self.subtitle {
            lines.extend(wrap(&[Span::new(subtitle, SECONDARY)], inner, &[Span::plain(" ")], &[Span::plain(" ")]));
        }
        if !self.body.is_empty() {
            let dashes = Line::new(vec![Span::new("╌".repeat(width), SECONDARY)]);
            lines.push(Line::blank());
            lines.push(dashes.clone());
            lines.extend(self.body.iter().cloned());
            lines.push(dashes);
        }
        lines.push(Line::blank());
        if let Some(question) = &self.question {
            lines.push(Line::new(vec![Span::plain(format!(" {question}"))]));
        }
        let mut cursor = None;
        if let Some(editor) = &self.field {
            let (field, (row, column)) = editor.lines(width.saturating_sub(FIELD_LEAD.width()), None, 0, None);
            cursor = Some((lines.len() + row, FIELD_LEAD.width() + column));
            lines.extend(field.into_iter().enumerate().map(|(index, line)| {
                let lead = if index == 0 { Span::new(FIELD_LEAD, SELECTED) } else { Span::plain(" ".repeat(FIELD_LEAD.width())) };
                Line::new([vec![lead], line.spans].concat())
            }));
        }
        let room = height.saturating_sub(lines.len() + 4).clamp(3, VISIBLE);
        let first = window(self.selected, self.choices.len(), room);
        let digits = self.choices.len().to_string().len();
        let marked = |index: usize| if Some(index) == self.current { CURRENT.width() } else { 0 };
        let shown = || self.choices.iter().enumerate().skip(first).take(room);
        let label_width = shown().map(|(index, choice)| choice.label.width() + marked(index)).max().unwrap_or(0);
        if first > 0 {
            lines.push(more(LEAD, "↑", first));
        }
        for (index, choice) in shown() {
            let chosen = index == self.selected;
            let number = format!("{:>digits$}. ", index + 1);
            let lead = if chosen { Span::new(" ❯ ", SELECTED) } else { Span::plain("   ") };
            let mut spans = vec![lead, Span::new(number.clone(), SECONDARY)];
            let used = LEAD + number.width();
            let label = truncate(&choice.label, width.saturating_sub(used + marked(index)));
            let shown = label.width() + marked(index);
            spans.push(Span::new(&label, if chosen { SELECTED } else { Style::new() }));
            if marked(index) > 0 {
                spans.push(Span::new(CURRENT, Style::new().fg(Role::Success)));
            }
            if let Some(detail) = &choice.detail {
                let gap = label_width.saturating_sub(shown) + 2;
                let room = width.saturating_sub(used + shown + gap);
                if room > 1 {
                    spans.push(Span::new(format!("{}{}", " ".repeat(gap), truncate(detail, room)), SECONDARY));
                }
            }
            lines.push(Line::new(spans));
        }
        let rest = self.choices.len().saturating_sub(first + room);
        if rest > 0 {
            lines.push(more(LEAD, "↓", rest));
        }
        lines.push(Line::blank());
        lines.push(Line::new(vec![Span::new(format!(" {}", self.footer), SECONDARY)]));
        (lines, cursor)
    }
}
