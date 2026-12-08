use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::browser::{Headers, Render, Request, header_bytes};
use crate::discovery::{Discovery, Source};
use crate::scope::{PathNote, UrlParameter, path_note, public_url, resolve, url_parameters};

const MAX_NODES: usize = 250_000;
const MAX_EDGES: usize = 500_000;
const MAX_HEADER_BYTES: usize = 32 * 1024 * 1024;

#[derive(Serialize)]
pub struct Graph {
    pub(crate) schema_version: u32,
    pub seed: String,
    pub coverage: Coverage,
    pub(crate) nodes: BTreeMap<String, Node>,
    pub(crate) edges: BTreeSet<Edge>,
    #[serde(skip)]
    header_bytes: usize,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Coverage {
    pub pages_attempted: usize,
    pub pages_rendered: usize,
    pub page_errors: usize,
    pub pages_remaining: usize,
    pub urls_omitted: usize,
    pub sitemaps_remaining: usize,
    pub pages_truncated: usize,
    pub graph_limit_reached: bool,
    pub header_limit_reached: bool,
    pub cancelled: bool,
    pub elapsed_ms: u128,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Node {
    pub(crate) kind: Cow<'static, str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub(crate) details: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) url_parameters: Vec<UrlParameter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) path_note: Option<PathNote>,
}

#[derive(Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(crate) struct Edge {
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) relation: Cow<'static, str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) resource_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) mime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) failure: Option<String>,
    #[serde(default, skip_serializing_if = "Headers::is_empty")]
    pub(crate) request_headers: Headers,
    #[serde(default, skip_serializing_if = "Headers::is_empty")]
    pub(crate) response_headers: Headers,
}

impl Graph {
    pub fn new(seed: &Url) -> Self {
        Self {
            schema_version: 1,
            seed: public_url(seed),
            coverage: Coverage::default(),
            nodes: BTreeMap::new(),
            edges: BTreeSet::new(),
            header_bytes: 0,
        }
    }

    fn node(
        &mut self,
        id: &str,
        kind: &'static str,
        resource: Option<(&Url, String)>,
        details: Value,
    ) {
        if let Some(node) = self.nodes.get_mut(id) {
            if !details.is_null() {
                node.details = details;
            }
        } else if self.nodes.len() < MAX_NODES {
            let (path_note, url) = match resource {
                Some((original, public)) => (path_note(original), Some(public)),
                None => (None, None),
            };
            self.nodes.insert(
                id.to_owned(),
                Node {
                    kind: Cow::Borrowed(kind),
                    url_parameters: url.as_deref().map_or_else(Vec::new, url_parameters),
                    url,
                    details,
                    path_note,
                },
            );
        } else {
            self.coverage.graph_limit_reached = true;
        }
    }

    pub fn page(&mut self, url: &Url) -> String {
        self.resource("page", url, Value::Null)
    }

    fn resource(&mut self, kind: &'static str, url: &Url, details: Value) -> String {
        let public = public_url(url);
        let id = format!("{kind}:{public}");
        self.node(&id, kind, Some((url, public)), details);
        id
    }

    fn endpoint(&mut self, method: &str, url: &Url) -> String {
        let public = public_url(url);
        let id = format!("endpoint:{method} {public}");
        if !self.nodes.contains_key(&id) {
            self.node(
                &id,
                "endpoint",
                Some((url, public)),
                json!({"method":method}),
            );
        }
        id
    }

    fn host_edge(&mut self, from: &str, url: &Url, relation: &'static str) {
        let Some(host) = url.host_str() else { return };
        let id = format!("host:{host}");
        if !self.nodes.contains_key(&id) {
            self.node(&id, "host", None, json!({"name":host}));
        }
        self.edge(from, &id, relation, None, None);
    }

