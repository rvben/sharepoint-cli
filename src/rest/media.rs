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
use url::Url;

use super::{ACCEPT_NOMETADATA, RestClient, map_status, permission_denied};
use crate::cli::Runtime;
use crate::config::BackendKind;
use crate::error::{CliError, Result};
use crate::graph::drives::{DriveItem, item_json, known_full_path};

pub(crate) struct MediaRequest {
    client: RestClient,
    url: String,
}

impl MediaRequest {
    pub(crate) fn for_sharing(rt: &Runtime, reference: &Url) -> Result<Self> {
        let path = format!(
            "/_api/v2.0/shares/u!{}/driveItem",
            URL_SAFE_NO_PAD.encode(reference.as_str())
        );
        Self::new(rt, reference, &path)
    }

    pub(crate) fn for_transcript(rt: &Runtime, reference: &Url) -> Result<Self> {
        Self::new(rt, reference, reference.path())
    }

    fn new(rt: &Runtime, reference: &Url, path: &str) -> Result<Self> {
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
        Ok(Self { client, url })
    }

    pub(crate) async fn shared_item(&self) -> Result<SharedItem> {
        let response = success(
            self.client
                .request(&self.url, ACCEPT_NOMETADATA, true)
                .await?,
        )
        .await?;
        response.json().await.map_err(|_| {
            CliError::Protocol("SharePoint did not return valid sharing-link item metadata".into())
        })
    }

    pub(crate) async fn shared_download(
        &self,
        writer: &mut (impl AsyncWrite + Unpin),
    ) -> Result<u64> {
        let url = format!("{}/content", self.url);
        let mut response = self
            .client
            .request(&url, "application/octet-stream", true)
            .await?;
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
                    .request(target.as_str(), "application/octet-stream", false)
                    .await?;
            }
        }
        super::download::stream(success(response).await?, writer, false).await
    }

    pub(crate) async fn transcript(&self, writer: &mut (impl AsyncWrite + Unpin)) -> Result<u64> {
        let response = success(self.client.request(&self.url, "text/vtt", true).await?).await?;
        super::download::stream(response, writer, true).await
    }
}

async fn success(mut response: Response) -> Result<Response> {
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
        Err(permission_denied(&detail))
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
