use regex::Regex;
use serde_json::{json, Value};

use crate::innertube::client::InnerTubeClient;
use crate::innertube::parsers::extract_runs_text;
use crate::models::{LyricLine, LyricsData};

const MAX_DURATION_DIFF_SECS: f64 = 4.0;

/// Fetches synchronized lyrics from LRCLIB (strictly matched by cleaned metadata & duration),
/// falling back to plain lyrics from LRCLIB or YouTube Music.
pub async fn fetch_lyrics_for_track(
    client: &InnerTubeClient,
    lyrics_browse_id: Option<String>,
    title: &str,
    artist: &str,
    duration_seconds: Option<u64>,
) -> Result<LyricsData, String> {
    let cleaned_title = clean_track_title(title);
    let cleaned_artist = clean_artist_name(artist);
    let primary_artist = extract_primary_artist(&cleaned_artist);

    if let Some(synced) = fetch_lrclib_synced(
        client,
        &cleaned_title,
        &cleaned_artist,
        primary_artist.as_deref(),
        duration_seconds,
    )
    .await
    {
        return Ok(synced);
    }

    if let Some(browse_id) = lyrics_browse_id {
        if let Ok(val) = client
            .post_web_remix("browse", json!({ "browseId": browse_id }))
            .await
        {
            if let Some(ytm_lyrics) = parse_ytm_lyrics(&val) {
                return Ok(ytm_lyrics);
            }
        }
    }

    if let Some(plain) = fetch_lrclib_plain_fallback(
        client,
        &cleaned_title,
        &cleaned_artist,
        primary_artist.as_deref(),
        duration_seconds,
    )
    .await
    {
        return Ok(plain);
    }

    Ok(LyricsData {
        lines: Vec::new(),
        synced: false,
        source: "none".to_string(),
        plain_text: None,
    })
}

pub fn clean_track_title(raw: &str) -> String {
    let mut s = raw.trim().to_string();

    let patterns = [
        r"(?i)\s*[\(\[]\s*(?:official\s*(?:music\s*)?(?:video|audio|lyric\s*video|visualizer)|video\s*oficial|audio\s*oficial|lyric\s*video|letra(?:\s*oficial)?|visualizer|en\s*vivo|live(?:\s+at\s+[^\)\]]*)?|hd|4k|remastered(?:\s+\d{4})?|explicit|clean|version)\s*[\)\]]",
        r"(?i)\s*[\(\[]\s*(?:feat\.?|ft\.?|con|with)\s+[^\)\]]+[\)\]]",
        r"(?i)\s+(?:feat\.?|ft\.?)\s+.+$",
        r"(?i)\s*-\s*topic\s*$",
    ];

    for pat in patterns {
        if let Ok(re) = Regex::new(pat) {
            s = re.replace_all(&s, "").to_string();
        }
    }

    s.trim().trim_end_matches('-').trim().to_string()
}

pub fn clean_artist_name(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if let Ok(re) = Regex::new(r"(?i)\s*-\s*topic\s*$") {
        s = re.replace_all(&s, "").to_string();
    }
    s.trim().to_string()
}

fn extract_primary_artist(cleaned: &str) -> Option<String> {
    let splitters = [",", "&", " y ", " x ", " feat. ", " ft. "];
    let lower = cleaned.to_lowercase();
    for sep in splitters {
        if let Some(idx) = lower.find(sep) {
            let first = cleaned[..idx].trim();
            if !first.is_empty() && first.len() < cleaned.len() {
                return Some(first.to_string());
            }
        }
    }
    None
}

fn duration_within_tolerance(item: &Value, expected_secs: Option<u64>) -> bool {
    let Some(expected) = expected_secs else {
        return true;
    };
    let Some(item_dur) = item.get("duration").and_then(|v| v.as_f64()) else {
        return true;
    };
    (item_dur - expected as f64).abs() <= MAX_DURATION_DIFF_SECS
}

