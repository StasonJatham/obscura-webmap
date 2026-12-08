use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::graph::{Coverage, Edge, Graph, Node};
use crate::scope::{public_url, resolve};

#[derive(clap::Args)]
#[command(about = "Query a saved graph and emit bounded JSON")]
pub struct Args {
    #[arg(value_name = "GRAPH")]
    graph: PathBuf,
    #[command(subcommand)]
    operation: Operation,
}

#[derive(clap::Subcommand)]
pub(crate) enum Operation {
    #[command(about = "Show the entry node, graph counts, and crawl coverage")]
    Summary,
    #[command(about = "Find nodes by URL, title, page text, or input metadata")]
    Search {
        term: Option<String>,
        #[arg(long)]
        kind: Option<String>,
        #[command(flatten)]
        window: Window,
    },
    #[command(about = "Get a node and its connections by ID, URL, or path")]
    Node {
        id: String,
        #[arg(long)]
        relation: Vec<String>,
        #[arg(long, value_enum, default_value_t = Direction::Both)]
        direction: Direction,
        #[command(flatten)]
        window: Window,
    },
}

#[derive(Clone, Copy, Default, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Direction {
    Incoming,
    Outgoing,
    #[default]
    Both,
}

const DEFAULT_LIMIT: u32 = 12;
const MAX_LIMIT: u32 = 50;

#[derive(clap::Args)]
pub(crate) struct Window {
    #[arg(long, default_value_t = DEFAULT_LIMIT, value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_LIMIT)))]
    limit: u32,
    #[arg(long, default_value_t = 0)]
    offset: usize,
}

impl Window {
    pub(crate) fn from_options(limit: Option<u32>, offset: Option<usize>) -> Result<Self, Value> {
        let limit = limit.unwrap_or(DEFAULT_LIMIT);
        if !(1..=MAX_LIMIT).contains(&limit) {
            return Err(error_json(
                "invalid_parameters",
                "limit must be between 1 and 50",
            ));
        }
        Ok(Self {
            limit,
            offset: offset.unwrap_or_default(),
        })
    }

    fn select<T>(&self, list: impl IntoIterator<Item = T>) -> impl Iterator<Item = T> {
        list.into_iter().skip(self.offset).take(self.limit as usize)
    }

    fn next_offset(&self, total: usize) -> Option<usize> {
        let next = self.offset.saturating_add(self.limit as usize);
        (next < total).then_some(next)
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct SavedGraph {
    schema_version: u32,
    seed: String,
    coverage: Coverage,
    nodes: BTreeMap<String, Node>,
    edges: Vec<Edge>,
    #[serde(skip)]
    adjacency: OnceLock<HashMap<String, Vec<usize>>>,
}

impl From<Graph> for SavedGraph {
    fn from(graph: Graph) -> Self {
        Self {
            schema_version: graph.schema_version,
            seed: graph.seed,
            coverage: graph.coverage,
            nodes: graph.nodes,
            edges: graph.edges.into_iter().collect(),
            adjacency: OnceLock::new(),
        }
    }
}

pub fn run(args: Args) -> io::Result<i32> {
    let (result, code) = match SavedGraph::load(&args.graph) {
        Ok(graph) => graph.execute(args.operation),
        Err(error) => (error, 2),
    };
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &result)?;
    writeln!(output)?;
    Ok(code)
}

pub(crate) fn error_json(code: &str, message: &str) -> Value {
    json!({"schema_version":1,"error":{"code":code,"message":message}})
}

impl SavedGraph {
    pub(crate) fn load(path: &Path) -> Result<Self, Value> {
        let file = File::open(path)
            .map_err(|error| error_json("graph_open_failed", &error.to_string()))?;
        let graph: Self = serde_json::from_reader(BufReader::new(file))
            .map_err(|error| error_json("invalid_graph", &error.to_string()))?;
        if graph.schema_version != 1 {
            return Err(json!({
                "schema_version":1,
                "error":{"code":"unsupported_graph_version","version":graph.schema_version},
            }));
        }
        Ok(graph)
    }

