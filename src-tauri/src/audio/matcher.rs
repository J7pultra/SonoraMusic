use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::auth::sapisid::unix_timestamp_secs;

pub const MIN_ACCEPTABLE_SCORE: i32 = 65;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MatchSourceKind {
    YouTube,
    SoundCloud,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeMatchRecord {
    pub source: MatchSourceKind,
    pub resolved_id: String,
    pub matched_title: String,
    pub matched_artist: String,
    #[serde(default)]
    pub duration_secs: u64,
    #[serde(default)]
    pub thumbnail_url: String,
    #[serde(default)]
    pub score: i32,
    #[serde(default)]
    pub pinned_by_user: bool,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyBridgeMatchRecord {
    pub video_id: String,
    pub matched_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StoredBridgeMatchEntry {
    Rich(BridgeMatchRecord),
    Legacy(LegacyBridgeMatchRecord),
}

impl StoredBridgeMatchEntry {
    pub fn into_record(self) -> BridgeMatchRecord {
        match self {
            Self::Rich(r) => r,
            Self::Legacy(old) => BridgeMatchRecord {
                source: MatchSourceKind::YouTube,
                resolved_id: old.video_id,
                matched_title: String::new(),
                matched_artist: String::new(),
                duration_secs: 0,
                thumbnail_url: String::new(),
                score: MIN_ACCEPTABLE_SCORE,
                pinned_by_user: false,
                updated_at: old.matched_at as i64,
            },
        }
    }
}

/// Clean user-facing audio version candidate returned to the UI modal (no internal debug/score fields).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioVersionCandidate {
    pub source: MatchSourceKind,
    pub resolved_id: String,
    pub title: String,
    pub artist: String,
    pub duration_secs: Option<u64>,
    pub thumbnail_url: String,
}

#[derive(Debug, Clone)]
pub struct CandidateInput {
    pub source: MatchSourceKind,
    pub resolved_id: String,
    pub title: String,
    pub artist_or_channel: String,
    pub duration_secs: Option<u64>,
    pub thumbnail_url: String,
    pub isrc_matched: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VersionTag {
    Remix,
    Live,
    Acoustic,
    Slowed,
    Reverb,
    SpedUp,
    Nightcore,
    Instrumental,
    Karaoke,
    Cover,
    Extended,
    Mashup,
    EightD,
    Demo,
    Acapella,
    Vip,
    Bootleg,
    Edit,
}

const ALL_VERSION_RULES: &[(VersionTag, &[&str])] = &[
    (VersionTag::Remix, &["remix", "rmx", "rework"]),
    (VersionTag::Live, &["live", "en vivo", "ao vivo", "concierto", "concert"]),
    (VersionTag::Acoustic, &["acoustic", "acustico", "acustica", "unplugged"]),
    (VersionTag::Slowed, &["slowed", "slow down", "desacelerada"]),
    (VersionTag::Reverb, &["reverb", "reverberation"]),
    (VersionTag::SpedUp, &["sped up", "speed up", "spedup", "acelerada"]),
    (VersionTag::Nightcore, &["nightcore"]),
    (VersionTag::Instrumental, &["instrumental", "karaoke instr"]),
    (VersionTag::Karaoke, &["karaoke"]),
    (VersionTag::Cover, &["cover"]),
    (VersionTag::Extended, &["extended", "extended mix", "club mix"]),
    (VersionTag::Mashup, &["mashup"]),
    (VersionTag::EightD, &["8d", "8d audio", "audio 8d"]),
    (VersionTag::Demo, &["demo"]),
    (VersionTag::Acapella, &["acapella", "a capella", "acappella"]),
    (VersionTag::Vip, &["vip mix", "vip edit", "vip"]),
    (VersionTag::Bootleg, &["bootleg"]),
    (VersionTag::Edit, &["radio edit", "club edit", "dj edit", "edit"]),
];

const NOISE_PHRASES: &[&str] = &[
    "official music video",
    "official lyric video",
    "official video",
    "official audio",
    "official visualizer",
    "video oficial",
    "audio oficial",
    "letra oficial",
    "lyric video",
    "lyrics",
    "letra",
    "visualizer",
    "remastered",
    "remasterizado",
    "remasterizada",
    "remaster",
    "explicit",
    "single version",
    "album version",
    "radio edit",
    "from the motion picture",
    "bonus track",
    "deluxe edition",
    "high quality",
    "hq",
    "hd",
    "4k",
    "full hd",
    "1080p",
];

#[derive(Debug, Clone)]
pub struct QueryProfile {
    pub raw_title: String,
    pub raw_artist: String,
    pub core_title: String,
    pub short_title: String,
    pub primary_artist: String,
    pub all_artists: Vec<String>,
    pub album_norm: String,
    pub duration_secs: Option<u64>,
    pub version_tags: HashSet<VersionTag>,
    pub normalized_context: String,
}

impl QueryProfile {
    pub fn new(
        title: &str,
        artist: &str,
        album: Option<&str>,
        duration_secs: Option<u64>,
    ) -> Self {
        let context_raw = format!("{title} {}", album.unwrap_or(""));
        let normalized_context = normalize_unicode_text(&context_raw);
        let version_tags = extract_version_tags(&normalized_context);
        let core_title = extract_core_title(title, &version_tags);
        let short_title = strip_trailing_paren_subtitles(&core_title);
        let all_artists = split_artists(artist);
        let primary_artist = all_artists
            .first()
            .cloned()
            .unwrap_or_else(|| normalize_unicode_text(artist));
        let album_norm = normalize_unicode_text(album.unwrap_or(""));

        Self {
            raw_title: title.to_string(),
            raw_artist: artist.to_string(),
            core_title,
            short_title,
            primary_artist,
            all_artists,
            album_norm,
            duration_secs,
            version_tags,
            normalized_context,
        }
    }

    pub fn build_search_queries(&self) -> (String, String, String) {
        let tag_suffix = if self.version_tags.contains(&VersionTag::Remix) {
            " remix"
        } else if self.version_tags.contains(&VersionTag::Slowed) {
            " slowed"
        } else if self.version_tags.contains(&VersionTag::Live) {
            " live"
        } else if self.version_tags.contains(&VersionTag::Acoustic) {
            " acoustic"
        } else {
            ""
        };

        let ytm_structured = if self.primary_artist.is_empty() {
            format!("{}{}", self.core_title, tag_suffix).trim().to_string()
        } else {
            format!("{} - {}{}", self.primary_artist, self.core_title, tag_suffix)
                .trim()
                .to_string()
        };

        let yt_audio_query = if self.primary_artist.is_empty() {
            format!("{} audio", self.core_title).trim().to_string()
        } else {
            format!("{} {} audio", self.primary_artist, self.core_title)
                .trim()
                .to_string()
        };

        let short = if self.short_title.is_empty() {
            &self.core_title
        } else {
            &self.short_title
        };
        let relaxed_query = if self.primary_artist.is_empty() {
            short.clone()
        } else {
            format!("{} {}", self.primary_artist, short)
                .trim()
                .to_string()
        };

        (ytm_structured, yt_audio_query, relaxed_query)
    }
}

pub fn strip_diacritics_char(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'Á' | 'À' | 'Â' | 'Ä' | 'Ã' | 'Å' | 'Ā' | 'Ă' | 'Ą' => 'a',
        'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'É' | 'È' | 'Ê' | 'Ë' | 'Ē' | 'Ĕ' | 'Ė' | 'Ę' | 'Ě' => 'e',
        'í' | 'ì' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'Í' | 'Ì' | 'Î' | 'Ï' | 'Ĩ' | 'Ī' | 'Ĭ' | 'Į' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'Ó' | 'Ò' | 'Ô' | 'Ö' | 'Õ' | 'Ø' | 'Ō' | 'Ŏ' | 'Ő' => 'o',
        'ú' | 'ù' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'Ú' | 'Ù' | 'Û' | 'Ü' | 'Ũ' | 'Ū' | 'Ŭ' | 'Ů' | 'Ű' | 'Ų' => 'u',
        'ñ' | 'Ñ' | 'ń' | 'Ń' | 'ň' | 'Ň' => 'n',
        'ç' | 'Ç' | 'ć' | 'Ć' | 'č' | 'Č' => 'c',
        'ý' | 'ÿ' | 'Ý' | 'Ÿ' => 'y',
        'ž' | 'Ž' | 'ź' | 'Ź' | 'ż' | 'Ż' => 'z',
        'š' | 'Š' | 'ś' | 'Ś' | 'ş' | 'Ş' => 's',
        'ř' | 'Ř' | 'ŕ' | 'Ŕ' => 'r',
        'ł' | 'Ł' | 'ľ' | 'Ľ' => 'l',
        'đ' | 'Đ' | 'ď' | 'Ď' => 'd',
        'ť' | 'Ť' | 'ţ' | 'Ţ' => 't',
        _ => c,
    }
}

pub fn normalize_unicode_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for raw_ch in input.chars() {
        let ch = strip_diacritics_char(raw_ch);
        for lower_ch in ch.to_lowercase() {
            if lower_ch.is_alphanumeric() {
                out.push(lower_ch);
                prev_space = false;
            } else if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        }
    }
    out.trim().to_string()
}

pub fn split_artists(raw_artist: &str) -> Vec<String> {
    let mut normalized = String::with_capacity(raw_artist.len() + 8);
    for ch in raw_artist.chars() {
        let folded = strip_diacritics_char(ch);
        for lc in folded.to_lowercase() {
            match lc {
                '(' | ')' | '[' | ']' | '【' | '】' | '（' | '）' | '"' | '\'' | '`' => {
                    normalized.push(' ');
                }
                ',' | '&' | ';' | '/' | '+' => normalized.push_str(" | "),
                _ => normalized.push(lc),
            }
        }
    }

    for sep in [
        " feat. ",
        " feat ",
        " ft. ",
        " ft ",
        " featuring ",
        " with ",
        " vs. ",
        " vs ",
        " x ",
        " & ",
    ] {
        normalized = normalized.replace(sep, " | ");
    }

    let mut out = Vec::new();
    for part in normalized.split('|') {
        let cleaned = normalize_unicode_text(part);
        if !cleaned.is_empty() && !out.contains(&cleaned) {
            out.push(cleaned);
        }
    }
    out
}

pub fn extract_version_tags(normalized_text: &str) -> HashSet<VersionTag> {
    let mut tags = HashSet::new();
    let padded = format!(" {normalized_text} ");
    for (tag, aliases) in ALL_VERSION_RULES {
        for alias in *aliases {
            let needle = format!(" {alias} ");
            if padded.contains(&needle) {
                tags.insert(*tag);
                break;
            }
        }
    }
    tags
}

pub fn extract_core_title(title: &str, preserve_tags: &HashSet<VersionTag>) -> String {
    let mut norm = normalize_unicode_text(title);

    // Strip featuring blocks like "feat x" or "ft y"
    for marker in [" feat ", " ft ", " featuring "] {
        if let Some(idx) = norm.find(marker) {
            let after = &norm[idx + marker.len()..];
            // Keep Remix/tag hints if at tail after feat
            let preserved_suffix = if preserve_tags.contains(&VersionTag::Remix) && after.contains("remix") {
                " remix"
            } else {
                ""
            };
            norm = format!("{}{}", norm[..idx].trim(), preserved_suffix);
        }
    }

    for phrase in NOISE_PHRASES {
        let needle = format!(" {phrase} ");
        let wrapped = format!(" {norm} ");
        if wrapped.contains(&needle) {
            norm = wrapped.replace(&needle, " ").trim().to_string();
        }
    }

    // Remove isolated trailing release years (e.g., 1998..2029)
    let tokens: Vec<&str> = norm
        .split_whitespace()
        .filter(|tok| {
            if tok.len() == 4 && tok.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(y) = tok.parse::<u16>() {
                    if (1950..=2029).contains(&y) {
                        return false;
                    }
                }
            }
            true
        })
        .collect();

    tokens.join(" ")
}