    fn edge(
        &mut self,
        from: &str,
        to: &str,
        relation: &'static str,
        label: Option<String>,
        request: Option<&Request>,
    ) {
        if self.edges.len() >= MAX_EDGES {
            self.coverage.graph_limit_reached = true;
        } else if self.nodes.contains_key(from) && self.nodes.contains_key(to) {
            let mut size = 0;
            let mut request_headers = Headers::new();
            let mut response_headers = Headers::new();
            if let Some(request) = request {
                let bytes = header_bytes(&request.request_headers)
                    + header_bytes(&request.response_headers);
                if self.header_bytes + bytes <= MAX_HEADER_BYTES {
                    size = bytes;
                    request_headers = request.request_headers.clone();
                    response_headers = request.response_headers.clone();
                } else {
                    self.coverage.header_limit_reached = true;
                }
            }
            if self.edges.insert(Edge {
                from: from.to_owned(),
                to: to.to_owned(),
                relation: Cow::Borrowed(relation),
                label,
                resource_type: request.map(|r| r.kind.clone()),
                status: request.and_then(|r| r.status),
                mime: request.and_then(|r| r.mime.clone()),
                failure: request.and_then(|r| r.failure.clone()),
                request_headers,
                response_headers,
            }) {
                self.header_bytes += size;
            }
        }
    }

    pub fn discovery(&mut self, seed: &Url, discovery: Discovery) -> Vec<Url> {
        let seed_id = self.page(seed);
        let mut pages = Vec::new();
        if let Some(robots) = discovery.robots {
            let from = self.metadata("robots", &robots);
            self.edge(&seed_id, &from, "has_robots", None, None);
            for (directive, pattern) in discovery.hints {
                let id = format!("path_hint:{directive} {pattern}");
                self.node(
                    &id,
                    "path_hint",
                    None,
                    json!({"directive":directive,"pattern":pattern}),
                );
                self.edge(&from, &id, "declares_path_hint", None, None);
            }
        }
        let robots_url = seed.join("/robots.txt").ok();
        for (parent, sitemap) in discovery.sitemap_links {
            let to = self.resource("sitemap", &sitemap, Value::Null);
            let from = match parent {
                Some(parent) if Some(&parent) == robots_url.as_ref() => {
                    self.resource("robots", &parent, Value::Null)
                }
                Some(parent) => self.resource("sitemap", &parent, Value::Null),
                None => seed_id.clone(),
            };
            self.edge(&from, &to, "references_sitemap", None, None);
        }
        for sitemap in discovery.sitemaps {
            let id = self.metadata("sitemap", &sitemap.source);
            for url in sitemap.pages {
                let to = self.page(&url);
                self.edge(&id, &to, "lists_page", None, None);
                if url.origin() == seed.origin() {
                    pages.push(url);
                }
            }
        }
        self.coverage.sitemaps_remaining = discovery.skipped_sitemaps;
        self.coverage.urls_omitted += discovery.omitted_entries;
        pages
    }

    fn metadata(&mut self, kind: &'static str, source: &Source) -> String {
        let details = if source.status.is_some() || source.error.is_some() {
            json!({"status":source.status,"error":source.error,"effective_url":source.effective_url.as_ref().map(public_url)})
        } else {
            Value::Null
        };
        let id = self.resource(kind, &source.url, details);
        let relation = if source.status.is_some() {
            "served_by"
        } else {
            "attempts_host"
        };
        self.host_edge(
            &id,
            source.effective_url.as_ref().unwrap_or(&source.url),
            relation,
        );
        id
    }

    pub fn rendered(&mut self, url: &Url, render: Render) -> Vec<Url> {
        let source = self.page(url);
        let mut page = source.clone();
        let mut discovered = Vec::new();
        let final_url = render
            .snapshot
            .as_ref()
            .and_then(|snapshot| resolve(url, &snapshot.url));
        let outside = final_url
            .as_ref()
            .is_some_and(|target| target.origin() != url.origin());
        let error = if outside {
            if let Some(target) = &final_url {
                let to = self.page(target);
                self.edge(&source, &to, "lands_on", None, None);
            }
            Some("navigation landed outside the crawl origin".to_owned())
        } else {
            render.error
        };

        self.coverage.pages_attempted += 1;
        self.coverage.page_errors += usize::from(error.is_some());
        self.coverage.pages_rendered += usize::from(render.snapshot.is_some() && !outside);
        self.coverage.pages_truncated += usize::from(
            render.truncated
                || render
                    .snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.truncated),
        );