    pub(crate) fn index(&self) {
        self.adjacency.get_or_init(|| {
            let mut adjacency: HashMap<String, Vec<usize>> = HashMap::new();
            for (index, edge) in self.edges.iter().enumerate() {
                adjacency.entry(edge.from.clone()).or_default().push(index);
                if edge.from != edge.to {
                    adjacency.entry(edge.to.clone()).or_default().push(index);
                }
            }
            adjacency
        });
    }

    pub(crate) fn add_eslint_finding(
        &mut self,
        file: &str,
        rule: &str,
        line: u32,
        column: u32,
        severity: u8,
    ) {
        let id = format!("code_sink:{file}:{line}:{column}:{rule}");
        let previous = self.nodes.insert(
            id.clone(),
            Node {
                kind: Cow::Borrowed("code_sink"),
                url: None,
                details: json!({"tool":"eslint","rule":rule,"file":file,"line":line,"column":column,"severity":severity}),
                url_parameters: Vec::new(),
                path_note: None,
            },
        );
        let entry = format!("page:{}", self.seed);
        if previous.is_none() && self.nodes.contains_key(&entry) {
            let _ = self.adjacency.take();
            self.edges.push(Edge {
                from: entry,
                to: id,
                relation: Cow::Borrowed("has_source_finding"),
                ..Edge::default()
            });
        }
    }

    fn related_edges(&self, id: &str) -> impl Iterator<Item = (usize, &Edge)> {
        self.index();
        self.adjacency
            .get()
            .and_then(|index| index.get(id))
            .into_iter()
            .flatten()
            .map(|&index| (index, &self.edges[index]))
    }

    pub(crate) fn execute(&self, action: Operation) -> (Value, i32) {
        match action {
            Operation::Summary => (self.summary(), 0),
            Operation::Search { term, kind, window } => (
                self.search(term.as_deref().unwrap_or(""), kind.as_deref(), &window),
                0,
            ),
            Operation::Node {
                id,
                relation,
                direction,
                window,
            } => self.inspect(&id, &relation, direction, &window),
        }
    }

    pub(crate) fn summary(&self) -> Value {
        let mut kinds = BTreeMap::new();
        let mut relations = BTreeMap::new();
        for node in self.nodes.values() {
            *kinds.entry(node.kind.as_ref()).or_insert(0) += 1;
        }
        for edge in &self.edges {
            *relations.entry(edge.relation.as_ref()).or_insert(0) += 1;
        }
        let entry = format!("page:{}", self.seed);
        json!({
            "schema_version":1, "query":"summary", "seed":self.seed,
            "entry":self.nodes.get(&entry).map(|node| node.reference(&entry)),
            "coverage":self.coverage, "node_count":self.nodes.len(), "edge_count":self.edges.len(),
            "node_kinds":kinds, "relations":relations,
        })
    }

