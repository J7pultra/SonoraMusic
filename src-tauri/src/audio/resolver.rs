use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;
use tokio::sync::RwLock;
use url::Url;

use crate::audio::cipher::PlayerCipher;
use crate::auth::sapisid::{unix_timestamp_secs, WEB_REMIX_USER_AGENT};
use crate::innertube::client::{InnerTubeClient, PlayerClientKind};
use crate::models::{AppConfig, AudioQuality};

#[derive(Debug, Clone)]
pub struct ResolvedStream {
    pub video_id: String,
    pub url: String,
    pub mime_type: String,
    pub content_length: Option<u64>,
    pub approx_duration_seconds: Option<f64>,
    pub itag: i64,
    pub bitrate: u64,
    pub expires_at: u64,
    pub user_agent: String,
    pub client_kind: PlayerClientKind,
    pub quality_badge: String,
    pub is_premium_stream: bool,
    pub playback_tracking_url: Option<String>,
    pub watchtime_tracking_url: Option<String>,
}

#[derive(Clone)]
pub struct StreamResolver {
    innertube: InnerTubeClient,
    config: Arc<RwLock<AppConfig>>,
    cache: Arc<RwLock<HashMap<String, ResolvedStream>>>,
    cipher: PlayerCipher,
}

impl StreamResolver {
    pub fn new(innertube: InnerTubeClient, config: Arc<RwLock<AppConfig>>) -> Self {
        Self {
            innertube,
            config,
            cache: Arc::new(RwLock::new(HashMap::new())),
            cipher: PlayerCipher::new(),
        }
    }

    pub async fn invalidate(&self, video_id: &str) {
        let mut guard = self.cache.write().await;
        guard.remove(video_id);
    }

    pub async fn clear_memory_cache(&self) {
        let mut guard = self.cache.write().await;
        guard.clear();
    }

    pub async fn update_cached_url(&self, video_id: &str, new_url: String) {
        let mut guard = self.cache.write().await;
        if let Some(entry) = guard.get_mut(video_id) {
            entry.url = new_url;
        }
    }

    pub async fn get_cached_tracking_urls(
        &self,
        video_id: &str,
    ) -> Option<(Option<String>, Option<String>)> {
        let guard = self.cache.read().await;
        guard.get(video_id).map(|entry| {
            (
                entry.playback_tracking_url.clone(),
                entry.watchtime_tracking_url.clone(),
            )
        })
    }

    pub async fn resolve(&self, video_id: &str) -> Result<ResolvedStream, String> {
        self.resolve_with_skip(video_id, &[]).await
    }

    pub async fn resolve_excluding(
        &self,
        video_id: &str,
        exclude: &[PlayerClientKind],
    ) -> Result<ResolvedStream, String> {
        self.invalidate(video_id).await;
        self.resolve_with_skip(video_id, exclude).await
    }

