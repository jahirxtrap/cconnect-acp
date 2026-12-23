use std::iter;
use std::path::Path;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::next_step::NextStep;
use super::style::{Role, Style};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: Style,
    pub link: Option<String>,
    pub step: Option<NextStep>,
}

impl Span {
    pub fn new(text: impl Into<String>, style: Style) -> Self {
        Self { text: text.into(), style, link: None, step: None }
    }

    pub fn offering(mut self, step: NextStep) -> Self {
        self.step = Some(step);
        self
    }

    pub fn linked(mut self, link: Option<String>) -> Self {
        self.link = link;
        self
    }

    pub fn plain(text: impl Into<String>) -> Self {
        Self::new(text, Style::new())
    }

    pub fn width(&self) -> usize {
        self.text.width()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Soft {
    pub start: usize,
    pub gap: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub spans: Vec<Span>,
    pub fill: Option<Role>,
    pub soft: Option<Soft>,
}

#[derive(Clone)]
struct Cell {
    character: Option<char>,
    style: Style,
    link: Option<String>,
}

impl Line {
    pub fn new(spans: Vec<Span>) -> Self {
        Self { spans, ..Self::default() }
    }

    pub fn blank() -> Self {
        Self::default()
    }

    pub fn filled(mut self, role: Role) -> Self {
        self.fill = Some(role);
        self
    }

    pub fn shaded(mut self, role: Role) -> Self {
        for span in &mut self.spans {
            span.style.bg = span.style.bg.or(Some(role));
        }
        self.filled(role)
    }

    pub fn brightened(mut self) -> Self {
        for span in self.spans.iter_mut().filter(|span| span.style.fg == Some(Role::Inactive)) {
            span.style.fg = None;
        }
        self
    }

    pub fn width(&self) -> usize {
        self.spans.iter().map(Span::width).sum()
    }

    fn cells(&self) -> Vec<Cell> {
        let mut cells = Vec::new();
        for span in &self.spans {
            for character in span.text.chars().filter(|character| !character.is_control()) {
                let size = character.width().unwrap_or(0);
                if size == 0 {
                    continue;
                }
                cells.push(Cell { character: Some(character), style: span.style, link: span.link.clone() });
                cells.extend(iter::repeat_n(Cell { character: None, style: span.style, link: span.link.clone() }, size - 1));
            }
        }
        cells
    }

    pub fn blank_at(&self, column: usize) -> bool {
        self.cells().get(column).is_none_or(|cell| cell.character == Some(' '))
    }

    pub fn step_at(&self, column: usize) -> Option<&NextStep> {
        let mut end = 0;
        let span = self.spans.iter().find(|span| {
            end += span.width();
            column < end
        });
        span?.step.as_ref()
    }

    pub fn text_between(&self, from: usize, to: usize) -> String {
        self.cells().iter().enumerate().filter(|(column, _)| (from..=to).contains(column)).filter_map(|(_, cell)| cell.character).collect()
    }

    pub fn word_at(&self, column: usize) -> Option<(usize, usize)> {
        let cells = self.cells();
        let mut column = column;
        while column > 0 && cells.get(column).is_some_and(|cell| cell.character.is_none()) {
            column -= 1;
        }
        let kind = class(cells.get(column)?.character?);
        let same = |index: usize| cells[index].character.is_none_or(|character| class(character) == kind);
        let mut low = column;
        while low > 0 && same(low - 1) {
            low -= 1;
        }
        let mut high = column;
        while high + 1 < cells.len() && same(high + 1) {
            high += 1;
        }
        Some((low, high))
    }

    pub fn highlighted(&self, from: usize, to: usize, width: usize, role: Role) -> Line {
        let mut cells = self.cells();
        let pad = Cell { character: Some(' '), style: self.fill.map(|fill| Style::new().bg(fill)).unwrap_or_default(), link: None };
        cells.resize(width.max(cells.len()).max(1), pad);
        let mut column = from.min(cells.len() - 1);
        while column > 0 && cells[column].character.is_none() {
            column -= 1;
        }
        for cell in cells.iter_mut().take(to.saturating_add(1).min(width)).skip(column) {
            cell.style.bg = Some(role);
        }
        Line { spans: merge(&cells), fill: None, soft: self.soft }
    }

    pub fn overlaid(&self, column: usize, spans: &[Span], width: usize) -> Line {
        let mut cells = self.cells();
        let pad = Cell { character: Some(' '), style: self.fill.map(|fill| Style::new().bg(fill)).unwrap_or_default(), link: None };
        let top = Line::new(spans.to_vec()).cells();
        cells.resize(width.max(column + top.len()), pad);
        if column > 0 && cells[column].character.is_none() {
            cells[column - 1].character = Some(' ');
        }
        cells.splice(column..column + top.len(), top);
        if let Some(cell) = cells.get_mut(column + spans.iter().map(Span::width).sum::<usize>()).filter(|cell| cell.character.is_none()) {
            cell.character = Some(' ');
        }
        Line { spans: merge(&cells), fill: None, soft: self.soft }
    }
}

fn class(character: char) -> u8 {
    match character {
        ' ' => 0,
        character if character.is_alphanumeric() || "_/.-+~\\".contains(character) => 1,
        _ => 2,
    }
}

fn merge(cells: &[Cell]) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for cell in cells {
        let Some(character) = cell.character else { continue };
        match spans.last_mut() {
            Some(last) if last.style == cell.style && last.link == cell.link => last.text.push(character),
            _ => spans.push(Span::new(character.to_string(), cell.style).linked(cell.link.clone())),
        }
    }
    spans
}

pub fn wrap(content: &[Span], width: usize, first: &[Span], rest: &[Span]) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut line = Line::new(first.to_vec());
    let mut used = line.width();
    let mut wrapped = false;
    let indent = rest.iter().map(Span::width).sum::<usize>();
    let fresh = |lines: &mut Vec<Line>, line: &mut Line, used: &mut usize, soft: Option<Soft>| {
        lines.push(std::mem::replace(line, Line { soft, ..Line::new(rest.to_vec()) }));
        *used = indent;
    };
    for span in content {
        for (index, part) in span.text.split('\n').enumerate() {
            if index > 0 {
                fresh(&mut lines, &mut line, &mut used, None);
                wrapped = false;
            }
            for word in words(part) {
                let size = word.width();
                let blank = word.trim().is_empty();
                if used + size > width && used > indent {
                    fresh(&mut lines, &mut line, &mut used, Some(Soft { start: indent, gap: blank }));
                    wrapped = true;
                }
                if wrapped && blank {
                    continue;
                }
                wrapped = false;
                if indent + size > width {
                    for character in word.chars() {
                        let size = character.width().unwrap_or(0);
                        if used + size > width && used > indent {
                            fresh(&mut lines, &mut line, &mut used, Some(Soft { start: indent, gap: false }));
                        }
                        append(&mut line, character.to_string(), span);
                        used += size;
                    }
                    continue;
                }
                append(&mut line, word.to_owned(), span);
                used += size;
            }
        }
    }
    lines.push(line);
    lines
}

