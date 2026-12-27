//! Stand-in clients for tests: real child processes, found in place of any the
//! machine has.
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

fn directory(state_dir: &Path) -> PathBuf {
    state_dir.join("test-clients")
}

/// The stand-in for `command`, when this test installed one.
pub fn find(state_dir: &Path, command: &str) -> Option<String> {
    let path = directory(state_dir).join(format!("{command}.mjs"));
    path.is_file().then(|| path.to_string_lossy().into_owned())
}

/// What a stand-in web server was asked: the address as it arrived, whole when
/// it came through it as a proxy, and the headers.
#[derive(Clone, Debug)]
pub struct Asked {
    pub uri: String,
    pub headers: axum::http::HeaderMap,
}
impl Asked {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }
}

/// A stand-in endpoint, and equally a stand-in HTTP proxy: it answers every
/// request with `status` and `body` and keeps what it was asked.
pub async fn web(status: u16, body: Value) -> (String, Arc<Mutex<Vec<Asked>>>) {
    web_at(std::net::Ipv4Addr::LOCALHOST.into(), status, body).await
}

/// The same at another address of this machine.
pub async fn web_at(
    at: std::net::IpAddr,
    status: u16,
    body: Value,
) -> (String, Arc<Mutex<Vec<Asked>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = asked.clone();
    let app = axum::Router::new().fallback(move |request: axum::extract::Request| {
        kept.lock().unwrap().push(Asked {
            uri: request.uri().to_string(),
            headers: request.headers().clone(),
        });
        let status = axum::http::StatusCode::from_u16(status).unwrap();
        std::future::ready((status, axum::Json(body.clone())))
    });
    let listener = tokio::net::TcpListener::bind((at, 0)).await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, asked)
}

/// Run `script`, a Node module, whenever `command` is started.
pub fn install(state_dir: &Path, command: &str, script: &str) {
    let path = directory(state_dir).join(format!("{command}.mjs"));
    fs::create_dir_all(directory(state_dir)).unwrap();
    fs::write(&path, format!("#!/usr/bin/env node\n{script}")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

/// A Codex app-server that gives each method the result named for it. A list
/// is used up one result at a time, its last one repeating; `{"$error": code}`
/// refuses, `{"$exit": true}` quits, and `{"$then": [message, result]}` sends a
/// notification after the result.
pub fn codex(state_dir: &Path, answers: &Value) {
    let script = r#"
import { appendFileSync } from 'node:fs';
import { createInterface } from 'node:readline';
if (process.argv.slice(2).join(' ') !== 'app-server') process.exit(9);
if (process.env.TENDLY_TOKEN || Object.keys(process.env).some(key => key.startsWith('TENDLY_SECRET_'))) process.exit(8);
const answers = ANSWERS;
const log = new URL('./requests.log', import.meta.url);
const send = message => process.stdout.write(JSON.stringify(message) + '\n');
process.stdout.write('not json: a warning some clients print\n');
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  appendFileSync(log, JSON.stringify({ method, params }) + '\n');
  if (id === undefined || !method) continue;
  let answer = answers[method] ?? {};
  if (Array.isArray(answer)) answer = answer.length > 1 ? answer.shift() : answer[0];
  if (answer.$exit) process.exit(1);
  if (answer.$error) send({ id, error: { code: answer.$error, message: 'private native diagnostic' } });
  else if (answer.$then) { send({ id, result: answer.$then[1] }); send(answer.$then[0]); }
  else send({ id, result: answer });
}
"#;
    install(
        state_dir,
        "codex",
        &script.replace("ANSWERS", &answers.to_string()),
    );
}

/// What [`codex`] was asked, as `{method, params}`.
pub fn requests(state_dir: &Path) -> Vec<Value> {
    fs::read_to_string(directory(state_dir).join("requests.log"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
pub fn methods(state_dir: &Path) -> Vec<String> {
    requests(state_dir)
        .iter()
        .filter_map(|request| request["method"].as_str().map(str::to_owned))
        .collect()
}
