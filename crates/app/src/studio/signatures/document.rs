use super::tr;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rtsk::provider::html_sanitizer::supported_template;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Cursor, sync::Arc};

pub const TARGETS: [&str; 17] = [
    "name", "title", "phone", "email", "site", "company", "button", "photo", "banner", "hand",
    "logo", "note", "legal", "qr", "social", "eco", "address",
];
pub const LAYOUTS: [&str; 6] = [
    "professional",
    "compact",
    "personal",
    "stacked",
    "editorial",
    "minimal",
];
pub const FONTS: [&str; 7] = [
    "Arial",
    "Georgia",
    "Verdana",
    "Tahoma",
    "Trebuchet MS",
    "Times New Roman",
    "Courier New",
];
pub const MEDIA: [&str; 4] = ["photo", "logo", "banner", "hand"];
pub const FIELD_LIMIT: usize = 4096;
pub const LIMIT: usize = 2 * 1024 * 1024;
pub fn invalid() -> String {
    tr(
        "Check the fields, links and image sizes.",
        "Vérifiez les champs, les liens et la taille des images.",
    )
    .into()
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Design {
    pub version: u8,
    pub layout: String,
    pub fields: BTreeMap<String, Arc<str>>,
    pub order: Vec<String>,
    pub extra: Vec<(String, String)>,
    pub sizes: BTreeMap<String, u16>,
}
impl Default for Design {
    fn default() -> Self {
        Self {
            version: 1,
            layout: "professional".into(),
            fields: [
                ("ink", "#103F43"),
                ("accent", "#166A69"),
                ("background", "#FFFFFF"),
                ("font", "Arial"),
                ("title_font", "Georgia"),
                ("align", "left"),
                ("social_mode", "brand"),
                ("shape", "circle"),
                ("banner_url", ""),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect(),
            order: ["identity", "banner", "button", "note", "legal"]
                .map(String::from)
                .to_vec(),
            sizes: [
                ("size", 14),
                ("name_size", 28),
                ("gap", 14),
                ("radius", 50),
                ("width", 580),
                ("photo_size", 104),
                ("logo_size", 86),
                ("hand_size", 125),
                ("banner_size", 100),
                ("round", 20),
                ("qr_size", 80),
                ("border", 0),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v))
            .collect(),
            extra: vec![],
        }
    }
}
pub fn bounds(key: &str) -> (u16, u16) {
    match key {
        "size" => (10, 24),
        "name_size" => (12, 48),
        "gap" => (0, 36),
        "radius" => (0, 50),
        "width" => (260, 740),
        "photo_size" | "logo_size" | "hand_size" => (32, 220),
        "banner_size" => (15, 100),
        "round" => (0, 32),
        "qr_size" => (64, 180),
        "border" => (0, 6),
        "social_size" => (14, 40),
        "note_size" => (10, 28),
        _ => (0, 0),
    }
}
pub fn escape(raw: &str) -> String {
    html_escape::encode_double_quoted_attribute(raw)
        .into_owned()
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
pub fn png(image: &image::DynamicImage) -> Result<String, String> {
    let mut buffer = Cursor::new(Vec::new());
    image
        .write_to(&mut buffer, image::ImageFormat::Png)
        .map_err(|_| invalid())?;
    Ok(format!(
        "data:image/png;base64,{}",
        STANDARD.encode(buffer.into_inner())
    ))
}
fn qr(raw: &str) -> Result<String, String> {
    use qrcodegen::{QrCode, QrCodeEcc};
    let code = QrCode::encode_text(raw, QrCodeEcc::Medium).map_err(|_| invalid())?;
    let size = (code.size().cast_unsigned() + 8) * 4;
    png(&image::DynamicImage::ImageLuma8(image::GrayImage::from_fn(
        size,
        size,
        |col, row| {
            image::Luma([
                if code.get_module((col / 4).cast_signed() - 4, (row / 4).cast_signed() - 4) {
                    0
                } else {
                    255
                },
            ])
        },
    )))
}
pub fn asset_bytes(url: &str) -> Option<Vec<u8>> {
    let (prefix, body) = url.split_once(',')?;
    if !matches!(
        prefix,
        "data:image/png;base64" | "data:image/jpeg;base64" | "data:image/gif;base64"
    ) {
        return None;
    }
    STANDARD.decode(body).ok()
}
pub fn valid_color(raw: &str) -> bool {
    raw.len() == 7 && raw.starts_with('#') && raw[1..].bytes().all(|b| b.is_ascii_hexdigit())
}
pub fn web(raw: &str) -> bool {
    raw.starts_with("https://")
        && url::Url::parse(raw).is_ok_and(|url| {
            url.has_host() && url.username().is_empty() && url.password().is_none()
        })
        && !raw.chars().any(|c| c.is_control() || c.is_whitespace())
}
impl Design {
    pub fn get(&self, key: &str) -> &str {
        self.fields.get(key).map_or("", |v| v.as_ref())
    }
    pub fn put(&mut self, key: &str, value: impl Into<Arc<str>>) {
        self.fields.insert(key.to_string(), value.into());
    }
    pub fn size(&self, key: &str) -> u16 {
        self.sizes.get(key).copied().unwrap_or_default()
    }
    pub fn note_size(&self) -> u16 {
        self.sizes
            .get("note_size")
            .copied()
            .unwrap_or_else(|| self.size("size"))
            .clamp(10, 28)
    }
    pub fn preset(&mut self, layout: &str) {
        self.fields.remove("collection");
        self.layout = layout.into();
        let (font, ink, accent, gap, title) = match layout {
            "compact" => ("Arial", "#24364D", "#136CE6", 7, 18),
            "personal" => ("Georgia", "#3A2747", "#906794", 12, 25),
            "editorial" => ("Times New Roman", "#2A2623", "#94542F", 20, 34),
            "stacked" => ("Verdana", "#123F4F", "#167886", 10, 21),
            "minimal" => ("Arial", "#212936", "#425370", 5, 16),
            _ => ("Georgia", "#103F43", "#166A69", 14, 28),
        };
        self.put("title_font", font);
        self.put("ink", ink);
        self.put("accent", accent);
        self.put(
            "align",
            if layout == "stacked" {
                "center"
            } else {
                "left"
            },
        );
        self.sizes.insert("gap".into(), gap);
        self.sizes.insert("name_size".into(), title);
    }
    pub fn team(&self) -> Result<Self, String> {
        if !self.get("source").is_empty() {
            return Err(invalid());
        }
        let mut copy = self.clone();
        copy.fields.retain(|key, _| {
            matches!(
                key.as_str(),
                "ink"
                    | "accent"
                    | "background"
                    | "font"
                    | "title_font"
                    | "align"
                    | "collection"
                    | "company"
                    | "logo"
                    | "logo_alt"
                    | "banner"
                    | "banner_alt"
                    | "site"
                    | "button"
                    | "url"
                    | "banner_url"
                    | "eco"
                    | "shape"
                    | "social_mode"
                    | "legal"
                    | "bold"
                    | "italic"
                    | "underline"
                    | "divider"
            )
        });
        copy.extra.clear();
        Ok(copy)
    }
    pub fn validate(&self) -> Result<(), String> {
        let mut order = self.order.clone();
        order.sort();
        if self.version != 1
            || !LAYOUTS.contains(&self.layout.as_str())
            || order != ["banner", "button", "identity", "legal", "note"]
            || self.extra.len() > 24
            || self
                .extra
                .iter()
                .any(|(label, value)| label.len() > 150 || value.len() > 1024)
            || self.fields.len() > 84
            || !self.social_valid()
            || (!self.get("note_color").is_empty() && !valid_color(self.get("note_color")))
            || self.get("folder").chars().any(char::is_control)
            || self.get("folder").chars().count() > 80
            || self.fields.iter().any(|(key, value)| {
                key.len() > 40
                    || (value.len() > FIELD_LIMIT
                        && !MEDIA.contains(&key.as_str())
                        && key != "source")
            })
            || self.fields.values().map(|s| s.len()).sum::<usize>() > LIMIT
            || !["left", "center", "right"].contains(&self.get("align"))
            || !["ink", "accent", "background"]
                .iter()
                .all(|key| valid_color(self.get(key)))
            || !["font", "title_font"]
                .iter()
                .all(|key| FONTS.contains(&self.get(key)))
            || Self::default().sizes.keys().any(|key| {
                let (min, max) = bounds(key);
                !(min..=max).contains(&self.size(key))
            })
            || ["site", "url", "banner_url", "qr"]
                .iter()
                .any(|key| !self.get(key).is_empty() && !web(self.get(key)))
            || !self.get("source").is_empty() && !supported_template(self.get("source"))
        {
            return Err(invalid());
        }
        for key in MEDIA {
            let raw = self.get(key);
            if raw.is_empty() {
                continue;
            }
            let bytes = asset_bytes(raw).ok_or_else(invalid)?;
            let reader = image::ImageReader::new(Cursor::new(&bytes))
                .with_guessed_format()
                .map_err(|_| invalid())?;
            if !matches!(
                reader.format(),
                Some(image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Gif)
            ) {
                return Err(invalid());
            }
            let (width, height) = reader.into_dimensions().map_err(|_| invalid())?;
            if u64::from(width) * u64::from(height) > 4_000_000 {
                return Err(invalid());
            }
        }
        Ok(())
    }
    pub fn banner_url(&self) -> &str {
        self.fields
            .get("banner_url")
            .map_or_else(|| self.get("url"), AsRef::as_ref)
    }
    pub fn plain(&self) -> String {
        let mut parts = vec![];
        for key in &self.order {
            match key.as_str() {
                "identity" => {
                    for item in [
                        "name", "title", "company", "phone", "email", "site", "address", "qr",
                    ] {
                        parts.push(self.get(item).to_owned());
                    }
                    for n in super::social::NETWORKS {
                        parts.push(self.get(n.key).to_owned());
                    }
                    for (label, value) in &self.extra {
                        parts.push(format!("{} {}", label.trim(), value.trim()));
                    }
                }
                "button" => parts.push(format!("{} {}", self.get("button"), self.get("url"))),
                "note" => {
                    parts.push(self.get(key).to_owned());
                    parts.push(self.get("eco").to_owned());
                }
                "legal" => parts.push(self.get(key).to_owned()),
                "banner" if !self.get("banner").is_empty() => {
                    parts.push(self.banner_url().to_owned());
                }
                _ => {}
            }
        }
        if !self.get("source").is_empty() {
            parts.insert(
                0,
                rte::EditorState::from_html(self.get("source"))
                    .document
                    .flattened_text(),
            );
        }
        parts.insert(0, self.get("opening").to_owned());
        parts
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
    // A partially typed link is fine in the editor, but must not silently disappear in mail.
    pub fn check_ready(&self) -> Result<(), String> {
        if !self.get("social_mode").is_empty()
            && super::social::NETWORKS.iter().any(|network| {
                self.fields.contains_key(network.key) && self.get(network.key).is_empty()
            })
        {
            return Err(tr(
                "Add a link or remove the unused social network.",
                "Ajoutez un lien ou retirez le réseau social inutilisé.",
            )
            .into());
        }
        if (!self.get("button").is_empty() && self.get("url").is_empty())
            || (self.get("source").is_empty()
                && MEDIA.iter().all(|key| self.get(key).is_empty())
                && self.plain().trim().is_empty())
        {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn render(&self, dark: bool, mobile: bool) -> Result<String, String> {
        self.compose(dark, mobile, false, None)
    }
    pub fn preview(&self, dark: bool, mobile: bool) -> Result<String, String> {
        self.compose(dark, mobile, true, None)
    }
    pub fn preview_field(
        mut self,
        dark: bool,
        mobile: bool,
        field: Option<&str>,
    ) -> Result<String, String> {
        // Keep an empty line target alive until focus leaves. Never store this spacer.
        if let Some(key) = field {
            if key == "site" && !web(self.get(key)) {
                let site = self.fields.remove(key);
                let label = site.as_deref().unwrap_or("").trim_start_matches("https://");
                return self.compose(
                    dark,
                    mobile,
                    true,
                    Some(if label.is_empty() { "\u{a0}" } else { label }),
                );
            }
            if self.get(key).is_empty() {
                self.put(key, "\u{a0}");
            }
        }
        self.preview(dark, mobile)
    }
    fn compose(
        &self,
        dark: bool,
        mobile: bool,
        editing: bool,
        site_label: Option<&str>,
    ) -> Result<String, String> {
        let marker = |key: &str| {
            if !editing {
                return String::new();
            }
            TARGETS
                .iter()
                .position(|k| *k == key)
                .map(|id| format!(" data-azur=\"{id}\""))
                .unwrap_or_default()
        };
        self.validate()?;
        let get = |key: &str| escape(self.get(key));
        let ink = if dark { "#EDF3FA" } else { self.get("ink") };
        let bg = if dark {
            "#1E2735"
        } else {
            self.get("background")
        };
        let accent = if dark { "#80C9ED" } else { self.get("accent") };
        let font = self.get("font");
        let title_font = self.get("title_font");
        let size = self.size("size");
        let title = self.size("name_size");
        let gap = self.size("gap");
        let border = self.size("border");
        let width = self.size("width");
        let align = self.get("align");
        let base = format!(
            "font-family:{font},Arial,sans-serif;font-size:{size}px;line-height:1.45;color:{ink};text-align:{align}"
        );
        let mut html = format!(
            r#"<table role="presentation" cellpadding="0" cellspacing="0" width="100%" style="border-collapse:collapse;max-width:{width}px;background-color:{bg};border:{border}px solid {accent};{base}">"#
        );
        let mut block = |content: String| {
            if !content.trim().is_empty() {
                html.push_str(&format!(r#"<tr><td align="{align}" style="{base};padding:{gap}px 0 0">{content}</td></tr>"#));
            }
        };
        // The studio draws this text with its native multiline editor.
        if !editing && !self.get("opening").trim().is_empty() {
            block(format!(
                r#"<div style="font:16px/1.4 Arial,sans-serif;text-align:left;overflow-wrap:anywhere">{}</div>"#,
                get("opening").replace('\n', "<br>")
            ));
        }
        block(self.get("source").to_owned());
        let img = |key: &str| {
            let src = self.get(key);
            if src.is_empty() {
                return String::new();
            }
            let alt = get(&format!("{key}_alt"));
            let pixels = self.size(&format!("{key}_size"));
            let (dim, radius) = match key {
                "banner" => (format!("{pixels}%"), 0),
                "photo" => (pixels.to_string(), self.size("radius")),
                _ => (pixels.to_string(), 0),
            };
            let css = if key == "banner" {
                dim.clone()
            } else {
                format!("{dim}px")
            };
            format!(
                r#"<img{} src="{src}" alt="{alt}" width="{dim}" style="width:{css};height:auto;max-width:100%;border-radius:{radius}%;vertical-align:middle;border:0">"#,
                marker(key)
            )
        };
        let link = |href: &str, label: &str, key: &str| {
            format!(
                r#"<a{} href="{}" style="color:{accent};text-decoration:none">{}</a>"#,
                marker(key),
                escape(href),
                escape(label)
            )
        };
        let collection = self.get("collection");
        let mut contacts = Vec::new();
        for (key, prefix) in [("phone", "tel:"), ("email", "mailto:"), ("site", "")] {
            let value = self.get(key);
            if !value.is_empty() {
                contacts.push(link(
                    &format!("{prefix}{value}"),
                    value.trim_start_matches("https://"),
                    key,
                ));
            }
        }
        if let Some(label) = site_label {
            contacts.push(format!(
                r#"<span{} style="color:{accent}">{}</span>"#,
                marker("site"),
                escape(label)
            ));
        }
        if !self.get("address").is_empty() {
            let address = get("address");
            contacts.push(if editing {
                format!("<span{}>{address}</span>", marker("address"))
            } else {
                address
            });
        }
        for (label, value) in &self.extra {
            contacts.push(format!("<b>{}</b> {}", escape(label), escape(value)));
        }
        let socials = self.social_html(accent)?;
        let mut brand = img("logo");
        for (field, item) in [("company", get("company")), ("social", socials)] {
            if !item.is_empty() {
                brand.push_str(&format!("<div{}>{item}</div>", marker(field)));
            }
        }
        if !self.get("qr").is_empty() {
            let src = qr(self.get("qr"))?;
            let dim = self.size("qr_size");
            brand.push_str(&format!(
                r#"<br><img{} src="{src}" width="{dim}" alt="QR">"#,
                marker("qr")
            ));
        }
        let weight = if self.get("bold") == "no" {
            "normal"
        } else {
            "bold"
        };
        let italic = if self.get("italic") == "yes" {
            "italic"
        } else {
            "normal"
        };
        let underline = if self.get("underline") == "yes" {
            "underline"
        } else {
            "none"
        };
        let mut identity = img("hand");
        if !self.get("name").is_empty() {
            identity.push_str(&format!(r#"<div{} style="font-family:{title_font};font-size:{title}px;font-weight:{weight};font-style:{italic};text-decoration:{underline}">{}</div>"#,marker("name"),get("name")));
        }
        if !self.get("title").is_empty() {
            identity.push_str(&format!(
                r#"<div{} style="color:{accent};letter-spacing:1px">{}</div>"#,
                marker("title"),
                get("title")
            ));
        }
        if matches!(collection, "Velours" | "Plume" | "Iris")
            && !identity.is_empty()
            && !contacts.is_empty()
        {
            let width = match collection {
                "Plume" => "36px",
                "Iris" => "60px",
                _ => "100%",
            };
            identity.push_str(&format!(r#"<div style="width:{width};border-top:1px solid {accent};margin:7px auto 7px {};font-size:1px">&nbsp;</div>"#, if align == "center" { "auto" } else { "0" }));
        }
        let details = contacts.join(if self.layout == "compact" || self.layout == "minimal" {
            " &nbsp; "
        } else {
            "<br>"
        });
        if matches!(collection, "Signal" | "Bureau" | "Atlas") && !mobile {
            if !brand.is_empty() && !details.is_empty() {
                brand.push_str("<br>");
            }
            brand.push_str(&details);
        } else {
            identity.push_str(&details);
        }
        let mut columns = vec![img("photo"), identity, brand];
        if self.layout == "editorial" {
            columns.rotate_right(1);
        }
        columns.retain(|v| !v.is_empty());
        let stacked = mobile || matches!(self.layout.as_str(), "stacked" | "personal" | "minimal");
        let mut inner = String::new();
        if !columns.is_empty() {
            inner.push_str(
                r#"<table role="presentation" width="100%" cellpadding="0" cellspacing="0"><tr>"#,
            );
            for (index, part) in columns.iter().enumerate() {
                if index > 0 && stacked {
                    inner.push_str("</tr><tr>");
                }
                let stroke = if !stacked && index > 0 && self.get("divider") != "no" {
                    format!("border-left:1px solid {accent};")
                } else {
                    String::new()
                };
                let pad = if stacked {
                    format!("{}px 0", gap / 3)
                } else {
                    format!("0 {}px", gap / 2)
                };
                inner.push_str(&format!(r#"<td valign="middle" style="{base};padding:{pad};{stroke}overflow-wrap:anywhere">{part}</td>"#));
            }
            inner.push_str("</tr></table>");
        }
        let mut inner = super::catalog::frame(self, inner, accent, bg);
        for kind in &self.order {
            match kind.as_str() {
                "identity" => block(std::mem::take(&mut inner)),
                "banner" => {
                    let banner = img("banner");
                    if !banner.is_empty() && !self.banner_url().is_empty() {
                        block(format!(
                            r#"<a href="{}">{banner}</a>"#,
                            escape(self.banner_url())
                        ));
                    } else {
                        block(banner);
                    }
                }
                "button" if !self.get("url").is_empty() && !self.get("button").is_empty() => {
                    block(format!(
                        r#"<a{} href="{}" style="background-color:{};display:inline-block;border-radius:{}px;padding:10px 18px;font-family:{font};color:#ffffff;text-decoration:none">{}</a>"#,
                        marker("button"),
                        get("url"),
                        self.get("accent"),
                        self.size("round"),
                        get("button")
                    ));
                }
                "note"
                    if !self.get("note").is_empty()
                        && (self.sizes.contains_key("note_size")
                            || !self.get("note_color").is_empty()
                            || self.get("note_bold") == "yes"
                            || self.get("note_italic") == "yes") =>
                {
                    let color = if self.get("note_color").is_empty() || dark {
                        ink
                    } else {
                        self.get("note_color")
                    };
                    let bold = if self.get("note_bold") == "yes" {
                        "bold"
                    } else {
                        "normal"
                    };
                    let italic = if self.get("note_italic") == "yes" {
                        "italic"
                    } else {
                        "normal"
                    };
                    block(format!(
                        r#"<div{} style="color:{color};font-size:{}px;font-weight:{bold};font-style:{italic}">{}</div>"#,
                        marker("note"),
                        self.note_size(),
                        get("note").replace('\n', "<br>")
                    ));
                }
                "legal" | "note" if !self.get(kind).is_empty() => block(format!(
                    "<div{}>{}</div>",
                    marker(kind),
                    get(kind).replace('\n', "<br>")
                )),
                _ => {}
            }
            if kind == "note" && !self.get("eco").is_empty() {
                block(format!(
                    r#"<div{} style="color:{accent};font-size:{}px">{}</div>"#,
                    marker("eco"),
                    size.saturating_sub(2).max(10),
                    get("eco").replace('\n', "<br>")
                ));
            }
        }
        html.push_str("</table>");
        if html.len() > LIMIT {
            return Err(invalid());
        }
        Ok(html)
    }
}