async fn fetch_lrclib_synced(
    client: &InnerTubeClient,
    title: &str,
    artist: &str,
    primary_artist: Option<&str>,
    duration_seconds: Option<u64>,
) -> Option<LyricsData> {
    // 1. Exact /api/get lookup with cleaned title + artist + exact duration
    if let Some(exact) = call_lrclib_get(client, title, artist, duration_seconds).await {
        if duration_within_tolerance(&exact, duration_seconds) {
            if let Some(synced_lrc) = exact.get("syncedLyrics").and_then(|v| v.as_str()) {
                let lines = parse_lrc(synced_lrc);
                if !lines.is_empty() {
                    return Some(LyricsData {
                        lines,
                        synced: true,
                        source: "synced".to_string(),
                        plain_text: exact
                            .get("plainLyrics")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string()),
                    });
                }
            }
        }
    }

    // 2. Search fallback with strict <= 4s duration filter & closest duration sorting
    let mut artist_candidates: Vec<&str> = Vec::new();
    if !artist.is_empty() {
        artist_candidates.push(artist);
    }
    if let Some(primary) = primary_artist {
        if primary != artist {
            artist_candidates.push(primary);
        }
    }
    if artist_candidates.is_empty() {
        artist_candidates.push("");
    }

    for cand_artist in artist_candidates {
        if let Some(items) = call_lrclib_search(client, title, cand_artist).await {
            let mut synced_candidates: Vec<(&Value, f64)> = items
                .iter()
                .filter_map(|item| {
                    let lrc = item.get("syncedLyrics").and_then(|v| v.as_str())?;
                    if lrc.trim().is_empty() {
                        return None;
                    }
                    let diff = match (duration_seconds, item.get("duration").and_then(|d| d.as_f64())) {
                        (Some(exp), Some(got)) => (got - exp as f64).abs(),
                        (Some(_), None) => MAX_DURATION_DIFF_SECS + 1.0,
                        (None, _) => 0.0,
                    };
                    if duration_seconds.is_some() && diff > MAX_DURATION_DIFF_SECS {
                        return None;
                    }
                    Some((item, diff))
                })
                .collect();

            synced_candidates.sort_by(|a, b| a.1.total_cmp(&b.1));

            for (best, _) in synced_candidates {
                if let Some(lrc) = best.get("syncedLyrics").and_then(|v| v.as_str()) {
                    let lines = parse_lrc(lrc);
                    if !lines.is_empty() {
                        return Some(LyricsData {
                            lines,
                            synced: true,
                            source: "synced".to_string(),
                            plain_text: best
                                .get("plainLyrics")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string()),
                        });
                    }
                }
            }
        }
    }

    None
}

async fn fetch_lrclib_plain_fallback(
    client: &InnerTubeClient,
    title: &str,
    artist: &str,
    primary_artist: Option<&str>,
    duration_seconds: Option<u64>,
) -> Option<LyricsData> {
    if let Some(exact) = call_lrclib_get(client, title, artist, duration_seconds).await {
        if let Some(plain) = exact.get("plainLyrics").and_then(|v| v.as_str()) {
            let lines = plain_to_lines(plain);
            if !lines.is_empty() {
                return Some(LyricsData {
                    lines,
                    synced: false,
                    source: "plain".to_string(),
                    plain_text: Some(plain.to_string()),
                });
            }
        }
    }

    let artist_query = primary_artist.unwrap_or(artist);
    if let Some(items) = call_lrclib_search(client, title, artist_query).await {
        for item in items {
            if let Some(plain) = item.get("plainLyrics").and_then(|v| v.as_str()) {
                let lines = plain_to_lines(plain);
                if !lines.is_empty() {
                    return Some(LyricsData {
                        lines,
                        synced: false,
                        source: "plain".to_string(),
                        plain_text: Some(plain.to_string()),
                    });
                }
            }
        }
    }

    None
}

async fn call_lrclib_get(
    client: &InnerTubeClient,
    title: &str,
    artist: &str,
    duration_seconds: Option<u64>,
) -> Option<Value> {
    let mut url = reqwest::Url::parse("https://lrclib.net/api/get").ok()?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("track_name", title);
        if !artist.is_empty() {
            q.append_pair("artist_name", artist);
        }
        if let Some(dur) = duration_seconds {
            q.append_pair("duration", &dur.to_string());
        }
    }

    let resp = client
        .http()
        .get(url)
        .header("User-Agent", "Sonora-YTM/0.1.0")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

async fn call_lrclib_search(
    client: &InnerTubeClient,
    title: &str,
    artist: &str,
) -> Option<Vec<Value>> {
    let mut url = reqwest::Url::parse("https://lrclib.net/api/search").ok()?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("track_name", title);
        if !artist.is_empty() {
            q.append_pair("artist_name", artist);
        }
    }

    let resp = client
        .http()
        .get(url)
        .header("User-Agent", "Sonora-YTM/0.1.0")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Vec<Value>>().await.ok()
}

fn plain_to_lines(plain: &str) -> Vec<LyricLine> {
    plain
        .lines()
        .map(|l| LyricLine {
            time_ms: None,
            text: l.trim().to_string(),
        })
        .collect()
}

