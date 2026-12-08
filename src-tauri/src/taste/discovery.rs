use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::innertube::InnerTubeClient;
use crate::models::{Chip, HomeSection, MediaItem, Track};
use crate::providers::apple::AppleMusicProvider;
use crate::providers::soundcloud::SoundCloudProvider;
use crate::providers::spotify::SpotifyProvider;
use crate::providers::{MusicProvider, ProviderKind};
use crate::taste::engine::{
    normalize_artist_key, now_unix_secs, ProviderTasteProfile, TasteEngine, TimeSlot,
};

const EXPANSION_CACHE_TTL_SECS: u64 = 20 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicMix {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub kind: String,
    pub auto_dj_mode: bool,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalizedShelf {
    pub title: String,
    pub strapline: Option<String>,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalizedHomePayload {
    pub provider: ProviderKind,
    pub time_slot: String,
    pub greeting: String,
    pub mixes: Vec<DynamicMix>,
    pub contextual_shelves: Vec<PersonalizedShelf>,
    pub quick_picks: Vec<Track>,
    pub sections: Vec<HomeSection>,
    pub continuation: Option<String>,
    pub chips: Vec<Chip>,
}

#[derive(Clone)]
struct CachedExpansion {
    fetched_at: u64,
    tracks: Vec<Track>,
}

#[derive(Clone)]
pub struct TasteDiscovery {
    engine: TasteEngine,
    expansion_cache: Arc<RwLock<HashMap<String, CachedExpansion>>>,
}

pub fn default_mood_chips() -> Vec<Chip> {
    vec![
        Chip {
            title: "Energía".to_string(),
            params: "mood:energia".to_string(),
        },
        Chip {
            title: "Fiesta".to_string(),
            params: "mood:fiesta".to_string(),
        },
        Chip {
            title: "Relax".to_string(),
            params: "mood:relax".to_string(),
        },
        Chip {
            title: "Entrenamiento".to_string(),
            params: "mood:entrenamiento".to_string(),
        },
        Chip {
            title: "Triste".to_string(),
            params: "mood:triste".to_string(),
        },
        Chip {
            title: "Concentración".to_string(),
            params: "mood:concentracion".to_string(),
        },
    ]
}

fn mood_search_keywords(label: &str) -> &'static str {
    let lower = label.trim().to_ascii_lowercase();
    if lower.contains("energ") || lower.contains("energía") {
        "upbeat energy hits"
    } else if lower.contains("fiest") || lower.contains("party") {
        "party dance hits"
    } else if lower.contains("relax") || lower.contains("chill") {
        "chill acoustic lofi"
    } else if lower.contains("entren") || lower.contains("workout") {
        "workout gym motivation"
    } else if lower.contains("trist") || lower.contains("sad") {
        "sad emotional ballad"
    } else if lower.contains("concentr") || lower.contains("focus") {
        "focus instrumental ambient"
    } else {
        "top hits mix"
    }
}

fn greeting_for_slot(slot: TimeSlot) -> &'static str {
    match slot {
        TimeSlot::Morning => "Buenos días",
        TimeSlot::Afternoon => "Buenas tardes",
        TimeSlot::Evening | TimeSlot::LateNight => "Buenas noches",
    }
}

fn normalize_track_signature(title: &str, artist: &str) -> String {
    let clean_title: String = title
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect();
    let clean_artist: String = artist
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect();
    format!(
        "{}::{}",
        clean_title.split_whitespace().collect::<Vec<_>>().join(" "),
        clean_artist.split_whitespace().collect::<Vec<_>>().join(" ")
    )
}

fn track_primary_artist(track: &Track) -> String {
    track
        .artists
        .first()
        .map(|a| a.name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Artista".to_string())
}

fn simple_rng_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15)
}

