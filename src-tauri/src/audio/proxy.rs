use std::collections::HashMap;
use std::convert::Infallible;
use std::error::Error as StdError;
use std::io::SeekFrom;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use bytes::Bytes;
use futures_util::StreamExt;
use reqwest::Client;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, RwLock};
use url::Url;

use crate::audio::bridge::{AnonymousAudioBridge, BridgeTrackQuery, ResolvedBridgeStream};
use crate::audio::cache::{AudioCache, PrefetchChunk};
use crate::audio::resolver::{ResolvedStream, StreamResolver};
use crate::innertube::client::PlayerClientKind;
use crate::innertube::InnerTubeClient;
use crate::logger::log_internal;
use crate::offline::OfflineStore;
use crate::providers::apple::AppleMusicProvider;
use crate::providers::soundcloud::{SoundCloudProvider, SoundCloudStreamInfo};
use crate::providers::spotify::SpotifyProvider;
use crate::providers::ProviderKind;

const PREFETCH_BYTES: usize = 512 * 1024;
const EXPOSE_HEADERS: &str = "Content-Length, Content-Range, Accept-Ranges, X-Sonora-Quality, X-Sonora-Error";
const HEADER_QUALITY: &str = "X-Sonora-Quality";
const HEADER_ERROR: &str = "X-Sonora-Error";

#[derive(Clone)]
pub struct AudioProxyState {
    pub resolver: StreamResolver,
    pub cache: AudioCache,
    pub offline: OfflineStore,
    pub spotify: SpotifyProvider,
    pub apple: AppleMusicProvider,
    pub soundcloud: SoundCloudProvider,
    pub innertube: InnerTubeClient,
    pub bridge: AnonymousAudioBridge,
    pub resolved_quality: Arc<RwLock<HashMap<String, String>>>,
    pub http: Client,
    pub http1: Client,
    pub port: u16,
}

impl AudioProxyState {
    pub async fn record_quality(&self, cache_key: &str, badge: &str) {
        if badge.trim().is_empty() {
            return;
        }
        let mut guard = self.resolved_quality.write().await;
        if guard.len() > 256 {
            guard.clear();
        }
        guard.insert(cache_key.to_string(), badge.to_string());
    }

    pub async fn get_recorded_quality(&self, provider: ProviderKind, track_id: &str) -> Option<String> {
        let key = AnonymousAudioBridge::cache_key(provider, track_id);
        self.resolved_quality.read().await.get(&key).cloned()
    }
}

pub(crate) fn build_stream_http_clients() -> Result<(Client, Client), String> {
    let http = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(25))
        .tcp_keepalive(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("Failed creating proxy HTTP client: {e}"))?;

    let http1 = Client::builder()
        .http1_only()
        .pool_max_idle_per_host(0)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(25))
        .tcp_keepalive(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("Failed creating proxy HTTP/1.1 fallback client: {e}"))?;

    Ok((http, http1))
}

pub async fn start_audio_proxy(
    resolver: StreamResolver,
    cache: AudioCache,
    offline: OfflineStore,
    spotify: SpotifyProvider,
    apple: AppleMusicProvider,
    soundcloud: SoundCloudProvider,
    innertube: InnerTubeClient,
    bridge: AnonymousAudioBridge,
) -> Result<AudioProxyState, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Failed binding local audio proxy: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed getting proxy local addr: {e}"))?
        .port();

    let (http, http1) = build_stream_http_clients()?;

    let state = AudioProxyState {
        resolver,
        cache,
        offline,
        spotify,
        apple,
        soundcloud,
        innertube,
        bridge,
        resolved_quality: Arc::new(RwLock::new(HashMap::new())),
        http,
        http1,
        port,
    };

    let router_state = state.clone();
    let app = Router::new()
        .route(
            "/stream/spotify/{track_id}",
            get(handle_spotify_stream)
                .head(handle_spotify_stream)
                .options(handle_options),
        )
        .route(
            "/stream/apple/{track_id}",
            get(handle_apple_stream)
                .head(handle_apple_stream)
                .options(handle_options),
        )
        .route(
            "/stream/soundcloud/{track_id}",
            get(handle_soundcloud_stream)
                .head(handle_soundcloud_stream)
                .options(handle_options),
        )
        .route(
            "/stream/{video_id}",
            get(handle_stream)
                .head(handle_stream)
                .options(handle_options),
        )
        .route("/offline-cover/{video_id}", get(handle_offline_cover))
        .with_state(router_state);

    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            eprintln!("Audio proxy server error: {e}");
        }
    });

    Ok(state)
}

pub async fn prefetch_next_track(state: AudioProxyState, video_id: String) {
    if state.offline.has_track(&video_id).await {
        return;
    }
    let ytm_key = AnonymousAudioBridge::cache_key(ProviderKind::YouTubeMusic, &video_id);
    if state.cache.get_cached(&ytm_key).await.is_some()
        || state.cache.get_cached(&video_id).await.is_some()
    {
        return;
    }
    if state.cache.get_prefetch(&ytm_key).await.is_some()
        || state.cache.get_prefetch(&video_id).await.is_some()
    {
        return;
    }

    let is_ytm_auth = state.innertube.auth().read().await.is_authenticated();
    let (url, mime_type, content_length, user_agent, extra_headers, is_web) = if is_ytm_auth {
        if let Ok(resolved) = state.resolver.resolve(&video_id).await {
            (
                resolved.url,
                resolved.mime_type,
                resolved.content_length,
                resolved.user_agent,
                HashMap::new(),
                resolved.client_kind == PlayerClientKind::WebRemix,
            )
        } else if let Ok(ResolvedBridgeStream::RemoteUrl {
            url,
            mime_type,
            content_length,
            user_agent,
            extra_headers,
            ..
        }) = state.bridge.resolve_video_audio(&video_id, Some(&ytm_key), false, false).await
        {
            (url, mime_type, content_length, user_agent, extra_headers, false)
        } else {
            return;
        }
    } else if let Ok(ResolvedBridgeStream::RemoteUrl {
        url,
        mime_type,
        content_length,
        user_agent,
        extra_headers,
        ..
    }) = state.bridge.resolve_video_audio(&video_id, Some(&ytm_key), false, false).await
    {
        (url, mime_type, content_length, user_agent, extra_headers, false)
    } else {
        return;
    };

    if let Some(effective_url) = warm_remote_prefetch(
        &state,
        &ytm_key,
        &url,
        mime_type,
        content_length,
        &user_agent,
        &extra_headers,
        is_web,
    )
    .await
    {
        if effective_url != url && is_ytm_auth {
            state.resolver.update_cached_url(&video_id, effective_url).await;
        }
    }
}

pub async fn prefetch_bridge_track(state: AudioProxyState, query: BridgeTrackQuery) {
    if state.offline.has_track(&query.track_id).await {
        return;
    }
    let cache_key = query.cache_key();
    if state.cache.get_cached(&cache_key).await.is_some()
        || state.cache.get_prefetch(&cache_key).await.is_some()
    {
        return;
    }

    if let Ok(ResolvedBridgeStream::RemoteUrl {
        url,
        mime_type,
        content_length,
        user_agent,
        extra_headers,
        ..
    }) = state.bridge.resolve_audio_for_query(&query, false).await
    {
        let _ = warm_remote_prefetch(
            &state,
            &cache_key,
            &url,
            mime_type,
            content_length,
            &user_agent,
            &extra_headers,
            false,
        )
        .await;
    }
}

