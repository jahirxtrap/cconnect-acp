use std::fs;
use std::io::Cursor;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use ureq::Agent;

const DOWNLOAD_LIMIT: u64 = 1 << 30;

fn agent() -> Agent {
    Agent::config_builder().https_only(true).build().into()
}

pub fn download(url: &str) -> Result<Vec<u8>> {
    let mut response = agent().get(url).call().with_context(|| format!("could not download {url}"))?;
    Ok(response.body_mut().with_config().limit(DOWNLOAD_LIMIT).read_to_vec()?)
}

pub fn verify(data: &[u8], expected: &str, label: &str) -> Result<()> {
    let actual: String = Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect();
    if !actual.eq_ignore_ascii_case(expected) {
        bail!("{label} does not match its checksum");
    }
    Ok(())
}

pub fn unpack(data: Vec<u8>, name: &str, target: &Path) -> Result<bool> {
    let name = name.to_lowercase();
    fs::create_dir_all(target)?;
    if name.ends_with(".zip") {
        zip::ZipArchive::new(Cursor::new(data))?.extract(target)?;
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        tar::Archive::new(GzDecoder::new(Cursor::new(data))).unpack(target)?;
    } else if name.ends_with(".tar") {
        tar::Archive::new(Cursor::new(data)).unpack(target)?;
    } else {
        return Ok(false);
    }
    Ok(true)
}

#[cfg(unix)]
pub fn executable(path: &Path) -> Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(permissions.mode() | 0o111);
    fs::set_permissions(path, permissions)?;
    Ok(())
}

#[cfg(not(unix))]
pub fn executable(_: &Path) -> Result<()> {
    Ok(())
}
