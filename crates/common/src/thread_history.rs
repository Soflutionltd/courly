//! Hide only trailing history that is already represented by earlier cards.
//! Keep originals untouched for replies, forwarding and storage.

use std::sync::LazyLock;

use regex::Regex;

static START_BODY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<body\b[^>]*>").expect("HTML body"));
static IMAGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<img\b").expect("inline image"));

static HTML_BOUNDARY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?ix)
        <hr\b[^>]*>\s*(?:<div\b[^>]*>\s*)?(?:<font\b[^>]*>\s*)?<(?:b|strong)\b[^>]*>\s*(?:de|from)\s*:
        | <(?:div|p)\b[^>]*(?:divrplyfwdmsg|mail-editor-reference-message-container|gmail_quote|yahoo_quoted|border-top\s*:\s*solid)[^>]*>
        | <blockquote\b[^>]*\btype\s*=\s*["']?cite\b[^>]*>
    "#).expect("mail history markers")
});
static TEXT_BOUNDARY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^(?:_{5,}\s*|----+\s*(?:original message|message d['’]origine)\s*----+\s*)?(?:(?:from|de)\s*:|on .+ wrote\s*:|le .+ a écrit\s*:|(?:>[^\r\n]*(?:\r?\n|$))+)").expect("plain history markers")
});
// Outlook may wrap an already matched Gmail quote in a separate header.
static OUTLOOK_HEADER_ONLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?ix)^
        (?:<hr\b[^>]*>\s*)?(?:<div\b[^>]*>\s*)?(?:<font\b[^>]*>\s*)?
        <(?:b|strong)\b[^>]*>\s*(?:de|from)\s*:\s*</(?:b|strong)>(?:[^<]|</?(?:a|span|font)\b[^>]*>)*
        <br\b[^>]*>\s*<(?:b|strong)>\s*(?:envoyé|sent)\s*:\s*</(?:b|strong)>(?:[^<]|</?(?:a|span|font)\b[^>]*>)*
        <br\b[^>]*>\s*<(?:b|strong)>\s*(?:à|to)\s*:\s*</(?:b|strong)>(?:[^<]|</?(?:a|span|font)\b[^>]*>)*
        <br\b[^>]*>\s*<(?:b|strong)>\s*(?:objet|subject)\s*:\s*</(?:b|strong)>[^<]*
        (?:\s|&nbsp;|</?(?:font|div|br|span|p)\b[^>]*>)*$
    ",
    )
    .expect("isolated Outlook attribution")
});
static TRAILING_RULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<hr\b[^>]*>\s*$").expect("history divider"));