pub async fn prefetch_upcoming_bridge_tracks(
    state: AudioProxyState,
    queries: Vec<BridgeTrackQuery>,
) {
    if queries.is_empty() {
        return;
    }

    // 1. Bounded parallel precision matching (<= 3 tracks at once)
    let matched_results: Vec<(BridgeTrackQuery, Option<crate::audio::BridgeMatchRecord>)> =
        futures_util::stream::iter(queries.into_iter().take(3))
            .map(|q| {
                let st = state.clone();
                async move {
                    let cache_key = q.cache_key();
                    if st.offline.has_track(&q.track_id).await
                        || st.cache.get_cached(&cache_key).await.is_some()
                    {
                        return (q, None);
                    }
                    let m = st.bridge.match_track(&q).await.ok();
                    (q, m)
                }
            })
            .buffered(3)
            .collect()
            .await;

    // 2. If Level 1 is globally open in cooldown, warm up to 3 YT URLs in ONE yt-dlp batch call
    if state.bridge.is_level1_circuit_open() {
        let yt_ids: Vec<String> = matched_results
            .iter()
            .filter_map(|(_, rec)| {
                rec.as_ref()
                    .filter(|r| r.source == crate::audio::MatchSourceKind::YouTube)
                    .map(|r| r.resolved_id.clone())
            })
            .collect();
        if !yt_ids.is_empty() {
            let _ = state.bridge.resolve_ytdlp_batch_urls(&yt_ids).await;
        }
    }

    // 3. Always warm first 512 KB into PrefetchChunk for index + 1
    if let Some((first_q, Some(_))) = matched_results.first() {
        let first_key = first_q.cache_key();
        if state.cache.get_prefetch(&first_key).await.is_none() {
            prefetch_bridge_track(state.clone(), first_q.clone()).await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn warm_remote_prefetch(
    state: &AudioProxyState,
    cache_key: &str,
    url: &str,
    mime_type: String,
    content_length: Option<u64>,
    user_agent: &str,
    extra_headers: &HashMap<String, String>,
    is_web: bool,
) -> Option<String> {
    let range_end = match content_length {
        Some(total) if total > 0 && (total as usize) <= PREFETCH_BYTES => total - 1,
        _ => (PREFETCH_BYTES - 1) as u64,
    };

    let range_str = format!("bytes=0-{range_end}");
    let (resp, effective_url) = match send_url_with_alr_headers(
        &state.http,
        &state.http1,
        url,
        user_agent,
        extra_headers,
        is_web,
        Some(&range_str),
    )
    .await
    {
        Ok((r, effective_url)) if r.status().is_success() => (r, effective_url),
        _ => return None,
    };

    let bytes = match resp.bytes().await {
        Ok(b) if !b.is_empty() => b,
        _ => return None,
    };

    if let Some(total) = content_length {
        if bytes.len() as u64 >= total {
            let part_p = state.cache.part_path(cache_key);
            if let Ok(mut f) = File::create(&part_p).await {
                if f.write_all(&bytes).await.is_ok() && f.flush().await.is_ok() {
                    let _ = state.cache.commit_part(cache_key, &part_p, &mime_type).await;
                    return Some(effective_url);
                }
            }
        }
    }

    state
        .cache
        .put_prefetch(
            cache_key,
            PrefetchChunk {
                bytes,
                mime_type,
                total_length: content_length,
            },
        )
        .await;

    Some(effective_url)
}

fn quality_badge_from_mime(mime_type: &str, bitrate_kbps: u64) -> String {
    let lower = mime_type.to_ascii_lowercase();
    let codec = if lower.contains("ogg") {
        "OGG"
    } else if lower.contains("mp4") || lower.contains("m4a") || lower.contains("aac") {
        "AAC"
    } else if lower.contains("mpeg") || lower.contains("mp3") {
        "MP3"
    } else {
        "OPUS"
    };
    let kbps = bitrate_kbps.max(96);
    format!("{kbps}K {codec}")
}

fn response_is_invalid_html_or_empty(resp: &reqwest::Response) -> bool {
    let ct = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ct.contains("text/html") || ct.contains("application/json") || ct.contains("text/plain") {
        return true;
    }
    resp.content_length() == Some(0)
}

async fn try_serve_cache_hit(
    state: &AudioProxyState,
    cache_key: &str,
    default_badge: &str,
    range_hdr: Option<&str>,
    is_head: bool,
) -> Option<Response> {
    if let Some((audio_path, meta)) = state.cache.get_cached(cache_key).await {
        let badge = state
            .resolved_quality
            .read()
            .await
            .get(cache_key)
            .cloned()
            .unwrap_or_else(|| quality_badge_from_mime(&meta.mime_type, if default_badge.contains("320") { 320 } else { 160 }));
        state.record_quality(cache_key, &badge).await;
        return Some(
            serve_file_with_range(&audio_path, &meta.mime_type, meta.size, &badge, range_hdr, is_head).await,
        );
    }

    if let Some(pf) = state.cache.get_prefetch(cache_key).await {
        if let Some(total) = pf.total_length {
            if let Some((start, end)) = parse_byte_range(range_hdr, total) {
                if (end as usize) < pf.bytes.len() && start <= end {
                    let slice = pf.bytes.slice((start as usize)..=(end as usize));
                    let len = slice.len();
                    let badge = quality_badge_from_mime(&pf.mime_type, 160);
                    state.record_quality(cache_key, &badge).await;
                    let status = if range_hdr.is_some() {
                        StatusCode::PARTIAL_CONTENT
                    } else {
                        StatusCode::OK
                    };
                    let mut builder = Response::builder()
                        .status(status)
                        .header(header::CONTENT_TYPE, &pf.mime_type)
                        .header(header::ACCEPT_RANGES, "bytes")
                        .header(header::CONTENT_LENGTH, len.to_string())
                        .header(HEADER_QUALITY, &badge)
                        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                        .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS);
                    if range_hdr.is_some() {
                        builder = builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"));
                    }
                    let body = if is_head { Body::empty() } else { Body::from(slice) };
                    return Some(
                        builder
                            .body(body)
                            .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR)),
                    );
                }
            }
        }
    }
    None
}

fn provider_slug(p: ProviderKind) -> &'static str {
    match p {
        ProviderKind::YouTubeMusic => "youtube",
        ProviderKind::Spotify => "spotify",
        ProviderKind::AppleMusic => "apple",
        ProviderKind::SoundCloud => "soundcloud",
    }
}

fn log_stream_timing(
    provider: &str,
    id: &str,
    source: &str,
    match_ms: u64,
    resolve_ms: u64,
    first_byte_ms: u64,
) {
    log_internal(
        "stream",
        &format!(
            "provider={provider} id={id} source={source} match_ms={match_ms} resolve_ms={resolve_ms} first_byte_ms={first_byte_ms}"
        ),
    );
}

fn is_pipeable_range(range_hdr: Option<&str>) -> bool {
    match range_hdr {
        None => true,
        Some(h) => h.trim().starts_with("bytes=0-"),
    }
}

fn track_unavailable_response() -> Response {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(HEADER_ERROR, "track_unavailable")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS)
        .body(Body::empty())
        .unwrap_or_else(|_| empty_error(StatusCode::NOT_FOUND))
}

