use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use agent_client_protocol_schema::v1::{
    AgentRequest, AuthCapabilities, CreateElicitationRequest, ElicitationCapabilities, ElicitationFormCapabilities, ElicitationUrlCapabilities, AuthMethod, AuthMethodId, AuthenticateRequest, BooleanConfigOptionCapabilities, ClientSessionCapabilities,
    CompactionCapabilities, LogoutRequest, SetSessionTitleRequest, NoticeCapabilities, SessionConfigOptionsCapabilities, CancelNotification, ClientCapabilities, ContentBlock, CreateElicitationResponse, ElicitationAction,
    FileSystemCapabilities, Implementation, InitializeRequest, InitializeResponse, KillTerminalResponse, ListSessionsRequest,
    ListSessionsResponse, LoadSessionRequest, NewSessionRequest, NewSessionResponse, PromptRequest, PromptResponse,
    AudioContent, ImageContent, ReadTextFileRequest, ReadTextFileResponse, ReleaseTerminalResponse, RequestPermissionOutcome, RequestPermissionRequest, ResourceLink,
    RequestPermissionResponse, ResumeSessionRequest, SessionConfigOption, SessionConfigOptionValue, SessionId, SessionInfo,
    SessionModeState, SessionNotification, SessionUpdate, SetSessionConfigOptionRequest, SetSessionModeRequest, TextContent,
    WaitForTerminalExitResponse, WriteTextFileRequest, WriteTextFileResponse,
};
use agent_client_protocol_schema::v1::AgentNotification;
use agent_client_protocol_schema::ProtocolVersion;
use anyhow::{Result, anyhow};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::Value;
use tokio::fs;
use tokio::sync::{mpsc, oneshot};

use crate::files;
use crate::rpc::{Incoming, Rpc, RpcError};
use crate::terminals::Terminals;

pub const PRODUCT: &str = "CConnect ACP";
pub const CLIENT_NAME: &str = env!("CARGO_PKG_NAME");
pub const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const AUTH_REQUIRED: i64 = -32000;
const LEGACY_TERMINAL_AUTH: &str = "terminal-auth";

pub fn needs_login(error: &anyhow::Error) -> bool {
    error.downcast_ref::<RpcError>().is_some_and(|error| error.code == AUTH_REQUIRED)
}

pub struct TerminalLogin {
    pub command: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub fn legacy_terminal_login(method: &AuthMethod) -> Option<TerminalLogin> {
    let AuthMethod::Agent(method) = method else { return None };
    let legacy = method.meta.as_ref()?.get(LEGACY_TERMINAL_AUTH)?;
    let strings = |value: Option<&Value>| value.and_then(Value::as_array).map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>());
    let command = legacy.get("command").and_then(Value::as_str)?.to_owned();
    let env = legacy.get("env").and_then(Value::as_object).map(|env| env.iter().filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned()))).collect());
    Some(TerminalLogin { command: std::iter::once(command).chain(strings(legacy.get("args")).unwrap_or_default()).collect(), env: env.unwrap_or_default() })
}

pub enum Event {
    Update(SessionId, SessionUpdate),
    Permission(RequestPermissionRequest, oneshot::Sender<RequestPermissionOutcome>),
    Elicit(CreateElicitationRequest, oneshot::Sender<ElicitationAction>),
    Closed,
}

pub struct Opened {
    pub session_id: SessionId,
    pub modes: Option<SessionModeState>,
    pub options: Vec<SessionConfigOption>,
}

#[derive(Deserialize, Default)]
struct SessionState {
    #[serde(default)]
    modes: Option<SessionModeState>,
    #[serde(default, rename = "configOptions")]
    config_options: Option<Vec<SessionConfigOption>>,
}

pub struct Agent {
    rpc: Arc<Rpc>,
    pub info: InitializeResponse,
    pub terminals: Arc<Terminals>,
    roots: Arc<Roots>,
}

struct Roots {
    folders: Vec<PathBuf>,
    attached: Mutex<HashSet<PathBuf>>,
}

impl Roots {
    fn new(cwd: &Path, folders: &[PathBuf]) -> Self {
        let folders = std::iter::once(cwd).chain(folders.iter().map(PathBuf::as_path)).filter_map(|folder| std::fs::canonicalize(folder).ok()).collect();
        Self { folders, attached: Mutex::new(HashSet::new()) }
    }

    fn attach(&self, paths: &[PathBuf]) {
        let mut attached = self.attached.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        attached.extend(paths.iter().filter_map(|path| std::fs::canonicalize(path).ok()));
    }

    fn inside(&self, path: &Path) -> bool {
        self.folders.iter().any(|folder| path.starts_with(folder))
    }

