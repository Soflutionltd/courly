//! A French corpus that measures the checker: frequent mistakes with their
//! correction, and correct sentences that must stay untouched.
//!
//! The rule that matters most: an automatic fix is never wrong. A correct
//! sentence gets no automatic fix, and a faulty one is either fixed into its
//! correction or left for the writer. Run with `--nocapture` to see the
//! report for every sentence.

use std::collections::HashSet;
use std::fmt::Write as _;

use proofread::{Issue, IssueKind, Language, Proofreader};

/// What the checker does with a faulty sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// Nothing is reported.
    Missed,
    /// Reported, but no suggestion gives the correction.
    Flagged,
    /// A suggestion gives the correction; the writer applies it.
    Suggested,
    /// Fixed into the correction without asking.
    Automatic,
}

use Outcome::{Automatic, Flagged, Missed, Suggested};

/// Faulty sentence, its correction, and what the checker does with it, as
/// measured. Anything short of `Automatic` is a known gap: improving one is
/// welcome, the test then asks for the new outcome to be written down.
const MISTAKES: &[(&str, &str, Outcome)] = &[
    // ça and sa.
    ("Sa va bien.", "Ça va bien.", Automatic),
    (
        "Comment sa va depuis lundi.",
        "Comment ça va depuis lundi.",
        Automatic,
    ),
    ("Je pense que sa marche.", "Je pense que ça marche.", Missed),
    (
        "Regarde ce que sa fait.",
        "Regarde ce que ça fait.",
        Automatic,
    ),
    ("Sa me plaît beaucoup.", "Ça me plaît beaucoup.", Automatic),
    (
        "Si sa ira mieux demain.",
        "Si ça ira mieux demain.",
        Automatic,
    ),
    (
        "Comment sa se passe au bureau.",
        "Comment ça se passe au bureau.",
        Automatic,
    ),
    // ce and se.
    ("Il ce lève tôt.", "Il se lève tôt.", Automatic),
    (
        "Elle ce demande pourquoi.",
        "Elle se demande pourquoi.",
        Missed,
    ),
    ("Ils ce sont trompés.", "Ils se sont trompés.", Automatic),
    (
        "Se livre est passionnant.",
        "Ce livre est passionnant.",
        Missed,
    ),
    // a and à.
    ("C'est a toi de jouer.", "C'est à toi de jouer.", Suggested),
    (
        "Je vais a Paris demain.",
        "Je vais à Paris demain.",
        Suggested,
    ),
    ("Il à faim.", "Il a faim.", Automatic),
    (
        "Elle à reçu ton message.",
        "Elle a reçu ton message.",
        Automatic,
    ),
    ("Je pense a toi.", "Je pense à toi.", Suggested),
    // on and ont.
    (
        "Ils on mangé ensemble.",
        "Ils ont mangé ensemble.",
        Automatic,
    ),
    (
        "Elles on fini le dossier.",
        "Elles ont fini le dossier.",
        Automatic,
    ),
    (
        "Ont va au cinéma ce soir.",
        "On va au cinéma ce soir.",
        Suggested,
    ),
    (
        "Les clients qui on raison.",
        "Les clients qui ont raison.",
        Automatic,
    ),
    // Past participle and infinitive.
    (
        "Je suis aller au marché.",
        "Je suis allé au marché.",
        Suggested,
    ),
    (
        "Elle est tomber dans l'escalier.",
        "Elle est tombée dans l'escalier.",
        Automatic,
    ),
    (
        "Ils ont manger du pain.",
        "Ils ont mangé du pain.",
        Automatic,
    ),
    (
        "Nous avons parler au directeur.",
        "Nous avons parlé au directeur.",
        Suggested,
    ),
    (
        "Il a envoyer le contrat.",
        "Il a envoyé le contrat.",
        Automatic,
    ),
    (
        "J'ai oublier mon téléphone.",
        "J'ai oublié mon téléphone.",
        Automatic,
    ),
    ("Je vais mangé à midi.", "Je vais manger à midi.", Suggested),
    (
        "Il faut appelé le client.",
        "Il faut appeler le client.",
        Suggested,
    ),
    (
        "Pour envoyé le fichier, clique ici.",
        "Pour envoyer le fichier, clique ici.",
        Missed,
    ),
    (
        "Tu peux me rappelé demain.",
        "Tu peux me rappeler demain.",
        Suggested,
    ),
    // ces and c'est.
    (
        "Ces bien de te revoir.",
        "C'est bien de te revoir.",
        Automatic,
    ),
    ("Ces vrai.", "C'est vrai.", Automatic),
    // Missing auxiliary.
    ("Je les vu hier.", "Je les ai vus hier.", Missed),
    // et and est.
    ("Il et parti tôt.", "Il est parti tôt.", Automatic),
    ("Le dossier et prêt.", "Le dossier est prêt.", Missed),
    // Subject and verb.
    ("Tu peut venir demain.", "Tu peux venir demain.", Automatic),
    ("Je peut t'aider.", "Je peux t'aider.", Automatic),
    (
        "Il peux passer ce soir.",
        "Il peut passer ce soir.",
        Automatic,
    ),
    (
        "Je vous est reconnaissant.",
        "Je vous suis reconnaissant.",
        Automatic,
    ),
    ("Tu me fait rire.", "Tu me fais rire.", Automatic),
    ("Ils nous a aidés.", "Ils nous ont aidés.", Automatic),
    (
        "Les enfants joue dans le jardin.",
        "Les enfants jouent dans le jardin.",
        Suggested,
    ),
    (
        "Le chat mangent la souris.",
        "Le chat mange la souris.",
        Suggested,
    ),
    ("Nous somme prêts.", "Nous sommes prêts.", Flagged),
    ("Vous avez raisons.", "Vous avez raison.", Missed),
    // Determiner and noun.
    (
        "Les enfant sont partis.",
        "Les enfants sont partis.",
        Automatic,
    ),
    (
        "Ce sont des problème importants.",
        "Ce sont des problèmes importants.",
        Automatic,
    ),
    (
        "Il a vu une maisons blanche.",
        "Il a vu une maison blanche.",
        Suggested,
    ),
    (
        "Merci pour tes message.",
        "Merci pour tes messages.",
        Automatic,
    ),
    // Noun and adjective.
    (
        "Ce sont des problèmes important.",
        "Ce sont des problèmes importants.",
        Suggested,
    ),
    (
        "Il a acheté une maison blanc.",
        "Il a acheté une maison blanche.",
        Suggested,
    ),
    // Hypothetical si.
    (
        "Si j'aurais su, je serais venu.",
        "Si j'avais su, je serais venu.",
        Suggested,
    ),
    // Spelling slips.
    ("Je mange du beuf.", "Je mange du bœuf.", Automatic),
    ("On se voit demian.", "On se voit demain.", Automatic),
    (
        "Merci pour ton mesage.",
        "Merci pour ton message.",
        Automatic,
    ),
    (
        "Je t'appelle aujourdhui.",
        "Je t'appelle aujourd'hui.",
        Automatic,
    ),
    ("Je vais l'appeller.", "Je vais l'appeler.", Automatic),
    ("Voici mon frere.", "Voici mon frère.", Automatic),
    ("Il fait tres beau.", "Il fait très beau.", Automatic),
    ("À bientot.", "À bientôt.", Automatic),
    ("A bientôt.", "À bientôt.", Automatic),
    ("A demain.", "À demain.", Automatic),
    // Elisions.
    ("Je ai faim.", "J'ai faim.", Automatic),
    ("Le arbre est grand.", "L'arbre est grand.", Automatic),
];

