# Obscura Webmap

Obscura Webmap is a Rust CLI that inventories a web app from the browser's point of view. It starts a private Obscura process, renders discoverable URLs in parallel, and writes a directed graph for other tools and agents.

## Run

Install the [render-enabled Obscura v0.2.8 release](https://github.com/h4ckf0r0day/obscura/releases/tag/v0.2.8) for your platform and put its executable on your PATH, or supply `--obscura /path/to/obscura`. Build with Cargo.

```sh
cargo build --release --locked
./target/release/obscura-webmap https://karl.fail/ \
  --max-pages 100 --output graph.json --dot graph.dot
```

Use `--allow-private-network` for local development targets. Use the root URL for a site, or supply a specific page, API URL, or JSON OpenAPI document as the seed. The seed's exact origin defines where the crawler follows page and sitemap links. Browser-loaded external resources, redirect destinations, and external links can appear in the graph. The crawler expands rendered links only from pages on the seed origin.

Pass `--concurrency` to change the number of simultaneous renders, `--settle-ms` to change the post-navigation quiet period, and `--page-timeout` to change the per-page deadline. The default is four concurrent renders, a 750 ms quiet period, and a 25 s deadline. Ctrl+C during the crawl writes the graph collected so far.

On a mounted volume without incremental locking, set `CARGO_INCREMENTAL=0` for development builds.

If Graphviz is installed, render the optional DOT file with `dot -Tsvg graph.dot -o graph.svg`.

## Graph

JSON is written to stdout by default. Schema version 1 has a `seed`, a `coverage` object, `nodes` keyed by ID, and an `edges` array with `from`, `to`, and `relation` fields.

| Evidence | Graph data |
| --- | --- |
| Rendered DOM | Links, frame URLs, titles, headings, text excerpts, form actions, and input metadata. |
| Assets | Declared resources and observed loads, including scripts, stylesheets, fonts, and images. |
| Background traffic | Browser-observed endpoint methods, URLs, resource types, status codes, and failures when emitted by Obscura. |
| JSON OpenAPI | Declared operations from discoverable specifications, including HTTP methods and summaries. |
| Sitemap XML | Nested indexes, gzip support, page listings, and HTTP or parse outcomes. |
| robots.txt | Sitemap references and unverified `Allow` / `Disallow` path hints. Crawl eligibility comes from the seed, sitemaps, and links. |

Use relations such as `declares_action`, `declares_asset`, and `declares_operation` for declarations. Use `calls_endpoint` and `loads_asset` for browser observations. Form actions and documented API operations are recorded as graph data. Form values, request bodies, response bodies, and headers are excluded. Common sensitive URL query parameters are redacted.

The graph covers the states reached by loading the seed and discoverable pages. Login-protected flows, click-only navigation, traffic later than the capture window, and browser features unsupported by Obscura can leave gaps. Check `coverage` for errors, queued pages, and truncation, and check metadata nodes for sitemap fetch and parse outcomes.

## Verification

The integration test runs Obscura against a loopback app with JavaScript-generated links, a delayed background request, nested compressed sitemaps, a form, and an OpenAPI document.

```sh
OBSCURA_BIN=/path/to/obscura cargo test --locked --test crawl -- --ignored
```
