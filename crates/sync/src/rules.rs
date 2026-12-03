//! Mail rules: conditions, exceptions and actions, evaluated on mail as it
//! arrives and on a folder on demand.
//!
//! The model follows Outlook's: a rule has conditions joined by "all" or
//! "any", exceptions that cancel a match, a list of actions, and a "stop
//! processing more rules" switch. Rules run in their list order.
//!
//! A rule is stored in `filter_rules` as two JSON documents (`criteria_json`,
//! `actions_json`, version 2). The first rule format (five substring
//! criteria joined by AND, five flag actions) is still read and converted.
//!
//! Speed: a rule is compiled once. Every word list becomes one Aho-Corasick
//! automaton over lower-cased text, so a condition costs one pass over the
//! field whatever the number of words; addresses and domains become hash
//! sets. A message is lower-cased field by field once, whatever the number
//! of rules, and its body is only read when a rule of its account needs it.

use std::collections::HashSet;

use aho_corasick::AhoCorasick;
use serde::{Deserialize, Serialize};

/// Format version written in both JSON documents.
pub const RULE_FORMAT: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MatchMode {
    /// Every condition must hold.
    #[default]
    All,
    /// One condition is enough.
    Any,
}

/// What a condition looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    /// Sender name and address.
    From,
    /// The sender address's domain, or a parent domain of it.
    SenderDomain,
    To,
    Cc,
    ToOrCc,
    Subject,
    Body,
    SubjectOrBody,
    /// At least one attachment that is not an inline image.
    HasAttachment,
    /// The message carries a List-Unsubscribe header.
    IsMailingList,
    IsMeetingInvite,
    /// The account's address is the only recipient in To, and Cc is empty.
    OnlyToMe,
    /// The account's address is in neither To nor Cc.
    NotToMe,
    /// Larger than `values[0]` kilobytes.
    SizeOver,
    /// Smaller than `values[0]` kilobytes.
    SizeUnder,
}

impl Field {
    pub const ALL: [Self; 15] = [
        Self::From,
        Self::SenderDomain,
        Self::To,
        Self::Cc,
        Self::ToOrCc,
        Self::Subject,
        Self::Body,
        Self::SubjectOrBody,
        Self::HasAttachment,
        Self::IsMailingList,
        Self::IsMeetingInvite,
        Self::OnlyToMe,
        Self::NotToMe,
        Self::SizeOver,
        Self::SizeUnder,
    ];

    /// Whether the condition takes a list of words or addresses.
    pub fn takes_words(self) -> bool {
        matches!(
            self,
            Self::From
                | Self::SenderDomain
                | Self::To
                | Self::Cc
                | Self::ToOrCc
                | Self::Subject
                | Self::Body
                | Self::SubjectOrBody
        )
    }

    /// Whether the condition takes one number (kilobytes).
    pub fn takes_size(self) -> bool {
        matches!(self, Self::SizeOver | Self::SizeUnder)
    }

    fn reads_body(self) -> bool {
        matches!(self, Self::Body | Self::SubjectOrBody)
    }
}

/// How a word list is compared with the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TextOp {
    /// The field contains one of the words.
    #[default]
    Contains,
    /// One address of the field is exactly one of the values (address
    /// fields), or the field is exactly one of the values (subject).
    Is,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Condition {
    pub field: Field,
    #[serde(default)]
    pub op: TextOp,
    /// Words, addresses or domains, matched as "any of". One number for the
    /// size fields; unused by the yes/no fields.
    #[serde(default)]
    pub values: Vec<String>,
}

/// What a rule does to a matching message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuleAction {
    MoveToFolder { folder_id: String },
    AddLabel { label_id: String },
    Archive,
    Trash,
    MarkRead,
    Star,
    Pin,
    Mute,
    Spam,
}

/// A rule as stored and edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleSpec {
    pub match_mode: MatchMode,
    pub conditions: Vec<Condition>,
    pub exceptions: Vec<Condition>,
    pub actions: Vec<RuleAction>,
    pub stop_processing: bool,
}

