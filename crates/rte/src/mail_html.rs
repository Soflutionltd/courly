//! Mail HTML as Courly sends it: the paragraphs, links and signature of a
//! message laid out the way mail clients show them, its embedded images
//! turned into inline MIME parts, and the markers a saved draft keeps its
//! parts apart with. Shared by the compose window and the Service, so a
//! mail an assistant sends reads like one the user sends.

use base64::Engine as _;

use crate::MailFont;

/// An image moved out of the HTML into an inline MIME part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineImage {
    pub content_id: String,
    pub filename: String,
    pub mime_type: String,
    pub data: Vec<u8>,
}

/// Separates the editable part from the quoted original in a saved draft.
/// Outlook uses the same element, so a draft opened there keeps the split.
pub const QUOTE_MARKER: &str = r#"<div id="appendonsend"></div>"#;
/// Separates the text written from the signature in a saved draft.
pub const SIGNATURE_MARKER: &str = "<!--courly-signature-->";
/// The marker drafts saved before the rename to Courly carry.
pub const LEGACY_SIGNATURE_MARKER: &str = "<!--ratatoskr-signature-->";

/// The space always sent between the message and its signature: two blank
/// lines, each a paragraph with a line break so every mail client gives it
/// its height.
pub const SIGNATURE_GAP: &str = "<p style=\"margin:0\"><br></p><p style=\"margin:0\"><br></p>";

/// Private rule tokens belong to the synchronized document only.
pub fn strip_route(html: &str) -> &str {
    html.strip_prefix("<!--courly-rule:")
        .and_then(|rest| rest.split_once("-->"))
        .map_or(html, |(_, body)| body)
}

/// A signature as it is shown under the editor and sent: tables free to
/// fit their content, blank lines kept, links plain.
pub fn mail_signature(html: &str) -> String {
    plain_links(&keep_blank_lines(&free_measured_table_widths(strip_route(
        html,
    ))))
}

/// A saved draft split back into the parts [`join_draft`] stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraftSections<'a> {
    /// What was written, as the editor serialized it.
    pub editor_html: &'a str,
    /// The signature under it, as stored.
    pub signature: Option<&'a str>,
    /// The quoted original of a reply or forward, when it holds anything.
    pub quote: Option<&'a str>,
}

/// Split the HTML of a saved draft at its markers.
pub fn split_draft(html: &str) -> DraftSections<'_> {
    let (rest, quote) = match html.split_once(QUOTE_MARKER) {
        Some((rest, quoted)) => (
            rest,
            Some(quoted).filter(|quoted| !quoted.trim().is_empty()),
        ),
        None => (html, None),
    };
    let (editor_html, signature) = match rest
        .split_once(SIGNATURE_MARKER)
        .or_else(|| rest.split_once(LEGACY_SIGNATURE_MARKER))
    {
        Some((editor, signature)) => (editor, Some(signature)),
        None => (rest, None),
    };
    DraftSections {
        editor_html,
        signature,
        quote,
    }
}

/// HTML stored in a draft, with markers so [`split_draft`] can split it
/// again.
pub fn join_draft(editor_html: &str, signature: Option<&str>, quote: Option<&str>) -> String {
    let mut html = editor_html.to_string();
    if let Some(signature) = signature {
        html.push_str(SIGNATURE_MARKER);
        html.push_str(signature);
    }
    if let Some(quote) = quote {
        html.push_str(QUOTE_MARKER);
        html.push_str(quote);
    }
    html
}

/// HTML sent to the recipient: what was written, the signature, then the
/// quoted original. `signature` is one [`mail_signature`] laid out.
pub fn outgoing_html(
    editor_html: &str,
    signature: Option<&str>,
    font: MailFont,
    quote: Option<&str>,
) -> String {
    // The message is sent as the editor shows it: paragraphs one under the
    // other with the empty lines that were typed, and links told apart by
    // their colour, without the underline each mail client would add.
    let mut html = if let Some(layout) = editor_html.strip_prefix("<!--courly-layout-v1-->") {
        if layout.contains("class=\"courly-newsletter\"") {
            format!(
                r#"<table role="presentation" width="100%" border="0" cellspacing="0" cellpadding="0" style="border-collapse:collapse;width:100%"><tr><td align="center"><table role="presentation" width="640" border="0" cellspacing="0" cellpadding="0" align="center" style="border-collapse:collapse;width:100%;max-width:640px"><tr><td align="left" style="font:16px/1.53 Arial,Helvetica,sans-serif;color:#1c2330">{layout}</td></tr></table></td></tr></table>"#
            )
        } else {
            layout.to_owned()
        }
    } else {
        plain_links(&mail_paragraphs(editor_html))
    };
    if let Some(signature) = signature {
        // A signature never sits right under the last line typed: two
        // blank lines always keep it apart, whatever the signature holds.
        // The writer does not set them, and the signature editor does not
        // show them.
        html.push_str(SIGNATURE_GAP);
        html.push_str(&format!("<div id=\"Signature\">{signature}</div>"));
    }
    // What the writer wrote reads in the mail's font and size wherever its
    // text sets none, as the editor showed it; the quoted history keeps
    // the fonts it came with.
    let mut html = with_mail_font(&html, font);
    if let Some(quote) = quote {
        html.push_str("<br>");
        html.push_str(quote);
    }
    html
}

