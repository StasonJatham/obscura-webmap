use std::collections::{BTreeSet, VecDeque};
use std::io::Read;
use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use flate2::read::GzDecoder;
use reqwest::{Client, StatusCode};
use tokio::time::{Instant, timeout_at};
use url::{Host, Url};

use crate::scope::{AGENT, path_note, public_url, resolve};

const MAX_SITEMAPS: usize = 64;
const MAX_LISTED_PAGES: usize = 100_000;
const MAX_SITEMAP_REFERENCES: usize = 10_000;
const MAX_BODY: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub struct Discovery {
    pub robots: Option<Source>,
    pub hints: Vec<(String, String)>,
    pub sitemaps: Vec<Sitemap>,
    pub skipped_sitemaps: usize,
    pub omitted_entries: usize,
    pub sitemap_links: BTreeSet<(Option<Url>, Url)>,
}

pub struct Source {
    pub url: Url,
    pub effective_url: Option<Url>,
    pub status: Option<u16>,
    pub error: Option<String>,
}

pub struct Sitemap {
    pub source: Source,
    pub pages: Vec<Url>,
}

pub async fn discover(
    seed: &Url,
    timeout: Duration,
    addrs: Option<&[SocketAddr]>,
) -> Result<Discovery> {
    let origin = seed.origin();
    let mut builder = Client::builder()
        .user_agent(AGENT)
        .timeout(timeout.min(Duration::from_secs(8)))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() < 5
                && attempt.url().origin() == origin
                && attempt.url().username().is_empty()
                && attempt.url().password().is_none()
                && path_note(attempt.url()).is_none()
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }));
    if let Some(addrs) = addrs {
        builder = builder.no_proxy();
        if let Some(Host::Domain(host)) = seed.host() {
            builder = builder.resolve_to_addrs(host, addrs);
        }
    }
    let client = builder.build()?;
    let robots_url = seed.join("/robots.txt")?;
    let cutoff = Instant::now() + Duration::from_secs(25);
    let (robots, body) = get(&client, robots_url, cutoff).await;
    let mut queue = VecDeque::from([(None, seed.join("/sitemap.xml")?)]);
    let mut discovered = Discovery::default();
    for line in body.as_deref().unwrap_or("").lines() {
        let line = line.split('#').next().unwrap_or("");
        let Some((directive, value)) = line.split_once(':') else {
            continue;
        };
        let directive = directive.trim().to_ascii_lowercase();
        let value = value.trim();
        if value.is_empty() || value.len() > 4096 {
            continue;
        }
        match directive.as_str() {
            "sitemap" => {
                if let Some(url) = resolve(seed, value) {
                    if queue.len() < MAX_SITEMAP_REFERENCES {
                        queue.push_back((Some(robots.url.clone()), url));
                    } else {
                        discovered.skipped_sitemaps += 1;
                    }
                }
            }
            "allow" | "disallow" if discovered.hints.len() < 10_000 => {
                discovered.hints.push((directive, value.to_owned()));
            }
            "allow" | "disallow" => discovered.omitted_entries += 1,
            _ => {}
        }
    }
    discovered.robots = Some(robots);

    let mut seen = BTreeSet::new();
    let mut listed = 0;
    while !queue.is_empty() {
        let mut batch = Vec::new();
        while batch.len() < 4 {
            let Some((parent, url)) = queue.pop_front() else {
                break;
            };
            if discovered.sitemap_links.len() < MAX_SITEMAP_REFERENCES {
                discovered.sitemap_links.insert((parent, url.clone()));
            }
            if url.origin() != seed.origin() || !seen.insert(url.clone()) {
                continue;
            }
            if path_note(&url).is_some() {
                discovered.omitted_entries += 1;
                continue;
            }
            if seen.len() > MAX_SITEMAPS || Instant::now() >= cutoff {
                discovered.skipped_sitemaps += 1;
                continue;
            }
            batch.push(get(&client, url, cutoff));
        }
        for (mut source, body) in futures_util::future::join_all(batch).await {
            let mut pages = Vec::new();
            if let Some(body) = body {
                let base = source.effective_url.as_ref().unwrap_or(&source.url);
                match sitemap_urls(base, &body) {
                    Ok((indexes, mut urls)) => {
                        let remaining = MAX_LISTED_PAGES - listed;
                        discovered.omitted_entries += urls.len().saturating_sub(remaining);
                        urls.truncate(remaining);
                        listed += urls.len();
                        pages = urls;
                        for child in indexes {
                            if queue.len() < MAX_SITEMAP_REFERENCES {
                                queue.push_back((Some(source.url.clone()), child));
                            } else {
                                discovered.skipped_sitemaps += 1;
                            }
                        }
                    }
                    Err(error) => source.error = Some(error.to_string()),
                }
            }
            discovered.sitemaps.push(Sitemap { source, pages });
        }
    }
    Ok(discovered)
}

async fn get(client: &Client, url: Url, cutoff: Instant) -> (Source, Option<String>) {
    let mut source = Source {
        url,
        effective_url: None,
        status: None,
        error: None,
    };
    let body = match timeout_at(cutoff, read(client, &mut source)).await {
        Ok(Ok(body)) => body,
        Ok(Err(error)) => {
            source.error = Some(error.to_string());
            None
        }
        Err(_) => {
            source.error = Some("metadata deadline reached".into());
            None
        }
    };
    (source, body)
}

async fn read(client: &Client, source: &mut Source) -> Result<Option<String>> {
    let mut response = client
        .get(source.url.clone())
        .send()
        .await
        .map_err(|error| error.without_url())?;
    source.status = Some(response.status().as_u16());
    if response.url() != &source.url {
        source.effective_url = Some(response.url().clone());
    }
    if matches!(response.status(), StatusCode::NOT_FOUND | StatusCode::GONE) {
        return Ok(None);
    }
    ensure!(response.status().is_success(), "HTTP {}", response.status());
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| error.without_url())?
    {
        ensure!(
            bytes.len() + chunk.len() <= MAX_BODY,
            "metadata exceeds {MAX_BODY} bytes"
        );
        bytes.extend(chunk);
    }
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut decoded = Vec::new();
        GzDecoder::new(bytes.as_slice())
            .take(MAX_BODY as u64 + 1)
            .read_to_end(&mut decoded)?;
        ensure!(
            decoded.len() <= MAX_BODY,
            "decoded metadata exceeds {MAX_BODY} bytes"
        );
        bytes = decoded;
    }
    if source.url.path() == "/robots.txt" {
        return Ok(Some(String::from_utf8_lossy(&bytes).into_owned()));
    }
    String::from_utf8(bytes)
        .map(Some)
        .context("metadata must be UTF-8")
}

fn sitemap_urls(base: &Url, body: &str) -> Result<(Vec<Url>, Vec<Url>)> {
    let document = roxmltree::Document::parse_with_options(
        body,
        roxmltree::ParsingOptions {
            nodes_limit: 300_000,
            ..Default::default()
        },
    )?;
    let root = document.root_element();
    let entry = match root.tag_name().name() {
        "sitemapindex" => "sitemap",
        "urlset" => "url",
        tag => bail!(
            "expected a sitemap at {}, found <{}>",
            public_url(base),
            tag
        ),
    };
    let urls = root
        .children()
        .filter(|child| child.has_tag_name(entry))
        .filter_map(|child| child.children().find(|field| field.has_tag_name("loc")))
        .filter_map(|loc| resolve(base, loc.text()?.trim()))
        .take(50_000)
        .collect();
    if entry == "sitemap" {
        Ok((urls, Vec::new()))
    } else {
        Ok((Vec::new(), urls))
    }
}
