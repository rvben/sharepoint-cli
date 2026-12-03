//! Microsoft Graph client.
//!
//! Centralizes HTTP, auth header injection, error mapping, retry/backoff for
//! 429/5xx, and paging continuation. Sub-modules (sites, drives, search,
//! download) call `GraphClient::get_json` / `iterator` etc. — they don't
//! build their own clients.

use std::time::Duration;

use reqwest::{Method, Response, StatusCode};
use serde::de::DeserializeOwned;
use tokio::time::sleep;

use crate::auth::AuthContext;
use crate::error::{CliError, Result};
use crate::util;

/// Maximum number of automatic retries on 429 / 5xx.
const MAX_RETRIES: u32 = 3;

#[derive(Clone)]
pub struct GraphClient {
    auth: AuthContext,
}

impl GraphClient {
    pub fn new(auth: AuthContext) -> Self {
        Self { auth }
    }

    /// Build a fully-qualified URL from a path. Accepts both absolute URLs
    /// (used when following `@odata.nextLink`) and bare paths.
    pub(crate) async fn url(&self, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") {
            return path.to_string();
        }
        let cfg = self.auth.config().await;
        let base = cfg.graph_endpoint.trim_end_matches('/');
        if let Some(rest) = path.strip_prefix('/') {
            format!("{base}/{rest}")
        } else {
            format!("{base}/{path}")
        }
    }

    /// Perform a GET and parse JSON, with retry/backoff and Graph error mapping.
    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp = self.send(Method::GET, path, None).await?;
        let body = resp.text().await?;
        serde_json::from_str(&body).map_err(|e| CliError::Protocol(format!("Graph JSON: {e}")))
    }

    /// Perform a request that returns a streaming body (e.g., download).
    /// `body` is cloned per retry attempt; pass `None` for GET/HEAD.
    pub(crate) async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<Response> {
        let url = self.url(path).await;
        // Validate server-provided continuations as well as user page tokens,
        // before loading credentials or attaching a bearer token.
        validate_token_host(&self.graph_endpoint().await, &url)
            .map_err(|e| CliError::Protocol(e.to_string()))?;
        let mut attempt: u32 = 0;
        loop {
            let token = self.auth.access_token().await?;
            let http = self.auth.http().await;
            let mut req = http
                .request(method.clone(), &url)
                .bearer_auth(&token)
                .header("Accept", "application/json");
            if let Some(b) = body.as_ref() {
                req = req.body(b.clone());
            }
            let resp = req.send().await.map_err(|e| {
                CliError::Http(format!("graph {method} {url}: {}", e.without_url()))
            })?;

            let status = resp.status();
            if status.is_success() {
                return Ok(resp);
            }

            let retry_after = resp
                .headers()
                .get("Retry-After")
                .and_then(|v| v.to_str().ok())
                .and_then(util::parse_retry_after);

            let body_text = resp.text().await.unwrap_or_default();
            let cfg = self.auth.config().await;
            let detail = if cfg.debug_http {
                format!(": {body_text}")
            } else {
                String::new()
            };

            if status == StatusCode::TOO_MANY_REQUESTS && attempt < MAX_RETRIES {
                let secs = retry_after
                    .map(|d| d.as_secs())
                    .unwrap_or_else(|| 2u64.pow(attempt));
                sleep(Duration::from_secs(secs)).await;
                attempt += 1;
                continue;
            }
            if status.is_server_error()
                && attempt < MAX_RETRIES
                && matches!(method, Method::GET | Method::HEAD)
            {
                let secs = retry_after
                    .map(|d| d.as_secs())
                    .unwrap_or_else(|| 2u64.pow(attempt));
                sleep(Duration::from_secs(secs)).await;
                attempt += 1;
                continue;
            }

            return Err(map_status(status, &body_text, &detail));
        }
    }

    /// Return the configured Graph API endpoint (e.g. `"https://graph.microsoft.com/v1.0"`).
    pub(crate) async fn graph_endpoint(&self) -> String {
        self.auth.config().await.graph_endpoint.clone()
    }

    /// Drain a paged collection by following `@odata.nextLink` until exhausted.
    pub(crate) async fn page_all<T: DeserializeOwned>(&self, first_path: &str) -> Result<Vec<T>> {
        let mut acc = Vec::new();
        let mut next = Some(first_path.to_string());
        let mut seen = std::collections::HashSet::new();
        while let Some(p) = next.take() {
            crate::pagination::record_page(&mut seen, &self.url(&p).await)?;
            let page: PagedResponse<T> = self.get_json(&p).await?;
            acc.extend(page.value);
            next = page.next_link;
        }
        Ok(acc)
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct PagedResponse<T> {
    pub(crate) value: Vec<T>,
    #[serde(rename = "@odata.nextLink", default)]
    pub(crate) next_link: Option<String>,
}

fn map_status(status: StatusCode, body: &str, detail: &str) -> CliError {
    let primary = extract_graph_error_message(body).unwrap_or_else(|| status.to_string());
    match status {
        StatusCode::UNAUTHORIZED => CliError::Auth(format!("Graph 401: {primary}{detail}")),
        StatusCode::FORBIDDEN => CliError::Forbidden(format!("Graph 403: {primary}{detail}")),
        StatusCode::NOT_FOUND => CliError::NotFound(format!("{primary}{detail}")),
        StatusCode::TOO_MANY_REQUESTS => CliError::RateLimit,
        s => CliError::Api {
            status: s.as_u16(),
            message: format!("{primary}{detail}"),
        },
    }
}

/// A pagination cursor that tracks position across Graph pages.
///
/// Encoded as base64(JSON) in the `--page` / `next` fields so agents
/// can resume exactly where they left off, even mid-page.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    /// The listing the token continues, as `sites_scope`, `children_scope`
    /// or `search_scope` name it. A continuation URL cannot be checked
    /// against the command it is resumed with: resumed with another folder or
    /// query, it would list what it names under the wrong heading.
    pub scope: String,
    /// The Graph URL to fetch next. `None` means the collection is exhausted.
    pub next: Option<String>,
    /// Number of items to skip at the beginning of the page returned by `next`.
    /// Non-zero only when `--limit` cut off partway through a Graph page.
    #[serde(default)]
    pub skip: usize,
}