/// Correct sentences, many of them close to a mistake above.
const CORRECT: &[&str] = &[
    "Ça va bien.",
    "Comment ça va depuis lundi.",
    "Sa voiture est rouge.",
    "Sa mère arrive demain.",
    "Il a pris sa veste.",
    "Elle range sa chambre.",
    "Il se lève tôt.",
    "Ce livre est passionnant.",
    "Ce matin, il pleuvait.",
    "Ce que tu dis est vrai.",
    "Elle se demande pourquoi.",
    "C'est à toi de jouer.",
    "Il a faim.",
    "Elle a reçu ton message.",
    "Je vais à Paris demain.",
    "Il a trois enfants.",
    "Ils ont mangé ensemble.",
    "On va au cinéma ce soir.",
    "On ne sait jamais.",
    "On a gagné.",
    "Les clients qui ont raison.",
    "Je suis allé au marché.",
    "Elle est tombée dans l'escalier.",
    "Ils ont mangé du pain.",
    "Nous avons parlé au directeur.",
    "Il a envoyé le contrat.",
    "J'ai oublié mon téléphone.",
    "Je vais manger à midi.",
    "Il faut appeler le client.",
    "Pour envoyer le fichier, clique ici.",
    "Tu peux me rappeler demain.",
    "C'est bien de te revoir.",
    "Ces livres sont à moi.",
    "Ces réunions durent trop longtemps.",
    "Je les ai vus hier.",
    "Je les vois demain.",
    "Il est parti tôt.",
    "Le dossier est prêt.",
    "Toi et moi, nous partons.",
    "Tu peux venir demain.",
    "Je peux t'aider.",
    "Il peut passer ce soir.",
    "Je vous suis reconnaissant.",
    "Tu me fais rire.",
    "Ils nous ont aidés.",
    "Les enfants jouent dans le jardin.",
    "Le chat mange la souris.",
    "Nous sommes prêts.",
    "Vous avez raison.",
    "Les enfants sont partis.",
    "Ce sont des problèmes importants.",
    "Il a vu une maison blanche.",
    "Merci pour tes messages.",
    "Il a acheté une maison blanche.",
    "Si j'avais su, je serais venu.",
    "Je me demande si j'aurais le temps.",
    "Je mange du bœuf.",
    "On se voit demain.",
    "Merci pour ton message.",
    "Je t'appelle aujourd'hui.",
    "Je vais l'appeler.",
    "Voici mon frère.",
    "Il fait très beau.",
    "À bientôt.",
    "J'ai faim.",
    "L'arbre est grand.",
    "Bonjour, je vous remercie pour votre retour.",
    "Je reviens vers vous dès que possible.",
    "Pouvez-vous me confirmer la date de la réunion.",
    "Vous trouverez le devis en pièce jointe.",
    "N'hésitez pas à me contacter si besoin.",
    "Je vous souhaite une bonne journée.",
    "Bien cordialement.",
    "Je suis disponible mardi après-midi.",
    "Le rendez-vous est déplacé à jeudi.",
    "Nous avons bien reçu votre paiement.",
    "La facture sera envoyée la semaine prochaine.",
    "Pourriez-vous me transmettre le document signé.",
    "Je n'ai pas encore eu le temps de regarder.",
    "Merci de me tenir au courant.",
    "Les fichiers sont trop lourds pour être envoyés.",
    "Elle m'a dit qu'elle viendrait.",
    "Il faut que tu viennes.",
    "Je ne sais pas si ça marchera.",
    "Ça me plaît beaucoup.",
    "Qu'en penses-tu.",
    "Quant à moi, je reste.",
    "Quand il viendra, on partira.",
    "Leur maison est grande.",
    "Je leur ai dit la vérité.",
    "Leurs enfants sont adorables.",
    "Où vas-tu ce soir.",
    "Tu viens ou tu restes.",
    "Elle s'est levée tôt.",
    "Ils se sont trompés.",
    "Elles ont fini le dossier.",
    "Les fenêtres grand ouvertes.",
    "Le père des enfants joue dans le jardin.",
    "Je les porte demain.",
    "Il y a beaucoup de monde.",
    "Ce n'est pas grave.",
    "J'espère que tu vas bien.",
    "Ça fait longtemps.",
    "C'est sa toute première fois.",
    "Il a pris sa propre voiture.",
    "Elle est plus grande que sa sœur.",
    "Je pense que sa marche est lente.",
    "Ce que vous proposez a du sens.",
    "Ce que je veux a toujours été clair.",
    "Mon compte est à découvert.",
    "Il est boucher.",
    "Il est conseiller municipal.",
    "Il a pouvoir de signer.",
    "La lettre qu'il a envoyée hier.",
    "Paul nous a envoyé le fichier.",
    "Pour elles on ferait tout.",
    "La personne à qui on a parlé.",
    "Elle et sa mère arrivent demain.",
    "Ces bien belles maisons sont à vendre.",
    "Ces pas de danse sont difficiles.",
    "Nous nous sommes trompés.",
    "Vous vous êtes trompés.",
    "Nous sommes partis tôt.",
    "Le client a peine à croire.",
    "Il faut manger.",
    "Je vais aller au marché.",
    "Il a fallu partir.",
    "Ça n'a rien à voir.",
    "Il y a eu un problème.",
    "Ce matin, elle a appelé.",
    "Elle se lève tôt.",
    "A et B sont deux options.",
];

