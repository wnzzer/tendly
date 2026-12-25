//! The Codex app-server over stdio, for what only asks it questions: account
//! management, history and file search. One request is outstanding at a time.
//!
//! Nothing it writes to stderr is kept: that can carry configuration and
//! authentication details.
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use tendly_runtime::{SpawnSpec, process, process::OwnedGroup};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Take},
    process::{Child, ChildStdin, ChildStdout},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The program could not be launched.
    NotStarted,
    /// It answered with a JSON-RPC error; the code is its own.
    Refused(i64),
    TimedOut,
    /// It exited, or wrote more than it was allowed to.
    Closed,
}

pub struct AppServer {
    child: Child,
    group: OwnedGroup,
    input: Option<ChildStdin>,
    output: BufReader<Take<ChildStdout>>,
    /// The line being read. It outlives a cancelled read, which leaves what it
    /// had read so far here.
    line: Vec<u8>,
    sequence: u64,
    notifications: Vec<Value>,
}

impl AppServer {
    /// Start `spec`'s Codex as an app-server that may write `max_output` bytes
    /// in all, and introduce Tendly to it as `name`.
    pub async fn start(spec: &SpawnSpec, name: &str, max_output: u64) -> Result<Self, Error> {
        let mut server = Self::spawn(spec, &spec.cwd, max_output)?;
        let info = json!({"name": name, "title": "Tendly", "version": env!("CARGO_PKG_VERSION")});
        match server
            .request("initialize", json!({"clientInfo": info}))
            .await
        {
            Ok(_) => {
                server
                    .write(&json!({"method": "initialized", "params": {}}))
                    .await?
            }
            Err(error) => {
                server.close().await;
                return Err(error);
            }
        }
        Ok(server)
    }
    fn spawn(spec: &SpawnSpec, cwd: &Path, max_output: u64) -> Result<Self, Error> {
        let mut command =
            crate::bridge::client_command(spec, &["app-server"]).map_err(|_| Error::NotStarted)?;
        command
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|_| Error::NotStarted)?;
        let output = child.stdout.take().ok_or(Error::NotStarted)?;
        Ok(Self {
            group: OwnedGroup::new(child.id()),
            input: child.stdin.take(),
            output: BufReader::new(output.take(max_output)),
            child,
            line: Vec::new(),
            sequence: 0,
            notifications: Vec::new(),
        })
    }
    async fn write(&mut self, message: &Value) -> Result<(), Error> {
        let input = self.input.as_mut().ok_or(Error::Closed)?;
        input
            .write_all(format!("{message}\n").as_bytes())
            .await
            .map_err(|_| Error::Closed)
    }
    /// The next message that is not a request of the server's own. Those (to
    /// host a token, say) are refused: Tendly offers none.
    async fn next(&mut self) -> Result<Value, Error> {
        loop {
            let read = self.output.read_until(b'\n', &mut self.line).await;
            if read.map_err(|_| Error::Closed)? == 0 {
                return Err(Error::Closed);
            }
            let message = serde_json::from_slice::<Value>(&self.line);
            self.line.clear();
            let Ok(message) = message else { continue };
            if message.get("id").is_some() && message.get("method").is_some() {
                let refusal = json!({"code": -32601, "message": "Not supported by Tendly"});
                self.write(&json!({"id": message["id"], "error": refusal}))
                    .await?;
                continue;
            }
            return Ok(message);
        }
    }
    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        self.sequence += 1;
        let id = self.sequence;
        tokio::time::timeout(REQUEST_TIMEOUT, async {
            self.write(&json!({"id": id, "method": method, "params": params}))
                .await?;
            loop {
                let mut message = self.next().await?;
                if message["id"] == id {
                    return match message.get("error").filter(|error| !error.is_null()) {
                        Some(error) => Err(Error::Refused(error["code"].as_i64().unwrap_or(0))),
                        None => Ok(message["result"].take()),
                    };
                }
                if message.get("method").is_some() && self.notifications.len() < 64 {
                    self.notifications.push(message);
                }
            }
        })
        .await
        .unwrap_or(Err(Error::TimedOut))
    }
    /// The parameters of the first `method` notification that `wanted` accepts,
    /// whether it has already come or is still to. Safe to cancel.
    pub async fn notified(
        &mut self,
        method: &str,
        wanted: impl Fn(&Value) -> bool,
    ) -> Result<Value, Error> {
        let matches = |message: &Value| message["method"] == method && wanted(&message["params"]);
        if let Some(index) = self.notifications.iter().position(&matches) {
            return Ok(self.notifications.swap_remove(index)["params"].take());
        }
        loop {
            let mut message = self.next().await?;
            if matches(&message) {
                return Ok(message["params"].take());
            }
        }
    }
    /// End the connection and wait for the process to go. Dropping it stops
    /// the process too, without waiting.
    pub async fn close(mut self) {
        self.input = None;
        process_stop(&mut self.group, &mut self.child).await;
    }
}

/// Stop a client started by [`crate::bridge::client_command`] and everything it
/// started, asking first.
pub async fn process_stop(group: &mut OwnedGroup, child: &mut Child) {
    let had_group = group.pid().is_some_and(process::terminate_group);
    let _ = tokio::time::timeout(Duration::from_millis(1000), child.wait()).await;
    if had_group {
        group.kill();
    }
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    group.release();
}
