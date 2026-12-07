use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, BufReader, Write};
use std::path::PathBuf;

use clap::ValueEnum;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use url::Url;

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
enum Operation {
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

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Direction {
    Incoming,
    Outgoing,
    Both,
}

#[derive(clap::Args)]
struct Window {
    #[arg(long, default_value_t = 12, value_parser = clap::value_parser!(u32).range(1..=50))]
    limit: u32,
    #[arg(long, default_value_t = 0)]
    offset: usize,
}

impl Window {
    fn select<T>(&self, list: impl IntoIterator<Item = T>) -> impl Iterator<Item = T> {
        list.into_iter().skip(self.offset).take(self.limit as usize)
    }

    fn next_offset(&self, total: usize) -> Option<usize> {
        let next = self.offset.saturating_add(self.limit as usize);
        (next < total).then_some(next)
    }
}

#[derive(Deserialize)]
struct SavedGraph {
    schema_version: u32,
    seed: String,
    coverage: Value,
    nodes: BTreeMap<String, Node>,
    edges: Vec<Edge>,
}

#[derive(Deserialize)]
struct Node {
    kind: String,
    url: Option<String>,
    #[serde(default)]
    details: Value,
}

#[derive(Deserialize)]
struct Edge {
    from: String,
    to: String,
    relation: String,
    #[serde(flatten)]
    observation: Map<String, Value>,
}

pub fn run(args: Args) -> io::Result<i32> {
    let (result, code) = match File::open(&args.graph) {
        Ok(file) => match serde_json::from_reader::<_, SavedGraph>(BufReader::new(file)) {
            Ok(graph) if graph.schema_version == 1 => graph.execute(args.operation),
            Ok(graph) => (
                json!({"schema_version":1,"error":{"code":"unsupported_graph_version","version":graph.schema_version}}),
                2,
            ),
            Err(error) => (error_json("invalid_graph", &error.to_string()), 2),
        },
        Err(error) => (error_json("graph_open_failed", &error.to_string()), 2),
    };
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &result)?;
    writeln!(output)?;
    Ok(code)
}

fn error_json(code: &str, message: &str) -> Value {
    json!({"schema_version":1,"error":{"code":code,"message":message}})
}

impl SavedGraph {
    fn execute(&self, action: Operation) -> (Value, i32) {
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

    fn summary(&self) -> Value {
        let mut kinds = BTreeMap::new();
        let mut relations = BTreeMap::new();
        for node in self.nodes.values() {
            *kinds.entry(node.kind.as_str()).or_insert(0) += 1;
        }
        for edge in &self.edges {
            *relations.entry(edge.relation.as_str()).or_insert(0) += 1;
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
            self.edges
                .iter()
                .filter(|edge| edge.from == *id && edge.relation == "contains_form")
                .map(|edge| edge.to.as_str())
                .collect()
        } else {
            BTreeSet::new()
        };

        let mut counts = BTreeMap::new();
        let mut matches = Vec::new();
        for edge in &self.edges {
            let connection = if edge.from == *id && direction != Direction::Incoming {
                Some(("outgoing", &edge.to, None))
            } else if edge.to == *id && direction != Direction::Outgoing {
                Some(("incoming", &edge.from, None))
            } else if forms.contains(edge.from.as_str())
                && matches!(edge.relation.as_str(), "contains_input" | "declares_action")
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
            *counts.entry(edge.relation.as_str()).or_insert(0) += 1;
            if relations.is_empty() || relations.iter().any(|relation| relation == &edge.relation) {
                matches.push((edge, dir, target, peer, via));
            }
        }
        matches.sort_by_key(|(edge, _, _, _, _)| priority(&edge.relation));
        let total = matches.len();
        let connections: Vec<_> = window
            .select(matches)
            .map(|(edge, dir, target, peer, via)| {
                let mut result = json!({
                    "direction":dir,"relation":edge.relation,"evidence":evidence(&edge.relation),
                    "node":peer.reference(target)
                });
                if let Some(form) = via {
                    result["via"] = json!(form);
                }
                for key in ["label", "status", "failure", "mime", "resource_type"] {
                    if let Some(value) = edge.observation.get(key) {
                        result[key] = value.clone();
                    }
                }
                result
            })
            .collect();

        let mut detail = node.reference(id);
        if !node.details.is_null() {
            detail["details"] = node.compact_details();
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
        if let Some(label) = ["title", "label", "name", "pattern", "placeholder"]
            .iter()
            .find_map(|key| {
                self.details[*key]
                    .as_str()
                    .filter(|label| !label.is_empty())
            })
        {
            reference["label"] = json!(clip(label, 150));
        }
        for key in ["method", "name", "type", "required", "rendered"] {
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
            || [
                "title",
                "label",
                "name",
                "method",
                "placeholder",
                "type",
                "id",
            ]
            .iter()
            .any(|key| self.details[*key].as_str().is_some_and(matches))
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
        "contains_form" | "contains_input" => 1,
        "links_to" | "embeds_page" | "lands_on" | "links_api_description" => 2,
        "loads_asset" | "declares_asset" => 4,
        _ => 3,
    }
}

fn evidence(relation: &str) -> &'static str {
    match relation {
        "calls_endpoint" | "loads_asset" | "loads_document" | "lands_on" => "observed",
        "declares_action" | "declares_asset" | "declares_operation" | "declares_path_hint" => {
            "declared"
        }
        _ => "discovered",
    }
}
