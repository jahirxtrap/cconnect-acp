use std::io::{IsTerminal, Write, stdout};
use std::process::ExitCode;

use anyhow::Result;
use crossterm::terminal::size;
use unicode_width::UnicodeWidthStr;

use crate::acp::{CLIENT_NAME, CLIENT_VERSION};
use crate::update::{self, Outcome};
use crate::catalog::{Listing, installed_listings, listings};
use crate::registry::{self, Entry, Launch, Variables};
use crate::ui::screen::paint;
use crate::ui::style::{BOLD, ERROR, Role, SECONDARY, Style, Theme};
use crate::ui::text::{Line, Span, truncate};

const FALLBACK_WIDTH: usize = 100;
const INDENT: &str = "  ";
const GAP: usize = 2;
const DONE: &str = "✔ ";
const FAILED: &str = "✘ ";

pub struct Printer {
    theme: Option<Theme>,
    width: usize,
}

impl Printer {
    pub fn new(theme: Theme) -> Self {
        let width = size().map_or(FALLBACK_WIDTH, |(width, _)| width as usize);
        Self { theme: stdout().is_terminal().then_some(theme), width }
    }

    fn line(&self, spans: Vec<Span>) {
        self.print(&Line::new(spans));
    }

    fn print(&self, line: &Line) {
        let _ = writeln!(stdout().lock(), "{}", paint(line, self.theme, self.width).0);
    }

    fn blank(&self) {
        self.print(&Line::blank());
    }

    fn done(&self, text: String) {
        self.line(vec![Span::new(DONE, Style::new().fg(Role::Success)), Span::plain(text)]);
    }

    fn failed(&self, text: String) {
        self.line(vec![Span::new(FAILED, ERROR), Span::plain(text)]);
    }

    fn hint(&self, lead: &str, command: String) {
        self.line(vec![Span::new(format!("{INDENT}{lead} "), SECONDARY), Span::new(command, Style::new().fg(Role::Suggestion))]);
    }

    fn agents(&self, listed: &[Listing]) {
        let column = |value: fn(&Listing) -> usize| listed.iter().map(value).max().unwrap_or(0);
        let id_width = column(|listing| listing.id.width());
        let name_width = column(|listing| listing.name.width());
        let status_width = column(|listing| listing.status().map_or(0, |(status, _)| status.width()));
        let status_room = if status_width > 0 { status_width + GAP } else { 0 };
        for listing in listed {
            let (status, role) = listing.status().unwrap_or((String::new(), Role::Inactive));
            let used = INDENT.len() + id_width + name_width + status_room + GAP * 2;
            let mut spans = vec![
                Span::plain(format!("{INDENT}{:<id_width$}", listing.id)),
                Span::new(format!("{:GAP$}{:<name_width$}", "", listing.name), BOLD),
            ];
            if status_width > 0 {
                spans.push(Span::new(format!("{:GAP$}{:<status_width$}", "", status), Style::new().fg(role)));
            }
            spans.push(Span::new(format!("{:GAP$}{}", "", truncate(&listing.description, self.width.saturating_sub(used))), SECONDARY));
            self.line(spans);
        }
    }
}

fn catalog(printer: &Printer) -> Option<Vec<Entry>> {
    match registry::catalog() {
        Ok(entries) => Some(entries),
        Err(error) => {
            printer.failed(format!("Could not read the agent registry: {error:#}"));
            None
        }
    }
}

pub fn search(printer: &Printer, query: &[String]) -> ExitCode {
    let Some(entries) = catalog(printer) else { return ExitCode::FAILURE };
    let needle = query.join(" ").to_lowercase();
    let listed: Vec<Listing> = listings(&entries, registry::installed_all())
        .into_iter()
        .filter(|listing| [&listing.id, &listing.name, &listing.description].iter().any(|text| text.to_lowercase().contains(&needle)))
        .collect();
    if listed.is_empty() {
        printer.failed(format!("No agent matches {}", query.join(" ")));
        return ExitCode::FAILURE;
    }
    printer.agents(&listed);
    printer.blank();
    printer.hint("Install one with", format!("{CLIENT_NAME} agent install <agent>"));
    ExitCode::SUCCESS
}

fn install_entry(printer: &Printer, entry: &Entry) -> Option<Launch> {
    printer.line(vec![Span::new(format!("Installing {} {}…", entry.name, entry.version), SECONDARY)]);
    match entry.install() {
        Ok(launch) => {
            printer.done(format!("{} {} is ready · {CLIENT_NAME} {}", launch.name, entry.version, launch.id));
            Some(launch)
        }
        Err(error) => {
            printer.failed(format!("{}: {error:#}", entry.name));
            None
        }
    }
}

