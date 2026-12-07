use url::Url;

pub const AGENT: &str = "ObscuraWebMap/0.1";

pub fn web_url(mut url: Url) -> Option<Url> {
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > 4096
    {
        return None;
    }
    if !url
        .fragment()
        .is_some_and(|fragment| fragment.starts_with('/') || fragment.starts_with("!/"))
    {
        url.set_fragment(None);
    }
    Some(url)
}

pub fn resolve(base: &Url, reference: &str) -> Option<Url> {
    web_url(base.join(reference).ok()?)
}

pub fn public_url(url: &Url) -> String {
    let Some(_) = url.query() else {
        return url.to_string();
    };
    let mut redacted = url.clone();
    let pairs = url.query_pairs().map(|(key, value)| {
        let lower = key.to_ascii_lowercase();
        let sensitive = [
            "token",
            "secret",
            "password",
            "passwd",
            "signature",
            "credential",
        ]
        .iter()
        .any(|part| lower.contains(part))
            || matches!(
                lower.as_str(),
                "key" | "api_key" | "apikey" | "auth" | "session" | "code"
            );
        (
            key,
            if sensitive {
                "[redacted]".into()
            } else {
                value
            },
        )
    });
    redacted.query_pairs_mut().clear().extend_pairs(pairs);
    redacted.into()
}
