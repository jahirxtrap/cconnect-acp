use std::path::{MAIN_SEPARATOR, Path};
use std::time::Duration;

use agent_client_protocol_schema::v1::{Diff, PlanEntry, PlanEntryStatus, ToolCall, ToolCallContent, ToolCallStatus, ToolKind};
use serde_json::Value;
use similar::{ChangeTag, TextDiff};

use super::markdown;
use super::style::{BOLD, ERROR, Role, SECONDARY, Style, WARNING};
use super::text::{Line, Span, plain, wrap};
use crate::acp::home_relative;
use crate::chat::{Entry, Item, content_text};
use crate::terminals::Terminals;

pub const INDENT: &str = "  ";
const BULLET: &str = "● ";
const ELBOW: &str = "  ⎿ \u{a0}";
const HANG: &str = "     ";
const OUTPUT_LINES: usize = 3;
const FILE_LINES: usize = 10;
const DIFF_CONTEXT: usize = 3;
pub const EXPAND: &str = "(ctrl+o to expand)";
const DESCRIPTION: &str = "description";

pub struct View<'a> {
    pub width: usize,
    pub cwd: &'a Path,
    pub agent: String,
    pub expanded: bool,
    pub collapsed: bool,
    pub settled: bool,
    pub terminals: Option<&'a Terminals>,
}

pub struct Block {
    pub lines: Vec<Line>,
    pub count: usize,
    pub stable: bool,
}

pub fn blocks(entries: &[Entry], view: &View) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut index = 0;
    while index < entries.len() {
        let start = index;
        let mut lines = Vec::new();
        if !matches!(entries[index].item, Item::Interrupted | Item::Info(_) | Item::Failure(_)) {
            lines.push(Line::blank());
        }
        match &entries[index].item {
            Item::Tool(call) if !view.expanded && groups(call, view) => {
                let mut calls = Vec::new();
                while let Some(Entry { item: Item::Tool(call), .. }) = entries.get(index)
                    && groups(call, view)
                {
                    calls.push(call.as_ref());
                    index += 1;
                }
                lines.extend(group(&calls, view));
            }
            _ => {
                lines.extend(item(&entries[index], view));
                index += 1;
            }
        }
        let settled = entries[start..index].iter().all(|entry| entry.sealed && !running(&entry.item));
        blocks.push(Block { lines, count: index - start, stable: settled && (index < entries.len() || view.settled) });
    }
    blocks
}

fn item(entry: &Entry, view: &View) -> Vec<Line> {
    let width = view.width;
    match &entry.item {
        Item::Notice(text) => wrap(&[Span::new(text, WARNING)], width, &[Span::new("⚠ ", WARNING)], &[Span::plain(INDENT)]),
        Item::User(text) => user(text, width),
        Item::Agent(text) => {
            markdown::render(text, width, &[Span::new(BULLET, Style::new().fg(Role::Bright))], &[Span::plain(INDENT)])
        }
        Item::Thought(text) => thought(text, view),
        Item::Tool(call) => tool(call, view),
        Item::Plan(entries) => plan(entries, width),
        Item::Interrupted => {
            vec![Line::new(vec![Span::new(format!("{ELBOW}Interrupted · What should {} do instead?", view.agent), SECONDARY)])]
        }
        Item::Info(text) => wrap(&[Span::new(plain(text), SECONDARY)], width, &elbow(), &[Span::plain(HANG)]),
        Item::Failure(text) => output(&plain(text), true, view),
        Item::Done { verb, elapsed, at } => {
            vec![Line::new(vec![Span::new(format!("✻ {verb} for {} · done {at}", duration(*elapsed)), SECONDARY)])]
        }
    }
}

pub fn user(text: &str, width: usize) -> Vec<Line> {
    let style = Style::new().fg(Role::Bright).bg(Role::UserBackground);
    let marker = Style::new().fg(Role::Secondary).bg(Role::UserBackground);
    wrap(&[Span::new(text.trim_end(), style)], width, &[Span::new("❯ ", marker)], &[Span::new(INDENT, style)])
        .into_iter()
        .map(|line| line.filled(Role::UserBackground))
        .collect()
}

fn thought(text: &str, view: &View) -> Vec<Line> {
    let style = SECONDARY.italic();
    if !view.expanded {
        return vec![Line::new(vec![Span::new("∴ Thinking…", style), Span::new(format!(" {EXPAND}"), SECONDARY)])];
    }
    let mut lines = vec![Line::new(vec![Span::new("∴ Thinking…", style)])];
    lines.extend(wrap(&[Span::new(plain(text).trim(), style)], view.width, &[Span::plain(INDENT)], &[Span::plain(INDENT)]));
    lines
}

