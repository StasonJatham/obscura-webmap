# Obscura Webmap

A Rust CLI that uses Obscura to map a web app. It records rendered pages, links, forms, assets, and background API requests in a graph that agents can read.

## Run

Install [Obscura v0.2.8](https://github.com/h4ckf0r0day/obscura/releases/tag/v0.2.8) and put it on your PATH, or pass `--obscura /path/to/obscura`.

```sh
cargo build --release --locked
./target/release/obscura-webmap https://example.com/ --output graph.json --dot graph.dot
```

The crawler follows rendered links and sitemaps on the seed's origin. The JSON graph contains `nodes`, `edges`, and `coverage`. Coverage reflects what the browser sees during page loads. Use `--help` for crawl settings or `dot -Tsvg graph.dot -o graph.svg` to visualize the graph with Graphviz.
