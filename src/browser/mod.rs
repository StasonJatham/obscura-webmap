mod session;

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, protocol::WebSocketConfig};
use url::Url;

use crate::scope::AGENT;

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
        session::capture(wire, url, quiet, render).await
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

pub(crate) fn header_bytes(headers: &Headers) -> usize {
    headers
        .iter()
        .map(|(name, value)| 64 + name.len() + value.len())
        .sum()
}
