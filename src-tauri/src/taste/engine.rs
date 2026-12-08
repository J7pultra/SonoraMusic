use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::config::{atomic_write_json, read_json_or_default, taste_profile_path};
use crate::providers::ProviderKind;

pub const MAX_TRACKS_PER_PROVIDER: usize = 600;
pub const MAX_ARTISTS_PER_PROVIDER: usize = 250;
pub const MAX_IMPRESSIONS_PER_PROVIDER: usize = 200;
pub const HALF_LIFE_DAYS: f64 = 7.0;
pub const ANTI_FATIGUE_WINDOW_SECS: u64 = 6 * 3600;
pub const BLOCK_DURATION_SECS: u64 = 30 * 86400;

/// Strict gate for official YouTube Music playbackTracking pings.
/// Returns `true` ONLY when the active provider is YouTube Music, the account is Premium,
/// and playback history sync is enabled in settings.
pub fn should_send_ytm_playback_tracking(
    provider: ProviderKind,
    is_premium: bool,
    sync_enabled: bool,
) -> bool {
    provider == ProviderKind::YouTubeMusic && is_premium && sync_enabled
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeSlot {
    Morning,
    Afternoon,
    Evening,
    LateNight,
}

impl TimeSlot {
    pub fn from_hour(hour: u32) -> Self {
        match hour {
            6..=11 => TimeSlot::Morning,
            12..=18 => TimeSlot::Afternoon,
            19..=23 => TimeSlot::Evening,
            _ => TimeSlot::LateNight,
        }
    }

    pub fn current() -> Self {
        Self::from_hour(current_local_hour())
    }

    pub fn as_key(self) -> &'static str {
        match self {
            TimeSlot::Morning => "morning",
            TimeSlot::Afternoon => "afternoon",
            TimeSlot::Evening => "evening",
            TimeSlot::LateNight => "late_night",
        }
    }

    pub fn mix_title(self) -> &'static str {
        match self {
            TimeSlot::Morning => "Tu Mix de la Mañana",
            TimeSlot::Afternoon => "Tu Mix de la Tarde",
            TimeSlot::Evening => "Tu Mix de la Noche",
            TimeSlot::LateNight => "Vibra Nocturna",
        }
    }
}

#[cfg(target_os = "windows")]
fn current_local_hour() -> u32 {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let st = unsafe { GetLocalTime() };
    u32::from(st.wHour)
}

