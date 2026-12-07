# Crawl performance

Release builds on macOS ARM64 with Obscura v0.2.8, four concurrent renders, and the default 750 ms quiet period. Each value is the median of two runs. The baseline was commit `1d20539`. Wall time, CPU time, and peak RSS come from macOS `/usr/bin/time -lp`.

| Sandbox workload | Page cap | Pages rendered | Wall time, before → after | CPU time, before → after | Peak RSS, before → after |
| --- | ---: | ---: | ---: | ---: | ---: |
| [Books](https://books.toscrape.com/) | 16 | 16 | 13.74 → 13.38 s | 3.61 → 3.44 s | 163 → 164 MiB |
| [Quotes, JavaScript](https://quotes.toscrape.com/js/) | 16 | 14 | 10.58 → 10.38 s | 1.40 → 1.22 s | 75 → 77 MiB |
| [Quotes, scroll](https://quotes.toscrape.com/scroll) | 2 | 2 | 4.79 → 4.75 s | 0.36 → 0.30 s | 54 → 54 MiB |

Each public workload produced identical node, edge, and coverage data after ignoring elapsed time. The JavaScript workload recorded two off-origin redirects in both versions. The scroll workload captured the background quotes API request with HTTP 200.

The release reuses Obscura's automatic attachment to new page targets, skips unused Page domain events, and moves decoded CDP payloads into the graph-building code. Eight concurrent renders improved public throughput in a candidate run and caused page and asset request failures on a constrained loopback server. The published measurements use four.

## Repeat a public workload

Build the baseline and current commit in separate checkouts, then run each binary twice with the URL and page cap from the table.

```sh
cargo build --release --locked
/usr/bin/time -lp ./target/release/obscura-webmap https://books.toscrape.com/ \
  --concurrency 4 --max-pages 16 --output graph.json
```
