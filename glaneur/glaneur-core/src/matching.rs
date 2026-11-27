//! Retrouver une musique YouTube chez Deezer : on devine l'artiste et le
//! titre d'après le titre de la vidéo et la chaîne, on interroge Deezer de
//! plusieurs façons, puis on classe les morceaux trouvés du plus probable au
//! moins probable (titre, artiste, durée, popularité).

use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization;

use crate::deezer::{self, Track};
use crate::video::Video;

/// Au-dessus, le premier candidat est retenu sans demander (playlists…).
pub const CONFIDENT: f32 = 0.75;

/// Ce que l'on devine d'un titre de vidéo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guess {
    pub artist: Option<String>,
    pub title: String,
}

/// Minuscules, sans accents ni ponctuation, espaces simples.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = true;
    for c in s.nfd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)) {
        let c = match c {
            'ß' => 's',
            'æ' | 'Æ' => 'a',
            'œ' | 'Œ' => 'o',
            'ø' | 'Ø' => 'o',
            '$' => 's',
            _ => c,
        };
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
            space = false;
        } else if !space && c != '\'' && c != '’' {
            out.push(' ');
            space = true;
        }
    }
    out.trim_end().to_string()
}

/// Mots qui décrivent la vidéo et non le morceau.
const NOISE: &[&str] = &[
    "official",
    "officiel",
    "officielle",
    "video",
    "clip",
    "audio",
    "lyrics",
    "lyric",
    "paroles",
    "visualizer",
    "visualiser",
    "hd",
    "hq",
    "4k",
    "mv",
    "videoclip",
    "explicit",
    "remastered",
    "remaster",
    "music",
    "musique",
    "full",
    "version",
    "color",
    "coded",
    "subtitulado",
    "letra",
    "legendado",
    "oficial",
    "clipe",
];

/// Versions différentes d'un même morceau : à ne pas confondre.
const VERSIONS: &[&str] = &[
    "live",
    "remix",
    "cover",
    "acoustic",
    "acoustique",
    "instrumental",
    "karaoke",
    "nightcore",
    "slowed",
    "sped",
    "reverb",
    "extended",
    "unplugged",
    "orchestral",
    "piano",
    "8d",
];

fn is_noise_group(content: &str) -> bool {
    let words: Vec<String> = normalize(content).split(' ').map(String::from).collect();
    !words.is_empty() && words.iter().all(|w| NOISE.contains(&w.as_str()) || w.chars().all(|c| c.is_ascii_digit()))
}

/// Retire les « (Official Video) », « [Clip officiel] », « | Label »…
pub fn clean_title(title: &str) -> String {
    let mut out = String::new();
    let mut rest = title;
    // Parenthèses et crochets dont tout le contenu est du « bruit ».
    while let Some(open) = rest.find(['(', '[', '【']) {
        let close_char = match rest[open..].chars().next() {
            Some('(') => ')',
            Some('[') => ']',
            _ => '】',
        };
        let after_open = open + rest[open..].chars().next().map_or(1, char::len_utf8);
        let Some(close) = rest[after_open..].find(close_char).map(|i| after_open + i) else { break };
        out.push_str(&rest[..open]);
        if !is_noise_group(&rest[after_open..close]) {
            out.push_str(&rest[open..close + close_char.len_utf8()]);
        }
        rest = &rest[close + close_char.len_utf8()..];
    }
    out.push_str(rest);
    // « Titre | Label » ou « Titre // Chaîne » : on garde le début.
    let out = [" | ", " // ", " ｜ "].iter().fold(out, |s, sep| s.split(sep).next().unwrap_or("").to_string());
    // Mots de bruit en fin de titre, hors parenthèses (« … Official Video »).
    let mut words: Vec<&str> = out.split_whitespace().collect();
    while words.last().is_some_and(|w| NOISE.contains(&normalize(w).as_str()) || *w == "-" || *w == "–") {
        words.pop();
    }
    words.join(" ")
}

/// Nom d'artiste tiré du nom de la chaîne (« Stromae - Topic », « StromaeVEVO »).
pub fn channel_artist(channel: &str) -> String {
    let mut name = channel.trim();
    for suffix in [" - Topic", " - Thème", "VEVO", " Official", " Officiel", " (Official)"] {
        if let Some(s) = name.strip_suffix(suffix) {
            name = s.trim();
        }
    }
    name.to_string()
}

