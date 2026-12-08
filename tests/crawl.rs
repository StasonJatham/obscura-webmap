use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};

#[test]
#[ignore = "requires the Obscura v0.2.8 executable in OBSCURA_BIN"]
fn maps_rendered_app_and_network() {
    let obscura =
        std::env::var_os("OBSCURA_BIN").expect("set OBSCURA_BIN to the Obscura executable");
    let (site, paths) = start_site();
    let directory = tempfile::tempdir().unwrap();
    let dot = directory.path().join("graph.dot");
    let output = Command::new(env!("CARGO_BIN_EXE_obscura-webmap"))
        .args([
            &site,
            "--allow-private-network",
            "--settle-ms",
            "900",
            "--max-pages",
            "12",
            "--dot",
        ])
        .arg(&dot)
        .arg("--obscura")
        .arg(obscura)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let graph: Value = serde_json::from_slice(&output.stdout).unwrap();
    let diagnostic = || serde_json::to_string_pretty(&graph).unwrap();
    let nodes = graph["nodes"].as_object().unwrap();
    let edges = graph["edges"].as_array().unwrap();
    assert_eq!(graph["schema_version"], 1);
    assert_eq!(graph["coverage"]["pages_remaining"], 0, "{}", diagnostic());
    let root = format!("page:{site}/");
    assert_eq!(
        nodes[&root]["details"]["title"],
        "Fixture shop",
        "{}",
        diagnostic()
    );
    assert_eq!(
        nodes[&format!("page:{site}/client-route")]["details"]["title"],
        "Client route",
        "{}",
        diagnostic()
    );
    assert_eq!(
        nodes[&format!("page:{site}/catalog-only")]["details"]["title"],
        "Sitemap page",
        "{}",
        diagnostic()
    );
    assert!(nodes.contains_key("path_hint:disallow /catalog-only"));
    assert!(nodes.contains_key("path_hint:disallow /hint-only"));
    assert!(
        nodes[&format!("input:{root}:0")]["details"]["name"] == "email",
        "{}",
        diagnostic()
    );
    let edge = |from: &str, to: &str, relation: &str| {
        edges
            .iter()
            .find(|edge| edge["from"] == from && edge["to"] == to && edge["relation"] == relation)
            .unwrap_or_else(|| panic!("missing edge {from} -> {to} ({relation})\n{}", diagnostic()))
    };
    assert_eq!(
        edge(
            &root,
            &format!("endpoint:GET {site}/api/items"),
            "calls_endpoint"
        )["status"],
        200
    );
    let api = edge(
        &root,
        &format!("endpoint:GET {site}/api/items"),
        "calls_endpoint",
    );
    assert_eq!(api["request_headers"]["x-fixture-request"], "webmap");
    assert_eq!(api["request_headers"]["authorization"], "[redacted]");
    assert_eq!(api["response_headers"]["x-fixture-response"], "items");
    assert_eq!(api["response_headers"]["set-cookie"], "[redacted]");
    let route = format!("page:{site}/client-route?sort=1&sort=2#/view?token=%5Bredacted%5D");
    assert_eq!(
        nodes[&route]["url_parameters"],
        json!([
            {"name":"sort","value":"1","location":"query"},
            {"name":"sort","value":"2","location":"query"},
            {"name":"token","value":"[redacted]","location":"fragment_query"}
        ])
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("fixture-auth-value"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("fixture-fragment-value"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("fixture-cookie-value"));
    let form = format!("form:{root}:0");
    let input_id = |name| {
        nodes
            .iter()
            .find(|(_, node)| node["kind"] == "input" && node["details"]["id"] == name)
            .map(|(id, _)| id.as_str())
            .unwrap()
    };
    edge(&form, input_id("coupon"), "contains_input");
    edge(
        &format!("form:{root}:1"),
        input_id("search"),
        "contains_input",
    );
    edge(&root, input_id("notes"), "contains_input");
    assert_eq!(nodes[input_id("notes")]["details"]["editable"], true);
    assert_eq!(nodes[input_id("quantity")]["details"]["type"], "spinbutton");
    assert_eq!(nodes[input_id("files")]["details"]["multiple"], true);
    let output_id = format!("output:{root}:0");
    edge(&root, &output_id, "contains_output");
    assert_eq!(nodes[&output_id]["details"]["role"], "status");
    edge(
        input_id("preview"),
        &format!("endpoint:GET {site}/preview"),
        "declares_action",
    );
    edge(&root, "host:127.0.0.1", "accesses_host");
    edge(&root, "host:localhost", "accesses_host");
    assert!(!nodes.contains_key("host:declared.invalid"));
    let git = format!("page:{site}/.git/");
    let env = format!("page:{site}/%2Eenv.local");
    edge(&root, &git, "links_to");
    edge(&root, &env, "links_to");
    assert_eq!(nodes[&git]["path_note"], "git_metadata");
    assert_eq!(nodes[&env]["path_note"], "environment_file");
    assert_eq!(
        nodes[&format!("sitemap:{site}/.env.sitemap")]["path_note"],
        "environment_file"
    );
    assert_eq!(
        edge(
            &root,
            &format!("endpoint:GET {site}/api/later"),
            "calls_endpoint"
        )["status"],
        200
    );
    assert_eq!(
        edge(&root, &format!("asset:{site}/app.js"), "loads_asset")["status"],
        200
    );
    edge(
        &format!("page:{site}/schema"),
        &format!("endpoint:GET {site}/v1/items"),
        "declares_operation",
    );
    assert_eq!(
        nodes[&format!("endpoint:GET {site}/v1/items")]["details"]["declared_url_parameters"],
        json!([
            {"name":"limit","location":"query","required":false}
        ])
    );
    edge(
        &format!("form:{root}:0"),
        &format!("endpoint:POST {site}/submit"),
        "declares_action",
    );
    let requests = paths.lock().unwrap();
    assert!(
        !requests.iter().any(|path| path.starts_with("/.git/")
            || path.starts_with("/.env")
            || path.starts_with("/%2Eenv")),
        "{requests:?}"
    );
    assert!(
        !requests.iter().any(|request| matches!(
            request.as_str(),
            "/submit" | "/hint-only" | "/outside-child"
        )),
        "{requests:?}"
    );
    assert!(
        requests
            .iter()
            .filter(|request| request.as_str() == "/outside")
            .count()
            <= 1,
        "{requests:?}"
    );
    assert!(
        std::fs::read_to_string(dot)
            .unwrap()
            .starts_with("digraph webmap")
    );
}

fn start_site() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let site = format!("http://127.0.0.1:{port}");
    let paths = Arc::new(Mutex::new(Vec::new()));
    let observed = paths.clone();
    let origin = site.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let origin = origin.clone();
            let observed = observed.clone();
            thread::spawn(move || answer(stream, &origin, port, &observed));
        }
    });
    (site, paths)
}