#[derive(Serialize, Deserialize)]
struct CriteriaDoc {
    v: u32,
    #[serde(default, rename = "match")]
    match_mode: MatchMode,
    #[serde(default)]
    conditions: Vec<Condition>,
    #[serde(default)]
    exceptions: Vec<Condition>,
}

#[derive(Serialize, Deserialize)]
struct ActionsDoc {
    v: u32,
    #[serde(default)]
    actions: Vec<RuleAction>,
    #[serde(default)]
    stop: bool,
}

/// The first rule format, read so rules written by it keep working.
#[derive(Deserialize)]
struct LegacyCriteria {
    from: Option<String>,
    to: Option<String>,
    subject: Option<String>,
    body: Option<String>,
    #[serde(rename = "hasAttachment")]
    has_attachment: Option<bool>,
}

#[derive(Deserialize)]
struct LegacyActions {
    #[serde(rename = "applyLabel")]
    apply_label: Option<String>,
    archive: Option<bool>,
    star: Option<bool>,
    #[serde(rename = "markRead")]
    mark_read: Option<bool>,
    trash: Option<bool>,
}

impl RuleSpec {
    /// Read the two stored documents, in either format.
    pub fn from_json(criteria_json: &str, actions_json: &str) -> Result<Self, String> {
        let criteria: serde_json::Value =
            serde_json::from_str(criteria_json).map_err(|e| format!("rule criteria: {e}"))?;
        let actions: serde_json::Value =
            serde_json::from_str(actions_json).map_err(|e| format!("rule actions: {e}"))?;
        let current = criteria.get("v").is_some();
        let spec = if current {
            let criteria: CriteriaDoc =
                serde_json::from_value(criteria).map_err(|e| format!("rule criteria: {e}"))?;
            let actions: ActionsDoc =
                serde_json::from_value(actions).map_err(|e| format!("rule actions: {e}"))?;
            Self {
                match_mode: criteria.match_mode,
                conditions: criteria.conditions,
                exceptions: criteria.exceptions,
                actions: actions.actions,
                stop_processing: actions.stop,
            }
        } else {
            let criteria: LegacyCriteria =
                serde_json::from_value(criteria).map_err(|e| format!("rule criteria: {e}"))?;
            let actions: LegacyActions =
                serde_json::from_value(actions).map_err(|e| format!("rule actions: {e}"))?;
            Self::from_legacy(criteria, actions)
        };
        spec.validate()?;
        Ok(spec)
    }