/// The scope of a `sites list` token.
pub fn sites_scope(query: Option<&str>) -> String {
    scope(&[Some("sites"), query])
}

/// The scope of a `files ls` token: the folder `folder` of drive `drive_id`.
pub(crate) fn children_scope(drive_id: &str, folder: &str) -> String {
    scope(&[Some("ls"), Some(drive_id), Some(folder.trim_matches('/'))])
}

/// The scope of a `files find` token.
pub(crate) fn search_scope(
    drive_id: &str,
    folder: &str,
    query: &str,
    name: Option<&str>,
) -> String {
    scope(&[
        Some("find"),
        Some(drive_id),
        Some(folder.trim_matches('/')),
        Some(query),
        name,
    ])
}

/// The parts as a JSON array, which keeps them apart whatever they contain.
fn scope(parts: &[Option<&str>]) -> String {
    serde_json::to_string(parts).expect("a list of strings serializes")
}

/// Resume inside the fetched page only when it still has unconsumed items.
pub(crate) fn page_cursor(
    scope: &str,
    fetched: &str,
    next: Option<String>,
    consumed: usize,
    page_len: usize,
) -> Option<Cursor> {
    if consumed < page_len {
        Some(Cursor {
            scope: scope.to_owned(),
            next: Some(fetched.to_owned()),
            skip: consumed,
        })
    } else {
        next.map(|url| Cursor {
            scope: scope.to_owned(),
            next: Some(url),
            skip: 0,
        })
    }
}

/// Encode a `Cursor` as a base64url string suitable for the `--page` / `next`
/// field. The encoding is base64(JSON) so the token is opaque to the caller.
pub fn encode_cursor(cursor: &Cursor) -> String {
    use base64::Engine as _;
    let json = serde_json::to_string(cursor).expect("Cursor serialization is infallible");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json.as_bytes())
}

/// Decode a `--page` token back to a `Cursor`, validating that it continues
/// the listing `scope` names and that any URL in `cursor.next` has the same
/// origin (scheme, host, and port) as the API endpoint.
/// Reject credentials in URLs and foreign origins before attaching credentials.
pub(crate) fn decode_cursor(graph_endpoint: &str, token: &str, scope: &str) -> Result<Cursor> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(token.as_bytes())
        .map_err(|_| CliError::Input("invalid page token (not base64)".into()))?;
    let s = String::from_utf8(bytes)
        .map_err(|_| CliError::Input("invalid page token (not utf-8)".into()))?;
    let cursor: Cursor =
        serde_json::from_str(&s).map_err(|_| CliError::Input("invalid page token".into()))?;
    if cursor.scope != scope {
        return Err(CliError::Input(
            "invalid page token for this collection".into(),
        ));
    }
    if let Some(ref url) = cursor.next {
        validate_token_host(graph_endpoint, url)?;
    }
    Ok(cursor)
}

/// Validate the complete origin of a page token or server continuation.
fn validate_token_host(graph_endpoint: &str, candidate: &str) -> Result<()> {
    let token_url = url::Url::parse(candidate)
        .map_err(|_| CliError::Input("invalid page token (not a URL)".into()))?;
    let allowed = url::Url::parse(graph_endpoint)
        .map_err(|_| CliError::Other("invalid configured graph_endpoint".into()))?;
    let allowed_host = allowed
        .host_str()
        .ok_or_else(|| CliError::Other("graph_endpoint must have a host".into()))?;
    if token_url.origin() != allowed.origin()
        || !token_url.username().is_empty()
        || token_url.password().is_some()
    {
        return Err(CliError::Input(format!(
            "URL host or origin mismatch; refusing to follow untrusted host (expected {allowed_host})"
        )));
    }
    Ok(())
}