        if let Some(snapshot) = render.snapshot.filter(|_| !outside) {
            let final_url = final_url.unwrap_or_else(|| url.clone());
            page = self.resource(
                "page",
                &final_url,
                json!({
                    "rendered":true, "title":snapshot.title, "description":snapshot.description,
                    "text":snapshot.text, "headings":snapshot.headings,
                }),
            );
            if source != page {
                self.edge(&source, &page, "lands_on", None, None);
            }
            for link in snapshot.links {
                if let Some(target) = resolve(&final_url, &link.url) {
                    let to = self.page(&target);
                    let relation = match link.kind.as_str() {
                        "frame" => "embeds_page",
                        "canonical" => "canonical_url",
                        "service-desc" => "links_api_description",
                        _ => "links_to",
                    };
                    let label = (!link.label.is_empty()).then_some(link.label);
                    self.edge(&page, &to, relation, label, None);
                    if target.origin() == url.origin() {
                        discovered.push(target);
                    }
                }
            }
            for asset in snapshot.assets {
                if let Some(target) = resolve(&final_url, &asset.url) {
                    let to = self.resource("asset", &target, Value::Null);
                    self.edge(&page, &to, "declares_asset", Some(asset.kind), None);
                }
            }
            let mut forms = Vec::new();
            for (index, form) in snapshot.forms.into_iter().enumerate() {
                let id = format!("form:{page}:{index}");
                self.node(
                    &id,
                    "form",
                    None,
                    json!({"name":form.name,"id":form.id,"method":form.method,"enctype":form.enctype}),
                );
                self.edge(&page, &id, "contains_form", None, None);
                let action = (!form.action.is_empty())
                    .then(|| resolve(&final_url, &form.action))
                    .flatten();
                if let Some(action) = action.as_ref().filter(|_| form.method != "DIALOG") {
                    let to = self.endpoint(&form.method, action);
                    self.edge(&id, &to, "declares_action", None, None);
                }
                forms.push((id, action, form.method));
            }
            for (index, input) in snapshot.inputs.into_iter().enumerate() {
                let form = input.form.and_then(|form| forms.get(form));
                let owner = form.map_or(&page, |(id, ..)| id);
                let id = format!("input:{page}:{index}");
                self.node(&id, "input", None, json!(&input));
                self.edge(owner, &id, "contains_input", None, None);
                let Some((_, action, method)) = form.filter(|(_, _, method)| !method.is_empty())
                else {
                    continue;
                };
                let action_override = input.action_override.as_deref();
                let method_override = input.method_override.as_deref();
                let action = match (action_override, method_override) {
                    (Some(url), _) if !url.is_empty() => resolve(&final_url, url).map(Cow::Owned),
                    (None, Some(_)) => action.as_ref().map(Cow::Borrowed),
                    _ => None,
                };
                let method = method_override.unwrap_or(method);
                if let Some(action) = action.filter(|_| method != "DIALOG") {
                    let to = self.endpoint(method, &action);
                    self.edge(&id, &to, "declares_action", None, None);
                }
            }
            for (index, output) in snapshot.outputs.into_iter().enumerate() {
                let id = format!("output:{page}:{index}");
                self.node(&id, "output", None, output);
                self.edge(&page, &id, "contains_output", None, None);
            }
            self.open_api(&page, &final_url, &snapshot.raw);
        }
        if let Some(error) = error {
            self.node(
                &source,
                "page",
                None,
                json!({"rendered":false,"error":error}),
            );
        }
        for request in &render.requests {
            let (to, relation) = match request.kind.as_str() {
                "Document" => (self.page(&request.url), "loads_document"),
                "Fetch" | "XHR" | "EventSource" | "WebSocket" | "Ping" => (
                    self.endpoint(&request.method, &request.url),
                    "calls_endpoint",
                ),
                "Other"
                    if request
                        .mime
                        .as_ref()
                        .is_some_and(|mime| mime.contains("json")) =>
                {
                    (
                        self.endpoint(&request.method, &request.url),
                        "calls_endpoint",
                    )
                }
                _ => (
                    self.resource("asset", &request.url, Value::Null),
                    "loads_asset",
                ),
            };
            self.edge(&page, &to, relation, None, Some(request));
            if request.status.is_some_and(|status| status >= 100) {
                self.host_edge(&page, &request.url, "accesses_host");
                self.host_edge(&to, &request.url, "served_by");
            } else {
                self.host_edge(&page, &request.url, "attempts_host");
            }
        }
        discovered
    }

    fn open_api(&mut self, page: &str, document: &Url, raw: &str) {
        let Ok(value) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        if !value["openapi"].is_string() && !value["swagger"].is_string() {
            return;
        }
        let Some(paths) = value["paths"].as_object() else {
            return;
        };
        let base = value["servers"][0]["url"]
            .as_str()
            .or_else(|| value["basePath"].as_str())
            .and_then(|server| resolve(document, server))
            .or_else(|| document.join("/").ok());
        let Some(base) = base else { return };
        for (path, operations) in paths.iter().take(4000) {
            if !path.starts_with('/') || path.starts_with("//") {
                continue;
            }
            let origin = base.origin().ascii_serialization();
            let Ok(url) = Url::parse(&format!(
                "{}{}{}",
                origin,
                base.path().trim_end_matches('/'),
                path
            )) else {
                continue;
            };
            let Some(operations) = operations.as_object() else {
                continue;
            };
            for (method, operation) in operations {
                if matches!(
                    method.as_str(),
                    "get" | "put" | "post" | "delete" | "options" | "head" | "patch" | "trace"
                ) {
                    let to = self.endpoint(&method.to_ascii_uppercase(), &url);
                    let parameters = declared_url_parameters(
                        &value,
                        operations.get("parameters"),
                        operation.get("parameters"),
                    );
                    if !parameters.is_empty() {
                        if let Some(node) = self.nodes.get_mut(&to) {
                            node.details["declared_url_parameters"] = json!(parameters);
                        }
                    }
                    let label = operation["summary"]
                        .as_str()
                        .or_else(|| operation["operationId"].as_str())
                        .map(|text| text.chars().take(200).collect());
                    self.edge(page, &to, "declares_operation", label, None);
                }
            }
        }
    }

    pub fn write_dot(&self, mut out: impl Write) -> io::Result<()> {
        writeln!(out, "digraph webmap {{")?;
        for (id, node) in &self.nodes {
            let label = node
                .url
                .as_deref()
                .or_else(|| node.details["label"].as_str().filter(|s| !s.is_empty()))
                .or_else(|| node.details["pattern"].as_str())
                .unwrap_or(id);
            writeln!(out, "  {} [label={}];", json!(id), json!(label))?;
        }
        for edge in &self.edges {
            writeln!(
                out,
                "  {} -> {} [label={}];",
                json!(edge.from),
                json!(edge.to),
                json!(edge.relation)
            )?;
        }
        writeln!(out, "}}")
    }
}

fn declared_url_parameters(
    document: &Value,
    path: Option<&Value>,
    operation: Option<&Value>,
) -> Vec<Value> {
    let mut parameters = BTreeMap::new();
    for entries in [path, operation]
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
    {
        for entry in entries.iter().take(128) {
            let entry = if let Some(reference) = entry["$ref"].as_str() {
                let Some(target) = reference
                    .strip_prefix('#')
                    .filter(|path| path.starts_with('/'))
                    .and_then(|path| document.pointer(path))
                else {
                    continue;
                };
                target
            } else {
                entry
            };
            let Some(name) = entry["name"]
                .as_str()
                .filter(|name| !name.is_empty() && name.len() <= 256)
            else {
                continue;
            };
            let Some(location @ ("path" | "query")) = entry["in"].as_str() else {
                continue;
            };
            parameters.insert(
                (location, name),
                entry["required"].as_bool().unwrap_or(location == "path"),
            );
        }
    }
    parameters.into_iter().map(|((location, name), required)| {
        json!({"location":location,"name":name,"required":required})
    }).collect()
}
