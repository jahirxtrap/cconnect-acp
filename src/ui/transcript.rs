use std::collections::HashSet;
use std::mem;
use std::path::{MAIN_SEPARATOR, Path};
use std::time::Duration;

use agent_client_protocol_schema::v1::{Diff, PlanEntry, PlanEntryStatus, ToolCall, ToolCallContent, ToolCallStatus, ToolKind};
use serde_json::Value;
use similar::{ChangeTag, TextDiff};

use super::markdown;
use super::style::{BOLD, ERROR, Role, SECONDARY, Style, WARNING};
use super::text::{Line, Span, file_url, plain, truncate, wrap};
use crate::acp::home_relative;
use crate::chat::{Entry, Item, Thought, content_text};
use crate::terminals::Terminals;

pub const INDENT: &str = "  ";
const BULLET: &str = "● ";
const ELBOW: &str = "  ⎿ \u{a0}";
const HANG: &str = "     ";
const OUTPUT_LINES: usize = 3;
const FILE_LINES: usize = 10;
const DIFF_CONTEXT: usize = 3;
const DIFF_MARGIN: usize = 7;
pub const EXPAND: &str = "(ctrl+o to expand)";
const THOUGHT: &str = "Thought";
const THOUGHT_MARK: &str = "∴ ";
const DESCRIPTION: &str = "description";

#[derive(Clone)]
pub struct View<'a> {
    pub width: usize,
    pub cwd: &'a Path,
    pub agent: String,
    pub expanded: bool,
    pub collapsed: bool,
    pub settled: bool,
    pub terminals: Option<&'a Terminals>,
    pub opened: &'a HashSet<usize>,
    pub base: usize,
    pub thinking: bool,
}

pub struct Block {
    pub lines: Vec<Line>,
    pub count: usize,
    pub stable: bool,
    pub start: usize,
    pub folds: bool,
}

pub fn blocks(entries: &[Entry], view: &View) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut index = 0;
    let opened = |index: usize| view.opened.contains(&(view.base + index));
    let hidden = |index: usize| match &entries[index] {
        Entry { item: Item::Thought(_), sealed, .. } => !view.thinking || !*sealed,
        _ => false,
    };
    while index < entries.len() {
        let start = index;
        let mut lines = Vec::new();
        if hidden(index) {
            index += 1;
        } else {
            if !matches!(entries[index].item, Item::Interrupted | Item::Info(_) | Item::Failure(_)) {
                lines.push(Line::blank());
            }
            index = render(entries, index, view, &mut lines, &opened, &hidden);
        }
        let settled = entries[start..index].iter().all(|entry| entry.sealed && !running(&entry.item));
        let folds = matches!(entries[start].item, Item::Tool(_));
        blocks.push(Block {
            lines,
            count: index - start,
            stable: settled && (index < entries.len() || view.settled),
            start: view.base + start,
            folds,
        });
    }
    blocks
}

fn render(
    entries: &[Entry],
    mut index: usize,
    view: &View,
    lines: &mut Vec<Line>,
    opened: &impl Fn(usize) -> bool,
    hidden: &impl Fn(usize) -> bool,
) -> usize {
    match &entries[index].item {
        Item::Tool(call) if !view.expanded && !opened(index) && groups(call, view) => {
            let mut calls = Vec::new();
            while let Some(entry) = entries.get(index) {
                match &entry.item {
                    Item::Tool(call) if !opened(index) && groups(call, view) => calls.push(call.as_ref()),
                    Item::Thought(_) if hidden(index) => {}
                    _ => break,
                }
                index += 1;
            }
            lines.extend(group(&calls, view));
        }
        _ if opened(index) => {
            lines.extend(item(&entries[index], &View { expanded: true, ..view.clone() }));
            index += 1;
            if !opened(index) {
                lines.push(Line::blank());
            }
            *lines = mem::take(lines).into_iter().map(|line| line.shaded(Role::UserMessageBackgroundHover)).collect();
        }
        _ => {
            lines.extend(item(&entries[index], view));
            index += 1;
        }
    }
    index
}

