//! Spelling and grammar in the text being written: what the checker found,
//! the dotted underlines drawn from it, the fixes made as one types and the
//! menu of a marked word.
//!
//! Everything runs on the device. A language takes about 170 MB once
//! loaded (measured), so it is loaded on the first check and shared by the
//! compose windows open at the time: it goes when the last one closes.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, Mutex, Weak};

use iced::{Color, Vector};
use proofread::{Issue, IssueKind, Language, Proofreader};
use rte::{DocPosition, EditorState, Mark};

/// How long typing pauses before the text is checked.
pub const CHECK_DELAY: std::time::Duration = std::time::Duration::from_millis(400);

/// Underline of a misspelled word, of a grammar mistake, and of a word just
/// fixed by itself.
const SPELLING_COLOR: Color = Color::from_rgb(0.90, 0.22, 0.21);
const GRAMMAR_COLOR: Color = Color::from_rgb(0.15, 0.47, 0.93);
const CORRECTED_COLOR: Color = Color::from_rgb(0.20, 0.66, 0.33);

/// The characters after which the word just typed is fixed by itself.
fn ends_word(c: char) -> bool {
    c.is_whitespace() || matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | '»')
}

/// A loaded proofreader, carried by messages and held by compose windows.
#[derive(Clone)]
pub struct Checker(Arc<Proofreader>);

impl std::fmt::Debug for Checker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Checker").field(&self.0.language()).finish()
    }
}

/// The proofreader the open compose windows share, while one holds it.
static SHARED: Mutex<Option<Weak<Proofreader>>> = Mutex::new(None);

/// The proofreader for `language`: the shared one, or a new load. Blocks
/// for a few hundred milliseconds when it loads.
fn checker_for(language: Language) -> Result<Checker, String> {
    let mut shared = SHARED
        .lock()
        .map_err(|_| "the proofreader lock is poisoned".to_owned())?;
    if let Some(existing) = shared
        .as_ref()
        .and_then(Weak::upgrade)
        .filter(|proofreader| proofreader.language() == language)
    {
        return Ok(Checker(existing));
    }
    let proofreader = Arc::new(Proofreader::load(language).map_err(|error| error.to_string())?);
    *shared = Some(Arc::downgrade(&proofreader));
    Ok(Checker(proofreader))
}

/// What one check found.
#[derive(Debug, Clone)]
pub struct CheckResult {
    pub language: Language,
    pub checker: Result<Checker, String>,
    /// Each paragraph checked, with its mistakes.
    pub paragraphs: Vec<(String, Vec<Issue>)>,
}