/// Serves a resolved `BridgeTrackQuery` exclusively via `AnonymousAudioBridge` (completely isolated from user cookies).
async fn serve_via_bridge(
    state: &AudioProxyState,
    query: &BridgeTrackQuery,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let t_total = Instant::now();
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let cache_key = query.cache_key();
    let is_head = method == Method::HEAD;
    if !is_head {
        state.bridge.begin_active_stream();
    }
    let allow_pipe = !is_head && is_pipeable_range(range_hdr.as_deref());

    match state.bridge.resolve_audio_for_query(query, allow_pipe).await {
        Ok(stream) => {
            serve_bridge_stream(
                state,
                provider_slug(query.provider),
                &query.track_id,
                &cache_key,
                stream,
                range_hdr.as_deref(),
                is_head,
                t_total,
            )
            .await
        }
        Err(e) if e == "TRACK_UNAVAILABLE" => {
            log_internal("proxy", &format!("Track unavailable for {cache_key}"));
            track_unavailable_response()
        }
        Err(e) => {
            log_internal("proxy", &format!("AnonymousAudioBridge failed for {}: {e}", cache_key));
            empty_error(StatusCode::BAD_GATEWAY)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn serve_bridge_stream(
    state: &AudioProxyState,
    provider_label: &str,
    track_id: &str,
    cache_key: &str,
    stream: ResolvedBridgeStream,
    range_hdr: Option<&str>,
    is_head: bool,
    t_total: Instant,
) -> Response {
    match stream {
        ResolvedBridgeStream::LocalFile {
            path,
            mime_type,
            quality_badge,
            source_label,
            match_ms,
            resolve_ms,
            ..
        } => {
            let Ok(meta) = tokio::fs::metadata(&path).await else {
                return empty_error(StatusCode::NOT_FOUND);
            };
            state.record_quality(cache_key, &quality_badge).await;
            let resp = serve_file_with_range(&path, &mime_type, meta.len(), &quality_badge, range_hdr, is_head).await;
            log_stream_timing(
                provider_label,
                track_id,
                &source_label,
                match_ms,
                resolve_ms,
                t_total.elapsed().as_millis() as u64,
            );
            resp
        }
        ResolvedBridgeStream::LivePipe {
            rx,
            mime_type,
            quality_badge,
            source_label,
            match_ms,
            resolve_ms,
            ..
        } => {
            state.record_quality(cache_key, &quality_badge).await;
            log_stream_timing(
                provider_label,
                track_id,
                &source_label,
                match_ms,
                resolve_ms,
                t_total.elapsed().as_millis() as u64,
            );
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, mime_type)
                .header(header::ACCEPT_RANGES, "none")
                .header(HEADER_QUALITY, quality_badge)
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS)
                .body(Body::from_stream(tokio_stream_from_mpsc(rx)))
                .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR))
        }
        ResolvedBridgeStream::RemoteUrl {
            url,
            mime_type,
            content_length,
            user_agent,
            extra_headers,
            quality_badge,
            video_id,
            source_label,
            match_ms,
            resolve_ms,
            ..
        } => {
            state.record_quality(cache_key, &quality_badge).await;
            let remote_fut = serve_remote_url_resilient(
                state,
                cache_key,
                &url,
                &mime_type,
                content_length,
                &user_agent,
                &extra_headers,
                false,
                &quality_badge,
                range_hdr,
                is_head,
            );

            let l1_client = match source_label.as_str() {
                "potoken_tv" => Some("TVHTML5"),
                "potoken_webremix" => Some("WEB_REMIX"),
                "bridge_l1" => Some("WEB_REMIX"),
                _ => None,
            };

            let resp = if let Some(client_name) = l1_client {
                match tokio::time::timeout(Duration::from_secs(8), remote_fut).await {
                    Ok(res) => res,
                    Err(_) => {
                        state.bridge.trip_client_breaker(client_name, "upstream_timeout_8s");
                        Err(StatusCode::GATEWAY_TIMEOUT)
                    }
                }
            } else {
                remote_fut.await
            };

            match resp {
                Ok(r) => {
                    log_stream_timing(
                        provider_label,
                        track_id,
                        &source_label,
                        match_ms,
                        resolve_ms,
                        t_total.elapsed().as_millis() as u64,
                    );
                    r
                }
                Err(_) => {
                    // Upstream returned 403/410/0-bytes/HTML or timed out: trip Level 1 client & force Level 2 yt-dlp
                    if let Some(client_name) = l1_client {
                        state.bridge.trip_client_breaker(client_name, "upstream_error");
                    }
                    state.bridge.invalidate_video(&video_id).await;
                    let allow_pipe = !is_head && is_pipeable_range(range_hdr);
                    match state.bridge.resolve_video_audio(&video_id, Some(cache_key), true, allow_pipe).await {
                        Ok(ResolvedBridgeStream::LocalFile { path, mime_type: lm, quality_badge: qb, source_label: sl, match_ms: mm, resolve_ms: rm, .. }) => {
                            if let Ok(m) = tokio::fs::metadata(&path).await {
                                state.record_quality(cache_key, &qb).await;
                                log_stream_timing(provider_label, track_id, &sl, mm, rm, t_total.elapsed().as_millis() as u64);
                                return serve_file_with_range(&path, &lm, m.len(), &qb, range_hdr, is_head).await;
                            }
                            empty_error(StatusCode::BAD_GATEWAY)
                        }
                        Ok(ResolvedBridgeStream::LivePipe { rx, mime_type: lm, quality_badge: qb, source_label: sl, match_ms: mm, resolve_ms: rm, .. }) => {
                            state.record_quality(cache_key, &qb).await;
                            log_stream_timing(provider_label, track_id, &sl, mm, rm, t_total.elapsed().as_millis() as u64);
                            Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_TYPE, lm)
                                .header(header::ACCEPT_RANGES, "none")
                                .header(HEADER_QUALITY, qb)
                                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                                .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS)
                                .body(Body::from_stream(tokio_stream_from_mpsc(rx)))
                                .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR))
                        }
                        Ok(ResolvedBridgeStream::RemoteUrl {
                            url: u2,
                            mime_type: m2,
                            content_length: cl2,
                            user_agent: ua2,
                            extra_headers: eh2,
                            quality_badge: qb2,
                            source_label: sl,
                            match_ms: mm,
                            resolve_ms: rm,
                            ..
                        }) => {
                            state.record_quality(cache_key, &qb2).await;
                            let out = serve_remote_url_resilient(
                                state,
                                cache_key,
                                &u2,
                                &m2,
                                cl2,
                                &ua2,
                                &eh2,
                                false,
                                &qb2,
                                range_hdr,
                                is_head,
                            )
                            .await
                            .unwrap_or_else(|_| empty_error(StatusCode::BAD_GATEWAY));
                            log_stream_timing(provider_label, track_id, &sl, mm, rm, t_total.elapsed().as_millis() as u64);
                            out
                        }
                        Err(e) => {
                            log_internal("proxy", &format!("Bridge Level 2 fallback failed for {cache_key}: {e}"));
                            empty_error(StatusCode::BAD_GATEWAY)
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn serve_remote_url_resilient(
    state: &AudioProxyState,
    cache_key: &str,
    url: &str,
    default_mime: &str,
    known_total: Option<u64>,
    user_agent: &str,
    extra_headers: &HashMap<String, String>,
    is_web: bool,
    quality_badge: &str,
    range_hdr: Option<&str>,
    is_head: bool,
) -> Result<Response, StatusCode> {
    let total_size = match known_total {
        Some(t) if t > 0 => Some(t),
        _ => probe_url_total_size_with_headers(&state.http, &state.http1, url, user_agent, extra_headers, is_web).await,
    };

    let parsed_range = match (range_hdr, total_size) {
        (Some(hdr), Some(total)) => match parse_byte_range(Some(hdr), total) {
            Some(pair) => Some((pair.0, pair.1, total)),
            None => {
                return Ok(Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                    .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                    .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS)
                    .body(Body::empty())
                    .unwrap_or_else(|_| empty_error(StatusCode::RANGE_NOT_SATISFIABLE)));
            }
        },
        _ => None,
    };

    if is_head {
        if let Some(total) = total_size {
            let (status, len, cr_opt) = match parsed_range {
                Some((s, e, t)) => (
                    StatusCode::PARTIAL_CONTENT,
                    e.saturating_sub(s).saturating_add(1),
                    Some(format!("bytes {s}-{e}/{t}")),
                ),
                None => (StatusCode::OK, total, None),
            };
            let mut builder = Response::builder()
                .status(status)
                .header(header::CONTENT_TYPE, default_mime)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, len.to_string())
                .header(HEADER_QUALITY, quality_badge)
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS);
            if let Some(cr) = cr_opt {
                builder = builder.header(header::CONTENT_RANGE, cr);
            }
            return Ok(builder
                .body(Body::empty())
                .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR)));
        }
    }

    let upstream_range = match parsed_range {
        Some((s, e, _)) => Some(format!("bytes={s}-{e}")),
        None if is_head => Some("bytes=0-0".to_string()),
        None => range_hdr.map(String::from),
    };

    let (resp, _) = send_url_with_alr_headers(
        &state.http,
        &state.http1,
        url,
        user_agent,
        extra_headers,
        is_web,
        upstream_range.as_deref(),
    )
    .await
    .map_err(|_| StatusCode::BAD_GATEWAY)?;

    if !resp.status().is_success() || response_is_invalid_html_or_empty(&resp) {
        return Err(StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY));
    }

    Ok(stream_upstream_response_to_client(
        state,
        cache_key,
        resp,
        default_mime,
        total_size,
        parsed_range,
        range_hdr,
        quality_badge,
        is_head,
    ))
}

