use std::collections::{HashMap, HashSet};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::innertube::InnerTubeClient;
use crate::models::Track;
use crate::providers::apple::AppleMusicProvider;
use crate::providers::soundcloud::SoundCloudProvider;
use crate::providers::spotify::SpotifyProvider;
use crate::providers::{MusicProvider, ProviderKind};
use crate::taste::engine::{
    normalize_artist_key, now_unix_secs, ArtistAffinity, TasteEngine, TimeSlot, TrackAffinity,
};

const MAX_LIKED_TRACKS: usize = 60;
const MAX_RECENT_TRACKS: usize = 40;
const MAX_PLAYLISTS: usize = 3;
const MAX_TRACKS_PER_PLAYLIST: usize = 25;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColdStartReadyPayload {
    pub provider: ProviderKind,
    pub seeded_tracks: usize,
    pub seeded_artists: usize,
}

#[derive(Default)]
struct ArtistAccumulator {
    artist_id: Option<String>,
    name: String,
    likes_score: f64,
    recent_score: f64,
    playlist_score: f64,
    sources: HashSet<&'static str>,
    last_interacted_at: u64,
}

fn primary_artist_info(track: &Track) -> (Option<String>, String) {
    if let Some(a) = track.artists.first() {
        let name = a.name.trim();
        if !name.is_empty() {
            return (a.id.clone(), name.to_string());
        }
    }
    (None, "Artista".to_string())
}

/// Pure, deterministic hydrator that converts liked tracks, recent history, and user playlists
/// into initial `TrackAffinity` and `ArtistAffinity` entries with position decay,
/// recurrence bonus (`x1.25` for multi-source anchor artists), and staggered timestamps (2–10 days ago).
pub fn build_cold_start_affinities(
    liked_tracks: &[Track],
    recent_history: &[Track],
    playlist_batches: &[Vec<Track>],
    now: u64,
) -> (Vec<TrackAffinity>, Vec<ArtistAffinity>) {
    let mut track_map: HashMap<String, TrackAffinity> = HashMap::new();
    let mut artist_map: HashMap<String, ArtistAccumulator> = HashMap::new();

    let mut upsert_track = |tr: &Track, score: f64, idx: usize| {
        if tr.id.trim().is_empty() {
            return;
        }
        let (artist_id, artist_name) = primary_artist_info(tr);
        let days_ago = 2 + ((idx % 9) as u64);
        let ts = now.saturating_sub(days_ago * 86_400);

        let entry = track_map
            .entry(tr.id.clone())
            .or_insert_with(|| TrackAffinity {
                track_id: tr.id.clone(),
                title: tr.title.clone(),
                artist_id,
                artist_name,
                thumbnail_url: tr.thumbnail_url.clone(),
                duration_seconds: tr.duration_seconds,
                score: 0.0,
                play_count: 0,
                last_interacted_at: ts,
                blocked_until: None,
                slot_scores: HashMap::from([(TimeSlot::from_hour(14), 0.5)]),
                is_cold_start_seed: true,
            });
        if score > entry.score {
            entry.score = score;
        }
        if ts > entry.last_interacted_at {
            entry.last_interacted_at = ts;
        }
    };

    // 1. Liked / Favorite tracks (max 60): +3.6 down to +1.6
    let liked_slice = &liked_tracks[..liked_tracks.len().min(MAX_LIKED_TRACKS)];
    let liked_len = liked_slice.len();
    for (idx, tr) in liked_slice.iter().enumerate() {
        let ratio = if liked_len <= 1 {
            0.0
        } else {
            idx as f64 / (liked_len - 1) as f64
        };
        let track_score = 3.6 - 2.0 * ratio;
        upsert_track(tr, track_score, idx);

        let (aid, aname) = primary_artist_info(tr);
        let akey = normalize_artist_key(&aname);
        if !akey.is_empty() && akey != "artista" {
            let acc = artist_map.entry(akey).or_insert_with(|| ArtistAccumulator {
                artist_id: aid.clone(),
                name: aname.clone(),
                last_interacted_at: now.saturating_sub(2 * 86_400),
                ..Default::default()
            });
            acc.sources.insert("likes");
            acc.likes_score = (acc.likes_score + 2.0).min(8.0);
        }
    }

    // 2. Recent history (max 40): +2.8 down to +1.4
    let recent_slice = &recent_history[..recent_history.len().min(MAX_RECENT_TRACKS)];
    let recent_len = recent_slice.len();
    for (idx, tr) in recent_slice.iter().enumerate() {
        let ratio = if recent_len <= 1 {
            0.0
        } else {
            idx as f64 / (recent_len - 1) as f64
        };
        let track_score = 2.8 - 1.4 * ratio;
        upsert_track(tr, track_score, idx + 1);

        let (aid, aname) = primary_artist_info(tr);
        let akey = normalize_artist_key(&aname);
        if !akey.is_empty() && akey != "artista" {
            let acc = artist_map.entry(akey).or_insert_with(|| ArtistAccumulator {
                artist_id: aid.clone(),
                name: aname.clone(),
                last_interacted_at: now.saturating_sub(3 * 86_400),
                ..Default::default()
            });
            acc.sources.insert("recent");
            acc.recent_score = (acc.recent_score + 1.8).min(7.2);
        }
    }

    // 3. User playlists (max 3 playlists, max 25 tracks each): +1.5 base
    for (p_idx, batch) in playlist_batches.iter().take(MAX_PLAYLISTS).enumerate() {
        if batch.is_empty() {
            continue;
        }
        for (t_idx, tr) in batch.iter().take(MAX_TRACKS_PER_PLAYLIST).enumerate() {
            upsert_track(tr, 1.5, p_idx * 3 + t_idx + 2);

            let (aid, aname) = primary_artist_info(tr);
            let akey = normalize_artist_key(&aname);
            if !akey.is_empty() && akey != "artista" {
                let acc = artist_map.entry(akey).or_insert_with(|| ArtistAccumulator {
                    artist_id: aid.clone(),
                    name: aname.clone(),
                    last_interacted_at: now.saturating_sub(4 * 86_400),
                    ..Default::default()
                });
                acc.sources.insert("playlists");
                acc.playlist_score = (acc.playlist_score + 1.2).min(6.0);
            }
        }
    }

    let artists: Vec<ArtistAffinity> = artist_map
        .into_iter()
        .map(|(key, acc)| {
            let base = acc.likes_score + acc.recent_score + acc.playlist_score;
            let multiplier = if acc.sources.len() >= 2 { 1.25 } else { 1.0 };
            ArtistAffinity {
                key,
                artist_id: acc.artist_id,
                name: acc.name,
                score: base * multiplier,
                last_interacted_at: acc.last_interacted_at,
            }
        })
        .collect();

    let tracks: Vec<TrackAffinity> = track_map.into_values().collect();
    (tracks, artists)
}

