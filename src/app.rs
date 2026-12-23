use std::collections::{HashMap, HashSet, VecDeque};
use std::iter;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use agent_client_protocol_schema::MaybeUndefined;
use agent_client_protocol_schema::v1::{
    AuthMethod, AvailableCommand, AvailableCommandInput, PermissionOptionId, RequestPermissionOutcome, RequestPermissionRequest, SelectedPermissionOutcome,
    SessionConfigId, SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
    SessionConfigSelectOptions, SessionConfigValueId, SessionId, SessionInfo, SessionModeId, SessionModeState, SessionUpdate, StopReason,
    UsageUpdate,
};
use anyhow::Result;
use crossterm::event::{Event as Input, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use futures_util::StreamExt;
use icu_datetime::NoCalendarFormatter;
use icu_datetime::fieldsets::T;
use icu_datetime::input::Time;
use icu_locale_core::Locale;
use jiff::ZonedDateTime;
use tokio::sync::{mpsc, oneshot};
use tokio::task::spawn_blocking;
use unicode_width::UnicodeWidthStr;
use tokio::time::{Instant as Deadline, interval, sleep_until, timeout};

use crate::acp::{self, Agent, Event, Opened, TerminalLogin, home_relative, session_title};
use crate::chat::{Chat, Item};
use crate::catalog::{self, ADD, DISCOVER, INSTALLED, Listing, listings};
use crate::clipboard;
use crate::config::{self, AUTO_SCROLL, AUTO_UPDATES, COPY_ON_SELECT, Config, FULLSCREEN, SHOW_THINKING, THEME, VERBOSE};
use crate::custom;
use crate::elicit::{Asked, Step};
use crate::ui::panel::{Outcome, Panel};
use crate::files;
use crate::registry::{self, Entry, Launch};
use crate::update;
use crate::ui::command_search;
use crate::ui::dialog::{Choice, Dialog};
use crate::history;
use crate::ui::editor::{Editor, Searched, inserts, prompt_rule, rule};
use crate::ui::menu::{Menu, Suggestion};
use crate::ui::next_step::{self, NextStep};
use crate::ui::screen::{Cursor, Screen, Wipe};
use crate::ui::scroll::{Clicks, Point, Selection, Unit, Wheel};
use crate::ui::settings::{Entry as Setting, Outcome as SettingsOutcome, Page, Settings, Tab as SettingsTab, Value};
use crate::ui::status::{DONE, Mode, Status, VERBS, notice, spinner};
use crate::ui::style::{Role, SECONDARY, SESSION_COLORS, Style, Theme, session_color};
use crate::ui::text::{Line, Span, truncate};
use crate::ui::transcript::{self, View};
use crate::ui::welcome;

const TICK: Duration = Duration::from_millis(120);
const PASTE_MIN: usize = 3;
const EXIT_WINDOW: Duration = Duration::from_secs(2);
const DRIFT: Duration = Duration::from_millis(50);
const DRIFT_LINES: usize = 2;
const DRIFT_LIMIT: usize = 200;
const DIVIDER_ROWS: usize = 2;
const STICKY_LIMIT: usize = 500;
const POINTER: &str = "❯";
const DEFAULT_MODE: &str = "default";
const EFFORT_NOTICE: Duration = Duration::from_secs(10);
const NARROW_SPACE: char = '\u{202f}';
const NAME: &str = "CConnect ACP";
const TITLE_IDLE: &str = "✳";
const TITLE_GLYPHS: [&str; 2] = ["◐", "◑"];
const TITLE_STEP: usize = 960;
const PLACEHOLDER: &str = "Try \"how does <filepath> work?\"";
const AGENT_PLACEHOLDER: &str = "Type /agent to install or open an agent";
const QUEUE_PLACEHOLDER: &str = "Press up to edit queued messages";
const SEARCH_HINT: &str = "ctrl+r to search history";
const SEARCH_LABEL: &str = "search prompts:";
const SEARCH_FAILED: &str = "no matching prompt:";
const NO_AGENT: &str = "No agent open · /agent installs or opens one";
const LOGIN: &str = "/login";
const OPTION: &str = "/option";
const RENAME: &str = "/rename";
const OPTION_TITLE: &str = "Agent settings";
const ON: &str = "on";
const OFF: &str = "off";
const LOGOUT: &str = "/logout";
const COMMANDS: [(&str, &str); 15] = [
    ("/agent", "Open, install, update or remove agents"),
    ("/clear", "Start a new session with empty context"),
    (COLOR, "Set the prompt bar color for this session"),
    ("/config", "Open settings"),
    ("/effort", "Set the model's effort level"),
    ("/exit", "Exit the CLI"),
    (LOGIN, "Sign in to the agent"),
    (LOGOUT, "Sign out of the agent"),
    ("/mode", MODE_TITLE),
    ("/model", "Switch model"),
    (OPTION, "Change a setting the agent offers"),
    (RENAME, "Rename the current conversation"),
    ("/resume", "Resume a previous session"),
    ("/theme", "Change the theme"),
    ("/tui", "Set the terminal UI renderer (classic | fullscreen)"),
];
const TUI: &str = "/tui";
const COLOR: &str = "/color";
const DEFAULT_COLOR: &str = "default";
const RENDERERS: [&str; 2] = ["classic", "fullscreen"];
const MODEL_HINT: &str = "[model]";
const ARGUMENT_COMMANDS: [&str; 5] = [TUI, COLOR, "/model", "/effort", "/mode"];
const AUTO_UPDATES_LABEL: &str = "Auto-updates";
const VERBOSE_LABEL: &str = "Verbose output";
const SHOW_THINKING_LABEL: &str = "Show thinking summaries";
const COPY_ON_SELECT_LABEL: &str = "Copy on select";
const AUTO_SCROLL_LABEL: &str = "Auto-scroll";
const THEME_LABEL: &str = "Theme";
const RENDERER_LABEL: &str = "Terminal UI renderer";
const MODEL_LABEL: &str = "Model";
const EFFORT_LABEL: &str = "Effort";
const MODE_LABEL: &str = "Mode";
const MODEL_TITLE: &str = "Change the model";
const EFFORT_TITLE: &str = "Change the thinking level";
const MODE_TITLE: &str = "Change the session mode";
const MODEL: &str = "model";
const EFFORT: &str = "effort";
const MODE: &str = "mode";
const CONFIG_TAB: usize = 1;
const USD: &str = "USD";
const DISMISSED: &str = "Settings dialog dismissed";

const UPDATING: &str = "Updating agents";
const LOADING_AGENTS: &str = "Loading agents";

pub enum Open {
    New,
    Resume(String),
    Pick,
}

enum Msg {
    Agent(String, Box<Event>),
    Started(Launch, Result<Arc<Agent>, String>),
    Opened(Result<Opened, String>),
    NeedsLogin(Option<Reopen>),
    SignedIn(Result<(), String>),
    LoggedOut(Result<(), String>),
    Renamed(Result<(), String>),
    Turn(Result<StopReason, String>),
    Sessions(Result<Vec<SessionInfo>, String>),
    Catalog(Result<Vec<Entry>, String>),
    Installed(Result<Launch, String>, bool),
    Updated(Vec<Result<Launch, String>>),
    Options(Result<Vec<SessionConfigOption>, String>),
    ModeSet(Result<(), String>),
    Files(Vec<String>),
    SelfUpdated(Option<String>),
}

enum Pending {
    Permission(oneshot::Sender<RequestPermissionOutcome>, Vec<PermissionOptionId>),
    Session(Vec<SessionId>),
    Mode(Vec<SessionModeId>),
    Option(SessionConfigId, Vec<SessionConfigValueId>),
    SignIn(Vec<AuthMethod>),
    Setting(Vec<SessionConfigId>),
    Elicit,
    Theme,
}

enum Reopen {
    New,
    Resume(SessionId),
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Pill,
    Sticky,
    Item(usize),
}

#[derive(Clone, Copy)]
pub struct Fixed {
    pub theme: bool,
    pub screen: bool,
}

#[derive(Default)]
pub struct Chosen {
    pub mode: Option<String>,
    pub options: Vec<(String, String)>,
    pub name: Option<String>,
    pub color: Option<String>,
}

struct Bottom {
    lines: Vec<Line>,
    cursor: Cursor,
    field: Option<(usize, usize)>,
}

impl Chosen {
    fn given(&self) -> bool {
        self.mode.is_some() || !self.options.is_empty()
    }
}

type Origin = Option<(usize, usize)>;

struct Turn {
    started: Instant,
    verb: usize,
}

struct Prompt {
    text: String,
    typed: bool,
}

pub struct App {
    tx: mpsc::UnboundedSender<Msg>,
    reopen: Option<Reopen>,
    handoff: Option<TerminalLogin>,
    asking: Option<Asked>,
    cwd: PathBuf,
    folders: Vec<PathBuf>,
    cwd_label: String,
    screen: Screen,
    agents: HashMap<String, Arc<Agent>>,
    launch: Option<Launch>,
    agent: Option<Arc<Agent>>,
    session: Option<SessionId>,
    open: Open,
    chat: Chat,
    editor: Editor,
    menu: Option<Menu>,
    dialog: Option<(Dialog, Pending)>,
    waiting: VecDeque<(Dialog, Pending)>,
    queue: VecDeque<Prompt>,
    chord: bool,
    turn: Option<Turn>,
    connecting: bool,
    opening: bool,
    replaying: bool,
    installing: Option<String>,
    registry: Vec<Entry>,
    listed: Vec<Listing>,
    panel: Option<Panel>,
    settings: Option<Settings>,
    form: Option<custom::Form>,
    catalog_tab: usize,
    early: Vec<(SessionId, SessionUpdate)>,
    modes: Option<SessionModeState>,
    options: Vec<SessionConfigOption>,
    commands: Vec<AvailableCommand>,
    usage: Option<UsageUpdate>,
    launched: Instant,
    files: Vec<String>,
    expanded: bool,
    top: Option<usize>,
    divider: Option<usize>,
    hover: Option<Target>,
    step_hover: Option<(Range<usize>, NextStep)>,
    step_pressed: Option<NextStep>,
    selection: Option<Selection>,
    wheel: Wheel,
    clicks: Clicks,
    drift: Option<(bool, Deadline, usize)>,
    notice: Option<(String, Deadline)>,
    frame: usize,
    exit_armed: Option<Instant>,
    header_done: bool,
    stable_until: usize,
    stable_lines: Vec<Line>,
    stable_origins: Vec<Origin>,
    stable_blocks: Vec<(usize, usize)>,
    live_lines: Vec<Line>,
    live_origins: Vec<Origin>,
    live_blocks: Vec<(usize, usize)>,
    divider_row: Option<usize>,
    divider_lines: Vec<Line>,
    frame_top: usize,
    frame_rows: usize,
    frame_total: usize,
    frame_sticky: Option<usize>,
    frame_pill: Option<(usize, usize)>,
    frame_menu: Vec<(usize, usize)>,
    frame_field: Option<(usize, usize)>,
    anchor: Option<usize>,
    opened: HashSet<usize>,
    quit: bool,
    updated: Option<String>,
    effort_seen: Option<String>,
    effort_until: Option<Deadline>,
    title: Option<String>,
    name: Option<String>,
    color: Option<Role>,
    images: Vec<PathBuf>,
    fresh: bool,
    fixed: Fixed,
    chosen: Chosen,
    auto_updates: bool,
    copy_on_select: bool,
    auto_scroll: bool,
    verbose: bool,
    show_thinking: bool,
}

#[allow(clippy::too_many_arguments)]
pub async fn run(
    launch: Option<Launch>,
    open: Open,
    cwd: PathBuf,
    folders: Vec<PathBuf>,
    theme: Theme,
    fullscreen: bool,
    config: &Config,
    fixed: Fixed,
    chosen: Chosen,
) -> Result<()> {
    let auto_updates = config.auto_updates;
    let (tx, rx) = mpsc::unbounded_channel();
    let screen = Screen::enter(theme, fullscreen)?;
    let resumed = match &open {
        Open::Resume(id) => Some(id.as_str()),
        _ => None,
    };
    let earlier = history::load(&cwd, resumed);
    let mut app = App {
        tx,
        reopen: None,
        handoff: None,
        asking: None,
        cwd_label: home_relative(&cwd),
        cwd,
        folders,
        screen,
        agents: HashMap::new(),
        launch: None,
        agent: None,
        session: None,
        open,
        chat: Chat::default(),
        editor: Editor::with_history(earlier),
        menu: None,
        dialog: None,
        waiting: VecDeque::new(),
        queue: VecDeque::new(),
        chord: false,
        turn: None,
        connecting: false,
        opening: false,
        replaying: false,
        installing: None,
        registry: Vec::new(),
        listed: Vec::new(),
        panel: None,
        settings: None,
        form: None,
        catalog_tab: if registry::installed_all().is_empty() { DISCOVER } else { INSTALLED },
        early: Vec::new(),
        modes: None,
        options: Vec::new(),
        commands: Vec::new(),
        usage: None,
        launched: Instant::now(),
        files: Vec::new(),
        expanded: false,
        top: None,
        divider: None,
        hover: None,
        step_hover: None,
        step_pressed: None,
        selection: None,
        wheel: Wheel::default(),
        clicks: Clicks::default(),
        drift: None,
        notice: None,
        frame: 0,
        exit_armed: None,
        header_done: false,
        effort_seen: None,
        effort_until: None,
        title: None,
        name: None,
        color: None,
        images: Vec::new(),
        fresh: false,
        fixed,
        chosen,
        auto_updates,
        copy_on_select: config.copy_on_select,
        auto_scroll: config.auto_scroll,
        verbose: config.verbose,
        show_thinking: config.show_thinking,
        stable_until: 0,
        stable_lines: Vec::new(),
        stable_origins: Vec::new(),
        stable_blocks: Vec::new(),
        live_lines: Vec::new(),
        live_origins: Vec::new(),
        live_blocks: Vec::new(),
        divider_row: None,
        divider_lines: Vec::new(),
        frame_top: 0,
        frame_rows: 0,
        frame_total: 0,
        frame_sticky: None,
        frame_pill: None,
        frame_menu: Vec::new(),
        frame_field: None,
        anchor: None,
        opened: HashSet::new(),
        quit: false,
        updated: None,
    };
    app.index_files();
    if auto_updates && !cfg!(debug_assertions) {
        app.send_task(async {
            Msg::SelfUpdated(match blocking(update::run).await {
                Ok(update::Outcome::Updated(version)) => Some(version),
                _ => None,
            })
        });
    }
    match launch {
        Some(launch) => app.start(launch),
        None => app.chat.push(Item::Notice(NO_AGENT.to_owned())),
    }
    let result = app.event_loop(rx).await;
    app.screen.leave()?;
    for agent in app.agents.values() {
        agent.stop().await;
    }
    if let (Some(launch), Some(session)) = (&app.launch, &app.session) {
        let quoted: Vec<String> =
            launch.command.iter().map(|part| if part.contains(' ') { format!("\"{part}\"") } else { part.clone() }).collect();
        let resume = match launch.version {
            Some(_) => format!("cconnect-acp {} --resume {}", launch.id, session.0),
            None => format!("cconnect-acp --resume {} -- {}", session.0, quoted.join(" ")),
        };
        println!("\nResume this session with:\n{resume}");
    }
    result
}

impl App {
    async fn event_loop(&mut self, mut rx: mpsc::UnboundedReceiver<Msg>) -> Result<()> {
        let mut input = EventStream::new();
        let mut tick = interval(TICK);
        self.draw()?;
        while !self.quit {
            if let Some(login) = self.handoff.take() {
                drop(input);
                let outcome = self.hand_over(login);
                input = EventStream::new();
                self.on_message(Msg::SignedIn(outcome));
                self.draw()?;
            }
            tokio::select! {
                event = input.next() => match event {
                    Some(Ok(event)) => {
                        let mut ready = vec![event];
                        while let Ok(Some(Ok(next))) = timeout(Duration::ZERO, input.next()).await {
                            ready.push(next);
                        }
                        for event in coalesced(ready) {
                            self.on_input(event)?;
                        }
                    }
                    Some(Err(error)) => return Err(error.into()),
                    None => break,
                },
                Some(message) = rx.recv() => self.on_message(message),
                _ = tick.tick(), if self.activity().is_some() => self.frame += 1,
                _ = sleep_until(self.effort_until.unwrap_or_else(Deadline::now)), if self.effort_until.is_some() => self.effort_until = None,
                _ = sleep_until(self.drift.map_or_else(Deadline::now, |(_, at, _)| at)), if self.drift.is_some() => self.drift_step(),
                _ = sleep_until(self.notice.as_ref().map_or_else(Deadline::now, |(_, at)| *at)), if self.notice.is_some() => self.notice = None,
            }
            while let Ok(message) = rx.try_recv() {
                self.on_message(message);
            }
            if !self.quit {
                self.draw()?;
            }
        }
        Ok(())
    }

    fn agent_name(&self) -> String {
        let info = self.agent.as_ref().and_then(|agent| agent.info.agent_info.as_ref());
        let registry = self.launch.as_ref().filter(|launch| !launch.passed).map(|launch| launch.name.clone());
        info.and_then(|info| info.title.clone())
            .or(registry)
            .or_else(|| info.map(|info| info.name.clone()))
            .or_else(|| self.launch.as_ref().map(|launch| launch.name.clone()))
            .unwrap_or_else(|| "the agent".to_owned())
    }

    fn view(&self, width: usize) -> View<'_> {
        View {
            width,
            cwd: &self.cwd,
            agent: self.agent_name(),
            expanded: self.expanded || self.verbose,
            thinking: self.show_thinking,
            collapsed: self.screen.fullscreen,
            settled: self.turn.is_none() && !self.opening,
            terminals: self.agent.as_ref().map(|agent| agent.terminals.as_ref()),
            opened: &self.opened,
            base: self.stable_until,
        }
    }

    fn toggle(&mut self, (start, count): (usize, usize)) {
        if self.opened.contains(&start) {
            let low = (0..=start).rev().take_while(|index| self.opened.contains(index)).last().unwrap_or(start);
            let high = (start..).take_while(|index| self.opened.contains(index)).last().unwrap_or(start);
            for index in low..=high {
                self.opened.remove(&index);
            }
        } else {
            self.opened.extend(start..start + count);
        }
        let (top, divider) = (self.top.map(|_| self.frame_top), self.divider);
        self.reset(Some(Wipe::Screen));
        self.anchor = top;
        self.divider = divider;
    }

    fn on_mouse(&mut self, mouse: MouseEvent) {
        let (column, row) = (mouse.column as usize, mouse.row as usize);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => self.press(column, row),
            MouseEventKind::Drag(MouseButton::Left) => self.drag(column, row),
            MouseEventKind::Up(MouseButton::Left) => self.release(column, row),
            MouseEventKind::Down(_) => self.clicks.forget(),
            MouseEventKind::Moved => {
                self.hover = self.target(column, row);
                self.step_hover = self.step_at(column, row).map(|step| (self.step_rows(step, row), step.clone()));
                let item = self.frame_menu.iter().find(|(shown, _)| *shown == row).map(|(_, item)| *item);
                if let Some(menu) = self.menu.as_mut() {
                    menu.hover = item;
                }
            }
            MouseEventKind::ScrollUp => self.wheel(-1),
            MouseEventKind::ScrollDown => self.wheel(1),
            _ => {}
        }
    }

    fn target(&self, column: usize, row: usize) -> Option<Target> {
        if let Some((from, size)) = self.frame_pill
            && row + 1 == self.frame_rows
            && (from..from + size).contains(&column)
        {
            return Some(Target::Pill);
        }
        if self.frame_sticky.is_some() && row == 0 {
            return Some(Target::Sticky);
        }
        if row >= self.frame_rows {
            return None;
        }
        let at = self.frame_top + row;
        let (start, _) = self.origin_at(at)?;
        (!self.opened.contains(&start) && !self.line_at(at)?.blank_at(column)).then_some(Target::Item(start))
    }

    fn step_at(&self, column: usize, row: usize) -> Option<&NextStep> {
        let covered = self.frame_menu.iter().any(|(shown, _)| *shown == row);
        let asking = self.dialog.is_some() || self.panel.is_some() || self.settings.is_some() || self.editor.searching().is_some();
        if covered || asking || row >= self.frame_rows || matches!(self.target(column, row), Some(Target::Pill | Target::Sticky)) {
            return None;
        }
        self.line_at(self.frame_top + row)?.step_at(column)
    }

    fn step_rows(&self, step: &NextStep, row: usize) -> Range<usize> {
        let same = |row: &usize| self.line_at(*row).is_some_and(|line| line.spans.iter().any(|span| span.step.as_ref() == Some(step)));
        let at = self.frame_top + row;
        let above = (0..at).rev().take_while(same).count();
        at - above..at + (at..).take_while(same).count()
    }

    fn take_step(&mut self, step: NextStep) {
        match step {
            NextStep::Draft(text) => self.editor.set(format!("{text} ")),
            NextStep::Send(text) => self.deliver(Prompt { text, typed: false }),
        }
        self.refresh_menu();
    }

    fn press(&mut self, column: usize, row: usize) {
        self.step_pressed = self.step_at(column, row).cloned();
        if let Some(&(_, item)) = self.frame_menu.iter().find(|(shown, _)| *shown == row) {
            if let Some(menu) = self.menu.as_mut() {
                menu.pick(item);
            }
            return self.complete(false);
        }
        if let Some(line) = self.frame_field.and_then(|(first, count)| (first..first + count).contains(&row).then(|| row - first)) {
            self.selection = None;
            self.editor.place(line, column, self.screen.width);
            return self.refresh_menu();
        }
        self.selection = None;
        let count = self.clicks.press(column, row);
        if row >= self.frame_rows || matches!(self.target(column, row), Some(Target::Pill | Target::Sticky)) {
            return;
        }
        let Some(base) = self.base_row(self.frame_top + row) else { return };
        let width = self.screen.width.max(1);
        let point = Point { row: base, column };
        self.selection = match count {
            1 => Some(Selection::at(point)),
            2 => self.base_line(base).and_then(|line| line.word_at(column)).map(|(low, high)| {
                let (low, high) = (Point { row: base, column: low }, Point { row: base, column: high });
                Selection::span(low, high, Unit::Word(low, high))
            }),
            _ => Some(Selection::span(Point { row: base, column: 0 }, Point { row: base, column: width - 1 }, Unit::Line(base))),
        };
    }

    fn drag(&mut self, column: usize, row: usize) {
        let Some(mut selection) = self.selection.filter(|selection| selection.dragging) else { return };
        let inside = row.min(self.frame_rows.saturating_sub(1));
        if let Some(base) = self.base_row(self.frame_top + inside) {
            let word = self.base_line(base).and_then(|line| line.word_at(column));
            selection.drag(Point { row: base, column }, word, self.screen.width.max(1));
            self.selection = Some(selection);
        }
        let direction = match row {
            row if row >= self.frame_rows => Some(true),
            0 if self.frame_sticky.is_some() => Some(false),
            _ => None,
        };
        match direction {
            Some(down) if self.drift.is_none_or(|(current, _, _)| current != down) => self.drift = Some((down, Deadline::now(), 0)),
            None => self.drift = None,
            _ => {}
        }
    }

    fn release(&mut self, column: usize, row: usize) {
        self.drift = None;
        match self.selection.as_mut() {
            Some(selection) if selection.focus.is_some() => {
                selection.dragging = false;
                if self.copy_on_select {
                    self.copy_selection(false);
                }
            }
            _ => {
                self.selection = None;
                self.activate(column, row);
            }
        }
    }

    fn activate(&mut self, column: usize, row: usize) {
        match self.target(column, row) {
            Some(Target::Pill) => return self.repin(),
            Some(Target::Sticky) => return self.jump_prompt(),
            _ => {}
        }
        if row >= self.frame_rows {
            return;
        }
        let pressed = self.step_pressed.take();
        if let Some(step) = pressed.filter(|step| self.step_at(column, row) == Some(step)) {
            return self.take_step(step);
        }
        let at = self.frame_top + row;
        if let (Some(origin), Some(_)) = (self.origin_at(at), self.line_at(at).filter(|line| !line.blank_at(column))) {
            self.toggle(origin);
        }
    }

    fn wheel(&mut self, direction: i8) {
        self.selection = None;
        if self.frame_total <= self.frame_rows {
            return;
        }
        match self.wheel.step(direction) {
            0 => {}
            lines if direction < 0 => {
                self.scroll_up(lines);
            }
            lines => {
                self.scroll_down(lines);
            }
        }
    }

    fn max_top(&self) -> usize {
        self.frame_total.saturating_sub(self.frame_rows)
    }

    fn view_start(&self) -> usize {
        let max = self.max_top();
        self.top.map_or(max, |top| top.min(max))
    }

    fn leave_end(&mut self) {
        if self.top.is_none() && self.divider.is_none() {
            self.divider = Some(self.chat.entries.len());
        }
    }

    fn repin(&mut self) {
        self.top = None;
        self.divider = None;
    }

    fn scroll_up(&mut self, lines: usize) -> bool {
        let start = self.view_start();
        if start == 0 {
            return false;
        }
        self.leave_end();
        self.top = Some(start.saturating_sub(lines));
        true
    }

    fn scroll_down(&mut self, lines: usize) -> bool {
        if self.top.is_none() {
            return false;
        }
        let next = self.view_start() + lines;
        if next >= self.max_top() {
            self.repin();
        } else {
            self.top = Some(next);
        }
        true
    }

    fn jump_top(&mut self) {
        self.leave_end();
        self.top = Some(0);
    }

    fn jump_prompt(&mut self) {
        let Some(row) = self.frame_sticky else { return };
        let top = row.saturating_sub(1);
        if top >= self.max_top() {
            self.repin();
        } else {
            self.leave_end();
            self.top = Some(top);
        }
    }

    fn drift_step(&mut self) {
        let Some((down, _, ticks)) = self.drift else { return };
        let dragging = self.selection.is_some_and(|selection| selection.dragging && selection.focus.is_some());
        let moved = dragging && ticks < DRIFT_LIMIT && if down { self.scroll_down(DRIFT_LINES) } else { self.scroll_up(DRIFT_LINES) };
        if !moved {
            self.drift = None;
            return;
        }
        let start = self.view_start();
        let (row, column) = if down {
            ((start + self.frame_rows).min(self.frame_total).saturating_sub(1), self.screen.width.saturating_sub(1))
        } else {
            (start, 0)
        };
        if let (Some(base), Some(focus)) = (self.base_row(row), self.selection.as_mut().and_then(|selection| selection.focus.as_mut())) {
            *focus = Point { row: base, column };
        }
        self.drift = Some((down, Deadline::now() + DRIFT, ticks + 1));
    }

    fn selection_key(&mut self, key: KeyEvent) -> bool {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let command = key.modifiers.contains(KeyModifiers::SUPER);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let (width, rows) = (self.screen.width.max(1), self.stable_lines.len() + self.live_lines.len());
        let Some(selection) = self.selection.as_mut() else { return false };
        match key.code {
            KeyCode::Esc => self.selection = None,
            KeyCode::Char('c' | 'C') if control || command => self.copy_selection(true),
            KeyCode::Left if shift => selection.extend(0, -1, width, rows),
            KeyCode::Right if shift => selection.extend(0, 1, width, rows),
            KeyCode::Up if shift => selection.extend(-1, 0, width, rows),
            KeyCode::Down if shift => selection.extend(1, 0, width, rows),
            KeyCode::Home if shift => selection.extend(0, isize::MIN, width, rows),
            KeyCode::End if shift => selection.extend(0, isize::MAX, width, rows),
            KeyCode::PageUp | KeyCode::PageDown => return false,
            KeyCode::Home | KeyCode::End if control => return false,
            KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down | KeyCode::Home | KeyCode::End if command => return false,
            _ => {
                self.selection = None;
                return false;
            }
        }
        true
    }

    fn copy_selection(&mut self, clear: bool) {
        let text = self.selected_text();
        if clear {
            self.selection = None;
        }
        if text.is_empty() || (!clear && text.trim().is_empty()) {
            return;
        }
        let copied = clipboard::copy(&text);
        self.screen.raw(&copied.sequence);
        self.notice = Some((copied.notice, Deadline::now() + copied.shown));
    }

    fn selected_text(&self) -> String {
        let Some((from, to)) = self.selection.and_then(|selection| selection.range()) else { return String::new() };
        let last_column = self.screen.width.max(1) - 1;
        let mut out: Vec<String> = Vec::new();
        for row in from.row..=to.row {
            let Some(line) = self.base_line(row) else { continue };
            let first = if row == from.row { from.column } else { 0 };
            let first = line.soft.map_or(first, |soft| first.max(soft.start));
            let mut text = line.text_between(first, if row == to.row { to.column } else { last_column });
            if !self.base_line(row + 1).is_some_and(|next| next.soft.is_some()) {
                text.truncate(text.trim_end().len());
            }
            match (line.soft, out.last_mut()) {
                (Some(soft), Some(previous)) if row > from.row => {
                    if soft.gap {
                        previous.push(' ');
                    }
                    previous.push_str(&text);
                }
                _ => out.push(text),
            }
        }
        out.join("\n")
    }

    fn base_row(&self, row: usize) -> Option<usize> {
        match self.divider_row {
            Some(at) if row >= at + DIVIDER_ROWS => Some(row - DIVIDER_ROWS),
            Some(at) if row >= at => None,
            _ => Some(row),
        }
    }

    fn shown_row(&self, base: usize) -> usize {
        base + if self.divider_row.is_some_and(|at| base >= at) { DIVIDER_ROWS } else { 0 }
    }

    fn base_line(&self, row: usize) -> Option<&Line> {
        self.stable_lines.get(row).or_else(|| self.live_lines.get(row.checked_sub(self.stable_lines.len())?))
    }

    fn line_at(&self, row: usize) -> Option<&Line> {
        match self.base_row(row) {
            Some(base) => self.base_line(base),
            None => self.divider_lines.get(row - self.divider_row?),
        }
    }

    fn origin_at(&self, row: usize) -> Origin {
        let base = self.base_row(row)?;
        match self.stable_origins.get(base) {
            Some(origin) => *origin,
            None => self.live_origins.get(base - self.stable_origins.len()).copied().flatten(),
        }
    }

    fn unseen(&self, from: usize) -> usize {
        let mut count = 0;
        let mut inside = false;
        for entry in self.chat.entries.iter().skip(from) {
            match &entry.item {
                Item::Agent(text) if !text.trim().is_empty() => {
                    count += usize::from(!inside);
                    inside = true;
                }
                Item::Thought(_) => {}
                _ => inside = false,
            }
        }
        count
    }

    fn sticky(&self, start: usize) -> Option<(usize, String)> {
        self.stable_blocks.iter().chain(&self.live_blocks).rev().find_map(|(entry, row)| {
            let Item::User(text) = &self.chat.entries.get(*entry)?.item else { return None };
            let row = self.shown_row(row + 1);
            (row <= start).then(|| sticky_text(text)).flatten().map(|text| (row, text))
        })
    }

    fn paint_row(&self, row: usize, selected: Option<(Point, Point)>, width: usize) -> Line {
        let Some(mut line) = self.line_at(row).cloned() else { return Line::blank() };
        if let (Some(Target::Item(hovered)), Some((start, _))) = (self.hover, self.origin_at(row))
            && hovered == start
            && !self.opened.contains(&start)
        {
            line = line.brightened();
        }
        if let Some((_, step)) = self.step_hover.as_ref().filter(|(rows, _)| rows.contains(&row)) {
            line = next_step::pointed(line, step);
        }
        if let (Some((from, to)), Some(base)) = (selected, self.base_row(row))
            && (from.row..=to.row).contains(&base)
        {
            let first = if base == from.row { from.column } else { 0 };
            let last = if base == to.row { to.column } else { width.saturating_sub(1) };
            line = line.highlighted(first, last, width, Role::SelectionBg);
        }
        line
    }

    fn pill(&self) -> Vec<Span> {
        let count = self.divider.map_or(0, |entry| self.unseen(entry));
        let label = match count {
            0 => "Jump to bottom".to_owned(),
            count => format!("{count} new {}", plural(count, "message")),
        };
        let background = if self.hover == Some(Target::Pill) { Role::UserMessageBackgroundHover } else { Role::UserMessageBackground };
        vec![Span::new(format!(" {label} (ctrl+end) ↓ "), Style::new().fg(Role::Text).bg(background))]
    }

    fn activity(&self) -> Option<String> {
        if let Some(turn) = &self.turn {
            return Some(VERBS[turn.verb].to_owned());
        }
        if let Some(work) = &self.installing {
            return Some(work.clone());
        }
        if self.connecting {
            return Some(format!("Starting {}", self.agent_name()));
        }
        let replayed = self.replaying && !self.chat.entries.is_empty();
        (self.opening && !replayed).then(|| if self.replaying { "Loading session" } else { "Opening session" }.to_owned())
    }

    fn reset(&mut self, wipe: Option<Wipe>) {
        self.stable_until = 0;
        self.stable_lines.clear();
        self.stable_origins.clear();
        self.stable_blocks.clear();
        self.selection = None;
        self.hover = None;
        self.repin();
        self.header_done = false;
        if let Some(wipe) = wipe {
            self.screen.reset(wipe);
        }
    }

    fn fresh_chat(&mut self) {
        self.chat.clear();
        self.opened.clear();
        self.title = None;
        self.name = None;
        self.color = None;
        self.images.clear();
        self.fresh = false;
        self.session = None;
        self.modes = None;
        self.options.clear();
        self.commands.clear();
        self.usage = None;
        self.early.clear();
        let wipe = self.header_done.then_some(Wipe::History);
        self.reset(wipe);
    }

    fn send_task<F>(&self, task: F)
    where
        F: Future<Output = Msg> + Send + 'static,
    {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(task.await);
        });
    }

    fn index_files(&self) {
        let cwd = self.cwd.clone();
        self.send_task(async move { Msg::Files(spawn_blocking(move || files::list(&cwd)).await.unwrap_or_default()) });
    }

    fn fetch_catalog(&mut self) {
        self.installing = Some(LOADING_AGENTS.to_owned());
        self.send_task(async move { Msg::Catalog(blocking(registry::catalog).await) });
    }

    fn install(&mut self, entry: Entry, open: bool) {
        self.installing = Some(format!("Installing {}", entry.name));
        self.send_task(async move { Msg::Installed(blocking(move || entry.install()).await, open) });
    }

    fn install_many(&mut self, entries: Vec<Entry>, work: String) {
        self.installing = Some(work);
        self.panel = None;
        self.send_task(async move {
            let mut results = Vec::new();
            for entry in entries {
                results.push(blocking(move || entry.install()).await);
            }
            Msg::Updated(results)
        });
    }

    fn show_catalog(&mut self) {
        self.listed = listings(&self.registry, registry::installed_all());
        let current = self.launch.as_ref().map(|launch| launch.id.as_str());
        self.menu = None;
        self.form = None;
        self.panel = Some(catalog::panel(&self.listed, current, self.catalog_tab));
    }

    fn listing(&self, id: &str) -> Option<&Listing> {
        self.listed.iter().find(|listing| listing.id == id)
    }

    fn in_use(&self, id: &str) -> bool {
        self.launch.as_ref().is_some_and(|launch| launch.id == id)
    }

    fn form_key(&mut self, key: KeyEvent) {
        let Some(form) = self.form.as_mut() else { return };
        match form.key(key) {
            custom::Outcome::Stay => {}
            custom::Outcome::Back => self.form = None,
            custom::Outcome::Added(launch) => {
                self.form = None;
                self.chat.push(Item::Info(format!("Added {}", launch.name)));
                self.catalog_tab = INSTALLED;
                self.show_catalog();
            }
        }
    }

    fn panel_key(&mut self, key: KeyEvent) {
        if self.form.is_some() {
            self.form_key(key);
            return;
        }
        let Some(panel) = self.panel.as_mut() else { return };
        let outcome = panel.key(key);
        self.catalog_tab = panel.tab;
        match outcome {
            Outcome::Stay => {}
            Outcome::Close => self.panel = None,
            Outcome::Enter(id) if id == ADD => self.form = Some(custom::Form::new()),
            Outcome::Enter(id) => self.catalog_enter(&id),
            Outcome::Letter(letter, id) if self.catalog_tab == INSTALLED => self.catalog_letter(letter, &id),
            Outcome::Letter(..) => {}
        }
    }

    fn catalog_enter(&mut self, id: &str) {
        let checked = self.panel.as_ref().map(Panel::checked).unwrap_or_default();
        if self.catalog_tab == DISCOVER && !checked.is_empty() {
            let entries: Vec<Entry> =
                checked.iter().filter_map(|id| self.listing(id)?.entry.clone()).filter(Entry::runnable).collect();
            let work = match entries.as_slice() {
                [entry] => format!("Installing {}", entry.name),
                many => format!("Installing {} agents", many.len()),
            };
            self.install_many(entries, work);
            return;
        }
        let Some(listing) = self.listing(id) else { return };
        let (installed, entry) = (listing.installed.clone(), listing.entry.clone());
        match (installed, entry) {
            _ if self.in_use(id) => self.panel = None,
            (Some(launch), _) => {
                self.panel = None;
                self.start(launch);
            }
            (None, Some(entry)) => match entry.missing() {
                Some(missing) => self.chat.push(Item::Info(format!("{} {missing}", entry.name))),
                None => {
                    self.panel = None;
                    self.install(entry, true);
                }
            },
            (None, None) => {}
        }
    }

    fn catalog_letter(&mut self, letter: char, id: &str) {
        let Some(listing) = self.listing(id) else { return };
        let (name, outdated) = (listing.name.clone(), listing.outdated().cloned());
        let every: Vec<Entry> = self.listed.iter().filter_map(Listing::outdated).cloned().collect();
        match letter {
            'u' => match outdated {
                Some(entry) => self.install_many(vec![entry], format!("Updating {name}")),
                None => self.chat.push(Item::Info(format!("{name} is up to date"))),
            },
            'a' if every.is_empty() => self.chat.push(Item::Info("Every agent is up to date".to_owned())),
            'a' => self.install_many(every, UPDATING.to_owned()),
            'r' if self.in_use(id) => self.chat.push(Item::Info(format!("{name} is open, switch to another agent to remove it"))),
            'r' => {
                if let Some(agent) = self.agents.remove(id) {
                    tokio::spawn(async move { agent.stop().await });
                }
                match registry::remove(id) {
                    Ok(()) => self.chat.push(Item::Info(format!("Removed {name}"))),
                    Err(error) => self.chat.push(Item::Failure(described(error))),
                }
                self.show_catalog();
            }
            _ => {}
        }
    }

    fn start(&mut self, launch: Launch) {
        self.fresh_chat();
        self.agent = None;
        if !launch.passed {
            config::save(config::AGENT, &launch.id);
        }
        self.launch = Some(launch.clone());
        if let Some(agent) = self.agents.get(&launch.id).cloned() {
            self.attach(agent);
            return;
        }
        self.connecting = true;
        let (events, mut received) = mpsc::unbounded_channel();
        let forward = self.tx.clone();
        let key = launch.id.clone();
        tokio::spawn(async move {
            while let Some(event) = received.recv().await {
                if forward.send(Msg::Agent(key.clone(), Box::new(event))).is_err() {
                    break;
                }
            }
        });
        let cwd = self.cwd.clone();
        let folders = self.folders.clone();
        self.send_task(async move {
            let started = Agent::start(&launch.command, &cwd, &folders, &launch.env, events).await;
            Msg::Started(launch, started.map_err(described))
        });
    }

    fn attach(&mut self, agent: Arc<Agent>) {
        self.agent = Some(agent);
        match std::mem::replace(&mut self.open, Open::New) {
            Open::New => self.open_session(None),
            Open::Resume(id) => self.open_session(Some(SessionId::new(id))),
            Open::Pick => self.list_sessions(),
        }
    }

    fn open_session(&mut self, resume: Option<SessionId>) {
        let Some(agent) = self.agent.clone() else { return };
        self.fresh_chat();
        self.name = self.chosen.name.take();
        self.color = self.chosen.color.take().as_deref().and_then(session_color);
        let defaults = config::load_defaults(&self.defaults_key());
        self.commands = defaults.commands;
        let Some(id) = resume else {
            if !self.chosen.given() {
                self.modes = defaults.modes;
                self.options = defaults.options;
            }
            self.fresh = true;
            return;
        };
        self.opening = true;
        self.replaying = true;
        self.session = Some(id.clone());
        let cwd = self.cwd.clone();
        self.send_task(async move {
            match agent.open_session(id.clone(), &cwd).await {
                Err(error) if acp::needs_login(&error) => Msg::NeedsLogin(Some(Reopen::Resume(id))),
                result => Msg::Opened(result.map_err(described)),
            }
        });
    }

    fn create_session(&mut self) {
        let Some(agent) = self.agent.clone() else { return };
        self.opening = true;
        let cwd = self.cwd.clone();
        self.send_task(async move {
            match agent.new_session(&cwd).await {
                Err(error) if acp::needs_login(&error) => Msg::NeedsLogin(Some(Reopen::New)),
                result => Msg::Opened(result.map_err(described)),
            }
        });
    }

    fn defaults_key(&self) -> String {
        let info = self.agent.as_ref().and_then(|agent| agent.info.agent_info.as_ref());
        info.map(|info| info.name.clone()).or_else(|| self.launch.as_ref().map(|launch| launch.id.clone())).unwrap_or_default()
    }

    fn apply_chosen(&mut self) {
        if let Some(wanted) = self.chosen.mode.clone() {
            let offered = self.modes.as_ref().filter(|modes| modes.available_modes.iter().any(|mode| mode.id.0.as_ref() == wanted));
            match offered {
                Some(modes) if modes.current_mode_id.0.as_ref() != wanted => self.set_mode(SessionModeId::new(wanted)),
                Some(_) => {}
                None => {
                    let option = self.option(&SessionConfigOptionCategory::Mode).map(|option| option.id.0.to_string());
                    if let Some(id) = option {
                        self.chosen.options.push((id, wanted));
                    }
                }
            }
        }
        for (id, value) in self.chosen.options.clone() {
            let Some(option) = self.options.iter().find(|option| option.id.0.as_ref() == id) else { continue };
            if let SessionConfigKind::Boolean(flag) = &option.kind {
                let wanted = matches!(value.as_str(), "true" | ON);
                if flag.current_value != wanted {
                    self.set_flag(option.id.clone(), wanted);
                }
                continue;
            }
            let offered = choices(option).iter().any(|choice| choice.value.0.as_ref() == value);
            let differs = current(option).is_none_or(|(_, choice, _)| choice.value.0.as_ref() != value);
            if offered && differs {
                self.set_option(option.id.clone(), SessionConfigValueId::new(value));
            }
        }
    }

    fn save_defaults(&self) {
        let key = self.defaults_key();
        let kept = config::load_defaults(&key);
        let (modes, options) = if self.chosen.given() { (kept.modes, kept.options) } else { (self.modes.clone(), self.options.clone()) };
        let commands = if self.commands.is_empty() { kept.commands } else { self.commands.clone() };
        config::save_defaults(&key, &config::Defaults { modes, options, commands });
    }

    fn list_sessions(&mut self) {
        let Some(agent) = self.agent.clone() else { return };
        if !agent.can_list() {
            self.chat.push(Item::Info(format!("{} cannot list its sessions", self.agent_name())));
            if self.session.is_none() {
                self.open_session(None);
            }
            return;
        }
        let cwd = self.cwd.clone();
        self.send_task(async move { Msg::Sessions(agent.sessions(&cwd).await.map_err(described)) });
    }

    fn on_message(&mut self, message: Msg) {
        match message {
            Msg::Agent(key, event) => self.on_agent(key, *event),
            Msg::Started(launch, result) => {
                if self.launch.as_ref().map(|current| &current.id) != Some(&launch.id) {
                    if let Ok(agent) = result {
                        self.agents.insert(launch.id, agent);
                    }
                    return;
                }
                self.connecting = false;
                match result {
                    Ok(agent) => {
                        self.agents.insert(launch.id, agent.clone());
                        self.attach(agent);
                    }
                    Err(error) => self.chat.push(Item::Failure(format!("{} could not start: {error}", launch.name))),
                }
            }
            Msg::Opened(result) => {
                self.opening = false;
                self.replaying = false;
                self.chat.seal();
                match result {
                    Ok(opened) => {
                        let wanted = std::mem::take(&mut self.fresh).then(|| (self.modes.take(), std::mem::take(&mut self.options)));
                        self.session = Some(opened.session_id.clone());
                        self.modes = opened.modes;
                        self.options = opened.options;
                        for (session, update) in std::mem::take(&mut self.early) {
                            if session == opened.session_id {
                                self.apply(update);
                            }
                        }
                        match wanted {
                            Some(_) if self.chosen.given() => self.apply_chosen(),
                            Some((modes, options)) => self.carry(modes, options),
                            None => {}
                        }
                        self.save_defaults();
                        self.flush_queue();
                    }
                    Err(error) => {
                        self.session = None;
                        self.chat.push(Item::Failure(error));
                    }
                }
            }
            Msg::Turn(result) => self.finish(result),
            Msg::NeedsLogin(reopen) => {
                self.opening = false;
                self.replaying = false;
                if self.turn.take().is_some() {
                    self.chat.seal();
                }
                self.reopen = reopen;
                self.pick_sign_in();
            }
            Msg::SignedIn(Ok(())) => {
                self.chat.push(Item::Info(format!("Signed in to {}", self.agent_name())));
                match self.reopen.take() {
                    Some(Reopen::Resume(id)) => self.open_session(Some(id)),
                    Some(Reopen::New) => self.create_session(),
                    None => self.flush_queue(),
                }
            }
            Msg::SignedIn(Err(error)) => self.chat.push(Item::Failure(format!("Could not sign in: {error}"))),
            Msg::Renamed(Ok(())) => {}
            Msg::Renamed(Err(error)) => self.chat.push(Item::Failure(format!("Could not rename the session: {error}"))),
            Msg::LoggedOut(Ok(())) => self.chat.push(Item::Info(format!("Signed out of {}", self.agent_name()))),
            Msg::LoggedOut(Err(error)) => self.chat.push(Item::Failure(format!("Could not sign out: {error}"))),
            Msg::Sessions(Ok(sessions)) if !sessions.is_empty() => {
                let choices = sessions
                    .iter()
                    .map(|info| Choice::new(session_title(info), info.updated_at.as_ref().map(|at| at.replace('T', " ").chars().take(16).collect())))
                    .collect();
                let ids = sessions.into_iter().map(|info| info.session_id).collect();
                self.show(Dialog::pick("Resume a session", choices, None), Pending::Session(ids));
            }
            Msg::Sessions(Ok(_)) => {
                self.chat.push(Item::Info("No sessions to resume".to_owned()));
                if self.session.is_none() {
                    self.open_session(None);
                }
            }
            Msg::Sessions(Err(error)) | Msg::Options(Err(error)) | Msg::ModeSet(Err(error)) => self.chat.push(Item::Failure(error)),
            Msg::ModeSet(Ok(())) => self.save_defaults(),
            Msg::Catalog(result) => {
                self.installing = None;
                match result {
                    Ok(entries) => self.registry = entries,
                    Err(error) => self.chat.push(Item::Failure(format!("Could not read the agent registry: {error}"))),
                }
                self.show_catalog();
            }
            Msg::Installed(result, open) => {
                self.installing = None;
                match (result, open) {
                    (Ok(launch), true) => self.start(launch),
                    (result, false) => {
                        self.report_update(result);
                        self.show_catalog();
                    }
                    (Err(error), true) => self.chat.push(Item::Failure(error)),
                }
            }
            Msg::Updated(results) => {
                self.installing = None;
                for result in results {
                    self.report_update(result);
                }
                self.show_catalog();
            }
            Msg::Options(Ok(options)) => {
                self.options = options;
                self.save_defaults();
            }
            Msg::Files(files) => self.files = files,
            Msg::SelfUpdated(version) => self.updated = version.or(self.updated.take()),
        }
    }

    fn report_update(&mut self, result: Result<Launch, String>) {
        match result {
            Ok(launch) => {
                let version = launch.version.unwrap_or_default();
                let reopen = if self.launch.as_ref().is_some_and(|current| current.id == launch.id) {
                    ", in use from the next time it opens"
                } else {
                    ""
                };
                self.chat.push(Item::Info(format!("Updated {} to {version}{reopen}", launch.name)));
            }
            Err(error) => self.chat.push(Item::Failure(error)),
        }
    }

    fn on_agent(&mut self, key: String, event: Event) {
        let current = self.launch.as_ref().is_some_and(|launch| launch.id == key);
        match event {
            Event::Update(session, update) => {
                if !current {
                    return;
                }
                if self.session.as_ref() == Some(&session) {
                    self.apply(update);
                } else if self.opening {
                    self.early.push((session, update));
                }
            }
            Event::Permission(request, reply) => {
                if current {
                    self.ask(request, reply);
                } else {
                    let _ = reply.send(RequestPermissionOutcome::Cancelled);
                }
            }
            Event::Elicit(request, reply) => {
                if current
                    && self.asking.is_none()
                    && let Some(asked) = Asked::new(request, reply)
                {
                    let dialog = asked.dialog();
                    self.asking = Some(asked);
                    self.show(dialog, Pending::Elicit);
                }
            }
            Event::Closed => {
                self.agents.remove(&key);
                if current {
                    self.chat.push(Item::Failure(format!("{} exited", self.agent_name())));
                    self.agent = None;
                    self.session = None;
                    self.turn = None;
                    self.opening = false;
                    self.connecting = false;
                }
            }
        }
    }

    fn apply(&mut self, update: SessionUpdate) {
        match update {
            SessionUpdate::AvailableCommandsUpdate(update) => {
                self.commands = update.available_commands;
                self.save_defaults();
            }
            SessionUpdate::CurrentModeUpdate(update) => {
                if let Some(modes) = &mut self.modes {
                    modes.current_mode_id = update.current_mode_id;
                }
            }
            SessionUpdate::ConfigOptionUpdate(update) => self.options = update.config_options,
            SessionUpdate::SessionInfoUpdate(update) => match update.title {
                MaybeUndefined::Value(title) => self.title = Some(title),
                MaybeUndefined::Null => self.title = None,
                MaybeUndefined::Undefined => {}
            },
            SessionUpdate::UsageUpdate(usage) if usage.size > 0 => self.usage = Some(usage),
            update => {
                self.chat.apply(update, self.replaying);
            }
        }
    }

    fn ask(&mut self, request: RequestPermissionRequest, reply: oneshot::Sender<RequestPermissionOutcome>) {
        let call = self.chat.resolve(&request.tool_call);
        let permission = transcript::permission(&call, &self.view(self.screen.width));
        let choices = request.options.iter().map(|option| Choice::new(option.name.clone(), None)).collect();
        let ids = request.options.into_iter().map(|option| option.option_id).collect();
        let mut dialog = Dialog::new(permission.title, choices, "esc to cancel");
        dialog.subtitle = permission.subtitle;
        dialog.body = permission.body;
        dialog.question = Some("Do you want to proceed?".to_owned());
        self.show(dialog, Pending::Permission(reply, ids));
    }

    fn show(&mut self, dialog: Dialog, pending: Pending) {
        self.menu = None;
        if self.dialog.is_some() {
            self.waiting.push_back((dialog, pending));
        } else {
            self.dialog = Some((dialog, pending));
        }
    }

    fn close_dialog(&mut self) -> Option<(Dialog, Pending)> {
        let closed = self.dialog.take();
        self.dialog = self.waiting.pop_front();
        closed
    }

    fn choose(&mut self) {
        let Some((dialog, pending)) = self.close_dialog() else { return };
        let index = dialog.selected;
        match pending {
            Pending::Permission(reply, ids) => {
                if let Some(id) = ids.into_iter().nth(index) {
                    let _ = reply.send(RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id)));
                }
            }
            Pending::Session(ids) => {
                if let Some(id) = ids.into_iter().nth(index) {
                    self.open_session(Some(id));
                }
            }
            Pending::Mode(ids) => {
                if let Some(id) = ids.into_iter().nth(index) {
                    self.set_mode(id);
                }
            }
            Pending::Option(option, values) => {
                if let Some(value) = values.into_iter().nth(index) {
                    self.set_option(option, value);
                }
            }
            Pending::Elicit => {
                if let Some(asked) = self.asking.as_mut() {
                    match asked.answer(&dialog) {
                        Step::Ask(next) => {
                            if let Some(queued) = self.dialog.take() {
                                self.waiting.push_front(queued);
                            }
                            self.dialog = Some((*next, Pending::Elicit));
                        }
                        Step::Done => self.asking = None,
                    }
                }
            }
            Pending::Setting(ids) => {
                if let Some(id) = ids.into_iter().nth(index) {
                    self.change_option(id);
                }
            }
            Pending::SignIn(methods) => {
                if let Some(method) = methods.into_iter().nth(index) {
                    self.sign_in(method);
                }
            }
            Pending::Theme => {
                if let Some(theme) = Theme::ALL.get(index).copied() {
                    self.screen.theme = theme;
                    config::save(THEME, theme);
                    self.reset(Some(Wipe::Screen));
                }
            }
        }
        self.refresh_settings();
    }

    fn pick_sign_in(&mut self) {
        let methods = self.agent.as_ref().map(|agent| agent.sign_ins().to_vec()).unwrap_or_default();
        if methods.is_empty() {
            self.chat.push(Item::Failure(format!("{} asks to sign in but offers no way to do it", self.agent_name())));
            return;
        }
        let choices = methods
            .iter()
            .map(|method| match method {
                AuthMethod::Terminal(method) => Choice::new(method.name.clone(), method.description.clone()),
                AuthMethod::Agent(method) => Choice::new(method.name.clone(), method.description.clone()),
                _ => Choice::new(String::new(), None),
            })
            .collect();
        self.show(Dialog::pick(format!("Sign in to {}", self.agent_name()), choices, None), Pending::SignIn(methods));
    }

    fn sign_in(&mut self, method: AuthMethod) {
        let Some(agent) = self.agent.clone() else { return };
        if let Some(login) = acp::legacy_terminal_login(&method) {
            self.handoff = Some(login);
            return;
        }
        match method {
            AuthMethod::Terminal(method) => {
                let Some(launch) = self.launch.as_ref() else { return };
                let command = launch.command.iter().cloned().chain(method.args).collect();
                let env = launch.env.iter().cloned().chain(method.env).collect();
                self.handoff = Some(TerminalLogin { command, env });
            }
            AuthMethod::Agent(method) => {
                self.chat.push(Item::Info(format!("Signing in with {}…", method.name)));
                self.send_task(async move { Msg::SignedIn(agent.authenticate(method.id).await.map_err(described)) });
            }
            _ => self.chat.push(Item::Failure("This way of signing in is not supported".to_owned())),
        }
    }

    fn hand_over(&mut self, login: TerminalLogin) -> Result<(), String> {
        let Some((program, args)) = login.command.split_first() else { return Err("the agent gave no command to sign in".to_owned()) };
        self.screen.leave().map_err(described)?;
        println!("Signing in to {}. Follow the steps below; this session comes back when they finish.\n", self.agent_name());
        let ran = std::process::Command::new(program).args(args).envs(login.env).current_dir(&self.cwd).status();
        let resumed = self.screen.resume();
        self.reset(Some(Wipe::Screen));
        resumed.map_err(described)?;
        match ran {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!("the sign-in ended with {status}")),
            Err(error) => Err(error.to_string()),
        }
    }

    fn rename(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            self.chat.push(Item::Info(format!("Usage: {RENAME} <name>")));
            return;
        }
        self.name = Some(name.to_owned());
        self.chat.push(Item::Info(format!("Session renamed to: {name}")));
        let (Some(agent), Some(session)) = (self.agent.clone(), self.session.clone()) else { return };
        if !agent.can_set_title() {
            return;
        }
        let title = name.to_owned();
        self.send_task(async move { Msg::Renamed(agent.set_title(session, title).await.map_err(described)) });
    }

    fn log_out(&mut self) {
        let Some(agent) = self.agent.clone() else { return };
        self.send_task(async move { Msg::LoggedOut(agent.logout().await.map_err(described)) });
    }

    fn renderer(&self) -> &'static str {
        RENDERERS[usize::from(self.screen.fullscreen)]
    }

    fn pick_theme(&mut self) {
        let choices = Theme::ALL.iter().map(|theme| Choice::new(theme.label().to_owned(), None)).collect();
        let current = Theme::ALL.iter().position(|theme| *theme == self.screen.theme);
        self.show(Dialog::pick("Theme", choices, current), Pending::Theme);
    }

    fn show_config(&mut self) {
        self.settings = Some(Settings::new(self.settings_tabs(), CONFIG_TAB));
    }

    fn close_settings(&mut self) {
        self.settings = None;
        self.chat.push(Item::Info(DISMISSED.to_owned()));
    }

    fn refresh_settings(&mut self) {
        if self.settings.is_some() {
            let tabs = self.settings_tabs();
            if let Some(settings) = self.settings.as_mut() {
                settings.refresh(tabs);
            }
        }
    }

    fn settings_tabs(&self) -> Vec<SettingsTab> {
        let mut status = vec![("Version".to_owned(), env!("CARGO_PKG_VERSION").to_owned())];
        if self.launch.is_some() {
            status.push(("Agent".to_owned(), self.agent_label()));
        }
        if let Some(title) = &self.title {
            status.push(("Session name".to_owned(), title.clone()));
        }
        if let Some(session) = &self.session {
            status.push(("Session ID".to_owned(), session.0.to_string()));
        }
        status.push(("cwd".to_owned(), self.cwd.display().to_string()));
        if let Some(model) = self.model_name() {
            status.push(("Model".to_owned(), model));
        }
        if let Some(mode) = self.mode() {
            status.push(("Mode".to_owned(), mode.name.to_owned()));
        }
        let pick = |category: &SessionConfigOptionCategory| self.option(category).and_then(current).map(|(_, choice, _)| choice.name.clone());
        let setting = |id, label: &str, value| Setting { id, label: label.to_owned(), value };
        let mut entries = vec![
            setting(VERBOSE, VERBOSE_LABEL, Value::Toggle(self.verbose)),
            setting(SHOW_THINKING, SHOW_THINKING_LABEL, Value::Toggle(self.show_thinking)),
        ];
        if self.screen.fullscreen {
            entries.push(setting(COPY_ON_SELECT, COPY_ON_SELECT_LABEL, Value::Toggle(self.copy_on_select)));
            entries.push(setting(AUTO_SCROLL, AUTO_SCROLL_LABEL, Value::Toggle(self.auto_scroll)));
        }
        entries.push(setting(AUTO_UPDATES, AUTO_UPDATES_LABEL, Value::Toggle(self.auto_updates)));
        if !self.fixed.theme {
            entries.push(setting(THEME, THEME_LABEL, Value::Pick(self.screen.theme.label().to_owned())));
        }
        if !self.fixed.screen {
            entries.push(setting(FULLSCREEN, RENDERER_LABEL, Value::Pick(self.renderer().to_owned())));
        }
        if let Some(model) = pick(&SessionConfigOptionCategory::Model) {
            entries.push(setting(MODEL, MODEL_LABEL, Value::Pick(model)));
        }
        if let Some(effort) = pick(&SessionConfigOptionCategory::ThoughtLevel) {
            entries.push(setting(EFFORT, EFFORT_LABEL, Value::Pick(effort)));
        }
        if let Some(mode) = self.mode() {
            entries.push(setting(MODE, MODE_LABEL, Value::Pick(mode.name.to_owned())));
        }
        let mut usage = Vec::new();
        if let Some(cost) = self.usage.as_ref().and_then(|usage| usage.cost.as_ref()) {
            let amount = if cost.currency == USD { format!("${:.4}", cost.amount) } else { format!("{:.4} {}", cost.amount, cost.currency) };
            usage.push(("Total cost".to_owned(), amount));
        }
        usage.push(("Total duration (wall)".to_owned(), transcript::duration(self.launched.elapsed())));
        let context = match &self.usage {
            Some(usage) => format!("{} / {} tokens ({}%)", grouped(usage.used), grouped(usage.size), usage.used.saturating_mul(100) / usage.size.max(1)),
            None => "No data yet".to_owned(),
        };
        usage.push(("Context".to_owned(), context));
        vec![
            SettingsTab { name: "Status", page: Page::Facts(status) },
            SettingsTab { name: "Config", page: Page::Entries(entries) },
            SettingsTab { name: "Usage", page: Page::Facts(usage) },
        ]
    }

    fn change_setting(&mut self, id: &str) {
        match id {
            VERBOSE => {
                self.verbose = !self.verbose;
                config::save(VERBOSE, self.verbose);
                self.reset(Some(Wipe::Screen));
            }
            SHOW_THINKING => {
                self.show_thinking = !self.show_thinking;
                config::save(SHOW_THINKING, self.show_thinking);
                self.reset(Some(Wipe::Screen));
            }
            COPY_ON_SELECT => {
                self.copy_on_select = !self.copy_on_select;
                config::save(COPY_ON_SELECT, self.copy_on_select);
            }
            AUTO_SCROLL => {
                self.auto_scroll = !self.auto_scroll;
                config::save(AUTO_SCROLL, self.auto_scroll);
            }
            AUTO_UPDATES => {
                self.auto_updates = !self.auto_updates;
                config::save(AUTO_UPDATES, self.auto_updates);
            }
            THEME => self.pick_theme(),
            FULLSCREEN => self.set_renderer(RENDERERS[usize::from(!self.screen.fullscreen)]),
            MODEL => self.pick_option(SessionConfigOptionCategory::Model, MODEL_TITLE),
            EFFORT => self.pick_option(SessionConfigOptionCategory::ThoughtLevel, EFFORT_TITLE),
            MODE => self.pick_mode(),
            _ => {}
        }
        self.refresh_settings();
    }

    fn set_renderer(&mut self, wanted: &str) {
        let message = match wanted {
            "" => format!("Current renderer: {}. Usage: /tui <{}>", self.renderer(), RENDERERS.join("|")),
            wanted if !RENDERERS.contains(&wanted) => format!("Unknown renderer \"{wanted}\". Usage: /tui <{}>", RENDERERS.join("|")),
            wanted if wanted == self.renderer() => format!("Already using the {wanted} renderer."),
            wanted => {
                let fullscreen = wanted == RENDERERS[1];
                if self.screen.switch(fullscreen).is_ok() {
                    config::save(FULLSCREEN, fullscreen);
                    self.reset(Some(Wipe::History));
                }
                return;
            }
        };
        self.chat.push(Item::Info(message));
    }

    fn set_color(&mut self, wanted: &str) {
        let wanted = wanted.trim();
        let message = if wanted.is_empty() {
            let (name, role) = SESSION_COLORS[random(SESSION_COLORS.len())];
            self.color = Some(role);
            format!("Session color set to: {name}")
        } else if wanted.eq_ignore_ascii_case(DEFAULT_COLOR) {
            self.color = None;
            "Session color reset to default".to_owned()
        } else if let Some(role) = session_color(wanted) {
            self.color = Some(role);
            format!("Session color set to: {}", wanted.to_lowercase())
        } else {
            format!("\"{wanted}\" isn't an available color. Options: {}", color_names().collect::<Vec<_>>().join(", "))
        };
        self.chat.push(Item::Info(message));
    }

    fn dismiss(&mut self) {
        match self.close_dialog() {
            Some((_, Pending::Permission(reply, _))) => {
                let _ = reply.send(RequestPermissionOutcome::Cancelled);
                self.cancel();
            }
            Some((_, Pending::Session(_))) if self.session.is_none() => self.open_session(None),
            Some((_, Pending::Elicit)) => {
                if let Some(mut asked) = self.asking.take() {
                    asked.cancel();
                }
            }
            _ => {}
        }
    }

    fn submit(&mut self) {
        let text = self.editor.take();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        history::append(&self.cwd, self.session.as_ref().map(|id| id.0.as_ref()), &text);
        let (word, argument) = trimmed.split_once(char::is_whitespace).map_or((trimmed, ""), |(word, rest)| (word, rest.trim()));
        let local = self.local_commands().into_iter().find(|(name, _)| *name == word && (argument.is_empty() || ARGUMENT_COMMANDS.contains(name)));
        if let Some((name, _)) = local {
            self.chat.push(Item::User(trimmed.to_owned()));
            match name {
                TUI => self.set_renderer(&argument.to_lowercase()),
                COLOR => self.set_color(argument),
                RENAME => self.rename(argument),
                name if !argument.is_empty() => self.run_with_argument(name, argument),
                name => self.run_command(name),
            }
            return;
        }
        if self.launch.is_none() && self.installing.is_none() {
            self.editor.set(text);
            self.chat.push(Item::Info(NO_AGENT.to_owned()));
            return;
        }
        self.deliver(Prompt { text, typed: true });
    }

    fn deliver(&mut self, prompt: Prompt) {
        if self.turn.is_some() || self.session.is_none() || self.opening {
            self.queue.push_back(prompt);
            if self.fresh && !self.opening {
                self.create_session();
            }
            return;
        }
        self.send(vec![prompt]);
    }

    fn send(&mut self, prompts: Vec<Prompt>) {
        let (Some(agent), Some(session)) = (self.agent.clone(), self.session.clone()) else {
            self.queue.extend(prompts);
            return;
        };
        let text = joined(&prompts, |_| true);
        let typed = joined(&prompts, |prompt| prompt.typed);
        if !typed.is_empty() {
            self.editor.remember(&typed);
        }
        let mentioned = files::mentioned(&typed, &self.cwd);
        let images: Vec<PathBuf> =
            self.images.iter().enumerate().filter(|(index, _)| typed.contains(&image_mark(index + 1))).map(|(_, path)| path.clone()).collect();
        self.chat.push(Item::User(text.clone()));
        self.turn = Some(Turn { started: Instant::now(), verb: random(VERBS.len()) });
        self.repin();
        self.send_task(async move {
            match agent.prompt(session, text, mentioned, images).await {
                Err(error) if acp::needs_login(&error) => Msg::NeedsLogin(None),
                result => Msg::Turn(result.map(|response| response.stop_reason).map_err(described)),
            }
        });
    }

    fn pasted(&mut self, text: String) -> String {
        let image = files::pasted(&text, &self.cwd)
            .filter(|path| files::image_type(path).is_some() && self.agent.as_ref().is_some_and(|agent| agent.takes_images()));
        match image {
            Some(path) => {
                self.images.push(path);
                image_mark(self.images.len())
            }
            None => text,
        }
    }

    fn flush_queue(&mut self) {
        if self.queue.is_empty() || self.turn.is_some() || self.session.is_none() {
            return;
        }
        let prompts = self.queue.drain(..).collect();
        self.send(prompts);
    }

    fn finish(&mut self, result: Result<StopReason, String>) {
        let Some(turn) = self.turn.take() else { return };
        self.chat.seal();
        match result {
            Ok(StopReason::EndTurn) => {
                self.chat.push(Item::Done { verb: DONE[random(DONE.len())], elapsed: turn.started.elapsed(), at: clock() });
            }
            Ok(StopReason::Cancelled) => self.chat.push(Item::Interrupted),
            Ok(StopReason::MaxTokens) => self.chat.push(Item::Failure("The response reached the token limit".to_owned())),
            Ok(StopReason::MaxTurnRequests) => self.chat.push(Item::Failure("The turn reached its request limit".to_owned())),
            Ok(StopReason::Refusal) => self.chat.push(Item::Failure(format!("{} refused to continue", self.agent_name()))),
            Ok(_) => self.chat.push(Item::Interrupted),
            Err(error) => self.chat.push(Item::Failure(error)),
        }
        self.flush_queue();
    }

    fn cancel(&mut self) {
        let mut kept = VecDeque::new();
        for (dialog, pending) in self.dialog.take().into_iter().chain(self.waiting.drain(..)) {
            match pending {
                Pending::Permission(reply, _) => {
                    let _ = reply.send(RequestPermissionOutcome::Cancelled);
                }
                other => kept.push_back((dialog, other)),
            }
        }
        self.dialog = kept.pop_front();
        self.waiting = kept;
        if let (Some(agent), Some(session), Some(_)) = (&self.agent, &self.session, &self.turn) {
            let _ = agent.cancel(session.clone());
        }
    }

    fn unqueue(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let mut pieces: Vec<String> = self.queue.drain(..).map(|prompt| prompt.text).collect();
        if !self.editor.is_empty() {
            pieces.push(std::mem::take(&mut self.editor.text));
        }
        self.editor.set(pieces.join("\n"));
    }

    fn option(&self, category: &SessionConfigOptionCategory) -> Option<&SessionConfigOption> {
        self.options.iter().find(|option| option.category.as_ref() == Some(category))
    }

    fn model_name(&self) -> Option<String> {
        self.option(&SessionConfigOptionCategory::Model).and_then(current).map(|(_, choice, _)| choice.name.clone())
    }

    fn pick_option(&mut self, category: SessionConfigOptionCategory, title: &str) {
        let Some(option) = self.option(&category) else {
            self.chat.push(Item::Info(format!("{} has no such setting", self.agent_name())));
            return;
        };
        self.pick_values(option.id.clone(), title);
    }

    fn pick_setting(&mut self) {
        let shown = self.options.iter().map(|option| Choice::new(option.name.clone(), Some(setting_value(option)))).collect();
        let ids = self.options.iter().map(|option| option.id.clone()).collect();
        self.show(Dialog::pick(OPTION_TITLE, shown, None), Pending::Setting(ids));
    }

    fn change_option(&mut self, id: SessionConfigId) {
        let Some(option) = self.options.iter().find(|option| option.id == id) else { return };
        match &option.kind {
            SessionConfigKind::Boolean(flag) => self.set_flag(id, !flag.current_value),
            SessionConfigKind::Select(_) => self.pick_values(id, &option.name.clone()),
            _ => {}
        }
    }

    fn set_flag(&mut self, option: SessionConfigId, value: bool) {
        let Some(found) = self.options.iter_mut().find(|known| known.id == option) else { return };
        if let SessionConfigKind::Boolean(flag) = &mut found.kind {
            flag.current_value = value;
        }
        let (Some(agent), Some(session)) = (self.agent.clone(), self.session.clone()) else { return };
        self.send_task(async move { Msg::Options(agent.set_flag(session, option.0.to_string(), value).await.map_err(described)) });
    }

    fn pick_values(&mut self, id: SessionConfigId, title: &str) {
        let Some(option) = self.options.iter().find(|option| option.id == id) else { return };
        let listed = choices(option);
        let selected = current(option).map(|(index, _, _)| index);
        let shown = listed.iter().map(|choice| Choice::new(choice.name.clone(), choice.description.clone())).collect();
        let pending = Pending::Option(option.id.clone(), listed.iter().map(|choice| choice.value.clone()).collect());
        self.show(Dialog::pick(title, shown, selected), pending);
    }

    fn pick_mode(&mut self) {
        let Some(modes) = &self.modes else {
            self.pick_option(SessionConfigOptionCategory::Mode, MODE_TITLE);
            return;
        };
        let current = modes.available_modes.iter().position(|mode| mode.id == modes.current_mode_id);
        let choices = modes.available_modes.iter().map(|mode| Choice::new(mode.name.clone(), mode.description.clone())).collect();
        let ids = modes.available_modes.iter().map(|mode| mode.id.clone()).collect();
        self.show(Dialog::pick(MODE_TITLE, choices, current), Pending::Mode(ids));
    }

    fn set_mode(&mut self, id: SessionModeId) {
        let Some(modes) = self.modes.as_mut() else { return };
        modes.current_mode_id = id.clone();
        let (Some(agent), Some(session)) = (self.agent.clone(), self.session.clone()) else { return };
        self.send_task(async move { Msg::ModeSet(agent.set_mode(session, id.0.to_string()).await.map_err(described)) });
    }

    fn set_option(&mut self, option: SessionConfigId, value: SessionConfigValueId) {
        let Some(found) = self.options.iter_mut().find(|known| known.id == option) else { return };
        if let SessionConfigKind::Select(select) = &mut found.kind {
            select.current_value = value.clone();
        }
        let (Some(agent), Some(session)) = (self.agent.clone(), self.session.clone()) else { return };
        self.send_task(async move {
            let result = agent.set_option(session, option.0.to_string(), value.0.to_string()).await;
            Msg::Options(result.map_err(described))
        });
    }

    fn carry(&mut self, modes: Option<SessionModeState>, options: Vec<SessionConfigOption>) {
        if let Some(wanted) = modes.map(|modes| modes.current_mode_id)
            && self.modes.as_ref().is_some_and(|current| current.current_mode_id != wanted && current.available_modes.iter().any(|mode| mode.id == wanted))
        {
            self.set_mode(wanted);
        }
        for option in options {
            if let SessionConfigKind::Boolean(wanted) = &option.kind {
                let differs = self.options.iter().any(|known| known.id == option.id && matches!(&known.kind, SessionConfigKind::Boolean(flag) if flag.current_value != wanted.current_value));
                if differs {
                    self.set_flag(option.id, wanted.current_value);
                }
                continue;
            }
            let SessionConfigKind::Select(wanted) = option.kind else { continue };
            let Some(current) = self.options.iter().find(|known| known.id == option.id) else { continue };
            let offered = choices(current).iter().any(|choice| choice.value == wanted.current_value);
            let differs = matches!(&current.kind, SessionConfigKind::Select(select) if select.current_value != wanted.current_value);
            if offered && differs {
                self.set_option(option.id, wanted.current_value);
            }
        }
    }

    fn cycle_mode(&mut self) {
        if let Some(modes) = &self.modes {
            let count = modes.available_modes.len();
            let index = modes.available_modes.iter().position(|mode| mode.id == modes.current_mode_id).unwrap_or(0);
            if let Some(next) = modes.available_modes.get((index + 1) % count.max(1)).map(|mode| mode.id.clone()) {
                self.set_mode(next);
            }
            return;
        }
        let next = self.option(&SessionConfigOptionCategory::Mode).and_then(|option| {
            let listed = choices(option);
            let index = current(option).map_or(0, |(index, _, _)| index);
            listed.get((index + 1) % listed.len().max(1)).map(|choice| (option.id.clone(), choice.value.clone()))
        });
        if let Some((option, value)) = next {
            self.set_option(option, value);
        }
    }

    fn mode(&self) -> Option<Mode<'_>> {
        if let Some(modes) = &self.modes {
            let index = modes.available_modes.iter().position(|mode| mode.id == modes.current_mode_id)?;
            let mode = &modes.available_modes[index];
            return Some(Mode {
                id: &mode.id.0,
                name: &mode.name,
                default: index == 0 || &*mode.id.0 == DEFAULT_MODE,
                cycles: modes.available_modes.len() > 1,
            });
        }
        let (index, choice, count) = current(self.option(&SessionConfigOptionCategory::Mode)?)?;
        Some(Mode { id: &choice.value.0, name: &choice.name, default: index == 0 || &*choice.value.0 == DEFAULT_MODE, cycles: count > 1 })
    }

    fn local_commands(&self) -> Vec<(&'static str, String)> {
        COMMANDS
            .into_iter()
            .filter(|(name, _)| match *name {
                "/model" => self.option(&SessionConfigOptionCategory::Model).is_some(),
                "/effort" => self.option(&SessionConfigOptionCategory::ThoughtLevel).is_some(),
                "/mode" => self.modes.is_some() || self.option(&SessionConfigOptionCategory::Mode).is_some(),
                "/resume" => self.agent.as_ref().is_some_and(|agent| agent.can_list()),
                "/agent" => !self.launch.as_ref().is_some_and(|launch| launch.passed),
                "/theme" => !self.fixed.theme,
                TUI => !self.fixed.screen,
                "/clear" => self.agent.is_some(),
                OPTION => !self.options.is_empty(),
                LOGIN => self.agent.as_ref().is_some_and(|agent| !agent.sign_ins().is_empty()),
                LOGOUT => self.agent.as_ref().is_some_and(|agent| agent.can_log_out()),
                _ => true,
            })
            .map(|(name, description)| match (name, self.model_name()) {
                ("/model", Some(model)) => (name, format!("{description} (currently {model})")),
                _ => (name, description.to_owned()),
            })
            .collect()
    }

    fn run_with_argument(&mut self, name: &str, argument: &str) {
        let wanted = argument.to_lowercase();
        let found = self.argument_choices(name).into_iter().find(|item| item.name.to_lowercase() == wanted);
        match (name, found) {
            ("/model", Some(item)) => self.set_by_value(SessionConfigOptionCategory::Model, &item.name),
            ("/effort", Some(item)) => self.set_by_value(SessionConfigOptionCategory::ThoughtLevel, &item.name),
            ("/mode", Some(item)) if self.modes.is_some() => self.set_mode(SessionModeId::new(item.name)),
            ("/mode", Some(item)) => self.set_by_value(SessionConfigOptionCategory::Mode, &item.name),
            (name, _) => {
                let usage = self.argument_hint(name).unwrap_or_default().trim_matches(['[', ']']).to_owned();
                self.chat.push(Item::Info(format!("Unknown value \"{argument}\". Usage: {name} <{usage}>")));
            }
        }
    }

    fn set_by_value(&mut self, category: SessionConfigOptionCategory, value: &str) {
        if let Some(option) = self.option(&category) {
            let id = option.id.clone();
            self.set_option(id, SessionConfigValueId::new(value.to_owned()));
        }
    }

    fn run_command(&mut self, name: &str) {
        match name {
            "/exit" => self.quit = true,
            "/clear" if self.turn.is_none() => self.open_session(None),
            "/resume" if self.turn.is_none() => self.list_sessions(),
            "/agent" if self.turn.is_none() => self.fetch_catalog(),
            LOGIN if self.turn.is_none() => self.pick_sign_in(),
            LOGOUT if self.turn.is_none() => self.log_out(),
            "/model" => self.pick_option(SessionConfigOptionCategory::Model, MODEL_TITLE),
            "/effort" => self.pick_option(SessionConfigOptionCategory::ThoughtLevel, EFFORT_TITLE),
            "/mode" => self.pick_mode(),
            OPTION => self.pick_setting(),
            "/theme" => self.pick_theme(),
            "/config" => self.show_config(),
            TUI => self.set_renderer(""),
            COLOR => self.set_color(""),
            _ => self.chat.push(Item::Info(format!("{name} is not available while {} is working", self.agent_name()))),
        }
    }

    fn on_input(&mut self, event: Input) -> Result<()> {
        match event {
            Input::Key(key) if key.kind != KeyEventKind::Release => self.on_key(key),
            Input::Paste(text) if self.dialog.as_ref().is_some_and(|(dialog, _)| dialog.field.is_some()) => {
                if let Some(field) = self.dialog.as_mut().and_then(|(dialog, _)| dialog.field.as_mut()) {
                    field.insert(&text.replace(['\r', '\n'], " "));
                }
            }
            Input::Paste(text) if self.dialog.is_none() => match self.form.as_mut().filter(|_| self.panel.is_some()) {
                Some(form) => form.paste(&text),
                None => {
                    let shown = self.pasted(text);
                    self.editor.insert(&shown);
                    self.refresh_menu();
                }
            },
            Input::Resize(width, height) => {
                self.screen.resize(width, height);
                let wipe = (!self.screen.fullscreen).then_some(Wipe::Screen);
                self.reset(wipe);
            }
            Input::Mouse(mouse) if self.screen.fullscreen => self.on_mouse(mouse),
            _ => {}
        }
        Ok(())
    }

    fn page(&self) -> usize {
        (self.frame_rows / 2).max(1)
    }

    fn on_key(&mut self, key: KeyEvent) {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if self.selection.is_some_and(|selection| selection.focus.is_some()) && self.selection_key(key) {
            return;
        }
        if self.editor.searching().is_some() {
            if self.editor.search_key(key) == Searched::Submit {
                self.submit();
            }
            self.refresh_menu();
            return;
        }
        if control && !alt && key.code == KeyCode::Char('c') {
            self.interrupt_or_exit();
            return;
        }
        self.exit_armed = None;
        if std::mem::take(&mut self.chord) && control && key.code == KeyCode::Char('s') {
            if self.turn.is_some() && !self.queue.is_empty() {
                self.cancel();
            }
            return;
        }
        if control && !alt && key.code == KeyCode::Char('x') && !self.queue.is_empty() {
            self.chord = true;
            return;
        }
        if let Some((dialog, _)) = self.dialog.as_mut()
            && let Some(field) = dialog.field.as_mut()
        {
            match key.code {
                KeyCode::Enter => self.choose(),
                KeyCode::Esc => self.dismiss(),
                _ => {
                    field.edit(key);
                }
            }
            return;
        }
        if let Some((dialog, _)) = self.dialog.as_mut() {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => dialog.up(),
                KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => dialog.down(),
                KeyCode::Char(digit) if digit.is_ascii_digit() => {
                    if dialog.number(digit.to_digit(10).unwrap_or_default()) {
                        self.choose();
                    }
                }
                KeyCode::Enter => self.choose(),
                KeyCode::Esc => self.dismiss(),
                _ => {}
            }
            return;
        }
        if self.panel.is_some() {
            self.panel_key(key);
            return;
        }
        if let Some(settings) = self.settings.as_mut() {
            match settings.key(key) {
                SettingsOutcome::Stay => {}
                SettingsOutcome::Close => self.close_settings(),
                SettingsOutcome::Change(id) => self.change_setting(id),
            }
            return;
        }
        if let Some(menu) = self.menu.as_mut() {
            match key.code {
                KeyCode::Up => return menu.up(),
                KeyCode::Down => return menu.down(),
                KeyCode::Tab => return self.complete(false),
                KeyCode::Enter if !shift && !alt => return self.complete(true),
                KeyCode::Esc => {
                    self.menu = None;
                    return;
                }
                _ => {}
            }
        }
        match key.code {
            KeyCode::Enter if shift || alt => self.editor.insert("\n"),
            KeyCode::Char('j') if control => self.editor.insert("\n"),
            KeyCode::Enter if self.editor.before().ends_with('\\') => {
                self.editor.backspace();
                self.editor.insert("\n");
            }
            KeyCode::Enter => self.submit(),
            KeyCode::Esc => {
                if self.turn.is_some() {
                    self.cancel();
                }
            }
            KeyCode::BackTab => self.cycle_mode(),
            KeyCode::Char('o') if control => {
                self.expanded = !self.expanded;
                self.reset(Some(Wipe::Screen));
            }
            KeyCode::Char('l') if control => self.reset(Some(Wipe::Screen)),
            KeyCode::Char('r') if control => self.editor.begin_search(),
            KeyCode::Char('d') if control && self.editor.is_empty() => self.quit = true,
            KeyCode::Home if control && self.screen.fullscreen => self.jump_top(),
            KeyCode::End if control && self.screen.fullscreen => self.repin(),
            _ if self.editor.edit(key) => {}
            KeyCode::Up if self.editor.is_empty() && !self.queue.is_empty() => self.unqueue(),
            KeyCode::Up => {
                self.editor.up();
            }
            KeyCode::Down => {
                self.editor.down();
            }
            KeyCode::PageUp if self.screen.fullscreen => {
                self.scroll_up(self.page());
            }
            KeyCode::PageDown if self.screen.fullscreen => {
                self.scroll_down(self.page());
            }
            _ => {}
        }
        self.refresh_menu();
    }

    fn interrupt_or_exit(&mut self) {
        if matches!(self.dialog, Some((_, Pending::Permission(..)))) {
            self.dismiss();
        } else if self.dialog.is_some() {
            self.close_dialog();
        } else if self.panel.is_some() {
            self.panel = None;
        } else if self.settings.is_some() {
            self.close_settings();
        } else if !self.editor.is_empty() {
            self.editor.set(String::new());
            self.menu = None;
        } else if self.turn.is_some() {
            self.cancel();
        } else if self.exit_armed.is_some_and(|armed| armed.elapsed() < EXIT_WINDOW) {
            self.quit = true;
        } else {
            self.exit_armed = Some(Instant::now());
        }
    }

    fn refresh_menu(&mut self) {
        if let Some((start, command, typed)) = self.argument_context() {
            let choices = self.argument_choices(&command);
            let widest = choices.iter().map(|item| item.name.width()).max().unwrap_or(0);
            let lower = typed.to_lowercase();
            let items: Vec<Suggestion> = choices
                .into_iter()
                .filter(|item| {
                    let name = item.name.to_lowercase();
                    name.starts_with(&lower) && name != lower
                })
                .collect();
            self.menu = (!items.is_empty()).then(|| Menu::new(items, start, widest, &typed, true, false));
            return;
        }
        let Some((start, token)) = self.editor.token() else {
            self.menu = None;
            return;
        };
        let (items, widest) = match token.strip_prefix('/') {
            Some(name) => {
                let all = self.all_commands();
                let widest = all.iter().map(|item| item.name.width()).max().unwrap_or(0);
                (command_search::search(name, all.iter().map(|item| (&item.name[1..], item.description.as_str()))).into_iter().map(|index| all[index].clone()).collect(), widest)
            }
            None => {
                let items: Vec<Suggestion> = files::matching(&self.files, &token[1..])
                    .into_iter()
                    .map(|path| Suggestion { name: format!("@{path}"), description: String::new() })
                    .collect();
                let widest = items.iter().map(|item| item.name.width()).max().unwrap_or(0);
                (items, widest)
            }
        };
        let query = token[1..].to_owned();
        let lower = query.to_lowercase();
        let leads = items.first().is_some_and(|item| item.name[1..].to_lowercase().starts_with(&lower));
        self.menu = (!items.is_empty()).then(|| Menu::new(items, start, widest, &query, false, leads));
    }

    fn argument_context(&self) -> Option<(usize, String, String)> {
        let text = self.editor.before();
        if !self.editor.at_end() || !text.starts_with('/') {
            return None;
        }
        let (command, typed) = text.split_once(' ')?;
        (!typed.contains(char::is_whitespace)).then(|| (command.len() + 1, command.to_owned(), typed.to_owned()))
    }

    fn known_command(&self, name: &str) -> bool {
        self.all_commands().iter().any(|item| item.name == name)
    }

    fn argument_hint(&self, command: &str) -> Option<String> {
        let values = |choices: Vec<Suggestion>| (!choices.is_empty()).then(|| format!("[{}]", choices.iter().map(|item| item.name.as_str()).collect::<Vec<_>>().join("|")));
        match command {
            TUI | COLOR => values(self.argument_choices(command)),
            "/model" => self.option(&SessionConfigOptionCategory::Model).map(|_| MODEL_HINT.to_owned()),
            "/effort" | "/mode" => values(self.argument_choices(command)),
            _ => self.commands.iter().find(|item| format!("/{}", item.name) == command).and_then(|item| match &item.input {
                Some(AvailableCommandInput::Unstructured(input)) => Some(input.hint.clone()),
                _ => None,
            }),
        }
    }

    fn argument_choices(&self, command: &str) -> Vec<Suggestion> {
        let option_choices = |category: &SessionConfigOptionCategory| {
            self.option(category).map(choices).unwrap_or_default().into_iter().map(|choice| Suggestion {
                name: choice.value.0.to_string(),
                description: choice.description.clone().unwrap_or_else(|| choice.name.clone()),
            })
        };
        match command {
            TUI => RENDERERS.iter().map(|name| Suggestion { name: (*name).to_owned(), description: String::new() }).collect(),
            COLOR => color_names().map(|name| Suggestion { name: name.to_owned(), description: String::new() }).collect(),
            "/model" => option_choices(&SessionConfigOptionCategory::Model).collect(),
            "/effort" => option_choices(&SessionConfigOptionCategory::ThoughtLevel).collect(),
            "/mode" => match &self.modes {
                Some(modes) => modes
                    .available_modes
                    .iter()
                    .map(|mode| Suggestion { name: mode.id.0.to_string(), description: mode.description.clone().unwrap_or_else(|| mode.name.clone()) })
                    .collect(),
                None => option_choices(&SessionConfigOptionCategory::Mode).collect(),
            },
            _ => Vec::new(),
        }
    }

    fn all_commands(&self) -> Vec<Suggestion> {
        let local = self.local_commands().into_iter().map(|(name, description)| Suggestion { name: name.to_owned(), description });
        let remote = self.commands.iter().map(|command| Suggestion { name: format!("/{}", command.name), description: command.description.clone() });
        let mut items: Vec<Suggestion> = local.chain(remote).collect();
        items.sort_by(|left, right| left.name.cmp(&right.name));
        items.dedup_by(|left, right| left.name == right.name);
        items
    }

    fn complete(&mut self, submit: bool) {
        let Some(menu) = self.menu.take() else { return };
        let item = match menu.current() {
            Some(item) => item.clone(),
            None if submit => return self.submit(),
            None => match menu.items.first() {
                Some(item) => item.clone(),
                None => return,
            },
        };
        if menu.arguments {
            self.editor.replace_token(menu.start, &item.name);
            if submit {
                self.submit();
            }
            return self.refresh_menu();
        }
        if item.name.starts_with('/') {
            let takes_input = self.commands.iter().any(|command| format!("/{}", command.name) == item.name && command.input.is_some());
            self.editor.replace_token(menu.start, &format!("{} ", item.name));
            if submit && !takes_input {
                self.submit();
            }
        } else {
            self.editor.replace_token(menu.start, &format!("{} ", item.name));
        }
        self.refresh_menu();
    }

    fn notice_effort(&mut self) {
        let effort = self.option(&SessionConfigOptionCategory::ThoughtLevel).and_then(current).map(|(_, choice, _)| choice.value.0.to_string());
        if effort != self.effort_seen {
            self.effort_until = effort.as_ref().map(|_| Deadline::now() + EFFORT_NOTICE);
            self.effort_seen = effort;
        }
    }

    fn status(&self) -> Status<'_> {
        let effort = self.option(&SessionConfigOptionCategory::ThoughtLevel).and_then(current).filter(|_| self.effort_until.is_some());
        Status {
            cwd: &self.cwd_label,
            model: None,
            context: self.usage.as_ref().map(|usage| 100u64.saturating_sub(usage.used.saturating_mul(100) / usage.size)),
            effort: effort.map(|(index, choice, count)| (choice.name.clone(), index, count)),
            mode: self.mode(),
            busy: self.turn.is_some(),
            updated: self.updated.as_deref(),
            copy_hint: self.screen.fullscreen && !self.copy_on_select && self.selection.is_some_and(|selection| selection.focus.is_some()),
        }
    }

    fn agent_label(&self) -> String {
        let version = match (self.agent.as_ref().and_then(|agent| agent.info.agent_info.as_ref()), &self.launch) {
            (Some(info), _) => Some(info.version.clone()),
            (None, Some(launch)) => launch.version.clone(),
            (None, None) => None,
        };
        match (self.launch.is_some(), version) {
            (false, _) => "No agent".to_owned(),
            (true, Some(version)) => format!("{} v{version}", self.agent_name()),
            (true, None) => self.agent_name(),
        }
    }

    fn header(&self, width: usize) -> Vec<Line> {
        let mut agent = self.agent_label();
        if let Some(model) = self.model_name() {
            agent.push_str(&format!(" · {model}"));
        }
        let top = self.screen.fullscreen.then(Line::blank);
        top.into_iter().chain(welcome::header(&agent, &self.cwd_label, width)).collect()
    }

    fn bottom(&self, width: usize, height: usize) -> Bottom {
        let mut lines = vec![Line::blank()];
        for queued in &self.queue {
            lines.extend(transcript::queued(&queued.text, width));
            lines.push(Line::blank());
        }
        if let Some(activity) = self.activity().filter(|_| !matches!(self.dialog, Some((_, Pending::Permission(..))))) {
            lines.push(spinner(self.frame, &activity));
            lines.extend(transcript::tasks(&self.chat.plan, width, height));
            lines.push(Line::blank());
        }
        if let Some((dialog, _)) = &self.dialog {
            let (shown, cursor) = dialog.render(width, height.saturating_sub(lines.len()));
            let cursor = cursor.map(|(row, column)| (lines.len() + row, column));
            lines.extend(shown);
            return Bottom { lines, cursor, field: None };
        }
        if let Some(form) = self.form.as_ref().filter(|_| self.panel.is_some()) {
            let (field, cursor) = form.lines(width);
            let cursor = cursor.map(|(row, column)| (lines.len() + row, column));
            lines.extend(field);
            return Bottom { lines, cursor, field: None };
        }
        if let Some(panel) = &self.panel {
            lines.extend(panel.lines(width, height.saturating_sub(lines.len()), self.screen.fullscreen));
            return Bottom { lines, cursor: None, field: None };
        }
        if let Some(settings) = &self.settings {
            lines.extend(settings.lines(width, height.saturating_sub(lines.len()), self.screen.fullscreen));
            return Bottom { lines, cursor: None, field: None };
        }
        let model = self.model_name();
        let status = Status { model: model.as_deref(), ..self.status() };
        let copied = self.notice.as_ref().map(|(text, _)| notice(vec![Span::new(text, Style::new().fg(Role::Suggestion))], width));
        if self.screen.fullscreen
            && let Some(line) = copied.or_else(|| status.effort(width))
        {
            if lines.last() == Some(&Line::blank()) {
                lines.pop();
            }
            lines.push(line);
        }
        let recalled = self.editor.recalled();
        if recalled.is_some() && self.editor.searching().is_none() {
            lines.push(Line::new(vec![Span::plain(" ".repeat(width.saturating_sub(SEARCH_HINT.width()))), Span::new(SEARCH_HINT, SECONDARY)]));
        }
        let top = lines.len();
        let border = self.color.unwrap_or(Role::PromptBorder);
        let label = recalled.map(|(position, total)| format!("History {position}/{total}"));
        lines.push(prompt_rule(width, self.name.as_deref(), self.color, label.as_deref()));
        let placeholder = match (&self.launch, self.chat.entries.iter().any(|entry| matches!(entry.item, Item::User(_)))) {
            (None, _) => Some(AGENT_PLACEHOLDER),
            _ if !self.queue.is_empty() => Some(QUEUE_PLACEHOLDER),
            (Some(_), false) => Some(PLACEHOLDER),
            (Some(_), true) => None,
        };
        let typed = self.editor.before();
        let word = typed.split(char::is_whitespace).next().unwrap_or_default();
        let command = if word.starts_with('/') && self.known_command(word) { word.chars().count() } else { 0 };
        let hint = typed.strip_suffix(' ').filter(|bare| command > 0 && *bare == word).and_then(|bare| self.argument_hint(bare));
        let (field, (row, column)) = self.editor.lines(width, placeholder, command, hint.as_deref());
        let mut cursor = Some((lines.len() + row, column));
        let rows = field.len();
        lines.extend(field);
        lines.push(rule(width, Some(border)));
        match &self.menu {
            _ if let Some((query, failed)) = self.editor.searching() => {
                let lead = format!("  {} ", if failed { SEARCH_FAILED } else { SEARCH_LABEL });
                cursor = Some((lines.len(), lead.width() + query.width()));
                lines.push(Line::new(vec![Span::new(lead, SECONDARY), Span::new(query, SECONDARY)]));
            }
            Some(menu) if !self.screen.fullscreen => lines.extend(menu.rows(width, height, false).into_iter().map(|(line, _)| line)),
            _ if self.exit_armed.is_some() => {
                lines.push(Line::new(vec![Span::new("  Press Ctrl-C again to exit", SECONDARY)]));
            }
            _ => lines.extend(status.lines(width, self.screen.fullscreen)),
        }
        Bottom { lines, cursor, field: Some((top, rows)) }
    }

    fn window_title(&self) -> String {
        let glyph = match self.turn {
            Some(_) => TITLE_GLYPHS[self.frame * TICK.as_millis() as usize / TITLE_STEP % TITLE_GLYPHS.len()],
            None => TITLE_IDLE,
        };
        format!("{glyph} {}", self.name.as_deref().or(self.title.as_deref()).unwrap_or(NAME))
    }

    fn draw(&mut self) -> Result<()> {
        self.notice_effort();
        self.screen.title(&self.window_title());
        let (width, height) = (self.screen.width.max(1), self.screen.height.max(1));
        let starting = self.connecting || self.opening || self.installing.is_some();
        let mut fresh = Vec::new();
        let mut fresh_origins = Vec::new();
        let mut fresh_blocks = Vec::new();
        if !self.header_done && !starting {
            fresh.extend(self.header(width));
            fresh_origins.resize(fresh.len(), None);
            self.header_done = true;
        }
        let mut live = Vec::new();
        if !self.header_done {
            live.extend(self.header(width));
        }
        let mut live_origins = vec![None; live.len()];
        let mut live_blocks = Vec::new();
        let blocks = transcript::blocks(&self.chat.entries[self.stable_until..], &self.view(width));
        for block in blocks {
            let origin = block.folds.then_some((block.start, block.count));
            if self.header_done && live.is_empty() && block.stable {
                self.stable_until += block.count;
                fresh_blocks.push((block.start, self.stable_lines.len() + fresh.len()));
                fresh_origins.extend(iter::repeat_n(origin, block.lines.len()));
                fresh.extend(block.lines);
            } else {
                live_blocks.push((block.start, live.len()));
                live_origins.extend(iter::repeat_n(origin, block.lines.len()));
                live.extend(block.lines);
            }
        }
        let Bottom { lines: bottom, cursor, field } = self.bottom(width, height);
        if !self.screen.fullscreen {
            let cursor = cursor.map(|(row, column)| (live.len() + row, column));
            live.extend(bottom);
            live.push(Line::blank());
            return self.screen.classic(&fresh, &live, cursor);
        }
        self.stable_lines.extend(fresh);
        self.stable_origins.extend(fresh_origins);
        self.stable_blocks.extend(fresh_blocks);
        let base = self.stable_lines.len();
        self.live_blocks = live_blocks.into_iter().map(|(start, row)| (start, base + row)).collect();
        self.live_lines = live;
        self.live_origins = live_origins;
        let viewport = height.saturating_sub(bottom.len());
        let base_total = base + self.live_lines.len();
        if !self.auto_scroll && self.top.is_none() && self.turn.is_some() && self.frame_total > 0 && base_total > self.frame_total {
            self.leave_end();
            self.top = Some(self.max_top());
        }
        if let Some(top) = self.anchor.take() {
            self.top = Some(top);
        }
        let blocks = || self.stable_blocks.iter().chain(&self.live_blocks);
        let mut divider = self.divider.and_then(|entry| blocks().find(|(start, _)| *start >= entry).map(|(_, row)| *row));
        let mut total = base_total + if divider.is_some() { DIVIDER_ROWS } else { 0 };
        if self.top.is_some_and(|top| top >= total.saturating_sub(viewport)) {
            self.repin();
            divider = None;
            total = base_total;
        }
        self.divider_row = divider;
        self.divider_lines = match (divider, self.divider) {
            (Some(_), Some(entry)) => vec![Line::blank(), divider_line(width, self.unseen(entry).max(1))],
            _ => Vec::new(),
        };
        let max_top = total.saturating_sub(viewport);
        let start = self.top.map_or(max_top, |top| top.min(max_top));
        let end = (start + viewport).min(total);
        (self.frame_top, self.frame_rows, self.frame_total) = (start, viewport, total);
        let selected = self.selection.and_then(|selection| selection.range());
        let mut frame: Vec<Line> = (start..end).map(|row| self.paint_row(row, selected, width)).collect();
        frame.resize(viewport, Line::blank());
        self.frame_sticky = None;
        self.frame_pill = None;
        let prompt_top = field.map(|(top, _)| viewport + top);
        self.frame_field = field.map(|(top, rows)| (viewport + top + 1, rows));
        if self.menu.is_none() && self.top.is_some() && viewport > 0 {
            if let Some((row, text)) = self.sticky(start) {
                frame[0] = sticky_line(&text, width, self.hover == Some(Target::Sticky));
                self.frame_sticky = Some(row);
            }
            if end < divider.unwrap_or(total) {
                let pill = self.pill();
                let size: usize = pill.iter().map(Span::width).sum();
                let column = width.saturating_sub(size).div_ceil(2);
                frame[viewport - 1] = frame[viewport - 1].overlaid(column, &pill, width);
                self.frame_pill = Some((column, size));
            }
        }
        frame.extend(bottom);
        self.frame_menu.clear();
        if let (Some(menu), Some(end)) = (&self.menu, prompt_top) {
            let overlay: Vec<(Line, Option<usize>)> = iter::once((Line::blank(), None)).chain(menu.rows(width, height, true)).collect();
            let from = end.saturating_sub(overlay.len());
            let skip = overlay.len() - (end - from);
            let shown: Vec<(Line, Option<usize>)> = overlay.into_iter().skip(skip).collect();
            self.frame_menu = shown.iter().enumerate().filter_map(|(offset, (_, item))| item.map(|item| (from + offset, item))).collect();
            frame.splice(from..end, shown.into_iter().map(|(line, _)| line));
        }
        self.screen.full(&frame, cursor.map(|(row, column)| (viewport + row, column)))
    }
}