#[allow(clippy::too_many_arguments)]
fn stream_upstream_response_to_client(
    state: &AudioProxyState,
    cache_key: &str,
    resp: reqwest::Response,
    default_mime: &str,
    total_size: Option<u64>,
    parsed_range: Option<(u64, u64, u64)>,
    range_hdr: Option<&str>,
    quality_badge: &str,
    is_head: bool,
) -> Response {
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .filter(|ct| !ct.to_ascii_lowercase().contains("text/html"))
        .map(|s| s.split(';').next().unwrap_or(s).trim().to_string())
        .unwrap_or_else(|| default_mime.to_string());

    let upstream_cr = resp
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(String::from);

    let upstream_cl = resp
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .map(String::from);

    let effective_total = total_size
        .or_else(|| parse_total_from_content_range(upstream_cr.as_deref()))
        .or_else(|| upstream_cl.as_deref().and_then(|s| s.parse::<u64>().ok()));

    let (status, content_range, content_length) = match (parsed_range, upstream_cr, effective_total) {
        (Some((s, e, t)), _, _) => (
            StatusCode::PARTIAL_CONTENT,
            Some(format!("bytes {s}-{e}/{t}")),
            Some(e.saturating_sub(s).saturating_add(1).to_string()),
        ),
        (None, Some(cr), Some(t)) if resp.status() == StatusCode::PARTIAL_CONTENT => {
            let cl = upstream_cl.unwrap_or_else(|| t.to_string());
            (StatusCode::PARTIAL_CONTENT, Some(cr), Some(cl))
        }
        (None, _, Some(t)) => (StatusCode::OK, None, upstream_cl.or_else(|| Some(t.to_string()))),
        _ => {
            let st = if resp.status() == StatusCode::PARTIAL_CONTENT && upstream_cr_exists(resp.headers()) {
                StatusCode::PARTIAL_CONTENT
            } else {
                StatusCode::OK
            };
            (st, None, upstream_cl)
        }
    };

    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, &content_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(HEADER_QUALITY, quality_badge)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS);

    if let Some(ref cr) = content_range {
        builder = builder.header(header::CONTENT_RANGE, cr);
    }
    if let Some(ref cl) = content_length {
        builder = builder.header(header::CONTENT_LENGTH, cl);
    }

    if is_head {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR));
    }

    let should_cache = is_full_from_start(range_hdr, effective_total, content_range.as_deref());
    let expected_total = effective_total;

    let mut byte_stream = resp.bytes_stream();
    let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(32);
    let cache_clone = state.cache.clone();
    let key_clone = cache_key.to_string();
    let mime_clone = content_type;

    tokio::spawn(async move {
        let mut part_file = if should_cache {
            let p = cache_clone.part_path(&key_clone);
            File::create(&p).await.ok().map(|f| (p, f))
        } else {
            None
        };
        let mut written: u64 = 0;

        while let Some(chunk_res) = byte_stream.next().await {
            match chunk_res {
                Ok(chunk) => {
                    if let Some((_, ref mut f)) = part_file {
                        if f.write_all(&chunk).await.is_ok() {
                            written = written.saturating_add(chunk.len() as u64);
                        } else {
                            part_file = None;
                        }
                    }
                    if tx.send(Ok(chunk)).await.is_err() {
                        part_file = None;
                        break;
                    }
                }
                Err(_) => {
                    part_file = None;
                    break;
                }
            }
        }

        if let Some((part_p, mut f)) = part_file {
            let complete = match expected_total {
                Some(total) => written >= total && total > 0,
                None => written > 0,
            };
            if complete && f.flush().await.is_ok() {
                drop(f);
                let _ = cache_clone.commit_part(&key_clone, &part_p, &mime_clone).await;
            } else {
                drop(f);
                let _ = tokio::fs::remove_file(&part_p).await;
            }
        }
    });

    builder
        .body(Body::from_stream(tokio_stream_from_mpsc(rx)))
        .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR))
}

