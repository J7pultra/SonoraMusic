use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use reqwest::{header, Client, StatusCode};
use tauri::{AppHandle, Emitter};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, watch, Mutex};

use crate::audio::bridge::{AnonymousAudioBridge, BridgeTrackQuery};
use crate::audio::matcher::MatchSourceKind;
use crate::audio::proxy::{build_stream_http_clients, send_stream_candidates_with_alr};
use crate::audio::resolver::StreamResolver;
use crate::auth::sapisid::unix_timestamp_secs;
use crate::innertube::InnerTubeClient;
use crate::logger::log_internal;
use crate::models::Track;
use crate::offline::models::{
    DownloadProgressEvent, DownloadQueueState, OfflineErrorEvent, OfflinePlaylistInput,
    OfflineTrack,
};
use crate::offline::storage::{sanitize_id, OfflineStore};
use crate::offline::ytdlp::download_track_with_ytdlp;
use crate::providers::apple::AppleMusicProvider;
use crate::providers::soundcloud::{SoundCloudProvider, SoundCloudStreamInfo};
use crate::providers::spotify::SpotifyProvider;
use crate::providers::ProviderKind;

#[derive(Debug, Clone)]
struct QueueJob {
    track: Track,
    playlist_id: Option<String>,
    saved_individually: bool,
}

enum WorkerSignal {
    Wake,
    CancelTrack(String),
    ClearQueue,
    Shutdown,
}

#[derive(Clone)]
pub struct OfflineDownloader {
    store: OfflineStore,
    state: Arc<Mutex<InternalQueueState>>,
    signal_tx: mpsc::UnboundedSender<WorkerSignal>,
    pause_tx: watch::Sender<bool>,
}

#[derive(Default)]
struct InternalQueueState {
    pending: VecDeque<QueueJob>,
    active: Option<QueueJob>,
    cancelled_ids: HashSet<String>,
    progress: HashMap<String, DownloadProgressEvent>,
    is_paused: bool,
}

impl OfflineDownloader {
    pub fn spawn(
        app: AppHandle,
        store: OfflineStore,
        resolver: StreamResolver,
        innertube: InnerTubeClient,
        spotify: SpotifyProvider,
        apple: AppleMusicProvider,
        soundcloud: SoundCloudProvider,
        bridge: AnonymousAudioBridge,
        runtime_handle: tokio::runtime::Handle,
    ) -> Self {
        let (signal_tx, mut signal_rx) = mpsc::unbounded_channel::<WorkerSignal>();
        let (pause_tx, mut pause_rx) = watch::channel(false);
        let state = Arc::new(Mutex::new(InternalQueueState::default()));

        let downloader = Self {
            store: store.clone(),
            state: Arc::clone(&state),
            signal_tx,
            pause_tx,
        };

        let (http, http1) =
            build_stream_http_clients().expect("Failed building offline downloader HTTP clients");

        let dl_for_worker = downloader.clone();

        runtime_handle.spawn(async move {
            let mut completed_consecutive = false;

            loop {
                // Wait while paused
                while *pause_rx.borrow() {
                    if pause_rx.changed().await.is_err() {
                        return;
                    }
                }

                let next_job = {
                    let mut guard = state.lock().await;
                    let job = guard.pending.pop_front();
                    guard.active = job.clone();
                    if let Some(ref j) = job {
                        guard.cancelled_ids.remove(&j.track.id);
                    }
                    job
                };

                let Some(job) = next_job else {
                    completed_consecutive = false;
                    match signal_rx.recv().await {
                        Some(WorkerSignal::Shutdown) | None => return,
                        Some(_) => continue,
                    }
                };

                // Anti-rate-limit jitter (1.5s to 3.5s) between consecutive downloads
                if completed_consecutive {
                    let jitter_ms = random_jitter_ms(1500, 3500);
                    let mut cancelled_during_jitter = false;
                    let sleep_fut = tokio::time::sleep(Duration::from_millis(jitter_ms));
                    tokio::pin!(sleep_fut);

                    loop {
                        tokio::select! {
                            _ = &mut sleep_fut => break,
                            sig = signal_rx.recv() => {
                                match sig {
                                    Some(WorkerSignal::CancelTrack(vid)) if vid == job.track.id => {
                                        cancelled_during_jitter = true;
                                        break;
                                    }
                                    Some(WorkerSignal::ClearQueue) => {
                                        cancelled_during_jitter = true;
                                        break;
                                    }
                                    None => return,
                                    _ => {}
                                }
                            }
                            res = pause_rx.changed() => {
                                if res.is_err() { return; }
                                if *pause_rx.borrow() {
                                    while *pause_rx.borrow() {
                                        if pause_rx.changed().await.is_err() { return; }
                                    }
                                }
                            }
                        }
                    }

                    if cancelled_during_jitter {
                        dl_for_worker.finish_job_cleanup(&job.track.id, "cancelled").await;
                        dl_for_worker.emit_queue_state(&app).await;
                        continue;
                    }
                }

                let outcome = process_single_job(
                    &app,
                    &http,
                    &http1,
                    &store,
                    &resolver,
                    &innertube,
                    &spotify,
                    &apple,
                    &soundcloud,
                    &bridge,
                    &state,
                    &mut signal_rx,
                    &mut pause_rx,
                    &job,
                )
                .await;

                match outcome {
                    JobOutcome::Completed { skipped } => {
                        completed_consecutive = !skipped;
                        dl_for_worker.finish_job_cleanup(&job.track.id, "completed").await;
                        let _ = app.emit("offline:completed", job.track.id.clone());
                        let _ = app.emit("offline:library_updated", store.get_library().await);
                    }
                    JobOutcome::Cancelled => {
                        completed_consecutive = false;
                        let part = store.part_file_path(&job.track.id);
                        if part.exists() {
                            let _ = fs::remove_file(part);
                        }
                        dl_for_worker.finish_job_cleanup(&job.track.id, "cancelled").await;
                    }
                    JobOutcome::RateLimited(msg) => {
                        completed_consecutive = false;
                        let part = store.part_file_path(&job.track.id);
                        if part.exists() {
                            let _ = fs::remove_file(part);
                        }
                        // Re-queue job at front and pause queue to protect Premium account
                        {
                            let mut guard = state.lock().await;
                            guard.pending.push_front(job.clone());
                            guard.is_paused = true;
                        }
                        let _ = dl_for_worker.pause_tx.send(true);
                        let _ = app.emit(
                            "offline:error",
                            OfflineErrorEvent {
                                video_id: job.track.id.clone(),
                                message: msg,
                                rate_limited: true,
                            },
                        );
                    }
                    JobOutcome::Failed(msg) => {
                        completed_consecutive = false;
                        let part = store.part_file_path(&job.track.id);
                        if part.exists() {
                            let _ = fs::remove_file(part);
                        }
                        dl_for_worker.finish_job_cleanup(&job.track.id, "error").await;
                        let _ = app.emit(
                            "offline:error",
                            OfflineErrorEvent {
                                video_id: job.track.id.clone(),
                                message: msg,
                                rate_limited: false,
                            },
                        );
                    }
                }

                dl_for_worker.emit_queue_state(&app).await;
            }
        });

        downloader
    }

