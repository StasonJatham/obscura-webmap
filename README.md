# Obscura Webmap

A Rust CLI that uses Obscura to map a web app. It records rendered pages, links, forms, assets, and background API requests in a graph that agents can read.

## Run

Install [Obscura v0.2.8](https://github.com/h4ckf0r0day/obscura/releases/tag/v0.2.8) and put it on your PATH, or pass `--obscura /path/to/obscura`.

```sh
cargo build --release --locked
./target/release/obscura-webmap serve
```

The local API can start, monitor, cancel, and query crawls. [Agent skill](.agents/skills/obscura-webmap/SKILL.md) · [REST API](.agents/skills/obscura-webmap/references/rest-api.md) · [CLI queries](docs/agent-queries.md)