/// Use the same inherited type in a standalone signature preview and sent mail.
pub fn with_mail_font(html: &str, font: MailFont) -> String {
    format!(
        "<div style=\"font-family:{};font-size:{}pt\">{html}</div>",
        font.family.css(),
        font.size,
    )
}

/// The content id a `cid:` source names, `None` for any other source.
pub fn content_id_of(src: &str) -> Option<&str> {
    let (scheme, content_id) = src.split_at_checked(4)?;
    scheme.eq_ignore_ascii_case("cid:").then_some(content_id)
}

/// Take off every `<table>` the width a mail client measured rather than
/// chose.
///
/// Copying a signature out of Outlook puts the width each table had on
/// screen into the HTML, to a fraction of a pixel: `width: 519.921875px`.
/// Nobody asked for that width, and it turns a table that fitted its
/// content into one that cannot grow: a word added to the address no longer
/// fits its cell and drops to the next line, here and at the recipient. A
/// width with a fraction of a pixel is taken as measured and removed, on a
/// table or a cell, and so is a width in points on a line of text alone in
/// its row: Outlook writes there the width the text measured. A whole
/// number of pixels, a percentage, the width of a cell beside others and
/// that of a cell holding an image or nothing are somebody's choice and
/// are kept.
pub fn free_measured_table_widths(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0;
    while let Some((tag, cell)) = next_sized_tag(&lower, cursor) {
        let Some(tag_end) = lower[tag..].find('>').map(|i| tag + i) else {
            break;
        };
        // A line of text alone in its row is as wide as its text: the
        // width it was given in points is the width the old text measured,
        // so a word added to it no longer fits. A cell beside others, or
        // one that holds an image or nothing, keeps its width: that width
        // is what lays the columns out.
        let line_of_text = cell
            && cell_starts_with_text(&lower[tag_end + 1..])
            && alone_in_its_row(&lower, tag, tag_end);
        let measured =
            |value: &str| is_fraction_of_pixel(value) || (line_of_text && is_points(value));
        out.push_str(&html[cursor..tag]);
        out.push_str(&without_measured_width(&html[tag..tag_end], &measured));
        cursor = tag_end;
    }
    out.push_str(&html[cursor..]);
    out
}

/// The next `<table>`, `<td>` or `<th>` opening tag from `from`, and
/// whether it is a cell.
fn next_sized_tag(lower: &str, from: usize) -> Option<(usize, bool)> {
    let mut search = from;
    while let Some(at) = lower[search..].find('<').map(|i| search + i) {
        search = at + 1;
        for (name, cell) in [("table", false), ("td", true), ("th", true)] {
            let rest = &lower[at + 1..];
            if rest.starts_with(name)
                && rest[name.len()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_whitespace() || c == '>')
            {
                return Some((at, cell));
            }
        }
    }
    None
}

/// Whether the cell opened at `tag` (its tag ending at `tag_end`) is the
/// only cell of its row.
fn alone_in_its_row(lower: &str, tag: usize, tag_end: usize) -> bool {
    // Nothing but the row's own tag stands before it.
    let before = &lower[..tag];
    let row = before.rfind("<tr");
    let cell_before = ["</td", "</th"]
        .iter()
        .filter_map(|closing| before.rfind(closing))
        .max();
    if row.is_none() || cell_before > row {
        return false;
    }
    // Its own closing tag, past the cells of any table inside it.
    let mut depth = 1_usize;
    let mut at = tag_end;
    let close = loop {
        let Some(next) = lower[at..].find('<').map(|i| at + i) else {
            return false;
        };
        let rest = &lower[next..];
        if rest.starts_with("</td") || rest.starts_with("</th") {
            depth -= 1;
            if depth == 0 {
                break next;
            }
        } else if (rest.starts_with("<td") || rest.starts_with("<th"))
            && rest[3..]
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || c == '>')
        {
            depth += 1;
        }
        at = next + 1;
    };
    lower[close..]
        .find('>')
        .is_some_and(|end| lower[close + end + 1..].trim_start().starts_with("</tr"))
}

/// Whether a cell shows text before it ends or before a table starts in it.
fn cell_starts_with_text(after_tag: &str) -> bool {
    let end = ["</td", "</th", "<table"]
        .iter()
        .filter_map(|stop| after_tag.find(stop))
        .min()
        .unwrap_or(after_tag.len());
    let mut in_tag = false;
    after_tag[..end]
        .replace("&nbsp;", " ")
        .chars()
        .any(|c| match c {
            '<' => {
                in_tag = true;
                false
            }
            '>' => {
                in_tag = false;
                false
            }
            _ => !in_tag && !c.is_whitespace() && c != '\u{a0}',
        })
}