/// Retire « feat. X » / « ft. X » d'un titre.
fn strip_featuring(s: &str) -> String {
    let lower = s.to_lowercase();
    let cut = [" feat. ", " feat ", " ft. ", " ft ", " featuring ", " (feat. ", " (ft. ", " [feat. "]
        .iter()
        .filter_map(|m| lower.find(m))
        .min();
    match cut {
        Some(i) if s.is_char_boundary(i) => s[..i].trim().to_string(),
        _ => s.to_string(),
    }
}

/// Devine l'artiste et le titre.
pub fn guess(title: &str, channel: Option<&str>) -> Guess {
    let cleaned = clean_title(title);
    for sep in [" - ", " – ", " — ", " ~ ", " -- "] {
        if let Some((a, t)) = cleaned.split_once(sep) {
            let (a, t) = (a.trim(), t.trim().trim_matches(['"', '“', '”']));
            if !a.is_empty() && !t.is_empty() {
                return Guess { artist: Some(a.to_string()), title: strip_featuring(t) };
            }
        }
    }
    // « Artiste "Titre" ».
    if let Some(start) = cleaned.find(['"', '“'])
        && let Some(len) = cleaned[start + 1..].find(['"', '”'])
    {
        let a = cleaned[..start].trim();
        let t = &cleaned[start + 1..start + 1 + len];
        if !a.is_empty() && !t.trim().is_empty() {
            return Guess { artist: Some(a.to_string()), title: t.trim().to_string() };
        }
    }
    let artist = channel.map(channel_artist).filter(|a| !a.is_empty());
    Guess { artist, title: strip_featuring(&cleaned) }
}

fn bigrams(s: &str) -> Vec<(char, char)> {
    let chars: Vec<char> = s.chars().collect();
    chars.windows(2).map(|w| (w[0], w[1])).collect()
}

/// Ressemblance de deux textes déjà normalisés (Dice sur les paires de
/// lettres), de 0 à 1.
fn dice(a: &str, b: &str) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let (x, y) = (bigrams(a), bigrams(b));
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    let mut pool = y.clone();
    let mut common = 0;
    for g in &x {
        if let Some(i) = pool.iter().position(|h| h == g) {
            pool.swap_remove(i);
            common += 1;
        }
    }
    2.0 * common as f32 / (x.len() + y.len()) as f32
}

/// `needle` apparaît en mots entiers dans `haystack` (normalisés).
fn contains_words(haystack: &str, needle: &str) -> bool {
    !needle.is_empty() && format!(" {haystack} ").contains(&format!(" {needle} "))
}

fn versions(norm: &str) -> HashSet<&'static str> {
    norm.split(' ').filter_map(|w| VERSIONS.iter().find(|v| **v == w).copied()).collect()
}

/// L'invité d'un titre (« … (feat. X) »), normalisé.
fn featured(title: &str) -> Option<String> {
    let lower = title.to_lowercase();
    let start =
        ["feat. ", "featuring ", "ft. ", "feat "].iter().filter_map(|m| lower.find(m).map(|i| i + m.len())).min()?;
    let rest = title.get(start..)?;
    let name = rest.split([')', ']', ',', '&']).next().unwrap_or("");
    Some(normalize(name)).filter(|n| !n.is_empty())
}

/// Un morceau Deezer et sa note (0 à 1).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Candidate {
    pub track: Track,
    pub score: f32,
}

/// Ce à quoi on compare les morceaux.
#[derive(Clone, Debug)]
pub struct Target {
    pub title: String,
    pub channel: Option<String>,
    /// Durée de la vidéo et, si on la coupe, du passage gardé.
    pub durations: Vec<f64>,
}

impl Target {
    pub fn of(video: &Video, range: Option<(f64, f64)>) -> Target {
        let mut durations: Vec<f64> = video.duration.into_iter().collect();
        if let Some((a, b)) = range {
            durations.push(b - a);
        }
        Target { title: video.title.clone(), channel: video.channel.clone(), durations }
    }
}

