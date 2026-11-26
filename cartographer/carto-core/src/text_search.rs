//! Recherche par mots dans le plan (noms et descriptions des nœuds, noms des
//! passages, notes), tolérante : majuscules, accents, espaces et
//! ponctuation sont ignorés, et les fautes de frappe sont rattrapées par la
//! distance de Levenshtein.

use crate::{NodeId, NoteId, Plan};

/// Minuscules, sans accents, ponctuation remplacée par des espaces, un seul
/// espace entre les mots, sans espace au début ni à la fin.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = true; // pas d'espace en tête
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = fold_accent(c);
        if c.is_alphanumeric() {
            out.push(c);
            space = false;
        } else if !space {
            out.push(' ');
            space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Lettre sans son accent (latin courant).
fn fold_accent(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        'œ' => 'o',
        'æ' => 'a',
        _ => c,
    }
}

/// Distance de Levenshtein (insertions, suppressions, substitutions).
pub fn levenshtein(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != cb);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Ressemblance d'un texte (normalisé) à une requête (normalisée) : 0 pour
/// une correspondance exacte, plus haut = moins bien ; `None` si trop loin.
///
/// On compare la requête à chaque suite de mots consécutifs du texte (autant
/// de mots que la requête), et chaque mot de la requête au début des mots
/// du texte (« apé » trouve « apéro »).
pub fn score(query: &str, text: &str) -> Option<f32> {
    if query.is_empty() || text.is_empty() {
        return None;
    }
    if text == query {
        return Some(0.0);
    }
    if text.contains(query) {
        // Dedans, au début d'un mot de préférence.
        let at_word = text.split(' ').any(|w| w.starts_with(query)) || text.contains(&format!(" {query}"));
        return Some(if at_word { 0.05 } else { 0.1 });
    }
    let words: Vec<&str> = text.split(' ').collect();
    let n = query.split(' ').count().min(words.len());
    let qlen = query.chars().count() as f32;
    let best = (0..=words.len() - n)
        .map(|i| {
            let window = words[i..i + n].join(" ");
            // Fautes de frappe sur la requête entière, ou requête plus courte
            // que le mot (début de mot avec une faute).
            let full = levenshtein(query, &window);
            let prefix: String = window.chars().take(query.chars().count()).collect();
            let start = levenshtein(query, &prefix) as f32 + 0.5;
            (full as f32).min(start)
        })
        .fold(f32::INFINITY, f32::min);
    let relative = best / qlen;
    // Une faute pour 3 lettres au plus.
    (relative <= 0.34).then_some(0.2 + relative)
}

/// Ce qu'une recherche peut trouver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Node(NodeId),
    Edge(NodeId, NodeId),
    Note(NoteId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub target: Target,
    /// Texte trouvé (tel qu'écrit dans le plan).
    pub text: String,
    /// Position sur le plan.
    pub pos: [f32; 2],
    /// Ressemblance (0 = exacte ; plus haut = moins bien).
    pub score: f32,
}

/// Cherche `query` dans le plan ; `extra` ajoute des textes rattachés à un
/// nœud (ex. notes de terrain). Résultats du meilleur au moins bon, au plus
/// `max`, un par élément.
pub fn search(plan: &Plan, extra: &[(NodeId, String)], query: &str, max: usize) -> Vec<Hit> {
    let q = normalize(query);
    if q.is_empty() {
        return vec![];
    }
    let mut hits: Vec<Hit> = vec![];
    let mut consider = |target: Target, text: &str, pos: [f32; 2], penalty: f32| {
        if let Some(s) = score(&q, &normalize(text)) {
            let s = s + penalty;
            match hits.iter_mut().find(|h| h.target == target) {
                Some(h) if h.score <= s => {}
                Some(h) => *h = Hit { target, text: text.to_owned(), pos, score: s },
                None => hits.push(Hit { target, text: text.to_owned(), pos, score: s }),
            }
        }
    };
    for n in &plan.nodes {
        let pos = n.area.as_ref().map_or(n.pos, |a| a.label_pos(n.pos));
        consider(Target::Node(n.id), &n.name, pos, 0.0);
        // Description : un peu moins bien qu'un nom.
        consider(Target::Node(n.id), &n.description, pos, 0.1);
    }
    for e in &plan.edges {
        if e.name.is_empty() {
            continue;
        }
        let (Some(a), Some(b)) = (plan.end_pos(e, e.a), plan.end_pos(e, e.b)) else { continue };
        consider(Target::Edge(e.a, e.b), &e.name, [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0], 0.0);
    }
    for n in &plan.notes {
        consider(Target::Note(n.id), &n.text, n.pos, 0.05);
    }
    for (id, text) in extra {
        if let Some(n) = plan.node(*id) {
            consider(Target::Node(*id), text, n.pos, 0.1);
        }
    }
    hits.sort_by(|a, b| a.score.total_cmp(&b.score));
    hits.truncate(max);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization() {
        assert_eq!(normalize("  Salle de  L'APÉRO\t!"), "salle de l apero");
        assert_eq!(normalize("Rue d'Assas — côté Nord"), "rue d assas cote nord");
        assert_eq!(normalize(" … "), "");
    }

    #[test]
    fn distances() {
        assert_eq!(levenshtein("apero", "apero"), 0);
        assert_eq!(levenshtein("apro", "apero"), 1);
        assert_eq!(levenshtein("chatiere", "chatier"), 1);
        assert_eq!(levenshtein("", "abc"), 3);
    }

    #[test]
    fn scores() {
        let s = |q: &str, t: &str| score(&normalize(q), &normalize(t));
        assert_eq!(s("apéro", "Apéro"), Some(0.0));
        // Inclus, en début de mot.
        assert!(s("apero", "Salle de l'apéro").unwrap() < 0.1);
        assert!(s("ape", "Salle de l'apéro").unwrap() < 0.1);
        // Une faute de frappe.
        assert!(s("aprro", "Salle de l'apéro").is_some());
        assert!(s("chatire", "Chatière bunker").is_some());
        // Trop différent.
        assert!(s("puits", "Salle de l'apéro").is_none());
        assert!(s("x", "Salle").is_none());
    }

    #[test]
    fn plan_search_ranks_best_first() {
        let mut p = Plan::sample();
        let salle = p.nodes.iter().find(|n| n.name == "Salle").unwrap().id;
        p.node_mut(salle).unwrap().name = "Salle de l'apéro".into();
        let puits = p.nodes.iter().find(|n| n.name == "Puits").unwrap().id;
        p.node_mut(puits).unwrap().description = "Puits à eau, près de l'apéro".into();
        let hits = search(&p, &[], "apero", 5);
        assert_eq!(hits[0].target, Target::Node(salle));
        assert_eq!(hits[1].target, Target::Node(puits)); // description : après
        // Note du plan d'exemple, avec une faute.
        let hits = search(&p, &[], "plafon bas", 5);
        assert!(matches!(hits[0].target, Target::Note(_)));
        // Texte rattaché à un nœud (note de terrain).
        let entree = p.nodes.iter().find(|n| n.name == "Entrée").unwrap().id;
        let hits = search(&p, &[(entree, "Grille cassée".into())], "grille", 5);
        assert_eq!(hits[0].target, Target::Node(entree));
        assert!(search(&p, &[], "   ", 5).is_empty());
    }
}