async fn handle_spotify_stream(
    State(state): State<AudioProxyState>,
    Path(track_id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let t_total = Instant::now();
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let cache_key = AnonymousAudioBridge::cache_key(ProviderKind::Spotify, &track_id);

    // Priority #1: Offline storage
    if let Some((offline_path, mime_type, size)) = state.offline.get_audio_for_stream(&track_id).await {
        let badge = quality_badge_from_mime(&mime_type, 160);
        state.record_quality(&cache_key, &badge).await;
        let resp = serve_file_with_range(&offline_path, &mime_type, size, &badge, range_hdr.as_deref(), method == Method::HEAD).await;
        log_stream_timing("spotify", &track_id, "offline", 0, 0, t_total.elapsed().as_millis() as u64);
        return resp;
    }

    // Priority #2: Disk AudioCache / RAM Prefetch keyed by spotify_{id}
    if let Some(hit) = try_serve_cache_hit(&state, &cache_key, "160K OPUS", range_hdr.as_deref(), method == Method::HEAD).await {
        log_stream_timing("spotify", &track_id, "cache", 0, 0, t_total.elapsed().as_millis() as u64);
        return hit;
    }

    // Priority #3: Unified Isolated AnonymousAudioBridge (Free & Premium Spotify share fast streaming)
    let meta = match state.spotify.get_track_info(&track_id).await {
        Ok(m) => m,
        Err(e) => {
            log_internal("proxy", &format!("Spotify track lookup failed for {track_id}: {e}"));
            return empty_error(StatusCode::BAD_GATEWAY);
        }
    };

    let query = BridgeTrackQuery::from_track(&meta);
    serve_via_bridge(&state, &query, method, headers).await
}

async fn handle_apple_stream(
    State(state): State<AudioProxyState>,
    Path(track_id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let t_total = Instant::now();
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let cache_key = AnonymousAudioBridge::cache_key(ProviderKind::AppleMusic, &track_id);

    // Priority #1: Offline storage
    if let Some((offline_path, mime_type, size)) =
        state.offline.get_audio_for_stream(&track_id).await
    {
        let badge = quality_badge_from_mime(&mime_type, 160);
        state.record_quality(&cache_key, &badge).await;
        let resp = serve_file_with_range(&offline_path, &mime_type, size, &badge, range_hdr.as_deref(), method == Method::HEAD).await;
        log_stream_timing("apple", &track_id, "offline", 0, 0, t_total.elapsed().as_millis() as u64);
        return resp;
    }

    // Priority #2: Disk AudioCache keyed by apple_{id}
    if let Some(hit) = try_serve_cache_hit(&state, &cache_key, "160K OPUS", range_hdr.as_deref(), method == Method::HEAD).await {
        log_stream_timing("apple", &track_id, "cache", 0, 0, t_total.elapsed().as_millis() as u64);
        return hit;
    }

    // Priority #4: Isolated AnonymousAudioBridge (MusicKit DRM handles Premium in UI)
    let meta = match state.apple.get_track_info(&track_id).await {
        Ok(m) => m,
        Err(e) => {
            log_internal("proxy", &format!("Apple track lookup failed for {track_id}: {e}"));
            return empty_error(StatusCode::BAD_GATEWAY);
        }
    };

    let query = BridgeTrackQuery::from_track(&meta);
    serve_via_bridge(&state, &query, method, headers).await
}

async fn handle_soundcloud_stream(
    State(state): State<AudioProxyState>,
    Path(track_id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let t_total = Instant::now();
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let cache_key = AnonymousAudioBridge::cache_key(ProviderKind::SoundCloud, &track_id);

    // Priority #1: Offline storage
    if let Some((offline_path, mime_type, size)) =
        state.offline.get_audio_for_stream(&track_id).await
    {
        let badge = quality_badge_from_mime(&mime_type, 128);
        state.record_quality(&cache_key, &badge).await;
        let resp = serve_file_with_range(&offline_path, &mime_type, size, &badge, range_hdr.as_deref(), method == Method::HEAD).await;
        log_stream_timing("soundcloud", &track_id, "offline", 0, 0, t_total.elapsed().as_millis() as u64);
        return resp;
    }

    // Priority #2: Disk AudioCache keyed by soundcloud_{id}
    if let Some(hit) = try_serve_cache_hit(&state, &cache_key, "128K MP3", range_hdr.as_deref(), method == Method::HEAD).await {
        log_stream_timing("soundcloud", &track_id, "cache", 0, 0, t_total.elapsed().as_millis() as u64);
        return hit;
    }

    // Priority #3: Native SoundCloud progressive or concurrent HLS stream
    match state.soundcloud.resolve_stream_info(&track_id).await {
        Ok(SoundCloudStreamInfo::DirectProgressive {
            url,
            quality_badge,
            content_type,
        }) => {
            let empty_hdrs = HashMap::new();
            if let Ok(resp) = serve_remote_url_resilient(
                &state,
                &cache_key,
                &url,
                &content_type,
                None,
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36",
                &empty_hdrs,
                false,
                &quality_badge,
                range_hdr.as_deref(),
                method == Method::HEAD,
            )
            .await
            {
                state.record_quality(&cache_key, &quality_badge).await;
                log_stream_timing("soundcloud", &track_id, "native", 0, t_total.elapsed().as_millis() as u64, t_total.elapsed().as_millis() as u64);
                return resp;
            }
            log_internal("proxy", &format!("SoundCloud progressive upstream invalid for {track_id}; falling back to bridge"));
        }
        Ok(SoundCloudStreamInfo::Hls {
            m3u8_url,
            quality_badge,
            content_type,
        }) => match fetch_hls_bytes(&state.http, &m3u8_url).await {
            Ok(raw) if !raw.is_empty() => {
                let part_p = state.cache.part_path(&cache_key);
                if let Ok(mut f) = File::create(&part_p).await {
                    if f.write_all(&raw).await.is_ok() && f.flush().await.is_ok() {
                        let _ = state.cache.commit_part(&cache_key, &part_p, &content_type).await;
                    }
                }
                state.record_quality(&cache_key, &quality_badge).await;
                log_stream_timing(
                    "soundcloud",
                    &track_id,
                    "native_hls",
                    0,
                    t_total.elapsed().as_millis() as u64,
                    t_total.elapsed().as_millis() as u64,
                );
                let bytes = Bytes::from(raw);
                return serve_bytes_with_range(
                    &bytes,
                    &content_type,
                    &quality_badge,
                    range_hdr.as_deref(),
                    method == Method::HEAD,
                );
            }
            Ok(_) | Err(_) => {
                log_internal("proxy", &format!("SoundCloud HLS assembly failed for {track_id}; falling back to bridge"));
            }
        },
        Ok(SoundCloudStreamInfo::SnipFallback { .. }) => {
            log_internal("proxy", &format!("SoundCloud SNIP detected for {track_id}; routing to bridge"));
        }
        Err(e) => {
            log_internal("proxy", &format!("SoundCloud native resolution failed for {track_id}: {e}"));
        }
    }

    // Priority #4: Isolated AnonymousAudioBridge
    let meta = match state.soundcloud.get_track_info(&track_id).await {
        Ok(m) => m,
        Err(e) => {
            log_internal("proxy", &format!("SoundCloud track lookup failed for {track_id}: {e}"));
            return empty_error(StatusCode::BAD_GATEWAY);
        }
    };

    let query = BridgeTrackQuery::from_track(&meta);
    serve_via_bridge(&state, &query, method, headers).await
}

async fn fetch_hls_bytes(http: &Client, m3u8_url: &str) -> Result<Vec<u8>, String> {
    let base = Url::parse(m3u8_url).map_err(|e| format!("Invalid HLS URL: {e}"))?;
    let playlist_text = http
        .get(m3u8_url)
        .send()
        .await
        .map_err(|e| format!("HLS playlist fetch error: {e}"))?
        .text()
        .await
        .map_err(|e| format!("HLS playlist read error: {e}"))?;

    let mut seg_urls: Vec<String> = Vec::new();
    for line in playlist_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("#EXT-X-MAP:") {
            if let Some(start) = rest.find("URI=\"") {
                let after = &rest[start + 5..];
                if let Some(end) = after.find('"') {
                    let uri = &after[..end];
                    if let Ok(u) = base.join(uri) {
                        seg_urls.push(u.to_string());
                    }
                }
            }
            continue;
        }
        if trimmed.starts_with('#') {
            continue;
        }
        if let Ok(u) = base.join(trimmed) {
            seg_urls.push(u.to_string());
        }
    }

    if seg_urls.is_empty() {
        return Err("HLS playlist had no media segments".to_string());
    }

    let chunks: Vec<Result<Bytes, String>> = futures_util::stream::iter(seg_urls.into_iter())
        .map(|seg_url| {
            let client = http.clone();
            async move {
                let resp = client
                    .get(&seg_url)
                    .send()
                    .await
                    .map_err(|e| format!("HLS segment fetch error: {e}"))?;
                if !resp.status().is_success() {
                    return Err(format!("HLS segment HTTP {}", resp.status()));
                }
                resp.bytes()
                    .await
                    .map_err(|e| format!("HLS segment read error: {e}"))
            }
        })
        .buffered(5)
        .collect()
        .await;

    let mut out = Vec::with_capacity(chunks.len() * 64 * 1024);
    for chunk_res in chunks {
        let b = chunk_res?;
        out.extend_from_slice(&b);
    }
    if out.is_empty() {
        return Err("HLS stream produced 0 bytes".to_string());
    }
    Ok(out)
}

async fn handle_stream(
    State(state): State<AudioProxyState>,
    Path(video_id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    serve_ytm_stream(&state, video_id, method, headers).await
}

async fn serve_ytm_stream(
    state: &AudioProxyState,
    video_id: String,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let t_total = Instant::now();
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let ytm_key = AnonymousAudioBridge::cache_key(ProviderKind::YouTubeMusic, &video_id);
    let is_head = method == Method::HEAD;

    // Priority #1: Offline storage (0 ms network, works without internet)
    if let Some((offline_path, mime_type, size)) = state.offline.get_audio_for_stream(&video_id).await {
        let badge = quality_badge_from_mime(&mime_type, 256);
        state.record_quality(&ytm_key, &badge).await;
        log_stream_timing("youtube", &video_id, "offline", 0, 0, t_total.elapsed().as_millis() as u64);
        return serve_file_with_range(&offline_path, &mime_type, size, &badge, range_hdr.as_deref(), is_head).await;
    }

    // Priority #2: Disk AudioCache / RAM Prefetch (check both `ytm_{id}` and legacy `{id}`)
    if let Some(hit) = try_serve_cache_hit(state, &ytm_key, "160K OPUS", range_hdr.as_deref(), is_head).await {
        log_stream_timing("youtube", &video_id, "cache", 0, 0, t_total.elapsed().as_millis() as u64);
        return hit;
    }
    if let Some(hit) = try_serve_cache_hit(state, &video_id, "160K OPUS", range_hdr.as_deref(), is_head).await {
        log_stream_timing("youtube", &video_id, "cache", 0, 0, t_total.elapsed().as_millis() as u64);
        return hit;
    }

    // Priority #3: Authenticated YouTube Music StreamResolver (ONLY when user is logged into Google/YTM)
    if state.innertube.auth().read().await.is_authenticated() {
        match state.resolver.resolve(&video_id).await {
            Ok(mut resolved) => {
                let mut total_size = resolved.content_length;
                if total_size.is_none() {
                    total_size = probe_upstream_total_size(state, &video_id, &mut resolved).await;
                    if total_size.is_none() {
                        if let Ok(fresh) = state
                            .resolver
                            .resolve_excluding(&video_id, &[resolved.client_kind])
                            .await
                        {
                            resolved = fresh;
                            total_size = resolved.content_length;
                            if total_size.is_none() {
                                total_size = probe_upstream_total_size(state, &video_id, &mut resolved).await;
                            }
                        }
                    }
                }

                let parsed_range = match (range_hdr.as_deref(), total_size) {
                    (Some(hdr), Some(total)) => match parse_byte_range(Some(hdr), total) {
                        Some(pair) => Some((pair.0, pair.1, total)),
                        None => {
                            return Response::builder()
                                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                                .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                                .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS)
                                .body(Body::empty())
                                .unwrap_or_else(|_| empty_error(StatusCode::RANGE_NOT_SATISFIABLE));
                        }
                    },
                    _ => None,
                };

                let badge = resolved.quality_badge.to_ascii_uppercase();
                state.record_quality(&ytm_key, &badge).await;

                if is_head {
                    if let Some(total) = total_size {
                        let (status, len, cr_opt) = match parsed_range {
                            Some((s, e, t)) => (
                                StatusCode::PARTIAL_CONTENT,
                                e.saturating_sub(s).saturating_add(1),
                                Some(format!("bytes {s}-{e}/{t}")),
                            ),
                            None => (StatusCode::OK, total, None),
                        };
                        let mut builder = Response::builder()
                            .status(status)
                            .header(header::CONTENT_TYPE, &resolved.mime_type)
                            .header(header::ACCEPT_RANGES, "bytes")
                            .header(header::CONTENT_LENGTH, len.to_string())
                            .header(HEADER_QUALITY, &badge)
                            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                            .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS);
                        if let Some(cr) = cr_opt {
                            builder = builder.header(header::CONTENT_RANGE, cr);
                        }
                        return builder
                            .body(Body::empty())
                            .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR));
                    }
                }

                let upstream_range_hdr = match parsed_range {
                    Some((s, e, _)) => Some(format!("bytes={s}-{e}")),
                    None if is_head => Some("bytes=0-0".to_string()),
                    None => range_hdr.clone(),
                };

                match fetch_upstream_resilient(
                    state,
                    &video_id,
                    &mut resolved,
                    upstream_range_hdr.as_deref(),
                )
                .await
                {
                    Ok(resp) if resp.status().is_success() && !response_is_invalid_html_or_empty(&resp) => {
                        let resolved_mime = resolved.mime_type.clone();
                        if !is_head {
                            let elapsed_ms = t_total.elapsed().as_millis() as u64;
                            log_stream_timing("youtube", &video_id, "ytm_auth", 0, elapsed_ms, elapsed_ms);
                        }
                        return stream_upstream_response_to_client(
                            state,
                            &ytm_key,
                            resp,
                            &resolved_mime,
                            total_size,
                            parsed_range,
                            range_hdr.as_deref(),
                            &badge,
                            is_head,
                        );
                    }
                    Ok(resp) => {
                        log_internal(
                            "proxy",
                            &format!("YTM authenticated stream invalid ({}) for {video_id}; cascading to AnonymousAudioBridge", resp.status()),
                        );
                    }
                    Err((_, msg)) => {
                        log_internal(
                            "proxy",
                            &format!("YTM authenticated upstream failed ({msg}) for {video_id}; cascading to AnonymousAudioBridge"),
                        );
                    }
                }
            }
            Err(e) => {
                log_internal(
                    "proxy",
                    &format!("YTM authenticated resolve failed ({e}) for {video_id}; cascading to AnonymousAudioBridge"),
                );
            }
        }
    }

    // Priority #4: AnonymousAudioBridge resilient fallback (guest / Free / 403 / LOGIN_REQUIRED / PlayerCipher fail)
    if !is_head {
        state.bridge.begin_active_stream();
    }
    let allow_pipe = !is_head && is_pipeable_range(range_hdr.as_deref());
    match state
        .bridge
        .resolve_video_audio(&video_id, Some(&ytm_key), false, allow_pipe)
        .await
    {
        Ok(stream) => {
            serve_bridge_stream(
                state,
                "youtube",
                &video_id,
                &ytm_key,
                stream,
                range_hdr.as_deref(),
                is_head,
                t_total,
            )
            .await
        }
        Err(e) => {
            log_internal("proxy", &format!("YTM AnonymousAudioBridge fallback failed for {video_id}: {e}"));
            empty_error(StatusCode::BAD_GATEWAY)
        }
    }
}

