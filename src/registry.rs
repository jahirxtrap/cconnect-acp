use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Cursor;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use ureq::Agent;

use crate::config::agents_dir;

const REGISTRY_URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const DOWNLOAD_LIMIT: u64 = 1 << 30;
const RECORD: &str = "agent.json";
const REQUIREMENT_END: &[char] = &['=', '<', '>', '!', '~', '[', ';', '@', ' '];

type Variables = Vec<(String, String)>;
type Installed = (Vec<String>, Variables);

#[derive(Deserialize, Clone)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    distribution: Distribution,
}

#[derive(Deserialize, Clone, Default)]
struct Distribution {
    #[serde(default)]
    binary: BTreeMap<String, Binary>,
    uvx: Option<Package>,
    npx: Option<Package>,
}

#[derive(Deserialize, Clone)]
struct Binary {
    archive: String,
    cmd: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    sha256: Option<String>,
}

#[derive(Deserialize, Clone)]
struct Package {
    package: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Catalog {
    agents: Vec<Entry>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Launch {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub command: Vec<String>,
    pub env: Variables,
}

impl Launch {
    pub fn custom(command: Vec<String>) -> Self {
        let name = command.first().map(|program| {
            Path::new(program).file_stem().map_or_else(|| program.clone(), |stem| stem.to_string_lossy().into_owned())
        });
        let name = name.unwrap_or_default();
        Self { id: name.clone(), name, version: None, command, env: Vec::new() }
    }
}

pub fn catalog() -> Result<Vec<Entry>> {
    let bytes = download(REGISTRY_URL)?;
    Ok(serde_json::from_slice::<Catalog>(&bytes)?.agents)
}

pub fn installed(id: &str) -> Option<Launch> {
    let bytes = fs::read(agents_dir().ok()?.join(folder(id).ok()?).join(RECORD)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn installed_all() -> Vec<Launch> {
    let Ok(root) = agents_dir() else { return Vec::new() };
    let mut all: Vec<Launch> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|agent| fs::read(agent.path().join(RECORD)).ok())
        .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
        .collect();
    all.sort_by(|left, right| left.id.cmp(&right.id));
    all
}

pub fn remove(id: &str) -> Result<()> {
    let root = agents_dir()?.join(folder(id)?);
    if !root.join(RECORD).is_file() {
        bail!("{id} is not installed");
    }
    fs::remove_dir_all(root)?;
    Ok(())
}

fn folder(name: &str) -> Result<&str> {
    let mut parts = Path::new(name).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(_)), None) if !name.contains(['/', '\\']) => Ok(name),
        _ => bail!("{name} is not a folder name"),
    }
}

enum Method<'a> {
    Binary(&'a Binary),
    Python(&'a Package),
    Node(&'a Package),
}

impl Entry {
    fn method(&self) -> Option<Method<'_>> {
        let distribution = &self.distribution;
        if let Some(binary) = distribution.binary.get(&platform()) {
            Some(Method::Binary(binary))
        } else if let Some(package) = distribution.uvx.as_ref().filter(|_| program("uv").is_some()) {
            Some(Method::Python(package))
        } else {
            distribution.npx.as_ref().filter(|_| program("node").is_some() && program("npm").is_some()).map(Method::Node)
        }
    }

    pub fn source(&self) -> Option<&'static str> {
        self.method().map(|method| match method {
            Method::Binary(_) => "binary",
            Method::Python(_) => "uv",
            Method::Node(_) => "npm",
        })
    }

    pub fn missing(&self) -> Option<&'static str> {
        let distribution = &self.distribution;
        match self.method() {
            Some(_) => None,
            None if distribution.uvx.is_some() => Some("needs uv"),
            None if distribution.npx.is_some() => Some("needs Node.js"),
            None => Some("no build for this system"),
        }
    }

    pub fn runnable(&self) -> bool {
        self.method().is_some()
    }

    pub fn outdated(&self, launch: &Launch) -> bool {
        launch.version.as_deref() != Some(self.version.as_str())
    }

    pub fn install(&self) -> Result<Launch> {
        let Some(method) = self.method() else { bail!("{} {}", self.name, self.missing().unwrap_or_default()) };
        let root = agents_dir()?.join(folder(&self.id)?);
        let target = root.join(folder(&self.version)?);
        let _ = fs::remove_dir_all(&target);
        fs::create_dir_all(&target)?;
        let installed = match method {
            Method::Binary(binary) => install_binary(binary, &target),
            Method::Python(package) => install_python(package, &target),
            Method::Node(package) => install_npm(package, &target),
        };
        let (command, env) = match installed {
            Ok(installed) => installed,
            Err(error) => {
                let _ = fs::remove_dir_all(&target);
                return Err(error);
            }
        };
        for stale in fs::read_dir(&root)?.flatten().filter(|stale| stale.path().is_dir() && stale.path() != target) {
            let _ = fs::remove_dir_all(stale.path());
        }
        let launch = Launch { id: self.id.clone(), name: self.name.clone(), version: Some(self.version.clone()), command, env };
        fs::write(root.join(RECORD), serde_json::to_vec_pretty(&launch)?)?;
        Ok(launch)
    }
}

fn platform() -> String {
    let system = match env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    format!("{system}-{}", env::consts::ARCH)
}