fn coalesced(events: Vec<Input>) -> Vec<Input> {
    let typed = |event: &Input| match event {
        Input::Key(key) => match key.code {
            KeyCode::Char(character) if inserts(key) => Some(character),
            KeyCode::Enter if key.modifiers.is_empty() => Some('\n'),
            _ => None,
        },
        _ => None,
    };
    let pressed = events.iter().filter(|event| !matches!(event, Input::Key(key) if key.kind == KeyEventKind::Release));
    let text: Option<String> = pressed.map(typed).collect();
    match text {
        Some(text) if text.chars().filter(|character| *character != '\n').count() >= PASTE_MIN => vec![Input::Paste(text)],
        _ => events,
    }
}

fn color_names() -> impl Iterator<Item = &'static str> {
    SESSION_COLORS.iter().map(|(name, _)| *name).chain([DEFAULT_COLOR])
}

fn image_mark(number: usize) -> String {
    format!("[Image #{number}]")
}

fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn joined(prompts: &[Prompt], wanted: impl Fn(&Prompt) -> bool) -> String {
    prompts.iter().filter(|prompt| wanted(prompt)).map(|prompt| prompt.text.as_str()).collect::<Vec<_>>().join("\n")
}

fn plural(count: usize, word: &str) -> String {
    if count == 1 { word.to_owned() } else { format!("{word}s") }
}

