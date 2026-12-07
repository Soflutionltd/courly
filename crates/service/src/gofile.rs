//! Anonymous large-attachment hosting via Gofile (`upload.gofile.io`).
//!
//! Used as the zero-config fallback when the sending account has no native
//! cloud drive (IMAP, iCloud, JMAP) and the user sends a large file as a link.
//! Gofile creates a temporary guest folder on the fly and returns a public
//! download page URL retained for 10 days of inactivity.

use bytes::Bytes;
use serde::Deserialize;

const GOFILE_UPLOAD_URL: &str = "https://upload.gofile.io/uploadfile";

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

/// Upload one attachment to Gofile and return its public download page URL.
pub(crate) async fn upload_attachment(
    filename: &str,
    mime_type: &str,
    data: Bytes,
) -> Result<String, String> {
    let boundary = format!("----CourlyBoundary{}", uuid::Uuid::new_v4().simple());
    let body = build_multipart_body(&boundary, filename, mime_type, &data);

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| format!("gofile http client: {e}"))?;

    let resp = client
        .post(GOFILE_UPLOAD_URL)
        .header(
            reqwest::header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header(
            reqwest::header::USER_AGENT,
            format!("Courly/{}", env!("CARGO_PKG_VERSION")),
        )
        .body(body)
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

fn build_multipart_body(boundary: &str, filename: &str, mime_type: &str, data: &[u8]) -> Vec<u8> {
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

    let mut body = Vec::with_capacity(header.len() + data.len() + footer.len());
    body.extend_from_slice(header.as_bytes());
    body.extend_from_slice(data);
    body.extend_from_slice(footer.as_bytes());
    body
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

    #[test]
    fn multipart_body_sanitizes_filename_and_preserves_bytes() {
        let body = build_multipart_body("B123", "my \"video\"\r\n.mp4", "video/mp4", b"DATA");
        let text = String::from_utf8(body).expect("utf-8 multipart body");
        assert!(text.starts_with("--B123\r\n"));
        assert!(text.contains("filename=\"my _video___.mp4\""));
        assert!(text.contains("Content-Type: video/mp4\r\n\r\nDATA\r\n--B123--\r\n"));
    }
}