#[cfg(not(target_os = "windows"))]
fn current_local_hour() -> u32 {
    ((now_unix_secs() / 3600) % 24) as u32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TasteSignalKind {
    Completed,
    ManualPlay,
    Like,
    EarlySkip,
    NotInterested,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TasteSignalInput {
    pub kind: TasteSignalKind,
    pub track_id: String,
    pub title: String,
    pub artist_id: Option<String>,
    pub artist_name: String,
    pub thumbnail_url: Option<String>,
    pub duration_seconds: Option<u64>,
    pub provider: Option<ProviderKind>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackAffinity {
    pub track_id: String,
    pub title: String,
    pub artist_id: Option<String>,
    pub artist_name: String,
    pub thumbnail_url: String,
    pub duration_seconds: Option<u64>,
    pub score: f64,
    pub play_count: u32,
    pub last_interacted_at: u64,
    pub blocked_until: Option<u64>,
    #[serde(default)]
    pub slot_scores: HashMap<TimeSlot, f64>,
    #[serde(default)]
    pub is_cold_start_seed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistAffinity {
    pub key: String,
    pub artist_id: Option<String>,
    pub name: String,
    pub score: f64,
    pub last_interacted_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImpressionRecord {
    pub track_id: String,
    pub shown_at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct ProviderTasteProfile {
    pub user_id: Option<String>,
    pub cold_start_completed: bool,
    pub cold_start_at: Option<i64>,
    pub tracks: HashMap<String, TrackAffinity>,
    pub artists: HashMap<String, ArtistAffinity>,
    pub impressions: Vec<ImpressionRecord>,
    pub last_seeds: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct TasteProfileStore {
    pub providers: HashMap<String, ProviderTasteProfile>,
}

pub fn normalize_artist_key(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

pub fn decay_factor(age_secs: u64) -> f64 {
    let age_days = age_secs as f64 / 86_400.0;
    0.5_f64.powf(age_days / HALF_LIFE_DAYS)
}

impl ProviderTasteProfile {
    pub fn record_signal_at(&mut self, input: &TasteSignalInput, now: u64, slot: TimeSlot) {
        let track_id = input.track_id.trim();
        if track_id.is_empty() {
            return;
        }

        let (track_delta, artist_delta, slot_delta, is_play, block_30d) = match input.kind {
            TasteSignalKind::Completed => (3.0, 2.0, 1.0, true, false),
            TasteSignalKind::ManualPlay => (4.0, 2.0, 0.5, true, false),
            TasteSignalKind::Like => (5.0, 3.0, 0.5, false, false),
            TasteSignalKind::EarlySkip => (-3.0, -1.2, 0.0, false, false),
            TasteSignalKind::NotInterested => (-15.0, -5.0, 0.0, false, true),
        };

        let entry = self
            .tracks
            .entry(track_id.to_string())
            .or_insert_with(|| TrackAffinity {
                track_id: track_id.to_string(),
                title: input.title.clone(),
                artist_id: input.artist_id.clone(),
                artist_name: input.artist_name.clone(),
                thumbnail_url: input.thumbnail_url.clone().unwrap_or_default(),
                duration_seconds: input.duration_seconds,
                score: 0.0,
                play_count: 0,
                last_interacted_at: now,
                blocked_until: None,
                slot_scores: HashMap::new(),
                is_cold_start_seed: false,
            });

        // Apply exponential decay to existing score before adding new delta
        let elapsed = now.saturating_sub(entry.last_interacted_at);
        entry.score = entry.score * decay_factor(elapsed) + track_delta;
        entry.last_interacted_at = now;
        entry.is_cold_start_seed = false;

        if !input.title.is_empty() {
            entry.title = input.title.clone();
        }
        if input.artist_id.is_some() {
            entry.artist_id = input.artist_id.clone();
        }
        if !input.artist_name.is_empty() {
            entry.artist_name = input.artist_name.clone();
        }
        if let Some(ref thumb) = input.thumbnail_url {
            if !thumb.is_empty() {
                entry.thumbnail_url = thumb.clone();
            }
        }
        if input.duration_seconds.is_some() {
            entry.duration_seconds = input.duration_seconds;
        }
        if is_play {
            entry.play_count = entry.play_count.saturating_add(1);
        }
        if slot_delta != 0.0 {
            let s = entry.slot_scores.entry(slot).or_insert(0.0);
            *s = *s * decay_factor(elapsed) + slot_delta;
        }
        if block_30d {
            entry.blocked_until = Some(now.saturating_add(BLOCK_DURATION_SECS));
        } else if matches!(input.kind, TasteSignalKind::Like | TasteSignalKind::ManualPlay) {
            // Explicit positive action clears any previous block
            entry.blocked_until = None;
        }

        let artist_name = input.artist_name.trim();
        if !artist_name.is_empty() {
            let akey = normalize_artist_key(artist_name);
            let artist_entry = self
                .artists
                .entry(akey.clone())
                .or_insert_with(|| ArtistAffinity {
                    key: akey,
                    artist_id: input.artist_id.clone(),
                    name: artist_name.to_string(),
                    score: 0.0,
                    last_interacted_at: now,
                });
            let a_elapsed = now.saturating_sub(artist_entry.last_interacted_at);
            artist_entry.score = artist_entry.score * decay_factor(a_elapsed) + artist_delta;
            artist_entry.last_interacted_at = now;
            if input.artist_id.is_some() {
                artist_entry.artist_id = input.artist_id.clone();
            }
        }

        self.enforce_lru_caps();
    }

    pub fn record_impressions_at(&mut self, track_ids: &[String], now: u64) {
        if track_ids.is_empty() {
            return;
        }
        let id_set: HashSet<&str> = track_ids.iter().map(|s| s.as_str()).collect();
        self.impressions
            .retain(|imp| !id_set.contains(imp.track_id.as_str()));
        for tid in track_ids {
            if !tid.is_empty() {
                self.impressions.push(ImpressionRecord {
                    track_id: tid.clone(),
                    shown_at: now,
                });
            }
        }
        if self.impressions.len() > MAX_IMPRESSIONS_PER_PROVIDER {
            let excess = self.impressions.len() - MAX_IMPRESSIONS_PER_PROVIDER;
            self.impressions.drain(0..excess);
        }
    }

    pub fn is_blocked_at(&self, track_id: &str, now: u64) -> bool {
        self.tracks
            .get(track_id)
            .and_then(|t| t.blocked_until)
            .map(|until| until > now)
            .unwrap_or(false)
    }

    pub fn anti_fatigue_penalty_at(&self, track_id: &str, now: u64) -> f64 {
        let Some(imp) = self
            .impressions
            .iter()
            .rev()
            .find(|i| i.track_id == track_id)
        else {
            return 0.0;
        };
        let age = now.saturating_sub(imp.shown_at);
        if age >= ANTI_FATIGUE_WINDOW_SECS {
            return 0.0;
        }
        let ratio = 1.0 - (age as f64 / ANTI_FATIGUE_WINDOW_SECS as f64);
        8.0 * ratio
    }

    pub fn effective_track_score_at(&self, track_id: &str, artist_name: &str, now: u64, slot: TimeSlot) -> f64 {
        let mut score = 0.0;
        if let Some(t) = self.tracks.get(track_id) {
            let age = now.saturating_sub(t.last_interacted_at);
            score += t.score * decay_factor(age);
            if let Some(&slot_val) = t.slot_scores.get(&slot) {
                score += slot_val * decay_factor(age);
            }
        }
        let akey = normalize_artist_key(artist_name);
        if let Some(a) = self.artists.get(&akey) {
            let age = now.saturating_sub(a.last_interacted_at);
            score += (a.score * decay_factor(age)) * 0.45;
        }
        score -= self.anti_fatigue_penalty_at(track_id, now);
        score
    }

    pub fn has_played_track(&self, track_id: &str) -> bool {
        self.tracks
            .get(track_id)
            .map(|t| t.play_count > 0)
            .unwrap_or(false)
    }

    pub fn top_artists_at(&self, now: u64, limit: usize) -> Vec<ArtistAffinity> {
        let mut list: Vec<(f64, ArtistAffinity)> = self
            .artists
            .values()
            .filter_map(|a| {
                let age = now.saturating_sub(a.last_interacted_at);
                let eff = a.score * decay_factor(age);
                if eff > 0.1 {
                    Some((eff, a.clone()))
                } else {
                    None
                }
            })
            .collect();
        list.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        list.into_iter().take(limit).map(|(_, a)| a).collect()
    }

    pub fn top_tracks_at(&self, now: u64, slot: Option<TimeSlot>, limit: usize) -> Vec<TrackAffinity> {
        let mut list: Vec<(f64, TrackAffinity)> = self
            .tracks
            .values()
            .filter(|t| !self.is_blocked_at(&t.track_id, now))
            .filter_map(|t| {
                let age = now.saturating_sub(t.last_interacted_at);
                let mut eff = t.score * decay_factor(age);
                if let Some(s) = slot {
                    eff += t.slot_scores.get(&s).copied().unwrap_or(0.0) * decay_factor(age);
                }
                eff -= self.anti_fatigue_penalty_at(&t.track_id, now);
                if eff > -2.0 {
                    Some((eff, t.clone()))
                } else {
                    None
                }
            })
            .collect();
        list.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        list.into_iter().take(limit).map(|(_, t)| t).collect()
    }

    fn enforce_lru_caps(&mut self) {
        if self.tracks.len() > MAX_TRACKS_PER_PROVIDER {
            let mut keys: Vec<(String, u64, bool)> = self
                .tracks
                .iter()
                .map(|(k, v)| (k.clone(), v.last_interacted_at, v.blocked_until.is_some()))
                .collect();
            // Evict non-blocked oldest tracks first
            keys.sort_by_key(|(_, ts, blocked)| (*blocked, *ts));
            let to_remove = self.tracks.len() - MAX_TRACKS_PER_PROVIDER;
            for (k, _, _) in keys.into_iter().take(to_remove) {
                self.tracks.remove(&k);
            }
        }

        if self.artists.len() > MAX_ARTISTS_PER_PROVIDER {
            let mut keys: Vec<(String, u64)> = self
                .artists
                .iter()
                .map(|(k, v)| (k.clone(), v.last_interacted_at))
                .collect();
            keys.sort_by_key(|(_, ts)| *ts);
            let to_remove = self.artists.len() - MAX_ARTISTS_PER_PROVIDER;
            for (k, _) in keys.into_iter().take(to_remove) {
                self.artists.remove(&k);
            }
        }

        if self.impressions.len() > MAX_IMPRESSIONS_PER_PROVIDER {
            let excess = self.impressions.len() - MAX_IMPRESSIONS_PER_PROVIDER;
            self.impressions.drain(0..excess);
        }
    }
}

#[derive(Clone)]
pub struct TasteEngine {
    store: Arc<RwLock<TasteProfileStore>>,
    path: Option<PathBuf>,
}

impl TasteEngine {
    pub fn load_default() -> Self {
        let path = taste_profile_path().ok();
        let store = path
            .as_ref()
            .map(|p| read_json_or_default::<TasteProfileStore>(p))
            .unwrap_or_default();
        Self {
            store: Arc::new(RwLock::new(store)),
            path,
        }
    }

    pub fn new_in_memory() -> Self {
        Self {
            store: Arc::new(RwLock::new(TasteProfileStore::default())),
            path: None,
        }
    }

    pub async fn record_signal(&self, provider: ProviderKind, input: TasteSignalInput) {
        let now = now_unix_secs();
        let slot = TimeSlot::current();
        let snapshot = {
            let mut guard = self.store.write().await;
            let profile = guard
                .providers
                .entry(provider.as_theme_key().to_string())
                .or_default();
            profile.record_signal_at(&input, now, slot);
            guard.clone()
        };
        if let Some(ref p) = self.path {
            let _ = atomic_write_json(p, &snapshot);
        }
    }

    pub async fn record_impressions(&self, provider: ProviderKind, track_ids: &[String]) {
        if track_ids.is_empty() {
            return;
        }
        let now = now_unix_secs();
        let snapshot = {
            let mut guard = self.store.write().await;
            let profile = guard
                .providers
                .entry(provider.as_theme_key().to_string())
                .or_default();
            profile.record_impressions_at(track_ids, now);
            guard.clone()
        };
        if let Some(ref p) = self.path {
            let _ = atomic_write_json(p, &snapshot);
        }
    }

    pub async fn update_last_seeds(&self, provider: ProviderKind, seeds: Vec<String>) {
        let snapshot = {
            let mut guard = self.store.write().await;
            let profile = guard
                .providers
                .entry(provider.as_theme_key().to_string())
                .or_default();
            profile.last_seeds = seeds;
            guard.clone()
        };
        if let Some(ref p) = self.path {
            let _ = atomic_write_json(p, &snapshot);
        }
    }

    pub async fn snapshot_provider(&self, provider: ProviderKind) -> ProviderTasteProfile {
        let guard = self.store.read().await;
        guard
            .providers
            .get(provider.as_theme_key())
            .cloned()
            .unwrap_or_default()
    }

    pub async fn needs_cold_start(&self, provider: ProviderKind, user_id: Option<&str>) -> bool {
        let mut reset_needed = false;
        let result = {
            let guard = self.store.read().await;
            match guard.providers.get(provider.as_theme_key()) {
                None => true,
                Some(profile) => {
                    if let (Some(new_uid), Some(old_uid)) = (user_id, profile.user_id.as_deref()) {
                        if !new_uid.is_empty() && !old_uid.is_empty() && new_uid != old_uid {
                            reset_needed = true;
                            true
                        } else {
                            !profile.cold_start_completed || profile.tracks.len() < 8
                        }
                    } else {
                        !profile.cold_start_completed || profile.tracks.len() < 8
                    }
                }
            }
        };

        if reset_needed {
            let snapshot = {
                let mut guard = self.store.write().await;
                guard.providers.insert(
                    provider.as_theme_key().to_string(),
                    ProviderTasteProfile {
                        user_id: user_id.map(|s| s.to_string()),
                        ..Default::default()
                    },
                );
                guard.clone()
            };
            if let Some(ref p) = self.path {
                let _ = atomic_write_json(p, &snapshot);
            }
        }

        result
    }

    pub async fn apply_cold_start_result(
        &self,
        provider: ProviderKind,
        user_id: Option<String>,
        new_tracks: Vec<TrackAffinity>,
        new_artists: Vec<ArtistAffinity>,
        now: u64,
    ) -> (usize, usize) {
        let (seeded_tracks, seeded_artists, snapshot) = {
            let mut guard = self.store.write().await;
            let profile = guard
                .providers
                .entry(provider.as_theme_key().to_string())
                .or_default();

            if profile.cold_start_completed && profile.tracks.len() >= 8 {
                return (0, 0);
            }

            if user_id.is_some() {
                profile.user_id = user_id;
            }

            let mut added_tracks = 0usize;
            for t in new_tracks {
                // Never overwrite existing real user history or blocked tracks
                if !profile.tracks.contains_key(&t.track_id) {
                    profile.tracks.insert(t.track_id.clone(), t);
                    added_tracks += 1;
                }
            }

            let mut added_artists = 0usize;
            for a in new_artists {
                if let Some(existing) = profile.artists.get_mut(&a.key) {
                    // Only boost if it's not already heavily scored by real plays
                    if existing.score < a.score {
                        existing.score = a.score;
                    }
                } else {
                    profile.artists.insert(a.key.clone(), a);
                    added_artists += 1;
                }
            }

            profile.cold_start_completed = true;
            profile.cold_start_at = Some(now as i64);
            profile.enforce_lru_caps();
            (added_tracks, added_artists, guard.clone())
        };

        if let Some(ref p) = self.path {
            let _ = atomic_write_json(p, &snapshot);
        }

        (seeded_tracks, seeded_artists)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_signal(kind: TasteSignalKind, id: &str, artist: &str) -> TasteSignalInput {
        TasteSignalInput {
            kind,
            track_id: id.to_string(),
            title: format!("Title {id}"),
            artist_id: Some(format!("art_{artist}")),
            artist_name: artist.to_string(),
            thumbnail_url: None,
            duration_seconds: Some(200),
            provider: Some(ProviderKind::YouTubeMusic),
        }
    }

    #[test]
    fn test_should_send_ytm_playback_tracking_strict_gate() {
        assert!(should_send_ytm_playback_tracking(
            ProviderKind::YouTubeMusic,
            true,
            true
        ));
        assert!(!should_send_ytm_playback_tracking(
            ProviderKind::YouTubeMusic,
            true,
            false
        ));
        assert!(!should_send_ytm_playback_tracking(
            ProviderKind::YouTubeMusic,
            false,
            true
        ));
        assert!(!should_send_ytm_playback_tracking(
            ProviderKind::Spotify,
            true,
            true
        ));
        assert!(!should_send_ytm_playback_tracking(
            ProviderKind::Spotify,
            false,
            true
        ));
        assert!(!should_send_ytm_playback_tracking(
            ProviderKind::AppleMusic,
            true,
            true
        ));
        assert!(!should_send_ytm_playback_tracking(
            ProviderKind::AppleMusic,
            false,
            true
        ));
        assert!(!should_send_ytm_playback_tracking(
            ProviderKind::SoundCloud,
            true,
            true
        ));
        assert!(!should_send_ytm_playback_tracking(
            ProviderKind::SoundCloud,
            false,
            true
        ));
    }

    #[test]
    fn test_real_learning_completed_vs_early_skip() {
        let mut profile = ProviderTasteProfile::default();
        let now = 1_700_000_000;
        let slot = TimeSlot::Evening;

        profile.record_signal_at(&make_signal(TasteSignalKind::Completed, "t1", "Feid"), now, slot);
        let t1 = profile.tracks.get("t1").unwrap();
        assert!((t1.score - 3.0).abs() < 1e-6);
        assert!((t1.slot_scores.get(&slot).copied().unwrap_or(0.0) - 1.0).abs() < 1e-6);
        let art = profile.artists.get("feid").unwrap();
        assert!((art.score - 2.0).abs() < 1e-6);

        profile.record_signal_at(&make_signal(TasteSignalKind::EarlySkip, "t1", "Feid"), now + 10, slot);
        let t1_after = profile.tracks.get("t1").unwrap();
        assert!(t1_after.score < 1.0);
        let art_after = profile.artists.get("feid").unwrap();
        assert!(art_after.score < 2.0);
    }

    #[test]
    fn test_not_interested_blocks_for_30_days() {
        let mut profile = ProviderTasteProfile::default();
        let now = 1_700_000_000;
        profile.record_signal_at(
            &make_signal(TasteSignalKind::NotInterested, "bad1", "BadArtist"),
            now,
            TimeSlot::Afternoon,
        );

        assert!(profile.is_blocked_at("bad1", now + 3600));
        assert!(profile.is_blocked_at("bad1", now + 29 * 86_400));
        assert!(!profile.is_blocked_at("bad1", now + 30 * 86_400 + 1));
        assert!(profile.top_tracks_at(now + 100, None, 20).is_empty());
    }

    #[test]
    fn test_anti_fatigue_and_temporal_decay() {
        let mut profile = ProviderTasteProfile::default();
        let now = 1_700_000_000;
        let twenty_days_ago = now - 20 * 86_400;

        profile.record_signal_at(
            &make_signal(TasteSignalKind::Completed, "old_track", "OldArtist"),
            twenty_days_ago,
            TimeSlot::Morning,
        );
        profile.record_signal_at(
            &make_signal(TasteSignalKind::Completed, "new_track", "NewArtist"),
            now,
            TimeSlot::Morning,
        );

        let old_score =
            profile.effective_track_score_at("old_track", "OldArtist", now, TimeSlot::Morning);
        let new_score =
            profile.effective_track_score_at("new_track", "NewArtist", now, TimeSlot::Morning);
        assert!(new_score > old_score * 3.0);

        // Now mark new_track as recently shown in Home -> anti-fatigue penalty applies
        profile.record_impressions_at(&["new_track".to_string()], now);
        let penalized_score =
            profile.effective_track_score_at("new_track", "NewArtist", now + 60, TimeSlot::Morning);
        assert!(penalized_score < new_score);
    }

    #[test]
    fn test_daily_discovery_mix_proportion_and_no_duplicates() {
        use crate::models::{ArtistRef, Track};
        use crate::taste::discovery::build_daily_discovery_mix;

        let make_track = |id: &str, title: &str, artist: &str| Track {
            id: id.to_string(),
            title: title.to_string(),
            artists: vec![ArtistRef {
                id: None,
                name: artist.to_string(),
            }],
            ..Default::default()
        };

        let mut profile = ProviderTasteProfile::default();
        let now = 1_700_000_000;
        // Mark 4 tracks as already played
        for i in 0..4 {
            let tid = format!("known_{i}");
            profile.record_signal_at(
                &make_signal(TasteSignalKind::Completed, &tid, &format!("Artist{i}")),
                now,
                TimeSlot::Afternoon,
            );
        }

        let candidates: Vec<Track> = (0..12)
            .map(|i| make_track(&format!("fresh_{i}"), &format!("Fresh {i}"), &format!("NewArt{i}")))
            .chain(std::iter::once(make_track("fresh_0", "Fresh 0", "NewArt0"))) // duplicate
            .collect();
        let anchors: Vec<Track> = (0..4)
            .map(|i| make_track(&format!("known_{i}"), &format!("Title known_{i}"), &format!("Artist{i}")))
            .collect();

        let mix = build_daily_discovery_mix(&candidates, &anchors, &profile, now, 10);
        assert_eq!(mix.len(), 10);

        let mut ids = HashSet::new();
        let mut unplayed_count = 0;
        let mut known_count = 0;
        for t in &mix {
            assert!(ids.insert(t.id.clone()), "Duplicate track in discovery mix");
            if profile.has_played_track(&t.id) {
                known_count += 1;
            } else {
                unplayed_count += 1;
            }
        }
        assert!(unplayed_count >= 6, "Expected majority unplayed tracks, got {unplayed_count}");
        assert!(known_count >= 2, "Expected familiar anchors, got {known_count}");
    }
}