fn sticky_text(text: &str) -> Option<String> {
    let text = text.trim_start();
    let command = text.split_whitespace().next().is_some_and(|word| word.starts_with('/') && !word[1..].contains('/'));
    if text.starts_with('<') || command {
        return None;
    }
    let paragraph = text.split('\n').take_while(|line| !line.trim().is_empty()).collect::<Vec<_>>().join("\n");
    let clipped: String = paragraph.chars().take(STICKY_LIMIT).collect();
    let collapsed = clipped.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

fn sticky_line(text: &str, width: usize, hovered: bool) -> Line {
    let background = if hovered { Role::UserMessageBackgroundHover } else { Role::UserMessageBackground };
    let content = truncate(&format!("{POINTER} {text}"), width.saturating_sub(1));
    Line::new(vec![Span::new(content, Style::new().fg(Role::Text).bg(background))]).filled(background)
}

fn divider_line(width: usize, count: usize) -> Line {
    let title = format!("{count} new {}", plural(count, "message"));
    let room = width.saturating_sub(title.chars().count() + 2);
    let left = room / 2;
    Line::new(vec![Span::new(format!("{} {title} {}", "─".repeat(left), "─".repeat(room - left)), SECONDARY)])
}

fn choices(option: &SessionConfigOption) -> Vec<&SessionConfigSelectOption> {
    let SessionConfigKind::Select(select) = &option.kind else { return Vec::new() };
    match &select.options {
        SessionConfigSelectOptions::Ungrouped(listed) => listed.iter().collect(),
        SessionConfigSelectOptions::Grouped(groups) => groups.iter().flat_map(|group| group.options.iter()).collect(),
        _ => Vec::new(),
    }
}

fn current(option: &SessionConfigOption) -> Option<(usize, &SessionConfigSelectOption, usize)> {
    let SessionConfigKind::Select(select) = &option.kind else { return None };
    let listed = choices(option);
    let index = listed.iter().position(|choice| choice.value == select.current_value)?;
    Some((index, listed[index], listed.len()))
}

fn setting_value(option: &SessionConfigOption) -> String {
    match &option.kind {
        SessionConfigKind::Boolean(flag) => (if flag.current_value { ON } else { OFF }).to_owned(),
        _ => current(option).map(|(_, choice, _)| choice.name.clone()).unwrap_or_default(),
    }
}

fn described(error: anyhow::Error) -> String {
    format!("{error:#}")
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T, String> {
    spawn_blocking(work).await.map_err(|error| error.to_string())?.map_err(described)
}

fn random(bound: usize) -> usize {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.subsec_nanos() as usize) % bound.max(1)
}

fn clock() -> String {
    let now = ZonedDateTime::now();
    let locale: Locale = sys_locale::get_locale().and_then(|name| name.parse().ok()).unwrap_or(Locale::UNKNOWN);
    let time = Time::try_new(now.hour() as u8, now.minute() as u8, 0, 0);
    let text = match (NoCalendarFormatter::try_new(locale.into(), T::hm()), time) {
        (Ok(formatter), Ok(time)) => formatter.format(&time).to_string().replace(NARROW_SPACE, " "),
        _ => now.strftime("%-I:%M %p").to_string(),
    };
    match text.strip_prefix('0') {
        Some(numeric) if numeric.starts_with(|character: char| character.is_ascii_digit()) => numeric.to_owned(),
        _ => text,
    }
}
