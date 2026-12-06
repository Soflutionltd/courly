//! Local spelling and grammar checking for the composer.
//!
//! Grammar comes from LanguageTool rules compiled for nlprule, spelling from
//! Hunspell dictionaries read by spellbook. Everything runs on the device:
//! no text leaves it. A [`Proofreader`] holds one language, about 170 MB once
//! loaded (measured), so callers load it on demand and drop it when done.

use std::collections::HashSet;
use std::io::Read;
use std::ops::Range;

use flate2::read::GzDecoder;
use nlprule::{Rules, Tokenizer};
use spellbook::Dictionary;

/// How many spelling suggestions an issue offers at most.
const MAX_SPELLING_SUGGESTIONS: usize = 5;

/// Grammar rules whose single suggestion is safe to apply without asking,
/// chosen on the French corpus in `tests/french_corpus.rs`: an entry ending
/// in `/` covers a whole rule group, any other entry one rule exactly.
///
/// Left out on purpose: the `nous` and `vous` agreements (10 to 13), since
/// both words are object pronouns too and `nous somme` would become
/// `nous sommons`; `à` written `a` after a verb (`ce que vous proposez a du
/// sens`); `a` written `à` before a participle (`un compte à découvert`);
/// `A` opening a sentence (`A et B`), which `SOF_A_MAJUSCULE` fixes only
/// before the words that usually follow `À`.
const AUTO_GRAMMAR_RULES: &[&str] = &[
    "CAT_ELISION/",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/0",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/1",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/2",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/3",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/4",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/5",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/6",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/7",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/8",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/9",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/14",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/15",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/16",
    "CAT_GRAMMAIRE/ACCORD_R_PERS_VERBE/17",
    "CAT_HOMONYMES_PARONYMES/SA_CA/0",
    "CAT_HOMONYMES_PARONYMES/CE_SE/",
    "CAT_HOMONYMES_PARONYMES/ON_ONT/1",
    "CAT_HOMONYMES_PARONYMES/ON_ONT/2",
    "CAT_ACCORDS_SOFLUTION/SOF_DET_PLURIEL_NOM_SINGULIER/",
    "CAT_ACCORDS_SOFLUTION/SOF_PRONOM_CLITIQUES_VERBE/",
    "CAT_ACCORDS_SOFLUTION/SOF_AVOIR_INFINITIF/",
    "CAT_ACCORDS_SOFLUTION/SOF_ETRE_INFINITIF/",
    "CAT_ACCORDS_SOFLUTION/SOF_SA_CA/",
    "CAT_ACCORDS_SOFLUTION/SOF_PRONOM_CE_SE/",
    "CAT_ACCORDS_SOFLUTION/SOF_ON_ONT/",
    "CAT_ACCORDS_SOFLUTION/SOF_CES_CEST/",
    "CAT_ACCORDS_SOFLUTION/SOF_ET_EST/",
    "CAT_ACCORDS_SOFLUTION/SOF_JE_VERBE/",
    "CAT_ACCORDS_SOFLUTION/SOF_PRONOM_A_ACCENT/",
    "CAT_ACCORDS_SOFLUTION/SOF_A_MAJUSCULE/",
];

/// Whether the grammar rule `source` is in [`AUTO_GRAMMAR_RULES`].
fn is_automatic_rule(source: &str) -> bool {
    AUTO_GRAMMAR_RULES
        .iter()
        .any(|entry| source == *entry || (entry.ends_with('/') && source.starts_with(entry)))
}

/// Whether `issue` should replace `kept`, flagged on the same words.
fn outranks(issue: &Issue, kept: &Issue) -> bool {
    let rank = |issue: &Issue| {
        (
            issue.automatic,
            !issue.replacements.is_empty(),
            std::cmp::Reverse(issue.replacements.len()),
        )
    };
    rank(issue) > rank(kept)
}

/// French words that end in an elided apostrophe and are checked apart from
/// the word they are glued to (`l’arbre` checks `arbre`).
const FRENCH_ELISIONS: &[&str] = &[
    "c", "d", "j", "l", "m", "n", "s", "t", "qu", "jusqu", "lorsqu", "puisqu", "quoiqu", "quelqu",
];

