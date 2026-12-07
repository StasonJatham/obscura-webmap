use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};
use axum::extract::{
    DefaultBodyLimit, Path, Query, Request, State,
    rejection::{JsonRejection, QueryRejection},
};
use axum::http::{StatusCode, header, uri::Authority};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::get};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::{TcpListener, lookup_host};
use tokio::sync::oneshot;
use tokio::time::timeout;
use url::{Host, Url};
use uuid::Uuid;

use crate::crawl::{self, Options};
use crate::graph::{Coverage, Graph};
use crate::query::{Direction, Operation, SavedGraph, Window, error_json};
use crate::scope::{public_url, web_url};

const RETAINED_SCANS: usize = 4;
const MAX_REQUEST_BODY: usize = 16 * 1024;

#[derive(clap::Args)]
#[command(about = "Start and query crawls over a loopback-only REST API")]
pub struct Args {
    #[arg(value_name = "GRAPH")]
    graph: Option<PathBuf>,
    #[arg(long, default_value = "127.0.0.1:8787")]
    bind: SocketAddr,
    #[arg(long, default_value = "obscura")]
    obscura: PathBuf,
    #[arg(long)]
    allow_private_network: bool,
}

struct Api {
    preloaded: Option<Arc<Snapshot>>,
    scans: Mutex<VecDeque<Scan>>,
    obscura: PathBuf,
    allow_private_network: bool,
}

struct Snapshot {
    graph: SavedGraph,
    summary: Value,
}

impl Snapshot {
    fn new(graph: SavedGraph) -> Self {
        graph.index();
        let summary = graph.summary();
        Self { graph, summary }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Running,
    Cancelling,
    Completed,
    Cancelled,
    Failed,
}

struct Scan {
    id: Uuid,
    url: String,
    status: Status,
    coverage: Coverage,
    stop: Option<oneshot::Sender<()>>,
    result: Option<Arc<Snapshot>>,
    error: Option<String>,
}

impl Scan {
    fn active(&self) -> bool {
        matches!(self.status, Status::Running | Status::Cancelling)
    }

    fn view(&self) -> Value {
        json!({
            "schema_version":1,
            "id":self.id.to_string(),
            "url":self.url,
            "status":self.status,
            "coverage":self.coverage,
            "graph_available":self.result.is_some(),
            "error":self.error,
        })
    }

    fn cancel(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
            self.status = Status::Cancelling;
        }
    }
}

#[derive(Deserialize)]
struct StartScan {
    url: String,
    #[serde(flatten)]
    options: Options,
}

#[derive(Deserialize)]
struct SelectGraph {
    scan_id: Option<String>,
}

#[derive(Deserialize)]
struct SearchParams {
    scan_id: Option<String>,
    q: Option<String>,
    kind: Option<String>,
    limit: Option<u32>,
    offset: Option<usize>,
}

#[derive(Deserialize)]
struct NodeParams {
    scan_id: Option<String>,
    id: String,
    relation: Option<String>,
    #[serde(default)]
    direction: Direction,
    limit: Option<u32>,
    offset: Option<usize>,
}

pub async fn serve(args: Args) -> Result<()> {
    ensure!(
        args.bind.ip().is_loopback(),
        "REST API must bind to a loopback address"
    );
    let preloaded = args
        .graph
        .as_deref()
        .map(SavedGraph::load)
        .transpose()
        .map_err(|error| anyhow!("{error}"))?
        .map(|graph| Arc::new(Snapshot::new(graph)));
    let api = Arc::new(Api {
        preloaded,
        scans: Mutex::new(VecDeque::new()),
        obscura: args.obscura,
        allow_private_network: args.allow_private_network,
    });
    let app = Router::new()
        .route("/v1/scans", get(list_scans).post(start_scan))
        .route("/v1/scans/{id}", get(scan_status).delete(cancel_scan))
        .route("/v1/summary", get(summary))
        .route("/v1/search", get(search))
        .route("/v1/node", get(node))
        .route("/v1/graph", get(export))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY))
        .layer(middleware::from_fn(local_request))
        .with_state(api.clone());
    let listener = TcpListener::bind(args.bind).await?;
    eprintln!(
        "Obscura Webmap API listening on http://{}",
        listener.local_addr()?
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            for scan in api.scans.lock().expect("scan state lock").iter_mut() {
                scan.cancel();
            }
        })
        .await?;
    Ok(())
}

async fn local_request(request: Request, next: Next) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
        .and_then(|host| host.parse::<Authority>().ok());
    if !host.as_ref().is_some_and(is_local)
        || request
            .uri()
            .authority()
            .is_some_and(|authority| !is_local(authority))
    {
        return fail(StatusCode::FORBIDDEN, "invalid_host", "Use a loopback host");
    }
    if request.headers().contains_key(header::ORIGIN) {
        return fail(
            StatusCode::FORBIDDEN,
            "origin_not_allowed",
            "Use a local HTTP client",
        );
    }
    next.run(request).await
}

