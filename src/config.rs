use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::Deserialize;

use crate::ui::style::Theme;

const FILE: &str = "config.json";
const LIGHT_BACKGROUNDS: [&str; 2] = ["7", "15"];

#[derive(Deserialize)]
pub struct Config {
    #[serde(default)]
    pub theme: Option<Theme>,
    #[serde(default)]
    pub fullscreen: bool,
    #[serde(default = "enabled")]
    pub auto_updates: bool,
}

const fn enabled() -> bool {
    true
}

fn project() -> Option<ProjectDirs> {
    ProjectDirs::from("dev", "CConnect", "cconnect-acp")
}

pub fn agents_dir() -> Result<PathBuf> {
    Ok(project().context("no home folder")?.data_local_dir().join("agents"))
}

pub fn updates_dir() -> Result<PathBuf> {
    Ok(project().context("no home folder")?.data_local_dir().join("updates"))
}

impl Config {
    pub fn load() -> Self {
        project()
            .and_then(|project| fs::read(project.config_dir().join(FILE)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(Self { theme: None, fullscreen: false, auto_updates: true })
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