/// Common words that tell the two languages apart in a few lines of text.
const FRENCH_MARKERS: &[&str] = &[
    "le", "la", "les", "des", "du", "un", "une", "et", "est", "je", "vous", "nous", "pour", "avec",
    "dans", "que", "qui", "pas", "sur", "au", "ce", "cette", "bonjour", "merci",
];
const ENGLISH_MARKERS: &[&str] = &[
    "the", "and", "is", "are", "to", "of", "you", "we", "for", "with", "in", "that", "this", "not",
    "on", "it", "be", "have", "hello", "thanks", "please",
];

/// A language the proofreader can check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    French,
    English,
}

impl Language {
    /// Every supported language.
    pub const ALL: [Language; 2] = [Language::French, Language::English];

    /// The ISO 639-1 code, as stored in the settings.
    pub fn code(self) -> &'static str {
        match self {
            Language::French => "fr",
            Language::English => "en",
        }
    }

    /// The language for an ISO 639-1 code or a locale such as `fr-FR`.
    pub fn from_code(code: &str) -> Option<Language> {
        let primary = code.split(['-', '_']).next().unwrap_or(code);
        Language::ALL
            .into_iter()
            .find(|language| language.code().eq_ignore_ascii_case(primary))
    }

    fn name(self) -> &'static str {
        match self {
            Language::French => "French",
            Language::English => "English",
        }
    }
}

/// What kind of mistake an [`Issue`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueKind {
    /// A word missing from the dictionary.
    Spelling,
    /// A grammar, agreement or typography rule.
    Grammar,
}

/// One mistake found in a checked text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// Range in the checked text, in characters (not bytes).
    pub range: Range<usize>,
    pub kind: IssueKind,
    /// Explanation for the user, in the checked language. Empty for spelling.
    pub message: String,
    /// Corrections, best first. May be empty.
    pub replacements: Vec<String>,
    /// The grammar rule that fired, `None` for spelling.
    pub rule: Option<String>,
    /// Whether the first replacement can be applied without asking.
    pub automatic: bool,
}

impl Issue {
    /// The correction to apply without asking, when there is one that
    /// cannot be wrong.
    pub fn automatic_fix(&self) -> Option<&str> {
        self.replacements
            .first()
            .filter(|_| self.automatic)
            .map(String::as_str)
    }
}

/// Why a language's data could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("the {language} {part} data could not be decompressed: {source}")]
    Decompress {
        language: &'static str,
        part: &'static str,
        source: std::io::Error,
    },
    #[error("the {language} grammar data could not be read: {message}")]
    Grammar {
        language: &'static str,
        message: String,
    },
    #[error("the {language} dictionary could not be read: {message}")]
    Dictionary {
        language: &'static str,
        message: String,
    },
}

/// The compressed data shipped for a language.
struct LanguageData {
    tokenizer: &'static [u8],
    rules: &'static [u8],
    aff: &'static [u8],
    dic: &'static [u8],
}

fn language_data(language: Language) -> LanguageData {
    match language {
        Language::French => LanguageData {
            tokenizer: include_bytes!("../data/fr_tokenizer.bin.gz"),
            rules: include_bytes!("../data/fr_rules.bin.gz"),
            aff: include_bytes!("../data/fr.aff.gz"),
            dic: include_bytes!("../data/fr.dic.gz"),
        },
        Language::English => LanguageData {
            tokenizer: include_bytes!("../data/en_tokenizer.bin.gz"),
            rules: include_bytes!("../data/en_rules.bin.gz"),
            aff: include_bytes!("../data/en_US.aff.gz"),
            dic: include_bytes!("../data/en_US.dic.gz"),
        },
    }
}

fn gunzip(language: Language, part: &'static str, bytes: &[u8]) -> Result<Vec<u8>, LoadError> {
    let mut out = Vec::new();
    GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .map_err(|source| LoadError::Decompress {
            language: language.name(),
            part,
            source,
        })?;
    Ok(out)
}

fn gunzip_text(language: Language, part: &'static str, bytes: &[u8]) -> Result<String, LoadError> {
    String::from_utf8(gunzip(language, part, bytes)?).map_err(|error| LoadError::Dictionary {
        language: language.name(),
        message: error.to_string(),
    })
}

/// Spelling and grammar checking for one language.
pub struct Proofreader {
    language: Language,
    tokenizer: Tokenizer,
    rules: Rules,
    dictionary: Dictionary,
}

