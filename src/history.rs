use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::history_file;

const KEPT: usize = 100;

#[derive(Serialize, Deserialize)]
struct Entry {
    display: String,
    project: String,
    #[serde(default)]
    session: Option<String>,
    timestamp: u128,
}

pub fn load(project: &Path, session: Option<&str>) -> Vec<String> {
    let Some(text) = history_file().and_then(|path| fs::read_to_string(path).ok()) else {
        return Vec::new();
    };
    let project = project.to_string_lossy();
    let (mine, others): (Vec<Entry>, Vec<Entry>) = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Entry>(line).ok())
        .filter(|entry| entry.project == project)
        .partition(|entry| session.is_some() && entry.session.as_deref() == session);
    let mut prompts: Vec<String> = others.into_iter().chain(mine).map(|entry| entry.display).collect();
    prompts.drain(..prompts.len().saturating_sub(KEPT));
    prompts
}

pub fn append(project: &Path, session: Option<&str>, display: &str) {
    let Some(path) = history_file() else { return };
    let entry = Entry {
        display: display.to_owned(),
        project: project.to_string_lossy().into_owned(),
        session: session.map(str::to_owned),
        timestamp: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis()),
    };
    let (Some(folder), Ok(line)) = (path.parent(), serde_json::to_string(&entry)) else { return };
    if fs::create_dir_all(folder).is_ok()
        && let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path)
    {
        let _ = writeln!(file, "{line}");
    }
}
