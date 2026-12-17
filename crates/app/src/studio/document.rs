use lol_html::{RewriteStrSettings, element, rewrite_str};
use regex::Regex;
use std::{cell::RefCell, collections::BTreeMap, ops::Range, rc::Rc, sync::LazyLock};

#[derive(Clone, Debug)]
pub(super) struct Node {
    pub tag: String,
    pub open: Range<usize>,
    pub range: Range<usize>,
    pub inner: Range<usize>,
    pub attrs: BTreeMap<String, String>,
}
impl Node {
    pub fn attr(&self, key: &str) -> &str {
        self.attrs.get(key).map_or("", String::as_str)
    }
    pub fn css(&self, key: &str) -> &str {
        self.attr("style")
            .rsplit(';')
            .filter_map(|entry| entry.split_once(':'))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
            .map_or("", |(_, value)| value.trim())
    }
    pub fn image(&self) -> bool {
        self.tag == "img"
    }
    pub fn editable(&self, body: &str) -> bool {
        !self.image()
            && !matches!(
                self.tag.as_str(),
                "hr" | "table" | "tr" | "tbody" | "thead" | "tfoot" | "ul" | "ol"
            )
            && !body[self.inner.clone()].contains("<img")
    }
}
pub(super) fn nodes(body: &str) -> Vec<Node> {
    let found = Rc::new(RefCell::new(Vec::new()));
    let shared = Rc::clone(&found);
    let settings =
        RewriteStrSettings::new().append_element_content_handler(element!("*", move |el| {
            let tag = el.tag_name();
            if !matches!(
                tag.as_str(),
                "img"
                    | "p"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "a"
                    | "span"
                    | "article"
                    | "section"
                    | "blockquote"
                    | "div"
                    | "center"
                    | "table"
                    | "td"
                    | "th"
                    | "li"
                    | "ul"
                    | "ol"
                    | "hr"
                    | "pre"
            ) {
                return Ok(());
            }
            let open = el.source_location().bytes();
            let attrs = el
                .attributes()
                .iter()
                .filter(|a| {
                    matches!(
                        a.name().as_str(),
                        "href" | "style" | "alt" | "height" | "width" | "align" | "title"
                    )
                })
                .map(|a| {
                    (
                        a.name(),
                        html_escape::decode_html_entities(&a.value()).into_owned(),
                    )
                })
                .collect();
            let index = shared.borrow().len();
            shared.borrow_mut().push(Node {
                tag,
                range: open.clone(),
                inner: open.end..open.end,
                open,
                attrs,
            });
            if el.can_have_content() {
                let buffer = Rc::clone(&shared);
                el.on_end_tag(lol_html::end_tag!(move |end| {
                    let span = end.source_location().bytes();
                    let node = &mut buffer.borrow_mut()[index];
                    if span.start >= node.open.end {
                        node.range.end = span.end;
                        node.inner.end = span.start;
                    }
                    Ok(())
                }))?;
            }
            Ok(())
        }));
    if rewrite_str(body, settings).is_err() {
        return vec![];
    }
    found
        .take()
        .into_iter()
        .filter(|n| {
            body.get(n.range.clone()).is_some()
                && body.get(n.inner.clone()).is_some()
                && (n.range.end > n.open.end || matches!(n.tag.as_str(), "img" | "hr"))
        })
        .collect()
}
pub(super) fn mark(body: &str, nodes: &[Node]) -> String {
    let mut output = String::with_capacity(body.len() + nodes.len() * 20);
    let mut last = 0;
    for (index, n) in nodes.iter().enumerate() {
        let pos = n.open.start + 1 + n.tag.len();
        if pos >= last && body.is_char_boundary(pos) && pos < n.open.end {
            output.push_str(&body[last..pos]);
            output.push_str(&format!(" data-azur=\"{index}\""));
            last = pos;
        }
    }
    output.push_str(&body[last..]);
    output
}
pub(super) fn change(body: &str, n: &Node, pairs: &[(&str, String)]) -> Option<String> {
    let mut style = n.attr("style").to_owned();
    let mut attrs = Vec::new();
    for (key, value) in pairs {
        if let Some(key) = key.strip_prefix('@') {
            attrs.push((key, value.clone()));
            continue;
        }
        style = style
            .split(';')
            .filter(|part| {
                !part.trim().is_empty()
                    && !part
                        .split_once(':')
                        .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
            })
            .collect::<Vec<_>>()
            .join(";");
        if !value.is_empty() {
            style.push_str(&format!(";{key}:{value}"));
        }
    }
    if pairs.iter().any(|(key, _)| !key.starts_with('@')) {
        attrs.push(("style", style.trim_start_matches(';').into()));
    }
    let start = rewrite_str(
        &body[n.open.clone()],
        RewriteStrSettings::new().append_element_content_handler(element!("*", |el| {
            for (key, value) in &attrs {
                if value.is_empty() {
                    el.remove_attribute(key);
                } else {
                    el.set_attribute(key, &html_escape::encode_double_quoted_attribute(value))?;
                }
            }
            Ok(())
        })),
    )
    .ok()?;
    let mut next = body.to_owned();
    next.replace_range(n.open.clone(), &start);
    Some(next)
}
pub(super) fn roots(nodes: &[Node]) -> Vec<usize> {
    let mut end = 0;
    nodes
        .iter()
        .enumerate()
        .filter_map(|(i, node)| {
            if node.range.start < end {
                return None;
            }
            end = node.range.end;
            Some(i)
        })
        .collect()
}
static VARIABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{\s*([\p{L}\d_.-]+)\s*\}\}").expect("field pattern"));
fn key(name: &str) -> &str {
    match name {
        "prenom" => "first_name",
        "nom" => "name",
        "entreprise" => "company",
        other => other,
    }
}
pub(super) fn fields(html: &str, subject: &str) -> Vec<String> {
    let mut names = vec![];
    for item in VARIABLE
        .captures_iter(html)
        .chain(VARIABLE.captures_iter(subject))
    {
        let name = key(&item[1]).to_owned();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}
pub(super) fn resolve(source: &str, fields: &[(String, String)], escape: bool) -> String {
    VARIABLE
        .replace_all(source, |c: &regex::Captures<'_>| {
            let value = fields
                .iter()
                .find(|(name, _)| name == key(&c[1]))
                .map_or("", |(_, s)| s.as_str());
            if escape {
                html_escape::encode_safe(value).into_owned()
            } else {
                value.to_string()
            }
        })
        .into_owned()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_utf8() {
        let body = "<div>Été <span>île</span></div><table><tr><td><img alt='>'></td></tr></table>";
        let parts = nodes(body);
        assert_eq!(roots(&parts), vec![0, 2]);
        assert_eq!(&body[parts[1].inner.clone()], "île");
        let changed = change(
            body,
            &parts[4],
            &[("@alt", "Été & mer".into()), ("width", "100%".into())],
        )
        .expect("update image attributes");
        assert_eq!(nodes(&changed)[4].attr("alt"), "Été & mer");
        assert!(changed.ends_with("</td></tr></table>"));
        assert!(!changed.contains("data-azur"));
    }
    #[test]
    fn substitution() {
        assert_eq!(
            fields("{{prenom}} {{ first_name }}", "{{nom}}"),
            ["first_name", "name"]
        );
        assert_eq!(
            resolve("{{prenom}}", &[("first_name".into(), "<A>".into())], true),
            "&lt;A&gt;"
        );
    }
}