    fn from_legacy(criteria: LegacyCriteria, actions: LegacyActions) -> Self {
        let mut conditions = Vec::new();
        for (field, value) in [
            (Field::From, criteria.from),
            (Field::To, criteria.to),
            (Field::Subject, criteria.subject),
            (Field::Body, criteria.body),
        ] {
            if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
                conditions.push(Condition {
                    field,
                    op: TextOp::Contains,
                    values: vec![value],
                });
            }
        }
        if criteria.has_attachment == Some(true) {
            conditions.push(Condition {
                field: Field::HasAttachment,
                op: TextOp::Contains,
                values: Vec::new(),
            });
        }
        let mut list = Vec::new();
        if let Some(label_id) = actions.apply_label {
            list.push(RuleAction::AddLabel { label_id });
        }
        for (flag, action) in [
            (actions.mark_read, RuleAction::MarkRead),
            (actions.star, RuleAction::Star),
            (actions.archive, RuleAction::Archive),
            (actions.trash, RuleAction::Trash),
        ] {
            if flag == Some(true) {
                list.push(action);
            }
        }
        Self {
            match_mode: MatchMode::All,
            conditions,
            exceptions: Vec::new(),
            actions: list,
            stop_processing: false,
        }
    }

    /// The two documents to store.
    pub fn to_json(&self) -> (String, String) {
        let criteria = CriteriaDoc {
            v: RULE_FORMAT,
            match_mode: self.match_mode,
            conditions: self.conditions.clone(),
            exceptions: self.exceptions.clone(),
        };
        let actions = ActionsDoc {
            v: RULE_FORMAT,
            actions: self.actions.clone(),
            stop: self.stop_processing,
        };
        (
            serde_json::to_string(&criteria).unwrap_or_default(),
            serde_json::to_string(&actions).unwrap_or_default(),
        )
    }

    /// A rule must say when and what: one condition and one action at
    /// least, and a value for every condition that takes one. A rule with
    /// no condition would act on every message.
    pub fn validate(&self) -> Result<(), String> {
        if self.conditions.is_empty() {
            return Err("a rule needs at least one condition".into());
        }
        if self.actions.is_empty() && !self.stop_processing {
            return Err("a rule needs at least one action".into());
        }
        for condition in self.conditions.iter().chain(&self.exceptions) {
            let filled = condition
                .values
                .iter()
                .any(|value| !value.trim().is_empty());
            if condition.field.takes_words() && !filled {
                return Err(format!("{:?} needs at least one word", condition.field));
            }
            if condition.field.takes_size() && size_bytes(condition).is_none() {
                return Err(format!("{:?} needs a size in kilobytes", condition.field));
            }
        }
        for action in &self.actions {
            match action {
                RuleAction::MoveToFolder { folder_id } if folder_id.trim().is_empty() => {
                    return Err("moving needs a folder".into());
                }
                RuleAction::AddLabel { label_id } if label_id.trim().is_empty() => {
                    return Err("labelling needs a label".into());
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Whether evaluating the rule needs the message body.
    pub fn reads_body(&self) -> bool {
        self.conditions
            .iter()
            .chain(&self.exceptions)
            .any(|condition| condition.field.reads_body())
    }
}

/// The size condition's value: whole kilobytes, as bytes.
fn size_bytes(condition: &Condition) -> Option<i64> {
    let kilobytes: u32 = condition.values.first()?.trim().parse().ok()?;
    Some(i64::from(kilobytes) * 1024)
}

/// The facts of one message a rule can look at.
#[derive(Debug, Clone, Default)]
pub struct RuleMessage {
    pub account_id: String,
    pub message_id: String,
    pub thread_id: String,
    pub from_name: Option<String>,
    pub from_address: Option<String>,
    pub to: Option<String>,
    pub cc: Option<String>,
    pub subject: Option<String>,
    /// Plain-text body, filled only when a rule of the account reads it.
    pub body: Option<String>,
    pub has_attachments: bool,
    pub is_mailing_list: bool,
    pub is_meeting_invite: bool,
    pub size_bytes: Option<i64>,
}

/// A message's fields lower-cased once for every rule.
struct Prepared {
    from: String,
    from_address: String,
    to: String,
    cc: String,
    to_addresses: Vec<String>,
    cc_addresses: Vec<String>,
    subject: String,
    body: String,
    has_attachments: bool,
    is_mailing_list: bool,
    is_meeting_invite: bool,
    size_bytes: Option<i64>,
}

impl Prepared {
    fn new(message: &RuleMessage) -> Self {
        let lower = |text: &Option<String>| text.as_deref().unwrap_or_default().to_lowercase();
        let to = lower(&message.to);
        let cc = lower(&message.cc);
        Self {
            from: format!(
                "{} {}",
                lower(&message.from_name),
                lower(&message.from_address)
            ),
            from_address: lower(&message.from_address).trim().to_string(),
            to_addresses: addresses(&to),
            cc_addresses: addresses(&cc),
            to,
            cc,
            subject: lower(&message.subject),
            body: lower(&message.body),
            has_attachments: message.has_attachments,
            is_mailing_list: message.is_mailing_list,
            is_meeting_invite: message.is_meeting_invite,
            size_bytes: message.size_bytes,
        }
    }
}

/// Every address in a header value, whatever its form: `a@b`,
/// `Name <a@b>`, a comma or semicolon list, or a JSON array.
fn addresses(text: &str) -> Vec<String> {
    text.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | '<' | '>' | '"' | '[' | ']' | '\'')
    })
    .filter(|token| token.contains('@'))
    .map(|token| {
        token
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_string()
    })
    .filter(|token| token.contains('@'))
    .collect()
}

