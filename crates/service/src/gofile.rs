//! Anonymous large-attachment hosting via Gofile (`upload.gofile.io`).
//!
//! Used as the zero-config fallback when the sending account has no native
//! cloud drive (IMAP, iCloud, JMAP) and the user sends a large file as a link.
//! Gofile creates a temporary guest folder on the fly and returns a public
//! download page URL retained for 10 days of inactivity.

use bytes::Bytes;
use futures_util::stream::{self, BoxStream, StreamExt};
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE, USER_AGENT};
use serde::Deserialize;
use std::time::Duration;
use tokio_util::io::ReaderStream;

use crate::cloud_storage::UploadPayload;

const GOFILE_UPLOAD_URL: &str = "https://upload.gofile.io/uploadfile";
const STREAM_BUFFER_CAPACITY: usize = 256 * 1024;
const MIN_UPLOAD_TIMEOUT_SECS: u64 = 300;
const MAX_UPLOAD_TIMEOUT_SECS: u64 = 6 * 3600;
/// Minimum assumed upload throughput (50 KiB/s) when sizing the total timeout.
const MIN_EXPECTED_BYTES_PER_SEC: u64 = 50 * 1024;

#[derive(Debug, Deserialize)]
struct GofileResponse {
    status: String,
    data: Option<GofileData>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GofileData {
    download_page: Option<String>,
}

/// Compute a total upload timeout scaled to payload size so multi-gigabyte
/// uploads on slow uplinks do not time out prematurely.
fn adaptive_upload_timeout(payload_bytes: u64) -> Duration {
    let secs = payload_bytes
        .div_ceil(MIN_EXPECTED_BYTES_PER_SEC)
        .clamp(MIN_UPLOAD_TIMEOUT_SECS, MAX_UPLOAD_TIMEOUT_SECS);
    Duration::from_secs(secs)
}

/// Upload one attachment to Gofile and return its public download page URL.
///
/// Disk-backed payloads are streamed directly from `tokio::fs::File` in
/// 256 KiB chunks with an exact `Content-Length`, keeping RAM usage flat even
/// for multi-gigabyte files.
pub(crate) async fn upload_attachment(
    filename: &str,
    mime_type: &str,
    payload: UploadPayload,
) -> Result<String, String> {
    let boundary = format!("----CourlyBoundary{}", uuid::Uuid::new_v4().simple());
    let (body_stream, content_length, payload_len) =
        build_multipart_stream(&boundary, filename, mime_type, payload).await?;

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(adaptive_upload_timeout(payload_len))
        .build()
        .map_err(|e| format!("gofile http client: {e}"))?;

    let resp = client
        .post(GOFILE_UPLOAD_URL)
        .header(
            CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header(CONTENT_LENGTH, content_length)
        .header(USER_AGENT, format!("Courly/{}", env!("CARGO_PKG_VERSION")))
        .body(reqwest::Body::wrap_stream(body_stream))
        .send()
        .await
        .map_err(|e| format!("gofile upload failed: {e}"))?;

    let status = resp.status();
    let raw_text = resp
        .text()
        .await
        .map_err(|e| format!("gofile response read failed: {e}"))?;

    if !status.is_success() {
        return Err(format!("gofile returned HTTP {status}: {raw_text}"));
    }

    parse_download_page(&raw_text)
}

fn sanitize_header_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '"' | '\\' | '\r' | '\n' => '_',
            other => other,
        })
        .collect()
}

fn multipart_envelope(boundary: &str, filename: &str, mime_type: &str) -> (Bytes, Bytes) {
    let safe_name = sanitize_header_filename(filename);
    let safe_mime =
        if mime_type.trim().is_empty() || mime_type.contains('\r') || mime_type.contains('\n') {
            "application/octet-stream"
        } else {
            mime_type.trim()
        };

    let header = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"{safe_name}\"\r\n\
         Content-Type: {safe_mime}\r\n\r\n"
    );
    let footer = format!("\r\n--{boundary}--\r\n");
    (Bytes::from(header), Bytes::from(footer))
}