    fn search(&self, term: &str, kind: Option<&str>, window: &Window) -> Value {
        let term = term.trim().to_lowercase();
        let mut hits: Vec<_> = self
            .nodes
            .iter()
            .filter(|(_, node)| kind.is_none_or(|kind| node.kind == kind))
            .filter_map(|(id, node)| node.rank(id, &term).map(|rank| (rank, id, node)))
            .collect();
        hits.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        let total = hits.len();
        let results: Vec<_> = window
            .select(hits)
            .map(|(_, id, node)| {
                let mut hit = node.reference(id);
                if let Some(text) = node.details["text"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                {
                    hit["excerpt"] = json!(excerpt(text, &term));
                }
                hit
            })
            .collect();
        json!({
            "schema_version":1, "query":"search", "total":total,
            "next_offset":window.next_offset(total), "results":results,
        })
    }

    fn inspect(
        &self,
        selector: &str,
        relations: &[String],
        direction: Direction,
        window: &Window,
    ) -> (Value, i32) {
        let (id, node) = match self.find(selector) {
            Ok(found) => found,
            Err(error) => return (error, 2),
        };

        let forms: BTreeSet<_> = if node.kind == "page" && direction != Direction::Incoming {
            self.related_edges(id)
                .map(|(_, edge)| edge)
                .filter(|edge| edge.from == *id && edge.relation == "contains_form")
                .map(|edge| edge.to.as_str())
                .collect()
        } else {
            BTreeSet::new()
        };

        let mut counts = BTreeMap::new();
        let mut matches = Vec::new();
        let form_edges = forms.iter().flat_map(|form| {
            self.related_edges(form).filter(move |(_, edge)| {
                edge.from == *form
                    && edge.to != *id
                    && matches!(edge.relation.as_ref(), "contains_input" | "declares_action")
            })
        });
        for (index, edge) in self.related_edges(id).chain(form_edges) {
            let connection = if edge.from == *id && direction != Direction::Incoming {
                Some(("outgoing", &edge.to, None))
            } else if edge.to == *id && direction != Direction::Outgoing {
                Some(("incoming", &edge.from, None))
            } else if forms.contains(edge.from.as_str())
                && matches!(edge.relation.as_ref(), "contains_input" | "declares_action")
            {
                Some(("outgoing", &edge.to, Some(edge.from.as_str())))
            } else {
                None
            };
            let Some((dir, target, via)) = connection else {
                continue;
            };
            let Some(peer) = self.nodes.get(target) else {
                continue;
            };
            *counts.entry(edge.relation.as_ref()).or_insert(0) += 1;
            if relations.is_empty()
                || relations
                    .iter()
                    .any(|relation| relation.as_str() == edge.relation.as_ref())
            {
                matches.push((index, edge, dir, target, peer, via));
            }
        }
        matches.sort_unstable_by_key(|(index, edge, ..)| (priority(&edge.relation), *index));
        let total = matches.len();
        let connections: Vec<_> = window
            .select(matches)
            .map(|(_, edge, dir, target, peer, via)| {
                let mut result = json!({
                    "direction":dir,"relation":edge.relation,"evidence":evidence(&edge.relation),
                    "node":peer.reference(target)
                });
                if let Some(form) = via {
                    result["via"] = json!(form);
                }
                for (key, value) in [
                    ("label", edge.label.as_deref().map(Value::from)),
                    ("status", edge.status.map(Value::from)),
                    ("failure", edge.failure.as_deref().map(Value::from)),
                    ("mime", edge.mime.as_deref().map(Value::from)),
                    (
                        "resource_type",
                        edge.resource_type.as_deref().map(Value::from),
                    ),
                ] {
                    if let Some(value) = value {
                        result[key] = value;
                    }
                }
                if !edge.request_headers.is_empty() {
                    result["request_headers"] = json!(edge.request_headers);
                }
                if !edge.response_headers.is_empty() {
                    result["response_headers"] = json!(edge.response_headers);
                }

                result
            })
            .collect();

        let mut detail = node.reference(id);
        if !node.details.is_null() {
            detail["details"] = node.compact_details();
        }
        if !node.url_parameters.is_empty() {
            detail["url_parameters"] = json!(node.url_parameters);
        }
        (
            json!({
                "schema_version":1, "query":"node", "node":detail, "connections_by_relation":counts,
                "total":total, "next_offset":window.next_offset(total), "connections":connections,
            }),
            0,
        )
    }

    fn find(&self, selector: &str) -> Result<(&String, &Node), Value> {
        if let Some(exact) = self.nodes.get_key_value(selector) {
            return Ok(exact);
        }
        let missing = || error_json("node_not_found", "Search for a node ID, URL, or path");
        let seed = Url::parse(&self.seed).map_err(|_| missing())?;
        let url = public_url(&resolve(&seed, selector).ok_or_else(missing)?);
        if let Some(page) = self.nodes.get_key_value(&format!("page:{url}")) {
            return Ok(page);
        }
        let mut matches = self
            .nodes
            .iter()
            .filter(|(_, node)| node.url.as_deref() == Some(&url));
        let candidate = matches.next().ok_or_else(missing)?;
        let Some(other) = matches.next() else {
            return Ok(candidate);
        };
        let candidates: Vec<_> = [candidate, other]
            .into_iter()
            .chain(matches.by_ref().take(10))
            .map(|(id, node)| node.reference(id))
            .collect();
        Err(json!({
            "schema_version":1,
            "error":{"code":"ambiguous_node","message":"Use a candidate ID",
                "candidates":candidates,"more":matches.next().is_some()}
        }))
    }
}

impl Node {
    fn reference(&self, id: &str) -> Value {
        let mut reference = json!({"id":id,"kind":self.kind});
        if let Some(url) = &self.url {
            reference["url"] = json!(url);
        }
        if let Some(note) = self.path_note {
            reference["path_note"] = json!(note);
        }
        if let Some(label) = ["title", "label", "name", "pattern", "placeholder", "rule"]
            .iter()
            .find_map(|key| {
                self.details[*key]
                    .as_str()
                    .filter(|label| !label.is_empty())
            })
        {
            reference["label"] = json!(clip(label, 150));
        }
        for key in [
            "method", "name", "type", "required", "rendered", "file", "line", "rule",
        ] {
            if let Some(value) = self
                .details
                .get(key)
                .filter(|value| value.as_str() != Some(""))
            {
                reference[key] = value.clone();
            }
        }
        reference
    }