fn parse_ytm_lyrics(val: &Value) -> Option<LyricsData> {
    let contents = val
        .get("contents")
        .and_then(|c| c.get("sectionListRenderer"))
        .and_then(|s| s.get("contents"))
        .and_then(|c| c.as_array())?;

    for item in contents {
        if let Some(desc_shelf) = item.get("musicDescriptionShelfRenderer") {
            let text = desc_shelf
                .get("description")
                .map(extract_runs_text)
                .unwrap_or_default();
            if !text.trim().is_empty() {
                let lines = plain_to_lines(&text);
                return Some(LyricsData {
                    lines,
                    synced: false,
                    source: "plain".to_string(),
                    plain_text: Some(text),
                });
            }
        } else if let Some(timed) = item
            .get("elementRenderer")
            .and_then(|e| e.get("newElement"))
            .and_then(|n| n.get("type"))
            .and_then(|t| t.get("componentType"))
            .and_then(|c| c.get("model"))
            .and_then(|m| m.get("timedLyricsModel"))
            .and_then(|m| m.get("lyricsData"))
        {
            if let Some(arr) = timed.get("timedLyricsData").and_then(|d| d.as_array()) {
                let mut lines = Vec::new();
                for row in arr {
                    let line_text = row
                        .get("lyricLine")
                        .and_then(|l| l.as_str())
                        .unwrap_or("")
                        .to_string();
                    let start_ms = row
                        .get("cueRange")
                        .and_then(|c| c.get("startTimeMilliseconds"))
                        .and_then(|v| {
                            v.as_u64()
                                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
                        });
                    lines.push(LyricLine {
                        time_ms: start_ms,
                        text: line_text,
                    });
                }
                if !lines.is_empty() {
                    lines.sort_by_key(|l| l.time_ms.unwrap_or(u64::MAX));
                    return Some(LyricsData {
                        lines,
                        synced: true,
                        source: "synced".to_string(),
                        plain_text: None,
                    });
                }
            }
        }
    }

    None
}

/// Parses LRC text supporting `[mm:ss.xx]`, `[mm:ss.xxx]`, multiple timestamps per line, and `[offset:+/-ms]`.
pub fn parse_lrc(lrc: &str) -> Vec<LyricLine> {
    let mut offset_ms: i64 = 0;
    let mut raw_entries: Vec<(i64, String)> = Vec::new();

    for raw in lrc.lines() {
        let mut cursor = raw.trim();
        if cursor.is_empty() {
            continue;
        }

        let mut timestamps: Vec<i64> = Vec::new();
        while cursor.starts_with('[') {
            let Some(close_idx) = cursor.find(']') else {
                break;
            };
            let tag = &cursor[1..close_idx];
            if let Some(offset_str) = tag
                .strip_prefix("offset:")
                .or_else(|| tag.strip_prefix("OFFSET:"))
            {
                if let Ok(parsed_off) = offset_str.trim().parse::<i64>() {
                    offset_ms = parsed_off;
                }
            } else if let Some(ms) = parse_lrc_timestamp(tag) {
                timestamps.push(ms as i64);
            }
            cursor = cursor[close_idx + 1..].trim_start();
        }

        if !timestamps.is_empty() {
            let text = cursor.trim().to_string();
            for ts in timestamps {
                raw_entries.push((ts, text.clone()));
            }
        }
    }

    let mut lines: Vec<LyricLine> = raw_entries
        .into_iter()
        .map(|(ts, text)| {
            // Standard LRC offset: positive offset shifts lyrics earlier (subtract from timestamp)
            let adjusted = (ts - offset_ms).max(0) as u64;
            LyricLine {
                time_ms: Some(adjusted),
                text,
            }
        })
        .collect();

    lines.sort_by_key(|l| l.time_ms.unwrap_or(u64::MAX));
    lines
}

fn parse_lrc_timestamp(ts: &str) -> Option<u64> {
    let mut parts = ts.trim().split(':');
    let mins: u64 = parts.next()?.parse().ok()?;
    let sec_part = parts.next()?;
    let mut sec_split = sec_part.split('.');
    let secs: u64 = sec_split.next()?.parse().ok()?;
    let frac_str = sec_split.next().unwrap_or("0");
    let ms: u64 = match frac_str.len() {
        0 => 0,
        1 => frac_str.parse::<u64>().ok()? * 100,
        2 => frac_str.parse::<u64>().ok()? * 10,
        _ => frac_str[..3].parse::<u64>().ok()?,
    };
    Some((mins * 60 + secs) * 1000 + ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_title_and_artist() {
        assert_eq!(
            clean_track_title("APAGA EL CEL (Official Video) (feat. Mora)"),
            "APAGA EL CEL"
        );
        assert_eq!(
            clean_track_title("Una y Otra Vez [Lyric Video] - Topic"),
            "Una y Otra Vez"
        );
        assert_eq!(clean_artist_name("Rauw Alejandro - Topic"), "Rauw Alejandro");
    }

    #[test]
    fn parses_multi_timestamp_and_offset_lrc() {
        let lrc = "[offset:200]\n[00:10.500][01:02.25]Coro principal\n[00:05.10]Intro";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].time_ms, Some(4900));
        assert_eq!(lines[0].text, "Intro");
        assert_eq!(lines[1].time_ms, Some(10300));
        assert_eq!(lines[1].text, "Coro principal");
        assert_eq!(lines[2].time_ms, Some(62050));
        assert_eq!(lines[2].text, "Coro principal");
    }
}