fn running(item: &Item) -> bool {
    matches!(item, Item::Tool(call) if active(call))
}

fn active(call: &ToolCall) -> bool {
    matches!(call.status, ToolCallStatus::Pending | ToolCallStatus::InProgress)
}

fn groups(call: &ToolCall, view: &View) -> bool {
    view.collapsed || active(call) || (matches!(call.kind, ToolKind::Read | ToolKind::Search) && diffs(call).next().is_none())
}

fn diffs(call: &ToolCall) -> impl Iterator<Item = &Diff> {
    call.content.iter().filter_map(|content| match content {
        ToolCallContent::Diff(diff) => Some(diff),
        _ => None,
    })
}

fn elbow() -> Vec<Span> {
    vec![Span::new(ELBOW, SECONDARY)]
}

fn kind_label(kind: &ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "Read",
        ToolKind::Edit => "Update",
        ToolKind::Delete => "Delete",
        ToolKind::Move => "Move",
        ToolKind::Search => "Search",
        ToolKind::Execute => "Bash",
        ToolKind::Fetch => "Fetch",
        ToolKind::Think => "Think",
        _ => "",
    }
}

fn phrase(kind: &ToolKind) -> (&'static str, &'static str) {
    match kind {
        ToolKind::Read => ("read", "file"),
        ToolKind::Search => ("searched for", "pattern"),
        ToolKind::Execute => ("ran", "shell command"),
        ToolKind::Edit => ("edited", "file"),
        ToolKind::Delete => ("deleted", "file"),
        ToolKind::Move => ("moved", "file"),
        ToolKind::Fetch => ("fetched", "page"),
        _ => ("used", "tool"),
    }
}

fn relative(path: &Path, cwd: &Path) -> String {
    path.strip_prefix(cwd).map_or_else(|_| home_relative(path), |rest| rest.display().to_string())
}

fn relative_text(text: &str, cwd: &Path) -> String {
    text.replace(&format!("{}{MAIN_SEPARATOR}", cwd.display()), "")
}

fn heading(call: &ToolCall, cwd: &Path) -> (String, String) {
    let diff = diffs(call).next();
    let title = call.title.trim().trim_matches('`').trim();
    let label = call.name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| {
        match diff {
            Some(diff) if diff.old_text.is_none() => "Write",
            Some(_) => "Update",
            None => kind_label(&call.kind),
        }
        .to_owned()
    });
    if label.is_empty() {
        return (relative_text(title, cwd), String::new());
    }
    let args = match diff {
        Some(diff) => relative(&diff.path, cwd),
        None => match strip_word(title, &label) {
            "" => call.locations.first().map(|location| relative(&location.path, cwd)).unwrap_or_default(),
            rest => relative_text(rest, cwd),
        },
    };
    (label, args)
}

fn strip_word<'a>(text: &'a str, word: &str) -> &'a str {
    match text.get(..word.len()) {
        Some(head) if head.eq_ignore_ascii_case(word) && text[word.len()..].chars().next().is_none_or(char::is_whitespace) => {
            text[word.len()..].trim()
        }
        _ => text,
    }
}

pub struct Permission {
    pub title: &'static str,
    pub subtitle: Option<String>,
    pub body: Vec<Line>,
}

pub fn permission(call: &ToolCall, view: &View) -> Permission {
    let (name, args) = heading(call, view.cwd);
    let title = match call.kind {
        ToolKind::Execute => "Bash command",
        ToolKind::Edit => "Edit file",
        ToolKind::Delete => "Delete file",
        ToolKind::Move => "Move file",
        ToolKind::Read => "Read file",
        ToolKind::Search => "Search",
        ToolKind::Fetch => "Fetch",
        _ => "Tool use",
    };
    let mut body: Vec<Line> = diffs(call).flat_map(|diff| diff_lines(diff, view).into_iter().skip(1)).collect();
    let shown = if args.is_empty() { name } else { args };
    if body.is_empty() && !shown.is_empty() {
        body = wrap(&[Span::plain(&shown)], view.width, &[Span::plain(" ")], &[Span::plain(" ")]);
    }
    let described = call
        .raw_input
        .as_ref()
        .and_then(|input| input.get(DESCRIPTION))
        .and_then(Value::as_str)
        .map_or_else(|| relative_text(call.title.trim().trim_matches('`').trim(), view.cwd), str::to_owned);
    Permission { title, subtitle: (!described.is_empty() && described != shown).then_some(described), body }
}