    async fn resolve_with_skip(
        &self,
        video_id: &str,
        exclude: &[PlayerClientKind],
    ) -> Result<ResolvedStream, String> {
        let now = unix_timestamp_secs();
        if exclude.is_empty() {
            let guard = self.cache.read().await;
            if let Some(cached) = guard.get(video_id) {
                if cached.expires_at > now + 120 {
                    return Ok(cached.clone());
                }
            }
        }

        let quality = self.config.read().await.audio_quality.clone();
        let sts = self
            .cipher
            .get_signature_timestamp(self.innertube.http())
            .await
            .ok();

        let clients = [
            (PlayerClientKind::WebRemix, WEB_REMIX_USER_AGENT, sts),
            (
                PlayerClientKind::IosMusic,
                "com.google.ios.youtubemusic/7.29.1 (iPhone16,2; U; CPU iOS 18_1_0 like Mac OS X)",
                None,
            ),
            (
                PlayerClientKind::AndroidMusic,
                "com.google.android.apps.youtube.music/7.29.52 (Linux; U; Android 14) gzip",
                None,
            ),
        ];

        let mut errors: Vec<String> = Vec::new();

        for (kind, ua, client_sts) in clients {
            if exclude.contains(&kind) {
                continue;
            }
            match self.innertube.post_player(video_id, kind, client_sts).await {
                Ok(payload) => {
                    let status = payload
                        .get("playabilityStatus")
                        .and_then(|p| p.get("status"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("");

                    if status != "OK" {
                        let reason = payload
                            .get("playabilityStatus")
                            .and_then(|p| p.get("reason"))
                            .and_then(|r| r.as_str())
                            .unwrap_or(status);
                        errors.push(format!("{kind:?}: {reason}"));
                        continue;
                    }

                    match self
                        .pick_and_decipher_audio_format(video_id, &payload, &quality, ua, kind)
                        .await
                    {
                        Ok(stream) => {
                            if stream.is_premium_stream {
                                let mut auth_guard = self.innertube.auth().write().await;
                                if let Some(ref mut acc) = auth_guard.account {
                                    if !acc.is_premium {
                                        acc.is_premium = true;
                                        acc.plan_label = "Premium".to_string();
                                        let _ = crate::auth::save_session(&auth_guard);
                                    }
                                }
                            }
                            let mut guard = self.cache.write().await;
                            guard.insert(video_id.to_string(), stream.clone());
                            return Ok(stream);
                        }
                        Err(e) => {
                            errors.push(format!("{kind:?}: {e}"));
                        }
                    }
                }
                Err(e) => {
                    errors.push(format!("{kind:?}: {e}"));
                }
            }
        }

        Err(errors.join(" | "))
    }

    async fn pick_and_decipher_audio_format(
        &self,
        video_id: &str,
        payload: &Value,
        quality: &AudioQuality,
        user_agent: &str,
        client_kind: PlayerClientKind,
    ) -> Result<ResolvedStream, String> {
        let formats = payload
            .get("streamingData")
            .and_then(|s| s.get("adaptiveFormats"))
            .and_then(|f| f.as_array())
            .ok_or_else(|| "Missing adaptiveFormats".to_string())?;

        let priority: &[i64] = match quality {
            AudioQuality::High => &[141, 774, 251, 140, 250, 249, 139],
            AudioQuality::Medium => &[251, 140, 250, 249, 141, 774, 139],
            AudioQuality::Low => &[140, 250, 249, 139, 251],
        };

        let mut audio_candidates: Vec<&Value> = formats
            .iter()
            .filter(|f| {
                f.get("mimeType")
                    .and_then(|m| m.as_str())
                    .is_some_and(|m| m.starts_with("audio/"))
                    && (f.get("url").and_then(|u| u.as_str()).is_some()
                        || f.get("signatureCipher")
                            .and_then(|c| c.as_str())
                            .is_some()
                        || f.get("cipher").and_then(|c| c.as_str()).is_some())
            })
            .collect();

        if audio_candidates.is_empty() {
            return Err("No playable audio formats in adaptiveFormats".to_string());
        }

        let mut chosen: Option<&Value> = None;
        for wanted_itag in priority {
            if let Some(found) = audio_candidates
                .iter()
                .find(|f| f.get("itag").and_then(|i| i.as_i64()) == Some(*wanted_itag))
            {
                chosen = Some(*found);
                break;
            }
        }

        if chosen.is_none() {
            audio_candidates.sort_by_key(|f| {
                std::cmp::Reverse(f.get("bitrate").and_then(|b| b.as_u64()).unwrap_or(0))
            });
            chosen = audio_candidates.first().copied();
        }

        let f = chosen.ok_or_else(|| "No audio candidate selected".to_string())?;

        let final_url = if let Some(direct) = f.get("url").and_then(|u| u.as_str()) {
            self.cipher
                .decipher_direct_url(self.innertube.http(), direct)
                .await?
        } else if let Some(sig_cipher) = f
            .get("signatureCipher")
            .or_else(|| f.get("cipher"))
            .and_then(|c| c.as_str())
        {
            self.cipher
                .decipher_signature_cipher(self.innertube.http(), sig_cipher)
                .await?
        } else {
            return Err("Selected format had neither url nor signatureCipher".to_string());
        };

        let raw_mime = f
            .get("mimeType")
            .and_then(|m| m.as_str())
            .unwrap_or("audio/mp4");
        let mime_type = raw_mime
            .split(';')
            .next()
            .unwrap_or("audio/mp4")
            .trim()
            .to_string();

        let content_length = f.get("contentLength").and_then(|c| {
            c.as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .or_else(|| c.as_u64())
        });

        let approx_duration_seconds = f
            .get("approxDurationMs")
            .and_then(|d| {
                d.as_str()
                    .and_then(|s| s.parse::<f64>().ok())
                    .or_else(|| d.as_f64())
            })
            .filter(|ms| *ms > 0.0)
            .map(|ms| ms / 1000.0);

        let itag = f.get("itag").and_then(|i| i.as_i64()).unwrap_or(0);
        let bitrate = f.get("bitrate").and_then(|b| b.as_u64()).unwrap_or(0);
        let expires_at = extract_expire_param(&final_url)
            .unwrap_or_else(|| unix_timestamp_secs() + 5 * 3600);

        let is_premium_stream = itag == 141 || itag == 774;
        let quality_badge = match itag {
            141 => "256k AAC".to_string(),
            774 => "256k OPUS".to_string(),
            251 => "160k OPUS".to_string(),
            140 => "128k AAC".to_string(),
            250 => "70k OPUS".to_string(),
            249 => "50k OPUS".to_string(),
            139 => "48k AAC".to_string(),
            _ => {
                let kbps = (bitrate / 1000).max(64);
                let codec = if mime_type.contains("mp4") { "AAC" } else { "OPUS" };
                format!("{kbps}k {codec}")
            }
        };

        let playback_tracking_url = payload
            .pointer("/playbackTracking/videostatsPlaybackUrl/baseUrl")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let watchtime_tracking_url = payload
            .pointer("/playbackTracking/videostatsWatchtimeUrl/baseUrl")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        Ok(ResolvedStream {
            video_id: video_id.to_string(),
            url: final_url,
            mime_type,
            content_length,
            approx_duration_seconds,
            itag,
            bitrate,
            expires_at,
            user_agent: user_agent.to_string(),
            client_kind,
            quality_badge,
            is_premium_stream,
            playback_tracking_url,
            watchtime_tracking_url,
        })
    }
}

fn extract_expire_param(url_str: &str) -> Option<u64> {
    let parsed = Url::parse(url_str).ok()?;
    for (k, v) in parsed.query_pairs() {
        if k == "expire" {
            return v.parse::<u64>().ok();
        }
    }
    None
}