/// Note d'un morceau.
pub fn score(target: &Target, track: &Track) -> f32 {
    let g = guess(&target.title, target.channel.as_deref());
    let full = normalize(&format!("{} {}", target.title, target.channel.as_deref().unwrap_or("")));
    let clean = normalize(&clean_title(&target.title));
    let g_title = normalize(&g.title);
    let g_bare = normalize(&strip_brackets(&g.title));
    let short = normalize(if track.title_short.is_empty() { &track.title } else { &track.title_short });
    let long = normalize(&track.title);
    let artist = normalize(&track.artist.name);

    let title_score = if short.len() >= 2 && contains_words(&clean, &short) {
        // Le titre Deezer est dans celui de la vidéo : d'autant plus sûr qu'il
        // en couvre une grande partie.
        0.85 + 0.15 * dice(&g_title, &short).max(dice(&clean, &short))
    } else {
        dice(&g_title, &short).max(dice(&g_title, &long)).max(dice(&g_bare, &short))
    };
    let artist_score = if contains_words(&full, &artist) {
        1.0
    } else {
        // Plusieurs artistes chez Deezer (« A & B ») : le premier suffit.
        let first = normalize(track.artist.name.split([',', '&']).next().unwrap_or(""));
        let guessed = g.artist.as_deref().map(normalize).unwrap_or_default();
        if contains_words(&full, &first) { 0.9 } else { dice(&guessed, &artist) }
    };
    let duration_score = target
        .durations
        .iter()
        .map(|d| {
            let delta = (d - track.duration as f64).abs();
            if delta <= 3.0 { 1.0 } else { (1.0 - (delta - 3.0) / 40.0).max(0.0) as f32 }
        })
        .fold(None, |best: Option<f32>, s| Some(best.map_or(s, |b| b.max(s))))
        .unwrap_or(0.5);
    let popularity = ((track.rank as f32 + 1.0).log10() / 6.0).min(1.0);

    let mut score = 0.45 * title_score + 0.35 * artist_score + 0.15 * duration_score + 0.05 * popularity;
    // Remix, live, reprise… d'un seul côté : pas le même enregistrement.
    let (yt_versions, dz_versions) = (versions(&normalize(&target.title)), versions(&long));
    let mismatched = yt_versions.symmetric_difference(&dz_versions).count();
    score *= 0.88f32.powi(mismatched as i32);
    // Un invité chez Deezer absent de la vidéo : sans doute une autre version.
    if let Some(guest) = featured(&track.title)
        && !contains_words(&full, &guest)
    {
        score *= 0.93;
    }
    score.clamp(0.0, 1.0)
}

