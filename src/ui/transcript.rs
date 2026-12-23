use std::collections::HashSet;
use std::mem;
use std::path::{MAIN_SEPARATOR, Path};
use std::time::Duration;

use agent_client_protocol_schema::v1::{
    ContentBlock, Diff, EmbeddedResourceResource, PlanEntry, PlanEntryStatus, ToolCall, ToolCallContent, ToolCallStatus, ToolKind,
};
use serde_json::Value;
use similar::{Change, ChangeTag, TextDiff};

use super::highlight::{code_language, highlight};
use super::markdown;
use super::style::{BOLD, ERROR, Role, SECONDARY, Style, WARNING};
use super::text::{Line, Span, file_url, plain, truncate, wrap};
use crate::acp::home_relative;
use crate::chat::{Entry, Item, Thought, content_text};
use crate::terminals::Terminals;

pub const INDENT: &str = "  ";
const COMPACTED: &str = "✻ Conversation compacted";
const COMPACTED_FOLDED: &str = "✻ Conversation compacted (ctrl+o for history)";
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
const COMMAND: &str = "command";
const PATTERN: &str = "pattern";
const FILE_PATH: &str = "file_path";
const PATH: &str = "path";
const QUERY: &str = "query";
const URL: &str = "url";
const PROMPT: &str = "prompt";
const PROMPT_INDENT: &str = "       ";
const OUTPUT_MODE: &str = "output_mode";
const CONTENT_MODE: &str = "content";
const BACKGROUNDED: &str = "Backgrounded agent";
const ERROR_PREFIX: &str = "Error: ";
const FENCE: &str = "```";
const NO_OUTPUT: &str = "Done";
const MARKDOWN: &str = "text/markdown";
const USER_MARGIN: usize = 2;
const FULLSCREEN_OUTPUT_MARGIN: usize = 5;
const PASTED: [&str; 2] = ["<pasted_content id=", "</pasted_content id="];
const BACKGROUND: &str = "run_in_background";
const LAUNCHED: &str = "Async agent launched";
const TOOL_SEARCH: &str = "ToolSearch";
const CLAUDE_META: &str = "claudeCode";
const PARENT_CALL: &str = "parentToolUseId";
const TOOL_RESPONSE: &str = "toolResponse";
const ASYNC: &str = "isAsync";
const TOOL_USES: &str = "totalToolUseCount";
const TOKENS: &str = "totalTokens";
const DURATION: &str = "totalDurationMs";
const RESULTS: &str = "results";
const SECONDS: &str = "durationSeconds";
const BYTES: &str = "bytes";
const CODE: &str = "code";
const CODE_TEXT: &str = "codeText";
const AGENT_TOOLS: &[&str] = &["Agent", "Task"];
const MCP_PREFIX: &str = "mcp__";
const MCP_SEPARATOR: &str = "__";
const PLUGIN_PREFIX: &str = "plugin_";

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
        Entry { item: Item::Thought(_), .. } => !view.thinking,
        Entry { item: Item::Tool(call), .. } => unlisted(call),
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
        let folds = entries[start..index].iter().any(|entry| matches!(entry.item, Item::Tool(_)));
        let agent = |at: usize| matches!(&entries[at].item, Item::Tool(call) if AGENT_TOOLS.contains(&call.name.as_deref().unwrap_or_default()));
        let launching = index > start && agent(index - 1);
        let closer = |at: usize| {
            !hidden(at)
                && match &entries[at].item {
                    Item::Thought(_) => false,
                    Item::Tool(call) => !active(call) && !(launching && agent(at)),
                    _ => true,
                }
        };
        let closed = (index..entries.len()).any(closer);
        blocks.push(Block {
            lines,
            count: index - start,
            stable: settled && (closed || view.settled),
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
    let folded = |at: usize| match &entries[at].item {
        Item::Tool(call) => !opened(at) && !hidden(at) && fold(call, view).is_some(),
        _ => false,
    };
    let breaks = |at: usize| !view.collapsed && matches!(&entries[at].item, Item::Tool(call) if call.name.as_deref() == Some(TOOL_SEARCH));
    let between = |at: usize| !opened(at) && !breaks(at) && (hidden(at) || matches!(entries[at].item, Item::Thought(_)));
    if !view.expanded && !opened(index) {
        let mut end = index;
        let mut found = false;
        while end < entries.len() && (folded(end) || between(end)) {
            found |= folded(end);
            end += 1;
        }
        let thoughts = (index..end).filter(|at| !hidden(*at)).count();
        let live = (index..end).any(|at| matches!(&entries[at].item, Item::Thought(thought) if !hidden(at) && thought.live()));
        if found || thoughts > 1 || live {
            let members: Vec<&Item> = (index..end).filter(|at| !hidden(*at)).map(|at| &entries[at].item).collect();
            lines.extend(group(&members, view));
            return end;
        }
        let agents: Vec<&ToolCall> = entries[index..]
            .iter()
            .enumerate()
            .map_while(|(offset, entry)| match &entry.item {
                Item::Tool(call) if !opened(index + offset) && backgrounded(call) => Some(call.as_ref()),
                _ => None,
            })
            .collect();
        if agents.len() > 1 {
            lines.extend(launched(&agents, view));
            return index + agents.len();
        }
    }
    match &entries[index].item {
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
            markdown::reply(text, width, &[Span::new(BULLET, Style::new().fg(Role::Text))], &[Span::plain(INDENT)], view.collapsed)
        }
        Item::Thought(entry) => thought(entry, view),
        Item::Tool(call) => tool(call, view),
        Item::Interrupted => {
            vec![Line::new(vec![Span::new(format!("{ELBOW}Interrupted · What should {} do instead?", view.agent), SECONDARY)])]
        }
        Item::Info(text) => wrap(&[Span::new(plain(text), SECONDARY)], width, &elbow(), &[Span::plain(HANG)]),
        Item::Failure(text) => output(&plain(text), true, view),
        Item::Compacted(summary) => {
            let mut lines = vec![Line::new(vec![Span::new(if view.expanded { COMPACTED } else { COMPACTED_FOLDED }, SECONDARY)])];
            if view.expanded && !summary.trim().is_empty() {
                lines.extend(markdown::render(summary.trim(), view.width, &[Span::plain(INDENT)], &[Span::plain(INDENT)]));
            }
            lines
        }
        Item::Done { verb, elapsed, at } => {
            vec![Line::new(vec![Span::new(format!("✻ {verb} for {} · done {at}", duration(*elapsed)), SECONDARY)])]
        }
    }
}

