# REST API

Start the local service with `obscura-webmap serve`. An operator can supply a previously captured graph with `obscura-webmap serve graph.json`. The default address is `http://127.0.0.1:8787`. Use `--bind` for another loopback address, `--obscura` for the browser executable, or `--allow-private-network` for authorized local development targets. Agents interact with the service over HTTP.

## Scan lifecycle

| Method and path | Request or result |
| --- | --- |
| `POST /v1/scans` | JSON body with `url`. Optional settings are `max_pages` (default 250), `concurrency` (4), `page_timeout` (25 seconds), and `settle_ms` (750 milliseconds). Returns HTTP 202 and the scan ID. |
| `GET /v1/scans` | List recent scan statuses and IDs. |
| `GET /v1/scans/{id}` | Read status, current coverage, graph availability, and any failure message. |
| `DELETE /v1/scans/{id}` | Request cancellation and return current status. Completed portions of a cancelled scan remain queryable. |

Statuses are `running`, `cancelling`, `completed`, `cancelled`, and `failed`. Only one crawl runs at a time. HTTP 409 with `error.code: scan_active` includes the current `scan_id`. The service retains the four most recent scan records in memory. An explicit graph export can persist a result across restarts.

## Graph results

Use the completed scan's `scan_id` as a query parameter. A preloaded graph is selected when the parameter is omitted.

| GET path | Query parameters | Result |
| --- | --- | --- |
| `/v1/summary` | `scan_id` | Entry node, coverage, counts by kind and relationship. |
| `/v1/search` | `scan_id`, `q`, `kind`, `limit`, `offset` | Compact node references. Omit `q` to list nodes of a kind. |
| `/v1/node` | `scan_id`, `id`, `relation`, `direction`, `limit`, `offset` | Node details and related nodes. |
| `/v1/graph` | `scan_id` | Download the full version 1 graph when a full export is needed. |

`id` accepts a node ID, URL, or path. URL-encode query parameter values. Separate relationship filters with commas. Direction is `incoming`, `outgoing`, or `both` (default). The default result limit is 12 and the maximum is 50. A null `next_offset` marks the final page.

| To inspect | Read |
| --- | --- |
| Browser headers | `connections[].request_headers` and `connections[].response_headers` on network edges. Names are lowercase. Recognized credential and cookie values are redacted. Obscura supplies the available fields. |
| URL parameters | `node.url_parameters` preserves order, repeated names and blank values in the URL query and hash-route query. `node.details.declared_url_parameters` lists path and query fields from OpenAPI. |
| Inputs and outputs | `contains_form`, `contains_input`, and `contains_output`. The graph includes native fields, eligible ARIA controls, editable regions, and declared output or live-status regions. |
| Accessed hosts | `kind=host` and the response-backed `accesses_host` and `served_by` relationships. `attempts_host` indicates an attempt without a recorded HTTP response. |
| Configuration-related paths | `path_note` on existing URL nodes. Search for `git_metadata` or `environment_file`. The crawler skips automatic document and metadata requests to these paths. |
| Source findings | `kind=code_sink` or `has_source_finding` on the entry page of an annotated graph. The `source_review` evidence includes the ESLint rule and project-relative location. |

Header values are limited to 2 KiB, header sets to about 8 KiB per direction, and aggregate header storage to about 32 MiB per graph. Check `pages_truncated` and `header_limit_reached` for truncation. Coverage reflects the rendered states and events exposed by Obscura.

The API returns JSON errors for invalid parameters (HTTP 400), missing scans or nodes (404), ambiguous IDs (409, with candidates), and graphs that are not available (409). A failed scan can still have a graph. Check `graph_available` before querying.
