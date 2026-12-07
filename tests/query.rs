use std::process::Command;

use serde_json::{Value, json};

#[test]
fn queries_saved_graph_with_bounded_agent_context() {
    let dir = tempfile::tempdir().unwrap();
    let graph = dir.path().join("graph.json");
    let page = "page:https://example.com/";
    let form = "form:page:https://example.com/:0";
    let input = "input:page:https://example.com/:0";
    let observed = "endpoint:POST https://example.com/api/items";
    let declared = "endpoint:GET https://example.com/api/items";
    let fixture = json!({
        "schema_version":1, "seed":"https://example.com/", "coverage":{"pages_rendered":1},
        "nodes":{
            (page):{"kind":"page","url":"https://example.com/","details":{"title":"Article search"}},
            (form):{"kind":"form","details":{"method":"GET"}},
            (input):{"kind":"input","details":{"name":"email","type":"email","required":true}},
            (observed):{"kind":"endpoint","url":"https://example.com/api/items","details":{"method":"POST"}},
            (declared):{"kind":"endpoint","url":"https://example.com/api/items","details":{"method":"GET"}}
        },
        "edges":[
            {"from":page,"to":form,"relation":"contains_form"},
            {"from":form,"to":input,"relation":"contains_input"},
            {"from":form,"to":declared,"relation":"declares_action"},
            {"from":page,"to":observed,"relation":"calls_endpoint","status":200}
        ]
    });
    std::fs::write(&graph, fixture.to_string()).unwrap();

    let run = |args: &[&str], code| {
        let output = Command::new(env!("CARGO_BIN_EXE_obscura-webmap"))
            .arg("query")
            .arg(&graph)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };

    let summary = run(&["summary"], 0);
    assert_eq!(summary["entry"]["id"], page);
    assert_eq!(summary["node_kinds"]["endpoint"], 2);

    let result = run(&["search", "email", "--kind", "input"], 0);
    assert_eq!(result["results"][0]["id"], input);
    let result = run(&["search", "--kind", "endpoint", "--limit", "1"], 0);
    assert_eq!(result["total"], 2);
    assert_eq!(result["next_offset"], 1);
    let result = run(
        &[
            "search", "--kind", "endpoint", "--offset", "1", "--limit", "1",
        ],
        0,
    );
    assert_eq!(result["results"][0]["id"], observed);
    assert_eq!(result["next_offset"], Value::Null);

    let node = run(&["node", "/"], 0);
    assert_eq!(node["node"]["id"], page);
    let connections = node["connections"].as_array().unwrap();
    assert!(
        connections
            .iter()
            .any(|entry| entry["node"]["id"] == observed
                && entry["evidence"] == "observed"
                && entry["status"] == 200)
    );
    assert!(
        connections
            .iter()
            .any(|entry| entry["node"]["id"] == declared
                && entry["evidence"] == "declared"
                && entry["via"] == form)
    );
    assert!(connections.iter().any(|entry| entry["node"]["id"] == input
        && entry["via"] == form
        && entry["node"]["required"] == true));

    let node = run(
        &[
            "node",
            observed,
            "--direction",
            "incoming",
            "--relation",
            "calls_endpoint",
        ],
        0,
    );
    assert_eq!(node["connections"][0]["node"]["id"], page);
    assert_eq!(node["connections"][0]["direction"], "incoming");
    let error = run(&["node", "/api/items"], 2);
    assert_eq!(error["error"]["code"], "ambiguous_node");
    let error = run(&["node", "/missing"], 2);
    assert_eq!(error["error"]["code"], "node_not_found");
}