/// Checks `paragraphs` in `language` off the UI thread, with `current`
/// when it is that language's proofreader. Words in `known` are right.
pub async fn check(
    language: Language,
    current: Option<Checker>,
    paragraphs: Vec<String>,
    known: HashSet<String>,
) -> CheckResult {
    let checked = tokio::task::spawn_blocking(move || {
        let checker = match current.filter(|checker| checker.0.language() == language) {
            Some(checker) => Ok(checker),
            None => checker_for(language),
        };
        let paragraphs = match &checker {
            Ok(checker) => paragraphs
                .into_iter()
                .map(|text| {
                    let issues = checker.0.check(&text, &known);
                    (text, issues)
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        CheckResult {
            language,
            checker,
            paragraphs,
        }
    })
    .await;
    checked.unwrap_or_else(|error| CheckResult {
        language,
        checker: Err(format!("the proofreading task failed: {error}")),
        paragraphs: Vec::new(),
    })
}

/// The language `body` is checked in: the one set, else the one it is
/// written in, else the one it was checked in so far, else the interface's.
pub fn language_for(setting: &str, body: &EditorState, current: Option<Language>) -> Language {
    Language::from_code(setting)
        .or_else(|| proofread::detect_language(&body.document.flattened_text()))
        .or(current)
        .or_else(|| Language::from_code(&rust_i18n::locale()))
        .unwrap_or(Language::English)
}

/// The paragraphs the checker reads, with their block index: those of the
/// message itself, not of its tables.
fn paragraphs(body: &EditorState) -> Vec<(usize, String)> {
    body.document
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| block.is_inline_block())
        .map(|(index, block)| (index, block.flattened_text()))
        .collect()
}

/// The characters `range` of `text`.
fn word_of(text: &str, range: &Range<usize>) -> String {
    text.chars()
        .skip(range.start)
        .take(range.end.saturating_sub(range.start))
        .collect()
}

/// A marked word right-clicked: where it is and what to offer for it.
#[derive(Debug, Clone)]
pub struct MenuIssue {
    pub block_index: usize,
    pub issue: Issue,
    pub word: String,
}

/// The right-click menu of the text being written.
#[derive(Debug, Clone)]
pub struct BodyMenu {
    /// Where it opens, from the editor's top-left corner.
    pub offset: Vector,
    /// The marked word under the caret, if any.
    pub issue: Option<MenuIssue>,
}

/// Spelling and grammar state of one compose window.
#[derive(Debug, Default)]
pub struct ProofreadState {
    /// Bumped by every edit, so that a check started before it is known
    /// to be late.
    pub generation: u64,
    /// The language checked so far.
    pub language: Option<Language>,
    pub checker: Option<Checker>,
    /// What was found, by paragraph text: a paragraph is checked again
    /// only once its text changes.
    found: HashMap<String, Vec<Issue>>,
    /// Words left as they are for this message.
    ignored: HashSet<String>,
    /// The underlines drawn in the editor.
    pub marks: Vec<Mark>,
    /// The caret right after the last typing: a mistake is fixed by itself
    /// only there, so that moving the caret, or undoing a fix, sets none off.
    pub typed_at: Option<DocPosition>,
    /// The word just fixed by itself, marked until the next edit.
    pub corrected: Option<(usize, Range<usize>)>,
    pub menu: Option<BodyMenu>,
    /// The checker could not be loaded: this window stops asking.
    pub unavailable: bool,
}

impl ProofreadState {
    /// Forgets everything found, as when checking stops or the language
    /// changes. The words ignored stay ignored.
    pub fn reset(&mut self) {
        self.found.clear();
        self.marks.clear();
        self.checker = None;
        self.language = None;
        self.corrected = None;
    }

    /// The paragraphs of `body` not checked yet, each once.
    pub fn unchecked(&self, body: &EditorState) -> Vec<String> {
        let mut seen = HashSet::new();
        paragraphs(body)
            .into_iter()
            .map(|(_, text)| text)
            .filter(|text| !text.trim().is_empty() && !self.found.contains_key(text))
            .filter(|text| seen.insert(text.clone()))
            .collect()
    }

    /// Keeps what `result` found, unless it was checked in a language no
    /// longer the one checked.
    pub fn take_result(&mut self, result: CheckResult, body: &EditorState) {
        if self.language != Some(result.language) {
            return;
        }
        if let Ok(checker) = result.checker {
            self.checker = Some(checker);
        }
        self.found.extend(result.paragraphs);
        // Only the paragraphs still in the message are worth keeping.
        let current: HashSet<String> = paragraphs(body).into_iter().map(|(_, text)| text).collect();
        self.found.retain(|text, _| current.contains(text));
    }

    fn is_shown(&self, issue: &Issue, text: &str, known: &HashSet<String>) -> bool {
        let word = word_of(text, &issue.range);
        !self.ignored.contains(&word)
            && !(issue.kind == IssueKind::Spelling && known.contains(&word.to_lowercase()))
    }

    /// Redraws the underlines from what was found for the text as it is.
    pub fn refresh_marks(&mut self, body: &EditorState, known: &HashSet<String>) {
        let mut marks = Vec::new();
        for (block_index, text) in paragraphs(body) {
            let Some(issues) = self.found.get(&text) else {
                continue;
            };
            for issue in issues
                .iter()
                .filter(|issue| self.is_shown(issue, &text, known))
            {
                marks.push(Mark {
                    block_index,
                    range: issue.range.clone(),
                    color: match issue.kind {
                        IssueKind::Spelling => SPELLING_COLOR,
                        IssueKind::Grammar => GRAMMAR_COLOR,
                    },
                });
            }
        }
        if let Some((block_index, range)) = &self.corrected {
            marks.push(Mark {
                block_index: *block_index,
                range: range.clone(),
                color: CORRECTED_COLOR,
            });
        }
        self.marks = marks;
    }

    /// The marked mistake under the caret, when it is a caret in the
    /// message's own text.
    pub fn issue_at_caret(&self, body: &EditorState, known: &HashSet<String>) -> Option<MenuIssue> {
        if !body.selection.is_collapsed() || !body.scope().is_empty() {
            return None;
        }
        let caret = body.selection.focus;
        let block = body.document.blocks.get(caret.block_index)?;
        if !block.is_inline_block() {
            return None;
        }
        let text = block.flattened_text();
        self.found
            .get(&text)?
            .iter()
            .filter(|issue| self.is_shown(issue, &text, known))
            .find(|issue| issue.range.start <= caret.offset && caret.offset <= issue.range.end)
            .map(|issue| MenuIssue {
                block_index: caret.block_index,
                word: word_of(&text, &issue.range),
                issue: issue.clone(),
            })
    }

    /// Leaves `word` as it is in this message.
    pub fn ignore(&mut self, word: String) {
        self.ignored.insert(word);
    }

    /// Fixes the mistake just typed when its fix cannot be wrong: the one
    /// ending right before the space or punctuation the caret follows.
    /// Returns whether the text changed.
    pub fn autocorrect(&mut self, body: &mut EditorState) -> bool {
        let Some(checker) = self.checker.clone() else {
            return false;
        };
        let caret = body.selection.focus;
        if !body.selection.is_collapsed()
            || !body.scope().is_empty()
            || self.typed_at != Some(caret)
            || caret.offset == 0
        {
            return false;
        }
        let Some(text) = body
            .document
            .blocks
            .get(caret.block_index)
            .filter(|block| block.is_inline_block())
            .map(|block| block.flattened_text())
        else {
            return false;
        };
        if !text.chars().nth(caret.offset - 1).is_some_and(ends_word) {
            return false;
        }
        let Some(fix) = self.found.get(&text).and_then(|issues| {
            issues
                .iter()
                .filter(|issue| issue.range.end + 1 == caret.offset)
                .find_map(|issue| {
                    checker
                        .0
                        .automatic_replacement(issue, &text)
                        .map(|replacement| (issue.range.clone(), replacement.to_owned()))
                })
        }) else {
            return false;
        };
        let (range, replacement) = fix;
        if !body.replace_range(caret.block_index, range.clone(), &replacement) {
            return false;
        }
        let end = range.start + replacement.chars().count();
        self.corrected = Some((caret.block_index, range.start..end));
        self.typed_at = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(text: &str) -> EditorState {
        EditorState::from_html(&format!("<p>{text}</p>"))
    }

    fn issue(range: Range<usize>, kind: IssueKind) -> Issue {
        Issue {
            range,
            kind,
            message: String::new(),
            replacements: vec!["très".to_owned()],
            rule: None,
        }
    }

    #[test]
    fn marks_follow_the_paragraph_text_and_skip_known_and_ignored_words() {
        let body = body("il est tres content");
        let mut state = ProofreadState {
            language: Some(Language::French),
            ..ProofreadState::default()
        };
        state.take_result(
            CheckResult {
                language: Language::French,
                checker: Err("not loaded in this test".to_owned()),
                paragraphs: vec![(
                    "il est tres content".to_owned(),
                    vec![issue(7..11, IssueKind::Spelling)],
                )],
            },
            &body,
        );
        assert!(state.unchecked(&body).is_empty());

        state.refresh_marks(&body, &HashSet::new());
        assert_eq!(state.marks.len(), 1);
        assert_eq!(state.marks[0].range, 7..11);

        let known: HashSet<String> = ["tres".to_owned()].into();
        state.refresh_marks(&body, &known);
        assert!(state.marks.is_empty());

        state.ignore("tres".to_owned());
        state.refresh_marks(&body, &HashSet::new());
        assert!(state.marks.is_empty());
    }

    #[test]
    fn a_result_in_another_language_is_dropped() {
        let body = body("hello");
        let mut state = ProofreadState {
            language: Some(Language::French),
            ..ProofreadState::default()
        };
        state.take_result(
            CheckResult {
                language: Language::English,
                checker: Err("not loaded in this test".to_owned()),
                paragraphs: vec![("hello".to_owned(), Vec::new())],
            },
            &body,
        );
        assert_eq!(state.unchecked(&body), vec!["hello".to_owned()]);
    }

    #[test]
    fn the_language_set_wins_over_the_text() {
        let body = body("Bonjour, je vous envoie le devis pour la cuisine.");
        assert_eq!(language_for("en", &body, None), Language::English);
        assert_eq!(language_for("auto", &body, None), Language::French);
        assert_eq!(
            language_for("auto", &self::body("ok"), Some(Language::English)),
            Language::English
        );
    }
}