fn tokio_stream_from_mpsc(
    rx: mpsc::Receiver<Result<Bytes, Infallible>>,
) -> impl futures_util::Stream<Item = Result<Bytes, Infallible>> + Send + 'static {
    futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    })
}

fn upstream_cr_exists(headers: &reqwest::header::HeaderMap) -> bool {
    headers.contains_key(reqwest::header::CONTENT_RANGE)
}

async fn probe_url_total_size_with_headers(
    http: &Client,
    http1: &Client,
    url: &str,
    user_agent: &str,
    extra_headers: &HashMap<String, String>,
    is_web: bool,
) -> Option<u64> {
    if let Ok((resp, _)) =
        send_url_with_alr_headers(http, http1, url, user_agent, extra_headers, is_web, Some("bytes=0-0")).await
    {
        if let Some(cr) = resp
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
        {
            if let Some(total) = parse_total_from_content_range(Some(cr)) {
                return Some(total);
            }
        }
        if let Some(cl) = resp
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
        {
            if resp.status() == StatusCode::OK {
                return Some(cl);
            }
        }
    }
    None
}

async fn probe_upstream_total_size(
    state: &AudioProxyState,
    video_id: &str,
    resolved: &mut ResolvedStream,
) -> Option<u64> {
    // Fast probe with GET Range: bytes=0-0 (never HEAD, which stalls on googlevideo)
    if let Ok((resp, effective_url)) = send_stream_candidates_with_alr(
        &state.http,
        &state.http1,
        resolved,
        Some("bytes=0-0"),
    )
    .await
    {
        if effective_url != resolved.url {
            resolved.url = effective_url.clone();
            state
                .resolver
                .update_cached_url(video_id, effective_url)
                .await;
        }
        if let Some(cr) = resp
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
        {
            if let Some(total) = parse_total_from_content_range(Some(cr)) {
                return Some(total);
            }
        }
        if let Some(cl) = resp
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
        {
            if resp.status() == StatusCode::OK {
                return Some(cl);
            }
        }
    }
    None
}

