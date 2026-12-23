use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use unicode_width::UnicodeWidthStr;

use super::highlight::highlight;
use super::next_step::{self, NextStep};
use super::style::{Role, Style};
use super::text::{Line, Span, web_links, wrap};

const QUOTE: &str = "▎ ";
const RULE_WIDTH: usize = 40;

pub fn render(source: &str, width: usize, first: &[Span], rest: &[Span]) -> Vec<Line> {
    reply(source, width, first, rest, false)
}

pub fn reply(source: &str, width: usize, first: &[Span], rest: &[Span], buttons: bool) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut leading = first.to_vec();
    let indent = rest.iter().map(Span::width).sum::<usize>();
    let mut state = State { buttons, ..State::default() };
    for event in Parser::new_ext(source, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH) {
        let Some((block, gap)) = state.feed(event) else { continue };
        if gap && !out.is_empty() {
            out.push(Line::new(rest.to_vec()));
        }
        for line in block.lines(width.saturating_sub(indent).max(1)) {
            let mut spans = std::mem::replace(&mut leading, rest.to_vec());
            spans.extend(line.spans);
            out.push(Line::new(spans));
        }
    }
    if out.is_empty() {
        out.push(Line::new(first.to_vec()));
    }
    out
}

type Rows = Vec<Vec<Vec<Span>>>;

enum Block {
    Text { spans: Vec<Span>, first: String, rest: String },
    Code(Vec<String>, Option<String>),
    Table(Rows, Vec<Alignment>),
    Steps(Vec<NextStep>),
}

impl Block {
    fn lines(self, width: usize) -> Vec<Line> {
        match self {
            Block::Text { spans, first, rest } => wrap(&spans, width, &[Span::plain(first)], &[Span::plain(rest)]),
            Block::Code(lines, language) => {
                lines.iter().flat_map(|line| wrap(&highlight(line, language.as_deref()), width, &[], &[])).collect()
            }
            Block::Table(rows, alignments) => table(&rows, &alignments),
            Block::Steps(steps) => next_step::buttons(&steps, width),
        }
    }
}

#[derive(Default)]
struct State {
    spans: Vec<Span>,
    styles: Vec<Style>,
    links: Vec<String>,
    lists: Vec<Option<u64>>,
    item: Option<String>,
    items_seen: usize,
    quote: usize,
    code: Option<String>,
    language: Option<String>,
    table: Option<(Rows, Vec<Alignment>)>,
    buttons: bool,
}

impl State {
    fn style(&self) -> Style {
        self.styles.last().copied().unwrap_or_default()
    }

    fn push_style(&mut self, change: impl Fn(Style) -> Style) {
        let style = change(self.style());
        self.styles.push(style);
    }

    fn text_block(&mut self) -> Option<(Block, bool)> {
        if self.spans.is_empty() {
            return None;
        }
        let quote = QUOTE.repeat(self.quote);
        let indent = "  ".repeat(self.lists.len().saturating_sub(1));
        let in_list = self.item.is_some();
        let (first, rest) = match self.item.take() {
            Some(marker) => (format!("{quote}{indent}{marker}"), format!("{quote}{indent}{}", " ".repeat(marker.width()))),
            None => (format!("{quote}{indent}"), format!("{quote}{indent}")),
        };
        let mut spans = std::mem::take(&mut self.spans);
        if self.quote > 0 {
            for span in &mut spans {
                span.style = span.style.italic();
            }
        }
        let gap = !in_list || self.items_seen == 1;
        let buttons = self.buttons && self.lists.is_empty() && self.quote == 0;
        if let Some(steps) = buttons.then(|| next_step::offered(&spans)).flatten() {
            return Some((Block::Steps(steps), gap));
        }
        Some((Block::Text { spans, first, rest }, gap))
    }

