//! Preserve the layout around editable text. Only reuse the original markup
//! if the editor projection still matches it. Never replay a deleted block.
use super::EditorState;
use crate::html_serialize::to_html;
pub const MARK: &str = "<!--courly-layout-v1-->";
#[derive(Clone, Debug)]
pub(super) struct Source {
    html: String,
    projected: String,
}
impl EditorState {
    pub fn from_template(html: &str) -> Self {
        let mut state = Self::from_html(html);
        state.remember(html);
        state
    }
    /// Project a text fragment without the graphical styling of a link button.
    /// Keep its original HTML for text changes and for unmodified round trips.
    pub fn from_text_fragment(html: &str) -> Self {
        let mut state = Self::from_html(html);
        for block in &mut state.document.blocks {
            if let Some(runs) = std::sync::Arc::make_mut(block).runs_mut() {
                for run in runs {
                    if run.link.is_some() && run.format.background.is_some() {
                        run.format.background = None;
                        run.format.color = None;
                    }
                }
            }
        }
        state.remember(html);
        state
    }
    pub(super) fn remember(&mut self, html: &str) {
        // Edits normalize their dirty blocks. Normalize the baseline too, so
        // merging equal styles on either side of a line break is not an edit.
        crate::normalize::normalize(&mut self.document);
        self.source = Some(Source {
            html: html.strip_prefix(MARK).unwrap_or(html).to_owned(),
            projected: to_html(&self.document),
        });
    }
    pub fn insert_template(&mut self, html: &str) {
        let before = self.to_html();
        let empty = self.document.block_count() == 1
            && self
                .document
                .block(0)
                .is_some_and(|b| matches!(b, crate::Block::Paragraph { .. }) && b.char_len() == 0);
        let at_end = self.selection.is_collapsed()
            && self.selection.focus.block_index + 1 == self.document.block_count()
            && self
                .document
                .block(self.selection.focus.block_index)
                .is_some_and(|b| b.char_len() == self.selection.focus.offset);
        let at_start =
            self.selection.is_collapsed() && self.selection.focus == crate::DocPosition::zero();
        self.insert_html(html);
        let fragment = html.strip_prefix(MARK).unwrap_or(html);
        let previous = before.strip_prefix(MARK).unwrap_or(&before);
        if empty {
            self.remember(fragment);
        } else if at_end {
            self.remember(&format!("{previous}{fragment}"));
        } else if at_start {
            self.remember(&format!("{fragment}{previous}"));
        }
    }
    pub(super) fn restore_source(&self, current: &str) -> Option<String> {
        let source = self.source.as_ref()?;
        if current == source.projected {
            return Some(format!("{MARK}{}", source.html));
        }
        let old = runs(&source.projected)?;
        let new = runs(current)?;
        if old.len() != new.len() {
            return None;
        }
        let text_runs = runs(&source.html)?;
        let mut remaining = text_runs.as_slice();
        let mut verify_projection = false;
        let mut position = 0;
        let mut output = MARK.to_owned();
        let mut changed = false;
        for ((prefix, was), (next, now)) in old.into_iter().zip(new) {
            if prefix != next {
                return None;
            }
            if was.trim().is_empty() {
                if was != now {
                    return None;
                }
                continue;
            }
            // Adjacent runs in a masthead can coalesce in the native editor.
            // Never discard an untouched layout because that heading is not
            // present verbatim. Check the entire projection after remapping.
            let Some((index, count)) = matching_runs(remaining, was) else {
                if was != now {
                    return None;
                }
                verify_projection = true;
                continue;
            };
            let matched = &remaining[index..index + count];
            remaining = &remaining[index + count..];
            verify_projection |= count > 1;
            if was == now {
                continue;
            }
            // Update only the run containing the changed text. Do not
            // flatten the intervening markup or split a UTF-8 character.
            let (mut leading, mut trailing) = ("", was);
            let mut replacement = None;
            for &(_, text) in matched {
                let part = if count == 1 { was } else { text };
                let rest = trailing.strip_prefix(part)?;
                if let Some(value) = now.strip_prefix(leading).and_then(|v| v.strip_suffix(rest)) {
                    replacement = Some((text, part, value));
                    break;
                }
                trailing = rest;
                leading = &was[..was.len() - rest.len()];
            }
            let (text, part, value) = replacement?;
            let start = text.as_ptr() as usize - source.html.as_ptr() as usize + text.find(part)?;
            output.push_str(&source.html[position..start]);
            output.push_str(value);
            position = start + part.len();
            changed = true;
        }
        if !changed {
            return None;
        }
        output.push_str(&source.html[position..]);
        if verify_projection {
            let mut rebuilt = crate::html_parse::from_html(&output[MARK.len()..]);
            crate::normalize::normalize(&mut rebuilt);
            if to_html(&rebuilt) != current {
                return None;
            }
        }
        Some(output)
    }
}
fn matching_runs(parts: &[(&str, &str)], projected: &str) -> Option<(usize, usize)> {
    for (start, &(_, first)) in parts.iter().enumerate() {
        if first.trim() == projected.trim() {
            return Some((start, 1));
        }
        if first.is_empty() || !projected.starts_with(first) {
            continue;
        }
        let mut rest = &projected[first.len()..];
        for (offset, &(_, next)) in parts[start + 1..].iter().enumerate() {
            let Some(tail) = rest.strip_prefix(next) else {
                break;
            };
            if tail.is_empty() {
                return Some((start, offset + 2));
            }
            rest = tail;
        }
    }
    None
}