fn is_local(authority: &Authority) -> bool {
    let host = authority.host();
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

async fn start_scan(
    State(api): State<Arc<Api>>,
    body: Result<Json<StartScan>, JsonRejection>,
) -> Response {
    let Json(body) = match body {
        Ok(body) => body,
        Err(error) => return fail(error.status(), "invalid_request", &error.body_text()),
    };
    let Some(url) = Url::parse(&body.url).ok().and_then(web_url) else {
        return fail(
            StatusCode::BAD_REQUEST,
            "invalid_url",
            "Use an HTTP(S) URL without user info",
        );
    };
    if let Err(message) = body.options.validate() {
        return fail(StatusCode::BAD_REQUEST, "invalid_parameters", message);
    }
    let id = Uuid::new_v4();
    let (stop, cancelled) = oneshot::channel();
    let view = {
        let mut scans = api.scans.lock().expect("scan state lock");
        if let Some(active) = scans.iter().find(|scan| scan.active()) {
            return respond(
                StatusCode::CONFLICT,
                json!({
                    "schema_version":1,
                    "error":{"code":"scan_active","message":"Wait for or cancel the active scan",
                        "scan_id":active.id.to_string()},
                }),
            );
        }
        let scan = Scan {
            id,
            url: public_url(&url),
            status: Status::Running,
            coverage: Coverage {
                pages_remaining: 1,
                ..Coverage::default()
            },
            stop: Some(stop),
            result: None,
            error: None,
        };
        let view = scan.view();
        scans.push_front(scan);
        scans.truncate(RETAINED_SCANS);
        view
    };
    tokio::spawn(run_scan(api, id, url, body.options, cancelled));
    let mut response = respond(StatusCode::ACCEPTED, view);
    response
        .headers_mut()
        .insert(header::LOCATION, format!("/v1/scans/{id}").parse().unwrap());
    response
}

async fn run_scan(
    api: Arc<Api>,
    id: Uuid,
    seed: Url,
    options: Options,
    mut cancelled: oneshot::Receiver<()>,
) {
    let addrs = if api.allow_private_network {
        None
    } else {
        match tokio::select! {
            result = public_addresses(&seed) => Some(result),
            _ = &mut cancelled => None,
        } {
            Some(Ok(addrs)) => Some(addrs),
            Some(Err(error)) => {
                finish(&api, id, Err(error));
                return;
            }
            None => {
                let mut graph = Graph::new(&seed);
                graph.page(&seed);
                graph.coverage.cancelled = true;
                graph.coverage.pages_remaining = 1;
                finish(&api, id, Ok(graph));
                return;
            }
        }
    };
    let result = crawl::run(
        &seed,
        &api.obscura,
        api.allow_private_network,
        addrs.as_deref(),
        options,
        async {
            let _ = cancelled.await;
        },
        |coverage| {
            if let Some(scan) = api
                .scans
                .lock()
                .expect("scan state lock")
                .iter_mut()
                .find(|scan| scan.id == id)
            {
                scan.coverage = coverage;
            }
        },
    )
    .await;
    finish(&api, id, result);
}

fn finish(api: &Api, id: Uuid, result: Result<Graph>) {
    let (status, error, graph) = match result {
        Ok(graph) if graph.coverage.cancelled => (Status::Cancelled, None, Some(graph)),
        Ok(graph) if graph.coverage.pages_rendered == 0 => (
            Status::Failed,
            Some("Obscura rendered no pages. See page errors in the graph.".into()),
            Some(graph),
        ),
        Ok(graph) => (Status::Completed, None, Some(graph)),
        Err(error) => (Status::Failed, Some(error.to_string()), None),
    };
    let snapshot = graph.map(|graph| {
        let coverage = graph.coverage;
        (coverage, Arc::new(Snapshot::new(graph.into())))
    });
    let mut scans = api.scans.lock().expect("scan state lock");
    if let Some(scan) = scans.iter_mut().find(|scan| scan.id == id) {
        scan.status = status;
        scan.error = error;
        scan.stop = None;
        if let Some((coverage, result)) = snapshot {
            scan.coverage = coverage;
            scan.result = Some(result);
        }
    }
}

async fn public_addresses(seed: &Url) -> Result<Vec<SocketAddr>> {
    let port = seed
        .port_or_known_default()
        .context("missing target port")?;
    let addresses: Vec<_> = match seed.host().context("missing target host")? {
        Host::Domain(host) => timeout(Duration::from_secs(8), lookup_host((host, port)))
            .await
            .context("target DNS deadline reached")??
            .collect(),
        Host::Ipv4(ip) => vec![SocketAddr::new(ip.into(), port)],
        Host::Ipv6(ip) => vec![SocketAddr::new(ip.into(), port)],
    };
    ensure!(
        !addresses.is_empty(),
        "target hostname returned no addresses"
    );
    ensure!(
        addresses.iter().all(|address| is_public(address.ip())),
        "target resolves to a non-public address. Use --allow-private-network to serve local targets"
    );
    Ok(addresses)
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return is_public(mapped.into());
            }
            match ip.segments() {
                [0x2001, 0x0000..=0x01ff | 0x0db8, ..] | [0x2002 | 0x3fff, ..] => false,
                [0x2000..=0x3fff, ..] => true,
                _ => false,
            }
        }
    }
}