fn item(entry: &Entry, view: &View) -> Vec<Line> {
    let width = view.width;
    match &entry.item {
        Item::Notice(text) => wrap(&[Span::new(text, WARNING)], width, &[Span::new("⚠ ", WARNING)], &[Span::plain(INDENT)]),
        Item::User(text) => user(text, width),
        Item::Agent(text) => {
            markdown::render(text, width, &[Span::new(BULLET, Style::new().fg(Role::Text))], &[Span::plain(INDENT)])
        }
        Item::Thought(entry) => thought(entry, view),
        Item::Tool(call) => tool(call, view),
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
    let style = Style::new().fg(Role::Text).bg(Role::UserMessageBackground);
    let marker = Style::new().fg(Role::Inactive).bg(Role::UserMessageBackground);
    wrap(&[Span::new(text.trim_end(), style)], width, &[Span::new("❯ ", marker)], &[Span::new(INDENT, style)])
        .into_iter()
        .map(|line| line.filled(Role::UserMessageBackground))
        .collect()
}

fn thought(thought: &Thought, view: &View) -> Vec<Line> {
    if view.expanded {
        return markdown::render(thought.text.trim(), view.width, &[Span::new(THOUGHT_MARK, SECONDARY)], &[Span::plain(INDENT)]);
    }
    let mut spans = vec![Span::plain(INDENT), Span::new(THOUGHT, SECONDARY)];
    if let Some(took) = thought.took {
        spans.push(Span::new(" for ", SECONDARY));
        spans.push(Span::new(duration(took), SECONDARY.bold()));
    }
    spans.push(Span::new(hint(view), SECONDARY));
    vec![Line::new(spans)]
}

fn running(item: &Item) -> bool {
    matches!(item, Item::Tool(call) if active(call))
}

fn active(call: &ToolCall) -> bool {
    matches!(call.status, ToolCallStatus::Pending | ToolCallStatus::InProgress)
}

fn groups(call: &ToolCall, view: &View) -> bool {
    diffs(call).next().is_none()
        && (active(call)
            || match call.kind {
                ToolKind::Read | ToolKind::Search => true,
                ToolKind::Edit | ToolKind::Delete | ToolKind::Move => false,
                _ => view.collapsed,
            })
}

fn diffs(call: &ToolCall) -> impl Iterator<Item = &Diff> {
    call.content.iter().filter_map(|content| match content {
        ToolCallContent::Diff(diff) => Some(diff),
        _ => None,
    })
}

fn hint(view: &View) -> String {
    if view.collapsed { String::new() } else { format!(" {EXPAND}") }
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
        ToolKind::Fetch => ("fetched", "page"),
        _ => ("called", "tool"),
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
        _ => Role::Inactive,
    };
    let mut spans = vec![Span::new(name, BOLD)];
    if !args.is_empty() {
        let target = diffs(call).next().map(|diff| diff.path.as_path()).or_else(|| call.locations.first().map(|location| location.path.as_path()));
        let link = target.filter(|path| relative(path, view.cwd) == args).map(|path| file_url(&view.cwd.join(path)));
        spans.extend([Span::plain("("), Span::plain(args).linked(link), Span::plain(")")]);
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
        lines.push(Line::new(vec![Span::plain(HANG), Span::new(format!("… +{} lines{}", all.len() - shown, hint(view)), SECONDARY)]));
    }
    lines
}

fn count(number: usize, noun: &str) -> [Span; 2] {
    [Span::new(number.to_string(), BOLD), Span::plain(format!(" {noun}{}", if number == 1 { "" } else { "s" }))]
}

#[derive(Clone, Copy)]
enum Mark {
    Written,
    Same,
    Added,
    Removed,
}