pub fn user(text: &str, width: usize) -> Vec<Line> {
    let style = Style::new().fg(Role::Text).bg(Role::UserMessageBackground);
    let marker = Style::new().fg(Role::Inactive).bg(Role::UserMessageBackground);
    let shown: Vec<&str> = text.lines().filter(|line| !PASTED.iter().any(|tag| line.trim_start().starts_with(tag))).collect();
    wrap(&[Span::new(shown.join("\n").trim(), style)], width.saturating_sub(USER_MARGIN), &[Span::new("❯ ", marker)], &[Span::new(INDENT, style)])
        .into_iter()
        .map(|line| line.filled(Role::UserMessageBackground))
        .collect()
}

pub fn queued(text: &str, width: usize) -> Vec<Line> {
    let mut lines = user(text, width);
    lines.push(Line::new(vec![Span::new(format!("{ELBOW}Queued · ctrl+x ctrl+s to send now"), SECONDARY)]));
    lines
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

#[derive(Clone, PartialEq)]
enum Fold {
    Search,
    Read,
    List,
    Run,
    Call(String),
}

fn fold(call: &ToolCall, view: &View) -> Option<Fold> {
    if diffs(call).next().is_some() {
        return None;
    }
    if let Some(server) = call.name.as_deref().and_then(mcp_server) {
        return Some(Fold::Call(server));
    }
    match call.kind {
        ToolKind::Read => Some(Fold::Read),
        ToolKind::Search => Some(Fold::Search),
        ToolKind::Execute => shell_fold(call).or(view.collapsed.then_some(Fold::Run)),
        _ => None,
    }
}

const BASH_SEARCH: &[&str] = &["find", "grep", "rg", "ag", "ack", "locate", "which", "whereis"];
const BASH_READ: &[&str] = &["cat", "head", "tail", "less", "more", "wc", "stat", "file", "strings", "jq", "awk", "cut", "sort", "uniq", "tr"];
const BASH_LIST: &[&str] = &["ls", "tree", "du"];
const BASH_SILENT: &[&str] = &["echo", "printf", "true", "false", ":"];
const POWERSHELL_SEARCH: &[&str] = &["select-string", "get-childitem", "findstr", "where.exe"];
const POWERSHELL_READ: &[&str] = &[
    "get-content", "get-item", "test-path", "resolve-path", "get-process", "get-service", "get-childitem", "get-location", "get-filehash",
    "get-acl", "format-hex",
];
const POWERSHELL_SILENT: &[&str] = &["write-output", "write-host"];
const POWERSHELL_ALIASES: &[(&str, &str)] = &[
    ("ls", "get-childitem"),
    ("dir", "get-childitem"),
    ("gci", "get-childitem"),
    ("cat", "get-content"),
    ("gc", "get-content"),
    ("type", "get-content"),
    ("sls", "select-string"),
    ("gi", "get-item"),
    ("echo", "write-output"),
];
const POWERSHELL: &str = "PowerShell";

fn shell_fold(call: &ToolCall) -> Option<Fold> {
    let command = command_of(call)?;
    let powershell = call.name.as_deref() == Some(POWERSHELL);
    let separators: &[&str] = if powershell { &[";", "|"] } else { &["&&", "||", ";", "|", "\n"] };
    let (mut search, mut read, mut list) = (false, false, false);
    let mut any = false;
    for part in split_unquoted(&command, separators) {
        let Some(first) = part.split_whitespace().next() else { continue };
        let word = if powershell {
            let lower = first.trim_start_matches('(').to_lowercase();
            POWERSHELL_ALIASES.iter().find(|(alias, _)| *alias == lower).map_or(lower, |(_, name)| (*name).to_owned())
        } else {
            first.to_owned()
        };
        let (silent, searches, reads, lists) = if powershell {
            (POWERSHELL_SILENT, POWERSHELL_SEARCH, POWERSHELL_READ, &[][..])
        } else {
            (BASH_SILENT, BASH_SEARCH, BASH_READ, BASH_LIST)
        };
        if silent.contains(&word.as_str()) {
            continue;
        }
        any = true;
        let found = (searches.contains(&word.as_str()), reads.contains(&word.as_str()), lists.contains(&word.as_str()));
        if found == (false, false, false) {
            return None;
        }
        search |= found.0;
        read |= found.1;
        list |= found.2;
    }
    match (any, search, read, list) {
        (false, ..) => None,
        (_, true, ..) => Some(Fold::Search),
        (_, _, true, _) => Some(Fold::Read),
        (_, _, _, true) => Some(Fold::List),
        _ => None,
    }
}

fn split_unquoted(text: &str, separators: &[&str]) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut quote: Option<char> = None;
    let mut rest = text;
    while let Some(character) = rest.chars().next() {
        match quote {
            Some(open) if character == open => quote = None,
            None if character == '"' || character == '\'' => quote = Some(character),
            None => {
                if let Some(separator) = separators.iter().find(|separator| rest.starts_with(**separator)) {
                    parts.push(String::new());
                    rest = &rest[separator.len()..];
                    continue;
                }
            }
            _ => {}
        }
        let last = parts.len() - 1;
        parts[last].push(character);
        rest = &rest[character.len_utf8()..];
    }
    parts
}

