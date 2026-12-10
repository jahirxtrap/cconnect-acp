use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use agent_client_protocol_schema::v1::{
    AvailableCommand, PermissionOptionId, RequestPermissionOutcome, RequestPermissionRequest, SelectedPermissionOutcome,
    SessionConfigId, SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption,
    SessionConfigSelectOptions, SessionConfigValueId, SessionId, SessionInfo, SessionModeId, SessionModeState, SessionUpdate, StopReason,
};
use anyhow::Result;
use crossterm::event::{Event as Input, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};
use futures_util::StreamExt;
use jiff::ZonedDateTime;
use tokio::sync::{mpsc, oneshot};
use tokio::task::spawn_blocking;
use tokio::time::interval;

use crate::acp::{Agent, Event, Opened, home_relative, session_title};
use crate::chat::{Chat, Item};
use crate::catalog::{self, DISCOVER, INSTALLED, Listing, listings};
use crate::ui::panel::{Outcome, Panel};
use crate::files;
use crate::registry::{self, Entry, Launch};
use crate::update;
use crate::ui::dialog::{Choice, Dialog};
use crate::ui::editor::{Editor, rule};
use crate::ui::menu::{Menu, Suggestion};
use crate::ui::screen::Screen;
use crate::ui::status::{Mode, Status, VERBS, spinner};
use crate::ui::style::{Role, SECONDARY, Theme};
use crate::ui::text::{Line, Span, wrap};
use crate::ui::transcript::{self, View};
use crate::ui::welcome;

const TICK: Duration = Duration::from_millis(120);
const EXIT_WINDOW: Duration = Duration::from_secs(2);
const WHEEL: usize = 3;
const PLACEHOLDER: &str = "Try \"how does <filepath> work?\"";
const AGENT_PLACEHOLDER: &str = "Type /agent to install or open an agent";
const NO_AGENT: &str = "No agent open · /agent installs or opens one";
const COMMANDS: [(&str, &str); 7] = [
    ("/agent", "Open, install, update or remove agents"),
    ("/clear", "Start a new session"),
    ("/effort", "Change the thinking level"),
    ("/exit", "Exit"),
    ("/mode", "Change the session mode"),
    ("/model", "Change the model"),
    ("/resume", "Resume a previous session"),
];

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
}

struct Turn {
    started: Instant,
    verb: usize,
}

pub struct App {
    tx: mpsc::UnboundedSender<Msg>,
    cwd: PathBuf,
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
    queue: VecDeque<String>,
    turn: Option<Turn>,
    connecting: bool,
    opening: bool,
    replaying: bool,
    installing: Option<String>,
    registry: Vec<Entry>,
    listed: Vec<Listing>,
    panel: Option<Panel>,
    catalog_tab: usize,
    early: Vec<(SessionId, SessionUpdate)>,
    modes: Option<SessionModeState>,
    options: Vec<SessionConfigOption>,
    commands: Vec<AvailableCommand>,
    context: Option<u64>,
    files: Vec<String>,
    expanded: bool,
    scroll: usize,
    frame: usize,
    exit_armed: Option<Instant>,
    header_done: bool,
    stable_until: usize,
    stable_lines: Vec<Line>,
    quit: bool,
    updated: Option<String>,
}

