use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use directories::ProjectDirs;
use agent_client_protocol_schema::v1::{AvailableCommand, SessionConfigOption, SessionModeState};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::ui::style::Theme;

const FILE: &str = "config.json";
const LIGHT_BACKGROUNDS: [&str; 2] = ["7", "15"];

pub const AGENT: &str = "agent";
pub const THEME: &str = "theme";
pub const FULLSCREEN: &str = "fullscreen";
pub const AUTO_UPDATES: &str = "auto_updates";
pub const COPY_ON_SELECT: &str = "copy_on_select";
pub const AUTO_SCROLL: &str = "auto_scroll";
pub const VERBOSE: &str = "verbose";
pub const SHOW_THINKING: &str = "show_thinking";

#[derive(Deserialize)]
pub struct Config {
    #[serde(default)]
    pub theme: Option<Theme>,
    #[serde(default)]
    pub fullscreen: bool,
    #[serde(default = "enabled")]
    pub auto_updates: bool,
    #[serde(default = "enabled")]
    pub copy_on_select: bool,
    #[serde(default = "enabled")]
    pub auto_scroll: bool,
    #[serde(default)]
    pub verbose: bool,
    #[serde(default)]
    pub show_thinking: bool,
    #[serde(default)]
    pub agent: Option<String>,
}

pub fn save(key: &str, value: impl Serialize) {
    let (Some(project), Ok(value)) = (project(), serde_json::to_value(value)) else { return };
    let folder = project.config_dir();
    let path = folder.join(FILE);
    let mut saved: Map<String, Value> = fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    saved.insert(key.to_owned(), value);
    if let Ok(bytes) = serde_json::to_vec_pretty(&saved) {
        let _ = fs::create_dir_all(folder).and_then(|()| fs::write(&path, bytes));
    }
}

const fn enabled() -> bool {
    true
}

pub fn media_dir() -> Option<PathBuf> {
    Some(project()?.data_local_dir().join("media"))
}

fn project() -> Option<ProjectDirs> {
    ProjectDirs::from("dev", "CConnect", "cconnect-acp")
}

pub fn agents_dir() -> Result<PathBuf> {
    Ok(project().context("no home folder")?.data_local_dir().join("agents"))
}

pub fn history_file() -> Option<PathBuf> {
    Some(project()?.data_local_dir().join("history.jsonl"))
}

pub fn updates_dir() -> Result<PathBuf> {
    Ok(project().context("no home folder")?.data_local_dir().join("updates"))
}

#[derive(Serialize, Deserialize, Default)]
pub struct Defaults {
    pub modes: Option<SessionModeState>,
    pub options: Vec<SessionConfigOption>,
    #[serde(default)]
    pub commands: Vec<AvailableCommand>,
}

fn defaults_file(agent: &str) -> Option<PathBuf> {
    let name: String = agent.chars().map(|character| if character.is_ascii_alphanumeric() { character } else { '_' }).collect();
    Some(project()?.data_local_dir().join("defaults").join(format!("{name}.json")))
}

pub fn load_defaults(agent: &str) -> Defaults {
    defaults_file(agent).and_then(|path| fs::read(path).ok()).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

pub fn save_defaults(agent: &str, defaults: &Defaults) {
    let (Some(path), Ok(bytes)) = (defaults_file(agent), serde_json::to_vec(defaults)) else { return };
    if let Some(folder) = path.parent() {
        let _ = fs::create_dir_all(folder).and_then(|()| fs::write(&path, bytes));
    }
}

impl Config {
    pub fn load() -> Self {
        project()
            .and_then(|project| fs::read(project.config_dir().join(FILE)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(Self { theme: None, fullscreen: false, auto_updates: true, copy_on_select: true, auto_scroll: true, verbose: false, show_thinking: false, agent: None })
    }

    pub fn theme(&self) -> Theme {
        self.theme.unwrap_or_else(|| {
            let background = std::env::var("COLORFGBG").ok();
            match background.as_deref().and_then(|value| value.rsplit(';').next()) {
                Some(value) if LIGHT_BACKGROUNDS.contains(&value) => Theme::Light,
                _ => Theme::Dark,
            }
        })
    }
}
