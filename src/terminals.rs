use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use agent_client_protocol_schema::v1::{
    CreateTerminalRequest, CreateTerminalResponse, TerminalExitStatus, TerminalId, TerminalOutputResponse,
};
use anyhow::{Context, Result};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::watch;

use crate::console;

const DEFAULT_LIMIT: usize = 1 << 20;

struct Running {
    output: Arc<Mutex<Output>>,
    exit: watch::Receiver<Option<TerminalExitStatus>>,
    kill: watch::Sender<bool>,
}

#[derive(Default)]
struct Output {
    text: String,
    truncated: bool,
    limit: usize,
}

impl Output {
    fn push(&mut self, chunk: &str) {
        self.text.push_str(chunk);
        if self.text.len() > self.limit {
            let mut cut = self.text.len() - self.limit;
            while !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            self.text.drain(..cut);
            self.truncated = true;
        }
    }
}

#[derive(Default)]
pub struct Terminals {
    running: Mutex<HashMap<String, Running>>,
    next: AtomicU64,
}

impl Terminals {
    pub async fn create(&self, request: CreateTerminalRequest) -> Result<CreateTerminalResponse> {
        let mut command = Command::new(&request.command);
        console::apart(command.as_std_mut());
        let mut child = command
            .args(&request.args)
            .envs(request.env.iter().map(|variable| (variable.name.clone(), variable.value.clone())))
            .current_dir(request.cwd.clone().unwrap_or_else(|| ".".into()))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("could not run {}", request.command))?;
        let limit = request.output_byte_limit.map_or(DEFAULT_LIMIT, |limit| limit as usize);
        let output = Arc::new(Mutex::new(Output { limit, ..Output::default() }));
        let readers = [
            child.stdout.take().map(|pipe| tokio::spawn(collect(pipe, output.clone()))),
            child.stderr.take().map(|pipe| tokio::spawn(collect(pipe, output.clone()))),
        ];
        let (exited, exit) = watch::channel(None);
        let (kill, mut killed) = watch::channel(false);
        tokio::spawn(async move {
            let status = tokio::select! {
                status = child.wait() => status.ok(),
                _ = killed.changed() => {
                    let _ = child.kill().await;
                    child.wait().await.ok()
                }
            };
            for reader in readers.into_iter().flatten() {
                let _ = reader.await;
            }
            let _ = exited.send(Some(exit_status(status)));
        });
        let id = format!("term-{}", self.next.fetch_add(1, Ordering::Relaxed));
        self.lock().insert(id.clone(), Running { output, exit, kill });
        Ok(CreateTerminalResponse::new(id))
    }

    pub fn output(&self, id: &TerminalId) -> Result<TerminalOutputResponse> {
        let running = self.lock();
        let terminal = running.get(id.0.as_ref()).context("unknown terminal")?;
        let output = terminal.output.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(TerminalOutputResponse::new(output.text.clone(), output.truncated).exit_status(terminal.exit.borrow().clone()))
    }

    pub fn snapshot(&self, id: &str) -> Option<String> {
        let running = self.lock();
        let output = running.get(id)?.output.lock().unwrap_or_else(PoisonError::into_inner);
        Some(output.text.clone())
    }

    pub async fn wait(&self, id: &TerminalId) -> Result<TerminalExitStatus> {
        let mut exit = self.lock().get(id.0.as_ref()).context("unknown terminal")?.exit.clone();
        let status = exit.wait_for(Option::is_some).await?.clone();
        Ok(status.unwrap_or_default())
    }

    pub fn kill(&self, id: &TerminalId) -> Result<()> {
        if let Some(terminal) = self.lock().get(id.0.as_ref()) {
            let _ = terminal.kill.send(true);
        }
        Ok(())
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn collect(mut pipe: impl AsyncRead + Unpin, output: Arc<Mutex<Output>>) {
    let mut buffer = [0u8; 8192];
    while let Ok(read) = pipe.read(&mut buffer).await {
        if read == 0 {
            break;
        }
        output.lock().unwrap_or_else(PoisonError::into_inner).push(&String::from_utf8_lossy(&buffer[..read]));
    }
}

fn exit_status(status: Option<std::process::ExitStatus>) -> TerminalExitStatus {
    let code = status.and_then(|status| status.code()).and_then(|code| u32::try_from(code).ok());
    TerminalExitStatus::new().exit_code(code)
}