/// One opening tag without its `width`, as an attribute or in its style,
/// when `measured` says that width was measured.
fn without_measured_width(tag: &str, measured: &dyn Fn(&str) -> bool) -> String {
    let mut tag = tag.to_owned();
    // In the style: "width: 519.921875px;" between two declarations.
    let lower = tag.to_ascii_lowercase();
    let mut search = 0;
    while let Some(at) = lower[search..].find("width").map(|i| search + i) {
        search = at + 5;
        let before = lower[..at].trim_end();
        let declared = before.ends_with([';', '"', '\'']) || before.ends_with("style=");
        let Some(colon) = lower[search..].find(':').map(|i| search + i) else {
            continue;
        };
        if !declared || !lower[search..colon].trim().is_empty() {
            continue;
        }
        let end = lower[colon..]
            .find([';', '"', '\''])
            .map_or(lower.len(), |i| colon + i);
        if measured(&lower[colon + 1..end]) {
            let end = if lower[end..].starts_with(';') {
                end + 1
            } else {
                end
            };
            tag.replace_range(at..end, "");
            return without_measured_width(&tag, measured);
        }
    }
    // As an attribute: width="519.921875px".
    for quote in ['"', '\''] {
        let open = format!(" width={quote}");
        if let Some(at) = lower.find(&open) {
            let value = at + open.len();
            if let Some(end) = lower[value..].find(quote).map(|i| value + i)
                && measured(&lower[value..end])
            {
                tag.replace_range(at..=end, "");
                return without_measured_width(&tag, measured);
            }
        }
    }
    tag
}

/// Whether a CSS length is a number of points: "225pt", "61.5pt".
fn is_points(value: &str) -> bool {
    value.trim().strip_suffix("pt").is_some_and(|number| {
        let number = number.trim();
        !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    })
}

/// Whether a CSS length is a number of pixels with a fraction: "519.92px".
fn is_fraction_of_pixel(value: &str) -> bool {
    let value = value.trim();
    let number = value.strip_suffix("px").unwrap_or(value).trim();
    number.split_once('.').is_some_and(|(whole, fraction)| {
        !whole.is_empty()
            && whole.bytes().all(|b| b.is_ascii_digit())
            && fraction.bytes().all(|b| b.is_ascii_digit())
            && fraction.bytes().any(|b| b != b'0')
    })
}

/// Write the paragraphs of a message as mail clients lay them out, so that
/// what is sent is what was typed.
///
/// The editor shows a paragraph on the line after the one before it, and an
/// empty paragraph as an empty line. Left as plain `<p>`, a mail client
/// gives every paragraph a margin, which reads as a blank line between each
/// two lines, and gives an empty one no height at all, which loses the
/// blank lines that were typed. Every `<p>` gets `margin:0`, unless it
/// already sets its margin, and an empty one gets a line break to stand on.
pub fn mail_paragraphs(html: &str) -> String {
    const NO_MARGIN: &str = "margin:0";
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() + 64);
    let mut cursor = 0;
    for (tag, _) in lower.match_indices('<') {
        if tag < cursor {
            continue;
        }
        let name = lower[tag + 1..]
            .split([' ', '\t', '\r', '\n', '>'])
            .next()
            .unwrap_or_default();
        let heading = match name {
            "p" => None,
            "h1" => Some(crate::HeadingLevel::H1),
            "h2" => Some(crate::HeadingLevel::H2),
            "h3" => Some(crate::HeadingLevel::H3),
            _ => continue,
        };
        let Some(tag_end) = lower[tag..].find('>').map(|i| tag + i) else {
            break;
        };
        out.push_str(&html[cursor..tag_end]);
        cursor = tag_end;
        // Set heading defaults only on delivery. Drafts must keep automatic
        // sizes automatic when the writer changes a heading back to body text.
        let opening = &lower[tag..tag_end];
        let declaration = match heading {
            Some(_) if opening.contains("font-size:") || opening.contains("font:") => continue,
            Some(level) => format!("font-size:{}pt", level.points()),
            None if !opening.contains("margin:") => NO_MARGIN.to_owned(),
            None => String::new(),
        };
        if !declaration.is_empty() {
            let style = ["style=\"", "style='"]
                .iter()
                .find_map(|open| lower[tag..tag_end].find(open).map(|i| tag + i + open.len()));
            match style {
                Some(value_start) => {
                    // Put back what was pushed past the start of the value.
                    out.truncate(out.len() - (tag_end - value_start));
                    out.push_str(&declaration);
                    out.push(';');
                    out.push_str(&html[value_start..tag_end]);
                }
                None => {
                    out.push_str(" style=\"");
                    out.push_str(&declaration);
                    out.push('"');
                }
            }
        }
        if heading.is_none() && lower[tag_end..].starts_with("></p>") {
            out.push_str("><br>");
            cursor = tag_end + 1;
        }
    }
    out.push_str(&html[cursor..]);
    out
}

