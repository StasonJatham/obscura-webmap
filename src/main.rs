mod browser;
mod discovery;
mod graph;
mod query;
mod scope;

use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Parser;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use url::Url;

use browser::Browser;
use discovery::discover;
use graph::Graph;
use scope::web_url;

const FRONTIER_LIMIT: usize = 100_000;

#[derive(Parser)]
#[command(
    version,
    about,
    subcommand_negates_reqs = true,
    args_conflicts_with_subcommands = true
)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    crawl: CrawlArgs,
}

#[derive(clap::Subcommand)]
enum Command {
    Query(query::Args),
}

#[derive(clap::Args)]
struct CrawlArgs {
    #[arg(value_name = "URL", required = true)]
    seed: Option<Url>,
    #[arg(long, default_value = "obscura")]
    obscura: PathBuf,
    #[arg(long, default_value_t = 250, value_parser = clap::value_parser!(u32).range(1..=100_000))]
    max_pages: u32,
    #[arg(long, default_value_t = 4, value_parser = clap::value_parser!(u32).range(1..=16))]
    concurrency: u32,
    #[arg(long, default_value_t = 25, value_parser = clap::value_parser!(u64).range(1..=300))]
    page_timeout: u64,
    #[arg(long, default_value_t = 750, value_parser = clap::value_parser!(u64).range(0..=10_000))]
    settle_ms: u64,
    #[arg(
        long,
        help = "Explicitly allow Obscura to access private networks for local development"
    )]
    allow_private_network: bool,
    #[arg(short, long, help = "Write JSON to a file instead of stdout")]
    output: Option<PathBuf>,
    #[arg(long, help = "Also write a Graphviz DOT file")]
    dot: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if let Some(Command::Query(query)) = args.command {
        let code = query::run(query)?;
        if code != 0 {
            std::process::exit(code);
        }
        return Ok(());
    }
    let args = args.crawl;
    let seed = args
        .seed
        .and_then(web_url)
        .context("seed must be an HTTP(S) URL without user info")?;
    if args.output.is_some() && args.output == args.dot {
        bail!("JSON and DOT output need distinct file paths");
    }
    let start = Instant::now();
    let deadline = Duration::from_secs(args.page_timeout);
    let mut graph = Graph::new(&seed);
    let browser = Browser::start(&args.obscura, args.allow_private_network).await?;
    let metadata = discover(&seed, deadline);
    tokio::pin!(metadata);
    let mut metadata_pending = true;
    let mut queue = VecDeque::new();
    let mut seen = HashSet::new();
    enqueue(seed.clone(), &mut queue, &mut seen, &mut graph);

    let quiet = Duration::from_millis(args.settle_ms);
    let mut active = FuturesUnordered::new();
    let mut scheduled = 0;
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        while active.len() < args.concurrency as usize && scheduled < args.max_pages {
            let Some(url) = queue.pop_front() else { break };
            let browser = &browser;
            active.push(async move {
                let render = browser.render(&url, deadline, quiet).await;
                (url, render)
            });
            scheduled += 1;
        }
        if active.is_empty() && !metadata_pending {
            break;
        }
        tokio::select! {
            result = &mut metadata, if metadata_pending => {
                metadata_pending = false;
                for url in graph.discovery(&seed, result?) {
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

    let mut output: Box<dyn Write> = match args.output {
        Some(path) => Box::new(BufWriter::new(File::create(path)?)),
        None => Box::new(BufWriter::new(io::stdout().lock())),
    };
    serde_json::to_writer(&mut output, &graph)?;
    writeln!(output)?;
    output.flush()?;
    if let Some(path) = args.dot {
        let mut dot = BufWriter::new(File::create(path)?);
        graph.write_dot(&mut dot)?;
        dot.flush()?;
    }
    if graph.coverage.pages_rendered == 0 && !graph.coverage.cancelled {
        eprintln!("Obscura rendered no pages. See page errors in the graph.");
        std::process::exit(2);
    }
    Ok(())
}

fn enqueue(url: Url, queue: &mut VecDeque<Url>, seen: &mut HashSet<Url>, graph: &mut Graph) {
    if seen.len() >= FRONTIER_LIMIT {
        graph.coverage.urls_omitted += usize::from(!seen.contains(&url));
    } else if seen.insert(url.clone()) {
        queue.push_back(url);
    }
}
