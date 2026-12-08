use serde::{Deserialize, Serialize};
use url::{Url, form_urlencoded};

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
    let fragment_query = url.fragment().and_then(|route| route.split_once('?'));
    if url.query().is_none() && fragment_query.is_none() {
        return url.to_string();
    }
    let mut redacted = url.clone();
    if let Some(query) = url.query() {
        redacted.set_query(Some(&redact_query(query)));
    }
    if let Some((route, query)) = fragment_query {
        redacted.set_fragment(Some(&format!("{route}?{}", redact_query(query))));
    }
    redacted.into()
}

fn redact_query(query: &str) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(
            form_urlencoded::parse(query.as_bytes()).map(|(name, value)| {
                let value = if sensitive_name(&name.to_ascii_lowercase()) {
                    "[redacted]".into()
                } else {
                    value
                };
                (name, value)
            }),
        )
        .finish()
}

pub fn sensitive_name(lowercase: &str) -> bool {
    [
        "token",
        "secret",
        "password",
        "passwd",
        "signature",
        "credential",
        "cookie",
        "authorization",
        "api-key",
        "api_key",
        "apikey",
        "session",
        "csrf",
        "xsrf",
    ]
    .iter()
    .any(|part| lowercase.contains(part))
        || matches!(lowercase, "key" | "auth" | "code")
}

#[derive(Deserialize, Serialize)]
pub(crate) struct UrlParameter {
    pub(crate) name: String,
    pub(crate) value: String,
    location: ParameterLocation,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ParameterLocation {
    Query,
    FragmentQuery,
}

pub(crate) fn url_parameters(public: &str) -> Vec<UrlParameter> {
    let (main, fragment) = public.split_once('#').unwrap_or((public, ""));
    [
        (main, ParameterLocation::Query),
        (fragment, ParameterLocation::FragmentQuery),
    ]
    .into_iter()
    .filter_map(|(part, location)| part.split_once('?').map(|(_, query)| (query, location)))
    .flat_map(|(query, location)| {
        form_urlencoded::parse(query.as_bytes()).map(move |(name, value)| UrlParameter {
            name: name.into_owned(),
            value: value.into_owned(),
            location,
        })
    })
    .collect()
}
