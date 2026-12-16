//! A text-only editing surface. Layout markup stays in the source, outside
//! the editable ranges, including when a selection spans multiple cells.
use super::document;
use rte::{Block, Document, EditorState};
use std::{ops::Range, sync::Arc};

struct Part {
    source: Range<usize>,
    blocks: Range<usize>,
}

pub(super) struct Layout {
    source: Arc<str>,
    parts: Vec<Part>,
    original: Document,
    previous: Document,
    owners: Vec<usize>,
}

fn button_link(node: &document::Node) -> bool {
    node.tag == "a"
        && ["background-color", "background", "border-radius", "padding"]
            .iter()
            .any(|key| !node.css(key).is_empty())
}

// A button is one anchor in the email even if bold/italic divides its
// displayed label into several runs. Keep the original URL and decoration.
fn button_html(source: &str, blocks: &[Arc<Block>]) -> Option<String> {
    let [block] = blocks else { return None };
    let runs = block.runs()?;
    let button = document::nodes(source).into_iter().find(button_link)?;
    if runs.is_empty()
        || !runs
            .iter()
            .all(|run| run.link.as_deref() == Some(button.attr("href")))
    {
        return None;
    }
    let mut label = runs.to_vec();
    for run in &mut label {
        run.link = None;
    }
    let mut output = source.to_owned();
    output.replace_range(button.inner, &rte::html_serialize::inline_html(&label));
    Some(output)
}

fn ranges(html: &str) -> Vec<Range<usize>> {
    let nodes = document::nodes(html);
    let graphics: Vec<_> = nodes
        .iter()
        .filter(|node| matches!(node.tag.as_str(), "img" | "hr" | "table"))
        .map(|node| node.open.start)
        .collect();
    if graphics.is_empty() && !nodes.iter().any(button_link) {
        return std::iter::once(0..html.len()).collect();
    }
    let mut boundaries = vec![0, html.len()];
    let mut protected = Vec::new();
    for node in &nodes {
        let start = graphics.partition_point(|pos| *pos < node.open.start);
        let contains_graphic = graphics.get(start).is_some_and(|pos| *pos < node.range.end);
        if contains_graphic || matches!(node.tag.as_str(), "td" | "th") {
            protected.push(node.open.clone());
            if !node.inner.is_empty() || node.inner.end < node.range.end {
                protected.push(node.inner.end..node.range.end);
            }
        }
        if button_link(node)
            || matches!(
                node.tag.as_str(),
                "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
            )
        {
            boundaries.extend([node.range.start, node.range.end]);
        }
    }
    for range in &protected {
        boundaries.extend([range.start, range.end]);
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    protected.sort_unstable_by_key(|range| range.start);
    let mut editable = Vec::new();
    let mut protected = protected.iter().peekable();
    for edges in boundaries.windows(2) {
        let range = edges[0]..edges[1];
        while protected.peek().is_some_and(|tag| tag.end <= range.start) {
            protected.next();
        }
        if protected.peek().is_some_and(|tag| tag.start < range.end) {
            continue;
        }
        if !html[range.clone()].trim().is_empty() {
            editable.push(range);
        }
    }
    editable
}

impl Layout {
    pub fn open(source: Arc<str>) -> (Self, EditorState) {
        let mut parts = Vec::new();
        let mut blocks = Vec::new();
        let mut owners = Vec::new();
        for range in ranges(&source) {
            let fragment = EditorState::from_text_fragment(&source[range.clone()]);
            // Table scaffolding such as tbody/tr is not an editable paragraph.
            if fragment
                .document
                .blocks
                .iter()
                .all(|block| block.char_len() == 0)
                && !source[range.clone()].contains("<br")
            {
                continue;
            }
            let start = blocks.len();
            blocks.extend(fragment.document.blocks);
            owners.resize(blocks.len(), parts.len());
            parts.push(Part {
                source: range,
                blocks: start..blocks.len(),
            });
        }
        if parts.is_empty() {
            parts.push(Part {
                source: source.len()..source.len(),
                blocks: 0..1,
            });
            blocks.push(Arc::new(Block::empty_paragraph()));
            owners.push(0);
        }
        let original = Document { blocks };
        let editor = EditorState::from_document(original.clone());
        (
            Self {
                source,
                parts,
                previous: original.clone(),
                original,
                owners,
            },
            editor,
        )
    }

    // Keep each text block attached to its original location as paragraphs
    // split or merge. Unchanged suffixes retain their owners across a paste.
    pub fn apply(&mut self, document: &Document, anchor: Option<usize>) -> String {
        let blocks = &document.blocks;
        let old = &self.previous.blocks;
        if blocks == &self.original.blocks {
            self.owners = self
                .parts
                .iter()
                .enumerate()
                .flat_map(|(index, part)| std::iter::repeat_n(index, part.blocks.len()))
                .collect();
        } else if old.len() != blocks.len() {
            let prefix = old.iter().zip(blocks).take_while(|(a, b)| a == b).count();
            let suffix = old[prefix..]
                .iter()
                .rev()
                .zip(blocks[prefix..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            // Enter at a paragraph end leaves that paragraph unchanged. The new
            // line still belongs before any photo or cell boundary following it.
            let origin = if prefix + suffix == old.len() {
                anchor.unwrap_or_else(|| prefix.saturating_sub(1))
            } else {
                prefix
            };
            let owner = self.owners[origin.min(self.owners.len() - 1)];
            let added = blocks.len() - prefix - suffix;
            self.owners.splice(
                prefix..old.len() - suffix,
                std::iter::repeat_n(owner, added),
            );
        }
        self.previous = document.clone();
        let mut output = String::with_capacity(self.source.len());
        let mut offset = 0;
        let mut first = 0;
        for (index, part) in self.parts.iter().enumerate() {
            let last = first + self.owners[first..].partition_point(|owner| *owner == index);
            let current = &blocks[first..last];
            if current != &self.original.blocks[part.blocks.clone()] {
                output.push_str(&self.source[offset..part.source.start]);
                if !current.is_empty() {
                    let source = &self.source[part.source.clone()];
                    if let Some(button) = button_html(source, current) {
                        output.push_str(&button);
                    } else {
                        let mut fragment = EditorState::from_text_fragment(source);
                        fragment.document.blocks = current.to_vec();
                        let html = fragment.to_html();
                        output.push_str(html.trim_start_matches("<!--courly-layout-v1-->"));
                    }
                }
                offset = part.source.end;
            }
            first = last;
        }
        output.push_str(&self.source[offset..]);
        output
    }
}