fn strip_trailing_paren_subtitles(raw: &str) -> String {
    let mut cut = raw.trim().to_string();
    for sep in ['(', '[', '【', '（'] {
        if let Some(idx) = cut.find(sep) {
            let prefix = cut[..idx].trim();
            if prefix.len() >= 3 {
                cut = prefix.to_string();
            }
        }
    }
    normalize_unicode_text(&cut)
}

pub fn normalized_levenshtein(a: &str, b: &str) -> f32 {
    if a == b {
        return 1.0;
    }
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 || n == 0 {
        return 0.0;
    }

    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];

    for (i, ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, cb) in b_chars.iter().enumerate() {
            let cost = if ca == cb { 0 } else { 1 };
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }

    let dist = prev[n] as f32;
    let max_len = m.max(n) as f32;
    (1.0 - (dist / max_len)).max(0.0)
}

pub fn token_jaccard_similarity(a: &str, b: &str) -> f32 {
    let ta: HashSet<&str> = a.split_whitespace().collect();
    let tb: HashSet<&str> = b.split_whitespace().collect();
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    let inter = ta.intersection(&tb).count() as f32;
    let union = ta.union(&tb).count() as f32;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

pub fn combined_text_similarity(a: &str, b: &str) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let lev = normalized_levenshtein(a, b);
    let jac = token_jaccard_similarity(a, b);
    let contain = if a.contains(b) || b.contains(a) {
        let min_l = a.len().min(b.len()) as f32;
        let max_l = a.len().max(b.len()) as f32;
        if min_l >= 3.0 && (min_l / max_l) >= 0.45 {
            0.85
        } else {
            0.0
        }
    } else {
        0.0
    };
    lev.max(jac).max(contain)
}