    fn readable(&self, path: &Path) -> Result<PathBuf> {
        let resolved = std::fs::canonicalize(path)?;
        let attached = self.attached.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).contains(&resolved);
        if attached || self.inside(&resolved) { Ok(resolved) } else { Err(outside(path)) }
    }

    fn writable(&self, path: &Path) -> Result<PathBuf> {
        let existing = path.ancestors().find(|ancestor| ancestor.symlink_metadata().is_ok()).ok_or_else(|| outside(path))?;
        let rest = path.strip_prefix(existing)?;
        if !path.is_absolute() || rest.components().any(|part| !matches!(part, Component::Normal(_))) {
            return Err(outside(path));
        }
        let resolved = std::fs::canonicalize(existing)?.join(rest);
        if self.inside(&resolved) { Ok(resolved) } else { Err(outside(path)) }
    }
}

fn outside(path: &Path) -> anyhow::Error {
    anyhow!("{} is outside the folders this session may use", path.display())
}

impl Agent {
    pub async fn start(command: &[String], cwd: &Path, folders: &[PathBuf], env: &[(String, String)], events: mpsc::UnboundedSender<Event>) -> Result<Arc<Self>> {
        let (rpc, incoming) = Rpc::spawn(command, cwd, env)?;
        let terminals = Arc::new(Terminals::default());
        let roots = Arc::new(Roots::new(cwd, folders));
        tokio::spawn(serve(rpc.clone(), incoming, terminals.clone(), roots.clone(), events));
        let session = ClientSessionCapabilities::new()
            .notices(NoticeCapabilities::new())
            .compaction(CompactionCapabilities::new())
            .config_options(SessionConfigOptionsCapabilities::new().boolean(BooleanConfigOptionCapabilities::new()));
        let capabilities = ClientCapabilities::new()
            .fs(FileSystemCapabilities::new().read_text_file(true).write_text_file(true))
            .terminal(true)
            .auth(AuthCapabilities::new().terminal(true))
            .elicitation(ElicitationCapabilities::new().form(ElicitationFormCapabilities::new()).url(ElicitationUrlCapabilities::new()))
            .session(session);
        let request = InitializeRequest::new(ProtocolVersion::V1)
            .client_capabilities(capabilities)
            .client_info(Implementation::new(CLIENT_NAME, CLIENT_VERSION));
        let info = rpc.request("initialize", &request).await?;
        Ok(Arc::new(Self { rpc, info, terminals, roots }))
    }

    pub fn can_list(&self) -> bool {
        self.info.agent_capabilities.session_capabilities.list.is_some()
    }

    pub fn sign_ins(&self) -> &[AuthMethod] {
        &self.info.auth_methods
    }

    pub fn can_log_out(&self) -> bool {
        self.info.agent_capabilities.auth.logout.is_some()
    }

    pub async fn authenticate(&self, method: AuthMethodId) -> Result<()> {
        self.rpc.request::<_, Value>("authenticate", &AuthenticateRequest::new(method)).await.map(drop)
    }

    pub async fn logout(&self) -> Result<()> {
        self.rpc.request::<_, Value>("logout", &LogoutRequest::new()).await.map(drop)
    }

    pub fn can_set_title(&self) -> bool {
        self.info.agent_capabilities.session_capabilities.title.is_some()
    }

    pub async fn set_title(&self, session_id: SessionId, title: String) -> Result<()> {
        self.rpc.request::<_, Value>("session/set_title", &SetSessionTitleRequest::new(session_id, title)).await.map(drop)
    }

    pub fn takes_audio(&self) -> bool {
        self.info.agent_capabilities.prompt_capabilities.audio
    }

    pub fn takes_images(&self) -> bool {
        self.info.agent_capabilities.prompt_capabilities.image
    }

    pub async fn new_session(&self, cwd: &Path) -> Result<Opened> {
        let response: NewSessionResponse = self.rpc.request("session/new", &NewSessionRequest::new(cwd)).await?;
        Ok(Opened { session_id: response.session_id, modes: response.modes, options: response.config_options.unwrap_or_default() })
    }

    pub async fn open_session(&self, session_id: SessionId, cwd: &Path) -> Result<Opened> {
        let capabilities = &self.info.agent_capabilities;
        let state: SessionState = if capabilities.load_session {
            self.rpc.request::<_, Option<SessionState>>("session/load", &LoadSessionRequest::new(session_id.clone(), cwd)).await?.unwrap_or_default()
        } else if capabilities.session_capabilities.resume.is_some() {
            self.rpc.request("session/resume", &ResumeSessionRequest::new(session_id.clone(), cwd)).await?
        } else {
            return Err(anyhow!("this agent cannot reopen a session"));
        };
        Ok(Opened { session_id, modes: state.modes, options: state.config_options.unwrap_or_default() })
    }

