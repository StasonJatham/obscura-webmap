use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use axum::extract::Request;
use axum::http::{StatusCode, header, uri::Authority};
use axum::middleware::Next;
use axum::response::Response;
use tokio::net::lookup_host;
use tokio::time::timeout;
use url::{Host, Url};

use super::fail;

pub(super) async fn local_request(request: Request, next: Next) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
        .and_then(|host| host.parse::<Authority>().ok());
    if !host.as_ref().is_some_and(is_local)
        || request
            .uri()
            .authority()
            .is_some_and(|authority| !is_local(authority))
    {
        return fail(StatusCode::FORBIDDEN, "invalid_host", "Use a loopback host");
    }
    if request.headers().contains_key(header::ORIGIN) {
        return fail(
            StatusCode::FORBIDDEN,
            "origin_not_allowed",
            "Use a local HTTP client",
        );
    }
    next.run(request).await
}

fn is_local(authority: &Authority) -> bool {
    let host = authority.host();
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

pub(super) async fn public_addresses(seed: &Url) -> Result<Vec<SocketAddr>> {
    let port = seed
        .port_or_known_default()
        .context("missing target port")?;
    let addresses: Vec<_> = match seed.host().context("missing target host")? {
        Host::Domain(host) => timeout(Duration::from_secs(8), lookup_host((host, port)))
            .await
            .context("target DNS deadline reached")??
            .collect(),
        Host::Ipv4(ip) => vec![SocketAddr::new(ip.into(), port)],
        Host::Ipv6(ip) => vec![SocketAddr::new(ip.into(), port)],
    };
    ensure!(
        !addresses.is_empty(),
        "target hostname returned no addresses"
    );
    ensure!(
        addresses.iter().all(|address| is_public(address.ip())),
        "target resolves to a non-public address. Use --allow-private-network to serve local targets"
    );
    Ok(addresses)
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return is_public(mapped.into());
            }
            match ip.segments() {
                [0x2001, 0x0000..=0x01ff | 0x0db8, ..] | [0x2002 | 0x3fff, ..] => false,
                [0x2000..=0x3fff, ..] => true,
                _ => false,
            }
        }
    }
}