    pub async fn enqueue_track(&self, app: &AppHandle, track: Track) -> DownloadQueueState {
        self.enqueue_job(app, track, None, true).await
    }

    pub async fn enqueue_playlist(
        &self,
        app: &AppHandle,
        playlist: OfflinePlaylistInput,
        tracks: Vec<Track>,
    ) -> Result<DownloadQueueState, String> {
        let track_ids: Vec<String> = tracks.iter().map(|t| t.id.clone()).collect();
        let cover_filename = self.save_playlist_cover(&playlist).await;
        self.store
            .upsert_playlist(&playlist, track_ids, cover_filename)
            .await?;

        for track in tracks {
            self.enqueue_job(app, track, Some(playlist.id.clone()), false)
                .await;
        }

        let _ = app.emit("offline:library_updated", self.store.get_library().await);
        Ok(self.get_queue_state().await)
    }

    async fn save_playlist_cover(&self, playlist: &OfflinePlaylistInput) -> Option<String> {
        let url = playlist.thumbnail_url.as_deref()?.trim();
        if url.is_empty() {
            return None;
        }
        let dest = self.store.playlist_cover_path(&playlist.id);
        let client = Client::builder().timeout(Duration::from_secs(12)).build().ok()?;
        let resp = client.get(url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let bytes = resp.bytes().await.ok()?;
        if bytes.is_empty() {
            return None;
        }
        if fs::write(&dest, &bytes).is_ok() {
            dest.file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_string())
        } else {
            None
        }
    }

