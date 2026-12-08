use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use flate2::{Compression, write::GzEncoder};

pub(super) fn start_site() -> (String, Arc<Mutex<Vec<String>>>) {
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