fn command_of(call: &ToolCall) -> Option<String> {
    let command = call.raw_input.as_ref().and_then(|input| input.get(COMMAND)).and_then(Value::as_str);
    command.map(str::to_owned).or_else(|| (call.kind == ToolKind::Execute).then(|| call.title.trim().trim_matches('`').trim().to_owned()))
}

fn mcp_server(name: &str) -> Option<String> {
    let server = name.strip_prefix(MCP_PREFIX)?.split(MCP_SEPARATOR).next()?;
    Some(match server.strip_prefix(PLUGIN_PREFIX).and_then(|rest| rest.split_once('_')) {
        Some((plugin, inner)) => format!("plugin:{plugin}:{inner}"),
        None => server.to_owned(),
    })
}

fn mcp_tool(name: &str) -> Option<(String, &str)> {
    let rest = name.strip_prefix(MCP_PREFIX)?;
    let (_, tool) = rest.split_once(MCP_SEPARATOR)?;
    Some((mcp_server(name)?, tool))
}

fn unlisted(call: &ToolCall) -> bool {
    call.name.as_deref() == Some(TOOL_SEARCH)
        || call.meta.as_ref().and_then(|meta| meta.get(CLAUDE_META)).and_then(|claude| claude.get(PARENT_CALL)).is_some()
}

fn backgrounded(call: &ToolCall) -> bool {
    AGENT_TOOLS.contains(&call.name.as_deref().unwrap_or_default())
        && (call.raw_input.as_ref().and_then(|input| input.get(BACKGROUND)).and_then(Value::as_bool) == Some(true)
            || response(call).and_then(|response| response.get(ASYNC)).and_then(Value::as_bool) == Some(true)
            || output_text(call, None).starts_with(LAUNCHED))
}

fn response(call: &ToolCall) -> Option<&Value> {
    call.meta.as_ref()?.get(CLAUDE_META)?.get(TOOL_RESPONSE)
}

fn agent_done(call: &ToolCall) -> Option<String> {
    if !AGENT_TOOLS.contains(&call.name.as_deref().unwrap_or_default()) || backgrounded(call) {
        return None;
    }
    let response = response(call)?;
    let number = |key: &str| response.get(key).and_then(Value::as_u64);
    let uses = number(TOOL_USES)?;
    let calls = if uses == 1 { "1 tool use".to_owned() } else { format!("{uses} tool uses") };
    Some(format!("Done ({calls} · {} tokens · {})", compact(number(TOKENS)?), took(number(DURATION)?)))
}

fn web_summary(call: &ToolCall, view: &View) -> Option<Vec<Span>> {
    let response = response(call)?;
    match call.name.as_deref()? {
        "WebSearch" => {
            let results = response.get(RESULTS)?.as_array()?;
            let searches = results.iter().filter(|entry| !entry.is_null() && !entry.is_string()).count();
            let seconds = response.get(SECONDS)?.as_f64()?;
            let took = if seconds >= 1.0 { format!("{}s", seconds.round()) } else { format!("{}ms", (seconds * 1000.0).round()) };
            Some(vec![Span::plain(format!("Did {searches} search{} in {took}", if searches == 1 { "" } else { "es" }))])
        }
        "WebFetch" => {
            let size = sized(response.get(BYTES)?.as_u64()?);
            let mut spans = vec![Span::plain("Received "), Span::new(size, BOLD)];
            if view.expanded {
                let code = response.get(CODE).map(Value::to_string).unwrap_or_default();
                let reason = response.get(CODE_TEXT).and_then(Value::as_str).unwrap_or_default();
                spans.push(Span::plain(format!(" ({code} {reason})")));
            }
            Some(spans)
        }
        _ => None,
    }
}