pub async fn run(launch: Option<Launch>, open: Open, cwd: PathBuf, theme: Theme, fullscreen: bool, auto_updates: bool) -> Result<()> {
    let (tx, rx) = mpsc::unbounded_channel();
    let screen = Screen::enter(theme, fullscreen)?;
    let mut app = App {
        tx,
        cwd_label: home_relative(&cwd),
        cwd,
        screen,
        agents: HashMap::new(),
        launch: None,
        agent: None,
        session: None,
        open,
        chat: Chat::default(),
        editor: Editor::default(),
        menu: None,
        dialog: None,
        waiting: VecDeque::new(),
        queue: VecDeque::new(),
        turn: None,
        connecting: false,
        opening: false,
        replaying: false,
        installing: None,
        registry: Vec::new(),
        listed: Vec::new(),
        panel: None,
        catalog_tab: if registry::installed_all().is_empty() { DISCOVER } else { INSTALLED },
        early: Vec::new(),
        modes: None,
        options: Vec::new(),
        commands: Vec::new(),
        context: None,
        files: Vec::new(),
        expanded: false,
        scroll: 0,
        frame: 0,
        exit_armed: None,
        header_done: false,
        stable_until: 0,
        stable_lines: Vec::new(),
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
            tokio::select! {
                event = input.next() => match event {
                    Some(Ok(event)) => self.on_input(event)?,
                    Some(Err(error)) => return Err(error.into()),
                    None => break,
                },
                Some(message) = rx.recv() => self.on_message(message),
                _ = tick.tick(), if self.activity().is_some() => self.frame += 1,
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
        let registry = self.launch.as_ref().filter(|launch| launch.version.is_some()).map(|launch| launch.name.clone());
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
            expanded: self.expanded,
            collapsed: self.screen.fullscreen,
            settled: self.turn.is_none() && !self.opening,
            terminals: self.agent.as_ref().map(|agent| agent.terminals.as_ref()),
        }
    }

    fn activity(&self) -> Option<String> {
        if let Some(turn) = &self.turn {
            return Some(VERBS[turn.verb].0.to_owned());
        }
        if let Some(work) = &self.installing {
            return Some(work.clone());
        }
        if self.connecting {
            return Some(format!("Starting {}", self.agent_name()));
        }
        self.opening.then(|| if self.replaying { "Loading session" } else { "Opening session" }.to_owned())
    }

    fn reset(&mut self, clear: bool) {
        self.stable_until = 0;
        self.stable_lines.clear();
        self.scroll = 0;
        self.header_done = false;
        if clear {
            let _ = self.screen.reset();
        }
    }

    fn fresh_chat(&mut self) {
        self.chat.clear();
        self.session = None;
        self.modes = None;
        self.options.clear();
        self.commands.clear();
        self.context = None;
        self.early.clear();
        let printed = self.header_done;
        self.reset(printed);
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
        self.panel = Some(catalog::panel(&self.listed, current, self.catalog_tab));
    }

    fn listing(&self, id: &str) -> Option<&Listing> {
        self.listed.iter().find(|listing| listing.id == id)
    }

    fn in_use(&self, id: &str) -> bool {
        self.launch.as_ref().is_some_and(|launch| launch.id == id)
    }

    fn panel_key(&mut self, key: KeyEvent) {
        let Some(panel) = self.panel.as_mut() else { return };
        let outcome = panel.key(key);
        self.catalog_tab = panel.tab;
        match outcome {
            Outcome::Stay => {}
            Outcome::Close => self.panel = None,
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
        self.send_task(async move {
            let started = Agent::start(&launch.command, &cwd, &launch.env, events).await;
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
        self.opening = true;
        self.replaying = resume.is_some();
        self.session = resume.clone();
        let cwd = self.cwd.clone();
        self.send_task(async move {
            let opened = match resume {
                Some(id) => agent.open_session(id, &cwd).await,
                None => agent.new_session(&cwd).await,
            };
            Msg::Opened(opened.map_err(described))
        });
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
                        self.session = Some(opened.session_id.clone());
                        self.modes = opened.modes;
                        self.options = opened.options;
                        for (session, update) in std::mem::take(&mut self.early) {
                            if session == opened.session_id {
                                self.apply(update);
                            }
                        }
                        self.flush_queue();
                    }
                    Err(error) => {
                        self.session = None;
                        self.chat.push(Item::Failure(error));
                    }
                }
            }
            Msg::Turn(result) => self.finish(result),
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
            Msg::ModeSet(Ok(())) => {}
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
            Msg::Options(Ok(options)) => self.options = options,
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
            SessionUpdate::AvailableCommandsUpdate(update) => self.commands = update.available_commands,
            SessionUpdate::CurrentModeUpdate(update) => {
                if let Some(modes) = &mut self.modes {
                    modes.current_mode_id = update.current_mode_id;
                }
            }
            SessionUpdate::ConfigOptionUpdate(update) => self.options = update.config_options,
            SessionUpdate::UsageUpdate(usage) if usage.size > 0 => {
                self.context = Some(100u64.saturating_sub(usage.used.saturating_mul(100) / usage.size));
            }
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
        }
    }

    fn dismiss(&mut self) {
        match self.close_dialog() {
            Some((_, Pending::Permission(reply, _))) => {
                let _ = reply.send(RequestPermissionOutcome::Cancelled);
                self.cancel();
            }
            Some((_, Pending::Session(_))) if self.session.is_none() => self.open_session(None),
            _ => {}
        }
    }

    fn submit(&mut self) {
        let text = self.editor.take();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some((name, _)) = self.local_commands().into_iter().find(|(name, _)| *name == trimmed) {
            self.chat.push(Item::User(name.to_owned()));
            self.run_command(name);
            return;
        }
        if self.launch.is_none() && self.installing.is_none() {
            self.editor.set(text);
            self.chat.push(Item::Info(NO_AGENT.to_owned()));
            return;
        }
        if self.turn.is_some() || self.session.is_none() || self.opening {
            self.queue.push_back(text);
            return;
        }
        self.send(text);
    }

    fn send(&mut self, text: String) {
        let (Some(agent), Some(session)) = (self.agent.clone(), self.session.clone()) else {
            self.queue.push_back(text);
            return;
        };
        self.editor.remember(&text);
        let mentioned = files::mentioned(&text, &self.cwd);
        self.chat.push(Item::User(text.clone()));
        self.turn = Some(Turn { started: Instant::now(), verb: random(VERBS.len()) });
        self.scroll = 0;
        self.send_task(async move {
            let result = agent.prompt(session, text, mentioned).await;
            Msg::Turn(result.map(|response| response.stop_reason).map_err(described))
        });
    }

    fn flush_queue(&mut self) {
        if self.queue.is_empty() || self.turn.is_some() || self.session.is_none() {
            return;
        }
        let text = self.queue.drain(..).collect::<Vec<_>>().join("\n");
        self.send(text);
    }

    fn finish(&mut self, result: Result<StopReason, String>) {
        let Some(turn) = self.turn.take() else { return };
        self.chat.seal();
        match result {
            Ok(StopReason::EndTurn) => {
                let at = ZonedDateTime::now().strftime("%I:%M %p").to_string();
                let at = at.strip_prefix('0').unwrap_or(&at).to_owned();
                self.chat.push(Item::Done { verb: VERBS[turn.verb].1, elapsed: turn.started.elapsed(), at });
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
        self.unqueue();
    }

    fn unqueue(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let mut pieces: Vec<String> = self.queue.drain(..).collect();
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
        let listed = choices(option);
        let selected = current(option).map(|(index, _, _)| index);
        let shown = listed.iter().map(|choice| Choice::new(choice.name.clone(), choice.description.clone())).collect();
        let pending = Pending::Option(option.id.clone(), listed.iter().map(|choice| choice.value.clone()).collect());
        self.show(Dialog::pick(title, shown, selected), pending);
    }

    fn pick_mode(&mut self) {
        let Some(modes) = &self.modes else {
            self.pick_option(SessionConfigOptionCategory::Mode, "Change the session mode");
            return;
        };
        let current = modes.available_modes.iter().position(|mode| mode.id == modes.current_mode_id);
        let choices = modes.available_modes.iter().map(|mode| Choice::new(mode.name.clone(), mode.description.clone())).collect();
        let ids = modes.available_modes.iter().map(|mode| mode.id.clone()).collect();
        self.show(Dialog::pick("Change the session mode", choices, current), Pending::Mode(ids));
    }

    fn set_mode(&mut self, id: SessionModeId) {
        let (Some(agent), Some(session), Some(modes)) = (self.agent.clone(), self.session.clone(), self.modes.as_mut()) else { return };
        modes.current_mode_id = id.clone();
        self.send_task(async move { Msg::ModeSet(agent.set_mode(session, id.0.to_string()).await.map_err(described)) });
    }

    fn set_option(&mut self, option: SessionConfigId, value: SessionConfigValueId) {
        let (Some(agent), Some(session)) = (self.agent.clone(), self.session.clone()) else { return };
        self.send_task(async move {
            let result = agent.set_option(session, option.0.to_string(), value.0.to_string()).await;
            Msg::Options(result.map_err(described))
        });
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
            return Some(Mode { name: &modes.available_modes[index].name, default: index == 0, cycles: modes.available_modes.len() > 1 });
        }
        let (index, choice, count) = current(self.option(&SessionConfigOptionCategory::Mode)?)?;
        Some(Mode { name: &choice.name, default: index == 0, cycles: count > 1 })
    }

    fn local_commands(&self) -> Vec<(&'static str, &'static str)> {
        COMMANDS
            .into_iter()
            .filter(|(name, _)| match *name {
                "/model" => self.option(&SessionConfigOptionCategory::Model).is_some(),
                "/effort" => self.option(&SessionConfigOptionCategory::ThoughtLevel).is_some(),
                "/mode" => self.modes.is_some() || self.option(&SessionConfigOptionCategory::Mode).is_some(),
                "/resume" => self.agent.as_ref().is_some_and(|agent| agent.can_list()),
                "/agent" => !self.launch.as_ref().is_some_and(|launch| launch.version.is_none()),
                "/clear" => self.agent.is_some(),
                _ => true,
            })
            .collect()
    }

    fn run_command(&mut self, name: &str) {
        match name {
            "/exit" => self.quit = true,
            "/clear" if self.turn.is_none() => self.open_session(None),
            "/resume" if self.turn.is_none() => self.list_sessions(),
            "/agent" if self.turn.is_none() => self.fetch_catalog(),
            "/model" => self.pick_option(SessionConfigOptionCategory::Model, "Change the model"),
            "/effort" => self.pick_option(SessionConfigOptionCategory::ThoughtLevel, "Change the thinking level"),
            "/mode" => self.pick_mode(),
            _ => self.chat.push(Item::Info(format!("{name} is not available while {} is working", self.agent_name()))),
        }
    }

    fn on_input(&mut self, event: Input) -> Result<()> {
        match event {
            Input::Key(key) if key.kind != KeyEventKind::Release => self.on_key(key),
            Input::Paste(text) if self.dialog.is_none() => {
                self.editor.insert(&text);
                self.refresh_menu();
            }
            Input::Resize(width, height) => {
                self.screen.resize(width, height);
                self.reset(true);
            }
            Input::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollUp => self.scroll += WHEEL,
                MouseEventKind::ScrollDown => self.scroll = self.scroll.saturating_sub(WHEEL),
                _ => {}
            },
            _ => {}
        }
        Ok(())
    }

    fn page(&self) -> usize {
        (self.screen.height / 2).max(1)
    }

    fn on_key(&mut self, key: KeyEvent) {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if control && !alt && key.code == KeyCode::Char('c') {
            self.interrupt_or_exit();
            return;
        }
        self.exit_armed = None;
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
                self.reset(true);
            }
            KeyCode::Char('l') if control => self.reset(true),
            KeyCode::Char('d') if control && self.editor.is_empty() => self.quit = true,
            KeyCode::Char('a') if control && !alt => self.editor.home(),
            KeyCode::Char('e') if control && !alt => self.editor.end(),
            KeyCode::Char('u') if control && !alt => self.editor.kill_before(),
            KeyCode::Char('k') if control && !alt => self.editor.kill_after(),
            KeyCode::Char('w') if control && !alt => self.editor.delete_word(),
            KeyCode::Char('b') if alt && !control => self.editor.word_left(),
            KeyCode::Char('f') if alt && !control => self.editor.word_right(),
            KeyCode::Char(character) if !control || alt => self.editor.insert(character.encode_utf8(&mut [0; 4])),
            KeyCode::Backspace if control || alt => self.editor.delete_word(),
            KeyCode::Backspace => self.editor.backspace(),
            KeyCode::Delete => self.editor.delete(),
            KeyCode::Left if control || alt => self.editor.word_left(),
            KeyCode::Right if control || alt => self.editor.word_right(),
            KeyCode::Left => self.editor.left(),
            KeyCode::Right => self.editor.right(),
            KeyCode::Home => self.editor.home(),
            KeyCode::End => self.editor.end(),
            KeyCode::Up if self.editor.is_empty() && !self.queue.is_empty() => self.unqueue(),
            KeyCode::Up => {
                self.editor.up();
            }
            KeyCode::Down => {
                self.editor.down();
            }
            KeyCode::PageUp => self.scroll += self.page(),
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(self.page()),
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
        let Some((start, token)) = self.editor.token() else {
            self.menu = None;
            return;
        };
        let items = match token.strip_prefix('/') {
            Some(name) => self.command_items(name),
            None => files::matching(&self.files, &token[1..])
                .into_iter()
                .map(|path| Suggestion { name: format!("@{path}"), description: String::new() })
                .collect(),
        };
        let selected = self.menu.as_ref().filter(|menu| menu.start == start).map_or(0, |menu| menu.selected);
        self.menu = (!items.is_empty()).then(|| Menu { selected: selected.min(items.len() - 1), ..Menu::new(items, start) });
    }

    fn command_items(&self, typed: &str) -> Vec<Suggestion> {
        let typed = typed.to_lowercase();
        let local = self.local_commands().into_iter().map(|(name, description)| (name.to_owned(), description.to_owned()));
        let remote = self.commands.iter().map(|command| (format!("/{}", command.name), command.description.clone()));
        let mut items: Vec<(usize, Suggestion)> = local
            .chain(remote)
            .filter_map(|(name, description)| {
                let lower = name[1..].to_lowercase();
                let rank = if lower.starts_with(&typed) { 0 } else if lower.contains(&typed) { 1 } else { return None };
                Some((rank, Suggestion { name, description }))
            })
            .collect();
        items.sort_by(|(rank, left), (other, right)| rank.cmp(other).then_with(|| left.name.cmp(&right.name)));
        items.dedup_by(|(_, left), (_, right)| left.name == right.name);
        items.into_iter().map(|(_, item)| item).collect()
    }

    fn complete(&mut self, submit: bool) {
        let Some(menu) = self.menu.take() else { return };
        let Some(item) = menu.current().cloned() else { return };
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

    fn status(&self) -> Status<'_> {
        let effort = self.option(&SessionConfigOptionCategory::ThoughtLevel).and_then(current);
        Status {
            cwd: &self.cwd_label,
            model: None,
            context: self.context,
            effort: effort.map(|(index, choice, count)| (choice.name.clone(), index, count)),
            mode: self.mode(),
            busy: self.turn.is_some(),
            updated: self.updated.as_deref(),
        }
    }

    fn header(&self, width: usize) -> Vec<Line> {
        let version = match (self.agent.as_ref().and_then(|agent| agent.info.agent_info.as_ref()), &self.launch) {
            (Some(info), _) => Some(info.version.clone()),
            (None, Some(launch)) => launch.version.clone(),
            (None, None) => None,
        };
        let mut agent = match (self.launch.is_some(), version) {
            (false, _) => "No agent".to_owned(),
            (true, Some(version)) => format!("{} v{version}", self.agent_name()),
            (true, None) => self.agent_name(),
        };
        if let Some(model) = self.model_name() {
            agent.push_str(&format!(" · {model}"));
        }
        welcome::header(&agent, &self.cwd_label, width)
    }

    fn bottom(&self, width: usize, height: usize) -> Vec<Line> {
        let mut lines = vec![Line::blank()];
        if let Some(activity) = self.activity().filter(|_| !matches!(self.dialog, Some((_, Pending::Permission(..))))) {
            lines.push(spinner(self.frame, &activity));
            lines.push(Line::blank());
        }
        for queued in &self.queue {
            lines.extend(wrap(&[Span::new(queued.trim(), SECONDARY)], width, &[Span::new("❯ ", SECONDARY)], &[Span::plain("  ")]));
        }
        if !self.queue.is_empty() {
            lines.push(Line::blank());
        }
        if let Some((dialog, _)) = &self.dialog {
            lines.extend(dialog.lines(width, height.saturating_sub(lines.len())));
            return lines;
        }
        if let Some(panel) = &self.panel {
            lines.extend(panel.lines(width, height.saturating_sub(lines.len())));
            return lines;
        }
        let model = self.model_name();
        let status = Status { model: model.as_deref(), ..self.status() };
        if self.screen.fullscreen
            && let Some(effort) = status.effort(width)
        {
            lines.push(effort);
        }
        lines.push(rule(width, Some(Role::Border)));
        let placeholder = match (&self.launch, self.chat.entries.iter().any(|entry| matches!(entry.item, Item::User(_)))) {
            (None, _) => Some(AGENT_PLACEHOLDER),
            (Some(_), false) => Some(PLACEHOLDER),
            (Some(_), true) => None,
        };
        lines.extend(self.editor.lines(width, placeholder, true));
        lines.push(rule(width, Some(Role::Border)));
        match &self.menu {
            Some(menu) => lines.extend(menu.lines(width, height)),
            None if self.exit_armed.is_some() => {
                lines.push(Line::new(vec![Span::new("  Press Ctrl-C again to exit", SECONDARY)]));
            }
            None => lines.extend(status.lines(width, self.screen.fullscreen)),
        }
        lines
    }

    fn draw(&mut self) -> Result<()> {
        let (width, height) = (self.screen.width.max(1), self.screen.height.max(1));
        let starting = self.connecting || self.opening || self.installing.is_some();
        let mut fresh = Vec::new();
        if !self.header_done && !starting {
            fresh.extend(self.header(width));
            self.header_done = true;
        }
        let mut live = Vec::new();
        if !self.header_done {
            live.extend(self.header(width));
        }
        let blocks = transcript::blocks(&self.chat.entries[self.stable_until..], &self.view(width));
        for block in blocks {
            if self.header_done && live.is_empty() && block.stable {
                self.stable_until += block.count;
                fresh.extend(block.lines);
            } else {
                live.extend(block.lines);
            }
        }
        let bottom = self.bottom(width, height);
        if !self.screen.fullscreen {
            live.extend(bottom);
            live.push(Line::blank());
            return self.screen.classic(&fresh, &live);
        }
        self.stable_lines.extend(fresh);
        let viewport = height.saturating_sub(bottom.len());
        let total = self.stable_lines.len() + live.len();
        self.scroll = self.scroll.min(total.saturating_sub(viewport));
        let end = total - self.scroll;
        let start = end.saturating_sub(viewport);
        let mut frame: Vec<Line> = self.stable_lines.iter().chain(live.iter()).skip(start).take(end - start).cloned().collect();
        frame.resize(viewport, Line::blank());
        frame.extend(bottom);
        self.screen.full(&frame)
    }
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

fn described(error: anyhow::Error) -> String {
    format!("{error:#}")
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T, String> {
    spawn_blocking(work).await.map_err(|error| error.to_string())?.map_err(described)
}

fn random(bound: usize) -> usize {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.subsec_nanos() as usize) % bound.max(1)
}
