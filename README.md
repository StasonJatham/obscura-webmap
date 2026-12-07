# Obscura Webmap

A Rust CLI that uses Obscura to map a web app. It records rendered pages, links, forms, assets, and background API requests in a graph that agents can read.

## Run

Install [Obscura v0.2.8](https://github.com/h4ckf0r0day/obscura/releases/tag/v0.2.8) and put it on your PATH, or pass `--obscura /path/to/obscura`.

```sh
cargo build --release --locked
./target/release/obscura-webmap https://example.com/ --output graph.json
./target/release/obscura-webmap query graph.json summary
```

Agents can use `query search` to find nodes and `query node` to follow their relationships. Queries work offline against saved graphs. [Agent query reference](docs/agent-queries.md)