fn domain_of(address: &str) -> &str {
    address.rsplit_once('@').map_or("", |(_, domain)| domain)
}

enum Matcher {
    /// Lower-cased field contains one of the words.
    Contains(TextTarget, AhoCorasick),
    /// One address of the field, or the whole subject, is one of the values.
    Is(TextTarget, HashSet<String>),
    Domain(HashSet<String>),
    HasAttachment,
    IsMailingList,
    IsMeetingInvite,
    OnlyToMe,
    NotToMe,
    SizeOver(i64),
    SizeUnder(i64),
}

#[derive(Clone, Copy)]
enum TextTarget {
    From,
    To,
    Cc,
    ToOrCc,
    Subject,
    Body,
    SubjectOrBody,
}

impl TextTarget {
    fn of(field: Field) -> Option<Self> {
        Some(match field {
            Field::From => Self::From,
            Field::To => Self::To,
            Field::Cc => Self::Cc,
            Field::ToOrCc => Self::ToOrCc,
            Field::Subject => Self::Subject,
            Field::Body => Self::Body,
            Field::SubjectOrBody => Self::SubjectOrBody,
            _ => return None,
        })
    }

    fn texts(self, message: &Prepared) -> [&str; 2] {
        match self {
            Self::From => [&message.from, ""],
            Self::To => [&message.to, ""],
            Self::Cc => [&message.cc, ""],
            Self::ToOrCc => [&message.to, &message.cc],
            Self::Subject => [&message.subject, ""],
            Self::Body => [&message.body, ""],
            Self::SubjectOrBody => [&message.subject, &message.body],
        }
    }
}

fn lowered_values(values: &[String]) -> Vec<String> {
    values
        .iter()
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty())
        .collect()
}

impl Matcher {
    fn compile(condition: &Condition) -> Result<Self, String> {
        let values = lowered_values(&condition.values);
        Ok(match condition.field {
            Field::SenderDomain => Self::Domain(
                values
                    .into_iter()
                    .map(|value| value.trim_start_matches(['@', '.']).to_string())
                    .collect(),
            ),
            Field::HasAttachment => Self::HasAttachment,
            Field::IsMailingList => Self::IsMailingList,
            Field::IsMeetingInvite => Self::IsMeetingInvite,
            Field::OnlyToMe => Self::OnlyToMe,
            Field::NotToMe => Self::NotToMe,
            Field::SizeOver => Self::SizeOver(size_bytes(condition).ok_or("size")?),
            Field::SizeUnder => Self::SizeUnder(size_bytes(condition).ok_or("size")?),
            field => {
                let target = TextTarget::of(field).ok_or("field")?;
                match condition.op {
                    TextOp::Contains => Self::Contains(
                        target,
                        AhoCorasick::new(&values).map_err(|e| format!("rule words: {e}"))?,
                    ),
                    TextOp::Is => Self::Is(target, values.into_iter().collect()),
                }
            }
        })
    }

    fn holds(&self, message: &Prepared, me: &HashSet<String>) -> bool {
        match self {
            Self::Contains(target, automaton) => target
                .texts(message)
                .iter()
                .any(|text| !text.is_empty() && automaton.is_match(text)),
            Self::Is(target, values) => match target {
                TextTarget::From => values.contains(&message.from_address),
                TextTarget::To => message.to_addresses.iter().any(|a| values.contains(a)),
                TextTarget::Cc => message.cc_addresses.iter().any(|a| values.contains(a)),
                TextTarget::ToOrCc => message
                    .to_addresses
                    .iter()
                    .chain(&message.cc_addresses)
                    .any(|a| values.contains(a)),
                TextTarget::Subject => values.contains(message.subject.trim()),
                TextTarget::Body => values.contains(message.body.trim()),
                TextTarget::SubjectOrBody => {
                    values.contains(message.subject.trim()) || values.contains(message.body.trim())
                }
            },
            Self::Domain(domains) => {
                let domain = domain_of(&message.from_address);
                !domain.is_empty()
                    && domains.iter().any(|wanted| {
                        domain == wanted
                            || domain
                                .strip_suffix(wanted.as_str())
                                .is_some_and(|rest| rest.ends_with('.'))
                    })
            }
            Self::HasAttachment => message.has_attachments,
            Self::IsMailingList => message.is_mailing_list,
            Self::IsMeetingInvite => message.is_meeting_invite,
            Self::OnlyToMe => {
                message.cc_addresses.is_empty()
                    && !message.to_addresses.is_empty()
                    && message.to_addresses.iter().all(|a| me.contains(a))
            }
            Self::NotToMe => !message
                .to_addresses
                .iter()
                .chain(&message.cc_addresses)
                .any(|a| me.contains(a)),
            Self::SizeOver(bytes) => message.size_bytes.is_some_and(|size| size > *bytes),
            Self::SizeUnder(bytes) => message.size_bytes.is_some_and(|size| size < *bytes),
        }
    }
}