async fn fetch_upstream_resilient(
    state: &AudioProxyState,
    video_id: &str,
    resolved: &mut ResolvedStream,
    range_hdr: Option<&str>,
) -> Result<reqwest::Response, (StatusCode, String)> {
    let mut tried_clients: Vec<PlayerClientKind> = Vec::new();
    let mut last_status = StatusCode::BAD_GATEWAY;
    let mut last_err = String::from("Unknown upstream error");

    for attempt in 0..3 {
        if attempt > 0 {
            match state
                .resolver
                .resolve_excluding(video_id, &tried_clients)
                .await
            {
                Ok(fresh) => *resolved = fresh,
                Err(e) => {
                    last_err = format!("{last_err} | fallback resolve failed: {e}");
                    break;
                }
            }
        }
        tried_clients.push(resolved.client_kind);

        match send_stream_candidates_with_alr(&state.http, &state.http1, resolved, range_hdr).await
        {
            Ok((resp, effective_url)) => {
                if effective_url != resolved.url {
                    resolved.url = effective_url.clone();
                    state
                        .resolver
                        .update_cached_url(video_id, effective_url)
                        .await;
                }
                let st = resp.status();
                if st.is_success() {
                    return Ok(resp);
                }
                last_status = StatusCode::from_u16(st.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
                last_err = format!("{:?} returned HTTP {st}", resolved.client_kind);
                if st != StatusCode::FORBIDDEN
                    && st != StatusCode::GONE
                    && !st.is_server_error()
                {
                    return Err((last_status, last_err));
                }
            }
            Err(e) => {
                last_status = StatusCode::BAD_GATEWAY;
                last_err = format!("{:?}: {e}", resolved.client_kind);
            }
        }
    }

    Err((last_status, last_err))
}

pub(crate) async fn send_stream_candidates_with_alr(
    http: &Client,
    http1: &Client,
    stream: &ResolvedStream,
    range_hdr: Option<&str>,
) -> Result<(reqwest::Response, String), String> {
    let is_web = stream.client_kind == PlayerClientKind::WebRemix;
    let empty = HashMap::new();
    send_url_with_alr_headers(http, http1, &stream.url, &stream.user_agent, &empty, is_web, range_hdr).await
}

pub(crate) async fn send_url_with_alr_headers(
    http: &Client,
    http1: &Client,
    url: &str,
    user_agent: &str,
    extra_headers: &HashMap<String, String>,
    is_web: bool,
    range_hdr: Option<&str>,
) -> Result<(reqwest::Response, String), String> {
    let candidates = build_cdn_candidate_urls(url);
    let mut last_err = String::from("No CDN candidate URLs");

    for candidate_url in candidates {
        for (label, client) in [("h2", http), ("http1", http1)] {
            match send_with_alr_single(client, &candidate_url, user_agent, extra_headers, is_web, range_hdr).await
            {
                Ok((resp, effective_url)) => {
                    let st = resp.status();
                    if st.is_success() {
                        return Ok((resp, effective_url));
                    }
                    last_err = format!("{label} HTTP {st} for {candidate_url}");
                    if !st.is_server_error() && st != StatusCode::FORBIDDEN && st != StatusCode::GONE {
                        return Ok((resp, effective_url));
                    }
                }
                Err(e) => {
                    last_err = format!("{label} error for {candidate_url}: {e}");
                }
            }
        }
    }

    Err(last_err)
}

async fn send_with_alr_single(
    client: &Client,
    initial_url: &str,
    user_agent: &str,
    extra_headers: &HashMap<String, String>,
    include_web_origin: bool,
    range_hdr: Option<&str>,
) -> Result<(reqwest::Response, String), String> {
    let mut current_url = initial_url.to_string();

    for _hop in 0..4 {
        let mut req = client.get(&current_url);
        for (k, v) in extra_headers {
            req = req.header(k.as_str(), v.as_str());
        }
        if !extra_headers.keys().any(|k| k.eq_ignore_ascii_case("user-agent")) {
            req = req.header(header::USER_AGENT, user_agent);
        }
        if include_web_origin {
            req = req
                .header(header::ORIGIN, "https://music.youtube.com")
                .header(header::REFERER, "https://music.youtube.com/");
        }
        if let Some(r) = range_hdr {
            req = req.header(header::RANGE, r);
        }

        let resp = req.send().await.map_err(|e| format_error_chain(&e))?;
        let is_alr_text = resp.status().is_success()
            && resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/plain"))
            && resp.content_length().unwrap_or(0) <= 8192;

        if !is_alr_text {
            return Ok((resp, current_url));
        }

        let body = resp
            .text()
            .await
            .map_err(|e| format!("Failed reading ALR redirect body: {}", format_error_chain(&e)))?;
        let next = body.trim();
        if next.starts_with("https://") && next != current_url {
            current_url = next.to_string();
        } else {
            return Err("Invalid ALR redirect URL returned by upstream".to_string());
        }
    }

    Err("Too many ALR redirects from upstream".to_string())
}

pub(crate) fn build_cdn_candidate_urls(primary_url: &str) -> Vec<String> {
    let mut out = vec![primary_url.to_string()];
    let Ok(parsed) = Url::parse(primary_url) else {
        return out;
    };
    let Some(host) = parsed.host_str() else {
        return out;
    };

    if let Some((prefix, _rest)) = host.split_once("---sn-") {
        if let Some(mn_val) = parsed
            .query_pairs()
            .find(|(k, _)| k == "mn")
            .map(|(_, v)| v.into_owned())
        {
            for node in mn_val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let candidate_host = format!("{prefix}---{node}.googlevideo.com");
                if candidate_host != host {
                    let mut cloned = parsed.clone();
                    if cloned.set_host(Some(&candidate_host)).is_ok() {
                        let s = cloned.to_string();
                        if !out.contains(&s) {
                            out.push(s);
                        }
                    }
                }
            }
        }
    }

    out
}

pub(crate) fn format_error_chain(err: &dyn StdError) -> String {
    let mut parts = vec![err.to_string()];
    let mut current = err.source();
    let mut depth = 0usize;
    while let Some(src) = current {
        if depth >= 5 {
            break;
        }
        let s = src.to_string();
        if parts.last() != Some(&s) {
            parts.push(s);
        }
        current = src.source();
        depth += 1;
    }
    parts.join(" -> ")
}

async fn serve_file_with_range(
    path: &std::path::Path,
    mime_type: &str,
    total_size: u64,
    quality_badge: &str,
    range_hdr: Option<&str>,
    is_head: bool,
) -> Response {
    let (start, end, is_partial) = match range_hdr {
        Some(hdr) => match parse_byte_range(Some(hdr), total_size) {
            Some((s, e)) => (s, e, true),
            None => {
                return Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{total_size}"))
                    .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                    .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS)
                    .body(Body::empty())
                    .unwrap_or_else(|_| empty_error(StatusCode::RANGE_NOT_SATISFIABLE));
            }
        },
        None => (0, total_size.saturating_sub(1), false),
    };

    let length = end.saturating_sub(start).saturating_add(1);
    let status = if is_partial {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };

    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, length.to_string())
        .header(HEADER_QUALITY, quality_badge)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS);

    if is_partial {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total_size}"),
        );
    }

    if is_head {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR));
    }

    let mut file = match File::open(path).await {
        Ok(f) => f,
        Err(_) => return empty_error(StatusCode::NOT_FOUND),
    };
    if file.seek(SeekFrom::Start(start)).await.is_err() {
        return empty_error(StatusCode::INTERNAL_SERVER_ERROR);
    }

    let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(16);
    tokio::spawn(async move {
        let mut remaining = length;
        let mut buf = vec![0u8; 64 * 1024];
        while remaining > 0 {
            let to_read = (remaining as usize).min(buf.len());
            match file.read(&mut buf[..to_read]).await {
                Ok(0) => break,
                Ok(n) => {
                    remaining -= n as u64;
                    if tx.send(Ok(Bytes::copy_from_slice(&buf[..n]))).await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    builder
        .body(Body::from_stream(tokio_stream_from_mpsc(rx)))
        .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR))
}

fn serve_bytes_with_range(
    bytes: &Bytes,
    mime_type: &str,
    quality_badge: &str,
    range_hdr: Option<&str>,
    is_head: bool,
) -> Response {
    let total_size = bytes.len() as u64;
    let (start, end, is_partial) = match range_hdr {
        Some(hdr) => match parse_byte_range(Some(hdr), total_size) {
            Some((s, e)) => (s, e, true),
            None => {
                return Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{total_size}"))
                    .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                    .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS)
                    .body(Body::empty())
                    .unwrap_or_else(|_| empty_error(StatusCode::RANGE_NOT_SATISFIABLE));
            }
        },
        None => (0, total_size.saturating_sub(1), false),
    };

    let length = end.saturating_sub(start).saturating_add(1);
    let status = if is_partial {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };

    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, length.to_string())
        .header(HEADER_QUALITY, quality_badge)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS);

    if is_partial {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total_size}"),
        );
    }

    if is_head {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR));
    }

    let slice = bytes.slice((start as usize)..=(end as usize));
    builder
        .body(Body::from(slice))
        .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR))
}

