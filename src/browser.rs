use std::collections::{BTreeMap, HashMap};
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::time::{Instant, sleep, timeout, timeout_at};
use tokio_tungstenite::tungstenite::{
    Message, client::IntoClientRequest, protocol::WebSocketConfig,
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};
use url::Url;

use crate::scope::{AGENT, path_note, public_url, sensitive_name, web_url};

const MAX_REQUESTS: usize = 2000;

pub struct Browser {
    _work_dir: tempfile::TempDir,
    child: Child,
    address: SocketAddr,
    token: String,
}

#[derive(Deserialize)]
struct Ready {
    host: IpAddr,
    port: u16,
}

impl Browser {
    pub async fn start(executable: &Path, private_network: bool) -> Result<Self> {
        let work_dir = tempfile::tempdir()?;
        let ready = work_dir.path().join("ready.json");
        let token = uuid::Uuid::new_v4().simple().to_string();
        let mut command = Command::new(executable);
        command
            .args([
                "serve",
                "--host",
                "127.0.0.1",
                "--port",
                "0",
                "--quiet",
                "--user-agent",
                AGENT,
                "--ready-file",
            ])
            .arg(&ready)
            .arg("--storage-dir")
            .arg(work_dir.path())
            .env("OBSCURA_CDP_TOKEN", &token)
            .env_remove("OBSCURA_ALLOW_PRIVATE_NETWORK")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        if private_network {
            command.arg("--allow-private-network");
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("start Obscura at {}", executable.display()))?;
        let address: SocketAddr = timeout(Duration::from_secs(15), async {
            loop {
                match tokio::fs::read(&ready).await {
                    Ok(bytes) => {
                        let status: Ready = serde_json::from_slice(&bytes)?;
                        return Ok::<_, anyhow::Error>(SocketAddr::new(status.host, status.port));
                    }
                    Err(error) if error.kind() == ErrorKind::NotFound => {
                        if let Some(status) = child.try_wait()? {
                            bail!("Obscura exited during startup ({status})");
                        }
                        sleep(Duration::from_millis(25)).await;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        })
        .await
        .context("Obscura startup timed out")??;
        ensure!(
            address.ip().is_loopback(),
            "Obscura must listen on loopback"
        );
        Ok(Self {
            _work_dir: work_dir,
            child,
            address,
            token,
        })
    }

    pub async fn close(mut self) {
        let _ = self.child.kill().await;
    }

    pub async fn render(&self, url: &Url, deadline: Duration, quiet: Duration) -> Render {
        let mut render = Render::default();
        let result = timeout(deadline, self.capture(url, quiet, &mut render)).await;
        render.error = match result {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(error.to_string()),
            Err(_) => Some("page deadline reached".to_owned()),
        };
        render
    }

    async fn capture(&self, url: &Url, quiet: Duration, render: &mut Render) -> Result<()> {
        let mut request =
            format!("ws://{}/devtools/browser", self.address).into_client_request()?;
        request
            .headers_mut()
            .insert("authorization", format!("Bearer {}", self.token).parse()?);
        let config = WebSocketConfig::default()
            .max_message_size(Some(8 * 1024 * 1024))
            .max_frame_size(Some(8 * 1024 * 1024));
        let (wire, _) = connect_async_with_config(request, Some(config), true).await?;
        let mut cdp = Session {
            wire,
            next_id: 0,
            session: None,
            origin: url.origin(),
            render,
            requests: HashMap::new(),
        };
        let target = cdp
            .call("Target.createTarget", json!({"url":"about:blank"}))
            .await?;
        if cdp.session.is_none() {
            let attached = cdp
                .call(
                    "Target.attachToTarget",
                    json!({"targetId":target["targetId"],"flatten":true}),
                )
                .await?;
            cdp.session = Some(
                attached["sessionId"]
                    .as_str()
                    .context("missing CDP session")?
                    .to_owned(),
            );
        }
        cdp.call("Network.enable", json!({})).await?;
        cdp.call(
            "Fetch.enable",
            json!({"patterns":[{"urlPattern":"*","resourceType":"Document"}]}),
        )
        .await?;
        let navigation = cdp
            .call("Page.navigate", json!({"url":url.as_str()}))
            .await?;
        if let Some(error) = navigation["errorText"].as_str() {
            let _ = cdp.wire.close(None).await;
            bail!("navigation failed: {error}");
        }

        let cutoff = Instant::now() + quiet.saturating_mul(4);
        let mut quiet_end = (Instant::now() + quiet).min(cutoff);
        while let Ok(message) = timeout_at(quiet_end, cdp.read()).await {
            if cdp.event(&message?).await? {
                quiet_end = (Instant::now() + quiet).min(cutoff);
            }
            if Instant::now() >= cutoff {
                break;
            }
        }
        let mut result = cdp
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": include_str!("render.js"), "returnByValue": true
                }),
            )
            .await?;
        ensure!(
            result.get("exceptionDetails").is_none(),
            "rendered DOM extraction raised a JavaScript exception"
        );
        cdp.render.snapshot = Some(
            serde_json::from_value(result["result"]["value"].take())
                .context("decode rendered DOM")?,
        );
        let _ = cdp.wire.close(None).await;
        Ok(())
    }
}

