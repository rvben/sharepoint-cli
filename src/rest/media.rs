//! SharePoint sharing links and Teams recording transcript content.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use std::time::Duration;

use reqwest::{
    Response, StatusCode,
    header::{HeaderMap, LOCATION},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncWrite;
use tokio::sync::OnceCell;
use url::Url;

use super::{ACCEPT_NOMETADATA, Credentials, RestClient, forbidden, map_status};
use crate::cli::{Runtime, TranscriptFormat};
use crate::config::BackendKind;
use crate::error::{CliError, Result};
use crate::graph::drives::{DriveItem, item_json, known_full_path};

const NO_APP_TOKEN: &str =
    " No app token could be obtained from the site, which some tenants require for this request.";
const DOWNLOAD_BLOCKED: &str = " The file may be view-only, which blocks downloading it.";

pub(crate) struct MediaRequest {
    client: RestClient,
    url: String,
    /// The web that holds the item; it issues the app token.
    web: String,
    /// The app token, requested once SharePoint refuses the cookie session.
    /// `None` inside the cell records that none could be obtained.
    token: OnceCell<Option<String>>,
}

impl MediaRequest {
    pub(crate) fn for_sharing(rt: &Runtime, reference: &Url) -> Result<Self> {
        let path = format!(
            "/_api/v2.0/shares/u!{}/driveItem",
            URL_SAFE_NO_PAD.encode(reference.as_str())
        );
        // A `/:type:/g/` link names its site right after the prefix, unless
        // the item lives in the root site.
        let segments: Vec<_> = reference.path().split('/').skip(3).collect();
        let web = match segments.as_slice() {
            [managed, name, _, ..] if crate::reference::is_managed_path(managed) => {
                format!("/{managed}/{name}")
            }
            _ => String::new(),
        };
        Self::new(rt, reference, &path, &web)
    }

    pub(crate) fn for_transcript(rt: &Runtime, reference: &Url) -> Result<Self> {
        let path = reference.path();
        // ASCII lowercasing keeps byte offsets, so the index fits `path`.
        let web = path
            .to_ascii_lowercase()
            .rfind("/_api/")
            .map_or("", |end| &path[..end]);
        Self::new(rt, reference, path, web)
    }

    fn new(rt: &Runtime, reference: &Url, path: &str, web: &str) -> Result<Self> {
        if rt.cfg.backend != BackendKind::Rest {
            return Err(CliError::Input(
                "sharing links and Teams transcript URLs require a SharePoint REST profile".into(),
            ));
        }
        let host = rt.cfg.rest.require_host()?;
        if !reference
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case(host))
        {
            return Err(CliError::Input(format!(
                "link must be on the configured SharePoint host '{host}'"
            )));
        }
        let client = RestClient::from_config(&rt.cfg, &rt.session_path)?;
        let url = client.root_api(path);
        let web = client.root_api(web);
        Ok(Self {
            client,
            url,
            web,
            token: OnceCell::new(),
        })
    }

    /// GET with the session cookies. When SharePoint answers 403, ask the web
    /// for an app token and repeat the request with it; every later request
    /// sends the token from the start. Without a token the 403 stands.
    async fn get(&self, url: &str, accept: &str) -> Result<Response> {
        if let Some(Some(token)) = self.token.get() {
            return self
                .client
                .request(url, accept, Credentials::App(token))
                .await;
        }
        let response = self
            .client
            .request(url, accept, Credentials::Session)
            .await?;
        if response.status() != StatusCode::FORBIDDEN {
            return Ok(response);
        }
        let token = self
            .token
            .get_or_init(|| async { self.client.app_token(&self.web).await.ok() })
            .await;
        match token {
            Some(token) => {
                self.client
                    .request(url, accept, Credentials::App(token))
                    .await
            }
            None => Ok(response),
        }
    }

    /// What to add to a 403 on a request sent through `get`.
    fn denial_note(&self) -> &'static str {
        match self.token.get() {
            Some(None) => NO_APP_TOKEN,
            _ => "",
        }
    }

    pub(crate) async fn shared_item(&self) -> Result<SharedItem> {
        let response = self.get(&self.url, ACCEPT_NOMETADATA).await?;
        let response = success(response, self.denial_note()).await?;
        response.json().await.map_err(|_| {
            CliError::Protocol("SharePoint did not return valid sharing-link item metadata".into())
        })
    }

    pub(crate) async fn shared_download(
        &self,
        writer: &mut (impl AsyncWrite + Unpin),
    ) -> Result<u64> {
        let url = format!("{}/content", self.url);
        let mut response = self.get(&url, "application/octet-stream").await?;
        let mut note = self.denial_note();
        if response.status() == StatusCode::FOUND {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok());
            if let Some(target) = location.and_then(|v| response.url().join(v).ok())
                && target.origin() == self.client.endpoint.origin()
                && target.username().is_empty()
                && target.password().is_none()
                && target
                    .path()
                    .to_ascii_lowercase()
                    .ends_with("/_layouts/15/download.aspx")
            {
                // The content endpoint can issue a preauthenticated storage URL.
                // Send no session cookies and allow only this one download hop.
                response = self
                    .client
                    .request(
                        target.as_str(),
                        "application/octet-stream",
                        Credentials::None,
                    )
                    .await?;
                note = DOWNLOAD_BLOCKED;
            }
        }
        super::download::stream(success(response, note).await?, writer, false).await
    }

    pub(crate) async fn transcript(
        &self,
        format: TranscriptFormat,
        writer: &mut (impl AsyncWrite + Unpin),
    ) -> Result<u64> {
        // SharePoint serves the JSON form only when both the query and the
        // Accept header ask for it.
        let (url, accept) = match format {
            TranscriptFormat::Vtt => (self.url.clone(), "text/vtt"),
            TranscriptFormat::Json => (format!("{}?format=json", self.url), "application/json"),
        };
        let mut response = self.get(&url, accept).await?;
        if response.status() == StatusCode::FOUND {
            let location = response
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok());
            let stream = response
                .url()
                .path()
                .strip_suffix("/content")
                .map(|track| format!("{track}/streamContent"));
            if let Some(target) = location.and_then(|v| response.url().join(v).ok())
                && target.origin() == self.client.endpoint.origin()
                && target.username().is_empty()
                && target.password().is_none()
                && Some(target.path()) == stream.as_deref()
                && target.query_pairs().any(|(key, _)| key == "tempauth")
            {
                // The content endpoint can answer with a preauthenticated URL
                // for the same transcript's stream. Send no credentials and
                // allow only this one hop.
                response = self
                    .client
                    .request(target.as_str(), accept, Credentials::None)
                    .await?;
            }
        }
        let response = success(response, self.denial_note()).await?;
        match format {
            TranscriptFormat::Vtt => super::download::stream(response, writer, true).await,
            TranscriptFormat::Json => super::download::json_document(response, writer).await,
        }
    }
}