pub async fn run_smart_cold_start(
    provider: ProviderKind,
    taste_engine: TasteEngine,
    innertube: InnerTubeClient,
    spotify: SpotifyProvider,
    apple: AppleMusicProvider,
    soundcloud: SoundCloudProvider,
    app_handle: AppHandle,
) {
    let user_id: Option<String> = match provider {
        ProviderKind::YouTubeMusic => {
            let guard = innertube.auth().read().await;
            if !guard.is_authenticated() {
                return;
            }
            guard
                .account
                .as_ref()
                .and_then(|a| a.handle.clone().or_else(|| Some(a.name.clone())))
        }
        ProviderKind::Spotify => {
            let sp_state = spotify.session_state();
            let guard = sp_state.read().await;
            if !guard.is_authenticated() {
                return;
            }
            guard
                .account
                .as_ref()
                .and_then(|a| a.handle.clone().or_else(|| Some(a.name.clone())))
        }
        ProviderKind::AppleMusic => {
            let ap_state = apple.session_state();
            let guard = ap_state.read().await;
            if !guard.is_authenticated() {
                return;
            }
            guard
                .account
                .as_ref()
                .and_then(|a| a.handle.clone().or_else(|| Some(a.name.clone())))
        }
        ProviderKind::SoundCloud => match soundcloud.user_id().await {
            Some(uid) => Some(uid.to_string()),
            None => return,
        },
    };

    if !taste_engine
        .needs_cold_start(provider, user_id.as_deref())
        .await
    {
        return;
    }

    let mut liked_tracks: Vec<Track> = Vec::new();
    let mut recent_history: Vec<Track> = Vec::new();
    let mut playlist_batches: Vec<Vec<Track>> = Vec::new();

    match provider {
        ProviderKind::YouTubeMusic => {
            if let Ok(lib) = innertube.get_library().await {
                recent_history = lib.history.into_iter().take(MAX_RECENT_TRACKS).collect();
                for pl_item in lib.playlists.into_iter().take(MAX_PLAYLISTS) {
                    let pid = pl_item.browse_id.unwrap_or(pl_item.id);
                    if let Ok(pl) = innertube.get_playlist(&pid, None).await {
                        if !pl.tracks.is_empty() {
                            playlist_batches.push(
                                pl.tracks.into_iter().take(MAX_TRACKS_PER_PLAYLIST).collect(),
                            );
                        }
                    }
                }
            }
        }
        ProviderKind::Spotify => {
            if let Ok(liked) = spotify.get_liked_tracks().await {
                liked_tracks = liked.into_iter().take(MAX_LIKED_TRACKS).collect();
            }
            if let Ok(lib) = spotify.get_library_data().await {
                for pl_item in lib.playlists.into_iter().take(MAX_PLAYLISTS) {
                    if let Ok(pl) = spotify.get_playlist(&pl_item.id).await {
                        if !pl.tracks.is_empty() {
                            playlist_batches.push(
                                pl.tracks.into_iter().take(MAX_TRACKS_PER_PLAYLIST).collect(),
                            );
                        }
                    }
                }
            }
        }
        ProviderKind::AppleMusic => {
            if let Ok(liked) = apple.get_liked_tracks().await {
                liked_tracks = liked.into_iter().take(MAX_LIKED_TRACKS).collect();
            }
            if let Ok(lib) = apple.get_library_data().await {
                for pl_item in lib.playlists.into_iter().take(MAX_PLAYLISTS) {
                    if let Ok(pl) = apple.get_playlist(&pl_item.id).await {
                        if !pl.tracks.is_empty() {
                            playlist_batches.push(
                                pl.tracks.into_iter().take(MAX_TRACKS_PER_PLAYLIST).collect(),
                            );
                        }
                    }
                }
            }
        }
        ProviderKind::SoundCloud => {
            if let Ok(liked) = soundcloud.get_liked_tracks().await {
                liked_tracks = liked.into_iter().take(MAX_LIKED_TRACKS).collect();
            }
            if let Ok(hist) = soundcloud.get_play_history(MAX_RECENT_TRACKS).await {
                recent_history = hist.into_iter().take(MAX_RECENT_TRACKS).collect();
            }
            if let Ok(playlists) = soundcloud.get_user_playlists().await {
                for pl_item in playlists.into_iter().take(MAX_PLAYLISTS) {
                    if let Ok(pl) = soundcloud.get_playlist(&pl_item.id).await {
                        if !pl.tracks.is_empty() {
                            playlist_batches.push(
                                pl.tracks.into_iter().take(MAX_TRACKS_PER_PLAYLIST).collect(),
                            );
                        }
                    }
                }
            }
        }
    }

    let now = now_unix_secs();
    let (tracks, artists) =
        build_cold_start_affinities(&liked_tracks, &recent_history, &playlist_batches, now);

    let (seeded_tracks, seeded_artists) = taste_engine
        .apply_cold_start_result(provider, user_id, tracks, artists, now)
        .await;

    let _ = app_handle.emit(
        "taste:cold_start_ready",
        ColdStartReadyPayload {
            provider,
            seeded_tracks,
            seeded_artists,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ArtistRef;
    use crate::taste::engine::ProviderTasteProfile;

    fn mk_track(id: &str, artist: &str) -> Track {
        Track {
            id: id.to_string(),
            title: format!("Song {id}"),
            artists: vec![ArtistRef {
                id: Some(format!("art_{artist}")),
                name: artist.to_string(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn test_cold_start_hydrates_with_position_decay() {
        let now = 1_700_000_000;
        let liked: Vec<Track> = (0..20)
            .map(|i| mk_track(&format!("like_{i}"), &format!("Art{i}")))
            .collect();
        let recent = vec![mk_track("rec_0", "RecArt0")];
        let playlists = vec![vec![mk_track("pl_0", "PlArt0")]];

        let (tracks, artists) = build_cold_start_affinities(&liked, &recent, &playlists, now);
        assert_eq!(tracks.len(), 22);
        assert!(!artists.is_empty());

        let first_like = tracks.iter().find(|t| t.track_id == "like_0").unwrap();
        let last_like = tracks.iter().find(|t| t.track_id == "like_19").unwrap();
        assert!(first_like.score > last_like.score);
        assert!(first_like.is_cold_start_seed);
    }

    #[test]
    fn test_cold_start_recurrence_bonus_and_no_monopoly() {
        let now = 1_700_000_000;
        // AnchorArtist appears in likes, recent, AND playlists; SingleSourceArtist only in likes (5 times)
        let mut liked = vec![mk_track("l_anchor", "AnchorArtist")];
        for i in 0..5 {
            liked.push(mk_track(&format!("l_single_{i}"), "SingleSourceArtist"));
        }
        let recent = vec![mk_track("r_anchor", "AnchorArtist")];
        let playlists = vec![vec![mk_track("p_anchor", "AnchorArtist")]];

        let (_, artists) = build_cold_start_affinities(&liked, &recent, &playlists, now);
        let anchor = artists.iter().find(|a| a.name == "AnchorArtist").unwrap();
        let single = artists
            .iter()
            .find(|a| a.name == "SingleSourceArtist")
            .unwrap();

        // Anchor has 2.0 + 1.8 + 1.2 = 5.0 * 1.25 = 6.25
        assert!((anchor.score - 6.25).abs() < 1e-6);
        // SingleSourceArtist is capped at 8.0 from likes (no 1.25x bonus)
        assert!((single.score - 8.0).abs() < 1e-6);
    }

    #[test]
    fn test_cold_start_does_not_overwrite_existing_history_or_blocks() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let engine = TasteEngine::new_in_memory();
            let now = 1_700_000_000;
            // Simulate already completed cold start with >= 8 tracks
            let initial_tracks: Vec<TrackAffinity> = (0..8)
                .map(|i| TrackAffinity {
                    track_id: format!("existing_{i}"),
                    title: format!("Existing {i}"),
                    artist_id: None,
                    artist_name: "RealArtist".to_string(),
                    thumbnail_url: String::new(),
                    duration_seconds: None,
                    score: 10.0,
                    play_count: 5,
                    last_interacted_at: now,
                    blocked_until: Some(now + 100_000),
                    slot_scores: HashMap::new(),
                    is_cold_start_seed: false,
                })
                .collect();

            let (added, _) = engine
                .apply_cold_start_result(
                    ProviderKind::Spotify,
                    Some("user1".to_string()),
                    initial_tracks,
                    vec![],
                    now,
                )
                .await;
            assert_eq!(added, 8);

            // Second call must be a no-op
            let (added_again, _) = engine
                .apply_cold_start_result(
                    ProviderKind::Spotify,
                    Some("user1".to_string()),
                    vec![TrackAffinity {
                        track_id: "existing_0".to_string(),
                        title: "Overwritten".to_string(),
                        artist_id: None,
                        artist_name: "Fake".to_string(),
                        thumbnail_url: String::new(),
                        duration_seconds: None,
                        score: 1.0,
                        play_count: 0,
                        last_interacted_at: now,
                        blocked_until: None,
                        slot_scores: HashMap::new(),
                        is_cold_start_seed: true,
                    }],
                    vec![],
                    now + 10,
                )
                .await;
            assert_eq!(added_again, 0);

            let snap: ProviderTasteProfile = engine.snapshot_provider(ProviderKind::Spotify).await;
            let ex0 = snap.tracks.get("existing_0").unwrap();
            assert!((ex0.score - 10.0).abs() < 1e-6);
            assert!(ex0.blocked_until.is_some());
        });
    }

    #[test]
    fn test_cold_start_empty_account_is_safe() {
        let now = 1_700_000_000;
        let (tracks, artists) = build_cold_start_affinities(&[], &[], &[], now);
        assert!(tracks.is_empty());
        assert!(artists.is_empty());
    }
}