fn install_id(printer: &Printer, entries: &[Entry], id: &str) -> Option<Launch> {
    let Some(entry) = entries.iter().find(|entry| entry.id == id) else {
        printer.failed(format!("{id} is not in the ACP registry"));
        printer.hint("Browse it with", format!("{CLIENT_NAME} agent search"));
        return None;
    };
    if let Some(missing) = entry.missing() {
        printer.failed(format!("{} {missing}", entry.name));
        return None;
    }
    match registry::installed(id).filter(|launch| !entry.outdated(launch)) {
        Some(launch) => {
            printer.done(format!("{} {} is already installed", entry.name, entry.version));
            Some(launch)
        }
        None => install_entry(printer, entry),
    }
}

pub fn install(printer: &Printer, ids: &[String]) -> ExitCode {
    let Some(entries) = catalog(printer) else { return ExitCode::FAILURE };
    let installed: Vec<Option<Launch>> = ids.iter().map(|id| install_id(printer, &entries, id)).collect();
    if installed.iter().all(Option::is_some) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

pub fn ensure(printer: &Printer, id: &str) -> Option<Launch> {
    registry::installed(id).or_else(|| install_id(printer, &catalog(printer)?, id))
}

pub fn update(printer: &Printer, ids: &[String]) -> ExitCode {
    let installed: Vec<Launch> =
        registry::installed_all().into_iter().filter(|launch| ids.is_empty() || ids.contains(&launch.id)).collect();
    if installed.is_empty() {
        printer.failed(if ids.is_empty() { "No agents installed".to_owned() } else { format!("{} is not installed", ids.join(", ")) });
        return ExitCode::FAILURE;
    }
    let Some(entries) = catalog(printer) else { return ExitCode::FAILURE };
    let mut ok = true;
    for listing in installed_listings(&entries, installed) {
        match (&listing.entry, listing.outdated()) {
            (None, _) => printer.failed(format!("{} is no longer in the ACP registry", listing.name)),
            (Some(_), Some(entry)) => ok &= install_entry(printer, entry).is_some(),
            (Some(entry), None) => printer.done(format!("{} {} is up to date", listing.name, entry.version)),
        }
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

pub fn remove(printer: &Printer, ids: &[String]) -> ExitCode {
    let mut ok = true;
    for id in ids {
        let name = registry::installed(id).map_or_else(|| id.clone(), |launch| launch.name);
        match registry::remove(id) {
            Ok(()) => printer.done(format!("Removed {name}")),
            Err(error) => {
                printer.failed(format!("{error:#}"));
                ok = false;
            }
        }
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

pub fn add(printer: &Printer, name: &str, command: Vec<String>, env: Variables) -> ExitCode {
    match registry::add(name, command, env) {
        Ok(launch) => {
            printer.done(format!("Added {}", launch.name));
            printer.hint("Open it with", format!("{CLIENT_NAME} {}", launch.id));
            ExitCode::SUCCESS
        }
        Err(error) => {
            printer.failed(format!("{error:#}"));
            ExitCode::FAILURE
        }
    }
}

pub fn list(printer: &Printer) -> ExitCode {
    let installed = registry::installed_all();
    if installed.is_empty() {
        printer.failed("No agents installed".to_owned());
        printer.hint("Browse the registry with", format!("{CLIENT_NAME} agent search"));
        return ExitCode::FAILURE;
    }
    let entries = registry::catalog().unwrap_or_default();
    printer.agents(&installed_listings(&entries, installed));
    ExitCode::SUCCESS
}

pub fn update_self(printer: &Printer) -> ExitCode {
    printer.line(vec![Span::new(format!("Current version: {CLIENT_VERSION}"), SECONDARY)]);
    printer.line(vec![Span::new("Checking for updates…", SECONDARY)]);
    match update::run() {
        Ok(Outcome::Current(version)) => printer.done(format!("{CLIENT_NAME} is up to date ({version})")),
        Ok(Outcome::Updated(version)) => printer.done(format!("Updated {CLIENT_NAME} from {CLIENT_VERSION} to {version}")),
        Err(error) => {
            printer.failed(format!("Could not update: {error:#}"));
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

pub fn result(printer: &Printer, outcome: Result<ExitCode>) -> ExitCode {
    outcome.unwrap_or_else(|error| {
        printer.failed(format!("{error:#}"));
        ExitCode::FAILURE
    })
}