/// Pass a complete 200 through; turn anything else into an error. `note`
/// follows the detail of a 403.
async fn success(mut response: Response, note: &str) -> Result<Response> {
    let status = response.status();
    if status == StatusCode::OK {
        Ok(response)
    } else if status.is_success() {
        Err(CliError::Protocol(format!(
            "expected SharePoint HTTP 200 for a complete response, received {status}"
        )))
    } else if status.is_redirection() {
        Err(CliError::Auth(format!(
            "SharePoint redirected the link request (HTTP {}); check the REST sign-in and link access",
            status.as_u16()
        )))
    } else if status == StatusCode::FORBIDDEN {
        let request_id = correlation_id(response.headers()).map(str::to_owned);
        let code = tokio::time::timeout(Duration::from_secs(2), denial_code(&mut response))
            .await
            .ok()
            .flatten();
        let mut detail = match code {
            Some(code) => format!("service code {code}"),
            None => "Access denied".into(),
        };
        if let Some(request_id) = request_id {
            detail.push_str(", request ID ");
            detail.push_str(&request_id);
        }
        Err(forbidden(&detail, note))
    } else {
        Err(map_status(status, ""))
    }
}

fn correlation_id(headers: &HeaderMap) -> Option<&str> {
    ["sprequestguid", "request-id"]
        .into_iter()
        .find_map(|name| {
            let values = headers.get_all(name);
            let mut values = values.iter();
            let id = values.next()?.to_str().ok()?;
            let valid = id.len() == 36
                && id.bytes().enumerate().all(|(i, byte)| match i {
                    8 | 13 | 18 | 23 => byte == b'-',
                    _ => byte.is_ascii_hexdigit(),
                });
            (valid && values.next().is_none()).then_some(id)
        })
}

async fn denial_code(response: &mut Response) -> Option<&'static str> {
    const MAX_ERROR_BYTES: usize = 16 * 1024;
    if response
        .content_length()
        .is_some_and(|len| len > MAX_ERROR_BYTES as u64)
    {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_ERROR_BYTES - body.len() {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    let body: Value = serde_json::from_slice(&body).ok()?;
    let error = body.get("error").or_else(|| body.get("odata.error"))?;
    // Error messages can echo credentials or opaque links. Emit only known codes.
    match error.get("code")?.as_str()? {
        "accessDenied" => Some("accessDenied"),
        "notAllowed" => Some("notAllowed"),
        _ => None,
    }
}

#[derive(Deserialize)]
pub(crate) struct SharedItem {
    #[serde(flatten)]
    pub(crate) item: DriveItem,
    #[serde(rename = "sharepointIds", default)]
    sharepoint_ids: Option<SharePointIds>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SharePointIds {
    web_id: Option<String>,
    site_url: Option<String>,
}

impl SharedItem {
    pub(crate) fn stat(mut self, reference: &Url) -> Value {
        self.item.web_url = public_url(self.item.web_url.as_deref(), reference);
        let drive_id = self
            .item
            .parent_reference
            .as_ref()
            .and_then(|p| p.drive_id.as_deref());
        let path = drive_id.and_then(|id| known_full_path(&self.item, id));
        let ids = self.sharepoint_ids.as_ref();
        let site_url = public_url(ids.and_then(|ids| ids.site_url.as_deref()), reference);
        let web_id = ids.and_then(|ids| ids.web_id.as_deref());
        item_json(
            &self.item,
            path,
            json!({ "id": web_id, "name": null, "url": site_url }),
            json!({ "id": drive_id, "name": null }),
            false,
        )
    }
}

fn public_url(raw: Option<&str>, reference: &Url) -> Option<String> {
    let mut url = Url::parse(raw?).ok()?;
    let path = crate::reference::percent_decode(url.path());
    if url.origin() != reference.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || path.starts_with("/:")
        || path.split('/').any(|part| {
            ["_layouts", "_api", "_vti_bin"]
                .iter()
                .any(|name| part.eq_ignore_ascii_case(name))
        })
    {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    Some(url.into())
}