/// A rule ready to run.
pub struct CompiledRule {
    pub id: String,
    pub account_id: String,
    pub name: String,
    /// Mail dated before this (Unix ms) is left alone by the arrival sweep:
    /// a new rule acts on new mail, like Outlook's.
    pub active_since_ms: i64,
    pub spec: RuleSpec,
    match_all: bool,
    conditions: Vec<Matcher>,
    exceptions: Vec<Matcher>,
    reads_body: bool,
}

impl CompiledRule {
    pub fn compile(
        id: String,
        account_id: String,
        name: String,
        active_since_ms: i64,
        spec: RuleSpec,
    ) -> Result<Self, String> {
        spec.validate()?;
        let conditions = spec
            .conditions
            .iter()
            .map(Matcher::compile)
            .collect::<Result<_, _>>()?;
        let exceptions = spec
            .exceptions
            .iter()
            .map(Matcher::compile)
            .collect::<Result<_, _>>()?;
        Ok(Self {
            id,
            account_id,
            name,
            active_since_ms,
            match_all: spec.match_mode == MatchMode::All,
            reads_body: spec.reads_body(),
            spec,
            conditions,
            exceptions,
        })
    }

    pub fn reads_body(&self) -> bool {
        self.reads_body
    }

    fn matches(&self, message: &Prepared, me: &HashSet<String>) -> bool {
        let hit = if self.match_all {
            self.conditions.iter().all(|c| c.holds(message, me))
        } else {
            self.conditions.iter().any(|c| c.holds(message, me))
        };
        hit && !self.exceptions.iter().any(|c| c.holds(message, me))
    }
}

