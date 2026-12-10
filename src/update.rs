use std::env::consts::EXE_SUFFIX;
use std::fs;
use std::path::Path;
use std::process;

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;

use crate::acp::{CLIENT_NAME, CLIENT_VERSION};
use crate::config::updates_dir;
use crate::net::{download, executable, unpack, verify};

const LATEST: &str = "https://api.github.com/repos/jahirxtrap/cconnect-acp/releases/latest";
const DOWNLOADS: &str = "https://github.com/jahirxtrap/cconnect-acp/releases/download";
const SUMS: &str = "sha256sums.txt";
const TARGET: &str = env!("TARGET");

pub enum Outcome {
    Current(String),
    Updated(String),
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
}

fn numbers(version: &str) -> Vec<u64> {
    version.trim_start_matches('v').split('.').map(|part| part.parse().unwrap_or(0)).collect()
}

fn asset() -> String {
    let extension = if cfg!(windows) { "zip" } else { "tar.gz" };
    format!("{CLIENT_NAME}-{TARGET}.{extension}")
}

pub fn run() -> Result<Outcome> {
    let release: Release = serde_json::from_slice(&download(LATEST)?)?;
    let version = release.tag_name.trim_start_matches('v').to_owned();
    if numbers(&version) <= numbers(CLIENT_VERSION) {
        return Ok(Outcome::Current(CLIENT_VERSION.to_owned()));
    }
    let asset = asset();
    let data = download(&format!("{DOWNLOADS}/{}/{asset}", release.tag_name))?;
    let sums = String::from_utf8(download(&format!("{DOWNLOADS}/{}/{SUMS}", release.tag_name))?)?;
    let expected = sums
        .lines()
        .find_map(|line| line.split_once(char::is_whitespace).filter(|(_, file)| file.trim().trim_start_matches('*') == asset))
        .map(|(sum, _)| sum.to_owned())
        .ok_or_else(|| anyhow!("{asset} is not listed in {SUMS}"))?;
    verify(&data, &expected, &asset)?;
    let root = updates_dir()?;
    let folder = root.join(format!("{version}-{}", process::id()));
    fs::create_dir_all(&root)?;
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir(&folder)?;
    let replaced = install(data, &asset, &folder);
    let _ = fs::remove_dir_all(&folder);
    replaced?;
    Ok(Outcome::Updated(version))
}

fn install(data: Vec<u8>, asset: &str, folder: &Path) -> Result<()> {
    unpack(data, asset, folder)?;
    let binary = folder.join(format!("{CLIENT_NAME}{EXE_SUFFIX}"));
    if !fs::symlink_metadata(&binary).is_ok_and(|metadata| metadata.is_file()) {
        bail!("{asset} holds no {CLIENT_NAME}");
    }
    executable(&binary)?;
    self_replace::self_replace(&binary)?;
    Ok(())
}