    async fn enqueue_job(
        &self,
        app: &AppHandle,
        track: Track,
        playlist_id: Option<String>,
        saved_individually: bool,
    ) -> DownloadQueueState {
        // Instant skip if already offline on disk
        if self.store.has_track(&track.id).await {
            let _ = self
                .store
                .associate_existing_track_with_playlist(
                    &track.id,
                    playlist_id.as_deref(),
                    saved_individually,
                )
                .await;
            let _ = app.emit("offline:library_updated", self.store.get_library().await);
            return self.get_queue_state().await;
        }

        {
            let mut guard = self.state.lock().await;
            let already_active = guard
                .active
                .as_ref()
                .is_some_and(|j| j.track.id == track.id);
            let already_pending = guard.pending.iter().any(|j| j.track.id == track.id);
            if already_active || already_pending {
                if let Some(j) = guard.pending.iter_mut().find(|j| j.track.id == track.id) {
                    if playlist_id.is_some() && j.playlist_id.is_none() {
                        j.playlist_id = playlist_id;
                    }
                    if saved_individually {
                        j.saved_individually = true;
                    }
                }
                return snapshot_queue_state(&guard);
            }

            let artist = track
                .artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let ev = DownloadProgressEvent {
                video_id: track.id.clone(),
                title: track.title.clone(),
                artist,
                percent: 0.0,
                bytes_downloaded: 0,
                total_bytes: 0,
                status: "queued".to_string(),
            };
            guard.progress.insert(track.id.clone(), ev.clone());
            guard.pending.push_back(QueueJob {
                track,
                playlist_id,
                saved_individually,
            });
            let _ = app.emit("offline:progress", ev);
        }

        let _ = self.signal_tx.send(WorkerSignal::Wake);
        self.emit_queue_state(app).await;
        self.get_queue_state().await
    }

    pub async fn pause(&self, app: &AppHandle) -> DownloadQueueState {
        {
            let mut guard = self.state.lock().await;
            guard.is_paused = true;
            if let Some(active_id) = guard.active.as_ref().map(|a| a.track.id.clone()) {
                if let Some(ev) = guard.progress.get_mut(&active_id) {
                    ev.status = "paused".to_string();
                    let _ = app.emit("offline:progress", ev.clone());
                }
            }
        }
        let _ = self.pause_tx.send(true);
        self.emit_queue_state(app).await;
        self.get_queue_state().await
    }

    pub async fn resume(&self, app: &AppHandle) -> DownloadQueueState {
        {
            let mut guard = self.state.lock().await;
            guard.is_paused = false;
        }
        let _ = self.pause_tx.send(false);
        let _ = self.signal_tx.send(WorkerSignal::Wake);
        self.emit_queue_state(app).await;
        self.get_queue_state().await
    }

    pub async fn cancel_track(&self, app: &AppHandle, video_id: &str) -> DownloadQueueState {
        {
            let mut guard = self.state.lock().await;
            guard.pending.retain(|j| j.track.id != video_id);
            guard.cancelled_ids.insert(video_id.to_string());
            if guard.active.as_ref().is_none_or(|a| a.track.id != video_id) {
                guard.progress.remove(video_id);
            }
        }
        let _ = self
            .signal_tx
            .send(WorkerSignal::CancelTrack(video_id.to_string()));
        self.emit_queue_state(app).await;
        self.get_queue_state().await
    }

    pub async fn clear_queue(&self, app: &AppHandle) -> DownloadQueueState {
        {
            let mut guard = self.state.lock().await;
            guard.pending.clear();
            let active_id = guard.active.as_ref().map(|a| a.track.id.clone());
            if let Some(ref id) = active_id {
                guard.cancelled_ids.insert(id.clone());
            }
            guard.progress.retain(|k, _| Some(k) == active_id.as_ref());
        }
        let _ = self.signal_tx.send(WorkerSignal::ClearQueue);
        self.emit_queue_state(app).await;
        self.get_queue_state().await
    }

    pub fn shutdown(&self) {
        let _ = self.signal_tx.send(WorkerSignal::Shutdown);
        if let Ok(mut guard) = self.state.try_lock() {
            guard.pending.clear();
            if let Some(ref active) = guard.active {
                let part = self.store.part_file_path(&active.track.id);
                if part.exists() {
                    let _ = fs::remove_file(part);
                }
            }
        }
    }

    pub async fn get_queue_state(&self) -> DownloadQueueState {
        let guard = self.state.lock().await;
        snapshot_queue_state(&guard)
    }

    async fn finish_job_cleanup(&self, video_id: &str, _final_status: &str) {
        let mut guard = self.state.lock().await;
        if guard.active.as_ref().is_some_and(|a| a.track.id == video_id) {
            guard.active = None;
        }
        guard.cancelled_ids.remove(video_id);
        guard.progress.remove(video_id);
    }

    async fn emit_queue_state(&self, app: &AppHandle) {
        let snap = self.get_queue_state().await;
        let _ = app.emit("offline:queue_updated", snap);
    }
}