fn next_rand(state: &mut u64) -> u64 {
    let mut x = *state;
    if x == 0 {
        x = 0x9E37_79B9_7F4A_7C15;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

fn media_item_to_track(item: &MediaItem, provider: ProviderKind) -> Option<Track> {
    if item.item_type != "track" {
        return None;
    }
    let id = item.video_id.clone().unwrap_or_else(|| item.id.clone());
    if id.is_empty() {
        return None;
    }
    let artists = if item.artists.is_empty() && !item.subtitle.is_empty() {
        vec![crate::models::ArtistRef {
            id: None,
            name: item
                .subtitle
                .split('•')
                .next()
                .unwrap_or(&item.subtitle)
                .trim()
                .to_string(),
        }]
    } else {
        item.artists.clone()
    };
    Some(Track {
        id: id.clone(),
        title: item.title.clone(),
        artists,
        album: item.album.clone(),
        duration_seconds: item.duration_seconds,
        duration_text: item.duration_text.clone(),
        thumbnail_url: item.thumbnail_url.clone(),
        like_status: None,
        set_video_id: None,
        playlist_id: item.playlist_id.clone(),
        is_explicit: false,
        provider,
        provider_uri: id,
        isrc: None,
        quality_badge: None,
    })
}

fn affinity_to_track(
    a: &crate::taste::engine::TrackAffinity,
    provider: ProviderKind,
) -> Track {
    Track {
        id: a.track_id.clone(),
        title: a.title.clone(),
        artists: vec![crate::models::ArtistRef {
            id: a.artist_id.clone(),
            name: a.artist_name.clone(),
        }],
        album: None,
        duration_seconds: a.duration_seconds,
        duration_text: None,
        thumbnail_url: a.thumbnail_url.clone(),
        like_status: None,
        set_video_id: None,
        playlist_id: None,
        is_explicit: false,
        provider,
        provider_uri: a.track_id.clone(),
        isrc: None,
        quality_badge: None,
    }
}

fn build_artists_subtitle(tracks: &[Track]) -> String {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for tr in tracks {
        let name = track_primary_artist(tr);
        let key = normalize_artist_key(&name);
        if !key.is_empty() && seen.insert(key) {
            names.push(name);
            if names.len() >= 3 {
                break;
            }
        }
    }
    if names.is_empty() {
        "Selección personalizada para ti".to_string()
    } else {
        format!("{} y más", names.join(", "))
    }
}

/// Pure curation helper for Daily Discovery (~70% unplayed tracks + ~30% familiar anchors, deduplicated).
pub fn build_daily_discovery_mix(
    candidates: &[Track],
    anchors: &[Track],
    profile: &ProviderTasteProfile,
    now: u64,
    target_count: usize,
) -> Vec<Track> {
    let discovery_target = (target_count * 7) / 10;
    let mut seen_sigs = HashSet::new();
    let mut seen_ids = HashSet::new();
    let mut unplayed = Vec::new();
    let mut known = Vec::new();

    for tr in candidates.iter().chain(anchors.iter()) {
        if tr.id.is_empty() || profile.is_blocked_at(&tr.id, now) {
            continue;
        }
        let sig = normalize_track_signature(&tr.title, &track_primary_artist(tr));
        if !seen_ids.insert(tr.id.clone()) || !seen_sigs.insert(sig) {
            continue;
        }
        if profile.has_played_track(&tr.id) {
            known.push(tr.clone());
        } else {
            unplayed.push(tr.clone());
        }
    }

    let mut out = Vec::with_capacity(target_count);
    let mut u_idx = 0;
    let mut k_idx = 0;

    // Interleave ~70% unplayed with ~30% familiar anchors
    while out.len() < target_count && (u_idx < unplayed.len() || k_idx < known.len()) {
        for _ in 0..2 {
            if out.len() < target_count && u_idx < unplayed.len() && u_idx < discovery_target + 5 {
                out.push(unplayed[u_idx].clone());
                u_idx += 1;
            }
        }
        if out.len() < target_count && k_idx < known.len() {
            out.push(known[k_idx].clone());
            k_idx += 1;
        } else if out.len() < target_count && u_idx < unplayed.len() {
            out.push(unplayed[u_idx].clone());
            u_idx += 1;
        }
    }
    out
}

fn curate_balanced_mix(
    familiar: &[Track],
    discovery: &[Track],
    profile: &ProviderTasteProfile,
    now: u64,
    target_count: usize,
    prefer_dj_tempo: bool,
) -> Vec<Track> {
    let mut seen_ids = HashSet::new();
    let mut seen_sigs = HashSet::new();
    let mut fam_pool = Vec::new();
    let mut disc_pool = Vec::new();

    let is_dj_friendly = |t: &Track| -> bool {
        if !prefer_dj_tempo {
            return true;
        }
        match t.duration_seconds {
            Some(d) => (90..=420).contains(&d),
            None => true,
        }
    };

    for tr in familiar {
        if tr.id.is_empty() || profile.is_blocked_at(&tr.id, now) || !is_dj_friendly(tr) {
            continue;
        }
        let sig = normalize_track_signature(&tr.title, &track_primary_artist(tr));
        if seen_ids.insert(tr.id.clone()) && seen_sigs.insert(sig) {
            fam_pool.push(tr.clone());
        }
    }
    for tr in discovery {
        if tr.id.is_empty() || profile.is_blocked_at(&tr.id, now) || !is_dj_friendly(tr) {
            continue;
        }
        let sig = normalize_track_signature(&tr.title, &track_primary_artist(tr));
        if seen_ids.insert(tr.id.clone()) && seen_sigs.insert(sig) {
            disc_pool.push(tr.clone());
        }
    }

    // 55% familiar / 45% discovery interleaving
    let mut out = Vec::with_capacity(target_count);
    let mut fi = 0;
    let mut di = 0;
    while out.len() < target_count && (fi < fam_pool.len() || di < disc_pool.len()) {
        if fi < fam_pool.len() {
            out.push(fam_pool[fi].clone());
            fi += 1;
        }
        if out.len() < target_count && di < disc_pool.len() {
            out.push(disc_pool[di].clone());
            di += 1;
        }
        if out.len() < target_count && fi < fam_pool.len() && out.len() % 5 == 0 {
            out.push(fam_pool[fi].clone());
            fi += 1;
        }
    }
    out
}

#[derive(Debug, Clone)]
struct SeedCandidate {
    track_id: Option<String>,
    artist_id: Option<String>,
    artist_name: String,
    track_title: Option<String>,
}

impl TasteDiscovery {
    pub fn new(engine: TasteEngine) -> Self {
        Self {
            engine,
            expansion_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    async fn get_cached_expansion(&self, key: &str) -> Option<Vec<Track>> {
        let now = now_unix_secs();
        let guard = self.expansion_cache.read().await;
        guard.get(key).and_then(|c| {
            if now.saturating_sub(c.fetched_at) < EXPANSION_CACHE_TTL_SECS {
                Some(c.tracks.clone())
            } else {
                None
            }
        })
    }

    async fn put_cached_expansion(&self, key: String, tracks: Vec<Track>) {
        if tracks.is_empty() {
            return;
        }
        let now = now_unix_secs();
        let mut guard = self.expansion_cache.write().await;
        if guard.len() > 64 {
            guard.retain(|_, v| now.saturating_sub(v.fetched_at) < EXPANSION_CACHE_TTL_SECS);
        }
        guard.insert(
            key,
            CachedExpansion {
                fetched_at: now,
                tracks,
            },
        );
    }

    fn select_seeds(
        &self,
        profile: &ProviderTasteProfile,
        fallback_tracks: &[Track],
        now: u64,
        slot: TimeSlot,
    ) -> Vec<SeedCandidate> {
        let mut seeds: Vec<SeedCandidate> = Vec::new();
        let mut used_artists: HashSet<String> = HashSet::new();

        // Seed 1: Top enjoyed track/artist in last 24h
        let recent_cutoff = now.saturating_sub(86_400);
        let mut recent: Vec<_> = profile
            .tracks
            .values()
            .filter(|t| t.last_interacted_at >= recent_cutoff && !profile.is_blocked_at(&t.track_id, now))
            .collect();
        recent.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if let Some(t) = recent.first() {
            used_artists.insert(normalize_artist_key(&t.artist_name));
            seeds.push(SeedCandidate {
                track_id: Some(t.track_id.clone()),
                artist_id: t.artist_id.clone(),
                artist_name: t.artist_name.clone(),
                track_title: Some(t.title.clone()),
            });
        }

        // Seed 2: Favorite of current time slot
        let slot_top = profile.top_tracks_at(now, Some(slot), 8);
        for t in slot_top {
            let akey = normalize_artist_key(&t.artist_name);
            if !used_artists.contains(&akey) {
                used_artists.insert(akey);
                seeds.push(SeedCandidate {
                    track_id: Some(t.track_id.clone()),
                    artist_id: t.artist_id.clone(),
                    artist_name: t.artist_name.clone(),
                    track_title: Some(t.title.clone()),
                });
                break;
            }
        }

        // Seed 3-4: Top artists with weighted random rotation avoiding previous cycle's exact seeds
        let top_artists = profile.top_artists_at(now, 12);
        let last_set: HashSet<&str> = profile.last_seeds.iter().map(|s| s.as_str()).collect();
        let mut rng = simple_rng_seed();

        let mut rotated_pool: Vec<_> = top_artists
            .iter()
            .filter(|a| !used_artists.contains(&a.key))
            .collect();
        rotated_pool.sort_by_key(|a| {
            let penalty = if last_set.contains(a.key.as_str()) { 1 } else { 0 };
            let jitter = (next_rand(&mut rng) % 5) as u8;
            (penalty, jitter)
        });

        for a in rotated_pool {
            if seeds.len() >= 4 {
                break;
            }
            used_artists.insert(a.key.clone());
            seeds.push(SeedCandidate {
                track_id: None,
                artist_id: a.artist_id.clone(),
                artist_name: a.name.clone(),
                track_title: None,
            });
        }

        // Cold-start fallback from provider liked tracks / playlists / home items
        if seeds.len() < 3 {
            for tr in fallback_tracks {
                if seeds.len() >= 4 {
                    break;
                }
                let artist = track_primary_artist(tr);
                let akey = normalize_artist_key(&artist);
                if used_artists.insert(akey) {
                    let aid = tr.artists.first().and_then(|a| a.id.clone());
                    seeds.push(SeedCandidate {
                        track_id: Some(tr.id.clone()),
                        artist_id: aid,
                        artist_name: artist,
                        track_title: Some(tr.title.clone()),
                    });
                }
            }
        }

        seeds
    }

    async fn expand_youtube_seed(
        &self,
        innertube: &InnerTubeClient,
        seed: &SeedCandidate,
    ) -> Vec<Track> {
        let cache_key = format!(
            "yt:{}:{}",
            seed.track_id.as_deref().unwrap_or(""),
            normalize_artist_key(&seed.artist_name)
        );
        if let Some(cached) = self.get_cached_expansion(&cache_key).await {
            return cached;
        }

        let mut out = Vec::new();
        if let Some(ref vid) = seed.track_id {
            if let Ok((tracks, _)) = innertube
                .get_next_queue(vid, Some(format!("RDAMVM{vid}")))
                .await
            {
                out.extend(tracks);
            }
        } else if let Some(ref aid) = seed.artist_id {
            if let Ok(artist) = innertube.get_artist(aid).await {
                if let Some(first) = artist.top_songs.first() {
                    if let Ok((tracks, _)) = innertube
                        .get_next_queue(&first.id, Some(format!("RDAMVM{}", first.id)))
                        .await
                    {
                        out.extend(tracks);
                    }
                }
                out.extend(artist.top_songs);
            }
        } else if !seed.artist_name.is_empty() {
            if let Ok(res) = innertube
                .search(&seed.artist_name, Some("songs".to_string()), None)
                .await
            {
                if let Some(first) = res.tracks.first() {
                    if let Ok((tracks, _)) = innertube
                        .get_next_queue(&first.id, Some(format!("RDAMVM{}", first.id)))
                        .await
                    {
                        out.extend(tracks);
                    }
                }
                out.extend(res.tracks);
            }
        }

        self.put_cached_expansion(cache_key, out.clone()).await;
        out
    }

    async fn expand_spotify_seed(
        &self,
        spotify: &SpotifyProvider,
        seed: &SeedCandidate,
    ) -> Vec<Track> {
        let cache_key = format!(
            "sp:{}:{}",
            seed.artist_id.as_deref().unwrap_or(""),
            normalize_artist_key(&seed.artist_name)
        );
        if let Some(cached) = self.get_cached_expansion(&cache_key).await {
            return cached;
        }

        let mut out = Vec::new();
        if let Some(ref aid) = seed.artist_id {
            if let Ok(artist) = spotify.get_artist(aid).await {
                out.extend(artist.top_songs);
                for rel in artist.related_artists.iter().take(2) {
                    if let Some(ref rid) = rel.browse_id {
                        if let Ok(rel_art) = spotify.get_artist(rid).await {
                            out.extend(rel_art.top_songs.into_iter().take(6));
                        }
                    }
                }
            }
        }
        if out.is_empty() && !seed.artist_name.is_empty() {
            if let Ok(res) = spotify.search(&seed.artist_name).await {
                out.extend(res.tracks);
            }
        }

        self.put_cached_expansion(cache_key, out.clone()).await;
        out
    }

    async fn expand_apple_seed(
        &self,
        apple: &AppleMusicProvider,
        seed: &SeedCandidate,
    ) -> Vec<Track> {
        let cache_key = format!(
            "ap:{}:{}",
            seed.artist_id.as_deref().unwrap_or(""),
            normalize_artist_key(&seed.artist_name)
        );
        if let Some(cached) = self.get_cached_expansion(&cache_key).await {
            return cached;
        }

        let mut out = Vec::new();
        if let Some(ref aid) = seed.artist_id {
            if let Ok(artist) = apple.get_artist(aid).await {
                out.extend(artist.top_songs);
            }
        }
        if out.is_empty() && !seed.artist_name.is_empty() {
            if let Ok(res) = apple.search(&seed.artist_name).await {
                out.extend(res.tracks);
            }
        }

        self.put_cached_expansion(cache_key, out.clone()).await;
        out
    }

    async fn expand_soundcloud_seed(
        &self,
        soundcloud: &SoundCloudProvider,
        seed: &SeedCandidate,
    ) -> Vec<Track> {
        let cache_key = format!(
            "sc:{}:{}",
            seed.track_id.as_deref().unwrap_or(""),
            normalize_artist_key(&seed.artist_name)
        );
        if let Some(cached) = self.get_cached_expansion(&cache_key).await {
            return cached;
        }

        let mut out = Vec::new();
        if let Some(ref tid) = seed.track_id {
            if let Ok(related) = soundcloud.get_related_tracks(tid, 25).await {
                out.extend(related);
            }
        }
        if out.is_empty() {
            if let Some(ref aid) = seed.artist_id {
                if let Ok(artist) = soundcloud.get_artist(aid).await {
                    out.extend(artist.top_songs);
                }
            }
        }
        if out.is_empty() && !seed.artist_name.is_empty() {
            if let Ok(res) = soundcloud.search(&seed.artist_name).await {
                if let Some(first) = res.tracks.first() {
                    if let Ok(related) = soundcloud.get_related_tracks(&first.id, 25).await {
                        out.extend(related);
                    }
                }
                out.extend(res.tracks);
            }
        }

        self.put_cached_expansion(cache_key, out.clone()).await;
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn generate_personalized_home(
        &self,
        provider: ProviderKind,
        innertube: &InnerTubeClient,
        spotify: &SpotifyProvider,
        apple: &AppleMusicProvider,
        soundcloud: &SoundCloudProvider,
        mood_params: Option<String>,
        mood_label: Option<String>,
    ) -> Result<PersonalizedHomePayload, String> {
        let now = now_unix_secs();
        let slot = TimeSlot::current();
        let profile = self.engine.snapshot_provider(provider).await;

        // 1. Fetch provider home feed (with real continuations for YTM)
        let (mut sections, continuation, chips) = match provider {
            ProviderKind::YouTubeMusic => {
                let mut feed = innertube.get_home(None, mood_params.clone()).await?;
                let mut all_sections = feed.sections;
                let mut next_cont = feed.continuation.take();

                // Automatically fetch 1-2 continuations to deliver 5-7 rich shelves on entry
                for _ in 0..2 {
                    if all_sections.len() >= 6 {
                        break;
                    }
                    let Some(ct) = next_cont.take() else {
                        break;
                    };
                    if let Ok(more) = innertube.get_home(Some(ct), None).await {
                        all_sections.extend(more.sections);
                        next_cont = more.continuation;
                    } else {
                        break;
                    }
                }
                let final_chips = if feed.chips.is_empty() {
                    default_mood_chips()
                } else {
                    feed.chips
                };
                (all_sections, next_cont, final_chips)
            }
            ProviderKind::Spotify => {
                let mut secs = spotify.get_home().await.unwrap_or_default();
                if let Some(ref label) = mood_label {
                    let kw = mood_search_keywords(label);
                    if let Ok(res) = spotify.search(kw).await {
                        if !res.tracks.is_empty() {
                            let items = res
                                .tracks
                                .into_iter()
                                .take(12)
                                .map(|t| track_to_media_item(&t))
                                .collect();
                            secs.insert(
                                0,
                                HomeSection {
                                    title: format!("Estado de ánimo: {label}"),
                                    strapline: Some("Spotify".to_string()),
                                    items,
                                    is_quick_picks: true,
                                },
                            );
                        }
                    }
                }
                (secs, None, default_mood_chips())
            }
            ProviderKind::AppleMusic => {
                let mut secs = apple.get_home().await.unwrap_or_default();
                if let Some(ref label) = mood_label {
                    let kw = mood_search_keywords(label);
                    if let Ok(res) = apple.search(kw).await {
                        if !res.tracks.is_empty() {
                            let items = res
                                .tracks
                                .into_iter()
                                .take(12)
                                .map(|t| track_to_media_item(&t))
                                .collect();
                            secs.insert(
                                0,
                                HomeSection {
                                    title: format!("Estado de ánimo: {label}"),
                                    strapline: Some("Apple Music".to_string()),
                                    items,
                                    is_quick_picks: true,
                                },
                            );
                        }
                    }
                }
                (secs, None, default_mood_chips())
            }
            ProviderKind::SoundCloud => {
                let mut secs = soundcloud.get_home().await.unwrap_or_default();
                if let Some(ref label) = mood_label {
                    let kw = mood_search_keywords(label);
                    if let Ok(res) = soundcloud.search(kw).await {
                        if !res.tracks.is_empty() {
                            let items = res
                                .tracks
                                .into_iter()
                                .take(12)
                                .map(|t| track_to_media_item(&t))
                                .collect();
                            secs.insert(
                                0,
                                HomeSection {
                                    title: format!("Estado de ánimo: {label}"),
                                    strapline: Some("SoundCloud".to_string()),
                                    items,
                                    is_quick_picks: true,
                                },
                            );
                        }
                    }
                }
                (secs, None, default_mood_chips())
            }
        };

        // Extract fallback tracks from provider home sections and liked tracks if cold start
        let mut fallback_tracks: Vec<Track> = sections
            .iter()
            .flat_map(|s| s.items.iter())
            .filter_map(|m| media_item_to_track(m, provider))
            .collect();

        if profile.tracks.len() < 3 && fallback_tracks.len() < 8 {
            let liked = match provider {
                ProviderKind::Spotify => spotify.get_liked_tracks().await.unwrap_or_default(),
                ProviderKind::AppleMusic => apple.get_liked_tracks().await.unwrap_or_default(),
                ProviderKind::SoundCloud => soundcloud.get_liked_tracks().await.unwrap_or_default(),
                ProviderKind::YouTubeMusic => Vec::new(),
            };
            fallback_tracks.extend(liked);
        }

        // 2. Select 3-4 seeds & expand against active provider's real graph
        let seeds = self.select_seeds(&profile, &fallback_tracks, now, slot);
        let mut expanded_by_seed: Vec<(SeedCandidate, Vec<Track>)> = Vec::new();
        for seed in &seeds {
            let tracks = match provider {
                ProviderKind::YouTubeMusic => self.expand_youtube_seed(innertube, seed).await,
                ProviderKind::Spotify => self.expand_spotify_seed(spotify, seed).await,
                ProviderKind::AppleMusic => self.expand_apple_seed(apple, seed).await,
                ProviderKind::SoundCloud => self.expand_soundcloud_seed(soundcloud, seed).await,
            };
            if !tracks.is_empty() {
                expanded_by_seed.push((seed.clone(), tracks));
            }
        }

        // Save used seeds for next cycle's rotation
        let seed_keys: Vec<String> = seeds
            .iter()
            .map(|s| normalize_artist_key(&s.artist_name))
            .collect();
        self.engine.update_last_seeds(provider, seed_keys).await;

        // 3. Gather familiar anchors (sorted by effective score + anti-fatigue)
        let familiar_tracks: Vec<Track> = profile
            .top_tracks_at(now, Some(slot), 40)
            .into_iter()
            .map(|a| affinity_to_track(&a, provider))
            .collect();

        let mut discovery_pool: Vec<Track> = expanded_by_seed
            .iter()
            .flat_map(|(_, ts)| ts.iter().cloned())
            .collect();
        discovery_pool.extend(fallback_tracks.clone());

        // Sort discovery pool by effective score (respecting anti-fatigue and blocking)
        discovery_pool.retain(|t| !t.id.is_empty() && !profile.is_blocked_at(&t.id, now));
        discovery_pool.sort_by(|a, b| {
            let sa = profile.effective_track_score_at(&a.id, &track_primary_artist(a), now, slot);
            let sb = profile.effective_track_score_at(&b.id, &track_primary_artist(b), now, slot);
            sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
        });

        // 4. Build 3 Dynamic Hero Mixes (20-30 tracks each)
        let moment_tracks = curate_balanced_mix(
            &familiar_tracks,
            &discovery_pool,
            &profile,
            now,
            25,
            false,
        );
        let discovery_tracks = build_daily_discovery_mix(
            &discovery_pool,
            &familiar_tracks,
            &profile,
            now,
            25,
        );
        let dj_tracks = curate_balanced_mix(
            &familiar_tracks,
            &discovery_pool,
            &profile,
            now,
            24,
            true,
        );

        let mut mixes = Vec::new();
        if !moment_tracks.is_empty() {
            mixes.push(DynamicMix {
                id: format!("mix-moment-{}", slot.as_key()),
                title: slot.mix_title().to_string(),
                subtitle: build_artists_subtitle(&moment_tracks),
                kind: "moment".to_string(),
                auto_dj_mode: false,
                tracks: moment_tracks,
            });
        }
        if !discovery_tracks.is_empty() {
            mixes.push(DynamicMix {
                id: "mix-daily-discovery".to_string(),
                title: "Descubrimiento Diario".to_string(),
                subtitle: build_artists_subtitle(&discovery_tracks),
                kind: "discovery".to_string(),
                auto_dj_mode: false,
                tracks: discovery_tracks,
            });
        }
        if !dj_tracks.is_empty() {
            mixes.push(DynamicMix {
                id: "mix-dj-continuous".to_string(),
                title: "Mix DJ Continuo".to_string(),
                subtitle: build_artists_subtitle(&dj_tracks),
                kind: "dj".to_string(),
                auto_dj_mode: true,
                tracks: dj_tracks,
            });
        }

        // 5. Build 1-2 Dynamic Contextual Shelves ("Porque escuchaste a {Artista}" / "Similar a {Canción}")
        let mut contextual_shelves = Vec::new();
        for (idx, (seed, tracks)) in expanded_by_seed.iter().take(2).enumerate() {
            let mut filtered: Vec<Track> = tracks
                .iter()
                .filter(|t| !t.id.is_empty() && !profile.is_blocked_at(&t.id, now))
                .take(12)
                .cloned()
                .collect();
            if filtered.is_empty() {
                continue;
            }
            // Deduplicate inside shelf
            let mut seen = HashSet::new();
            filtered.retain(|t| seen.insert(t.id.clone()));

            let title = if idx == 0 {
                format!("Porque escuchaste a {}", seed.artist_name)
            } else if let Some(ref tt) = seed.track_title {
                format!("Similar a {tt}")
            } else {
                format!("Más de {}", seed.artist_name)
            };
            contextual_shelves.push(PersonalizedShelf {
                title,
                strapline: Some("Basado en tu actividad".to_string()),
                tracks: filtered,
            });
        }

        // 6. Quick Picks / "Vuelve a escuchar" (9 tracks rotated by anti-fatigue)
        let mut quick_picks_pool = curate_balanced_mix(
            &familiar_tracks,
            &discovery_pool,
            &profile,
            now,
            18,
            false,
        );
        quick_picks_pool.sort_by(|a, b| {
            let sa = profile.effective_track_score_at(&a.id, &track_primary_artist(a), now, slot);
            let sb = profile.effective_track_score_at(&b.id, &track_primary_artist(b), now, slot);
            sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
        });
        let quick_picks: Vec<Track> = quick_picks_pool.into_iter().take(9).collect();

        // Filter out blocked tracks from provider sections too
        for sec in &mut sections {
            sec.items.retain(|item| {
                let tid = item.video_id.as_deref().unwrap_or(&item.id);
                !profile.is_blocked_at(tid, now)
            });
        }
        sections.retain(|s| !s.items.is_empty());

        // Record impressions for anti-fatigue rotation
        let shown_ids: Vec<String> = quick_picks
            .iter()
            .map(|t| t.id.clone())
            .chain(
                mixes
                    .iter()
                    .flat_map(|m| m.tracks.iter().take(4).map(|t| t.id.clone())),
            )
            .collect();
        self.engine.record_impressions(provider, &shown_ids).await;

        Ok(PersonalizedHomePayload {
            provider,
            time_slot: slot.as_key().to_string(),
            greeting: greeting_for_slot(slot).to_string(),
            mixes,
            contextual_shelves,
            quick_picks,
            sections,
            continuation,
            chips,
        })
    }
}

fn track_to_media_item(t: &Track) -> MediaItem {
    MediaItem {
        id: t.id.clone(),
        title: t.title.clone(),
        subtitle: t
            .artists
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        thumbnail_url: t.thumbnail_url.clone(),
        item_type: "track".to_string(),
        video_id: Some(t.id.clone()),
        browse_id: None,
        playlist_id: t.playlist_id.clone(),
        artists: t.artists.clone(),
        album: t.album.clone(),
        duration_seconds: t.duration_seconds,
        duration_text: t.duration_text.clone(),
    }
}