/// Le texte sans ce qui est entre parenthèses ou crochets.
fn strip_brackets(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    for c in s.chars() {
        match c {
            '(' | '[' | '【' => depth += 1,
            ')' | ']' | '】' => depth = depth.saturating_sub(1),
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Recherches à faire chez Deezer, de la plus précise à la plus large.
pub fn queries(target: &Target) -> Vec<String> {
    let g = guess(&target.title, target.channel.as_deref());
    let mut out = Vec::new();
    let quote = |s: &str| s.replace('"', " ");
    // « Formidable (ceci n'est pas une leçon) » : Deezer connaît « Formidable ».
    let bare = strip_brackets(&g.title);
    if let Some(artist) = &g.artist {
        out.push(format!("artist:\"{}\" track:\"{}\"", quote(artist), quote(&g.title)));
        if !bare.is_empty() && bare != g.title {
            out.push(format!("artist:\"{}\" track:\"{}\"", quote(artist), quote(&bare)));
        }
        out.push(format!("{} {}", artist, g.title));
        if !bare.is_empty() && bare != g.title {
            out.push(format!("{artist} {bare}"));
        }
    }
    out.push(g.title.clone());
    let clean = clean_title(&target.title);
    if !out.contains(&clean) {
        out.push(clean);
    }
    out.dedup();
    out
}

/// Classe des morceaux, du plus probable au moins probable.
pub fn rank(target: &Target, tracks: Vec<Track>) -> Vec<Candidate> {
    // Le même morceau sort souvent plusieurs fois (rééditions d'un album au
    // même nom…) : un seul suffit.
    let mut seen = HashSet::new();
    let mut out: Vec<Candidate> = tracks
        .into_iter()
        .filter(|t| {
            seen.insert((normalize(&t.artist.name), normalize(&t.title), normalize(&t.album.title), t.duration))
        })
        .map(|track| Candidate { score: score(target, &track), track })
        .collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.track.rank.cmp(&a.track.rank)));
    out
}

/// Interroge Deezer et classe ce qu'il trouve. Une erreur seulement si
/// toutes les recherches échouent.
pub fn find(target: &Target) -> Result<Vec<Candidate>, String> {
    let mut tracks = Vec::new();
    let mut error = None;
    for (i, q) in queries(target).iter().enumerate() {
        match deezer::search(q, 10) {
            Ok(found) => tracks.extend(found),
            Err(e) => error = Some(e),
        }
        // La recherche précise a suffi : inutile d'élargir.
        if i <= 1 && rank(target, tracks.clone()).first().is_some_and(|c| c.score >= 0.9) {
            break;
        }
    }
    if tracks.is_empty()
        && let Some(e) = error
    {
        return Err(e);
    }
    Ok(rank(target, tracks))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deezer::{Album, Artist};

    fn track(id: u64, title: &str, short: &str, artist: &str, duration: u32, rank: u64) -> Track {
        Track {
            id,
            title: title.into(),
            title_short: short.into(),
            duration,
            rank,
            artist: Artist { id: 0, name: artist.into() },
            album: Album { id: 0, title: String::new(), cover_small: None, cover_medium: None, cover_xl: None },
        }
    }

    #[test]
    fn normalizes() {
        assert_eq!(normalize("  Ça  C'est l'Été !! "), "ca cest lete");
        assert_eq!(normalize("Beyoncé – Halo"), "beyonce halo");
    }

    #[test]
    fn cleans_titles() {
        assert_eq!(clean_title("Stromae - Alors on danse (Official Video)"), "Stromae - Alors on danse");
        assert_eq!(clean_title("Angèle - Balance ton quoi [Clip Officiel]"), "Angèle - Balance ton quoi");
        assert_eq!(clean_title("Daft Punk - Get Lucky (Radio Edit)"), "Daft Punk - Get Lucky (Radio Edit)");
        assert_eq!(clean_title("Song (Official Music Video 4K) | Some Label"), "Song");
        assert_eq!(clean_title("Artist - Song Official Video"), "Artist - Song");
        assert_eq!(clean_title("BELLAKEO (Video Oficial) - Peso Pluma"), "BELLAKEO - Peso Pluma");
    }

    #[test]
    fn guesses() {
        let g = guess("Stromae - Alors on danse (Official Video)", Some("Stromae"));
        assert_eq!(g, Guess { artist: Some("Stromae".into()), title: "Alors on danse".into() });
        let g = guess("Get Lucky", Some("Daft Punk - Topic"));
        assert_eq!(g, Guess { artist: Some("Daft Punk".into()), title: "Get Lucky".into() });
        let g = guess("Bruno Mars - Uptown Funk ft. Mark Ronson", None);
        assert_eq!(g.title, "Uptown Funk");
        let g = guess("Orelsan \"La quête\" (clip officiel)", None);
        assert_eq!(g, Guess { artist: Some("Orelsan".into()), title: "La quête".into() });
    }

    #[test]
    fn ranks_the_right_song_first() {
        let target = Target {
            title: "Stromae - Alors on danse (Official Video)".into(),
            channel: Some("Stromae".into()),
            durations: vec![235.0],
        };
        let ranked = rank(
            &target,
            vec![
                track(1, "Alors On Danse (feat. Stromae)", "Alors On Danse (feat. Stromae)", "Dubdogz", 168, 597035),
                track(2, "Alors on danse (Radio Edit)", "Alors on danse", "Stromae", 208, 952441),
                track(3, "Alors on danse (Live)", "Alors on danse", "Stromae", 260, 10000),
                track(4, "Papaoutai", "Papaoutai", "Stromae", 232, 900000),
            ],
        );
        let order: Vec<u64> = ranked.iter().map(|c| c.track.id).collect();
        assert_eq!(order[0], 2, "{ranked:#?}");
        assert!(ranked[0].score >= CONFIDENT, "{ranked:#?}");
        assert_eq!(order[1], 3, "le live après l'original : {ranked:#?}");
    }

    #[test]
    fn brackets_in_the_song_title() {
        let target = Target {
            title: "Stromae - Formidable (ceci n'est pas une leçon)".into(),
            channel: Some("Stromae".into()),
            durations: vec![294.0],
        };
        assert_eq!(queries(&target)[1], "artist:\"Stromae\" track:\"Formidable\"");
        let ranked = rank(
            &target,
            vec![
                track(1, "Formidable", "Formidable", "Stromae", 214, 800000),
                track(2, "Formidable (ceci n'est pas une chanson triste)", "Formidable", "Souldia", 210, 1000),
            ],
        );
        assert_eq!(ranked[0].track.id, 1);
        assert!(ranked[0].score >= CONFIDENT, "{ranked:#?}");
    }

    #[test]
    fn query_list() {
        let target =
            Target { title: "Stromae - Alors on danse (Official Video)".into(), channel: None, durations: vec![] };
        assert_eq!(
            queries(&target),
            vec![
                "artist:\"Stromae\" track:\"Alors on danse\"",
                "Stromae Alors on danse",
                "Alors on danse",
                "Stromae - Alors on danse",
            ]
        );
    }
}