#[derive(Default)]
pub struct Render {
    pub snapshot: Option<Snapshot>,
    pub requests: Vec<Request>,
    pub error: Option<String>,
    pub truncated: bool,
}

#[derive(Deserialize)]
pub struct Snapshot {
    pub url: String,
    pub title: String,
    pub description: String,
    pub text: String,
    pub headings: Vec<Value>,
    pub links: Vec<Reference>,
    pub assets: Vec<Reference>,
    pub forms: Vec<Form>,
    pub inputs: Vec<Input>,
    pub outputs: Vec<Value>,
    pub raw: String,
    pub truncated: bool,
}

#[derive(Deserialize)]
pub struct Reference {
    pub url: String,
    pub kind: String,
    pub label: String,
}

#[derive(Deserialize)]
pub struct Form {
    pub action: String,
    pub method: String,
    pub name: String,
    pub id: String,
    pub enctype: String,
}

#[derive(Deserialize, serde::Serialize)]
pub struct Input {
    pub tag: String,
    #[serde(rename = "type")]
    pub input_type: String,
    pub name: String,
    pub id: String,
    pub label: String,
    pub placeholder: String,
    pub required: bool,
    pub disabled: bool,
    pub read_only: bool,
    pub multiple: bool,
    pub editable: bool,
    pub form: Option<usize>,
    #[serde(skip_serializing)]
    pub action_override: Option<String>,
    #[serde(skip_serializing)]
    pub method_override: Option<String>,
}

pub type Headers = BTreeMap<String, String>;

pub struct Request {
    pub url: Url,
    pub method: String,
    pub kind: String,
    pub status: Option<u16>,
    pub mime: Option<String>,
    pub failure: Option<String>,
    pub request_headers: Headers,
    pub response_headers: Headers,
}

impl Request {
    fn response(&mut self, response: &Value) -> bool {
        self.status = status(&response["status"]);
        self.mime = response["mimeType"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        capture_headers(
            &mut self.request_headers,
            &response["requestHeaders"],
            &self.url,
        ) | capture_headers(&mut self.response_headers, &response["headers"], &self.url)
    }
}

struct Session<'a> {
    wire: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    session: Option<String>,
    origin: url::Origin,
    render: &'a mut Render,
    requests: HashMap<String, usize>,
}