impl Proofreader {
    /// Decompresses and loads a language. Takes a few hundred milliseconds:
    /// call it off the UI thread.
    pub fn load(language: Language) -> Result<Proofreader, LoadError> {
        let data = language_data(language);
        let grammar_error = |error: nlprule::Error| LoadError::Grammar {
            language: language.name(),
            message: error.to_string(),
        };

        let tokenizer =
            Tokenizer::from_reader(gunzip(language, "tokenizer", data.tokenizer)?.as_slice())
                .map_err(grammar_error)?;
        let rules = Rules::from_reader(gunzip(language, "rules", data.rules)?.as_slice())
            .map_err(grammar_error)?;
        let aff = gunzip_text(language, "dictionary", data.aff)?;
        let dic = gunzip_text(language, "dictionary", data.dic)?;
        let dictionary = Dictionary::new(&aff, &dic).map_err(|error| LoadError::Dictionary {
            language: language.name(),
            message: error.to_string(),
        })?;

        Ok(Proofreader {
            language,
            tokenizer,
            rules,
            dictionary,
        })
    }

    pub fn language(&self) -> Language {
        self.language
    }

    /// Finds the mistakes in `text`, sorted by position. Words in `known`
    /// (lower case) are never reported as misspelled.
    pub fn check(&self, text: &str, known: &HashSet<String>) -> Vec<Issue> {
        let grammar = self.grammar_issues(text);
        let mut issues: Vec<Issue> = spelling_candidates(text, self.language)
            .into_iter()
            .filter(|word| !known.contains(&word.text.to_lowercase()))
            .filter(|word| !self.is_correct(&word.text))
            .filter(|word| {
                !grammar
                    .iter()
                    .any(|issue| overlaps(&issue.range, &word.range))
            })
            .map(|word| self.spelling_issue(word))
            .collect();
        issues.extend(grammar);
        issues.sort_by_key(|issue| issue.range.start);
        issues
    }

    /// The correction of the misspelled word that ends at character `end`
    /// of `text`, when it cannot be wrong: what fixes a word as soon as the
    /// space after it is typed. Cheap enough for the UI thread: under a
    /// millisecond per word in a release build, 40 to 140 µs when a slip
    /// fixes it (measured).
    pub fn fix_word_ending_at(
        &self,
        text: &str,
        end: usize,
        known: &HashSet<String>,
    ) -> Option<(Range<usize>, String)> {
        let word = spelling_candidates(text, self.language)
            .into_iter()
            .find(|word| word.range.end == end)?;
        if known.contains(&word.text.to_lowercase()) || self.is_correct(&word.text) {
            return None;
        }
        let fix = self.slip_fix(&word.text).or_else(|| {
            accent_fix(&word.text, &self.spelling_suggestions(&word.text)).map(str::to_owned)
        })?;
        Some((word.range, fix))
    }

    fn spelling_issue(&self, word: Candidate) -> Issue {
        let mut replacements = self.spelling_suggestions(&word.text);
        let fix = self
            .slip_fix(&word.text)
            .or_else(|| accent_fix(&word.text, &replacements).map(str::to_owned));
        if let Some(fix) = &fix {
            replacements.retain(|replacement| replacement != fix);
            replacements.insert(0, fix.clone());
            replacements.truncate(MAX_SPELLING_SUGGESTIONS);
        }
        Issue {
            range: word.range,
            kind: IssueKind::Spelling,
            message: String::new(),
            replacements,
            rule: None,
            automatic: fix.is_some(),
        }
    }

    /// The word `word` was meant to be, when exactly one usual slip turns it
    /// into a dictionary word: in French a wrong accent first, then two
    /// letters swapped, a letter doubled or not, a missing apostrophe or a
    /// missing `œ`, then such a slip with a wrong accent too. The first kind
    /// that gives words decides; `None` when it gives several: a guess.
    fn slip_fix(&self, word: &str) -> Option<String> {
        let mut chars: Vec<char> = word.chars().collect();
        // `Beuf` opening a sentence is `beuf` capitalized.
        let capitalized = chars.first().is_some_and(|c| c.is_uppercase())
            && chars.iter().skip(1).any(|c| c.is_lowercase());
        if capitalized {
            chars[0] = chars[0].to_lowercase().next().unwrap_or(chars[0]);
        }
        let french = self.language == Language::French;
        let typed = [chars.clone()];
        let accents_only = if french {
            accent_slips(&typed)
        } else {
            Vec::new()
        };
        let edits = slips(&chars, self.language);
        let fix = self
            .only_word(accents_only)
            .or_else(|| self.only_word(edits.clone()))
            .or_else(|| {
                french
                    .then(|| self.only_word(accent_slips(&edits)))
                    .flatten()
            })?;
        let fix = match fix {
            Fit::One(fix) => fix,
            Fit::Several => return None,
        };
        Some(if capitalized { capitalize(&fix) } else { fix })
    }

