use std::path::Path;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::style::{Role, Style};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: Style,
    pub link: Option<String>,
}

impl Span {
    pub fn new(text: impl Into<String>, style: Style) -> Self {
        Self { text: text.into(), style, link: None }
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub spans: Vec<Span>,
    pub fill: Option<Role>,
}

impl Line {
    pub fn new(spans: Vec<Span>) -> Self {
        Self { spans, fill: None }
    }

    pub fn blank() -> Self {
        Self::default()
    }

    pub fn filled(mut self, role: Role) -> Self {
        self.fill = Some(role);
        self
    }

    pub fn width(&self) -> usize {
        self.spans.iter().map(Span::width).sum()
    }
}

pub fn wrap(content: &[Span], width: usize, first: &[Span], rest: &[Span]) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut line = Line::new(first.to_vec());
    let mut used = line.width();
    let mut wrapped = false;
    let indent = rest.iter().map(Span::width).sum::<usize>();
    let fresh = |lines: &mut Vec<Line>, line: &mut Line, used: &mut usize| {
        lines.push(std::mem::replace(line, Line::new(rest.to_vec())));
        *used = indent;
    };
    for span in content {
        for (index, part) in span.text.split('\n').enumerate() {
            if index > 0 {
                fresh(&mut lines, &mut line, &mut used);
                wrapped = false;
            }
            for word in words(part) {
                let size = word.width();
                let blank = word.trim().is_empty();
                if used + size > width && used > indent {
                    fresh(&mut lines, &mut line, &mut used);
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
                            fresh(&mut lines, &mut line, &mut used);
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

pub fn web_links(text: &str, style: Style, link_style: Style) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut rest = text;
    while let Some(start) = ["https://", "http://"].iter().filter_map(|scheme| rest.find(scheme)).min() {
        let tail = &rest[start..];
        let length = tail.find(|character: char| character.is_whitespace() || "<>\"'`".contains(character)).unwrap_or(tail.len());
        let url = tail[..length].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']);
        if start > 0 {
            spans.push(Span::new(&rest[..start], style));
        }
        spans.push(Span::new(url, link_style).linked(Some(url.to_owned())));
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