    pub async fn sessions(&self, cwd: &Path) -> Result<Vec<SessionInfo>> {
        let response: ListSessionsResponse = self.rpc.request("session/list", &ListSessionsRequest::new().cwd(Some(cwd.to_path_buf()))).await?;
        Ok(response.sessions)
    }

    pub async fn prompt(&self, session_id: SessionId, text: String, files: Vec<PathBuf>, images: Vec<PathBuf>) -> Result<PromptResponse> {
        let link = |path: &Path| {
            let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
            ContentBlock::ResourceLink(ResourceLink::new(name, file_uri(path)))
        };
        self.roots.attach(&files);
        self.roots.attach(&images);
        let mut blocks = vec![ContentBlock::Text(TextContent::new(text))];
        for path in &images {
            if let (true, Some(mime), Ok(bytes)) = (self.takes_images(), files::image_type(path), fs::read(path).await) {
                blocks.push(ContentBlock::Image(ImageContent::new(STANDARD.encode(bytes), mime)));
            }
            blocks.push(link(path));
        }
        for path in files.iter().filter(|path| !images.contains(path)) {
            if let (true, Some(mime), Ok(bytes)) = (self.takes_audio(), files::audio_type(path), fs::read(path).await) {
                blocks.push(ContentBlock::Audio(AudioContent::new(STANDARD.encode(bytes), mime)));
            }
            blocks.push(link(path));
        }
        self.rpc.request("session/prompt", &PromptRequest::new(session_id, blocks)).await
    }

    pub fn cancel(&self, session_id: SessionId) -> Result<()> {
        self.rpc.notify("session/cancel", &CancelNotification::new(session_id))
    }

    pub async fn set_mode(&self, session_id: SessionId, mode: String) -> Result<()> {
        self.rpc.request::<_, Value>("session/set_mode", &SetSessionModeRequest::new(session_id, mode)).await.map(drop)
    }

    pub async fn set_option(&self, session_id: SessionId, option: String, value: String) -> Result<Vec<SessionConfigOption>> {
        let request = SetSessionConfigOptionRequest::new(session_id, option, SessionConfigOptionValue::value_id(value));
        let state: SessionState = self.rpc.request("session/set_config_option", &request).await?;
        Ok(state.config_options.unwrap_or_default())
    }

    pub async fn set_flag(&self, session_id: SessionId, option: String, value: bool) -> Result<Vec<SessionConfigOption>> {
        let request = SetSessionConfigOptionRequest::new(session_id, option, SessionConfigOptionValue::boolean(value));
        let state: SessionState = self.rpc.request("session/set_config_option", &request).await?;
        Ok(state.config_options.unwrap_or_default())
    }

    pub async fn stop(&self) {
        self.rpc.stop().await;
    }
}

async fn serve(rpc: Arc<Rpc>, mut incoming: mpsc::UnboundedReceiver<Incoming>, terminals: Arc<Terminals>, roots: Arc<Roots>, events: mpsc::UnboundedSender<Event>) {
    while let Some(message) = incoming.recv().await {
        match message {
            Incoming::Notification { method, params } => {
                if let Ok(AgentNotification::SessionNotification(SessionNotification { session_id, update, .. })) =
                    AgentNotification::from_method_and_params(&method, &params)
                {
                    let _ = events.send(Event::Update(session_id, update));
                }
            }
            Incoming::Request { id, method, params } => {
                let (rpc, terminals, roots, events) = (rpc.clone(), terminals.clone(), roots.clone(), events.clone());
                tokio::spawn(async move { answer(&rpc, id, &method, &params, &terminals, &roots, &events).await });
            }
            Incoming::Closed => {
                let _ = events.send(Event::Closed);
                return;
            }
        }
    }
}

async fn answer(rpc: &Rpc, id: Value, method: &str, params: &Value, terminals: &Terminals, roots: &Roots, events: &mpsc::UnboundedSender<Event>) {
    let request = match AgentRequest::from_method_and_params(method, params) {
        Ok(request) => request,
        Err(error) => {
            let _ = rpc.respond::<Value>(id, Err(anyhow!(error.to_string())));
            return;
        }
    };
    let _ = match request {
        AgentRequest::RequestPermissionRequest(request) => {
            let (reply, outcome) = oneshot::channel();
            let _ = events.send(Event::Permission(request, reply));
            let outcome = outcome.await.unwrap_or(RequestPermissionOutcome::Cancelled);
            rpc.respond(id, Ok(RequestPermissionResponse::new(outcome)))
        }
        AgentRequest::ReadTextFileRequest(request) => rpc.respond(id, read_file(&request, roots).await),
        AgentRequest::WriteTextFileRequest(request) => rpc.respond(id, write_file(&request, roots).await),
        AgentRequest::CreateTerminalRequest(request) => rpc.respond(id, terminals.create(request).await),
        AgentRequest::TerminalOutputRequest(request) => rpc.respond(id, terminals.output(&request.terminal_id)),
        AgentRequest::WaitForTerminalExitRequest(request) => {
            rpc.respond(id, terminals.wait(&request.terminal_id).await.map(WaitForTerminalExitResponse::new))
        }
        AgentRequest::KillTerminalRequest(request) => {
            rpc.respond(id, terminals.kill(&request.terminal_id).map(|()| KillTerminalResponse::default()))
        }
        AgentRequest::ReleaseTerminalRequest(request) => {
            rpc.respond(id, terminals.kill(&request.terminal_id).map(|()| ReleaseTerminalResponse::default()))
        }
        AgentRequest::CreateElicitationRequest(request) => {
            let (reply, action) = oneshot::channel();
            let _ = events.send(Event::Elicit(request, reply));
            let action = action.await.unwrap_or(ElicitationAction::Cancel);
            rpc.respond(id, Ok(CreateElicitationResponse::new(action)))
        }
        _ => rpc.respond::<Value>(id, Err(anyhow!("{method} is not supported"))),
    };
}