/// Give every empty paragraph a line break to stand on, and change nothing
/// else.
///
/// An empty `<p></p>` has no height in a mail client: the blank lines a
/// signature starts with, to keep it apart from the message, vanished and
/// the signature came out glued to the last line typed. A signature keeps
/// its own layout, margins included, so this does not do what
/// [`mail_paragraphs`] does to the text typed in the editor.
pub fn keep_blank_lines(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() + 32);
    let mut cursor = 0;
    while let Some(tag) = lower[cursor..].find("<p").map(|i| cursor + i) {
        let is_paragraph = lower[tag + 2..]
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '>');
        let Some(tag_end) = lower[tag..].find('>').map(|i| tag + i) else {
            break;
        };
        out.push_str(&html[cursor..=tag_end]);
        cursor = tag_end + 1;
        if is_paragraph && lower[cursor..].starts_with("</p>") {
            out.push_str("<br>");
        }
    }
    out.push_str(&html[cursor..]);
    out
}

/// Take the default underline off every link of a message being written.
///
/// A link without a style of its own is underlined by whichever mail client
/// shows it, in that client's blue, under text a signature usually colours
/// itself. Each `<a>` is given `text-decoration:none`; one that already
/// decides its decoration is left alone, and so is text the writer
/// underlined on purpose, which is a `<u>` inside the link.
pub fn plain_links(html: &str) -> String {
    const PLAIN: &str = "text-decoration:none";
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0;
    while let Some(tag) = lower[cursor..].find("<a").map(|i| cursor + i) {
        let name_end = tag + 2;
        let is_link = lower[name_end..]
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '>');
        let Some(tag_end) = lower[tag..].find('>').map(|i| tag + i) else {
            break;
        };
        if !is_link || lower[tag..tag_end].contains("text-decoration") {
            out.push_str(&html[cursor..tag_end]);
            cursor = tag_end;
            continue;
        }
        let style = ["style=\"", "style='"]
            .iter()
            .find_map(|open| lower[tag..tag_end].find(open).map(|i| tag + i + open.len()));
        match style {
            Some(value_start) => {
                out.push_str(&html[cursor..value_start]);
                out.push_str(PLAIN);
                out.push(';');
                out.push_str(&html[value_start..tag_end]);
            }
            None => {
                out.push_str(&html[cursor..tag_end]);
                out.push_str(" style=\"");
                out.push_str(PLAIN);
                out.push('"');
            }
        }
        cursor = tag_end;
    }
    out.push_str(&html[cursor..]);
    out
}

/// Replace the `cid:` sources `image` has the bytes of with `data:` URIs.
///
/// A message names its inline images by content id, and they travel as
/// parts of that message. Quoted in a reply, the HTML is copied but the
/// parts are not: embedded here, the images show under the reply being
/// written and [`extract_data_images`] sends them with it. A source whose
/// bytes are missing, or are no image this recognises, is left as it is.
pub fn embed_inline_images<'a>(html: &str, image: impl Fn(&str) -> Option<&'a [u8]>) -> String {
    rewrite_img_sources(html, |src| {
        let content_id = content_id_of(src)?
            .trim_start_matches('<')
            .trim_end_matches('>');
        let bytes = image(content_id)?;
        let mime = image_mime(bytes)?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        Some(format!("data:{mime};base64,{encoded}"))
    })
}

/// The media type of an image, read from its first bytes.
pub fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        None
    }
}