    fn rank(&self, id: &str, term: &str) -> Option<u8> {
        if term.is_empty() || id.eq_ignore_ascii_case(term) {
            return Some(0);
        }
        let matches = |value: &str| value.to_lowercase().contains(term);
        if self.url.as_deref().is_some_and(matches)
            || self.path_note.is_some_and(|note| matches(note.as_str()))
            || [
                "title",
                "label",
                "name",
                "method",
                "placeholder",
                "type",
                "id",
                "rule",
            ]
            .iter()
            .any(|key| self.details[*key].as_str().is_some_and(matches))
            || self
                .url_parameters
                .iter()
                .any(|parameter| matches(&parameter.name))
        {
            return Some(1);
        }
        if matches(id)
            || ["description", "text"]
                .iter()
                .any(|key| self.details[*key].as_str().is_some_and(matches))
            || self.details["headings"].as_array().is_some_and(|headings| {
                headings
                    .iter()
                    .any(|heading| heading["text"].as_str().is_some_and(matches))
            })
        {
            return Some(2);
        }
        None
    }

    fn compact_details(&self) -> Value {
        let mut details = self.details.clone();
        if let Some(headings) = details.get_mut("headings").and_then(Value::as_array_mut) {
            if headings.len() > 12 {
                headings.truncate(12);
                details["headings_truncated"] = json!(true);
            }
        }
        details
    }
}

fn clip(text: &str, chars: usize) -> &str {
    let end = text
        .char_indices()
        .nth(chars)
        .map_or(text.len(), |(end, _)| end);
    &text[..end]
}

fn excerpt<'a>(text: &'a str, term: &str) -> &'a str {
    if !term.is_empty() && text.is_ascii() {
        if let Some(position) = text.to_ascii_lowercase().find(term) {
            return clip(&text[position.saturating_sub(40)..], 200);
        }
    }
    clip(text, 200)
}

fn priority(relation: &str) -> u8 {
    match relation {
        "calls_endpoint" | "declares_action" | "declares_operation" => 0,
        "contains_form" | "contains_input" | "contains_output" => 1,
        "links_to" | "embeds_page" | "lands_on" | "links_api_description" => 2,
        "loads_asset" | "declares_asset" => 4,
        _ => 3,
    }
}

fn evidence(relation: &str) -> &'static str {
    match relation {
        "has_source_finding" => "source_review",
        "calls_endpoint" | "loads_asset" | "loads_document" | "lands_on" | "accesses_host"
        | "served_by" => "observed",
        "attempts_host" => "attempted",
        "declares_action" | "declares_asset" | "declares_operation" | "declares_path_hint" => {
            "declared"
        }
        _ => "discovered",
    }
}
