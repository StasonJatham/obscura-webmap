mod api;
mod browser;
mod crawl;
mod discovery;
mod graph;
mod query;
mod review;
mod scope;

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Parser;
use url::Url;

use scope::web_url;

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
    Annotate(review::Args),
    Query(query::Args),
    Serve(api::Args),
}

#[derive(clap::Args)]
struct CrawlArgs {
    #[arg(value_name = "URL", required = true)]
    seed: Option<Url>,
    #[arg(long, default_value = "obscura")]
    obscura: PathBuf,
    #[command(flatten)]
    options: crawl::Options,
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
    match args.command {
        Some(Command::Annotate(review)) => return review::run(review),
        Some(Command::Query(query)) => {
            let code = query::run(query)?;
            if code != 0 {
                std::process::exit(code);
            }
            return Ok(());
        }
        Some(Command::Serve(serve)) => return api::serve(serve).await,
        None => {}
    }
    let args = args.crawl;
    let seed = args
        .seed
        .and_then(web_url)
        .context("seed must be an HTTP(S) URL without user info")?;
    if args.output.is_some() && args.output == args.dot {
        bail!("JSON and DOT output need distinct file paths");
    }
    let graph = crawl::run(
        &seed,
        &args.obscura,
        args.allow_private_network,
        None,
        args.options,
        async {
            let _ = tokio::signal::ctrl_c().await;
        },
        |_| {},
    )
    .await?;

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
