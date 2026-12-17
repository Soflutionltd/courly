use super::{
    Design, Draft,
    document::{LIMIT, invalid},
    tr,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::path::Path;
#[derive(Clone, Debug)]
pub enum Import {
    Asset(&'static str, String),
    Design(Design, String, bool),
}
#[derive(Clone, Copy, Debug)]
pub enum Format {
    Html,
    Text,
    Courly,
    Team,
}
impl Format {
    fn suffix(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Text => "txt",
            Self::Courly => "courlysig",
            Self::Team => "courlyteam",
        }
    }
    pub(super) fn serialize(self, doc: &Design) -> Result<String, String> {
        doc.validate()?;
        if matches!(self, Self::Html | Self::Text) {
            doc.check_ready()?;
        }
        match self {
            Self::Html => Ok(format!(
                "<!doctype html><html><head><meta charset=\"utf-8\"></head><body>{}</body></html>",
                doc.render(false, false)?
            )),
            Self::Text => Ok(doc.plain()),
            Self::Courly => serde_json::to_string(doc).map_err(|_| invalid()),
            Self::Team => serde_json::to_string(&doc.team()?).map_err(|_| invalid()),
        }
    }
}
fn photo(path: &Path, key: &'static str) -> Result<String, String> {
    let (w, h) = image::image_dimensions(path).map_err(|_| invalid())?;
    if u64::from(w) * u64::from(h) > 32_000_000 || w == 0 || h == 0 {
        return Err(invalid());
    }
    let mut img = image::open(path).map_err(|_| invalid())?;
    if key == "photo" {
        let edge = w.min(h);
        img = img.crop_imm((w - edge) / 2, (h - edge) / 2, edge, edge);
    }
    let bound = if key == "banner" { 1440 } else { 512 };
    if img.width() > bound || img.height() > bound {
        img = img.thumbnail(bound, bound);
    }
    if img.color().has_alpha() {
        return super::document::png(&img);
    }
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 86)
        .encode_image(&img)
        .map_err(|_| invalid())?;
    Ok(format!("data:image/jpeg;base64,{}", STANDARD.encode(bytes)))
}
pub async fn read(key: Option<&'static str>) -> Result<Option<Import>, String> {
    let picker = rfd::AsyncFileDialog::new();
    let picker = if key.is_some() {
        picker.add_filter("Images", &["png", "jpeg", "jpg", "gif", "webp"])
    } else {
        picker.add_filter(
            "Signatures",
            &["courlysig", "courlyteam", "html", "htm", "txt"],
        )
    };
    let Some(file) = picker.pick_file().await else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        let path = file.path();
        let meta = std::fs::metadata(path).map_err(|_| invalid())?;
        if !meta.is_file()
            || meta.len()
                > if key.is_some() {
                    24_000_000
                } else {
                    LIMIT as u64
                }
        {
            return Err(invalid());
        }
        if let Some(key) = key {
            let src = photo(path, key)?;
            if src.len() > LIMIT {
                return Err(invalid());
            }
            return Ok(Some(Import::Asset(key, src)));
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(invalid)?
            .to_owned();
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .ok_or_else(invalid)?
            .to_ascii_lowercase();
        let mut doc = Design::default();
        match ext.as_str() {
            "html" | "htm" => {
                let html = crate::signature_html::import_signature_file(path).map_err(|_| {
                    tr(
                        "Cannot read the HTML signature.",
                        "Lecture de la signature HTML impossible.",
                    )
                    .to_owned()
                })?;
                let cleaned = if rtsk::provider::html_sanitizer::supported_template(&html) {
                    html
                } else {
                    rtsk::provider::html_sanitizer::clean_template_fragment(&html)
                };
                if cleaned.trim().is_empty() {
                    return Err(invalid());
                }
                doc.put("source", cleaned);
            }
            "txt" => doc.put(
                "note",
                std::fs::read_to_string(path).map_err(|_| invalid())?,
            ),
            "courlysig" | "courlyteam" => {
                doc = serde_json::from_slice(&std::fs::read(path).map_err(|_| invalid())?)
                    .map_err(|_| invalid())?;
                if ext == "courlyteam" {
                    doc = doc.team()?;
                }
            }
            _ => return Err(invalid()),
        }
        doc.validate()?;
        Ok(Some(Import::Design(doc, name, ext == "courlyteam")))
    })
    .await
    .map_err(|_| invalid())?
}
pub async fn write(draft: Draft, format: Format) -> Result<bool, String> {
    let suffix = format.suffix();
    let body = format.serialize(&draft.design)?;
    if body.len() > LIMIT {
        return Err(invalid());
    }
    let name = draft.name.replace(['/', '\\', ':'], "_");
    let Some(file) = rfd::AsyncFileDialog::new()
        .add_filter("Signatures", &[suffix])
        .set_file_name(format!("{name}.{suffix}"))
        .save_file()
        .await
    else {
        return Ok(false);
    };
    file.write(body.as_bytes())
        .await
        .map_err(|_| tr("Unable to export", "Échec de l'export").to_owned())?;
    Ok(true)
}
