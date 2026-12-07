# Agent queries

Use the saved graph as a local lookup. Each command returns one JSON object with `schema_version: 1`. Queries read version 1 graph files.

```sh
obscura-webmap query graph.json summary
obscura-webmap query graph.json search 'email' --kind input --limit 5
obscura-webmap query graph.json search --kind endpoint
obscura-webmap query graph.json node /account/ --limit 8
obscura-webmap query graph.json node /account/ --relation calls_endpoint
obscura-webmap query graph.json node 'endpoint:GET https://example.com/api/items' --direction incoming
```

- **Summary** returns `entry.id`, crawl `coverage`, and counts by node kind and relationship. Use the entry ID to start navigating the graph.
- **Search** returns compact references under `results`. It matches keywords in IDs, URLs, titles, headings, content, and input metadata. Use `--kind` by itself to list a type of node.
- **Node** accepts a result ID, absolute URL, or path relative to the crawl seed. It returns the node, relationship counts for the selected direction before relation filtering, and paged `connections`. A page's form actions and fields include `via` with the form ID. Use each `connection.node.id` to continue traversing.

Search and node commands return `total` and `next_offset`. Pass `--offset` with the returned value until it is null. The default limit is 12 and the maximum is 50. Node queries prioritize API calls, actions, and inputs before assets. Use `--relation` more than once to select several relationships.

Use `relation` and `evidence` to distinguish observed traffic from declarations. A `calls_endpoint` connection includes HTTP status when captured. A `declares_action` connection describes a form target. Content, labels, and URL fields come from the captured site. A failed lookup exits with code 2 and a JSON `error.code`. An ambiguous URL returns candidate IDs.