fn snapshot_queue_state(guard: &InternalQueueState) -> DownloadQueueState {
    let active_video_id = guard.active.as_ref().map(|a| a.track.id.clone());
    let queued_video_ids: Vec<String> = guard.pending.iter().map(|j| j.track.id.clone()).collect();
    let queue_count = queued_video_ids.len() + usize::from(active_video_id.is_some());
    DownloadQueueState {
        is_paused: guard.is_paused,
        active_video_id,
        queued_video_ids,
        queue_count,
        progress: guard.progress.clone(),
    }
}

enum JobOutcome {
    Completed { skipped: bool },
    Cancelled,
    RateLimited(String),
    Failed(String),
}

#[allow(clippy::too_many_arguments)]
async fn process_single_job(
    app: &AppHandle,
    http: &Client,
    http1: &Client,
    store: &OfflineStore,
    resolver: &StreamResolver,
    innertube: &InnerTubeClient,
    spotify: &SpotifyProvider,
    apple: &AppleMusicProvider,
    soundcloud: &SoundCloudProvider,
    bridge: &AnonymousAudioBridge,
    state: &Arc<Mutex<InternalQueueState>>,
    signal_rx: &mut mpsc::UnboundedReceiver<WorkerSignal>,
    pause_rx: &mut watch::Receiver<bool>,
    job: &QueueJob,
) -> JobOutcome {
    let mut enriched_track = job.track.clone();
    let video_id = enriched_track.id.clone();

    if store.has_track(&video_id).await {
        let _ = store
            .associate_existing_track_with_playlist(
                &video_id,
                job.playlist_id.as_deref(),
                job.saved_individually,
            )
            .await;
        return JobOutcome::Completed { skipped: true };
    }

    // Enrich missing ISRC / duration silently for Spotify / Apple / SoundCloud before matching
    if enriched_track.provider != ProviderKind::YouTubeMusic
        && (enriched_track.isrc.is_none() || enriched_track.duration_seconds.is_none())
    {
        let fetched = match enriched_track.provider {
            ProviderKind::Spotify => spotify.get_track_info(&video_id).await.ok(),
            ProviderKind::AppleMusic => apple.get_track_info(&video_id).await.ok(),
            ProviderKind::SoundCloud => soundcloud.get_track_info(&video_id).await.ok(),
            ProviderKind::YouTubeMusic => None,
        };
        if let Some(full) = fetched {
            if enriched_track.isrc.is_none() {
                enriched_track.isrc = full.isrc;
            }
            if enriched_track.duration_seconds.is_none() {
                enriched_track.duration_seconds = full.duration_seconds;
                enriched_track.duration_text = full.duration_text;
            }
            if enriched_track.album.is_none() {
                enriched_track.album = full.album;
            }
            if enriched_track.thumbnail_url.trim().is_empty() {
                enriched_track.thumbnail_url = full.thumbnail_url;
            }
        }
    }

    let track = &enriched_track;
    let artist_str = track
        .artists
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");

    let is_ytm_premium = track.provider == ProviderKind::YouTubeMusic
        && {
            let auth = innertube.auth().read().await;
            auth.is_authenticated() && auth.account.as_ref().is_some_and(|a| a.is_premium)
        };

    // Route 1b: SoundCloud non-SNIP direct progressive download (SNIP tracks fall through to Bridge + yt-dlp)
    if track.provider == ProviderKind::SoundCloud {
        if let Ok(SoundCloudStreamInfo::DirectProgressive {
            url,
            quality_badge,
            content_type,
        }) = soundcloud.resolve_stream_info(&video_id).await
        {
            if let Ok(resp) = http.get(&url).send().await {
                if resp.status().is_success() {
                    let ext = if content_type.contains("mp4") || content_type.contains("aac") {
                        "m4a"
                    } else {
                        "mp3"
                    };
                    let total_bytes = resp.content_length().unwrap_or(0);
                    let part_path = store.part_file_path(&video_id);
                    if let Some(parent) = part_path.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    if let Ok(mut file) = File::create(&part_path).await {
                        let mut stream = resp.bytes_stream();
                        let mut downloaded = 0u64;
                        let mut last_emit = Instant::now();
                        let mut failed = false;
                        while let Some(chunk) = stream.next().await {
                            if *pause_rx.borrow()
                                || state.lock().await.cancelled_ids.contains(&video_id)
                            {
                                let _ = fs::remove_file(&part_path);
                                return JobOutcome::Cancelled;
                            }
                            match chunk {
                                Ok(bytes) => {
                                    if file.write_all(&bytes).await.is_err() {
                                        failed = true;
                                        break;
                                    }
                                    downloaded += bytes.len() as u64;
                                    if last_emit.elapsed() >= Duration::from_millis(250) {
                                        emit_progress(
                                            app,
                                            state,
                                            make_progress(
                                                &video_id,
                                                &track.title,
                                                &artist_str,
                                                downloaded,
                                                total_bytes.max(downloaded),
                                                "downloading",
                                            ),
                                        )
                                        .await;
                                        last_emit = Instant::now();
                                    }
                                }
                                Err(_) => {
                                    failed = true;
                                    break;
                                }
                            }
                        }
                        if !failed && downloaded > 0 && file.flush().await.is_ok() {
                            drop(file);
                            let safe_id = sanitize_id(&video_id);
                            let audio_filename = format!("{safe_id}.{ext}");
                            let final_path = store.audio_file_path(&audio_filename);
                            if final_path.exists() {
                                let _ = fs::remove_file(&final_path);
                            }
                            if fs::rename(&part_path, &final_path).is_ok() {
                                emit_progress(
                                    app,
                                    state,
                                    make_progress(
                                        &video_id,
                                        &track.title,
                                        &artist_str,
                                        downloaded,
                                        downloaded,
                                        "completed",
                                    ),
                                )
                                .await;
                                let has_cover =
                                    download_cover(http, store, &video_id, None, &track.thumbnail_url)
                                        .await;
                                let has_lyrics =
                                    download_lyrics(innertube, store, track, &artist_str).await;
                                let album_str = track
                                    .album
                                    .as_ref()
                                    .map(|a| a.name.clone())
                                    .unwrap_or_default();
                                let bitrate_kbps = if quality_badge.contains("256") { 256 } else { 128 };
                                let offline_track = OfflineTrack {
                                    id: video_id.clone(),
                                    title: track.title.clone(),
                                    artist: artist_str.clone(),
                                    album: album_str,
                                    duration_sec: track.duration_seconds,
                                    audio_filename,
                                    mime_type: content_type,
                                    file_size_bytes: downloaded,
                                    bitrate_kbps,
                                    quality_badge,
                                    has_cover,
                                    has_lyrics,
                                    downloaded_at: unix_timestamp_secs(),
                                    playlist_ids: Vec::new(),
                                    saved_individually: job.saved_individually,
                                };
                                if store
                                    .upsert_track(
                                        offline_track,
                                        job.playlist_id.as_deref(),
                                        job.saved_individually,
                                    )
                                    .await
                                    .is_ok()
                                {
                                    return JobOutcome::Completed { skipped: false };
                                }
                            }
                        }
                        let _ = fs::remove_file(&part_path);
                    }
                }
            }
        }
    }

    // Route 1: YouTube Music Premium direct high-quality 256kbps InnerTube download
    if is_ytm_premium {
        let backoffs = [15u64, 45u64];
        let mut attempt = 0usize;
        let resolved_opt = loop {
            match resolver.resolve(&video_id).await {
                Ok(r) => break Ok(r),
                Err(err) => {
                    let is_rate = err.contains("429") || err.contains("403");
                    if is_rate && attempt < backoffs.len() {
                        let wait_s = backoffs[attempt];
                        attempt += 1;
                        tokio::time::sleep(Duration::from_secs(wait_s)).await;
                        continue;
                    }
                    if is_rate {
                        return JobOutcome::RateLimited(format!(
                            "Descarga pausada para proteger tu cuenta ({err})"
                        ));
                    }
                    break Err(err);
                }
            }
        };

        if let Ok(mut stream) = resolved_opt {
            let mut resp_opt = None;
            for retry in 0..=backoffs.len() {
                let res = send_stream_candidates_with_alr(http, http1, &stream, None).await;
                match res {
                    Ok((r, effective_url)) if r.status().is_success() => {
                        if effective_url != stream.url {
                            stream.url = effective_url.clone();
                            resolver.update_cached_url(&video_id, effective_url).await;
                        }
                        resp_opt = Some(r);
                        break;
                    }
                    Ok((r, _))
                        if (r.status() == StatusCode::TOO_MANY_REQUESTS
                            || r.status() == StatusCode::FORBIDDEN)
                            && retry < backoffs.len() =>
                    {
                        let wait_s = backoffs[retry];
                        let failed_kind = stream.client_kind;
                        tokio::time::sleep(Duration::from_secs(wait_s)).await;
                        if let Ok(fresh) = resolver.resolve_excluding(&video_id, &[failed_kind]).await {
                            stream = fresh;
                        } else if let Ok(fresh) = resolver.resolve(&video_id).await {
                            stream = fresh;
                        }
                    }
                    Ok((r, _))
                        if r.status() == StatusCode::TOO_MANY_REQUESTS
                            || r.status() == StatusCode::FORBIDDEN =>
                    {
                        return JobOutcome::RateLimited(format!(
                            "YouTube devolvió HTTP {} — cola pausada para proteger tu cuenta",
                            r.status()
                        ));
                    }
                    Ok(_) => break,
                    Err(_) if retry < backoffs.len() => {
                        let failed_kind = stream.client_kind;
                        if let Ok(fresh) = resolver.resolve_excluding(&video_id, &[failed_kind]).await {
                            stream = fresh;
                        } else {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }

            if let Some(resp) = resp_opt {
                let content_type = resp
                    .headers()
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| stream.mime_type.clone());
                let total_bytes = resp.content_length().or(stream.content_length).unwrap_or(0);
                let ext = extension_for_mime(&content_type);
                let final_filename = format!("{}.{}", sanitize_id(&video_id), ext);
                let final_path = store.audio_file_path(&final_filename);
                let part_path = store.part_file_path(&video_id);

                if let Ok(mut file) = File::create(&part_path).await {
                    let mut byte_stream = resp.bytes_stream();
                    let mut downloaded: u64 = 0;
                    let mut last_emit = Instant::now() - Duration::from_millis(200);

                    emit_progress(
                        app,
                        state,
                        make_progress(&video_id, &track.title, &artist_str, downloaded, total_bytes, "downloading"),
                    )
                    .await;

                    let mut aborted: Option<JobOutcome> = None;
                    loop {
                        while *pause_rx.borrow() {
                            emit_progress(
                                app,
                                state,
                                make_progress(&video_id, &track.title, &artist_str, downloaded, total_bytes, "paused"),
                            )
                            .await;
                            if pause_rx.changed().await.is_err() {
                                aborted = Some(JobOutcome::Cancelled);
                                break;
                            }
                        }
                        if aborted.is_some() {
                            break;
                        }
                        if state.lock().await.cancelled_ids.contains(&video_id) {
                            aborted = Some(JobOutcome::Cancelled);
                            break;
                        }

                        tokio::select! {
                            sig = signal_rx.recv() => {
                                match sig {
                                    Some(WorkerSignal::CancelTrack(vid)) if vid == video_id => {
                                        aborted = Some(JobOutcome::Cancelled);
                                        break;
                                    }
                                    Some(WorkerSignal::ClearQueue) | Some(WorkerSignal::Shutdown) | None => {
                                        aborted = Some(JobOutcome::Cancelled);
                                        break;
                                    }
                                    _ => {}
                                }
                            }
                            maybe_chunk = byte_stream.next() => {
                                match maybe_chunk {
                                    Some(Ok(chunk)) => {
                                        if file.write_all(&chunk).await.is_err() {
                                            aborted = Some(JobOutcome::Failed("Error escribiendo archivo".to_string()));
                                            break;
                                        }
                                        downloaded = downloaded.saturating_add(chunk.len() as u64);
                                        if last_emit.elapsed() >= Duration::from_millis(150) {
                                            last_emit = Instant::now();
                                            emit_progress(
                                                app,
                                                state,
                                                make_progress(&video_id, &track.title, &artist_str, downloaded, total_bytes, "downloading"),
                                            ).await;
                                        }
                                    }
                                    Some(Err(_)) => {
                                        aborted = Some(JobOutcome::Failed("Stream interrumpido".to_string()));
                                        break;
                                    }
                                    None => break,
                                }
                            }
                        }
                    }

                    if let Some(JobOutcome::Cancelled) = aborted {
                        drop(file);
                        let _ = fs::remove_file(&part_path);
                        return JobOutcome::Cancelled;
                    }
                    if aborted.is_none()
                        && downloaded > 0
                        && (total_bytes == 0 || downloaded >= total_bytes)
                        && file.sync_all().await.is_ok()
                    {
                        drop(file);
                        if final_path.exists() {
                            let _ = fs::remove_file(&final_path);
                        }
                        if fs::rename(&part_path, &final_path).is_ok() {
                            emit_progress(
                                app,
                                state,
                                make_progress(&video_id, &track.title, &artist_str, downloaded, downloaded, "completed"),
                            )
                            .await;
                            let has_cover = download_cover(http, store, &video_id, Some(&video_id), &track.thumbnail_url).await;
                            let has_lyrics = download_lyrics(innertube, store, track, &artist_str).await;
                            let album_str = track.album.as_ref().map(|a| a.name.clone()).unwrap_or_default();
                            let offline_track = OfflineTrack {
                                id: video_id.clone(),
                                title: track.title.clone(),
                                artist: artist_str.clone(),
                                album: album_str,
                                duration_sec: track.duration_seconds,
                                audio_filename: final_filename,
                                mime_type: content_type,
                                file_size_bytes: downloaded,
                                bitrate_kbps: stream.bitrate / 1000,
                                quality_badge: stream.quality_badge,
                                has_cover,
                                has_lyrics,
                                downloaded_at: unix_timestamp_secs(),
                                playlist_ids: Vec::new(),
                                saved_individually: job.saved_individually,
                            };
                            if let Err(e) = store.upsert_track(offline_track, job.playlist_id.as_deref(), job.saved_individually).await {
                                return JobOutcome::Failed(format!("Error actualizando índice offline: {e}"));
                            }
                            return JobOutcome::Completed { skipped: false };
                        }
                    } else {
                        drop(file);
                    }
                    let _ = fs::remove_file(&part_path);
                }
            }
        }
        log_internal("offline", &format!("YTM direct stream failed for {video_id}, falling back silently to AnonymousAudioBridge"));
    }

    // Route 2 ("Placebo" Offline): AnonymousAudioBridge match + yt-dlp.exe for Spotify, Apple Music, YTM Free, SC SNIP, or YTM Premium fallback
    let match_res = bridge.match_track(&BridgeTrackQuery::from_track(track)).await;
    let matched_yt_id = match &match_res {
        Ok(rec) if rec.source == MatchSourceKind::YouTube => Some(rec.resolved_id.clone()),
        _ => None,
    };
    let matched_url = match match_res {
        Ok(ref rec) if rec.source == MatchSourceKind::YouTube => {
            Some(format!("https://music.youtube.com/watch?v={}", rec.resolved_id))
        }
        Ok(ref rec) if rec.source == MatchSourceKind::SoundCloud => {
            Some(format!("https://api-v2.soundcloud.com/tracks/{}", rec.resolved_id))
        }
        Err(ref e) if e == "TRACK_UNAVAILABLE" => {
            return JobOutcome::Failed("No disponible para reproducir".to_string());
        }
        _ => None,
    };

    let safe_id = sanitize_id(&video_id);
    let audio_dir = store.audio_file_path("").parent().unwrap().to_path_buf();
    emit_progress(
        app,
        state,
        make_progress(&video_id, &track.title, &artist_str, 0, 0, "downloading"),
    )
    .await;

    let (cancel_tx, cancel_rx) = mpsc::channel::<()>(1);
    let cancel_handle = {
        let vid = video_id.clone();
        let app_c = app.clone();
        let state_c = Arc::clone(state);
        let title_c = track.title.clone();
        let artist_c = artist_str.clone();
        move |dl_bytes: u64, total_bytes: u64, pct: f64| {
            let mut ev = make_progress(&vid, &title_c, &artist_c, dl_bytes, total_bytes, "downloading");
            if pct > 0.0 {
                ev.percent = pct.min(100.0);
            }
            if let Ok(mut guard) = state_c.try_lock() {
                guard.progress.insert(vid.clone(), ev.clone());
            }
            let _ = app_c.emit("offline:progress", ev);
        }
    };

    let cancel_poll_pause = pause_rx.clone();
    let state_poll = Arc::clone(state);
    let vid_poll = video_id.clone();
    let cancel_monitor = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let cancelled = state_poll.lock().await.cancelled_ids.contains(&vid_poll);
            if cancelled || *cancel_poll_pause.borrow() {
                let _ = cancel_tx.send(()).await;
                break;
            }
        }
    });

    let dl_res = download_track_with_ytdlp(
        http,
        track,
        &artist_str,
        &safe_id,
        &audio_dir,
        matched_url,
        cancel_handle,
        cancel_rx,
        pause_rx,
    )
    .await;

    cancel_monitor.abort();

    let ytdlp_ok = match dl_res {
        Ok(r) => r,
        Err(e) if e == "CANCELLED" => return JobOutcome::Cancelled,
        Err(e) if e.starts_with("RATE_LIMIT:") => {
            return JobOutcome::RateLimited(
                "Descarga pausada temporalmente para evitar límites de red".to_string(),
            );
        }
        Err(e) => return JobOutcome::Failed(e),
    };

    while let Ok(sig) = signal_rx.try_recv() {
        if matches!(sig, WorkerSignal::Shutdown) {
            return JobOutcome::Cancelled;
        }
    }

    emit_progress(
        app,
        state,
        make_progress(
            &video_id,
            &track.title,
            &artist_str,
            ytdlp_ok.file_size_bytes,
            ytdlp_ok.file_size_bytes,
            "completed",
        ),
    )
    .await;

    let yt_fallback_id = matched_yt_id
        .as_deref()
        .or_else(|| if track.provider == ProviderKind::YouTubeMusic { Some(video_id.as_str()) } else { None });
    let has_cover = download_cover(http, store, &video_id, yt_fallback_id, &track.thumbnail_url).await;
    let has_lyrics = download_lyrics(innertube, store, track, &artist_str).await;
    let album_str = track
        .album
        .as_ref()
        .map(|a| a.name.clone())
        .unwrap_or_default();

    let offline_track = OfflineTrack {
        id: video_id.clone(),
        title: track.title.clone(),
        artist: artist_str,
        album: album_str,
        duration_sec: track.duration_seconds,
        audio_filename: ytdlp_ok.audio_filename,
        mime_type: ytdlp_ok.mime_type,
        file_size_bytes: ytdlp_ok.file_size_bytes,
        bitrate_kbps: ytdlp_ok.bitrate_kbps,
        quality_badge: ytdlp_ok.quality_badge,
        has_cover,
        has_lyrics,
        downloaded_at: unix_timestamp_secs(),
        playlist_ids: Vec::new(),
        saved_individually: job.saved_individually,
    };

    if let Err(e) = store
        .upsert_track(
            offline_track,
            job.playlist_id.as_deref(),
            job.saved_individually,
        )
        .await
    {
        return JobOutcome::Failed(format!("Error actualizando índice offline: {e}"));
    }

    JobOutcome::Completed { skipped: false }
}