/// Older mail readers cannot display WebP. Preserve animation and avoid
/// decoding unbounded images from quoted mail on the compose thread.
#[cfg(feature = "widget")]
fn static_webp_for_mail(bytes: &[u8], budget: &mut u64) -> Option<(&'static str, Vec<u8>)> {
    use image::{DynamicImage, ImageDecoder, ImageFormat, codecs::webp::WebPDecoder};
    use std::io::Cursor;
    let decoder = WebPDecoder::new(Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    if decoder.has_animation() || pixels > 2_000_000 || pixels > *budget {
        return None;
    }
    *budget -= pixels;
    let image = DynamicImage::from_decoder(decoder).ok()?;
    let mut encoded = Cursor::new(Vec::new());
    let mime = if image.color().has_alpha() {
        image.write_to(&mut encoded, ImageFormat::Png).ok()?;
        "image/png"
    } else {
        image.write_to(&mut encoded, ImageFormat::Jpeg).ok()?;
        "image/jpeg"
    };
    (encoded.position() <= 2_097_152).then(|| (mime, encoded.into_inner()))
}

/// Move `data:` images into inline parts referenced by `cid:` for mail
/// readers that drop embedded data URLs.
///
/// `mail` is a token unique to the mail being sent, and goes into every
/// content id. A content id must be unique in the world (RFC 2045), and a
/// client that keeps the images of a whole conversation together tells them
/// apart by it alone: two mails of one conversation that both call their
/// first image `image001` show each other's pictures, or none.
///
/// Only bytes that are an image become a part, under the type their first
/// bytes give, whatever the URI calls them. The body being sent holds the
/// message it answers, written by someone else: an `<img>` whose `data:`
/// URI names an executable type and carries one would otherwise leave as
/// an attached file of that type, under the user's name, to everyone the
/// reply goes to.
pub fn extract_data_images(html: &str, mail: &str) -> (String, Vec<InlineImage>) {
    let mut images = Vec::new();
    #[cfg(feature = "widget")]
    let mut pixel_budget = 4_000_000;
    let rewritten = rewrite_img_sources(html, |src| {
        let rest = src.strip_prefix("data:")?;
        let (meta, payload) = rest.split_once(',')?;
        meta.strip_suffix(";base64")?;
        let data = base64::engine::general_purpose::STANDARD
            .decode(payload.trim())
            .ok()?;
        let mime = image_mime(&data)?;
        #[cfg(feature = "widget")]
        let (mime, data) = if mime == "image/webp" {
            static_webp_for_mail(&data, &mut pixel_budget).unwrap_or((mime, data))
        } else {
            (mime, data)
        };
        let number = images.len() + 1;
        let content_id = format!("image{number:03}.{mail}@courly");
        let extension = mime_guess::get_mime_extensions_str(mime)
            .and_then(|extensions| extensions.first())
            .unwrap_or(&"bin");
        images.push(InlineImage {
            content_id: content_id.clone(),
            filename: format!("image{number:03}.{extension}"),
            mime_type: mime.to_string(),
            data,
        });
        Some(format!("cid:{content_id}"))
    });
    (rewritten, images)
}

/// Give every `<img>` sized by `width` / `height` attributes the same size
/// as inline CSS too.
///
/// A signature exported from Outlook sizes its icons with attributes alone.
/// Some mail clients drop those when they show or quote the message, and the
/// image falls back to the size of its file: a 12px icon comes back 30px
/// wide and pushes the text beside it onto a second line. A client that
/// drops one of the two forms usually keeps the other. Sizes already set in
/// `style`, and percentages, are left alone.
pub fn pin_image_sizes(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0;
    while let Some(tag) = lower[cursor..].find("<img").map(|i| cursor + i) {
        let attributes_start = tag + 4;
        let tag_end = lower[tag..].find('>').map_or(html.len(), |i| tag + i);
        let attributes = attributes_start..tag_end;
        let style = attribute_value(&lower, attributes.clone(), "style");
        let declared: Vec<&str> = style
            .clone()
            .map(|range| {
                lower[range]
                    .split(';')
                    .filter_map(|declaration| declaration.split_once(':'))
                    .map(|(property, _)| property.trim())
                    .collect()
            })
            .unwrap_or_default();
        let missing: Vec<String> = ["width", "height"]
            .into_iter()
            .filter(|name| !declared.contains(name))
            .filter_map(|name| {
                let value = attribute_value(&lower, attributes.clone(), name)?;
                Some(format!("{name}:{}px", pixel_length(&html[value])?))
            })
            .collect();
        if missing.is_empty() {
            out.push_str(&html[cursor..tag_end]);
            cursor = tag_end;
            continue;
        }
        let sizes = missing.join(";");
        match style {
            Some(range) => {
                out.push_str(&html[cursor..range.end]);
                let existing = html[range.clone()].trim_end();
                if !existing.is_empty() && !existing.ends_with(';') {
                    out.push(';');
                }
                out.push_str(&sizes);
                cursor = range.end;
            }
            None => {
                out.push_str(&html[cursor..attributes_start]);
                out.push_str(&format!(" style=\"{sizes}\""));
                cursor = attributes_start;
            }
        }
    }
    out.push_str(&html[cursor..]);
    out
}

/// Where the value of attribute `name` sits in a tag, quotes excluded.
/// `lower` is the ASCII-lowercased document and `attributes` the part of the
/// tag after its name.
fn attribute_value(
    lower: &str,
    attributes: std::ops::Range<usize>,
    name: &str,
) -> Option<std::ops::Range<usize>> {
    let pattern = format!("{name}=");
    let mut from = attributes.start;
    while let Some(found) = lower[from..attributes.end].find(&pattern).map(|i| from + i) {
        let value_start = found + pattern.len();
        // `width=` must be an attribute of its own, not the tail of
        // `data-width=`.
        if !lower[..found].ends_with(|c: char| c.is_ascii_whitespace()) {
            from = value_start;
            continue;
        }
        let quote = lower[value_start..attributes.end]
            .chars()
            .next()
            .filter(|c| *c == '"' || *c == '\'');
        return Some(match quote {
            Some(quote) => {
                let start = value_start + 1;
                let end = lower[start..attributes.end]
                    .find(quote)
                    .map_or(attributes.end, |i| start + i);
                start..end
            }
            None => {
                let end = lower[value_start..attributes.end]
                    .find(|c: char| c.is_whitespace() || c == '/')
                    .map_or(attributes.end, |i| value_start + i);
                value_start..end
            }
        });
    }
    None
}

/// A `width` / `height` attribute value as whole pixels. Percentages and
/// anything else that is not a pixel count give `None`.
fn pixel_length(value: &str) -> Option<u32> {
    let value = value.trim();
    let digits = value.strip_suffix("px").unwrap_or(value).trim();
    digits.parse::<u32>().ok().filter(|pixels| *pixels > 0)
}

/// Call `replace` for the `src` of every `<img>`; a `Some` value becomes the
/// new source.
pub fn rewrite_img_sources(html: &str, mut replace: impl FnMut(&str) -> Option<String>) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0;
    while let Some(tag) = lower[cursor..].find("<img").map(|i| cursor + i) {
        let tag_end = lower[tag..].find('>').map_or(html.len(), |i| tag + i);
        let Some(attr) = lower[tag..tag_end].find("src=").map(|i| tag + i + 4) else {
            out.push_str(&html[cursor..tag_end]);
            cursor = tag_end;
            continue;
        };
        let quote = html[attr..]
            .chars()
            .next()
            .filter(|c| *c == '"' || *c == '\'');
        let (value_start, value_end) = match quote {
            Some(q) => {
                let start = attr + 1;
                let end = html[start..tag_end].find(q).map_or(tag_end, |i| start + i);
                (start, end)
            }
            None => {
                let end = html[attr..tag_end]
                    .find(|c: char| c.is_whitespace() || c == '/')
                    .map_or(tag_end, |i| attr + i);
                (attr, end)
            }
        };
        out.push_str(&html[cursor..value_start]);
        let value = html_unescape(&html[value_start..value_end]);
        match replace(&value) {
            Some(new) => out.push_str(&new),
            None => out.push_str(&html[value_start..value_end]),
        }
        cursor = value_end;
    }
    out.push_str(&html[cursor..]);
    out
}