fn sized(bytes: u64) -> String {
    let short = |value: f64| format!("{value:.1}").trim_end_matches(".0").to_owned();
    let kilobytes = bytes as f64 / 1024.0;
    if kilobytes < 1.0 {
        return format!("{bytes} bytes");
    }
    if kilobytes < 1024.0 {
        return format!("{}KB", short(kilobytes));
    }
    let megabytes = kilobytes / 1024.0;
    if megabytes < 1024.0 { format!("{}MB", short(megabytes)) } else { format!("{}GB", short(megabytes / 1024.0)) }
}

fn compact(number: u64) -> String {
    let scaled = |divisor: f64, unit: &str| format!("{:.1}{unit}", number as f64 / divisor);
    match number {
        0..1_000 => number.to_string(),
        1_000..1_000_000 => scaled(1e3, "k"),
        1_000_000..1_000_000_000 => scaled(1e6, "m"),
        _ => scaled(1e9, "b"),
    }
}

fn took(milliseconds: u64) -> String {
    if milliseconds < 60_000 { format!("{}s", milliseconds / 1000) } else { duration(Duration::from_millis(milliseconds)) }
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

fn located(path: &Path, cwd: &Path, full: bool) -> String {
    if full { path.display().to_string() } else { relative(path, cwd) }
}

fn relative(path: &Path, cwd: &Path) -> String {
    path.strip_prefix(cwd).map_or_else(|_| home_relative(path), |rest| rest.display().to_string())
}

fn relative_text(text: &str, cwd: &Path) -> String {
    text.replace(&format!("{}{MAIN_SEPARATOR}", cwd.display()), "")
}

fn heading(call: &ToolCall, cwd: &Path, full: bool) -> (String, String) {
    let diff = diffs(call).next();
    let title = call.title.trim().trim_matches('`').trim();
    let name = call.name.as_deref().filter(|name| !name.is_empty());
    if let Some((server, tool)) = name.and_then(mcp_tool) {
        return (format!("{server} - {tool} (MCP)"), mcp_arguments(call));
    }
    let label = match name {
        Some(name) => shown_name(name).to_owned(),
        None => match diff {
            Some(diff) if diff.old_text.is_none() => "Write",
            Some(_) => "Update",
            None => kind_label(&call.kind),
        }
        .to_owned(),
    };
    if label.is_empty() {
        return (relative_text(title, cwd), String::new());
    }
    let args = match (diff, name.and_then(|name| arguments(call, name, cwd, full))) {
        (Some(diff), _) => located(&diff.path, cwd, full),
        (None, Some(args)) => args,
        (None, None) => match strip_word(title, name.unwrap_or(&label)) {
            "" => call.locations.first().map(|location| relative(&location.path, cwd)).unwrap_or_default(),
            rest => relative_text(rest, cwd),
        },
    };
    (label, args)
}

fn shown_name(name: &str) -> &str {
    match name {
        "Edit" | "MultiEdit" => "Update",
        "Glob" | "Grep" => "Search",
        "WebSearch" => "Web Search",
        "WebFetch" => "Fetch",
        "Task" => "Agent",
        _ => name,
    }
}

fn arguments(call: &ToolCall, name: &str, cwd: &Path, full: bool) -> Option<String> {
    let input = call.raw_input.as_ref()?;
    let field = |key: &str| input.get(key).and_then(Value::as_str);
    match name {
        "Bash" | POWERSHELL => field(COMMAND).map(str::to_owned),
        "Glob" | "Grep" => field(PATTERN).map(|pattern| match field(PATH) {
            Some(path) => format!("pattern: \"{pattern}\", path: \"{path}\""),
            None => format!("pattern: \"{pattern}\""),
        }),
        "WebSearch" => field(QUERY).map(|query| format!("\"{query}\"")),
        "WebFetch" => field(URL).map(str::to_owned),
        "Agent" | "Task" => field(DESCRIPTION).map(str::to_owned),
        "Read" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => field(FILE_PATH).map(|path| located(Path::new(path), cwd, full)),
        _ => None,
    }
}

fn mcp_arguments(call: &ToolCall) -> String {
    let Some(Value::Object(input)) = call.raw_input.as_ref() else { return String::new() };
    input.iter().map(|(key, value)| format!("{key}: {value}")).collect::<Vec<_>>().join(", ")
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
    let (name, args) = heading(call, view.cwd, view.expanded);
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
    let mut body: Vec<Line> = diffs(call).flat_map(|diff| diff_lines(diff, view, 0, None)).collect();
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
    let (name, args) = heading(call, view.cwd, view.expanded);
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
    lines.extend(changed(call, view));
    let failed = call.status == ToolCallStatus::Failed;
    let text = shown_output(call, view.terminals);
    let finished = call.status == ToolCallStatus::Completed;
    if finished && backgrounded(call) {
        lines.push(Line::new([elbow(), vec![Span::plain(BACKGROUNDED), Span::new(if view.expanded { String::new() } else { format!(" {EXPAND}") }, SECONDARY)]].concat()));
        if view.expanded
            && let Some(prompt) = call.raw_input.as_ref().and_then(|input| input.get(PROMPT)).and_then(Value::as_str)
        {
            lines.push(Line::new([elbow(), vec![Span::plain("Prompt:")]].concat()));
            lines.extend(wrap(&[Span::plain(prompt)], view.width, &[Span::plain(PROMPT_INDENT)], &[Span::plain(PROMPT_INDENT)]));
        }
    } else if let Some(done) = agent_done(call).filter(|_| finished) {
        lines.push(Line::new([elbow(), vec![Span::plain(done)]].concat()));
    } else if let Some(summary) = web_summary(call, view).filter(|_| finished) {
        lines.push(Line::new([elbow(), summary].concat()));
    } else if finished && call.kind == ToolKind::Read && !text.trim().is_empty() {
        let mut read: Vec<&str> = text.lines().collect();
        if read.last().is_some_and(|line| line.trim_start_matches(|character: char| character.is_ascii_digit()).trim().is_empty()) {
            read.pop();
        }
        lines.push(Line::new([elbow(), vec![Span::plain("Read ")], count(read.len(), "line").into()].concat()));
    } else if finished && call.kind == ToolKind::Search && lines.len() == heading_lines {
        let found: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
        let noun = if call.raw_input.as_ref().and_then(|input| input.get(OUTPUT_MODE)).and_then(Value::as_str) == Some(CONTENT_MODE) { "line" } else { "file" };
        lines.push(Line::new([elbow(), vec![Span::plain("Found ")], count(found.len(), noun).into()].concat()));
        lines.extend(listing(&found.join("\n"), false, view, vec![Span::plain(HANG)]));
    } else if let Some(markdown) = markdown_output(call).filter(|_| finished && lines.len() == heading_lines) {
        lines.extend(rendered(markdown, view));
    } else if !text.trim().is_empty() && (failed || lines.len() == heading_lines) {
        lines.extend(output(&text, failed, view));
    } else if lines.len() == heading_lines && active(call) {
        lines.push(Line::new([elbow(), vec![Span::new("Running…", SECONDARY)]].concat()));
    }
    lines
}

fn shown_output(call: &ToolCall, terminals: Option<&Terminals>) -> String {
    let text = unfenced(&output_text(call, terminals));
    let described = call.raw_input.as_ref().and_then(|input| input.get(DESCRIPTION)).and_then(Value::as_str);
    if described.is_some_and(|described| described.trim() == text.trim()) || (call.kind == ToolKind::Execute && text.trim().is_empty()) {
        return if call.status == ToolCallStatus::Completed && call.kind == ToolKind::Execute { NO_OUTPUT.to_owned() } else { String::new() };
    }
    if call.status == ToolCallStatus::Failed {
        let kept: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
        let joined = kept.join("\n");
        return if joined.is_empty() || joined.starts_with(ERROR_PREFIX) { joined } else { format!("{ERROR_PREFIX}{joined}") };
    }
    match serde_json::from_str::<Value>(text.trim()) {
        Ok(value @ (Value::Object(_) | Value::Array(_))) => serde_json::to_string_pretty(&value).unwrap_or(text),
        _ => text,
    }
}

fn unfenced(text: &str) -> String {
    let trimmed = text.trim();
    let lines: Vec<&str> = trimmed.lines().collect();
    match (lines.first(), lines.last()) {
        (Some(first), Some(last)) if lines.len() >= 2 && first.starts_with(FENCE) && last.trim() == FENCE => lines[1..lines.len() - 1].join("\n"),
        _ => text.to_owned(),
    }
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

fn markdown_output(call: &ToolCall) -> Option<&str> {
    call.content.iter().find_map(|content| match content {
        ToolCallContent::Content(content) => match &content.content {
            ContentBlock::Resource(embedded) => match &embedded.resource {
                EmbeddedResourceResource::TextResourceContents(resource) if resource.mime_type.as_deref() == Some(MARKDOWN) => {
                    Some(resource.text.as_str())
                }
                _ => None,
            },
            _ => None,
        },
        _ => None,
    })
}

fn output(text: &str, failed: bool, view: &View) -> Vec<Line> {
    listing(text, failed, view, elbow())
}

fn output_width(view: &View) -> usize {
    if view.collapsed { view.width.saturating_sub(FULLSCREEN_OUTPUT_MARGIN) } else { view.width }
}

fn shown_lines(total: usize, view: &View) -> usize {
    if view.expanded { total } else { total.min(OUTPUT_LINES) }
}

fn more_lines(hidden: usize, view: &View) -> Line {
    Line::new(vec![Span::plain(HANG), Span::new(format!("… +{hidden} lines{}", hint(view)), SECONDARY)])
}

fn listing(text: &str, failed: bool, view: &View, lead: Vec<Span>) -> Vec<Line> {
    let style = if failed { ERROR } else { Style::new() };
    let all: Vec<&str> = text.trim_end().lines().collect();
    let shown = shown_lines(all.len(), view);
    let mut lines = Vec::new();
    for (index, line) in all[..shown].iter().enumerate() {
        let first = if index == 0 { lead.clone() } else { vec![Span::plain(HANG)] };
        lines.extend(wrap(&[Span::new(*line, style)], output_width(view), &first, &[Span::plain(HANG)]));
    }
    if shown < all.len() {
        lines.push(more_lines(all.len() - shown, view));
    }
    lines
}

fn rendered(source: &str, view: &View) -> Vec<Line> {
    let mut lines = markdown::render(source.trim(), output_width(view), &elbow(), &[Span::plain(HANG)]);
    let shown = shown_lines(lines.len(), view);
    if shown < lines.len() {
        let hidden = lines.len() - shown;
        lines.truncate(shown);
        lines.push(more_lines(hidden, view));
    }
    lines
}

fn count(number: usize, noun: &str) -> [Span; 2] {
    [Span::new(number.to_string(), BOLD), Span::plain(format!(" {noun}{}", if number == 1 { "" } else { "s" }))]
}

#[derive(Clone, Copy)]
enum Mark {
    Same,
    Added,
    Removed,
}

fn written(number: usize, digits: usize, text: &str, language: Option<&str>, width: usize) -> Vec<Line> {
    let prefix = Span::new(format!(" {number:>digits$} "), SECONDARY);
    let hang = Span::plain(" ".repeat(prefix.width()));
    let spans = match language {
        Some(_) => highlight(text, language),
        None => vec![Span::new(text, Style::new().fg(Role::Code))],
    };
    wrap(&spans, width.saturating_sub(DIFF_MARGIN), &[Span::plain(HANG), prefix], &[Span::plain(HANG), hang])
}

fn colored(text: &Marked, language: Option<&str>, body: Style, word: Option<Role>) -> Vec<Span> {
    let line: String = text.iter().map(|(piece, _)| piece.as_str()).collect();
    let syntax = match language {
        Some(_) => highlight(&line, language),
        None => vec![Span::new(&line, Style::new())],
    };
    let mut marks = Vec::new();
    let mut at = 0;
    for (piece, marked) in text {
        if *marked {
            marks.push(at..at + piece.len());
        }
        at += piece.len();
    }
    let mut spans = Vec::new();
    let mut at = 0;
    for span in syntax {
        let mut rest = span.text.as_str();
        while !rest.is_empty() {
            let inside = marks.iter().find(|range| range.contains(&at));
            let end = inside.map_or_else(|| marks.iter().map(|range| range.start).filter(|start| *start > at).min().unwrap_or(usize::MAX), |range| range.end);
            let (head, tail) = rest.split_at((end - at).min(rest.len()));
            let style = Style { fg: span.style.fg.or(body.fg), ..body };
            spans.push(Span::new(head, match (inside, word) { (Some(_), Some(role)) => style.bg(role), _ => style }));
            at += head.len();
            rest = tail;
        }
    }
    spans
}

fn numbered(number: usize, digits: usize, mark: Mark, text: &Marked, language: Option<&str>, width: usize) -> Vec<Line> {
    let (marker, gutter, body, word) = match mark {
        Mark::Same => (" ", Style::new().fg(Role::DiffContext), Style::new().fg(Role::DiffContext), None),
        Mark::Added => (
            "+",
            Style::new().fg(Role::DiffAddedMarker).bg(Role::DiffAddedLine),
            Style::new().fg(Role::DiffText).bg(Role::DiffAddedLine),
            Some(Role::DiffAddedWord),
        ),
        Mark::Removed => (
            "-",
            Style::new().fg(Role::DiffRemovedMarker).bg(Role::DiffRemovedLine),
            Style::new().fg(Role::DiffText).bg(Role::DiffRemovedLine),
            Some(Role::DiffRemovedWord),
        ),
    };
    let prefix = Span::new(format!(" {number:>digits$} {marker}"), gutter);
    let hang = Span::new(" ".repeat(prefix.width()), body);
    let end = width.saturating_sub(DIFF_MARGIN);
    let spans = colored(text, language, body, word);
    let mut lines = wrap(&spans, end, &[Span::plain(HANG), prefix], &[Span::plain(HANG), hang]);
    if body.bg.is_some() {
        for line in &mut lines {
            let used = line.width();
            line.spans.push(Span::new(" ".repeat(end.saturating_sub(used)), body));
        }
    }
    lines
}

type Marked = Vec<(String, bool)>;

fn whole(text: &str) -> Marked {
    vec![(text.to_owned(), false)]
}

fn words(old: &str, new: &str) -> Option<(Marked, Marked)> {
    let changes = TextDiff::from_words(old, new);
    let (mut before, mut after) = (Vec::new(), Vec::new());
    let mut shared = false;
    for change in changes.iter_all_changes() {
        let piece = change.value().to_owned();
        match change.tag() {
            ChangeTag::Equal => {
                shared |= !piece.trim().is_empty();
                before.push((piece.clone(), false));
                after.push((piece, false));
            }
            ChangeTag::Delete => before.push((piece, true)),
            ChangeTag::Insert => after.push((piece, true)),
        }
    }
    shared.then_some((before, after))
}

fn diff_lines(diff: &Diff, view: &View, start: usize, totals: Option<(usize, usize)>) -> Vec<Line> {
    let path = located(&diff.path, view.cwd, view.expanded);
    let language = code_language(&diff.path);
    let Some(old) = diff.old_text.as_deref() else {
        let all: Vec<String> = diff.new_text.lines().map(plain).collect();
        let target = Span::new(path, BOLD).linked(Some(file_url(&view.cwd.join(&diff.path))));
        let heading = [vec![Span::plain("Wrote ")], count(all.len(), "line").into(), vec![Span::plain(" to "), target]].concat();
        let mut lines = wrap(&heading, view.width, &elbow(), &[Span::plain(HANG)]);
        let shown = if view.expanded { all.len() } else { all.len().min(FILE_LINES) };
        let digits = shown.to_string().len();
        for (index, line) in all[..shown].iter().enumerate() {
            lines.extend(written(index + 1, digits, line, language.as_deref(), view.width));
        }
        if shown < all.len() {
            lines.push(Line::new(vec![Span::plain(HANG), Span::new(format!("… +{} lines{}", all.len() - shown, hint(view)), SECONDARY)]));
        }
        return lines;
    };
    let changes = TextDiff::from_lines(old, &diff.new_text);
    let mut lines = Vec::new();
    if let Some((added, removed)) = totals {
        let mut summary = elbow();
        let parts = [("added", added), ("removed", removed)].into_iter().filter(|(_, number)| *number > 0);
        for (index, (verb, number)) in parts.enumerate() {
            let lead = if index == 0 { capitalize(verb) } else { format!(", {verb}") };
            summary.push(Span::plain(format!("{lead} ")));
            summary.extend(count(number, "line"));
        }
        lines.push(Line::new(summary));
    }
    let groups = changes.grouped_ops(DIFF_CONTEXT);
    let digits = groups
        .iter()
        .flat_map(|group| group.iter().flat_map(|operation| changes.iter_changes(operation)))
        .filter_map(|change| change.new_index().or(change.old_index()))
        .max()
        .map_or(1, |index| (index + start + 1).to_string().len());
    for (index, group) in groups.iter().enumerate() {
        if index > 0 {
            lines.push(Line::new(vec![Span::new(format!("{HANG}..."), SECONDARY)]));
        }
        for operation in group {
            let current: Vec<_> = changes.iter_changes(operation).collect();
            let text_of = |change: &Change<&str>| plain(change.value().trim_end_matches(['\n', '\r']));
            let side = |tag: ChangeTag| current.iter().filter(|change| change.tag() == tag).map(text_of).collect::<Vec<_>>();
            let (removed, added) = (side(ChangeTag::Delete), side(ChangeTag::Insert));
            let paired: Vec<_> = if removed.len() == added.len() {
                removed.iter().zip(&added).map(|(old, new)| words(old, new)).collect()
            } else {
                Vec::new()
            };
            let (mut deleted, mut inserted) = (0, 0);
            for change in &current {
                let (number, mark, marked) = match change.tag() {
                    ChangeTag::Delete => {
                        deleted += 1;
                        (change.old_index(), Mark::Removed, paired.get(deleted - 1).cloned().flatten().map(|(before, _)| before))
                    }
                    ChangeTag::Insert => {
                        inserted += 1;
                        (change.new_index(), Mark::Added, paired.get(inserted - 1).cloned().flatten().map(|(_, after)| after))
                    }
                    ChangeTag::Equal => (change.new_index(), Mark::Same, None),
                };
                let text = marked.unwrap_or_else(|| whole(&text_of(change)));
                lines.extend(numbered(number.unwrap_or_default() + start + 1, digits, mark, &text, language.as_deref(), view.width));
            }
        }
    }
    lines
}

fn tally(diff: &Diff) -> (usize, usize) {
    let Some(old) = diff.old_text.as_deref() else { return (0, 0) };
    let changes = TextDiff::from_lines(old, &diff.new_text);
    let count = |tag| changes.iter_all_changes().filter(|change| change.tag() == tag).count();
    (count(ChangeTag::Insert), count(ChangeTag::Delete))
}

fn changed(call: &ToolCall, view: &View) -> Vec<Line> {
    let all: Vec<&Diff> = diffs(call).collect();
    let totals = all.iter().map(|diff| tally(diff)).fold((0, 0), |(added, removed), (more, fewer)| (added + more, removed + fewer));
    let placed = call.locations.len() == all.len();
    let mut lines = Vec::new();
    for (index, diff) in all.iter().enumerate() {
        if index > 0 && diff.old_text.is_some() {
            lines.push(Line::new(vec![Span::new(format!("{HANG}..."), SECONDARY)]));
        }
        let start = call.locations.get(index).filter(|_| placed).and_then(|location| location.line).map_or(0, |line| line.saturating_sub(1) as usize);
        lines.extend(diff_lines(diff, view, start, (index == 0).then_some(totals)));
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

fn group(members: &[&Item], view: &View) -> Vec<Line> {
    let calls: Vec<&ToolCall> = members
        .iter()
        .filter_map(|member| match member {
            Item::Tool(call) => Some(call.as_ref()),
            _ => None,
        })
        .collect();
    let thoughts: Vec<&Thought> = members
        .iter()
        .filter_map(|member| match member {
            Item::Thought(thought) => Some(thought),
            _ => None,
        })
        .collect();
    let current = calls.iter().rev().find(|call| active(call));
    let pondering = match members.last() {
        Some(Item::Thought(thought)) if thought.live() => Some(thought),
        _ => None,
    };
    let busy = current.is_some() || pondering.is_some();
    let mut parts: Vec<Vec<Span>> = Vec::new();
    if !thoughts.is_empty() {
        let mut part = vec![Span::new(if busy { "thinking" } else { "thought" }, SECONDARY)];
        if let Some(took) = thoughts.iter().map(|thought| thought.lasted()).sum::<Option<Duration>>() {
            part.push(Span::new(" for ", SECONDARY));
            part.push(Span::new(duration(took), SECONDARY.bold()));
        }
        parts.push(part);
    }
    let every: Vec<(Fold, bool)> = calls.iter().filter_map(|call| fold(call, view).map(|found| (found, call.status == ToolCallStatus::Failed))).collect();
    let counted = |(found, failed): &(Fold, bool)| !failed || matches!(found, Fold::Run | Fold::Call(_));
    let all_failed = !every.iter().any(counted);
    let folds: Vec<Fold> = every.iter().filter(|entry| all_failed || counted(entry)).map(|(found, _)| found.clone()).collect();
    for (kind, done, doing, one, many) in FOLD_PHRASES {
        let number = folds.iter().filter(|found| **found == kind).count();
        if number > 0 {
            let verb = if busy { doing } else { done };
            let noun = if number == 1 { one } else { many };
            parts.push(vec![
                Span::new(format!("{verb} "), SECONDARY),
                Span::new(number.to_string(), SECONDARY.bold()),
                Span::new(format!(" {noun}"), SECONDARY),
            ]);
        }
    }
    let mut servers: Vec<&str> = Vec::new();
    for found in &folds {
        if let Fold::Call(server) = found
            && !servers.contains(&server.as_str())
        {
            servers.push(server);
        }
    }
    if !servers.is_empty() {
        let called = folds.iter().filter(|found| matches!(found, Fold::Call(_))).count();
        let times = if called > 1 { format!(" {called} times") } else { String::new() };
        let verb = if busy { "calling" } else { "called" };
        parts.push(vec![Span::new(format!("{verb} {}{times}", servers.join(", ")), SECONDARY)]);
    }
    let mut spans: Vec<Span> = Vec::new();
    for (index, mut part) in parts.into_iter().enumerate() {
        if index == 0 {
            part[0].text = capitalize(&part[0].text);
        } else {
            spans.push(Span::new(", ", SECONDARY));
        }
        spans.extend(part);
    }
    if busy {
        spans.push(Span::new("…", SECONDARY));
    }
    let failed = calls.iter().filter(|call| call.status == ToolCallStatus::Failed).count();
    if failed > 0 {
        spans.push(Span::new(" · ", SECONDARY));
        spans.push(Span::new(format!("{failed} failed"), ERROR));
    }
    spans.push(Span::new(if busy { format!(" {EXPAND}") } else { hint(view) }, SECONDARY));
    let lead = if busy { Span::new(BULLET, Style::new().fg(Role::Inactive)) } else { Span::plain(INDENT) };
    let mut lines = wrap(&spans, view.width, &[lead], &[Span::plain(INDENT)]);
    let room = view.width.saturating_sub(HANG.len());
    let musing = pondering.and_then(|thought| thought.text.lines().find(|line| !line.trim().is_empty())).map(|line| truncate(&plain(line.trim()), room));
    if let Some(activity) = musing.or_else(|| current.and_then(|call| activity(call, view.cwd))) {
        lines.extend(wrap(&[Span::new(activity, SECONDARY)], view.width, &elbow(), &[Span::plain(HANG)]));
    }
    for source in calls.iter().filter_map(|call| markdown_output(call)) {
        lines.extend(markdown::render(source.trim(), view.width, &[Span::plain(INDENT)], &[Span::plain(INDENT)]));
    }
    lines
}

const FOLD_PHRASES: [(Fold, &str, &str, &str, &str); 4] = [
    (Fold::Search, "searched for", "searching for", "pattern", "patterns"),
    (Fold::Read, "read", "reading", "file", "files"),
    (Fold::List, "listed", "listing", "directory", "directories"),
    (Fold::Run, "ran", "running", "shell command", "shell commands"),
];

fn activity(call: &ToolCall, cwd: &Path) -> Option<String> {
    let input = call.raw_input.as_ref();
    let field = |key: &str| input.and_then(|input| input.get(key)).and_then(Value::as_str);
    match call.kind {
        ToolKind::Execute => command_of(call).map(|command| format!("$ {command}")),
        ToolKind::Search => field(PATTERN).map(|pattern| format!("\"{pattern}\"")),
        ToolKind::Read => field(FILE_PATH).map(|path| relative(Path::new(path), cwd)).or_else(|| call.locations.first().map(|location| relative(&location.path, cwd))),
        _ => None,
    }
}

fn launched(agents: &[&ToolCall], view: &View) -> Vec<Line> {
    let color = if agents.iter().all(|call| call.status == ToolCallStatus::Completed) { Role::Success } else { Role::Inactive };
    let mut lines = vec![Line::new(vec![
        Span::new(BULLET, Style::new().fg(color)),
        Span::new(agents.len().to_string(), BOLD),
        Span::plain(" background agents launched"),
    ])];
    for (index, call) in agents.iter().enumerate() {
        let branch = if index + 1 == agents.len() { "   └ " } else { "   ├ " };
        let (_, args) = heading(call, view.cwd, view.expanded);
        lines.extend(wrap(&[Span::new(args, BOLD)], view.width, &[Span::new(branch, SECONDARY)], &[Span::plain("     ")]));
    }
    lines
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