    /// Which of `candidates` are dictionary words: `None` when none is.
    fn only_word(&self, candidates: Vec<Vec<char>>) -> Option<Fit> {
        let words: HashSet<String> = candidates
            .into_iter()
            .map(|letters| letters.into_iter().collect::<String>())
            .filter(|candidate| self.dictionary.check(&candidate.replace('’', "'")))
            .collect();
        let mut words = words.into_iter();
        let first = words.next()?;
        Some(match words.next() {
            Some(_) => Fit::Several,
            None => Fit::One(first),
        })
    }

    /// The grammar mistakes in `text`. Where two rules flag the same words,
    /// only one issue is kept: the automatic one, else the one with the
    /// fewest suggestions.
    fn grammar_issues(&self, text: &str) -> Vec<Issue> {
        let mut issues: Vec<Issue> = Vec::new();
        for suggestion in self.rules.suggest(text, &self.tokenizer) {
            let issue = Issue {
                range: suggestion.span().char().clone(),
                kind: IssueKind::Grammar,
                message: suggestion.message().to_string(),
                replacements: suggestion.replacements().to_vec(),
                automatic: suggestion.replacements().len() == 1
                    && is_automatic_rule(suggestion.source()),
                rule: Some(suggestion.source().to_string()),
            };
            match issues.iter_mut().find(|kept| kept.range == issue.range) {
                Some(kept) if outranks(&issue, kept) => *kept = issue,
                Some(_) => {}
                None => issues.push(issue),
            }
        }
        issues
    }

    fn is_correct(&self, word: &str) -> bool {
        let normalized = word.replace('’', "'");
        if self.dictionary.check(&normalized) {
            return true;
        }
        // A hyphenated word is right when each part is: `dit-il`, `peut-être`.
        normalized.contains('-')
            && normalized
                .split('-')
                .filter(|part| !part.is_empty())
                .all(|part| self.dictionary.check(part))
    }

    fn spelling_suggestions(&self, word: &str) -> Vec<String> {
        let mut suggestions = Vec::new();
        self.dictionary
            .suggest(&word.replace('’', "'"), &mut suggestions);
        suggestions.truncate(MAX_SPELLING_SUGGESTIONS);
        if word.contains('’') {
            for suggestion in &mut suggestions {
                *suggestion = suggestion.replace('\'', "’");
            }
        }
        suggestions
    }
}

/// Guesses the language of `text` from its most common words, or `None`
/// when there are too few to tell.
pub fn detect_language(text: &str) -> Option<Language> {
    let mut french = 0usize;
    let mut english = 0usize;
    for word in text
        .split(|c: char| !c.is_alphabetic())
        .filter(|word| !word.is_empty())
    {
        let word = word.to_lowercase();
        if FRENCH_MARKERS.contains(&word.as_str()) {
            french += 1;
        }
        if ENGLISH_MARKERS.contains(&word.as_str()) {
            english += 1;
        }
    }
    match french.max(english) {
        0 | 1 => None,
        _ if french > english => Some(Language::French),
        _ if english > french => Some(Language::English),
        _ => None,
    }
}

/// A word worth looking up in the dictionary.
#[derive(Debug, PartialEq, Eq)]
struct Candidate {
    range: Range<usize>,
    text: String,
}