fn parse_byte_range(range_hdr: Option<&str>, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let hdr = range_hdr?.trim();
    let spec = hdr.strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (s_str, e_str) = first.split_once('-')?;
    if s_str.is_empty() {
        let suffix: u64 = e_str.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        Some((start, total - 1))
    } else {
        let start: u64 = s_str.parse().ok()?;
        if start >= total {
            return None;
        }
        let end = if e_str.is_empty() {
            total - 1
        } else {
            e_str.parse::<u64>().ok()?.min(total - 1)
        };
        if start > end {
            None
        } else {
            Some((start, end))
        }
    }
}

fn is_full_from_start(
    range_hdr: Option<&str>,
    expected_len: Option<u64>,
    content_range: Option<&str>,
) -> bool {
    match range_hdr {
        None => true,
        Some(h) => {
            let h = h.trim();
            if h == "bytes=0-" {
                return true;
            }
            if let Some(rest) = h.strip_prefix("bytes=0-") {
                if let (Ok(end), Some(total)) = (rest.parse::<u64>(), expected_len) {
                    return end + 1 >= total;
                }
                if let (Ok(end), Some(total)) = (rest.parse::<u64>(), parse_total_from_content_range(content_range)) {
                    return end + 1 >= total;
                }
            }
            false
        }
    }
}

fn parse_total_from_content_range(cr: Option<&str>) -> Option<u64> {
    let s = cr?;
    let (_, total_str) = s.split_once('/')?;
    total_str.trim().parse::<u64>().ok()
}

async fn handle_offline_cover(
    State(state): State<AudioProxyState>,
    Path(video_id): Path<String>,
) -> Response {
    let path = state.offline.cover_file_path(&video_id);
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return empty_error(StatusCode::NOT_FOUND);
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/jpeg")
        .header(header::CACHE_CONTROL, "public, max-age=31536000")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(Body::from(bytes))
        .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR))
}

async fn handle_options() -> Response {
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, HEAD, OPTIONS")
        .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "Range, Content-Type")
        .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS)
        .body(Body::empty())
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn empty_error(status: StatusCode) -> Response {
    Response::builder()
        .status(status)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSE_HEADERS)
        .body(Body::empty())
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::cache::AudioCache;
    use crate::audio::resolver::StreamResolver;
    use crate::auth::AuthSession;
    use crate::innertube::InnerTubeClient;
    use crate::models::AppConfig;
    use crate::offline::OfflineTrack;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    #[tokio::test]
    async fn proxy_serves_offline_audio_with_range_and_cover() {
        let tmp = std::env::temp_dir().join(format!(
            "sonora_proxy_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let offline = OfflineStore::from_root(tmp.clone()).unwrap();
        let payload = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        std::fs::write(offline.audio_file_path("vid1.m4a"), payload).unwrap();
        std::fs::write(offline.cover_file_path("vid1"), b"JPG123").unwrap();
        offline
            .upsert_track(
                OfflineTrack {
                    id: "vid1".to_string(),
                    title: "T".to_string(),
                    artist: "A".to_string(),
                    album: "Al".to_string(),
                    duration_sec: Some(30),
                    audio_filename: "vid1.m4a".to_string(),
                    mime_type: "audio/mp4".to_string(),
                    file_size_bytes: payload.len() as u64,
                    bitrate_kbps: 256,
                    quality_badge: "256k AAC".to_string(),
                    has_cover: true,
                    has_lyrics: false,
                    downloaded_at: 1,
                    playlist_ids: Vec::new(),
                    saved_individually: true,
                },
                None,
                true,
            )
            .await
            .unwrap();

        let cfg = Arc::new(RwLock::new(AppConfig::default()));
        let auth = Arc::new(RwLock::new(AuthSession::default()));
        let innertube = InnerTubeClient::new(auth);
        let resolver = StreamResolver::new(innertube.clone(), Arc::clone(&cfg));
        let cache = AudioCache::new(cfg);
        let spotify = SpotifyProvider::new(Arc::new(RwLock::new(
            crate::providers::spotify::SpotifySessionData::default(),
        )));
        let apple = AppleMusicProvider::new(Arc::new(RwLock::new(
            crate::providers::apple::AppleSessionData::default(),
        )));
        let soundcloud = SoundCloudProvider::new();
        let bridge = AnonymousAudioBridge::new(cache.clone());

        let proxy = start_audio_proxy(
            resolver,
            cache,
            offline,
            spotify,
            apple,
            soundcloud,
            innertube,
            bridge,
        )
        .await
        .unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let resp = client
            .get(format!("http://127.0.0.1:{}/stream/vid1", proxy.port))
            .header(header::RANGE, "bytes=10-19")
            .send()
            .await
            .unwrap();

        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            resp.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("*")
        );
        assert_eq!(
            resp.headers()
                .get(HEADER_QUALITY)
                .and_then(|v| v.to_str().ok()),
            Some("256K AAC")
        );
        assert_eq!(
            resp.headers()
                .get(header::ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok()),
            Some("bytes")
        );
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some("10")
        );
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes 10-19/36")
        );
        assert_eq!(resp.bytes().await.unwrap().as_ref(), b"ABCDEFGHIJ");

        let open_range = client
            .get(format!("http://127.0.0.1:{}/stream/vid1", proxy.port))
            .header(header::RANGE, "bytes=0-")
            .send()
            .await
            .unwrap();
        assert_eq!(open_range.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            open_range
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes 0-35/36")
        );
        assert_eq!(
            open_range
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some("36")
        );

        let head_resp = client
            .head(format!("http://127.0.0.1:{}/stream/vid1", proxy.port))
            .send()
            .await
            .unwrap();
        assert_eq!(head_resp.status(), StatusCode::OK);
        assert_eq!(
            head_resp
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some("36")
        );

        let cover_resp = client
            .get(format!("http://127.0.0.1:{}/offline-cover/vid1", proxy.port))
            .send()
            .await
            .unwrap();
        assert_eq!(cover_resp.status(), StatusCode::OK);
        assert_eq!(cover_resp.bytes().await.unwrap().as_ref(), b"JPG123");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn builds_mn_cdn_fallback_hosts() {
        let primary = "https://rr1---sn-xu525-j0xz.googlevideo.com/videoplayback?mn=sn-xu525-j0xz%2Csn-2ocvb5-5i&alr=yes";
        let urls = build_cdn_candidate_urls(primary);
        assert_eq!(urls.len(), 2);
        assert_eq!(urls[0], primary);
        assert!(urls[1].starts_with("https://rr1---sn-2ocvb5-5i.googlevideo.com/videoplayback?"));
    }

    #[test]
    fn parses_http_byte_ranges_accurately() {
        assert_eq!(parse_byte_range(Some("bytes=0-"), 100), Some((0, 99)));
        assert_eq!(parse_byte_range(Some("bytes=10-19"), 100), Some((10, 19)));
        assert_eq!(parse_byte_range(Some("bytes=80-999"), 100), Some((80, 99)));
        assert_eq!(parse_byte_range(Some("bytes=-20"), 100), Some((80, 99)));
        assert_eq!(parse_byte_range(Some("bytes=100-120"), 100), None);
        assert_eq!(parse_byte_range(Some("bytes=50-10"), 100), None);
        assert_eq!(parse_byte_range(Some("bytes=0-"), 0), None);
    }
}
