use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use anyhow::{Context, Result, anyhow};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::console;

const JSONRPC: &str = "2.0";
const INTERNAL_ERROR: i64 = -32603;

#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RpcError {}

pub enum Incoming {
    Request { id: Value, method: String, params: Value },
    Notification { method: String, params: Value },
    Closed,
}

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, RpcError>>>>>;

pub struct Rpc {
    outgoing: mpsc::UnboundedSender<String>,
    pending: Pending,
    next_id: AtomicI64,
    child: Mutex<Child>,
}

impl Rpc {
    pub fn spawn(command: &[String], cwd: &Path, env: &[(String, String)]) -> Result<(Arc<Self>, mpsc::UnboundedReceiver<Incoming>)> {
        let (program, args) = command.split_first().context("the agent command is empty")?;
        let mut command = Command::new(program);
        console::apart(command.as_std_mut());
        let mut child = command
            .args(args)
            .current_dir(cwd)
            .envs(env.iter().cloned())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("could not start {program}"))?;
        let mut stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
        let (outgoing, mut lines) = mpsc::unbounded_channel::<String>();
        let (incoming, received) = mpsc::unbounded_channel();
        let pending: Pending = Arc::default();
        tokio::spawn(async move {
            while let Some(line) = lines.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.write_all(b"\n").await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });
        let answers = pending.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
                route(message, &answers, &incoming).await;
            }
            for (_, waiter) in answers.lock().await.drain() {
                let _ = waiter.send(Err(RpcError { code: INTERNAL_ERROR, message: "the agent stopped".into() }));
            }
            let _ = incoming.send(Incoming::Closed);
        });
        Ok((Arc::new(Self { outgoing, pending, next_id: AtomicI64::new(0), child: Mutex::new(child) }), received))
    }

    pub async fn request<P: Serialize, R: DeserializeOwned>(&self, method: &str, params: &P) -> Result<R> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (waiter, answer) = oneshot::channel();
        self.pending.lock().await.insert(id, waiter);
        self.send(json!({ "jsonrpc": JSONRPC, "id": id, "method": method, "params": params }))?;
        let result = answer.await.map_err(|_| anyhow!("the agent stopped"))??;
        Ok(serde_json::from_value(result)?)
    }

    pub fn notify<P: Serialize>(&self, method: &str, params: &P) -> Result<()> {
        self.send(json!({ "jsonrpc": JSONRPC, "method": method, "params": params }))
    }

    pub fn respond<R: Serialize>(&self, id: Value, result: Result<R>) -> Result<()> {
        match result {
            Ok(result) => self.send(json!({ "jsonrpc": JSONRPC, "id": id, "result": result })),
            Err(error) => self.send(json!({ "jsonrpc": JSONRPC, "id": id, "error": { "code": INTERNAL_ERROR, "message": error.to_string() } })),
        }
    }

    pub async fn stop(&self) {
        let _ = self.child.lock().await.kill().await;
    }

    fn send(&self, message: Value) -> Result<()> {
        self.outgoing.send(message.to_string()).map_err(|_| anyhow!("the agent stopped"))
    }
}

async fn route(message: Value, pending: &Pending, incoming: &mpsc::UnboundedSender<Incoming>) {
    let method = message.get("method").and_then(Value::as_str).map(str::to_owned);
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    match (method, message.get("id").cloned()) {
        (Some(method), Some(id)) => {
            let _ = incoming.send(Incoming::Request { id, method, params });
        }
        (Some(method), None) => {
            let _ = incoming.send(Incoming::Notification { method, params });
        }
        (None, Some(id)) => {
            let Some(id) = id.as_i64() else { return };
            if let Some(waiter) = pending.lock().await.remove(&id) {
                let _ = waiter.send(answer(&message));
            }
        }
        (None, None) => {}
    }
}

fn answer(message: &Value) -> Result<Value, RpcError> {
    match message.get("error") {
        Some(error) => Err(RpcError {
            code: error.get("code").and_then(Value::as_i64).unwrap_or(INTERNAL_ERROR),
            message: error.get("message").and_then(Value::as_str).unwrap_or("the agent refused").to_owned(),
        }),
        None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
    }
}
