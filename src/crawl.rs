use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::net::SocketAddr;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Result;
use futures_util::{StreamExt, stream::FuturesUnordered};
use serde::Deserialize;
use url::Url;

use crate::browser::Browser;
use crate::discovery::discover;
use crate::graph::{Coverage, Graph};
use crate::scope::path_note;

const FRONTIER_LIMIT: usize = 100_000;
const DEFAULT_PAGES: u32 = 250;
const DEFAULT_CONCURRENCY: u32 = 4;
const DEFAULT_TIMEOUT: u64 = 25;
const DEFAULT_SETTLE: u64 = 750;
const MAX_PAGES: u32 = 100_000;
const MAX_CONCURRENCY: u32 = 16;
const MAX_TIMEOUT: u64 = 300;
const MAX_SETTLE: u64 = 10_000;

#[derive(Clone, Copy, clap::Args, Deserialize)]
#[serde(default)]
pub(crate) struct Options {
    #[arg(long, default_value_t = DEFAULT_PAGES, value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_PAGES)))]
    max_pages: u32,
    #[arg(long, default_value_t = DEFAULT_CONCURRENCY, value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_CONCURRENCY)))]
    concurrency: u32,
    #[arg(long, default_value_t = DEFAULT_TIMEOUT, value_parser = clap::value_parser!(u64).range(1..=MAX_TIMEOUT))]
    page_timeout: u64,
    #[arg(long, default_value_t = DEFAULT_SETTLE, value_parser = clap::value_parser!(u64).range(0..=MAX_SETTLE))]
    settle_ms: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_pages: DEFAULT_PAGES,
            concurrency: DEFAULT_CONCURRENCY,
            page_timeout: DEFAULT_TIMEOUT,
            settle_ms: DEFAULT_SETTLE,
        }
    }
}

impl Options {
    pub(crate) fn validate(self) -> Result<(), &'static str> {
        if !(1..=MAX_PAGES).contains(&self.max_pages) {
            Err("max_pages must be between 1 and 100000")
        } else if !(1..=MAX_CONCURRENCY).contains(&self.concurrency) {
            Err("concurrency must be between 1 and 16")
        } else if !(1..=MAX_TIMEOUT).contains(&self.page_timeout) {
            Err("page_timeout must be between 1 and 300 seconds")
        } else if self.settle_ms > MAX_SETTLE {
            Err("settle_ms must be between 0 and 10000")
        } else {
            Ok(())
        }
    }
}

pub(crate) async fn run(
    seed: &Url,
    obscura: &Path,
    allow_private_network: bool,
    discovery_addrs: Option<&[SocketAddr]>,
    options: Options,
    interrupt: impl Future<Output = ()>,
    mut progress: impl FnMut(Coverage),
) -> Result<Graph> {
    let start = Instant::now();
    let deadline = Duration::from_secs(options.page_timeout);
    let mut graph = Graph::new(seed);
    tokio::pin!(interrupt);
    let browser = tokio::select! {
        browser = Browser::start(obscura, allow_private_network) => browser?,
        _ = &mut interrupt => {
            graph.page(seed);
            graph.coverage.cancelled = true;
            graph.coverage.pages_remaining = 1;
            graph.coverage.elapsed_ms = start.elapsed().as_millis();
            return Ok(graph);
        }
    };
    let metadata = discover(seed, deadline, discovery_addrs);
    tokio::pin!(metadata);
    let mut metadata_pending = true;
    let mut queue = VecDeque::new();
    let mut seen = HashSet::new();
    enqueue(seed.clone(), &mut queue, &mut seen, &mut graph);

    let quiet = Duration::from_millis(options.settle_ms);
    let mut active = FuturesUnordered::new();
    let mut scheduled = 0;
    loop {
        while active.len() < options.concurrency as usize && scheduled < options.max_pages {
            let Some(url) = queue.pop_front() else { break };
            let browser = &browser;
            active.push(async move {
                let render = browser.render(&url, deadline, quiet).await;
                (url, render)
            });
            scheduled += 1;
        }
        graph.coverage.pages_remaining = queue.len() + active.len();
        graph.coverage.elapsed_ms = start.elapsed().as_millis();
        progress(graph.coverage);
        if active.is_empty() && !metadata_pending {
            break;
        }
        tokio::select! {
            result = &mut metadata, if metadata_pending => {
                metadata_pending = false;
                for url in graph.discovery(seed, result?) {
                    enqueue(url, &mut queue, &mut seen, &mut graph);
                }
            }
            result = active.next(), if !active.is_empty() => {
                if let Some((url, render)) = result {
                    for target in graph.rendered(&url, render) {
                        enqueue(target, &mut queue, &mut seen, &mut graph);
                    }
                }
            }
            _ = &mut interrupt => {
                graph.coverage.cancelled = true;
                break;
            }
        }
    }
    graph.coverage.pages_remaining = queue.len() + active.len();
    drop(active);
    browser.close().await;
    graph.coverage.elapsed_ms = start.elapsed().as_millis();

    Ok(graph)
}

fn enqueue(url: Url, queue: &mut VecDeque<Url>, seen: &mut HashSet<Url>, graph: &mut Graph) {
    if seen.len() >= FRONTIER_LIMIT {
        graph.coverage.urls_omitted += usize::from(!seen.contains(&url));
    } else if seen.insert(url.clone()) {
        if path_note(&url).is_some() {
            graph.page(&url);
            graph.coverage.urls_omitted += 1;
        } else {
            queue.push_back(url);
        }
    }
}
