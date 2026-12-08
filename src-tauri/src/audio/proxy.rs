use std::convert::Infallible;
use std::error::Error as StdError;
use std::io::SeekFrom;
use std::time::Duration;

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
use tokio::sync::mpsc;
use url::Url;

use crate::audio::cache::{AudioCache, PrefetchChunk};
use crate::audio::resolver::{ResolvedStream, StreamResolver};
use crate::innertube::client::PlayerClientKind;
use crate::innertube::InnerTubeClient;
use crate::offline::OfflineStore;
use crate::providers::apple::AppleMusicProvider;
use crate::providers::soundcloud::{SoundCloudProvider, SoundCloudStreamInfo};
use crate::providers::spotify::SpotifyProvider;

const PREFETCH_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone)]
pub struct AudioProxyState {
    pub resolver: StreamResolver,
    pub cache: AudioCache,
    pub offline: OfflineStore,
    pub spotify: SpotifyProvider,
    pub apple: AppleMusicProvider,
    pub soundcloud: SoundCloudProvider,
    pub innertube: InnerTubeClient,
    pub http: Client,
    pub http1: Client,
    pub port: u16,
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
    if state.cache.get_cached(&video_id).await.is_some() {
        return;
    }
    if state.cache.get_prefetch(&video_id).await.is_some() {
        return;
    }

    let mut resolved = match state.resolver.resolve(&video_id).await {
        Ok(r) => r,
        Err(_) => return,
    };

    let range_end = match resolved.content_length {
        Some(total) if total > 0 && (total as usize) <= PREFETCH_BYTES => total - 1,
        _ => (PREFETCH_BYTES - 1) as u64,
    };

    let range_str = format!("bytes=0-{range_end}");
    let resp = match send_stream_candidates_with_alr(
        &state.http,
        &state.http1,
        &resolved,
        Some(&range_str),
    )
    .await
    {
        Ok((r, effective_url)) if r.status().is_success() => {
            if effective_url != resolved.url {
                resolved.url = effective_url.clone();
                state.resolver.update_cached_url(&video_id, effective_url).await;
            }
            r
        }
        _ => return,
    };

    let bytes = match resp.bytes().await {
        Ok(b) if !b.is_empty() => b,
        _ => return,
    };

    // If the entire song fit in the prefetch window, write straight to disk cache
    if let Some(total) = resolved.content_length {
        if bytes.len() as u64 >= total {
            let part_p = state.cache.part_path(&video_id);
            if let Ok(mut f) = File::create(&part_p).await {
                if f.write_all(&bytes).await.is_ok() && f.flush().await.is_ok() {
                    let _ = state
                        .cache
                        .commit_part(&video_id, &part_p, &resolved.mime_type)
                        .await;
                    return;
                }
            }
        }
    }

    state
        .cache
        .put_prefetch(
            &video_id,
            PrefetchChunk {
                bytes,
                mime_type: resolved.mime_type,
                total_length: resolved.content_length,
            },
        )
        .await;
}

async fn resolve_ytm_match_and_serve(
    state: &AudioProxyState,
    meta: &crate::models::Track,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let artist = meta
        .artists
        .first()
        .map(|a| a.name.as_str())
        .unwrap_or("");
    let query = if artist.is_empty() {
        meta.title.clone()
    } else {
        format!("{artist} - {}", meta.title)
    };

    let mut best_track = match state
        .innertube
        .search(&query, Some("songs".to_string()), None)
        .await
    {
        Ok(res) => res.tracks.into_iter().next(),
        Err(_) => None,
    };

    if best_track.is_none() {
        let Ok(unfiltered) = state.innertube.search(&query, None, None).await else {
            return empty_error(StatusCode::BAD_GATEWAY);
        };
        best_track = unfiltered.tracks.into_iter().next();
    }

    let Some(track) = best_track else {
        return empty_error(StatusCode::NOT_FOUND);
    };

    serve_ytm_stream(state, track.id, method, headers).await
}