/// The words of `text` to check: letters joined by inner apostrophes or
/// hyphens. Leaves out web addresses and email addresses, acronyms, single
/// letters, and capitalized words in mid-sentence (most are names). French
/// elisions are checked without their prefix.
fn spelling_candidates(text: &str, language: Language) -> Vec<Candidate> {
    let chars: Vec<char> = text.chars().collect();
    let skipped = address_mask(&chars);
    let mut candidates = Vec::new();
    let mut index = 0;

    while index < chars.len() {
        if !chars[index].is_alphabetic() {
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len()
            && (chars[index].is_alphabetic()
                || (is_joiner(chars[index])
                    && chars
                        .get(index + 1)
                        .is_some_and(|next| next.is_alphabetic())
                    && index > start))
        {
            index += 1;
        }
        let end = index;
        // A word glued to digits (`2e`, `A4`) is not a word to check.
        let touches_digit = chars.get(end).is_some_and(char::is_ascii_digit)
            || start
                .checked_sub(1)
                .and_then(|before| chars.get(before))
                .is_some_and(char::is_ascii_digit);
        if touches_digit || skipped[start] {
            continue;
        }

        let (start, word) = strip_elision(&chars[start..end], start, language);
        let sentence_start = is_sentence_start(&chars, start);
        if let Some(word) = word.filter(|word| keeps_for_spelling(word, sentence_start)) {
            candidates.push(Candidate {
                range: start..end,
                text: word,
            });
        }
    }

    candidates
}

fn is_joiner(c: char) -> bool {
    matches!(c, '\'' | '’' | '-')
}

/// Splits a French elided prefix such as `l’` off `word`: returns where the
/// rest starts and the rest, or the whole word when there is no elision.
fn strip_elision(word: &[char], start: usize, language: Language) -> (usize, Option<String>) {
    if language == Language::French
        && let Some(apostrophe) = word.iter().position(|&c| c == '\'' || c == '’')
    {
        let prefix: String = word[..apostrophe].iter().collect::<String>().to_lowercase();
        if FRENCH_ELISIONS.contains(&prefix.as_str()) {
            let rest: String = word[apostrophe + 1..].iter().collect();
            return (start + apostrophe + 1, (!rest.is_empty()).then_some(rest));
        }
    }
    (start, Some(word.iter().collect()))
}

fn keeps_for_spelling(word: &str, sentence_start: bool) -> bool {
    let letters = word.chars().filter(|c| c.is_alphabetic()).count();
    if letters < 2 {
        return false;
    }
    let mut chars = word.chars();
    let first_upper = chars.next().is_some_and(char::is_uppercase);
    let all_upper = word
        .chars()
        .filter(|c| c.is_alphabetic())
        .all(char::is_uppercase);
    !all_upper && (!first_upper || sentence_start)
}

/// Whether the word at `index` opens a sentence: nothing but spaces and
/// opening punctuation since the start of the text or the last `.`, `!`, `?`.
fn is_sentence_start(chars: &[char], index: usize) -> bool {
    for &c in chars[..index].iter().rev() {
        if c.is_whitespace() || matches!(c, '«' | '"' | '“' | '(' | '\u{a0}' | '-' | '—') {
            continue;
        }
        return matches!(c, '.' | '!' | '?' | '…' | ':' | '\n');
    }
    true
}

/// Marks the characters that belong to a web or email address.
fn address_mask(chars: &[char]) -> Vec<bool> {
    let mut mask = vec![false; chars.len()];
    let mut start = 0;
    while start < chars.len() {
        if chars[start].is_whitespace() {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < chars.len() && !chars[end].is_whitespace() {
            end += 1;
        }
        let token: String = chars[start..end].iter().collect();
        if token.contains('@') || token.contains("://") || token.starts_with("www.") {
            mask[start..end].iter_mut().for_each(|flag| *flag = true);
        }
        start = end;
    }
    mask
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

/// The best suggestion for `typed` when it only restores accents.
fn accent_fix<'a>(typed: &str, suggestions: &'a [String]) -> Option<&'a str> {
    suggestions
        .first()
        .filter(|best| best.as_str() != typed && fold_accents(best) == fold_accents(typed))
        .map(String::as_str)
}

/// The letters a French accent slip confuses, each with its variants.
const FRENCH_ACCENT_GROUPS: &[&[char]] = &[
    &['a', 'à', 'â', 'ä'],
    &['e', 'é', 'è', 'ê', 'ë'],
    &['i', 'î', 'ï'],
    &['o', 'ô', 'ö'],
    &['u', 'ù', 'û', 'ü'],
    &['c', 'ç'],
];

/// How many dictionary words a kind of slip gives.
enum Fit {
    One(String),
    Several,
}

/// Every spelling one usual slip away from `word` (lower case): two
/// letters swapped, a letter doubled or not, a missing apostrophe, and in
/// French a missing `œ` or `æ`.
fn slips(word: &[char], language: Language) -> Vec<Vec<char>> {
    let mut edits: Vec<Vec<char>> = Vec::new();
    for index in 0..word.len() {
        let next = word.get(index + 1).copied();
        // Two letters swapped: `demian`.
        if next.is_some_and(|next| next != word[index]) {
            let mut swapped = word.to_vec();
            swapped.swap(index, index + 1);
            edits.push(swapped);
        }
        // A letter typed once instead of twice, or twice instead of once.
        if next == Some(word[index]) {
            let mut single = word.to_vec();
            single.remove(index);
            edits.push(single);
        } else if word[index].is_alphabetic() {
            let mut double = word.to_vec();
            double.insert(index, word[index]);
            edits.push(double);
        }
        // A missing apostrophe: `aujourdhui`, `dont`.
        if index > 0 && word[index - 1].is_alphabetic() && word[index].is_alphabetic() {
            let mut elided = word.to_vec();
            elided.insert(index, '’');
            edits.push(elided);
        }
        if language == Language::French {
            // `oe` and `ae` for `œ` and `æ`, and `e` for `œ` before `u`: `bœuf`.
            let ligature = match (word[index], next) {
                ('o', Some('e')) => Some(('œ', 2)),
                ('a', Some('e')) => Some(('æ', 2)),
                ('e', Some('u')) => Some(('œ', 1)),
                _ => None,
            };
            if let Some((joined, width)) = ligature {
                let mut tied = word.to_vec();
                tied.splice(index..index + width, [joined]);
                edits.push(tied);
            }
        }
    }
    edits
}

/// Each of `words` with one letter given another French accent, in every
/// way: `frere` gives `frère`.
fn accent_slips(words: &[Vec<char>]) -> Vec<Vec<char>> {
    let mut variants = Vec::new();
    for letters in words {
        for (index, letter) in letters.iter().enumerate() {
            let Some(group) = FRENCH_ACCENT_GROUPS
                .iter()
                .find(|group| group.contains(letter))
            else {
                continue;
            };
            for &other in group.iter().filter(|&other| other != letter) {
                let mut variant = letters.clone();
                variant[index] = other;
                variants.push(variant);
            }
        }
    }
    variants
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Lower case without diacritics, to tell an accent fix from a real change.
fn fold_accents(word: &str) -> String {
    word.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ÿ' => 'y',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn french() -> Proofreader {
        Proofreader::load(Language::French).expect("French data loads")
    }

    fn found<'a>(issues: &'a [Issue], text: &str, word: &str) -> Option<&'a Issue> {
        let start = text.find(word).map(|byte| text[..byte].chars().count())?;
        issues.iter().find(|issue| issue.range.start == start)
    }

    #[test]
    fn language_codes_round_trip() {
        for language in Language::ALL {
            assert_eq!(Language::from_code(language.code()), Some(language));
        }
        assert_eq!(Language::from_code("fr-FR"), Some(Language::French));
        assert_eq!(Language::from_code("de"), None);
    }

    #[test]
    fn detects_the_language_of_a_message() {
        assert_eq!(
            detect_language("Bonjour, je vous envoie le devis pour la cuisine."),
            Some(Language::French)
        );
        assert_eq!(
            detect_language("Hello, please find the quote for the kitchen."),
            Some(Language::English)
        );
        assert_eq!(detect_language("OK"), None);
    }

    #[test]
    fn candidates_skip_names_addresses_and_acronyms() {
        let text = "Bonjour Antoine, écris à jean@exemple.fr ou sur www.site.fr pour la TVA.";
        let words: Vec<String> = spelling_candidates(text, Language::French)
            .into_iter()
            .map(|candidate| candidate.text)
            .collect();
        assert!(words.contains(&"Bonjour".to_string()));
        assert!(words.contains(&"écris".to_string()));
        assert!(
            !words
                .iter()
                .any(|word| word == "Antoine" || word == "TVA" || word.contains("exemple"))
        );
    }

    #[test]
    fn candidates_check_french_elisions_without_their_prefix() {
        let text = "Je vois l’arbre et qu'il pousse.";
        let candidates = spelling_candidates(text, Language::French);
        let arbre = candidates
            .iter()
            .find(|c| c.text == "arbre")
            .expect("arbre is checked");
        assert_eq!(arbre.range, 10..15);
        assert!(candidates.iter().any(|c| c.text == "il"));
    }

    #[test]
    fn finds_spelling_and_grammar_mistakes_in_french() {
        let proofreader = french();
        let text = "Ils mange une pome avec les enfant.";
        let issues = proofreader.check(text, &HashSet::new());

        let mange = found(&issues, text, "mange").expect("verb agreement");
        assert_eq!(mange.kind, IssueKind::Grammar);
        assert_eq!(mange.replacements, ["mangent"]);

        let pome = found(&issues, text, "pome").expect("misspelling");
        assert_eq!(pome.kind, IssueKind::Spelling);
        assert!(pome.replacements.iter().any(|s| s == "pomme"));

        let enfant = found(&issues, text, "enfant").expect("noun agreement");
        assert_eq!(enfant.replacements, ["enfants"]);
    }

    #[test]
    fn correct_french_has_no_issue() {
        let proofreader = french();
        let text =
            "Bonjour Madame, je vous remercie pour les documents que vous m’avez envoyés hier.";
        assert_eq!(proofreader.check(text, &HashSet::new()), Vec::new());
    }

    #[test]
    fn known_words_are_not_misspelled() {
        let proofreader = french();
        let text = "Le logiciel Courly est rapide.";
        let known: HashSet<String> = ["courly".to_string()].into();
        assert!(proofreader.check(text, &known).is_empty());
    }

    #[test]
    fn automatic_replacements_are_limited_to_safe_cases() {
        let proofreader = french();
        let text = "Il est tres content de le arbre.";
        let issues = proofreader.check(text, &HashSet::new());

        let tres = found(&issues, text, "tres").expect("missing accent");
        assert_eq!(tres.automatic_fix(), Some("très"));

        let arbre = issues
            .iter()
            .find(|issue| {
                issue
                    .rule
                    .as_deref()
                    .is_some_and(|rule| rule.starts_with("CAT_ELISION/"))
            })
            .expect("elision");
        assert!(arbre.automatic_fix().is_some());

        let text = "Il a ecrit un livre.";
        let issues = proofreader.check(text, &HashSet::new());
        let ecrit = found(&issues, text, "ecrit").expect("missing accent");
        assert_eq!(ecrit.automatic_fix(), Some("écrit"));
    }

    #[test]
    fn usual_slips_are_fixed_only_when_a_single_word_fits() {
        let proofreader = french();
        let known = HashSet::new();
        for (text, fixed) in [
            ("Ils mangent du beuf", "bœuf"),
            ("Un boeuf", "bœuf"),
            ("On se voit demian", "demain"),
            ("Merci pour votre mesage", "message"),
            ("Il vient aujourdhui", "aujourd’hui"),
            ("Voici mon frere", "frère"),
            ("Il a faim. Beuf", "Bœuf"),
            ("Il faut appeller", "appeler"),
        ] {
            let end = text.chars().count();
            let (range, fix) = proofreader
                .fix_word_ending_at(text, end, &known)
                .unwrap_or_else(|| panic!("no fix in {text:?}"));
            assert_eq!(fix, fixed, "in {text:?}");
            let issues = proofreader.check(text, &known);
            let issue = issues
                .iter()
                .find(|issue| issue.range == range)
                .unwrap_or_else(|| panic!("no issue in {text:?}"));
            assert_eq!(issue.automatic_fix(), Some(fixed), "in {text:?}");
        }

        // Several words fit `bo`: beau, bau…, so it stays marked, unfixed.
        let text = "Il fait bo";
        assert_eq!(proofreader.fix_word_ending_at(text, 10, &known), None);
        let issues = proofreader.check(text, &known);
        assert!(found(&issues, text, "bo").is_some_and(|issue| issue.automatic_fix().is_none()));

        // A right word, a known word and a word still being typed are left.
        assert_eq!(proofreader.fix_word_ending_at("du pain", 7, &known), None);
        let learned: HashSet<String> = ["beuf".to_owned()].into();
        assert_eq!(proofreader.fix_word_ending_at("du beuf", 7, &learned), None);
        assert_eq!(proofreader.fix_word_ending_at("du beuf", 6, &known), None);
    }

    #[test]
    fn finds_mistakes_in_english() {
        let proofreader = Proofreader::load(Language::English).expect("English data loads");
        let text = "He go to the the office and recieve the mail.";
        let issues = proofreader.check(text, &HashSet::new());
        assert!(
            found(&issues, text, "recieve").is_some_and(|issue| issue.kind == IssueKind::Spelling)
        );
        assert!(issues.iter().any(|issue| issue.kind == IssueKind::Grammar));
    }
}