    fn feed(&mut self, event: Event) -> Option<(Block, bool)> {
        match event {
            Event::Start(Tag::Heading { level, .. }) => self.push_style(|style| match level {
                HeadingLevel::H1 => style.bold().italic().underline(),
                _ => style.bold(),
            }),
            Event::End(TagEnd::Heading(_)) => {
                self.styles.pop();
                return self.text_block();
            }
            Event::End(TagEnd::Paragraph) => return self.text_block(),
            Event::Start(Tag::Strong) => self.push_style(Style::bold),
            Event::Start(Tag::Emphasis) => self.push_style(Style::italic),
            Event::Start(Tag::Strikethrough) => self.push_style(Style::strike),
            Event::Start(Tag::Link { dest_url, .. }) => self.links.push(dest_url.to_string()),
            Event::End(TagEnd::Link) => {
                self.links.pop();
            }
            Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough) => {
                self.styles.pop();
            }
            Event::Start(Tag::BlockQuote(_)) => self.quote += 1,
            Event::End(TagEnd::BlockQuote(_)) => self.quote = self.quote.saturating_sub(1),
            Event::Start(Tag::List(start)) => {
                let flushed = self.text_block();
                if self.lists.is_empty() {
                    self.items_seen = 0;
                }
                self.lists.push(start);
                return flushed;
            }
            Event::End(TagEnd::List(_)) => {
                self.lists.pop();
            }
            Event::Start(Tag::Item) => {
                let flushed = self.text_block();
                self.items_seen += 1;
                self.item = Some(match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{}. ", *number - 1)
                    }
                    _ => "- ".to_owned(),
                });
                return flushed;
            }
            Event::End(TagEnd::Item) => return self.text_block(),
            Event::Start(Tag::CodeBlock(kind)) => {
                self.code = Some(String::new());
                self.language = match kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().map(str::to_owned),
                    CodeBlockKind::Indented => None,
                };
            }
            Event::End(TagEnd::CodeBlock) => {
                let code = self.code.take().unwrap_or_default();
                let lines = code.trim_end_matches('\n').split('\n').map(str::to_owned).collect();
                return Some((Block::Code(lines, self.language.take()), true));
            }
            Event::Start(Tag::Table(alignments)) => self.table = Some((Vec::new(), alignments)),
            Event::End(TagEnd::Table) => return self.table.take().map(|(rows, alignments)| (Block::Table(rows, alignments), true)),
            Event::Start(Tag::TableHead | Tag::TableRow) => {
                if let Some((rows, _)) = self.table.as_mut() {
                    rows.push(Vec::new());
                }
            }
            Event::Start(Tag::TableCell) => {
                if let Some(row) = self.table.as_mut().and_then(|(rows, _)| rows.last_mut()) {
                    row.push(Vec::new());
                }
            }
            Event::Text(text) => match self.code.as_mut() {
                Some(code) => code.push_str(&text),
                None if self.links.is_empty() => {
                    for span in web_links(&text, self.style()) {
                        self.push(span);
                    }
                }
                None => self.push(Span::new(text.to_string(), self.style())),
            },
            Event::Code(text) => self.push(Span::new(text.to_string(), Style { fg: Some(Role::Permission), ..self.style() })),
            Event::SoftBreak => self.push(Span::new(" ", self.style())),
            Event::HardBreak => self.push(Span::new("\n", self.style())),
            Event::Rule => return Some((Block::Code(vec!["─".repeat(RULE_WIDTH)], None), true)),
            _ => {}
        }
        None
    }

    fn push(&mut self, span: Span) {
        let span = if span.link.is_none() { span.linked(self.links.last().cloned()) } else { span };
        match self.table.as_mut().and_then(|(rows, _)| rows.last_mut()).and_then(|row| row.last_mut()) {
            Some(cell) => cell.push(span),
            None => self.spans.push(span),
        }
    }
}

fn table(rows: &[Vec<Vec<Span>>], alignments: &[Alignment]) -> Vec<Line> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let cell_width = |cell: &Vec<Span>| cell.iter().map(Span::width).sum::<usize>();
    let widths: Vec<usize> =
        (0..columns).map(|column| rows.iter().filter_map(|row| row.get(column)).map(cell_width).max().unwrap_or(0)).collect();
    let rule = |left: &str, middle: &str, right: &str| {
        let body: Vec<String> = widths.iter().map(|width| "─".repeat(width + 2)).collect();
        Line::new(vec![Span::plain(format!("{left}{}{right}", body.join(middle)))])
    };
    let mut lines = vec![rule("┌", "┬", "┐")];
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            lines.push(rule("├", "┼", "┤"));
        }
        let mut spans = vec![Span::plain("│")];
        for (column, width) in widths.iter().enumerate() {
            let cell = row.get(column).cloned().unwrap_or_default();
            let gap = width - cell_width(&cell);
            let (before, after) = match alignments.get(column) {
                Some(Alignment::Right) => (gap, 0),
                Some(Alignment::Center) => (gap / 2, gap - gap / 2),
                _ => (0, gap),
            };
            spans.push(Span::plain(format!(" {}", " ".repeat(before))));
            spans.extend(cell);
            spans.push(Span::plain(format!("{} │", " ".repeat(after))));
        }
        lines.push(Line::new(spans));
    }
    lines.push(rule("└", "┴", "┘"));
    lines
}