fn contains_artist_whole_phrase(haystack_norm: &str, artist_norm: &str) -> bool {
    if artist_norm.is_empty() || haystack_norm.is_empty() {
        return false;
    }
    let pad_h = format!(" {haystack_norm} ");
    let pad_a = format!(" {artist_norm} ");
    if pad_h.contains(&pad_a) {
        return true;
    }
    // Check compact no-space containment for handles like "jakh" / "hondo" / "djx" when artist >= 4 chars
    let compact_a: String = artist_norm.chars().filter(|c| !c.is_whitespace()).collect();
    let compact_h: String = haystack_norm.chars().filter(|c| !c.is_whitespace()).collect();
    compact_a.len() >= 4 && compact_h.contains(&compact_a)
}

pub fn compute_artist_similarity(profile: &QueryProfile, cand_title: &str, cand_channel: &str) -> (f32, bool) {
    if profile.all_artists.is_empty() {
        return (0.5, false);
    }

    let channel_norm = normalize_unicode_text(cand_channel);
    let channel_clean = channel_norm
        .strip_suffix(" topic")
        .unwrap_or(&channel_norm)
        .trim()
        .to_string();
    let title_norm = normalize_unicode_text(cand_title);

    let mut best_sim: f32 = 0.0;
    let mut in_channel = false;

    for artist in &profile.all_artists {
        if artist.is_empty() {
            continue;
        }
        if contains_artist_whole_phrase(&channel_clean, artist) {
            best_sim = best_sim.max(1.0);
            in_channel = true;
            continue;
        }
        let ch_sim = combined_text_similarity(artist, &channel_clean);
        if ch_sim >= 0.72 {
            in_channel = true;
        }
        best_sim = best_sim.max(ch_sim);

        // Compilation / uploader channels often embed "ARTIST - Track" in video title
        if contains_artist_whole_phrase(&title_norm, artist) {
            best_sim = best_sim.max(0.88);
        }

        for part in cand_title.split(&['-', '–', '—', ':'][..]) {
            let p_norm = normalize_unicode_text(part);
            if !p_norm.is_empty() {
                best_sim = best_sim.max(combined_text_similarity(artist, &p_norm));
            }
        }
    }

    (best_sim, in_channel)
}