fn numbered(number: usize, digits: usize, mark: Mark, text: &str, width: usize) -> Vec<Line> {
    let (marker, gutter, body) = match mark {
        Mark::Written => ("", Style::new().fg(Role::DiffContext), Style::new().fg(Role::DiffContext)),
        Mark::Same => (" ", Style::new().fg(Role::DiffContext), Style::new().fg(Role::DiffContext)),
        Mark::Added => ("+", Style::new().fg(Role::DiffAddedMarker).bg(Role::DiffAddedLine), Style::new().fg(Role::DiffText).bg(Role::DiffAddedLine)),
        Mark::Removed => ("-", Style::new().fg(Role::DiffRemovedMarker).bg(Role::DiffRemovedLine), Style::new().fg(Role::DiffText).bg(Role::DiffRemovedLine)),
    };
    let prefix = Span::new(format!(" {number:>digits$} {marker}"), gutter);
    let hang = Span::new(" ".repeat(prefix.width()), body);
    let end = width.saturating_sub(DIFF_MARGIN);
    let mut lines = wrap(&[Span::new(text, body)], end, &[Span::plain(HANG), prefix], &[Span::plain(HANG), hang]);
    if body.bg.is_some() {
        for line in &mut lines {
            let used = line.width();
            line.spans.push(Span::new(" ".repeat(end.saturating_sub(used)), body));
        }
    }
    lines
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
        let digits = shown.to_string().len();
        for (index, line) in all[..shown].iter().enumerate() {
            lines.extend(numbered(index + 1, digits, Mark::Written, line, view.width));
        }
        if shown < all.len() {
            lines.push(Line::new(vec![Span::plain(HANG), Span::new(format!("… +{} lines{}", all.len() - shown, hint(view)), SECONDARY)]));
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
    let groups = changes.grouped_ops(DIFF_CONTEXT);
    let digits = groups
        .iter()
        .flat_map(|group| group.iter().flat_map(|operation| changes.iter_changes(operation)))
        .filter_map(|change| change.new_index().or(change.old_index()))
        .max()
        .map_or(1, |index| (index + 1).to_string().len());
    for (index, group) in groups.iter().enumerate() {
        if index > 0 {
            lines.push(Line::new(vec![Span::new(format!("{HANG}..."), SECONDARY)]));
        }
        for change in group.iter().flat_map(|operation| changes.iter_changes(operation)) {
            let (number, mark) = match change.tag() {
                ChangeTag::Delete => (change.old_index(), Mark::Removed),
                ChangeTag::Insert => (change.new_index(), Mark::Added),
                ChangeTag::Equal => (change.new_index(), Mark::Same),
            };
            let text = plain(change.value().trim_end_matches(['\n', '\r']));
            lines.extend(numbered(number.unwrap_or_default() + 1, digits, mark, &text, view.width));
        }
    }
    lines
}

pub fn tasks(entries: &[PlanEntry], width: usize, height: usize) -> Vec<Line> {
    let room = if height <= 10 { 0 } else { height.saturating_sub(14).clamp(3, 10) };
    let rank = |entry: &&PlanEntry| match entry.status {
        PlanEntryStatus::InProgress => 0,
        PlanEntryStatus::Completed => 2,
        _ => 1,
    };
    let mut ordered: Vec<&PlanEntry> = entries.iter().collect();
    if entries.len() > room {
        ordered.sort_by_key(rank);
    }
    let (shown, hidden) = ordered.split_at(ordered.len().min(room));
    let subject = width.saturating_sub(15).max(15);
    let mut lines: Vec<Line> = shown
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let (icon, color, text) = match entry.status {
                PlanEntryStatus::Completed => ("✔", Some(Role::Success), SECONDARY.strike()),
                PlanEntryStatus::InProgress => ("◼", Some(Role::Claude), BOLD),
                _ => ("◻", None, Style::new()),
            };
            let lead = if index == 0 { elbow() } else { vec![Span::plain(HANG)] };
            let row = [Span::new(format!("{icon} "), Style { fg: color, ..Style::new() }), Span::new(truncate(&plain(&entry.content), subject), text)];
            Line::new([lead, row.into()].concat())
        })
        .collect();
    let tally = |status: PlanEntryStatus, label: &str| {
        let number = hidden.iter().filter(|entry| entry.status == status).count();
        (number > 0).then(|| format!("{number} {label}"))
    };
    let rest: Vec<String> = [
        tally(PlanEntryStatus::InProgress, "in progress"),
        tally(PlanEntryStatus::Pending, "pending"),
        tally(PlanEntryStatus::Completed, "completed"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if room > 0 && !rest.is_empty() {
        lines.push(Line::new(vec![Span::plain(HANG), Span::new(format!(" … +{}", rest.join(", ")), SECONDARY)]));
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
        let mut lines = vec![Line::new(vec![Span::plain(INDENT), Span::plain("Working…"), Span::new(hint(view), SECONDARY)])];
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
    let mut spans = Vec::new();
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
    spans.push(Span::new(hint(view), SECONDARY));
    wrap(&spans, view.width, &[Span::plain(INDENT)], &[Span::plain(INDENT)])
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