fn append(line: &mut Line, text: String, from: &Span) {
    match line.spans.last_mut() {
        Some(last) if last.style == from.style && last.link == from.link => last.text.push_str(&text),
        _ => line.spans.push(Span::new(text, from.style).linked(from.link.clone())),
    }
}

pub fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let rooted = if text.starts_with('/') { text } else { format!("/{text}") };
    let encoded: String = rooted
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => (byte as char).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect();
    format!("file://{encoded}")
}

pub fn web_links(text: &str, style: Style) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut rest = text;
    while let Some(start) = ["https://", "http://"].iter().filter_map(|scheme| rest.find(scheme)).min() {
        let tail = &rest[start..];
        let length = tail.find(|character: char| character.is_whitespace() || "<>\"'`".contains(character)).unwrap_or(tail.len());
        let url = tail[..length].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']);
        if start > 0 {
            spans.push(Span::new(&rest[..start], style));
        }
        spans.push(Span::new(url, style).linked(Some(url.to_owned())));
        rest = &rest[start + url.len()..];
    }
    if !rest.is_empty() {
        spans.push(Span::new(rest, style));
    }
    spans
}

fn words(text: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut start = 0;
    let mut spacing = None;
    for (index, character) in text.char_indices() {
        let space = character == ' ';
        if spacing.is_some_and(|previous| previous != space) {
            words.push(&text[start..index]);
            start = index;
        }
        spacing = Some(space);
    }
    if start < text.len() {
        words.push(&text[start..]);
    }
    words
}

pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\u{1b}' => match characters.next() {
                Some('[') => {
                    while characters.next().is_some_and(|next| !('@'..='~').contains(&next)) {}
                }
                Some(']') => {
                    while let Some(next) = characters.next() {
                        if next == '\u{7}' || (next == '\u{1b}' && characters.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\t' => out.push_str("    "),
            '\n' => out.push('\n'),
            '\r' => {}
            character if character.is_control() => {}
            character => out.push(character),
        }
    }
    out
}

pub fn truncate(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for character in text.chars() {
        let size = character.width().unwrap_or(0);
        if used + size + 1 > width {
            break;
        }
        out.push(character);
        used += size;
    }
    out.push('…');
    out
}

pub fn truncate_start(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut kept = Vec::new();
    let mut used = 0;
    for character in text.chars().rev() {
        let size = character.width().unwrap_or(0);
        if used + size + 1 > width {
            break;
        }
        kept.push(character);
        used += size;
    }
    iter::once('…').chain(kept.into_iter().rev()).collect()
}