fn html_unescape(value: &str) -> String {
    value.replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The eight bytes every PNG file starts with.
    const PNG_START: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

    #[test]
    fn data_that_is_no_image_is_not_sent_as_a_part() {
        // "MZ", the start of a Windows program, under an image type and
        // under its own.
        let html = "<img src=\"data:image/png;base64,TVqQAAMAAAA=\">\
            <img src=\"data:application/x-msdownload;base64,TVqQAAMAAAA=\">";
        let (rewritten, images) = extract_data_images(html, "mail1");
        assert_eq!(rewritten, html);
        assert!(images.is_empty());

        // A real image keeps the type its bytes give, whatever it is called.
        let html = "<img src=\"data:application/x-msdownload;base64,iVBORw0KGgo=\">";
        let (_, images) = extract_data_images(html, "mail1");
        assert_eq!(images[0].mime_type, "image/png");
        assert!(images[0].filename.ends_with(".png"));
    }

    #[test]
    fn only_a_newsletter_gets_the_fluid_email_wrapper() {
        let visual = r#"<!--courly-layout-v1--><div class="courly-newsletter">Hello</div>"#;
        let sent = outgoing_html(visual, Some("Signed"), MailFont::FALLBACK, None);
        assert!(sent.contains("max-width:640px"));
        assert!(sent.contains(r#"width="640""#));
        assert!(sent.contains("</table>"));
        assert!(!sent.contains("<!--courly-layout"));
        assert!(sent.rfind("</table>") < sent.find("Signed"));
        let simple = outgoing_html(
            "<!--courly-layout-v1--><p>Hi</p>",
            None,
            MailFont::FALLBACK,
            None,
        );
        assert!(!simple.contains("<table"));
    }

    #[cfg(feature = "widget")]
    #[test]
    fn send_webp_as_a_compatible_cid_without_changing_the_template() {
        use image::{DynamicImage, ImageFormat};
        for (photo, mime) in [
            (DynamicImage::new_rgb8(5, 6), "image/jpeg"),
            (DynamicImage::new_rgba8(5, 6), "image/png"),
        ] {
            let mut webp = std::io::Cursor::new(Vec::new());
            photo
                .write_to(&mut webp, ImageFormat::WebP)
                .expect("fixture");
            let payload = base64::engine::general_purpose::STANDARD.encode(webp.get_ref());
            let original = format!(r#"<img alt="Sea" src="data:image/webp;base64,{payload}">"#);
            let (html, images) = extract_data_images(&original, "mail");
            assert!(html.contains("cid:image001.mail@courly"));
            assert!(original.contains("data:image/webp"));
            assert_eq!(images[0].mime_type, mime);
            assert_eq!(image_mime(&images[0].data), Some(mime));
        }
    }

    #[test]
    fn data_images_become_inline_parts() {
        let html = "<p>A</p><img alt=x src=\"data:image/png;base64,iVBORw0KGgo=\"><IMG SRC='data:image/gif;base64,R0lGODlh'>";
        let (rewritten, images) = extract_data_images(html, "mail1");
        assert_eq!(
            rewritten,
            "<p>A</p><img alt=x src=\"cid:image001.mail1@courly\"><IMG SRC='cid:image002.mail1@courly'>"
        );
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].content_id, "image001.mail1@courly");
        // Another mail of the same conversation names its images differently.
        let (_, others) = extract_data_images(html, "mail2");
        assert_ne!(others[0].content_id, images[0].content_id);
        assert_eq!(images[0].mime_type, "image/png");
        assert_eq!(images[0].data, PNG_START);
        assert_eq!(images[1].mime_type, "image/gif");
    }

    #[test]
    fn a_table_loses_the_width_a_mail_client_measured() {
        let html = r#"<table cellpadding="0" style="border-collapse: collapse; width: 519.921875px; color: red"><tr><td style="width: 150pt"><img src="a.png"></td></tr></table><TABLE WIDTH="301.5" border="0"><tr><td>b</td></tr></TABLE>"#;
        assert_eq!(
            free_measured_table_widths(html),
            r#"<table cellpadding="0" style="border-collapse: collapse;  color: red"><tr><td style="width: 150pt"><img src="a.png"></td></tr></table><TABLE border="0"><tr><td>b</td></tr></TABLE>"#
        );
    }

    #[test]
    fn a_cell_holding_text_loses_the_width_its_text_measured() {
        let html = r#"<table><tr><td style="width: 150pt"><img src="a.png"></td><td style="width: 226.984375px"><table><tr><td style="width: 225pt; padding: 0"><span>Chemin, 20260</span></td></tr><tr><td width="61.5pt">&nbsp;<b>x</b></td></tr><tr><td style="width: 12pt">&nbsp;</td></tr></table></td></tr></table>"#;
        assert_eq!(
            free_measured_table_widths(html),
            r#"<table><tr><td style="width: 150pt"><img src="a.png"></td><td style=""><table><tr><td style=" padding: 0"><span>Chemin, 20260</span></td></tr><tr><td>&nbsp;<b>x</b></td></tr><tr><td style="width: 12pt">&nbsp;</td></tr></table></td></tr></table>"#
        );
    }

    #[test]
    fn a_width_somebody_chose_is_kept() {
        for html in [
            r#"<table style="width: 520px"><tr><td>a</td></tr></table>"#,
            r#"<table width="100%" style="max-width: 600.5px"><tr><td>a</td></tr></table>"#,
            r#"<table width="520.0"><tr><td>a</td></tr></table>"#,
            r#"<table style="border-width: 0.5px"><tr><td style="width: 12px">a</td></tr></table>"#,
            "<p>no table</p>",
        ] {
            assert_eq!(free_measured_table_widths(html), html);
        }
    }

    #[test]
    fn sent_headings_match_the_editor_and_keep_explicit_sizes() {
        let html = r#"<h1>Title</h1><h2 style="text-align:right">Subtitle</h2><h3>Section</h3><h1 style="font-size:12px">Custom</h1>"#;
        let sent = mail_paragraphs(html);
        assert_eq!(
            sent,
            r#"<h1 style="font-size:18pt">Title</h1><h2 style="font-size:16pt;text-align:right">Subtitle</h2><h3 style="font-size:14pt">Section</h3><h1 style="font-size:12px">Custom</h1>"#
        );
        assert_eq!(mail_paragraphs(&sent), sent);
    }

    #[test]
    fn paragraphs_are_sent_without_margins_and_empty_ones_keep_their_line() {
        let html = r#"<p>Bonjour,</p><p></p><p style="text-align:center">Merci.</p><pre>x</pre><p style="margin:0 0 4px">kept</p>"#;
        let sent = mail_paragraphs(html);
        assert_eq!(
            sent,
            r#"<p style="margin:0">Bonjour,</p><p style="margin:0"><br></p><p style="margin:0;text-align:center">Merci.</p><pre>x</pre><p style="margin:0 0 4px">kept</p>"#
        );
        assert_eq!(mail_paragraphs(&sent), sent);
        assert_eq!(
            mail_paragraphs("<div>no paragraph</div>"),
            "<div>no paragraph</div>"
        );
    }

    #[test]
    fn the_blank_lines_a_signature_starts_with_keep_their_height() {
        // The start of a signature laid out by Outlook: three blank lines
        // in its outer cell, then the closing line in a table of its own.
        let html = r#"<table><tr><td style="padding: 0cm;"><p style="margin:0"></p><p style="margin:0"></p><P style="margin:0"></P><table><tr><td><p style="margin:0">Bien cordialement</p></td></tr></table></td></tr></table><pre></pre>"#;
        let kept = keep_blank_lines(html);
        assert_eq!(
            kept,
            r#"<table><tr><td style="padding: 0cm;"><p style="margin:0"><br></p><p style="margin:0"><br></p><P style="margin:0"><br></P><table><tr><td><p style="margin:0">Bien cordialement</p></td></tr></table></td></tr></table><pre></pre>"#
        );
        // Done twice, nothing more changes.
        assert_eq!(keep_blank_lines(&kept), kept);
    }

    #[test]
    fn links_lose_their_default_underline_once() {
        let html = r#"<a href="tel:+33600000000">call</a> <A HREF='https://example.com' style='color:#333'>site</A> <abbr>x</abbr> <a href="https://example.com/b" style="text-decoration:underline">kept</a>"#;
        let plain = plain_links(html);
        assert_eq!(
            plain,
            r#"<a href="tel:+33600000000" style="text-decoration:none">call</a> <A HREF='https://example.com' style='text-decoration:none;color:#333'>site</A> <abbr>x</abbr> <a href="https://example.com/b" style="text-decoration:underline">kept</a>"#
        );
        assert_eq!(plain_links(&plain), plain);
        assert_eq!(plain_links("<p>no link</p>"), "<p>no link</p>");
    }

    #[test]
    fn inline_images_are_embedded_and_unknown_ones_left_alone() {
        let png = b"\x89PNG\r\n\x1a\nrest";
        let html = r#"<img src="cid:logo@x"><img src="cid:gone@x"><img src="cid:text@x"><img src="https://x/a.png">"#;
        let embedded = embed_inline_images(html, |content_id| match content_id {
            "logo@x" => Some(png.as_slice()),
            "text@x" => Some(b"not an image".as_slice()),
            _ => None,
        });
        assert!(embedded.starts_with(r#"<img src="data:image/png;base64,"#));
        assert!(embedded.contains(r#"<img src="cid:gone@x">"#));
        assert!(embedded.contains(r#"<img src="cid:text@x">"#));
        assert!(embedded.contains(r#"<img src="https://x/a.png">"#));

        // What is embedded is sent as a part of the reply.
        let (sent, parts) = extract_data_images(&embedded, "mail1");
        assert!(sent.starts_with(r#"<img src="cid:image001.mail1@courly">"#));
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].data, png);
    }

    #[test]
    fn only_cid_sources_name_a_content_id() {
        assert_eq!(content_id_of("cid:logo@mail"), Some("logo@mail"));
        assert_eq!(content_id_of("data:image/png;base64,AA"), None);
        assert_eq!(content_id_of("c"), None);
    }

    #[test]
    fn attribute_sizes_are_repeated_as_inline_css() {
        let html = "<p><img alt=\"icon\" width=\"12\" height=\"12\" src=\"cid:a@courly\"> Tel</p>";
        assert_eq!(
            pin_image_sizes(html),
            "<p><img style=\"width:12px;height:12px\" alt=\"icon\" width=\"12\" height=\"12\" \
             src=\"cid:a@courly\"> Tel</p>"
        );
    }

    #[test]
    fn an_existing_style_gains_only_the_missing_sizes() {
        let html = "<img width=20 height='16' style=\"border:0; width:24px\" src=x>";
        assert_eq!(
            pin_image_sizes(html),
            "<img width=20 height='16' style=\"border:0; width:24px;height:16px\" src=x>"
        );
    }

    #[test]
    fn images_already_sized_or_sized_in_percent_are_left_alone() {
        for html in [
            "<img src=x>",
            "<img width=\"100%\" src=x>",
            "<img style=\"width:12px;height:12px\" width=\"12\" height=\"12\" src=x>",
            "<img data-width=\"40\" style=\"max-width:100%\" src=x>",
        ] {
            assert_eq!(pin_image_sizes(html), html);
        }
    }

    #[test]
    fn img_without_src_is_copied() {
        let html = "<img alt=x><p>t</p>";
        assert_eq!(extract_data_images(html, "mail1").0, html);
    }

    #[test]
    fn a_draft_splits_back_into_what_was_joined() {
        let joined = join_draft("<p>Hi</p>", Some("<p>Ann</p>"), Some("<p>quoted</p>"));
        assert_eq!(
            split_draft(&joined),
            DraftSections {
                editor_html: "<p>Hi</p>",
                signature: Some("<p>Ann</p>"),
                quote: Some("<p>quoted</p>"),
            }
        );
        let legacy = format!("<p>Reply</p>{LEGACY_SIGNATURE_MARKER}<p>Camille</p>{QUOTE_MARKER} ");
        let sections = split_draft(&legacy);
        assert_eq!(sections.signature, Some("<p>Camille</p>"));
        assert_eq!(sections.quote, None);
    }

    #[test]
    fn a_sent_message_keeps_its_signature_apart_in_the_mail_font() {
        let font = MailFont::FALLBACK;
        let sent = outgoing_html("<p>Hi</p>", Some("<p>Ann</p>"), font, Some("<p>q</p>"));
        assert_eq!(
            sent,
            format!(
                "<div style=\"font-family:{};font-size:13pt\"><p style=\"margin:0\">Hi</p>\
                 {SIGNATURE_GAP}<div id=\"Signature\"><p>Ann</p></div></div><br><p>q</p>",
                font.family.css()
            )
        );
    }
}
