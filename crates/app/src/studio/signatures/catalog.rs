//! Built-in styling recipes. They never supply mailbox data or change delivery rules.
use super::{
    Design, Painting,
    document::{escape, invalid},
    surface,
};
use std::sync::Arc;

pub(super) struct Template {
    pub name: &'static str,
    layout: &'static str,
    colors: [&'static str; 3],
    title_font: &'static str,
    name_size: u16,
    gap: u16,
    align: &'static str,
}

const fn template(
    name: &'static str,
    layout: &'static str,
    colors: [&'static str; 3],
    title_font: &'static str,
    name_size: u16,
    gap: u16,
    align: &'static str,
) -> Template {
    Template {
        name,
        layout,
        colors,
        title_font,
        name_size,
        gap,
        align,
    }
}

pub(super) const COLLECTION: &[Template] = &[
    template(
        "Riviera",
        "professional",
        ["#143549", "#14665E", "#FFFFFF"],
        "Georgia",
        28,
        12,
        "left",
    ),
    template(
        "Muse",
        "stacked",
        ["#522836", "#924061", "#FFF6F4"],
        "Georgia",
        32,
        10,
        "center",
    ),
    template(
        "Signal",
        "compact",
        ["#151A26", "#294FC3", "#FFFFFF"],
        "Arial",
        24,
        10,
        "left",
    ),
    template(
        "Atlas",
        "editorial",
        ["#153D37", "#126659", "#F1F8F3"],
        "Trebuchet MS",
        24,
        14,
        "left",
    ),
    template(
        "Opera",
        "personal",
        ["#392C25", "#89522A", "#FFFBF2"],
        "Times New Roman",
        32,
        12,
        "center",
    ),
    template(
        "Pixel",
        "minimal",
        ["#171939", "#36266D", "#F4F2FF"],
        "Courier New",
        23,
        8,
        "left",
    ),
    template(
        "Sillage",
        "professional",
        ["#273648", "#245B84", "#F2F9FF"],
        "Georgia",
        26,
        14,
        "left",
    ),
    template(
        "Forma",
        "compact",
        ["#322827", "#A33522", "#FFFFFF"],
        "Verdana",
        22,
        10,
        "left",
    ),
    template(
        "Iris",
        "stacked",
        ["#332850", "#624182", "#FFFFFF"],
        "Georgia",
        29,
        10,
        "center",
    ),
    template(
        "Bureau",
        "editorial",
        ["#222222", "#373737", "#FFFFFF"],
        "Arial",
        26,
        12,
        "left",
    ),
    template(
        "Solstice",
        "personal",
        ["#4B2D1C", "#935113", "#FFF6E6"],
        "Trebuchet MS",
        25,
        10,
        "center",
    ),
    template(
        "Plume",
        "minimal",
        ["#203C45", "#24626E", "#FFFFFF"],
        "Georgia",
        26,
        9,
        "left",
    ),
    template(
        "Studio",
        "professional",
        ["#292644", "#5B3897", "#FAF9FF"],
        "Arial",
        27,
        16,
        "left",
    ),
    template(
        "Quartz",
        "compact",
        ["#223342", "#42546D", "#F4F7FA"],
        "Tahoma",
        21,
        12,
        "right",
    ),
    template(
        "Velours",
        "editorial",
        ["#491F35", "#8B2650", "#FFFFFF"],
        "Georgia",
        27,
        14,
        "left",
    ),
];

impl Template {
    pub fn apply(&self, design: &mut Design) {
        design.preset(self.layout);
        let [ink, accent, background] = self.colors;
        let italic = matches!(self.name, "Plume" | "Muse" | "Velours");
        let bold = !matches!(self.name, "Muse" | "Opera" | "Plume" | "Sillage");
        let compact = matches!(self.layout, "minimal" | "compact");
        for (key, value) in [
            ("collection", self.name),
            ("ink", ink),
            ("accent", accent),
            ("background", background),
            (
                "font",
                if self.name == "Pixel" {
                    "Verdana"
                } else {
                    "Arial"
                },
            ),
            ("title_font", self.title_font),
            ("align", self.align),
            ("italic", if italic { "yes" } else { "no" }),
            ("bold", if bold { "yes" } else { "no" }),
            ("underline", "no"),
            (
                "divider",
                if matches!(self.name, "Riviera" | "Bureau" | "Atlas") {
                    "yes"
                } else {
                    "no"
                },
            ),
            (
                "shape",
                if compact {
                    "plain"
                } else if self.name == "Studio" {
                    "square"
                } else {
                    "circle"
                },
            ),
            ("social_mode", "accent"),
        ] {
            design.put(key, value);
        }
        for (key, value) in [
            ("name_size", self.name_size),
            ("size", if compact { 13 } else { 14 }),
            ("gap", self.gap),
            ("border", 0),
            ("round", if compact { 4 } else { 22 }),
            ("photo_size", if compact { 64 } else { 92 }),
            (
                "radius",
                if matches!(self.name, "Bureau" | "Studio" | "Forma") {
                    5
                } else {
                    50
                },
            ),
        ] {
            design.sizes.insert(key.to_owned(), value);
        }
    }

    pub fn sample(&self) -> Design {
        let mut sample = Design::default();
        self.apply(&mut sample);
        sample.put("name", "Clara Marin");
        sample.put("title", "Design");
        sample.put("company", "STUDIO LUMEN");
        sample.put("email", "clara@example.com");
        sample.put("site", "https://example.com");
        if matches!(
            self.name,
            "Riviera" | "Muse" | "Sillage" | "Iris" | "Studio" | "Velours"
        ) {
            sample.put("instagram", "https://example.com/photos");
            sample.put("linkedin", "https://example.com/profile");
        }
        if matches!(self.name, "Atlas" | "Opera" | "Solstice") {
            sample.put("button", super::tr("Book a call", "Prendre rendez-vous"));
            sample.put("url", "https://example.com/calendar");
        }
        sample
    }
}

pub(super) fn previews() -> Result<Arc<Vec<Painting>>, String> {
    let mut pages = Vec::with_capacity(COLLECTION.len());
    for template in COLLECTION {
        let html = template.sample().render(false, false)?;
        let page = surface::paint(&html, 440., 1.);
        if page.tiles.is_empty() || page.height <= 0. {
            return Err(invalid());
        }
        pages.push(page);
    }
    Ok(Arc::new(pages))
}

// Use table cells and inline styles so the accents also work without external CSS.
pub(super) fn frame(doc: &Design, content: String, accent: &str, bg: &str) -> String {
    if content.is_empty() {
        return content;
    }
    let treatment = doc.get("collection");
    let style = match treatment {
        "Riviera" => format!("border-left:4px solid {accent};padding:4px 10px"),
        "Muse" => format!("padding:12px;border-bottom:1px solid {accent}"),
        "Signal" => format!("padding:10px 0;border-top:5px solid {accent}"),
        "Atlas" => format!("padding:12px;border-left:8px solid {accent}"),
        "Opera" => format!("padding:10px;border:3px double {accent}"),
        "Pixel" => format!("padding:12px;border:1px dashed {accent}"),
        "Sillage" => "padding:12px".into(),
        "Forma" => format!("padding:6px;border-bottom:4px solid {accent}"),
        "Iris" => {
            format!("padding:8px;border-top:1px solid {accent};border-bottom:1px solid {accent}")
        }
        "Bureau" => format!("padding:10px 0;border-top:1px solid {accent}"),
        "Solstice" => "padding:14px".into(),
        "Plume" => "padding:0 6px".into(),
        "Studio" => format!("padding:14px;border-bottom:6px solid {accent}"),
        "Quartz" => format!("padding:10px;border-right:4px solid {accent}"),
        "Velours" => format!(
            "padding:6px 12px;border-left:1px solid {accent};border-right:1px solid {accent}"
        ),
        _ => return content,
    };
    let mut badge = String::new();
    if matches!(treatment, "Sillage" | "Forma" | "Solstice" | "Studio")
        && doc.get("photo").is_empty()
        && doc.get("logo").is_empty()
    {
        let letters = doc
            .get("name")
            .split_whitespace()
            .take(2)
            .filter_map(|word| word.chars().next())
            .flat_map(char::to_uppercase)
            .collect::<String>();
        if !letters.is_empty() {
            let shape = match treatment {
                "Studio" => "0",
                "Forma" => "8px",
                _ => "50%",
            };
            let initials = escape(&letters);
            let mark = format!(
                r#"<table role="presentation" cellpadding="0" cellspacing="0"><tr><td align="center" width="56" height="56" style="border-radius:{shape};color:{bg};background-color:{accent};font: bold 20px Georgia">{initials}</td></tr></table>"#
            );
            if treatment == "Solstice" {
                badge = format!(
                    r#"<td align="center" style="padding-bottom:8px">{mark}</td></tr><tr>"#
                );
            } else {
                badge = format!(
                    r#"<td width="56" valign="middle" style="padding-right:10px">{mark}</td>"#
                );
            }
        }
    }
    format!(
        r#"<table role="presentation" width="100%" cellpadding="0" cellspacing="0"><tr><td style="{style}"><table role="presentation" width="100%" cellpadding="0" cellspacing="0"><tr>{badge}<td valign="middle" style="overflow-wrap:anywhere">{content}</td></tr></table></td></tr></table>"#
    )
}