/// The rules of `rules` that match `message`, in order, up to and including
/// the first matching rule that stops processing. Rules of other accounts
/// are skipped. `me` holds the account's own addresses, lower-cased.
pub fn matching_rules<'r>(
    rules: &'r [CompiledRule],
    message: &RuleMessage,
    me: &HashSet<String>,
) -> Vec<&'r CompiledRule> {
    let prepared = Prepared::new(message);
    let mut hits = Vec::new();
    for rule in rules
        .iter()
        .filter(|rule| rule.account_id == message.account_id)
    {
        if rule.matches(&prepared, me) {
            hits.push(rule);
            if rule.spec.stop_processing {
                break;
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> RuleMessage {
        RuleMessage {
            account_id: "acc".into(),
            message_id: "m1".into(),
            thread_id: "t1".into(),
            from_name: Some("Billing Team".into()),
            from_address: Some("Invoices@Mail.Example.com".into()),
            to: Some("Me <me@example.org>".into()),
            cc: None,
            subject: Some("Votre facture de Décembre".into()),
            body: Some("Montant dû : 120 EUR".into()),
            has_attachments: true,
            is_mailing_list: false,
            is_meeting_invite: false,
            size_bytes: Some(300 * 1024),
        }
    }

    fn me() -> HashSet<String> {
        ["me@example.org".to_string()].into_iter().collect()
    }

    fn condition(field: Field, op: TextOp, values: &[&str]) -> Condition {
        Condition {
            field,
            op,
            values: values.iter().map(|v| (*v).to_string()).collect(),
        }
    }

    fn rule(id: &str, conditions: Vec<Condition>, stop: bool) -> CompiledRule {
        CompiledRule::compile(
            id.into(),
            "acc".into(),
            id.into(),
            0,
            RuleSpec {
                match_mode: MatchMode::All,
                conditions,
                exceptions: Vec::new(),
                actions: vec![RuleAction::MarkRead],
                stop_processing: stop,
            },
        )
        .expect("test step")
    }

    fn hits(rules: &[CompiledRule], message: &RuleMessage) -> Vec<String> {
        matching_rules(rules, message, &me())
            .into_iter()
            .map(|rule| rule.id.clone())
            .collect()
    }

    #[test]
    fn words_match_any_of_the_list_whatever_the_case_and_accents() {
        let rules = [
            rule(
                "a",
                vec![condition(
                    Field::Subject,
                    TextOp::Contains,
                    &["devis", "FACTURE"],
                )],
                false,
            ),
            rule(
                "b",
                vec![condition(Field::Subject, TextOp::Contains, &["décembre"])],
                false,
            ),
            rule(
                "c",
                vec![condition(Field::Subject, TextOp::Contains, &["janvier"])],
                false,
            ),
        ];
        assert_eq!(hits(&rules, &message()), ["a", "b"]);
    }

    #[test]
    fn exact_addresses_and_domains_compare_whole_parts() {
        let rules = [
            rule(
                "exact",
                vec![condition(
                    Field::From,
                    TextOp::Is,
                    &["invoices@mail.example.com"],
                )],
                false,
            ),
            rule(
                "partial-is-not-exact",
                vec![condition(
                    Field::From,
                    TextOp::Is,
                    &["invoices@example.com"],
                )],
                false,
            ),
            rule(
                "parent-domain",
                vec![condition(
                    Field::SenderDomain,
                    TextOp::Contains,
                    &["@example.com"],
                )],
                false,
            ),
            rule(
                "lookalike-domain",
                vec![condition(
                    Field::SenderDomain,
                    TextOp::Contains,
                    &["ample.com"],
                )],
                false,
            ),
        ];
        assert_eq!(hits(&rules, &message()), ["exact", "parent-domain"]);
    }

    #[test]
    fn any_mode_needs_one_condition_and_an_exception_cancels() {
        let spec = RuleSpec {
            match_mode: MatchMode::Any,
            conditions: vec![
                condition(Field::Subject, TextOp::Contains, &["absent"]),
                condition(Field::HasAttachment, TextOp::Contains, &[]),
            ],
            exceptions: vec![condition(Field::Body, TextOp::Contains, &["120 eur"])],
            actions: vec![RuleAction::Archive],
            stop_processing: false,
        };
        let any = CompiledRule::compile("r".into(), "acc".into(), "r".into(), 0, spec.clone())
            .expect("test step");
        assert!(matching_rules(std::slice::from_ref(&any), &message(), &me()).is_empty());
        let mut no_exception = spec;
        no_exception.exceptions.clear();
        let any = CompiledRule::compile("r".into(), "acc".into(), "r".into(), 0, no_exception)
            .expect("test step");
        assert_eq!(
            matching_rules(std::slice::from_ref(&any), &message(), &me()).len(),
            1
        );
    }

    #[test]
    fn stop_processing_ends_the_list_and_other_accounts_are_skipped() {
        let mut other = rule(
            "other-account",
            vec![condition(Field::HasAttachment, TextOp::Contains, &[])],
            false,
        );
        other.account_id = "someone-else".into();
        let rules = [
            other,
            rule(
                "first",
                vec![condition(Field::HasAttachment, TextOp::Contains, &[])],
                true,
            ),
            rule(
                "after",
                vec![condition(Field::HasAttachment, TextOp::Contains, &[])],
                false,
            ),
        ];
        assert_eq!(hits(&rules, &message()), ["first"]);
    }

    #[test]
    fn recipient_conditions_know_the_account_address() {
        let only = rule(
            "only",
            vec![condition(Field::OnlyToMe, TextOp::Contains, &[])],
            false,
        );
        let not = rule(
            "not",
            vec![condition(Field::NotToMe, TextOp::Contains, &[])],
            false,
        );
        let rules = [only, not];
        assert_eq!(hits(&rules, &message()), ["only"]);
        let mut copied = message();
        copied.cc = Some("boss@example.org, me@example.org".into());
        assert!(hits(&rules, &copied).is_empty());
        let mut list = message();
        list.to = Some(r#"["team@example.org"]"#.into());
        assert_eq!(hits(&rules, &list), ["not"]);
    }

    #[test]
    fn sizes_compare_in_kilobytes() {
        let over = rule(
            "over",
            vec![condition(Field::SizeOver, TextOp::Contains, &["200"])],
            false,
        );
        let under = rule(
            "under",
            vec![condition(Field::SizeUnder, TextOp::Contains, &["100"])],
            false,
        );
        assert_eq!(hits(&[over, under], &message()), ["over"]);
    }

    #[test]
    fn a_rule_without_condition_or_value_is_refused() {
        let empty = RuleSpec {
            match_mode: MatchMode::All,
            conditions: Vec::new(),
            exceptions: Vec::new(),
            actions: vec![RuleAction::Archive],
            stop_processing: false,
        };
        assert!(empty.validate().is_err());
        let blank_words = RuleSpec {
            conditions: vec![condition(Field::Subject, TextOp::Contains, &["  "])],
            ..empty.clone()
        };
        assert!(blank_words.validate().is_err());
        let no_action = RuleSpec {
            conditions: vec![condition(Field::HasAttachment, TextOp::Contains, &[])],
            actions: Vec::new(),
            ..empty
        };
        assert!(no_action.validate().is_err());
    }

    #[test]
    fn stored_documents_round_trip_and_the_first_format_is_read() {
        let spec = RuleSpec {
            match_mode: MatchMode::Any,
            conditions: vec![condition(
                Field::SenderDomain,
                TextOp::Contains,
                &["example.com"],
            )],
            exceptions: vec![condition(Field::IsMailingList, TextOp::Contains, &[])],
            actions: vec![
                RuleAction::MoveToFolder {
                    folder_id: "Label_9".into(),
                },
                RuleAction::MarkRead,
            ],
            stop_processing: true,
        };
        let (criteria, actions) = spec.to_json();
        assert_eq!(
            RuleSpec::from_json(&criteria, &actions).expect("test step"),
            spec
        );

        let legacy = RuleSpec::from_json(
            r#"{"from":"alice","subject":"report","hasAttachment":true}"#,
            r#"{"applyLabel":"Label_1","archive":true,"markRead":true}"#,
        )
        .expect("test step");
        assert_eq!(legacy.conditions.len(), 3);
        assert_eq!(
            legacy.actions,
            [
                RuleAction::AddLabel {
                    label_id: "Label_1".into()
                },
                RuleAction::MarkRead,
                RuleAction::Archive,
            ]
        );
    }

    #[test]
    fn hundreds_of_rules_over_hundreds_of_messages_stay_fast() {
        let rules: Vec<CompiledRule> = (0..300)
            .map(|index| {
                rule(
                    &format!("r{index}"),
                    vec![condition(
                        Field::SubjectOrBody,
                        TextOp::Contains,
                        &[&format!("word{index}"), &format!("other{index}")],
                    )],
                    false,
                )
            })
            .collect();
        let messages: Vec<RuleMessage> = (0..300)
            .map(|index| RuleMessage {
                subject: Some(format!("Subject word{index} here")),
                body: Some("x".repeat(1000)),
                ..message()
            })
            .collect();
        let started = std::time::Instant::now();
        let matched: usize = messages
            .iter()
            .map(|message| matching_rules(&rules, message, &me()).len())
            .sum();
        // word1 also matches word10..word19, word100.. and so on: every
        // message hits its own rule at least.
        assert!(matched >= 300);
        // 90 000 rule checks over 1 KB bodies, in a debug build too; tens of
        // seconds would mean the automata are rebuilt or the text
        // re-lowered per rule.
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
    }
}