fn runs(mut html: &str) -> Option<Vec<(&str, &str)>> {
    let mut parts = vec![];
    while !html.is_empty() {
        let start = html;
        while html.starts_with('<') {
            if html.starts_with("<!--") {
                html = &html[html.find("-->")? + 3..];
                continue;
            }
            let mut quoted = None;
            let end = html.char_indices().find_map(|(i, c)| {
                if quoted == Some(c) {
                    quoted = None;
                } else if quoted.is_none() {
                    match c {
                        '\'' | '"' => quoted = Some(c),
                        '>' => return Some(i),
                        _ => {}
                    }
                }
                None
            })?;
            html = &html[end + 1..];
        }
        let prefix = &start[..start.len() - html.len()];
        let at = html.find('<').unwrap_or(html.len());
        parts.push((prefix, &html[..at]));
        html = &html[at..];
    }
    Some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edit_an_azur_newsletter_with_a_split_masthead_and_gallery() {
        let template = concat!(
            r#"<div class="courly-newsletter" style="font:bold 30px Georgia;color:#142f53;padding:16px 32px">Rivages <span style="float:right;font:11px Arial;letter-spacing:2px;padding:12px 0">NEWSLETTER / N° 08</span></div>"#,
            r#"<div><img width="640" style="width:100%;max-width:100%;height:auto;display:block;border:0" alt="Bay" src="https://example.test/sea.png"></div>"#,
            r#"<h1 style="margin:0;padding:24px 12px 12px;text-align:center;color:#102b48;font:46px Georgia">Summer</h1>"#,
            r#"<p style="margin:0;padding:14px 46px 16px;text-align:center;font-size:16px;line-height:1.65;color:#34465c">Hello Alex,<br>Enjoy the coast.</p>"#,
            r#"<div style="padding:21px 16px 26px;text-align:center"><a style="display:inline-block;padding:17px 26px;background-color:#126ae7;color:#fff;text-decoration:none;border-radius:32px" href="https://example.test/">The guide　→</a></div>"#,
            r#"<table role="presentation" width="100%" cellspacing="0" border="0" cellpadding="8" style="width:100%;padding:0 20px;table-layout:fixed"><tbody><tr><td width="50%"><img width="284" style="width:100%;height:auto" src="https://example.test/sunset.png" alt="Sunset"><p><b>Golden hour</b></p></td></tr></tbody></table>"#
        );
        for (start, original, replacement) in
            [(0, "Rivages", "Évasion"), (8, "NEWSLETTER", "JOURNAL")]
        {
            let mut masthead = EditorState::from_template(template);
            assert!(masthead.replace_range(
                0,
                start..start + original.chars().count(),
                replacement
            ));
            assert_eq!(
                masthead.to_html(),
                format!("{MARK}{}", template.replace(original, replacement))
            );
        }
        let mut combined = EditorState::from_template(template);
        assert!(combined.replace_range(0, 0..7, "Côte & mer"));
        assert!(combined.replace_range(0, 11..21, "ÉDITION"));
        let expected = template
            .replace("Rivages", "Côte &amp; mer")
            .replace("NEWSLETTER", "ÉDITION");
        assert_eq!(combined.to_html(), format!("{MARK}{expected}"));

        let mut editor = EditorState::from_template(template);
        let index = editor
            .document
            .blocks
            .iter()
            .position(|block| block.flattened_text().starts_with("Hello Alex,"))
            .expect("editable greeting");
        assert!(editor.replace_range(index, 6..10, "Chloé & Sam"));
        let edited = editor.to_html();
        assert_eq!(
            edited,
            format!("{MARK}{}", template.replace("Alex", "Chloé &amp; Sam"))
        );
        let reopened = EditorState::from_template(&edited);
        assert_eq!(reopened.to_html(), edited);
    }

    #[test]
    fn edit_a_newsletter_after_inserting_into_an_empty_draft() {
        let template = r#"<div><img width="640" style="width:100%" src="https://example.test/sea.png" alt="Sea"></div><h1>Summer</h1><p style="color:#334455">Hello Alex</p><p><a href="https://example.test/visit">Read more</a></p>"#;
        let mut editor = EditorState::from_html("<p></p>");
        editor.insert_template(template);
        let index = editor
            .document
            .blocks
            .iter()
            .position(|block| block.flattened_text() == "Hello Alex")
            .expect("editable paragraph");
        assert!(editor.replace_range(index, 6..10, "Chloé & Sam"));
        let edited = editor.to_html();
        assert_eq!(
            edited,
            format!("{MARK}{}", template.replace("Alex", "Chloé &amp; Sam"))
        );
        let reopened = EditorState::from_template(&edited);
        assert_eq!(reopened.to_html(), edited);
    }

    #[test]
    fn keeps_layout_when_renaming_a_guest() {
        let html = "<div style='padding:14px'><p>Bonjour Alex</p></div>";
        let mut editor = EditorState::from_template(html);
        assert_eq!(editor.to_html(), format!("{MARK}{html}"));
        editor.document = crate::html_parse::from_html("<p>Bonjour Lise</p>");
        assert_eq!(
            editor.to_html(),
            format!("{MARK}{}", html.replace("Alex", "Lise"))
        );
        editor.document = crate::Document::new();
        assert!(!editor.to_html().contains("Alex"));
    }
}
