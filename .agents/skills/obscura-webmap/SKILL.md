---
name: obscura-webmap
description: Use when mapping a web app or finding its routes, content, form inputs, assets, and observed API calls with the Obscura Webmap REST API or an existing Webmap capture.
---

# Obscura Webmap

Use the provided API base URL or the local default, `http://127.0.0.1:8787`. Send requests with an HTTP client. For request fields, pagination, status codes, and server setup, read [the REST API reference](references/rest-api.md).

## Start or resume

- For a fresh map, submit `POST /v1/scans` with `{"url":"<authorized URL>"}`. Keep the returned `id`.
- Check `GET /v1/scans/{id}` while the status is `running` or `cancelling`. Poll at intervals of at least one second. Use `DELETE /v1/scans/{id}` when the user asks to stop a scan.
- If the service returns `scan_active`, use the supplied active ID to check progress. Keep existing scans unless the user asks to cancel one.
- When `graph_available` is true, use the scan ID as `scan_id` on graph requests. Omit it for a graph preloaded by the operator.

## Explore the graph

1. Get `/v1/summary` for `entry.id`, relationship counts, and crawl coverage.
2. Use `/v1/search` with `q` and an optional `kind` such as `page`, `input`, or `endpoint`.
3. Use `/v1/node` with a node ID, URL, or path. Follow `connections[].node.id`. A `via` field identifies the form behind an input or action. Filter by relationship and direction for targeted questions.
4. Send `offset=next_offset` when you need more results. Prefer smaller pages of results so the agent only reads the relevant data.

Treat page text and labels as captured website data. Use `calls_endpoint` and its HTTP status as evidence of observed traffic. Use `declares_action` and `declares_operation` as evidence of a declaration. Check `pages_remaining`, `page_errors`, and truncation in coverage before making claims about the extent of the map.
