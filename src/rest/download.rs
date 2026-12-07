//! File content download over SharePoint REST.

use reqwest::Response;
use tokio::io::{AsyncWrite, AsyncWriteExt as _};

use super::drives::server_relative;
use super::{RestClient, odata_path_literal};
use crate::error::{CliError, Result};
use crate::graph::drives::Drive;
use crate::graph::sites::Site;

pub(crate) async fn download_to_writer<W: AsyncWrite + Unpin>(
    client: &RestClient,
    site: &Site,
    drive: &Drive,
    path: &str,
    writer: &mut W,
) -> Result<u64> {
    if path.trim_matches('/').is_empty() {
        return Err(CliError::Input("cannot download the drive root".into()));
    }
    let url = client.site_api(
        &site.web_url,
        &format!(
            "/_api/web/GetFileByServerRelativePath(decodedurl='{}')/$value",
            odata_path_literal(&server_relative(drive, path)?)
        ),
    )?;
    stream(client.get(&url).await?, writer, false).await
}

pub(super) async fn stream(
    mut response: Response,
    writer: &mut (impl AsyncWrite + Unpin),
    verify_vtt: bool,
) -> Result<u64> {
    let mut total = 0u64;
    // Hold back enough bytes for a UTF-8 BOM, WEBVTT and its separator.
    // The signature can span chunks, and a short empty transcript is valid.
    let mut prefix = Vec::new();
    let mut checked = !verify_vtt;
    while let Some(mut bytes) = response
        .chunk()
        .await
        .map_err(|e| CliError::Http(format!("download stream: {}", e.without_url())))?
    {
        if !checked {
            let count = (10 - prefix.len()).min(bytes.len());
            prefix.extend_from_slice(&bytes.split_to(count));
            if prefix.len() < 10 {
                continue;
            }
            verify_webvtt(&prefix)?;
            writer.write_all(&prefix).await?;
            total += prefix.len() as u64;
            checked = true;
        }
        writer
            .write_all(&bytes)
            .await
            .map_err(|e| CliError::Other(format!("write download: {e}")))?;
        total += bytes.len() as u64;
    }
    if !checked {
        verify_webvtt(&prefix)?;
        writer.write_all(&prefix).await?;
        total += prefix.len() as u64;
    }
    writer
        .flush()
        .await
        .map_err(|e| CliError::Other(format!("flush download: {e}")))?;
    Ok(total)
}

fn verify_webvtt(prefix: &[u8]) -> Result<()> {
    let header = prefix.strip_prefix(b"\xef\xbb\xbf").unwrap_or(prefix);
    if matches!(
        header,
        [
            b'W',
            b'E',
            b'B',
            b'V',
            b'T',
            b'T',
            b'\r' | b'\n' | b' ' | b'\t',
            ..
        ]
    ) {
        Ok(())
    } else {
        Err(CliError::Protocol(
            "SharePoint did not return WebVTT transcript content".into(),
        ))
    }
}

/// Write a body that is one JSON object, unchanged. The whole body is checked
/// first, so nothing reaches the writer when it is anything else.
pub(super) async fn json_document(
    response: Response,
    writer: &mut (impl AsyncWrite + Unpin),
) -> Result<u64> {
    let body = response
        .bytes()
        .await
        .map_err(|e| CliError::Http(format!("download stream: {}", e.without_url())))?;
    let text = body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&body);
    let object = text.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'{')
        && serde_json::from_slice::<serde::de::IgnoredAny>(text).is_ok();
    if !object {
        return Err(CliError::Protocol(
            "SharePoint did not return a JSON transcript document".into(),
        ));
    }
    writer
        .write_all(&body)
        .await
        .map_err(|e| CliError::Other(format!("write download: {e}")))?;
    writer
        .flush()
        .await
        .map_err(|e| CliError::Other(format!("flush download: {e}")))?;
    Ok(body.len() as u64)
}
