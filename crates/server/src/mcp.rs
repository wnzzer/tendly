//! `tendly mcp`: the Tendly tools as a stdio MCP server.
//!
//! This process only relays. It speaks MCP (JSON-RPC 2.0, one message per
//! line) to whichever client launched it and forwards the tool list and each
//! tool call to the running Tendly server, which decides everything
//! (agent.rs). It never opens the database or binds a port.
//!
//! Inside a session Tendly launched, `TENDLY_URL` and
//! `TENDLY_AGENT_TOKEN` say where the server is and which session is
//! calling. Anywhere else it finds the local server the way `tendly status`
//! does, with the deployment's own token when there is one.
use serde_json::{Value, json};
use std::{env, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::Mutex,
};

/// Versions this server can answer as. The tools use nothing newer than the
/// first, so a client asking for any of these gets its own version back.
const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

struct Upstream {
    client: reqwest::Client,
    url: String,
    token: Option<String>,
}

impl Upstream {
    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.url))
            .header("x-tendly-client", "agent");
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        request
    }
    async fn json(&self, request: reqwest::RequestBuilder) -> Result<Value, String> {
        let response = request.send().await.map_err(|_| {
            format!(
                "Tendly is not answering at {}. Start it with `tendly`.",
                self.url
            )
        })?;
        let status = response.status();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        if status.is_success() {
            Ok(body)
        } else {
            Err(body["error"]
                .as_str()
                .map_or_else(|| format!("Tendly answered {status}"), str::to_owned))
        }
    }
    async fn tools(&self) -> Result<Value, String> {
        self.json(
            self.request(reqwest::Method::GET, "/api/agent/tools")
                .timeout(Duration::from_secs(20)),
        )
        .await
    }
    /// No timeout: a call that needs the person's confirmation waits for it,
    /// and the server bounds that wait.
    async fn call(&self, params: &Value) -> Value {
        let body = json!({ "name": params["name"], "arguments": params.get("arguments").cloned().unwrap_or(json!({})) });
        match self
            .json(
                self.request(reqwest::Method::POST, "/api/agent/call")
                    .json(&body),
            )
            .await
        {
            Ok(result) => result,
            Err(message) => {
                json!({ "content": [{ "type": "text", "text": message }], "isError": true })
            }
        }
    }
}

/// Where the local server answers: the address a session Tendly launched is
/// given, or else this machine's port, as `tendly status` finds it.
pub(crate) fn local_url() -> String {
    let url = env::var("TENDLY_URL")
        .ok()
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| {
            let port = env::var("TENDLY_ADDR")
                .ok()
                .and_then(|address| address.rsplit(':').next().map(str::to_owned))
                .unwrap_or_else(|| {
                    crate::DEFAULT_ADDRESS
                        .rsplit(':')
                        .next()
                        .unwrap_or("")
                        .to_owned()
                });
            format!("http://127.0.0.1:{port}")
        });
    url.trim_end_matches('/').to_owned()
}

fn locate() -> Upstream {
    let injected = env::var("TENDLY_URL").ok().filter(|url| !url.is_empty());
    let url = local_url();
    let token = env::var("TENDLY_AGENT_TOKEN")
        .ok()
        .filter(|token| injected.is_some() && !token.is_empty())
        .or_else(crate::security::existing_token);
    // What a session was given with its own token is Tendly on this machine,
    // also where that is bound to one of the machine's other addresses.
    let own = injected.is_some() && env::var_os("TENDLY_AGENT_TOKEN").is_some();
    Upstream {
        client: client_for(&url, own),
        url,
        token,
    }
}

/// The client that reaches `url`. This process inherits its client's
/// environment, and a session whose endpoint has a proxy runs with every
/// proxy variable set and `NO_PROXY` empty (launch.rs `route_through`): left
/// to read them, a request for Tendly on this machine would go to the proxy,
/// fail, and leave the client without any of these tools. Tendly on this
/// machine is never reached through a proxy.
fn client_for(url: &str, own: bool) -> reqwest::Client {
    let builder = reqwest::Client::builder();
    let builder = if own || loopback(url) {
        builder.no_proxy()
    } else {
        builder
    };
    builder.build().unwrap_or_else(|_| reqwest::Client::new())
}