fn tool(call: &ToolCall, view: &View) -> Vec<Line> {
    let (name, args) = heading(call, view.cwd);
    let color = match call.status {
        ToolCallStatus::Completed => Role::Success,
        ToolCallStatus::Failed => Role::Error,
        _ => Role::Secondary,
    };
    let mut spans = vec![Span::new(name, BOLD)];
    if !args.is_empty() {
        spans.push(Span::plain(format!("({args})")));
    }
    let mut lines = wrap(&spans, view.width, &[Span::new(BULLET, Style::new().fg(color))], &[Span::plain(INDENT)]);
    let heading_lines = lines.len();
    for diff in diffs(call) {
        lines.extend(diff_lines(diff, view));
    }
    let failed = call.status == ToolCallStatus::Failed;
    let text = output_text(call, view.terminals);
    if !text.trim().is_empty() && (failed || lines.len() == heading_lines) {
        lines.extend(output(&text, failed, view));
    } else if lines.len() == heading_lines && active(call) {
        lines.push(Line::new([elbow(), vec![Span::new("Running…", SECONDARY)]].concat()));
    }
    lines
}

fn output_text(call: &ToolCall, terminals: Option<&Terminals>) -> String {
    let pieces: Vec<String> = call
        .content
        .iter()
        .filter_map(|content| match content {
            ToolCallContent::Terminal(terminal) => terminals.and_then(|terminals| terminals.snapshot(&terminal.terminal_id.0)),
            ToolCallContent::Content(content) => content_text(&content.content),
            _ => None,
        })
        .collect();
    match (pieces.is_empty(), &call.raw_output) {
        (true, Some(Value::String(text))) => plain(text),
        _ => plain(&pieces.join("\n")),
    }
}

fn output(text: &str, failed: bool, view: &View) -> Vec<Line> {
    let style = if failed { ERROR } else { Style::new() };
    let all: Vec<&str> = text.trim_end().lines().collect();
    let shown = if view.expanded { all.len() } else { all.len().min(OUTPUT_LINES) };
    let mut lines = Vec::new();
    for (index, line) in all[..shown].iter().enumerate() {
        let first = if index == 0 { elbow() } else { vec![Span::plain(HANG)] };
        lines.extend(wrap(&[Span::new(*line, style)], view.width, &first, &[Span::plain(HANG)]));
    }
    if shown < all.len() {
        lines.push(Line::new(vec![Span::plain(HANG), Span::new(format!("… +{} lines {EXPAND}", all.len() - shown), SECONDARY)]));
    }
    lines
}

fn count(number: usize, noun: &str) -> [Span; 2] {
    [Span::new(number.to_string(), BOLD), Span::plain(format!(" {noun}{}", if number == 1 { "" } else { "s" }))]
}

fn numbered(number: usize, marker: &str, role: Option<Role>, text: &str, width: usize) -> Vec<Line> {
    let prefix = Span::new(format!("{number:>7} {marker}"), Style { fg: role.or(Some(Role::Secondary)), ..Style::new() });
    let hang = " ".repeat(prefix.width());
    wrap(&[Span::new(text, SECONDARY)], width, &[prefix], &[Span::plain(hang)])
}

fn diff_lines(diff: &Diff, view: &View) -> Vec<Line> {
    let path = relative(&diff.path, view.cwd);
    let Some(old) = diff.old_text.as_deref() else {
        let all: Vec<String> = diff.new_text.lines().map(plain).collect();
        let mut lines = vec![Line::new(
            [elbow(), vec![Span::plain("Wrote ")], count(all.len(), "line").into(), vec![Span::plain(" to "), Span::new(path, BOLD)]]
                .concat(),
        )];
        let shown = if view.expanded { all.len() } else { all.len().min(FILE_LINES) };
        for (index, line) in all[..shown].iter().enumerate() {
            lines.extend(numbered(index + 1, "", None, line, view.width));
        }
        if shown < all.len() {
            lines.push(Line::new(vec![Span::plain(HANG), Span::new(format!("… +{} lines {EXPAND}", all.len() - shown), SECONDARY)]));
        }
        return lines;
    };
    let changes = TextDiff::from_lines(old, &diff.new_text);
    let tally = |tag| changes.iter_all_changes().filter(|change| change.tag() == tag).count();
    let (added, removed) = (tally(ChangeTag::Insert), tally(ChangeTag::Delete));
    let mut summary = elbow();
    let parts = [("added", added), ("removed", removed)].into_iter().filter(|(_, number)| *number > 0);
    for (index, (verb, number)) in parts.enumerate() {
        let lead = if index == 0 { capitalize(verb) } else { format!(", {verb}") };
        summary.push(Span::plain(format!("{lead} ")));
        summary.extend(count(number, "line"));
    }
    let mut lines = vec![Line::new(summary)];
    for (index, group) in changes.grouped_ops(DIFF_CONTEXT).iter().enumerate() {
        if index > 0 {
            lines.push(Line::new(vec![Span::new(format!("{HANG}..."), SECONDARY)]));
        }
        for change in group.iter().flat_map(|operation| changes.iter_changes(operation)) {
            let (number, marker, role) = match change.tag() {
                ChangeTag::Delete => (change.old_index(), "-", Some(Role::Error)),
                ChangeTag::Insert => (change.new_index(), "+", Some(Role::Success)),
                ChangeTag::Equal => (change.new_index(), " ", None),
            };
            let text = plain(change.value().trim_end_matches(['\n', '\r']));
            lines.extend(numbered(number.unwrap_or_default() + 1, marker, role, &text, view.width));
        }
    }
    lines
}