/// Correct sentences that LanguageTool rules underline, with the rule:
/// known false alerts, never fixed automatically. Fixing one is welcome,
/// the test then asks for it to be removed from this list.
const KNOWN_FALSE_ALERTS: &[(&str, &str)] = &[
    (
        "Mon compte est à découvert.",
        "CAT_HOMONYMES_PARONYMES/A_ACCENT_A/1",
    ),
    (
        "Le client a peine à croire.",
        "CAT_HOMONYMES_PARONYMES/A_A_ACCENT/2",
    ),
    (
        "A et B sont deux options.",
        "CAT_HOMONYMES_PARONYMES/A_A_ACCENT/0",
    ),
];

fn check(proofreader: &Proofreader, text: &str) -> Vec<Issue> {
    proofreader.check(text, &HashSet::new())
}

/// `text` with `replacement` put over the characters in `range`.
fn replace_chars(text: &str, range: &std::ops::Range<usize>, replacement: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out: String = chars[..range.start].iter().collect();
    out.push_str(replacement);
    out.extend(&chars[range.end..]);
    out
}

/// `text` once every automatic fix is applied, from the end.
fn with_automatic_fixes(text: &str, issues: &[Issue]) -> String {
    let mut fixes: Vec<(&std::ops::Range<usize>, &str)> = issues
        .iter()
        .filter_map(|issue| issue.automatic_fix().map(|fix| (&issue.range, fix)))
        .collect();
    fixes.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    fixes
        .into_iter()
        .fold(text.to_owned(), |text, (range, fix)| {
            replace_chars(&text, range, fix)
        })
}