fn make_progress(
    video_id: &str,
    title: &str,
    artist: &str,
    bytes_downloaded: u64,
    total_bytes: u64,
    status: &str,
) -> DownloadProgressEvent {
    let percent = if total_bytes > 0 {
        ((bytes_downloaded as f64 / total_bytes as f64) * 100.0).min(100.0)
    } else if status == "completed" {
        100.0
    } else {
        0.0
    };

    DownloadProgressEvent {
        video_id: video_id.to_string(),
        title: title.to_string(),
        artist: artist.to_string(),
        percent,
        bytes_downloaded,
        total_bytes,
        status: status.to_string(),
    }
}

async fn emit_progress(
    app: &AppHandle,
    state: &Arc<Mutex<InternalQueueState>>,
    ev: DownloadProgressEvent,
) {
    {
        let mut guard = state.lock().await;
        guard.progress.insert(ev.video_id.clone(), ev.clone());
    }
    let _ = app.emit("offline:progress", ev);
}

async fn download_cover(
    http: &Client,
    store: &OfflineStore,
    track_id: &str,
    yt_fallback_id: Option<&str>,
    primary_url: &str,
) -> bool {
    let dest = store.cover_file_path(track_id);
    if dest.exists() {
        return true;
    }

    let mut urls: Vec<String> = Vec::new();
    let trimmed = primary_url.trim();
    if !trimmed.is_empty() {
        if trimmed.starts_with("//") {
            urls.push(format!("https:{trimmed}"));
        } else {
            urls.push(trimmed.to_string());
        }
    }
    if let Some(yt_id) = yt_fallback_id.filter(|s| !s.trim().is_empty()) {
        urls.push(format!("https://i.ytimg.com/vi/{yt_id}/hqdefault.jpg"));
    }

    for url in urls {
        if let Ok(resp) = http
            .get(&url)
            .header(header::USER_AGENT, "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(bytes) = resp.bytes().await {
                    if !bytes.is_empty() && fs::write(&dest, &bytes).is_ok() {
                        return true;
                    }
                }
            }
        }
    }
    false
}