fn program(name: &str) -> Option<PathBuf> {
    let extensions: Vec<String> = if cfg!(windows) {
        env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".into()).split(';').map(str::to_lowercase).collect()
    } else {
        vec![String::new()]
    };
    env::split_paths(&env::var_os("PATH")?)
        .find_map(|folder| extensions.iter().map(|extension| folder.join(format!("{name}{extension}"))).find(|path| path.is_file()))
}

fn download(url: &str) -> Result<Vec<u8>> {
    let agent: Agent = Agent::config_builder().https_only(true).build().into();
    let mut response = agent.get(url).call().with_context(|| format!("could not download {url}"))?;
    Ok(response.body_mut().with_config().limit(DOWNLOAD_LIMIT).read_to_vec()?)
}

fn inside(command: &str) -> Result<PathBuf> {
    let path = PathBuf::from(command.replace('\\', "/"));
    let parts: Vec<Component> = path.components().filter(|part| !matches!(part, Component::CurDir)).collect();
    if parts.is_empty() || parts.iter().any(|part| !matches!(part, Component::Normal(_))) {
        bail!("{command} is not a path inside the agent");
    }
    Ok(parts.iter().collect())
}

fn variables(env: &BTreeMap<String, String>) -> Variables {
    env.iter().map(|(name, value)| (name.clone(), value.clone())).collect()
}

fn install_binary(binary: &Binary, target: &Path) -> Result<Installed> {
    let data = download(&binary.archive)?;
    if let Some(expected) = &binary.sha256 {
        let actual: String = Sha256::digest(&data).iter().map(|byte| format!("{byte:02x}")).collect();
        if !actual.eq_ignore_ascii_case(expected) {
            bail!("{} does not match its checksum", binary.archive);
        }
    }
    let program = target.join(inside(&binary.cmd)?);
    let name = binary.archive.rsplit('/').next().unwrap_or_default().to_lowercase();
    if name.ends_with(".zip") {
        zip::ZipArchive::new(Cursor::new(data))?.extract(target)?;
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        tar::Archive::new(GzDecoder::new(Cursor::new(data))).unpack(target)?;
    } else if name.ends_with(".tar") {
        tar::Archive::new(Cursor::new(data)).unpack(target)?;
    } else {
        fs::create_dir_all(program.parent().unwrap_or(target))?;
        fs::write(&program, data)?;
    }
    if !program.is_file() {
        bail!("{} is not in {name}", binary.cmd);
    }
    executable(&program)?;
    let command = std::iter::once(program.display().to_string()).chain(binary.args.iter().cloned()).collect();
    Ok((command, variables(&binary.env)))
}

#[cfg(unix)]
fn executable(path: &Path) -> Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(permissions.mode() | 0o111);
    fs::set_permissions(path, permissions)?;
    Ok(())
}

#[cfg(not(unix))]
fn executable(_: &Path) -> Result<()> {
    Ok(())
}

fn run(command: &mut Command) -> Result<()> {
    let output = command.output().context("could not run the installer")?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(if output.stderr.is_empty() { &output.stdout } else { &output.stderr }).trim().to_owned();
        bail!("{message}");
    }
    Ok(())
}

fn install_python(package: &Package, target: &Path) -> Result<Installed> {
    let requirement = match package.package.split_once('@') {
        Some((name, version)) if !name.is_empty() && !version.contains("://") => format!("{}=={}", name.trim(), version.trim()),
        _ => package.package.clone(),
    };
    let name = requirement.split(REQUIREMENT_END).next().unwrap_or_default().to_owned();
    let scripts = target.join("bin");
    run(Command::new(program("uv").context("uv is not installed")?)
        .args(["tool", "install", &requirement])
        .env("UV_TOOL_DIR", target.join("tools"))
        .env("UV_TOOL_BIN_DIR", &scripts))?;
    let script = scripts.join(if cfg!(windows) { format!("{name}.exe") } else { name.clone() });
    if !script.is_file() {
        bail!("{requirement} installs no {name} command");
    }
    let command = std::iter::once(script.display().to_string()).chain(package.args.iter().cloned()).collect();
    Ok((command, variables(&package.env)))
}

fn install_npm(package: &Package, target: &Path) -> Result<Installed> {
    let node = program("node").context("Node.js is not installed")?;
    let npm = program("npm").context("npm is not installed")?;
    fs::write(target.join("package.json"), r#"{"private": true}"#)?;
    run(Command::new(npm)
        .args(["install", &package.package, "--save-exact", "--no-audit", "--no-fund", "--omit=dev"])
        .current_dir(target))?;
    let name = match package.package.rfind('@') {
        Some(at) if at > 0 => &package.package[..at],
        _ => &package.package,
    };
    let module = name.split('/').fold(target.join("node_modules"), |path, part| path.join(part));
    let manifest: Value = serde_json::from_slice(&fs::read(module.join("package.json"))?)?;
    let short = name.rsplit('/').next().unwrap_or(name);
    let bin = match &manifest["bin"] {
        Value::String(bin) => Some(bin.as_str()),
        Value::Object(bins) => {
            bins.get(short).or_else(|| (bins.len() == 1).then(|| bins.values().next()).flatten()).and_then(|bin| bin.as_str())
        }
        _ => None,
    };
    let script = module.join(inside(bin.with_context(|| format!("{name} declares no command to run"))?)?);
    let command = [node.display().to_string(), script.display().to_string()].into_iter().chain(package.args.iter().cloned()).collect();
    Ok((command, variables(&package.env)))
}
