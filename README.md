# Obscura Webmap

Obscura Webmap is a Rust web crawler for AI agents. It renders JavaScript with Obscura and maps pages, form controls, URL parameters, assets, and observed hosts and HTTP headers into a queryable JSON graph.

## Quick start

Install Rust 1.86 or later and put [Obscura v0.2.8](https://github.com/h4ckf0r0day/obscura/releases/tag/v0.2.8) on your PATH.

```sh
git clone https://github.com/StasonJatham/obscura-webmap.git
cd obscura-webmap
cargo build --release --locked
./target/release/obscura-webmap serve
```

## Usage

Start a crawl through the local REST API and use its ID to check progress. These examples use `curl` and `jq`.

```sh
base=http://127.0.0.1:8787
scan_id=$(curl -fsS "$base/v1/scans" -H 'Content-Type: application/json' \
  -d '{"url":"https://example.com/","max_pages":1}' | jq -er .id)
curl -fsS "$base/v1/scans/$scan_id"

# Once the scan is completed, inspect the root page and its connections.
curl -fsSG "$base/v1/node" --data-urlencode "scan_id=$scan_id" --data-urlencode 'id=/'
```

Agents can search the graph, trace where an API call was observed, or download the full JSON. [REST API](.agents/skills/obscura-webmap/references/rest-api.md) · [Agent skill](.agents/skills/obscura-webmap/SKILL.md) · [CLI queries](docs/agent-queries.md)

Configure the browser and loopback bind address with `serve --obscura` and `serve --bind`. Set scan limits in the scan request. Use `obscura-webmap --help` for CLI options.

## Development

Run `cargo test --locked`. The browser fixtures use Obscura v0.2.8 and loopback HTTP. [Project layout and verification](docs/CONTRIBUTING.md)

## Benchmarks

- The crawler rendered 16 Books to Scrape pages in 13.38 s with four concurrent renders on macOS ARM64.
- Warm loopback queries against a saved 3.1 MB graph had a p95 of 0.15–0.44 ms.

[Benchmark methodology](docs/benchmarks.md)

## License

[MIT](LICENSE)