/// Straight and curly apostrophes are the same character to the writer.
fn same(left: &str, right: &str) -> bool {
    left.replace('’', "'") == right.replace('’', "'")
}

fn outcome(text: &str, corrected: &str, issues: &[Issue]) -> Result<Outcome, String> {
    let fixed = with_automatic_fixes(text, issues);
    if same(&fixed, corrected) {
        return Ok(Automatic);
    }
    if fixed != text {
        return Err(format!("automatic fixes gave {fixed:?}"));
    }
    if issues.is_empty() {
        return Ok(Missed);
    }
    let suggested = issues.iter().any(|issue| {
        issue
            .replacements
            .iter()
            .any(|replacement| same(&replace_chars(text, &issue.range, replacement), corrected))
    });
    Ok(if suggested { Suggested } else { Flagged })
}

fn describe(issues: &[Issue]) -> String {
    issues
        .iter()
        .map(|issue| {
            let kind = match issue.kind {
                IssueKind::Spelling => "spelling",
                IssueKind::Grammar => issue.rule.as_deref().unwrap_or("grammar"),
            };
            let auto = if issue.automatic { " auto" } else { "" };
            format!("{kind}{auto} {:?} -> {:?}", issue.range, issue.replacements)
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[test]
fn french_corpus() {
    let proofreader = Proofreader::load(Language::French).expect("French data loads");
    let mut report = String::new();
    let mut failures = Vec::new();
    let mut counts = [0usize; 4];

    for &(text, corrected, expected) in MISTAKES {
        let issues = check(&proofreader, text);
        match outcome(text, corrected, &issues) {
            Ok(found) => {
                counts[found as usize] += 1;
                let _ = writeln!(report, "{found:?}\t{text}\t{}", describe(&issues));
                if found != expected {
                    failures.push(format!(
                        "{text:?}: expected {expected:?}, got {found:?} ({})",
                        describe(&issues)
                    ));
                }
            }
            Err(wrong) => failures.push(format!(
                "{text:?}: {wrong}, expected {corrected:?} ({})",
                describe(&issues)
            )),
        }
    }

    let mut false_alerts = 0;
    for &text in CORRECT {
        let issues = check(&proofreader, text);
        if issues.iter().any(|issue| issue.automatic) {
            failures.push(format!(
                "{text:?} is correct but gets an automatic fix ({})",
                describe(&issues)
            ));
        }
        if !issues.is_empty() {
            false_alerts += 1;
            let _ = writeln!(report, "FalseAlert\t{text}\t{}", describe(&issues));
        }
        let rules: Vec<&str> = issues
            .iter()
            .map(|issue| issue.rule.as_deref().unwrap_or("spelling"))
            .collect();
        let known: Vec<&str> = KNOWN_FALSE_ALERTS
            .iter()
            .filter(|(known_text, _)| *known_text == text)
            .map(|(_, rule)| *rule)
            .collect();
        if rules != known {
            failures.push(format!(
                "{text:?} is correct: expected the known alerts {known:?}, got {}",
                describe(&issues)
            ));
        }
    }

    println!("{report}");
    println!(
        "mistakes: {} automatic, {} suggested, {} flagged, {} missed; correct sentences: {false_alerts} of {} with an alert",
        counts[Automatic as usize],
        counts[Suggested as usize],
        counts[Flagged as usize],
        counts[Missed as usize],
        CORRECT.len(),
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