async fn download_lyrics(
    innertube: &InnerTubeClient,
    store: &OfflineStore,
    track: &Track,
    artist_str: &str,
) -> bool {
    let dest = store.lyrics_file_path(&track.id);
    if dest.exists() {
        return true;
    }

    let primary_artist = track
        .artists
        .first()
        .map(|a| a.name.as_str())
        .unwrap_or(artist_str);

    let lookup_id = if track.provider == ProviderKind::YouTubeMusic {
        track.id.as_str()
    } else {
        ""
    };

    if let Ok(lyrics) = innertube
        .get_lyrics(lookup_id, &track.title, primary_artist, track.duration_seconds)
        .await
    {
        if !lyrics.lines.is_empty() && store.save_offline_lyrics(&track.id, &lyrics).is_ok() {
            return true;
        }
    }
    false
}

fn extension_for_mime(mime: &str) -> &'static str {
    let lower = mime.to_lowercase();
    if lower.contains("mp4") || lower.contains("m4a") || lower.contains("aac") {
        "m4a"
    } else if lower.contains("webm") {
        "webm"
    } else if lower.contains("ogg") || lower.contains("opus") {
        "opus"
    } else {
        "m4a"
    }
}

fn random_jitter_ms(min_ms: u64, max_ms: u64) -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(1234567);
    let mixed = nanos.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let span = max_ms.saturating_sub(min_ms).saturating_add(1);
    min_ms + (mixed % span)
}