impl Session<'_> {
    async fn send(&mut self, method: &str, params: Value) -> Result<u64> {
        self.next_id += 1;
        let mut message = json!({"id":self.next_id,"method":method,"params":params});
        if let Some(session) = &self.session {
            message["sessionId"] = json!(session);
        }
        self.wire
            .send(Message::Text(message.to_string().into()))
            .await?;
        Ok(self.next_id)
    }

    async fn read(&mut self) -> Result<Value> {
        while let Some(message) = self.wire.next().await {
            match message? {
                Message::Text(text) => return Ok(serde_json::from_str(&text)?),
                Message::Close(_) => break,
                _ => {}
            }
        }
        Err(anyhow!("Obscura closed the CDP connection"))
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.send(method, params).await?;
        loop {
            let mut message = self.read().await?;
            if message["id"].as_u64() == Some(id) {
                if let Some(error) = message.get("error") {
                    let code = error["code"].as_i64().unwrap_or_default();
                    bail!("{method} failed (CDP {code})");
                }
                return Ok(message["result"].take());
            }
            self.event(&message).await?;
        }
    }

    async fn event(&mut self, message: &Value) -> Result<bool> {
        let params = &message["params"];
        let id = params["requestId"].as_str().unwrap_or_default();
        let kind = params["type"].as_str().unwrap_or("Other");
        match message["method"].as_str().unwrap_or_default() {
            "Target.attachedToTarget" if self.session.is_none() => {
                self.session = params["sessionId"].as_str().map(str::to_owned);
                Ok(false)
            }
            "Fetch.requestPaused" => {
                let allowed = params["request"]["method"].as_str() == Some("GET")
                    && parse_url(&params["request"]["url"]).is_some_and(|url| {
                        url.origin() == self.origin && path_note(&url).is_none()
                    });
                if allowed {
                    self.send("Fetch.continueRequest", json!({"requestId":id}))
                        .await?;
                } else {
                    self.send(
                        "Fetch.failRequest",
                        json!({"requestId":id,"errorReason":"BlockedByClient"}),
                    )
                    .await?;
                }
                Ok(true)
            }
            "Network.requestWillBeSent" => {
                let request = &params["request"];
                if let Some(index) = self.requests.get(id).copied() {
                    let previous = &mut self.render.requests[index];
                    if params["redirectResponse"].is_object() {
                        self.render.truncated |= previous.response(&params["redirectResponse"]);
                    } else if request["url"].as_str() == Some(previous.url.as_str())
                        || parse_url(&request["url"]).as_ref() == Some(&previous.url)
                    {
                        self.render.truncated |= capture_headers(
                            &mut previous.request_headers,
                            &request["headers"],
                            &previous.url,
                        );
                        return Ok(true);
                    }
                }
                let index = self.insert(
                    id,
                    &request["url"],
                    kind,
                    request["method"].as_str().unwrap_or("GET"),
                );
                if let Some(index) = index {
                    let entry = &mut self.render.requests[index];
                    self.render.truncated |= capture_headers(
                        &mut entry.request_headers,
                        &request["headers"],
                        &entry.url,
                    );
                }
                Ok(true)
            }
            "Network.responseReceived" => {
                let response = &params["response"];
                let url = parse_url(&response["url"]);
                let index = self
                    .requests
                    .get(id)
                    .copied()
                    .filter(|&i| Some(&self.render.requests[i].url) == url.as_ref())
                    .or_else(|| self.insert(id, &response["url"], kind, "UNKNOWN"));
                if let Some(index) = index {
                    self.render.truncated |= self.render.requests[index].response(response);
                }
                Ok(true)
            }
            "Network.loadingFailed" => {
                if let Some(&index) = self.requests.get(id) {
                    self.render.requests[index].failure = Some(
                        params["errorText"]
                            .as_str()
                            .unwrap_or("request failed")
                            .chars()
                            .take(200)
                            .collect(),
                    );
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn insert(&mut self, id: &str, url: &Value, kind: &str, method: &str) -> Option<usize> {
        let url = parse_url(url)?;
        if self.render.requests.len() == MAX_REQUESTS {
            self.render.truncated = true;
            return None;
        }
        let index = self.render.requests.len();
        self.render.requests.push(Request {
            url,
            method: method.to_owned(),
            kind: kind.to_owned(),
            status: None,
            mime: None,
            failure: None,
            request_headers: Headers::new(),
            response_headers: Headers::new(),
        });
        self.requests.insert(id.to_owned(), index);
        Some(index)
    }
}

pub fn header_bytes(headers: &Headers) -> usize {
    headers
        .iter()
        .map(|(name, value)| 64 + name.len() + value.len())
        .sum()
}

fn capture_headers(headers: &mut Headers, fields: &Value, url: &Url) -> bool {
    let Some(fields) = fields.as_object() else {
        return false;
    };
    let mut budget = 8192_usize.saturating_sub(header_bytes(headers));
    let mut truncated = false;
    for (name, value) in fields {
        let Some(value) = value.as_str() else {
            continue;
        };
        if name.len() > 256 || !name.is_ascii() {
            truncated = true;
            continue;
        }
        let name = name.to_ascii_lowercase();
        if headers.contains_key(&name) {
            continue;
        }
        let mut value = value;
        let sanitized;
        if sensitive_name(&name) {
            value = "[redacted]";
        } else if matches!(name.as_str(), "location" | "referer" | "content-location") {
            if let Ok(target) = url.join(value) {
                sanitized = public_url(&target);
                if !target.username().is_empty() || target.password().is_some() {
                    value = "[redacted]";
                } else if sanitized != target.as_str() {
                    value = &sanitized;
                }
            }
        }
        let mut end = value.len().min(2048);
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        truncated |= end != value.len();
        let size = 64 + name.len() + end;
        if let Some(remaining) = budget.checked_sub(size) {
            budget = remaining;
            headers.insert(name, value[..end].to_owned());
        } else {
            truncated = true;
        }
    }
    truncated
}

fn parse_url(value: &Value) -> Option<Url> {
    web_url(Url::parse(value.as_str()?).ok()?)
}

fn status(value: &Value) -> Option<u16> {
    value.as_u64().and_then(|code| u16::try_from(code).ok())
}
