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
    pub(super) fn remember(&mut self, html: &str) {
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
        let mut remaining = text_runs.into_iter().map(|(_, text)| text);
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
            let text = remaining.find(|text| text.trim() == was.trim())?;
            let start = text.as_ptr() as usize - source.html.as_ptr() as usize + text.find(was)?;
            let end = start + was.len();
            output.push_str(&source.html[position..start]);
            output.push_str(now);
            position = end;
            changed |= now != was;
        }
        if !changed {
            return None;
        }
        output.push_str(&source.html[position..]);
        Some(output)
    }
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
