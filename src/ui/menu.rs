use unicode_width::UnicodeWidthStr;

use super::style::{Role, SECONDARY, Style};
use super::text::{Line, Span, truncate, wrap};

const SELECTED: Style = Style::new().fg(Role::Suggestion);
const VISIBLE: usize = 15;
const LEAD: usize = 4;
const GAP: usize = 4;

#[derive(Clone)]
pub struct Suggestion {
    pub name: String,
    pub description: String,
}

pub struct Menu {
    pub items: Vec<Suggestion>,
    pub selected: usize,
    pub start: usize,
}

impl Menu {
    pub fn new(items: Vec<Suggestion>, start: usize) -> Self {
        Self { items, selected: 0, start }
    }

    pub fn current(&self) -> Option<&Suggestion> {
        self.items.get(self.selected)
    }

    pub fn up(&mut self) {
        self.selected = self.selected.checked_sub(1).unwrap_or(self.items.len().saturating_sub(1));
    }

    pub fn down(&mut self) {
        self.selected = if self.selected + 1 >= self.items.len() { 0 } else { self.selected + 1 };
    }

    pub fn lines(&self, width: usize, height: usize) -> Vec<Line> {
        let visible = VISIBLE.min(height.saturating_sub(2)).max(1);
        let first = window(self.selected, self.items.len(), visible);
        let column = (self.items.iter().map(|item| item.name.width()).max().unwrap_or(0) + LEAD + GAP).min(width / 2);
        let mut lines = Vec::new();
        if first > 0 {
            lines.push(more(LEAD, "↑", first));
        }
        for (index, item) in self.items.iter().enumerate().skip(first).take(visible) {
            let chosen = index == self.selected;
            let style = if chosen { SELECTED } else { SECONDARY };
            let name = truncate(&item.name, column.saturating_sub(LEAD + 1));
            let lead = Span::new(if chosen { "  ❯ " } else { "    " }, style);
            let head = Span::new(format!("{name}{}", " ".repeat(column - LEAD - name.width())), style);
            let room = width.saturating_sub(column).max(1);
            if chosen {
                let hang = Span::plain(" ".repeat(column));
                lines.extend(wrap(&[Span::new(&item.description, style)], width, &[lead, head], &[hang]));
            } else {
                lines.push(Line::new(vec![lead, head, Span::new(truncate(&item.description, room), style)]));
            }
        }
        let rest = self.items.len().saturating_sub(first + visible);
        if rest > 0 {
            lines.push(more(LEAD, "↓", rest));
        }
        lines
    }
}

pub fn window(selected: usize, total: usize, visible: usize) -> usize {
    selected.saturating_sub(visible.saturating_sub(1)).min(total.saturating_sub(visible))
}

pub fn more(lead: usize, arrow: &str, count: usize) -> Line {
    Line::new(vec![Span::new(format!("{}{arrow} {count} more", " ".repeat(lead)), SECONDARY)])
}
