use std::iter;

use unicode_width::UnicodeWidthStr;

use super::style::{Role, SECONDARY, Style};
use super::text::{Line, Span, truncate, truncate_start, wrap};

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
    pub hover: Option<usize>,
    pub start: usize,
    pub widest: usize,
    pub query: String,
    pub arguments: bool,
}

impl Menu {
    pub fn new(items: Vec<Suggestion>, start: usize, widest: usize, query: &str, arguments: bool, active: bool) -> Self {
        Self { items, selected: 0, active, hover: None, start, widest, query: query.to_owned(), arguments }
    }

    fn chosen(&self) -> Option<usize> {
        self.hover.or(self.active.then_some(self.selected)).filter(|index| *index < self.items.len())
    }

    pub fn current(&self) -> Option<&Suggestion> {
        self.chosen().and_then(|index| self.items.get(index))
    }

    pub fn up(&mut self) {
        let last = self.items.len().saturating_sub(1);
        self.pick(match self.chosen() {
            Some(index) if index > 0 => index - 1,
            _ => last,
        });
    }

    pub fn down(&mut self) {
        self.pick(match self.chosen() {
            Some(index) if index + 1 < self.items.len() => index + 1,
            _ => 0,
        });
    }

    pub fn pick(&mut self, index: usize) {
        self.selected = index.min(self.items.len().saturating_sub(1));
        self.active = true;
        self.hover = None;
    }

    pub fn rows(&self, width: usize, height: usize, overlay: bool) -> Vec<(Line, Option<usize>)> {
        let column = if self.arguments {
            self.widest + ARGUMENT_PAD
        } else {
            (self.widest + NAME_PAD).min((width as f64 * NAME_SHARE) as usize).max(1)
        };
        let chosen = self.chosen();
        let build = |index: usize, wraps: bool| row(&self.items[index], chosen == Some(index), wraps, column, width, &self.query);
        if overlay {
            return self.overlay(chosen, |index| build(index, true));
        }
        let visible = (height / 2).saturating_sub(CLASSIC_MARGIN).max(1);
        let first = centered(chosen.unwrap_or(0), self.items.len(), visible);
        let mut rows: Vec<(Line, Option<usize>)> = (first..(first + visible).min(self.items.len()))
            .flat_map(|index| build(index, chosen == Some(index)).into_iter().map(move |line| (line, Some(index))))
            .collect();
        let below = self.items.len().saturating_sub(first + visible);
        let marks: Vec<String> =
            [(first, "↑"), (below, "↓")].into_iter().filter(|(count, _)| *count > 0).map(|(count, arrow)| format!("{arrow} {count} more")).collect();
        if !marks.is_empty() {
            rows.push((Line::new(vec![Span::new(format!("{}{}", " ".repeat(LEAD), marks.join("  ")), SECONDARY)]), None));
        }
        rows
    }

    fn overlay(&self, chosen: Option<usize>, build: impl Fn(usize) -> Vec<Line>) -> Vec<(Line, Option<usize>)> {
        let focus = chosen.unwrap_or(0);
        let mut first = centered(focus, self.items.len(), OVERLAY_ROWS);
        loop {
            let mut shown = Vec::new();
            let mut last = None;
            for index in first..self.items.len() {
                let lines = build(index);
                if shown.len() + lines.len() > OVERLAY_ROWS {
                    break;
                }
                shown.extend(lines.into_iter().map(|line| (line, Some(index))));
                last = Some(index);
            }
            if first >= focus || last.is_some_and(|last| last >= focus) || first + 1 >= self.items.len() {
                return shown;
            }
            first += 1;
        }
    }
}

fn first_hit(text: &str, query: &str) -> Option<(usize, usize)> {
    if query.is_empty() || !query.is_ascii() {
        return None;
    }
    text.to_ascii_lowercase().find(&query.to_ascii_lowercase()).map(|found| (found, found + query.len()))
}

fn highlighted(text: &str, hit: Option<(usize, usize)>, base: Style, strong: Style) -> Vec<Span> {
    match hit.filter(|(from, to)| from < to && *to <= text.len() && text.is_char_boundary(*from) && text.is_char_boundary(*to)) {
        Some((from, to)) => [(&text[..from], base), (&text[from..to], strong), (&text[to..], base)]
            .into_iter()
            .filter(|(piece, _)| !piece.is_empty())
            .map(|(piece, style)| Span::new(piece, style))
            .collect(),
        None => vec![Span::new(text, base)],
    }
}

fn row(item: &Suggestion, chosen: bool, wraps: bool, column: usize, width: usize, query: &str) -> Vec<Line> {
    let style = if chosen { SELECTED } else { SECONDARY };
    let strong = if chosen { SELECTED.bold() } else { Style::new().bold() };
    let name = truncate_start(&item.name, column.saturating_sub(2));
    let mut head = vec![Span::new(if chosen { "  ❯ " } else { "    " }, style)];
    head.extend(highlighted(&name, first_hit(&name, query), style, strong));
    head.push(Span::new(" ".repeat(column.saturating_sub(name.width())), style));
    let description = item.description.split_whitespace().collect::<Vec<_>>().join(" ");
    let hit = first_hit(&description, query);
    let room = width.saturating_sub(column + LEAD).max(1);
    let pieces: Vec<String> = if wraps {
        let text = |line: &Line| line.spans.iter().map(|span| span.text.as_str()).collect::<String>().trim().to_owned();
        let pieces: Vec<String> = wrap(&[Span::plain(&description)], room, &[], &[]).iter().map(text).collect();
        match pieces.len() {
            count if count > WRAPPED_ROWS => {
                let rest = pieces[WRAPPED_ROWS - 1..].join(" ");
                pieces[..WRAPPED_ROWS - 1].iter().cloned().chain([truncate(&rest, room)]).collect()
            }
            _ => pieces,
        }
    } else {
        vec![truncate(&description, room)]
    };
    let hang = Span::plain(" ".repeat(column + LEAD));
    let mut starts = iter::once(head).chain(iter::repeat(vec![hang]));
    let mut from = 0;
    pieces
        .into_iter()
        .map(|piece| {
            let core = piece.strip_suffix('…').unwrap_or(&piece);
            let at = description.get(from..).and_then(|rest| rest.find(core)).map_or(from, |offset| from + offset);
            from = at + core.len();
            let local = hit.and_then(|(low, high)| {
                let (low, high) = (low.max(at), high.min(at + core.len()));
                (low < high).then(|| (low - at, high - at))
            });
            let mut spans = starts.next().unwrap_or_default();
            spans.extend(highlighted(&piece, local, style, strong));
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