pub fn score_candidate(profile: &QueryProfile, cand: &CandidateInput) -> i32 {
    let mut score: i32 = 0;

    let cand_title_norm = normalize_unicode_text(&cand.title);
    let cand_tags = extract_version_tags(&cand_title_norm);
    let cand_core = extract_core_title(&cand.title, &profile.version_tags);
    let cand_channel_lower = cand.artist_or_channel.to_ascii_lowercase();

    // 1. Duration accuracy scoring
    if let (Some(q_dur), Some(c_dur)) = (profile.duration_secs, cand.duration_secs) {
        if q_dur > 0 && c_dur > 0 {
            let diff = q_dur.abs_diff(c_dur);
            if diff <= 2 {
                score += 55;
            } else if diff <= 5 {
                score += 35;
            } else if diff <= 10 {
                score += 12;
            } else if diff <= 20 {
                score -= 15;
            } else if diff <= 45 {
                score -= 60;
            } else {
                score -= 100;
            }
        }
    }

    // 2. Core title similarity
    if !profile.core_title.is_empty() {
        if cand_core == profile.core_title || cand_title_norm == profile.core_title {
            score += 50;
        } else {
            let t_sim = combined_text_similarity(&profile.core_title, &cand_core)
                .max(combined_text_similarity(&profile.core_title, &cand_title_norm));
            if t_sim >= 0.85 {
                score += 34;
            } else {
                score += (t_sim * 40.0).round() as i32;
            }
        }
    }

    // 3. Mandatory artist check & strict veto against false positives (e.g. HONDO vs Jakh Erin)
    let (artist_sim, in_channel) =
        compute_artist_similarity(profile, &cand.title, &cand.artist_or_channel);
    if !profile.all_artists.is_empty() {
        if artist_sim < 0.35 {
            score -= 90;
        } else if artist_sim >= 0.80 {
            score += if in_channel { 30 } else { 22 };
        } else if artist_sim >= 0.50 {
            score += 18;
        } else {
            score += 10;
        }
    }

    // 4. Version tag preservation / anti-version-pollution penalties
    for req_tag in &profile.version_tags {
        if cand_tags.contains(req_tag) {
            score += 25;
        }
    }
    for cand_tag in &cand_tags {
        if !profile.version_tags.contains(cand_tag) {
            score -= 75;
        }
    }

    // 5. Official channel, Art Track (- Topic), album, and ISRC bonuses
    if cand_channel_lower.ends_with(" - topic") {
        score += 25;
    } else if cand_channel_lower.contains("vevo") || cand_channel_lower.contains("official") {
        score += 15;
    }

    if cand_title_norm.contains("official audio") || cand_title_norm.contains("audio oficial") {
        score += 10;
    }

    if !profile.album_norm.is_empty()
        && profile.album_norm.len() >= 3
        && (cand_title_norm.contains(&profile.album_norm)
            || cand_channel_lower.contains(&profile.album_norm))
    {
        score += 15;
    }

    if cand.isrc_matched {
        score += 80;
    }

    score
}