#[tokio::test]
#[ignore = "requires the Obscura v0.2.8 executable in OBSCURA_BIN"]
async fn rest_controls_and_queries_a_crawl() {
    use reqwest::StatusCode;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::process::Command;
    use tokio::time::{sleep, timeout};

    let obscura =
        std::env::var_os("OBSCURA_BIN").expect("set OBSCURA_BIN to the Obscura executable");
    let (site, _) = start_site();
    let mut server = Command::new(env!("CARGO_BIN_EXE_obscura-webmap"))
        .args([
            "serve",
            "--bind",
            "127.0.0.1:0",
            "--allow-private-network",
            "--obscura",
        ])
        .arg(obscura)
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut logs = BufReader::new(server.stderr.take().unwrap()).lines();
    let log = timeout(Duration::from_secs(8), logs.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let base = log
        .strip_prefix("Obscura Webmap API listening on ")
        .unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();

    let start = |url: String, max_pages: usize| {
        client
            .post(format!("{base}/v1/scans"))
            .header("content-type", "application/json")
            .body(serde_json::json!({"url":url,"max_pages":max_pages,"settle_ms":900}).to_string())
    };
    let response = start(format!("{site}/slow"), 1).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let status_url = format!("{base}{}", response.headers()["location"].to_str().unwrap());
    assert_eq!(
        start(site.clone(), 12).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        client.delete(&status_url).send().await.unwrap().status(),
        StatusCode::ACCEPTED
    );
    timeout(Duration::from_secs(12), async {
        loop {
            let state: Value = body(client.get(&status_url).send().await.unwrap()).await;
            if state["status"] == "cancelled" {
                assert_eq!(state["graph_available"], true);
                break;
            }
            assert_eq!(state["status"], "cancelling", "{state}");
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();

    let response = start(site.clone(), 12).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let status_url = format!("{base}{}", response.headers()["location"].to_str().unwrap());
    let state: Value = body(response).await;
    let id = state["id"].as_str().unwrap();
    assert_eq!(state["status"], "running");
    timeout(Duration::from_secs(15), async {
        loop {
            let state: Value = body(client.get(&status_url).send().await.unwrap()).await;
            if state["status"] == "completed" {
                assert_eq!(state["graph_available"], true);
                assert!(state["coverage"]["pages_rendered"].as_u64().unwrap() >= 4);
                break;
            }
            assert_eq!(state["status"], "running", "{state}");
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();

    let summary = client
        .get(format!("{base}/v1/summary"))
        .query(&[("scan_id", id)])
        .send()
        .await
        .unwrap();
    assert_eq!(summary.status(), StatusCode::OK);
    let summary: Value = body(summary).await;
    assert_eq!(summary["seed"], format!("{site}/"));
    assert_eq!(summary["node_kinds"]["host"], 2);

    let node = client
        .get(format!("{base}/v1/node"))
        .query(&[
            ("scan_id", id),
            ("id", "/"),
            ("relation", "calls_endpoint"),
            ("limit", "1"),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(node.status(), StatusCode::OK);
    let node = body(node).await;
    assert_eq!(node["total"], 2);
    assert_eq!(node["next_offset"], 1);
    assert_eq!(node["connections"][0]["evidence"], "observed");
    assert_eq!(node["connections"][0]["status"], 200);
    assert_eq!(
        node["connections"][0]["request_headers"]["x-fixture-request"],
        "webmap"
    );
    assert_eq!(
        node["connections"][0]["response_headers"]["x-fixture-response"],
        "items"
    );

    let route = body(
        client
            .get(format!("{base}/v1/node"))
            .query(&[
                ("scan_id", id),
                (
                    "id",
                    "/client-route?sort=1&sort=2#/view?token=fixture-fragment-value",
                ),
            ])
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(route["node"]["url_parameters"][2]["value"], "[redacted]");

    let data: Value = body(
        client
            .get(format!("{base}/v1/graph"))
            .query(&[("scan_id", id)])
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(data["schema_version"], 1);
    assert!(
        data["nodes"]
            .as_object()
            .unwrap()
            .contains_key(&format!("page:{site}/"))
    );

    let invalid = client
        .get(format!("{base}/v1/search"))
        .query(&[("limit", "0")])
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body(invalid).await["error"]["code"], "invalid_parameters");
    assert_eq!(
        client
            .get(format!("{base}/v1/scans"))
            .header("host", "example.com")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        start(site, 1)
            .header("origin", "https://example.com")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    server.kill().await.unwrap();
}

async fn body(response: reqwest::Response) -> serde_json::Value {
    serde_json::from_slice(&response.bytes().await.unwrap()).unwrap()
}

fn answer(mut stream: TcpStream, site: &str, port: u16, paths: &Mutex<Vec<String>>) {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut first = String::new();
    if reader.read_line(&mut first).unwrap_or_default() == 0 {
        return;
    }
    let Some(path) = first.split_whitespace().nth(1) else {
        return;
    };
    paths.lock().unwrap().push(path.to_owned());
    if path == "/slow" {
        thread::sleep(Duration::from_secs(3));
    }
    for line in reader.lines().map_while(Result::ok) {
        if line.is_empty() {
            break;
        }
    }
    let (status, content_type, extra, body) = match path {
        "/" => ("200 OK", "text/html", String::new(), format!(r#"<!doctype html>
            <title>Fixture shop</title><link rel="stylesheet" href="/shop.css">
            <link rel="service-desc" href="/schema"><main><h1>Shop</h1>
            <form id="checkout" method="post" action="/submit"><label>Email<input name="email" type="email" required></label>
            <input id="files" type="file" multiple><button id="preview" formaction="/preview" formmethod="get">Preview</button></form>
            <input id="coupon" name="coupon" form="checkout"><div id="notes" contenteditable="TRUE"></div>
            <div id="quantity" role="spinbutton"></div>
            <div role="form" aria-label="Custom search"><div id="search" role="searchbox"></div></div>
            <output id="total" role="status" aria-label="Order total"></output>
            <a href="/client-route?sort=1&amp;sort=2#/view?token=fixture-fragment-value">Route parameters</a>
            <a href="https://declared.invalid/never">Declared only</a>
            <a href="/.git/">Repository reference</a><a href="/%2Eenv.local">Local environment reference</a>
            <link rel="stylesheet" href="http://localhost:{port}/embedded.css">
            <a href="/redirect">Outside redirect</a><script src="/app.js"></script></main>"#).into_bytes()),
        "/app.js" => ("200 OK", "application/javascript", String::new(), br#"
            const link = document.createElement('a');
            link.setAttribute('href', '/client-route');
            link.textContent = 'Client route';
            document.querySelector('main').appendChild(link);
            fetch('/api/items', {headers: {'X-Fixture-Request': 'webmap', Authorization: 'Bearer fixture-auth-value'}}).then(response => response.json()).then(data => {
              document.querySelector('h1').textContent = data.heading;
            });
            setTimeout(() => { fetch('/api/later'); }, 500);"#.to_vec()),
        "/shop.css" | "/embedded.css" => ("200 OK", "text/css", String::new(), b"main{max-width:70ch}".to_vec()),
        "/client-route" => ("200 OK", "text/html", String::new(), b"<title>Client route</title><h1>Rendered link target</h1>".to_vec()),
        "/client-route?sort=1&sort=2" => ("200 OK", "text/html", String::new(), b"<title>Route parameters</title>".to_vec()),
        "/catalog-only" => ("200 OK", "text/html", String::new(), b"<title>Sitemap page</title>".to_vec()),
        "/api/items" => ("200 OK", "application/json", "X-Fixture-Response: items\r\nSet-Cookie: auth=fixture-cookie-value\r\n".to_owned(), br#"{"heading":"Loaded asynchronously"}"#.to_vec()),
        "/api/later" => ("200 OK", "application/json", String::new(), br#"{"ok":true}"#.to_vec()),
        "/schema" => ("200 OK", "application/json", String::new(), br#"{"openapi":"3.1.0","servers":[{"url":"/v1"}],"paths":{"/items":{"get":{"summary":"List items","parameters":[{"name":"limit","in":"query"}]}}}}"#.to_vec()),
        "/redirect" => ("302 Found", "text/plain", format!("Location: http://localhost:{port}/outside\r\n"), Vec::new()),
        "/outside" => (
            "200 OK", "text/html", String::new(),
            format!("<title>Outside</title><a href='{site}/outside-child'>Outside link</a>").into_bytes(),
        ),
        "/robots.txt" => ("200 OK", "text/plain", String::new(), format!("User-agent: *\nDisallow: /catalog-only\nDisallow: /hint-only\nSitemap: {site}/index.xml\nSitemap: {site}/.env.sitemap\n").into_bytes()),
        "/index.xml" => ("200 OK", "application/xml", String::new(), format!("<sitemapindex xmlns='http://www.sitemaps.org/schemas/sitemap/0.9'><sitemap><loc>{site}/nested.xml.gz</loc></sitemap></sitemapindex>").into_bytes()),
        "/nested.xml.gz" => {
            let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
            write!(gzip, "<urlset><url><loc>{site}/catalog-only</loc></url></urlset>").unwrap();
            ("200 OK", "application/gzip", String::new(), gzip.finish().unwrap())
        }
        _ => ("404 Not Found", "text/plain", String::new(), Vec::new()),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(&body);
}