async fn read_file(request: &ReadTextFileRequest, roots: &Roots) -> Result<ReadTextFileResponse> {
    let text = fs::read_to_string(roots.readable(&request.path)?).await?;
    let start = request.line.map_or(0, |line| line.saturating_sub(1) as usize);
    let content = match request.limit {
        Some(limit) => text.lines().skip(start).take(limit as usize).collect::<Vec<_>>().join("\n"),
        None if start > 0 => text.lines().skip(start).collect::<Vec<_>>().join("\n"),
        None => text,
    };
    Ok(ReadTextFileResponse::new(content))
}

async fn write_file(request: &WriteTextFileRequest, roots: &Roots) -> Result<WriteTextFileResponse> {
    let path = roots.writable(&request.path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).await?;
    }
    fs::write(roots.writable(&path)?, &request.content).await?;
    Ok(WriteTextFileResponse::default())
}

pub fn session_title(info: &SessionInfo) -> String {
    info.title.clone().unwrap_or_else(|| info.session_id.0.to_string())
}

pub fn home_relative(path: &Path) -> String {
    let home = directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf());
    match home.as_deref().and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => path.display().to_string(),
    }
}

pub fn absolute(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

fn file_uri(path: &Path) -> String {
    files::file_uri(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("cconnect-acp-roots-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("work/sub")).unwrap();
        std::fs::create_dir_all(folder.join("shared")).unwrap();
        std::fs::create_dir_all(folder.join("other")).unwrap();
        std::fs::write(folder.join("work/sub/a.txt"), "a").unwrap();
        std::fs::write(folder.join("other/secret.txt"), "s").unwrap();
        folder
    }

    #[test]
    fn reads_only_inside_the_folders_or_attached_files() {
        let base = scratch("read");
        let roots = Roots::new(&base.join("work"), &[base.join("shared")]);
        assert!(roots.readable(&base.join("work/sub/a.txt")).is_ok());
        assert!(roots.readable(&base.join("other/secret.txt")).is_err());
        assert!(roots.readable(&base.join("work/../other/secret.txt")).is_err());
        roots.attach(&[base.join("other/secret.txt")]);
        assert!(roots.readable(&base.join("other/secret.txt")).is_ok());
    }

    #[test]
    fn writes_only_inside_the_folders() {
        let base = scratch("write");
        let roots = Roots::new(&base.join("work"), &[base.join("shared")]);
        assert!(roots.writable(&base.join("work/new/b.txt")).is_ok());
        assert!(roots.writable(&base.join("shared/c.txt")).is_ok());
        assert!(roots.writable(&base.join("other/d.txt")).is_err());
        assert!(roots.writable(&base.join("work/new/../../other/e.txt")).is_err());
        roots.attach(&[base.join("other/secret.txt")]);
        assert!(roots.writable(&base.join("other/secret.txt")).is_err());
    }

    #[cfg(unix)]
    fn link(target: &Path, at: &Path, _folder: bool) {
        std::os::unix::fs::symlink(target, at).unwrap();
    }

    #[cfg(windows)]
    fn link(target: &Path, at: &Path, folder: bool) {
        if folder { std::os::windows::fs::symlink_dir(target, at).unwrap() } else { std::os::windows::fs::symlink_file(target, at).unwrap() }
    }

    #[test]
    fn a_link_out_of_the_folders_is_refused() {
        let base = scratch("link");
        let roots = Roots::new(&base.join("work"), &[]);
        link(&base.join("other/missing.txt"), &base.join("work/dangling"), false);
        link(&base.join("other"), &base.join("work/out"), true);
        assert!(roots.writable(&base.join("work/dangling")).is_err());
        assert!(roots.writable(&base.join("work/out/f.txt")).is_err());
        assert!(roots.readable(&base.join("work/out/secret.txt")).is_err());
    }
}