async fn build_multipart_stream(
    boundary: &str,
    filename: &str,
    mime_type: &str,
    payload: UploadPayload,
) -> Result<(BoxStream<'static, std::io::Result<Bytes>>, u64, u64), String> {
    let (header, footer) = multipart_envelope(boundary, filename, mime_type);
    let framing_len = (header.len() + footer.len()) as u64;

    match payload {
        UploadPayload::Memory(data) => {
            let payload_len = data.len() as u64;
            let total_len = framing_len
                .checked_add(payload_len)
                .ok_or_else(|| "multipart body length overflow".to_string())?;
            let s = stream::iter([Ok(header), Ok(data), Ok(footer)]).boxed();
            Ok((s, total_len, payload_len))
        }
        UploadPayload::File { path, .. } => {
            let file = tokio::fs::File::open(&path)
                .await
                .map_err(|e| format!("open gofile payload {}: {e}", path.display()))?;
            let meta = file
                .metadata()
                .await
                .map_err(|e| format!("stat gofile payload {}: {e}", path.display()))?;
            let payload_len = meta.len();
            let total_len = framing_len
                .checked_add(payload_len)
                .ok_or_else(|| "multipart body length overflow".to_string())?;
            let reader = ReaderStream::with_capacity(file, STREAM_BUFFER_CAPACITY);
            let s = stream::once(async move { Ok(header) })
                .chain(reader)
                .chain(stream::once(async move { Ok(footer) }))
                .boxed();
            Ok((s, total_len, payload_len))
        }
    }
}

fn parse_download_page(raw_json: &str) -> Result<String, String> {
    let parsed: GofileResponse =
        serde_json::from_str(raw_json).map_err(|e| format!("invalid gofile response: {e}"))?;
    if parsed.status != "ok" {
        return Err(format!("gofile upload rejected: {}", parsed.status));
    }
    let url = parsed
        .data
        .and_then(|d| d.download_page)
        .filter(|u| u.starts_with("https://"))
        .ok_or_else(|| "gofile response missing https downloadPage".to_string())?;
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_gofile_upload_response() {
        let json = r#"{
            "status": "ok",
            "data": {
                "downloadPage": "https://gofile.io/d/abc123",
                "fileId": "111",
                "fileName": "video.mp4"
            }
        }"#;
        assert_eq!(
            parse_download_page(json).expect("valid gofile response"),
            "https://gofile.io/d/abc123"
        );
    }

    #[test]
    fn rejects_error_or_non_https_gofile_response() {
        assert!(parse_download_page(r#"{"status":"error-rateLimit"}"#).is_err());
        assert!(
            parse_download_page(r#"{"status":"ok","data":{"downloadPage":"http://evil.test/x"}}"#)
                .is_err()
        );
    }

    #[tokio::test]
    async fn multipart_stream_sanitizes_filename_and_streams_file_bytes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file_path = dir.path().join("payload.bin");
        let payload_bytes = b"STREAMED-DATA-PAYLOAD";
        tokio::fs::write(&file_path, payload_bytes)
            .await
            .expect("write payload");

        let (mut stream, total_len, data_len) = build_multipart_stream(
            "B123",
            "my \"video\"\r\n.mp4",
            "video/mp4",
            UploadPayload::File {
                path: file_path,
                size: payload_bytes.len() as u64,
            },
        )
        .await
        .expect("build stream");

        let mut collected = Vec::new();
        while let Some(chunk) = stream.next().await {
            collected.extend_from_slice(&chunk.expect("stream chunk"));
        }

        assert_eq!(data_len, payload_bytes.len() as u64);
        assert_eq!(collected.len() as u64, total_len);
        let text = String::from_utf8(collected).expect("utf-8 multipart body");
        assert!(text.starts_with("--B123\r\n"));
        assert!(text.contains("filename=\"my _video___.mp4\""));
        assert!(
            text.contains("Content-Type: video/mp4\r\n\r\nSTREAMED-DATA-PAYLOAD\r\n--B123--\r\n")
        );
    }

    #[test]
    fn adaptive_timeout_scales_within_bounds() {
        assert_eq!(adaptive_upload_timeout(1024), Duration::from_secs(300));
        assert!(adaptive_upload_timeout(2 * 1024 * 1024 * 1024) > Duration::from_secs(3600));
        assert!(adaptive_upload_timeout(u64::MAX) <= Duration::from_secs(MAX_UPLOAD_TIMEOUT_SECS));
    }
}