fn comparable(body: &str, html: bool) -> String {
    let text = if html {
        let visible = START_BODY.find(body).map_or(body, |tag| &body[tag.end()..]);
        db::db::queries_extra::html_to_plain_text(visible)
            .replace("&nbsp;", " ")
            .replace("&#160;", " ")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&amp;", "&")
    } else {
        body.lines()
            .map(|line| line.trim_start_matches('>'))
            .collect::<Vec<_>>()
            .join("\n")
    };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn attribution(header: &str) -> bool {
    if header.trim().is_empty() {
        return true;
    }
    if header.len() > 1500 {
        return false;
    }
    let normalized: String = header
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    let normalized = normalized
        .strip_prefix("originalmessage")
        .or_else(|| normalized.strip_prefix("messagedorigine"))
        .unwrap_or(&normalized);
    (normalized.starts_with("de") && normalized.contains("envoy") && normalized.contains("objet"))
        || (normalized.starts_with("from")
            && normalized.contains("sent")
            && normalized.contains("subject"))
        || (normalized.starts_with("on") && normalized.ends_with("wrote"))
        || (normalized.starts_with("le") && normalized.ends_with("aécrit"))
}

#[derive(Default)]
pub struct ThreadHistory {
    earlier: Vec<String>,
}

impl ThreadHistory {
    /// Call in chronological order. A divider alone never proves duplication.
    pub fn visible<'a>(&mut self, body: &'a str, html: bool) -> &'a str {
        let boundary = if html {
            &*HTML_BOUNDARY
        } else {
            &*TEXT_BOUNDARY
        };
        let mut end = body.len();
        if !self.earlier.is_empty() {
            let starts: Vec<_> = boundary.find_iter(body).map(|item| item.start()).collect();
            for start in starts.into_iter().rev().take(64) {
                if start >= end {
                    continue;
                }
                let candidate = comparable(&body[start..end], html);
                if candidate.is_empty() {
                    continue;
                }
                let matched = self.earlier.iter().rev().any(|prior| {
                    candidate.strip_suffix(prior).is_some_and(|header| {
                        (header.is_empty()
                            || header.ends_with(char::is_whitespace)
                            || header.ends_with(':'))
                            && attribution(header)
                    })
                });
                // A plain attribution may precede a separate run of quoted lines.
                let orphan = end < body.len()
                    && if html {
                        let fragment = &body[start..end];
                        candidate.len() <= 1500
                            && !IMAGE.is_match(fragment)
                            && OUTLOOK_HEADER_ONLY.is_match(fragment)
                    } else {
                        attribution(&candidate)
                    };
                if !matched && !orphan {
                    break;
                }
                end = start;
            }
        }
        let mut visible = &body[..end];
        if html && end != body.len() {
            if let Some(rule) = TRAILING_RULE.find(visible) {
                visible = &visible[..rule.start()];
            }
        }
        let words = comparable(visible, html);
        if words.is_empty() {
            return if html && IMAGE.is_match(visible) {
                visible
            } else {
                body
            };
        }
        self.earlier.push(words);
        visible
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_redundant_history_disappears() {
        let mut history = ThreadHistory::default();
        let original = "<p>Réunion vendredi ?</p>";
        assert_eq!(history.visible(original, true), original);
        let first = format!(
            r#"<hr style="border-top:1px solid"><div id="divRplyFwdMsg"><font><b>De :</b> A<br>Envoyé : lundi<br>À : B<br>Objet : Projet</font></div>{original}"#
        );
        let reply = "<p>Oui à dix heures.</p><div>Signature</div>";
        assert_eq!(history.visible(&format!("{reply}{first}"), true), reply);
        let latest = format!(
            r#"<p>Merci</p><hr><div id="x_divRplyFwdMsg">From: B<br>Sent: Monday<br>To: A<br>Subject: Project</div>{reply}{first}"#
        );
        assert_eq!(history.visible(&latest, true), "<p>Merci</p>");
        for message in [
            "<p>Intro</p><hr><p>Unrelated paragraph</p>",
            "<p>Intro</p><div class='gmail_quote'>Unseen message</div>",
            "<p>Intro</p><blockquote type='cite'>Merci</blockquote><p>My answer</p>",
        ] {
            assert_eq!(history.visible(message, true), message);
        }
    }

    #[test]
    fn nested_forward_does_not_leave_an_outlook_header() {
        let mut history = ThreadHistory::default();
        let original = r#"<div class="gmail_quote">Forwarded message<br>Quarterly report</div>"#;
        history.visible(original, true);
        let reply = r#"<p>Thanks</p><hr><div>Signature</div>"#;
        let header = r#"<hr><div id="divRplyFwdMsg"><font><b>De :</b> A<br><b>Envoyé :</b> lundi<br><b>À :</b> B<br><b>Objet :</b> Fwd: Report</font><div>&nbsp;</div></div>"#;
        let message = format!("{reply}{header}{original}");
        assert_eq!(history.visible(&message, true), reply);
        let extra = format!("{reply}{header}<p>New information</p>");
        assert_eq!(history.visible(&format!("{extra}{original}"), true), extra);
        let custom = header.replace("lundi", "lundi<br>Keep this line");
        let custom_reply = format!("{reply}{custom}");
        assert_eq!(
            history.visible(&format!("{custom_reply}{original}"), true),
            custom_reply
        );
        let unseen = format!("{reply}{header}<div class='gmail_quote'>Unseen report</div>");
        assert_eq!(history.visible(&unseen, true), unseen);
    }

    #[test]
    fn amounts_and_image_only_replies_are_preserved() {
        let mut history = ThreadHistory::default();
        history.visible("Total : 1,50 €", false);
        let changed = r#"<p>Intro</p><div class="gmail_quote">Total : 150 €</div>"#;
        assert_eq!(history.visible(changed, true), changed);
        let photo = r#"<img src="cid:image">"#;
        assert_eq!(
            history.visible(
                &format!(r#"{photo}<blockquote type="cite">Total : 1,50 €</blockquote>"#),
                true
            ),
            photo
        );
        let outlook = "Thanks\n-----Original Message-----\nFrom: A\nSent: Monday\nSubject: Total\nTotal : 1,50 €";
        assert_eq!(history.visible(outlook, false).trim(), "Thanks");
    }

    #[test]
    fn plain_text_and_gmail_preserve_the_new_reply() {
        let mut history = ThreadHistory::default();
        history.visible("Original text", false);
        assert_eq!(
            history
                .visible("Answer\nOn Monday A wrote:\n> Original text", false)
                .trim(),
            "Answer"
        );
        assert_eq!(history.visible("<p>Yes</p><div class='gmail_quote'>On Monday B wrote:<blockquote>Answer</blockquote></div>", true), "<p>Yes</p>");
    }
}
