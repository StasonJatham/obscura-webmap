use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};

use crate::query::SavedGraph;

const MAX_REPORT_BYTES: usize = 8 * 1024 * 1024;
const MAX_FINDINGS: usize = 10_000;

#[derive(clap::Args)]
#[command(about = "Add local ESLint code sink findings to a saved graph")]
pub(crate) struct Args {
    graph: PathBuf,
    #[arg(long)]
    eslint_report: PathBuf,
    #[arg(long, default_value = ".")]
    project_root: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReportFile {
    file_path: PathBuf,
    messages: Vec<ReportMessage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReportMessage {
    rule_id: Option<String>,
    line: Option<u32>,
    column: Option<u32>,
    severity: u8,
}

#[derive(Serialize)]
pub(crate) struct Finding<'a> {
    tool: &'static str,
    pub(crate) rule: &'a str,
    pub(crate) file: &'a str,
    pub(crate) line: u32,
    pub(crate) column: u32,
    severity: u8,
}

pub(crate) fn run(args: Args) -> Result<()> {
    let mut graph = SavedGraph::load(&args.graph).map_err(|error| anyhow!(error))?;
    let project_root = args
        .project_root
        .canonicalize()
        .context("open project root")?;
    ensure!(project_root.is_dir(), "project root must be a directory");
    let mut bytes = Vec::new();
    File::open(&args.eslint_report)
        .context("open ESLint report")?
        .take((MAX_REPORT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_REPORT_BYTES,
        "ESLint report exceeds 8 MiB"
    );
    let report: Vec<ReportFile> =
        serde_json::from_slice(&bytes).context("read ESLint JSON report")?;
    let mut count = 0;
    for file in report {
        let Some(path) = project_path(&file.file_path, &project_root) else {
            continue;
        };
        for message in file.messages {
            let (Some(rule), Some(line), Some(column)) =
                (message.rule_id, message.line, message.column)
            else {
                continue;
            };
            if !matches!(
                rule.as_str(),
                "no-eval"
                    | "no-implied-eval"
                    | "no-new-func"
                    | "no-unsanitized/method"
                    | "no-unsanitized/property"
            ) || !matches!(message.severity, 1 | 2)
                || line == 0
                || column == 0
            {
                continue;
            }
            count += 1;
            ensure!(
                count <= MAX_FINDINGS,
                "ESLint report exceeds {MAX_FINDINGS} sink findings"
            );
            graph.add_source_finding(Finding {
                tool: "eslint",
                rule: &rule,
                file: &path,
                line,
                column,
                severity: message.severity,
            });
        }
    }
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &graph)?;
    writeln!(output)?;
    Ok(())
}

fn project_path(path: &Path, root: &Path) -> Option<String> {
    let path = if path.is_absolute() {
        path.strip_prefix(root).ok()?
    } else {
        path
    };
    let mut parts = Vec::new();
    for part in path.components() {
        let Component::Normal(part) = part else {
            return None;
        };
        parts.push(part.to_str()?);
    }
    let relative = parts.join("/");
    (!relative.is_empty() && relative.len() <= 1024).then_some(relative)
}