async fn list_scans(State(api): State<Arc<Api>>) -> Response {
    let scans: Vec<_> = api
        .scans
        .lock()
        .expect("scan state lock")
        .iter()
        .map(Scan::view)
        .collect();
    respond(StatusCode::OK, json!({"schema_version":1,"scans":scans}))
}

async fn scan_status(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    let scans = api.scans.lock().expect("scan state lock");
    match Uuid::parse_str(&id)
        .ok()
        .and_then(|id| scans.iter().find(|scan| scan.id == id))
    {
        Some(scan) => respond(StatusCode::OK, scan.view()),
        None => not_found(),
    }
}

async fn cancel_scan(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    let mut scans = api.scans.lock().expect("scan state lock");
    let Some(scan) = Uuid::parse_str(&id)
        .ok()
        .and_then(|id| scans.iter_mut().find(|scan| scan.id == id))
    else {
        return not_found();
    };
    scan.cancel();
    let status = if scan.active() {
        StatusCode::ACCEPTED
    } else {
        StatusCode::OK
    };
    respond(status, scan.view())
}

fn selected_graph(api: &Api, id: Option<&str>) -> Result<Arc<Snapshot>, Response> {
    let Some(id) = id else {
        return api.preloaded.clone().ok_or_else(|| {
            fail(
                StatusCode::BAD_REQUEST,
                "scan_id_required",
                "Provide a scan_id",
            )
        });
    };
    let scans = api.scans.lock().expect("scan state lock");
    let scan = Uuid::parse_str(id)
        .ok()
        .and_then(|id| scans.iter().find(|scan| scan.id == id))
        .ok_or_else(not_found)?;
    scan.result.clone().ok_or_else(|| respond(StatusCode::CONFLICT, json!({
        "schema_version":1,
        "error":{"code":"graph_unavailable","message":"Check scan status", "scan_status":scan.status}
    })))
}

async fn summary(
    State(api): State<Arc<Api>>,
    params: Result<Query<SelectGraph>, QueryRejection>,
) -> Response {
    let Query(params) = match params {
        Ok(params) => params,
        Err(error) => return invalid_params(error),
    };
    match selected_graph(&api, params.scan_id.as_deref()) {
        Ok(snapshot) => respond(StatusCode::OK, &snapshot.summary),
        Err(response) => response,
    }
}

async fn export(
    State(api): State<Arc<Api>>,
    params: Result<Query<SelectGraph>, QueryRejection>,
) -> Response {
    let Query(params) = match params {
        Ok(params) => params,
        Err(error) => return invalid_params(error),
    };
    match selected_graph(&api, params.scan_id.as_deref()) {
        Ok(snapshot) => respond(StatusCode::OK, &snapshot.graph),
        Err(response) => response,
    }
}

async fn search(
    State(api): State<Arc<Api>>,
    params: Result<Query<SearchParams>, QueryRejection>,
) -> Response {
    let Query(params) = match params {
        Ok(params) => params,
        Err(error) => return invalid_params(error),
    };
    let window = match Window::from_options(params.limit, params.offset) {
        Ok(window) => window,
        Err(error) => return respond(StatusCode::BAD_REQUEST, error),
    };
    execute(
        &api,
        params.scan_id.as_deref(),
        Operation::Search {
            term: params.q,
            kind: params.kind,
            window,
        },
    )
}

async fn node(
    State(api): State<Arc<Api>>,
    params: Result<Query<NodeParams>, QueryRejection>,
) -> Response {
    let Query(params) = match params {
        Ok(params) => params,
        Err(error) => return invalid_params(error),
    };
    let window = match Window::from_options(params.limit, params.offset) {
        Ok(window) => window,
        Err(error) => return respond(StatusCode::BAD_REQUEST, error),
    };
    let relation = params
        .relation
        .as_deref()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect();
    execute(
        &api,
        params.scan_id.as_deref(),
        Operation::Node {
            id: params.id,
            relation,
            direction: params.direction,
            window,
        },
    )
}

fn execute(api: &Api, id: Option<&str>, operation: Operation) -> Response {
    let graph = match selected_graph(api, id) {
        Ok(graph) => graph,
        Err(response) => return response,
    };
    let (value, _) = graph.graph.execute(operation);
    let status = match value["error"]["code"].as_str() {
        Some("node_not_found") => StatusCode::NOT_FOUND,
        Some("ambiguous_node") => StatusCode::CONFLICT,
        Some(_) => StatusCode::BAD_REQUEST,
        None => StatusCode::OK,
    };
    respond(status, value)
}

fn not_found() -> Response {
    fail(
        StatusCode::NOT_FOUND,
        "scan_not_found",
        "Scan ID is unknown or has expired",
    )
}

fn invalid_params(error: QueryRejection) -> Response {
    fail(
        StatusCode::BAD_REQUEST,
        "invalid_parameters",
        &error.body_text(),
    )
}

fn fail(status: StatusCode, code: &str, message: &str) -> Response {
    respond(status, error_json(code, message))
}

fn respond(status: StatusCode, value: impl Serialize) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}
