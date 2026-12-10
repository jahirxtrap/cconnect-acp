use std::iter;

use unicode_width::UnicodeWidthStr;

use super::style::{Role, SECONDARY, Style};
use super::text::{Line, Span, truncate, wrap};

const SELECTED: Style = Style::new().fg(Role::Suggestion);
const LEAD: usize = 4;
const NAME_PAD: usize = 5;
const ARGUMENT_PAD: usize = 3;
const NAME_SHARE: f64 = 0.4;
const OVERLAY_ROWS: usize = 5;
const WRAPPED_ROWS: usize = 2;
const CLASSIC_MARGIN: usize = 2;

#[derive(Clone)]
pub struct Suggestion {
    pub name: String,
    pub description: String,
}

pub struct Menu {
    pub items: Vec<Suggestion>,
    pub selected: usize,
    pub active: bool,
    pub start: usize,
    pub widest: usize,
    pub query: String,
    pub arguments: bool,
}

impl Menu {
    pub fn new(items: Vec<Suggestion>, start: usize, widest: usize, query: &str, arguments: bool) -> Self {
        Self { items, selected: 0, active: !arguments, start, widest, query: query.to_owned(), arguments }
    }

    pub fn current(&self) -> Option<&Suggestion> {
        self.items.get(self.selected).filter(|_| self.active)
    }

    pub fn up(&mut self) {
        if !self.active {
            self.active = true;
            self.selected = self.items.len().saturating_sub(1);
            return;
        }
        self.selected = self.selected.checked_sub(1).unwrap_or(self.items.len().saturating_sub(1));
    }

    pub fn down(&mut self) {
        if !self.active {
            self.active = true;
            self.selected = 0;
            return;
        }
        self.selected = if self.selected + 1 >= self.items.len() { 0 } else { self.selected + 1 };
    }

    pub fn pick(&mut self, index: usize) {
        self.selected = index.min(self.items.len().saturating_sub(1));
        self.active = true;
    }

    pub fn rows(&self, width: usize, height: usize, overlay: bool) -> Vec<(Line, Option<usize>)> {
        let visible = if overlay { OVERLAY_ROWS } else { (height / 2).saturating_sub(CLASSIC_MARGIN).max(1) };
        let first = centered(self.selected, self.items.len(), visible);
        let column = if self.arguments {
            self.widest + ARGUMENT_PAD
        } else {
            (self.widest + NAME_PAD).min((width as f64 * NAME_SHARE) as usize).max(1)
        };
        let mut rows = Vec::new();
        let mut chosen_end = 0;
        for (index, item) in self.items.iter().enumerate().skip(first).take(visible) {
            let chosen = self.active && index == self.selected;
            let lines = row(item, chosen, chosen || overlay, column, width, &self.query);
            rows.extend(lines.into_iter().map(|line| (line, Some(index))));
            if chosen {
                chosen_end = rows.len();
            }
        }
        if overlay {
            let skip = chosen_end.saturating_sub(OVERLAY_ROWS);
            return rows.into_iter().skip(skip).take(OVERLAY_ROWS).collect();
        }
        let above = first;
        let below = self.items.len().saturating_sub(first + visible);
        let marks: Vec<String> =
            [(above, "↑"), (below, "↓")].into_iter().filter(|(count, _)| *count > 0).map(|(count, arrow)| format!("{arrow} {count} more")).collect();
        if !marks.is_empty() {
            rows.push((Line::new(vec![Span::new(format!("{}{}", " ".repeat(LEAD), marks.join("  ")), SECONDARY)]), None));
        }
        rows
    }
}

fn marked(text: &str, query: &str, base: Style, chosen: bool) -> Vec<Span> {
    let hit = if chosen { SELECTED.bold() } else { Style::new().bold() };
    if query.is_empty() || !query.is_ascii() {
        return vec![Span::new(text, base)];
    }
    let lower = text.to_ascii_lowercase();
    let needle = query.to_ascii_lowercase();
    let mut spans = Vec::new();
    let mut from = 0;
    while let Some(found) = lower[from..].find(&needle).map(|offset| from + offset) {
        if found > from {
            spans.push(Span::new(&text[from..found], base));
        }
        spans.push(Span::new(&text[found..found + needle.len()], hit));
        from = found + needle.len();
    }
    if from < text.len() {
        spans.push(Span::new(&text[from..], base));
    }
    spans
}

fn row(item: &Suggestion, chosen: bool, wraps: bool, column: usize, width: usize, query: &str) -> Vec<Line> {
    let style = if chosen { SELECTED } else { SECONDARY };
    let name = if item.name.width() > column.saturating_sub(2) { truncate(&item.name, column.saturating_sub(2)) } else { item.name.clone() };
    let mut head = vec![Span::new(if chosen { "  ❯ " } else { "    " }, style)];
    head.extend(marked(&name, query, style, chosen));
    head.push(Span::new(" ".repeat(column.saturating_sub(name.width())), style));
    let description = item.description.split_whitespace().collect::<Vec<_>>().join(" ");
    let room = width.saturating_sub(column + LEAD).max(1);
    if !wraps {
        head.extend(marked(&truncate(&description, room), query, style, chosen));
        return vec![Line::new(head)];
    }
    let text = |line: &Line| line.spans.iter().map(|span| span.text.as_str()).collect::<String>().trim().to_owned();
    let pieces: Vec<String> = wrap(&[Span::plain(&description)], room, &[], &[]).iter().map(text).collect();
    let shown: Vec<String> = match pieces.len() {
        count if count > WRAPPED_ROWS => {
            let rest = pieces[WRAPPED_ROWS - 1..].join(" ");
            pieces[..WRAPPED_ROWS - 1].iter().cloned().chain([truncate(&rest, room)]).collect()
        }
        _ => pieces,
    };
    let hang = Span::plain(" ".repeat(column + LEAD));
    let mut starts = iter::once(head).chain(iter::repeat(vec![hang]));
    shown
        .into_iter()
        .map(|piece| {
            let mut spans = starts.next().unwrap_or_default();
            spans.extend(marked(&piece, query, style, chosen));
            Line::new(spans)
        })
        .collect()
}

pub fn window(selected: usize, total: usize, visible: usize) -> usize {
    selected.saturating_sub(visible.saturating_sub(1)).min(total.saturating_sub(visible))
}

fn centered(selected: usize, total: usize, visible: usize) -> usize {
    selected.saturating_sub(visible / 2).min(total.saturating_sub(visible))
}

pub fn more(lead: usize, arrow: &str, count: usize) -> Line {
    Line::new(vec![Span::new(format!("{}{arrow} {count} more", " ".repeat(lead)), SECONDARY)])
}