fn plan(entries: &[PlanEntry], width: usize) -> Vec<Line> {
    let mut lines = vec![Line::new(vec![Span::new(BULLET, Style::new().fg(Role::Success)), Span::new("Update Todos", BOLD)])];
    for (index, entry) in entries.iter().enumerate() {
        let (mark, style) = match entry.status {
            PlanEntryStatus::Completed => ("☒ ", SECONDARY.strike()),
            PlanEntryStatus::InProgress => ("☐ ", BOLD),
            _ => ("☐ ", Style::new()),
        };
        let lead = if index == 0 { elbow() } else { vec![Span::plain(HANG)] };
        let first = [lead, vec![Span::new(mark, Style { strike: false, ..style })]].concat();
        lines.extend(wrap(&[Span::new(plain(&entry.content), style)], width, &first, &[Span::plain(format!("{HANG}  "))]));
    }
    lines
}

fn group(calls: &[&ToolCall], view: &View) -> Vec<Line> {
    if let Some(current) = calls.iter().rev().find(|call| active(call)) {
        let (name, args) = heading(current, view.cwd);
        let activity = match (&current.kind, args.is_empty()) {
            (ToolKind::Execute, false) => format!("$ {args}"),
            (_, true) => name,
            _ => format!("{name}({args})"),
        };
        let mut lines = vec![Line::new(vec![Span::plain(INDENT), Span::plain("Working…"), Span::new(format!(" {EXPAND}"), SECONDARY)])];
        lines.extend(wrap(&[Span::new(activity, SECONDARY)], view.width, &elbow(), &[Span::plain(HANG)]));
        return lines;
    }
    let mut tally: Vec<((&str, &str), usize)> = Vec::new();
    for call in calls {
        let key = phrase(&call.kind);
        match tally.iter_mut().find(|(existing, _)| *existing == key) {
            Some((_, number)) => *number += 1,
            None => tally.push((key, 1)),
        }
    }
    let mut spans = vec![Span::plain(INDENT)];
    for (index, ((verb, noun), number)) in tally.into_iter().enumerate() {
        let lead = if index == 0 { capitalize(verb) } else { format!(", {verb}") };
        spans.push(Span::new(format!("{lead} "), SECONDARY));
        let [amount, rest] = count(number, noun);
        spans.push(Span::new(amount.text, SECONDARY.bold()));
        spans.push(Span::new(rest.text, SECONDARY));
    }
    let failed = calls.iter().filter(|call| call.status == ToolCallStatus::Failed).count();
    if failed > 0 {
        spans.push(Span::new(" · ", SECONDARY));
        spans.push(Span::new(format!("{failed} failed"), ERROR));
    }
    spans.push(Span::new(format!(" {EXPAND}"), SECONDARY));
    wrap(&spans[1..], view.width, &spans[..1], &[Span::plain(INDENT)])
}

fn capitalize(text: &str) -> String {
    let mut characters = text.chars();
    characters.next().map_or_else(String::new, |first| first.to_uppercase().chain(characters).collect())
}

pub fn duration(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs().max(1);
    match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
        (0, 0, seconds) => format!("{seconds}s"),
        (0, minutes, seconds) => format!("{minutes}m {seconds}s"),
        (hours, minutes, _) => format!("{hours}h {minutes}m"),
    }
}
