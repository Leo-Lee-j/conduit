//! One HTTP step per call. Retrying a GET must never fall back to a POST.
use super::{Asset, Job, Kind, Route, Stage, assets};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{io::Read, path::Path, time::Duration};

pub(crate) enum Outcome {
    Submitted(String),
    Pending,
    Ready(Asset),
    Failed(Option<u16>),
    Unknown(Option<u16>),
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(crate) fn execute(route: &Route, job: &Job, working: &Path) -> Outcome {
    if route.revision != job.route_revision || !route.validate() {
        return Outcome::Failed(None);
    }
    let Ok(key) = route
        .protected_key
        .as_deref()
        .map(crate::providers::credentials::unprotect)
        .transpose()
    else {
        return Outcome::Failed(None);
    };
    let agent: ureq::Agent = conduit::network::agent_config()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(180)))
        .build()
        .into();
    let mut headers = vec![];
    if let Some(key) = key {
        headers.push(("Authorization", format!("Bearer {key}")));
    }
    if job.kind == Kind::Video {
        headers.push(("X-Runway-Version", "2024-11-06".into()));
    }
    let result = match (job.stage, job.external_id.as_deref()) {
        (Stage::Submitting, None) => {
            let (path, payload) = match job.kind {
                Kind::Image => (
                    "images/generations",
                    json!({"model":route.model,"prompt":job.prompt,"n":1}),
                ),
                Kind::Video => (
                    "text_to_video",
                    json!({"model":route.model,"promptText":job.prompt,"ratio":"1280:720","duration":5}),
                ),
            };
            let mut request = agent.post(format!("{}/{path}", route.base));
            for (name, value) in headers {
                request = request.header(name, value);
            }
            request.send_json(payload)
        }
        (Stage::Polling, Some(id)) if job.kind == Kind::Video && valid_id(id) => {
            let mut request = agent.get(format!("{}/tasks/{id}", route.base));
            for (name, value) in headers {
                request = request.header(name, value);
            }
            request.call()
        }
        _ => return Outcome::Failed(None),
    };
    let mut response = match result {
        Ok(response) if response.status().is_success() => response,
        Err(ureq::Error::StatusCode(code)) if (400..500).contains(&code) && code != 408 => {
            return Outcome::Failed(Some(code));
        }
        Err(ureq::Error::StatusCode(code)) => return Outcome::Unknown(Some(code)),
        _ => return Outcome::Unknown(None),
    };
    let limit = if job.kind == Kind::Image {
        48 * 1024 * 1024
    } else {
        256 * 1024
    };
    let Ok(json): Result<Value, _> = response.body_mut().with_config().limit(limit).read_json()
    else {
        return Outcome::Unknown(None);
    };
    let bytes = match job.kind {
        Kind::Image => json["data"][0]["b64_json"]
            .as_str()
            .and_then(|s| STANDARD.decode(s).ok()),
        Kind::Video if job.external_id.is_none() => {
            return json["id"]
                .as_str()
                .filter(|id| valid_id(id))
                .map(|id| Outcome::Submitted(id.into()))
                .unwrap_or(Outcome::Unknown(None));
        }
        Kind::Video => match json["status"].as_str() {
            Some("PENDING" | "RUNNING" | "THROTTLED") => return Outcome::Pending,
            Some("FAILED" | "CANCELLED" | "CANCELED") => return Outcome::Failed(None),
            Some("SUCCEEDED") => json["output"][0]
                .as_str()
                .and_then(|raw| download(&agent, route, raw)),
            _ => None,
        },
    };
    bytes
        .and_then(|bytes| assets::store(working, job, &bytes))
        .map(Outcome::Ready)
        .unwrap_or(Outcome::Unknown(None))
}

fn download(agent: &ureq::Agent, route: &Route, raw: &str) -> Option<Vec<u8>> {
    let url = url::Url::parse(raw).ok()?;
    // A private gateway may serve its own results. Only the validated API
    // origin (including port) or a known HTTPS CDN can receive the bare GET.
    let same_origin = url.origin() == url::Url::parse(&route.base).ok()?.origin();
    let cdn = url.scheme() == "https"
        && url.port().is_none()
        && url.domain().is_some_and(|host| {
            host.ends_with(".runwayml.com")
                || host.ends_with(".cloudfront.net")
                || host.ends_with(".runwayml.cloud")
        });
    if !matches!(url.scheme(), "https" | "http")
        || url.password().is_some()
        || !url.username().is_empty()
        || url.fragment().is_some()
        || !(same_origin || cdn)
    {
        return None;
    }
    let mut response = agent.get(url.as_str()).call().ok()?;
    if response.status().as_u16() != 200 {
        return None;
    }
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(assets::LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= assets::LIMIT).then_some(bytes)
}