fn extract_graph_error_message(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let err = v.get("error")?;
    let code = err.get("code").and_then(|c| c.as_str()).unwrap_or("");
    let msg = err.get("message").and_then(|m| m.as_str()).unwrap_or("");
    Some(if code.is_empty() {
        msg.to_string()
    } else {
        format!("{code}: {msg}")
    })
}

pub mod download;
pub(crate) mod drives;
pub(crate) mod search;
pub(crate) mod sites;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_graph_error_message_handles_well_formed_body() {
        let body =
            r#"{"error":{"code":"itemNotFound","message":"The resource could not be found."}}"#;
        let msg = extract_graph_error_message(body).unwrap();
        assert!(msg.contains("itemNotFound"));
        assert!(msg.contains("could not be found"));
    }

    #[test]
    fn extract_graph_error_message_returns_none_for_non_json() {
        assert!(extract_graph_error_message("not json").is_none());
    }

    #[test]
    fn map_status_404_is_not_found() {
        let body = r#"{"error":{"code":"itemNotFound","message":"missing"}}"#;
        let err = map_status(StatusCode::NOT_FOUND, body, "");
        assert!(matches!(err, CliError::NotFound(_)));
    }

    /// A 401 rejects the token; a 403 refuses one resource to a valid token.
    #[test]
    fn map_status_401_is_auth_and_403_is_forbidden() {
        let body = r#"{"error":{"code":"accessDenied","message":"denied"}}"#;
        assert!(matches!(
            map_status(StatusCode::UNAUTHORIZED, body, ""),
            CliError::Auth(m) if m == "Graph 401: accessDenied: denied"
        ));
        assert!(matches!(
            map_status(StatusCode::FORBIDDEN, body, ""),
            CliError::Forbidden(m) if m == "Graph 403: accessDenied: denied"
        ));
    }

    #[test]
    fn map_status_429_is_rate_limit() {
        let err = map_status(StatusCode::TOO_MANY_REQUESTS, "", "");
        assert!(matches!(err, CliError::RateLimit));
    }

    #[test]
    fn map_status_500_is_api_error() {
        let err = map_status(StatusCode::INTERNAL_SERVER_ERROR, "", "");
        match err {
            CliError::Api { status, .. } => assert_eq!(status, 500),
            _ => panic!("expected API error"),
        }
    }

    #[test]
    fn cursor_round_trips_with_skip() {
        let url = "https://graph.microsoft.com/v1.0/sites?$skiptoken=ABC";
        let cursor = Cursor {
            scope: sites_scope(None),
            next: Some(url.to_string()),
            skip: 42,
        };
        let encoded = encode_cursor(&cursor);
        let decoded = decode_cursor(
            "https://graph.microsoft.com/v1.0",
            &encoded,
            &sites_scope(None),
        )
        .unwrap();
        assert_eq!(decoded.next.as_deref(), Some(url));
        assert_eq!(decoded.skip, 42);
    }

    #[test]
    fn cursor_round_trips_exhausted() {
        let cursor = Cursor {
            scope: sites_scope(None),
            next: None,
            skip: 0,
        };
        let encoded = encode_cursor(&cursor);
        let decoded = decode_cursor(
            "https://graph.microsoft.com/v1.0",
            &encoded,
            &sites_scope(None),
        )
        .unwrap();
        assert!(decoded.next.is_none());
        assert_eq!(decoded.skip, 0);
    }

    #[test]
    fn decode_cursor_rejects_token_pointing_at_wrong_host() {
        let cursor = Cursor {
            scope: sites_scope(None),
            next: Some("https://attacker.example/v1.0/sites?$skiptoken=evil".to_string()),
            skip: 0,
        };
        let token = encode_cursor(&cursor);
        let err = decode_cursor(
            "https://graph.microsoft.com/v1.0",
            &token,
            &sites_scope(None),
        )
        .unwrap_err();
        assert!(matches!(err, CliError::Input(_)));
        assert!(err.to_string().contains("host"));
    }

    #[test]
    fn decode_cursor_rejects_invalid_base64() {
        let err = decode_cursor(
            "https://graph.microsoft.com/v1.0",
            "!!!",
            &sites_scope(None),
        )
        .unwrap_err();
        assert!(matches!(err, CliError::Input(_)));
    }

    #[test]
    fn decode_cursor_rejects_non_json_content() {
        use base64::Engine as _;
        // Simulate an old-format token: base64-encoded plain URL (not JSON).
        let old_token = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(b"https://graph.microsoft.com/v1.0/sites?$skiptoken=old");
        let err = decode_cursor(
            "https://graph.microsoft.com/v1.0",
            &old_token,
            &sites_scope(None),
        )
        .unwrap_err();
        assert!(matches!(err, CliError::Input(_)));
    }
}