async fn handle_spotify_stream(
    State(state): State<AudioProxyState>,
    Path(track_id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    // Priority #1: Offline storage (works offline + with Mix DJ)
    if let Some((offline_path, mime_type, size)) = state.offline.get_audio_for_stream(&track_id).await {
        return serve_file_with_range(
            &offline_path,
            &mime_type,
            size,
            range_hdr.as_deref(),
            method == Method::HEAD,
        )
        .await;
    }

    // Priority #2: Spotify Premium native 320 kbps Ogg Vorbis via librespot
    match state.spotify.resolve_premium_ogg_bytes(&track_id).await {
        Ok((bytes, _badge)) => {
            return serve_bytes_with_range(
                &bytes,
                "audio/ogg",
                range_hdr.as_deref(),
                method == Method::HEAD,
            );
        }
        Err(e) if e == "SPOTIFY_FREE_ACCOUNT" => {}
        Err(e) => {
            eprintln!("librespot stream fallback for {track_id}: {e}");
        }
    }

    // Priority #3: Spotify Free/fallback via catalog metadata -> YouTube Music audio stream
    let meta = match state.spotify.get_track_info(&track_id).await {
        Ok(m) => m,
        Err(e) => {
            eprintln!("Spotify track lookup failed for {track_id}: {e}");
            return empty_error(StatusCode::BAD_GATEWAY);
        }
    };

    resolve_ytm_match_and_serve(&state, &meta, method, headers).await
}

async fn handle_apple_stream(
    State(state): State<AudioProxyState>,
    Path(track_id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    // Priority #1: Offline storage (works offline + unlocks Mix DJ even for Apple tracks)
    if let Some((offline_path, mime_type, size)) =
        state.offline.get_audio_for_stream(&track_id).await
    {
        return serve_file_with_range(
            &offline_path,
            &mime_type,
            size,
            range_hdr.as_deref(),
            method == Method::HEAD,
        )
        .await;
    }

    // Fallback when MusicKit DRM is unavailable or account is Free: match metadata on YTM
    let meta = match state.apple.get_track_info(&track_id).await {
        Ok(m) => m,
        Err(e) => {
            eprintln!("Apple track lookup failed for {track_id}: {e}");
            return empty_error(StatusCode::BAD_GATEWAY);
        }
    };

    resolve_ytm_match_and_serve(&state, &meta, method, headers).await
}

async fn handle_soundcloud_stream(
    State(state): State<AudioProxyState>,
    Path(track_id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    // Priority #1: Offline storage (works offline + with Mix DJ)
    if let Some((offline_path, mime_type, size)) =
        state.offline.get_audio_for_stream(&track_id).await
    {
        return serve_file_with_range(
            &offline_path,
            &mime_type,
            size,
            range_hdr.as_deref(),
            method == Method::HEAD,
        )
        .await;
    }

    match state.soundcloud.resolve_stream_info(&track_id).await {
        Ok(SoundCloudStreamInfo::DirectProgressive {
            url, content_type, ..
        }) => {
            let mut req = if method == Method::HEAD {
                state.http.head(&url)
            } else {
                state.http.get(&url)
            };
            if let Some(ref r) = range_hdr {
                req = req.header(header::RANGE, r.as_str());
            }

            let resp = match req.send().await {
                Ok(r) if r.status().is_success() => r,
                Ok(r) => {
                    return empty_error(
                        StatusCode::from_u16(r.status().as_u16())
                            .unwrap_or(StatusCode::BAD_GATEWAY),
                    );
                }
                Err(e) => {
                    eprintln!("SoundCloud progressive fetch failed for {track_id}: {e}");
                    return empty_error(StatusCode::BAD_GATEWAY);
                }
            };

            let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::OK);
            let ct = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string())
                .unwrap_or(content_type);
            let cr = resp
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            let cl = resp
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());

            let mut builder = Response::builder()
                .status(status)
                .header(header::CONTENT_TYPE, ct)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(
                    header::ACCESS_CONTROL_EXPOSE_HEADERS,
                    "Content-Length, Content-Range, Accept-Ranges",
                );
            if let Some(cr_val) = cr {
                builder = builder.header(header::CONTENT_RANGE, cr_val);
            }
            if let Some(cl_val) = cl {
                builder = builder.header(header::CONTENT_LENGTH, cl_val);
            }

            if method == Method::HEAD {
                return builder
                    .body(Body::empty())
                    .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR));
            }

            builder
                .body(Body::from_stream(resp.bytes_stream()))
                .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR))
        }
        Ok(SoundCloudStreamInfo::Hls {
            m3u8_url,
            content_type,
            ..
        }) => match fetch_hls_bytes(&state.http, &m3u8_url).await {
            Ok(bytes) => {
                let bytes = Bytes::from(bytes);
                serve_bytes_with_range(
                    &bytes,
                    &content_type,
                    range_hdr.as_deref(),
                    method == Method::HEAD,
                )
            }
            Err(e) => {
                eprintln!("SoundCloud HLS assembly failed for {track_id}: {e}");
                if let Ok(meta) = state.soundcloud.get_track_info(&track_id).await {
                    resolve_ytm_match_and_serve(&state, &meta, method, headers).await
                } else {
                    empty_error(StatusCode::BAD_GATEWAY)
                }
            }
        },
        Ok(SoundCloudStreamInfo::SnipFallback { .. }) | Err(_) => {
            let meta = match state.soundcloud.get_track_info(&track_id).await {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("SoundCloud track lookup failed for {track_id}: {e}");
                    return empty_error(StatusCode::BAD_GATEWAY);
                }
            };
            resolve_ytm_match_and_serve(&state, &meta, method, headers).await
        }
    }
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

    let mut out = Vec::with_capacity(seg_urls.len() * 64 * 1024);
    for seg_url in seg_urls {
        let bytes = http
            .get(&seg_url)
            .send()
            .await
            .map_err(|e| format!("HLS segment fetch error: {e}"))?
            .bytes()
            .await
            .map_err(|e| format!("HLS segment read error: {e}"))?;
        out.extend_from_slice(&bytes);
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
    let range_hdr = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    // Priority #1: Offline storage (0 ms network, works without internet)
    if let Some((offline_path, mime_type, size)) = state.offline.get_audio_for_stream(&video_id).await {
        return serve_file_with_range(
            &offline_path,
            &mime_type,
            size,
            range_hdr.as_deref(),
            method == Method::HEAD,
        )
        .await;
    }

    // Priority #2: Instant 0ms temporary LRU disk cache hit
    if let Some((audio_path, meta)) = state.cache.get_cached(&video_id).await {
        return serve_file_with_range(&audio_path, &meta.mime_type, meta.size, range_hdr.as_deref(), method == Method::HEAD).await;
    }

    // 2. Check prefetched in-memory head chunk when request starts at 0 or requests a small range inside prefetch
    if let Some(pf) = state.cache.get_prefetch(&video_id).await {
        if let Some(total) = pf.total_length {
            if let Some((start, end)) = parse_byte_range(range_hdr.as_deref(), total) {
                if (end as usize) < pf.bytes.len() && start <= end {
                    let slice = pf.bytes.slice((start as usize)..=(end as usize));
                    let len = slice.len();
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
                        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                        .header(
                            header::ACCESS_CONTROL_EXPOSE_HEADERS,
                            "Content-Length, Content-Range, Accept-Ranges",
                        );
                    if range_hdr.is_some() {
                        builder = builder.header(
                            header::CONTENT_RANGE,
                            format!("bytes {start}-{end}/{total}"),
                        );
                    }
                    let body = if method == Method::HEAD {
                        Body::empty()
                    } else {
                        Body::from(slice)
                    };
                    return builder.body(body).unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR));
                }
            }
        }
    }

    // 3. Resolve upstream stream URL (with one automatic 403/410 refresh retry)
    let mut resolved = match state.resolver.resolve(&video_id).await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Stream resolve error for {video_id}: {e}");
            return empty_error(StatusCode::BAD_GATEWAY);
        }
    };

    // Ensure we know total_size before responding so 206 Content-Range and Content-Length are always exact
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
                    .header(
                        header::ACCESS_CONTROL_EXPOSE_HEADERS,
                        "Content-Length, Content-Range, Accept-Ranges",
                    )
                    .body(Body::empty())
                    .unwrap_or_else(|_| empty_error(StatusCode::RANGE_NOT_SATISFIABLE));
            }
        },
        _ => None,
    };

    if method == Method::HEAD {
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
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .header(
                    header::ACCESS_CONTROL_EXPOSE_HEADERS,
                    "Content-Length, Content-Range, Accept-Ranges",
                );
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
        None if method == Method::HEAD => Some("bytes=0-0".to_string()),
        None => range_hdr.clone(),
    };

    let resp = match fetch_upstream_resilient(
        state,
        &video_id,
        &mut resolved,
        upstream_range_hdr.as_deref(),
    )
    .await
    {
        Ok(r) => r,
        Err((status, msg)) => {
            eprintln!("Upstream fetch failed for {video_id}: {msg}");
            return empty_error(status);
        }
    };

    if !resp.status().is_success() {
        return empty_error(
            StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY),
        );
    }

    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| resolved.mime_type.clone());

    let upstream_cr = resp
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let upstream_cl = resp
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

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
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Length, Content-Range, Accept-Ranges",
        );

    if let Some(ref cr) = content_range {
        builder = builder.header(header::CONTENT_RANGE, cr);
    }
    if let Some(ref cl) = content_length {
        builder = builder.header(header::CONTENT_LENGTH, cl);
    }

    if method == Method::HEAD {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR));
    }

    // If this request starts at byte 0 and spans the full file (or open-ended `bytes=0-`), tee to disk cache
    let should_cache = is_full_from_start(range_hdr.as_deref(), effective_total, content_range.as_deref());
    let expected_total = effective_total;

    let mut byte_stream = resp.bytes_stream();
    let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(32);
    let cache_clone = state.cache.clone();
    let vid_clone = video_id.clone();
    let mime_clone = content_type.clone();

    tokio::spawn(async move {
        let mut part_file = if should_cache {
            let p = cache_clone.part_path(&vid_clone);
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
                let _ = cache_clone.commit_part(&vid_clone, &part_p, &mime_clone).await;
            } else {
                drop(f);
                let _ = tokio::fs::remove_file(&part_p).await;
            }
        }
    });

    let stream = tokio_stream_from_mpsc(rx);
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| empty_error(StatusCode::INTERNAL_SERVER_ERROR))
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
    let candidates = build_cdn_candidate_urls(&stream.url);
    let mut last_err = String::from("No CDN candidate URLs");
    let is_web = stream.client_kind == PlayerClientKind::WebRemix;

    for candidate_url in candidates {
        for (label, client) in [("h2", http), ("http1", http1)] {
            match send_with_alr_single(client, &candidate_url, &stream.user_agent, is_web, range_hdr)
                .await
            {
                Ok((resp, effective_url)) => {
                    let st = resp.status();
                    if st.is_success() {
                        return Ok((resp, effective_url));
                    }
                    last_err = format!("{label} HTTP {st} for {candidate_url}");
                    if !st.is_server_error() {
                        // Return 403/410/4xx cleanly if no fallback URL works; try next candidate URL first if 403/410
                        if st != StatusCode::FORBIDDEN && st != StatusCode::GONE {
                            return Ok((resp, effective_url));
                        }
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
    include_web_origin: bool,
    range_hdr: Option<&str>,
) -> Result<(reqwest::Response, String), String> {
    let mut current_url = initial_url.to_string();

    for _hop in 0..4 {
        let mut req = client
            .get(&current_url)
            .header(header::USER_AGENT, user_agent);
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
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Length, Content-Range, Accept-Ranges",
        );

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
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Length, Content-Range, Accept-Ranges",
        );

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
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Length, Content-Range, Accept-Ranges",
        )
        .body(Body::empty())
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn empty_error(status: StatusCode) -> Response {
    Response::builder()
        .status(status)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Length, Content-Range, Accept-Ranges",
        )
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

        let proxy = start_audio_proxy(resolver, cache, offline, spotify, apple, soundcloud, innertube)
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
}
