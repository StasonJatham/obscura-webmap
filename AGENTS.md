# Obscura Webmap

- Keep one Rust executable. `src/main.rs` dispatches the CLI, `src/api/` serves HTTP, and `src/browser/` owns Obscura and its embedded DOM extractor.
- Keep crawl scheduling in `src/crawl.rs`, graph construction in `src/graph.rs`, saved graph queries in `src/query.rs`, and local ESLint imports in `src/review.rs`.
- Preserve the version 1 graph and REST contracts. Keep target admission, redaction, and capture limits in their owning modules.
- Use loopback fixtures for routine verification. Keep captures and local secrets out of Git.
- Run the checks in [Contributing](docs/CONTRIBUTING.md). Update the [REST reference](.agents/skills/obscura-webmap/references/rest-api.md) when HTTP behavior changes.