fn loopback(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    match url.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn reply(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}
fn failure(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

async fn answer(upstream: &Upstream, message: Value) -> Option<Value> {
    // A notification has no id and gets no answer, whatever it says.
    let id = message.get("id").cloned()?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    Some(match message["method"].as_str().unwrap_or("") {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or("");
            let version = PROTOCOL_VERSIONS
                .iter()
                .find(|version| **version == asked)
                .unwrap_or(&PROTOCOL_VERSIONS[0]);
            // Instructions come from the server, so they describe the tools it
            // actually has. Unreachable now is not a reason to refuse to start.
            let instructions = upstream
                .tools()
                .await
                .ok()
                .and_then(|tools| tools["instructions"].as_str().map(str::to_owned))
                .unwrap_or_else(|| crate::agent::INSTRUCTIONS.to_owned());
            reply(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "tendly", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": instructions,
                }),
            )
        }
        "ping" => reply(id, json!({})),
        "tools/list" => match upstream.tools().await {
            Ok(tools) => reply(id, json!({ "tools": tools["tools"] })),
            Err(message) => failure(id, -32603, &message),
        },
        "tools/call" => reply(id, upstream.call(&params).await),
        _ => failure(id, -32601, "Method not found"),
    })
}

pub async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let upstream = Arc::new(locate());
    let stdout = Arc::new(Mutex::new(tokio::io::stdout()));
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut tasks = tokio::task::JoinSet::new();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let message = match serde_json::from_str::<Value>(&line) {
            Ok(message) => message,
            Err(_) => {
                let text = failure(Value::Null, -32700, "Parse error").to_string();
                let mut out = stdout.lock().await;
                out.write_all(format!("{text}\n").as_bytes()).await?;
                out.flush().await?;
                continue;
            }
        };
        // Each request on its own task: a call waiting for a confirmation must
        // not hold up a ping or the next call.
        let (upstream, stdout) = (upstream.clone(), stdout.clone());
        tasks.spawn(async move {
            if let Some(response) = answer(&upstream, message).await {
                let mut out = stdout.lock().await;
                let _ = out.write_all(format!("{response}\n").as_bytes()).await;
                let _ = out.flush().await;
            }
        });
        while tasks.try_join_next().is_some() {}
    }
    // Stdin closed: let answers already under way finish before exiting.
    while tasks.join_next().await.is_some() {}
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn offline() -> Upstream {
        Upstream {
            client: reqwest::Client::new(),
            url: "http://127.0.0.1:9".into(),
            token: None,
        }
    }

    #[tokio::test]
    async fn initialize_negotiates_and_carries_instructions_even_offline() {
        let upstream = offline();
        let answer = answer(&upstream, json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}})).await.unwrap();
        assert_eq!(answer["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(answer["result"]["serverInfo"]["name"], "tendly");
        assert!(
            answer["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("tendly_status")
        );
        let unknown = super::answer(&upstream, json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}})).await.unwrap();
        assert_eq!(unknown["result"]["protocolVersion"], PROTOCOL_VERSIONS[0]);
    }

    #[tokio::test]
    async fn notifications_get_no_answer_and_unknown_methods_an_error() {
        let upstream = offline();
        assert!(
            answer(
                &upstream,
                json!({"jsonrpc":"2.0","method":"notifications/initialized"})
            )
            .await
            .is_none()
        );
        let unknown = answer(
            &upstream,
            json!({"jsonrpc":"2.0","id":"x","method":"resources/list"}),
        )
        .await
        .unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
        assert_eq!(
            answer(&upstream, json!({"jsonrpc":"2.0","id":3,"method":"ping"}))
                .await
                .unwrap()["result"],
            json!({})
        );
    }

    #[tokio::test]
    async fn an_unreachable_server_is_a_tool_error_the_model_can_read() {
        let upstream = offline();
        let call = answer(
            &upstream,
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"tendly_status"}}),
        )
        .await
        .unwrap();
        assert_eq!(call["result"]["isError"], true);
        assert!(
            call["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("not answering")
        );
        let list = answer(
            &upstream,
            json!({"jsonrpc":"2.0","id":5,"method":"tools/list"}),
        )
        .await
        .unwrap();
        assert_eq!(list["error"]["code"], -32603);
    }

    #[test]
    fn only_tendly_on_this_machine_skips_the_proxy() {
        assert!(loopback("http://127.0.0.1:28789"));
        assert!(loopback("http://localhost:28789/"));
        assert!(loopback("http://[::1]:28789"));
        assert!(!loopback("http://192.168.1.5:28789"));
        assert!(!loopback("https://tendly.example.ts.net"));
        assert!(!loopback("not a url"));
    }

    const PROXIED_CHILD: &str = "TENDLY_TEST_MCP_PROXIED_CHILD";

    /// A client whose endpoint has a proxy launches this relay with every
    /// proxy variable pointing at it and `NO_PROXY` empty (launch.rs
    /// `route_through`). The relay must still reach Tendly here: through the
    /// proxy it got nothing, and agy dropped the tools without a word.
    /// Environment variables are process-wide, so the proxied half runs in a
    /// child of this test binary.
    #[test]
    fn the_tools_reach_tendly_here_even_when_the_launch_has_a_proxy() {
        if env::var_os(PROXIED_CHILD).is_some() {
            return proxied_child();
        }
        let dead = "http://127.0.0.1:9";
        let mut command = std::process::Command::new(env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "mcp::tests::the_tools_reach_tendly_here_even_when_the_launch_has_a_proxy",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(PROXIED_CHILD, "1")
            .env("NO_PROXY", "")
            .env("no_proxy", "");
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            command.env(key, dead);
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }

    fn proxied_child() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let body = r#"{"instructions":"here","tools":[{"name":"tendly_report"}]}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let upstream = Upstream {
            client: client_for(&url, false),
            url,
            token: None,
        };
        let list = tokio::runtime::Runtime::new().unwrap().block_on(answer(
            &upstream,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        ));
        let list = list.unwrap();
        assert_eq!(
            list["result"]["tools"][0]["name"], "tendly_report",
            "{list}"
        );
        // The same at an address of this machine that is not loopback, where it
        // has one: only a session's own server is known to be this machine.
        let Some(address) = own_address() else {
            return;
        };
        let listener = std::net::TcpListener::bind((address, 0)).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0u8; 4096]);
                let _ = stream.write_all(
                    b"HTTP/1.1 204 No Content\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                );
            }
        });
        let ask = |own| {
            let request = client_for(&url, own).get(&url).send();
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(request)
                .is_ok()
        };
        assert!(ask(true));
        assert!(!ask(false), "anything else goes through the proxy");
    }

    pub(crate) const RELAY_CHILD: &str = "TENDLY_TEST_MCP_RELAY_CHILD";

    /// The relay as a session's client starts it: this test binary again, with
    /// the environment of a launch
    /// (`api_tests::endpoint_network_tests::a_worker_behind_a_proxy_still_reaches_tendly_here`).
    #[tokio::test]
    async fn the_relay_of_a_launch() {
        if env::var_os(RELAY_CHILD).is_none() {
            return;
        }
        let asked = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"tendly_report","arguments":{"state":"progress"}}});
        let said = answer(&locate(), asked).await.unwrap();
        assert_eq!(said["result"]["content"][0]["text"], "heard", "{said}");
    }

    /// The address this machine would reach others from. Nothing is sent.
    pub(crate) fn own_address() -> Option<std::net::IpAddr> {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect("192.0.2.1:9").ok()?;
        let address = socket.local_addr().ok()?.ip();
        (!address.is_loopback() && !address.is_unspecified()).then_some(address)
    }
}
