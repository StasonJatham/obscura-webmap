# Contributing

Use Rust 1.86 or later. Put Obscura v0.2.8 on your `PATH` or set `OBSCURA_BIN` to its executable for the browser integration tests. [Obscura release](https://github.com/h4ckf0r0day/obscura/releases/tag/v0.2.8)

## Layout

| Path | Responsibility |
| --- | --- |
| `src/main.rs` | CLI entry point |
| `src/api/` | Loopback REST API, scan lifecycle, and access checks |
| `src/browser/` | Obscura process, CDP session, and embedded DOM extraction |
| `src/crawl.rs`, `src/discovery.rs` | Bounded crawl scheduling and discovery metadata |
| `src/graph.rs`, `src/query.rs` | Graph creation and saved graph queries |
| `src/review.rs`, `src/scope.rs` | Local source-finding imports and URL handling |
| `tests/` | CLI and REST integration tests with loopback fixtures |
| `.agents/skills/obscura-webmap/` | Portable agent skill and REST reference |

## Checks

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
OBSCURA_BIN=$(command -v obscura) cargo test --locked --test crawl -- --ignored
cargo build --locked --release
cargo package --locked
```

Run `cargo audit` with `cargo-audit` installed to check the lockfile against RustSec advisories. GitHub CI runs these checks and compiles with the minimum Rust version. Package verification builds from Cargo's packaged sources and runs from a clean Git checkout in CI. [CI workflow](../.github/workflows/ci.yml)

Use targeted dependency updates such as `cargo update -p <crate>`. Review and commit `Cargo.lock` with dependency changes. Include the commands and results used to verify a contribution. Use [the security policy](SECURITY.md) for security reports.