pub fn pick_best_candidate<'a>(
    profile: &QueryProfile,
    candidates: &'a [CandidateInput],
) -> Option<(&'a CandidateInput, i32)> {
    candidates
        .iter()
        .map(|c| (c, score_candidate(profile, c)))
        .max_by_key(|(_, sc)| *sc)
}

pub fn rank_candidates_for_ui(
    profile: &QueryProfile,
    candidates: &[CandidateInput],
    limit: usize,
) -> Vec<AudioVersionCandidate> {
    let mut scored: Vec<(&CandidateInput, i32)> = candidates
        .iter()
        .map(|c| (c, score_candidate(profile, c)))
        .collect();
    scored.sort_by(|a, b| b.1.cmp(&a.1));

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (c, _) in scored {
        if !seen.insert(format!("{:?}:{}", c.source, c.resolved_id)) {
            continue;
        }
        out.push(AudioVersionCandidate {
            source: c.source,
            resolved_id: c.resolved_id.clone(),
            title: c.title.clone(),
            artist: c.artist_or_channel.clone(),
            duration_secs: c.duration_secs,
            thumbnail_url: c.thumbnail_url.clone(),
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

pub fn make_match_record(
    source: MatchSourceKind,
    resolved_id: String,
    matched_title: String,
    matched_artist: String,
    duration_secs: u64,
    thumbnail_url: String,
    score: i32,
    pinned_by_user: bool,
) -> BridgeMatchRecord {
    BridgeMatchRecord {
        source,
        resolved_id,
        matched_title,
        matched_artist,
        duration_secs,
        thumbnail_url,
        score,
        pinned_by_user,
        updated_at: unix_timestamp_secs() as i64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regression_rejects_different_artist_homonym_hondo_vs_jakh_erin() {
        let profile = QueryProfile::new("Rebeca Rebeca", "HONDO", None, Some(105));
        let wrong = CandidateInput {
            source: MatchSourceKind::YouTube,
            resolved_id: "jakh_vid".to_string(),
            title: "Rebeca Rebeca".to_string(),
            artist_or_channel: "Jakh Erin".to_string(),
            duration_secs: Some(105),
            thumbnail_url: String::new(),
            isrc_matched: false,
        };
        let s_wrong = score_candidate(&profile, &wrong);
        assert!(
            s_wrong < MIN_ACCEPTABLE_SCORE,
            "Homonym from unrelated artist must be rejected (< {MIN_ACCEPTABLE_SCORE}), got {s_wrong}"
        );

        let right_topic = CandidateInput {
            source: MatchSourceKind::YouTube,
            resolved_id: "hondo_vid".to_string(),
            title: "Rebeca Rebeca".to_string(),
            artist_or_channel: "HONDO - Topic".to_string(),
            duration_secs: Some(105),
            thumbnail_url: String::new(),
            isrc_matched: false,
        };
        let s_right = score_candidate(&profile, &right_topic);
        assert!(s_right >= 120, "Matching HONDO - Topic should score high, got {s_right}");
    }

    #[test]
    fn normalizes_diacritics_noise_and_feat_clauses() {
        let profile = QueryProfile::new(
            "Corazón Espinado (feat. Maná) (Remastered 2023)",
            "Santana",
            None,
            Some(276),
        );
        let cand = CandidateInput {
            source: MatchSourceKind::YouTube,
            resolved_id: "corazon1".to_string(),
            title: "Corazon Espinado - Official Audio".to_string(),
            artist_or_channel: "Santana - Topic".to_string(),
            duration_secs: Some(277),
            thumbnail_url: String::new(),
            isrc_matched: false,
        };
        let sc = score_candidate(&profile, &cand);
        assert!(sc >= 130, "Clean normalized match should score >= 130, got {sc}");
    }

    #[test]
    fn preserves_remix_or_slowed_when_requested_and_penalizes_when_not() {
        let remix_src = QueryProfile::new(
            "TU JOGA PRA TRAS - DJ ON O ASTRO Remix",
            "MC X, DJ ON O ASTRO",
            None,
            Some(140),
        );
        let remix_cand = CandidateInput {
            source: MatchSourceKind::YouTube,
            resolved_id: "rmx_vid".to_string(),
            title: "TU JOGA PRA TRAS (DJ ON O ASTRO Remix)".to_string(),
            artist_or_channel: "DJ ON O ASTRO".to_string(),
            duration_secs: Some(140),
            thumbnail_url: String::new(),
            isrc_matched: false,
        };
        let orig_cand = CandidateInput {
            source: MatchSourceKind::YouTube,
            resolved_id: "orig_vid".to_string(),
            title: "TU JOGA PRA TRAS".to_string(),
            artist_or_channel: "MC X".to_string(),
            duration_secs: Some(140),
            thumbnail_url: String::new(),
            isrc_matched: false,
        };
        assert!(
            score_candidate(&remix_src, &remix_cand) > score_candidate(&remix_src, &orig_cand),
            "Requested Remix must beat non-remix"
        );

        let clean_src = QueryProfile::new("Blinding Lights", "The Weeknd", None, Some(200));
        let slowed_cand = CandidateInput {
            source: MatchSourceKind::YouTube,
            resolved_id: "slo".to_string(),
            title: "Blinding Lights (Slowed + Reverb)".to_string(),
            artist_or_channel: "Random".to_string(),
            duration_secs: Some(200),
            thumbnail_url: String::new(),
            isrc_matched: false,
        };
        assert!(
            score_candidate(&clean_src, &slowed_cand) < MIN_ACCEPTABLE_SCORE,
            "Unrequested slowed+reverb must be rejected"
        );
    }
}
