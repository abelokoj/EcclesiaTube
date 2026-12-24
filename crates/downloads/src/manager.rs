//! Concurrent background download queue manager with worker pool, pause/resume/cancel/retry,
//! and progress/speed/ETA event broadcasts.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use ecclesia_tube_core::{
    DownloadId, DownloadKind, DownloadRecord, DownloadStatus, MediaQuality, VideoId,
};
use ecclesia_tube_packs::{BinarySearchPolicy, PackManager};
use serde::{Deserialize, Serialize};

use crate::DownloadError;
use crate::muxer::{
    DownloaderToolchain, SidecarPolicy, YtDlpRunOutcome, YtDlpRunParams, mux_video_and_audio,
    run_ytdlp_download,
};
use crate::template::{FilenameContext, default_extension_for_kind, format_output_path};
use crate::transfer::{
    SIGNAL_CANCELLED, SIGNAL_PAUSED, SIGNAL_RUNNING, TransferOutcome, download_resumable,
    download_sidecar_file, part_path_for,
};

/// Request to enqueue a new offline download job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadRequest {
    /// Unique identifier for the download job.
    pub id: DownloadId,
    /// Target video identifier.
    pub video_id: VideoId,
    /// Human-readable title used to build the output filename.
    pub title: String,
    /// Requested container kind.
    pub kind: DownloadKind,
    /// Requested maximum video resolution tier.
    pub quality: MediaQuality,
    /// Destination directory on disk.
    pub output_dir: PathBuf,
    /// Optional uploader channel name interpolated into `{channel}` filename templates.
    #[serde(default)]
    pub channel_name: Option<String>,
    /// Optional direct progressive or video-only stream URL for resumable HTTP downloading.
    #[serde(default)]
    pub stream_url: Option<String>,
    /// Optional separate audio stream URL muxed with `stream_url` via `ffmpeg`.
    #[serde(default)]
    pub audio_url: Option<String>,
    /// Optional caption/subtitle URL downloaded as a `.vtt` sidecar (or primary file for
    /// [`DownloadKind::SubtitlesOnly`]).
    #[serde(default)]
    pub caption_url: Option<String>,
    /// Optional thumbnail URL downloaded as an image sidecar alongside the primary file.
    #[serde(default)]
    pub thumbnail_url: Option<String>,
    /// Optional custom filename template (for example `"{channel} - {title} [{id}].{ext}"`).
    #[serde(default)]
    pub filename_template: Option<String>,
}

/// Live progress update emitted for an active or transitioned download job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProgress {
    /// Download job identifier.
    pub id: DownloadId,
    /// Current lifecycle state.
    pub status: DownloadStatus,
    /// Bytes written so far.
    pub bytes_downloaded: u64,
    /// Total expected bytes, if reported.
    pub total_bytes: Option<u64>,
    /// Rolling transfer speed in bytes per second.
    pub bytes_per_sec: u64,
    /// Estimated remaining duration in seconds, if known.
    pub eta_secs: Option<u64>,
}

/// Lifecycle event published by [`DownloadManager`] to subscribed UI or CLI listeners.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum DownloadEvent {
    /// Job entered the queue.
    Enqueued {
        /// Initial job record.
        record: DownloadRecord,
    },
    /// Transfer progress, speed, or status changed.
    Progress {
        /// Updated progress telemetry.
        progress: DownloadProgress,
    },
    /// Job finished and output is available offline.
    Completed {
        /// Completed job record.
        record: DownloadRecord,
        /// Optional sidecar file paths written alongside the primary output.
        sidecar_paths: Vec<String>,
    },
    /// Job paused cleanly and retained partial data for resume.
    Paused {
        /// Job identifier.
        id: DownloadId,
        /// Partial bytes written so far.
        bytes_downloaded: u64,
    },
    /// Job was cancelled by user request.
    Cancelled {
        /// Job identifier.
        id: DownloadId,
    },
    /// Job failed with an actionable error message.
    Failed {
        /// Job identifier.
        id: DownloadId,
        /// Human-readable error message.
        error: String,
    },
}

/// Configuration for [`DownloadManager`].
#[derive(Debug, Clone)]
pub struct DownloadManagerConfig {
    /// Maximum concurrent background worker threads (clamped to `1..=8`).
    pub max_concurrent: usize,
    /// Root directory where optional runtime packs (`yt-dlp`, `ffmpeg`) are stored.
    pub packs_root: PathBuf,
    /// Binary lookup policy for `yt-dlp` and `ffmpeg`.
    pub binary_policy: BinarySearchPolicy,
    /// Optional proxy URI forwarded to `yt-dlp` when running sidecar downloads.
    pub proxy_url: Option<String>,
}

impl Default for DownloadManagerConfig {
    fn default() -> Self {
        Self {
            max_concurrent: 2,
            packs_root: PackManager::default_packs_dir(),
            binary_policy: BinarySearchPolicy::PackFirstThenSystem,
            proxy_url: None,
        }
    }
}

struct ManagedJob {
    request: DownloadRequest,
    record: DownloadRecord,
    signal: Arc<AtomicU8>,
}

struct SharedState {
    jobs: HashMap<DownloadId, ManagedJob>,
    order: Vec<DownloadId>,
    ready_queue: VecDeque<DownloadId>,
    subscribers: Vec<mpsc::Sender<DownloadEvent>>,
    shutdown: bool,
}

struct WorkerContext {
    state: Mutex<SharedState>,
    wake: Condvar,
    agent: ureq::Agent,
    config: DownloadManagerConfig,
}

/// Concurrent background offline media download manager with pause/resume/cancel/retry support.
pub struct DownloadManager {
    ctx: Arc<WorkerContext>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl std::fmt::Debug for DownloadManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DownloadManager")
            .field("max_concurrent", &self.ctx.config.max_concurrent)
            .field("packs_root", &self.ctx.config.packs_root)
            .finish()
    }
}

impl DownloadManager {
    /// Creates and starts a background download manager with `config` and `agent`.
    #[must_use]
    pub fn start(config: DownloadManagerConfig, agent: ureq::Agent) -> Self {
        let worker_count = config.max_concurrent.clamp(1, 8);
        let ctx = Arc::new(WorkerContext {
            state: Mutex::new(SharedState {
                jobs: HashMap::new(),
                order: Vec::new(),
                ready_queue: VecDeque::new(),
                subscribers: Vec::new(),
                shutdown: false,
            }),
            wake: Condvar::new(),
            agent,
            config,
        });

        let mut workers = Vec::with_capacity(worker_count);
        for idx in 0..worker_count {
            let worker_ctx = Arc::clone(&ctx);
            let builder = thread::Builder::new().name(format!("ecclesiatube-dl-{idx}"));
            let spawned = builder.spawn(move || worker_loop(worker_ctx));
            if let Ok(handle) = spawned {
                workers.push(handle);
            }
        }

        Self {
            ctx,
            workers: Mutex::new(workers),
        }
    }

    /// Subscribes to live [`DownloadEvent`] notifications emitted by background workers.
    #[must_use]
    pub fn subscribe(&self) -> mpsc::Receiver<DownloadEvent> {
        let (tx, rx) = mpsc::channel();
        if let Ok(mut guard) = self.ctx.state.lock() {
            guard.subscribers.push(tx);
        }
        rx
    }

    /// Enqueues a new offline download job and wakes an idle worker.
    ///
    /// # Errors
    /// Returns [`DownloadError::Io`] if the internal state lock is poisoned.
    pub fn enqueue(&self, request: DownloadRequest) -> Result<DownloadRecord, DownloadError> {
        let record = DownloadRecord {
            id: request.id.clone(),
            video_id: request.video_id.clone(),
            title: request.title.clone(),
            kind: request.kind,
            quality: request.quality,
            status: DownloadStatus::Queued,
            bytes_downloaded: 0,
            total_bytes: None,
            output_path: None,
            error_message: None,
        };

        let mut guard =
            self.ctx.state.lock().map_err(|_| {
                DownloadError::Io("download manager state lock poisoned".to_owned())
            })?;
        let id = request.id.clone();
        if !guard.jobs.contains_key(&id) {
            guard.order.push(id.clone());
        }
        guard.jobs.insert(
            id.clone(),
            ManagedJob {
                request,
                record: record.clone(),
                signal: Arc::new(AtomicU8::new(SIGNAL_RUNNING)),
            },
        );
        guard.ready_queue.push_back(id);
        broadcast_locked(
            &mut guard.subscribers,
            DownloadEvent::Enqueued {
                record: record.clone(),
            },
        );
        drop(guard);
        self.ctx.wake.notify_one();
        Ok(record)
    }

    /// Requests pausing an active or queued download job while retaining partial bytes for resume.
    ///
    /// # Errors
    /// Returns [`DownloadError::NotFound`] if `id` does not exist.
    pub fn pause(&self, id: &DownloadId) -> Result<(), DownloadError> {
        let mut guard =
            self.ctx.state.lock().map_err(|_| {
                DownloadError::Io("download manager state lock poisoned".to_owned())
            })?;
        let Some(job) = guard.jobs.get_mut(id) else {
            return Err(DownloadError::NotFound(id.as_str().to_owned()));
        };
        job.signal.store(SIGNAL_PAUSED, Ordering::Release);
        let bytes = job.record.bytes_downloaded;
        if job.record.status == DownloadStatus::Queued {
            job.record.status = DownloadStatus::Paused;
            guard.ready_queue.retain(|queued| queued != id);
            broadcast_locked(
                &mut guard.subscribers,
                DownloadEvent::Paused {
                    id: id.clone(),
                    bytes_downloaded: bytes,
                },
            );
        }
        Ok(())
    }

    /// Resumes a paused download job, re-entering the ready queue for HTTP `Range` resumption.
    ///
    /// # Errors
    /// Returns [`DownloadError::NotFound`] if `id` does not exist.
    pub fn resume(&self, id: &DownloadId) -> Result<(), DownloadError> {
        let mut guard =
            self.ctx.state.lock().map_err(|_| {
                DownloadError::Io("download manager state lock poisoned".to_owned())
            })?;
        let resume_progress = {
            let Some(job) = guard.jobs.get_mut(id) else {
                return Err(DownloadError::NotFound(id.as_str().to_owned()));
            };
            job.signal.store(SIGNAL_RUNNING, Ordering::Release);
            if matches!(job.record.status, DownloadStatus::Paused) {
                job.record.status = DownloadStatus::Queued;
                job.record.error_message = None;
                Some(DownloadProgress {
                    id: id.clone(),
                    status: DownloadStatus::Queued,
                    bytes_downloaded: job.record.bytes_downloaded,
                    total_bytes: job.record.total_bytes,
                    bytes_per_sec: 0,
                    eta_secs: None,
                })
            } else {
                None
            }
        };
        if let Some(progress) = resume_progress {
            guard.ready_queue.push_back(id.clone());
            broadcast_locked(&mut guard.subscribers, DownloadEvent::Progress { progress });
            drop(guard);
            self.ctx.wake.notify_one();
        }
        Ok(())
    }

    /// Cancels a queued, paused, or actively running download and removes partial staging files.
    ///
    /// # Errors
    /// Returns [`DownloadError::NotFound`] if `id` does not exist.
    pub fn cancel(&self, id: &DownloadId) -> Result<(), DownloadError> {
        let mut guard =
            self.ctx.state.lock().map_err(|_| {
                DownloadError::Io("download manager state lock poisoned".to_owned())
            })?;
        let Some(job) = guard.jobs.get_mut(id) else {
            return Err(DownloadError::NotFound(id.as_str().to_owned()));
        };
        job.signal.store(SIGNAL_CANCELLED, Ordering::Release);
        let was_idle = matches!(
            job.record.status,
            DownloadStatus::Queued | DownloadStatus::Paused
        );
        if was_idle {
            let final_path = resolve_target_path(&job.request);
            let _ = fs::remove_file(part_path_for(&final_path));
            job.record.status = DownloadStatus::Cancelled;
            guard.ready_queue.retain(|queued| queued != id);
            broadcast_locked(
                &mut guard.subscribers,
                DownloadEvent::Cancelled { id: id.clone() },
            );
        }
        Ok(())
    }

    /// Retries a failed or cancelled download job from the ready queue.
    ///
    /// # Errors
    /// Returns [`DownloadError::NotFound`] if `id` does not exist.
    pub fn retry(&self, id: &DownloadId) -> Result<(), DownloadError> {
        let mut guard =
            self.ctx.state.lock().map_err(|_| {
                DownloadError::Io("download manager state lock poisoned".to_owned())
            })?;
        let retry_progress = {
            let Some(job) = guard.jobs.get_mut(id) else {
                return Err(DownloadError::NotFound(id.as_str().to_owned()));
            };
            job.signal.store(SIGNAL_RUNNING, Ordering::Release);
            if matches!(
                job.record.status,
                DownloadStatus::Failed | DownloadStatus::Cancelled
            ) {
                job.record.status = DownloadStatus::Queued;
                job.record.error_message = None;
                Some(DownloadProgress {
                    id: id.clone(),
                    status: DownloadStatus::Queued,
                    bytes_downloaded: job.record.bytes_downloaded,
                    total_bytes: job.record.total_bytes,
                    bytes_per_sec: 0,
                    eta_secs: None,
                })
            } else {
                None
            }
        };
        if let Some(progress) = retry_progress {
            guard.ready_queue.push_back(id.clone());
            broadcast_locked(&mut guard.subscribers, DownloadEvent::Progress { progress });
            drop(guard);
            self.ctx.wake.notify_one();
        }
        Ok(())
    }

    /// Returns a snapshot of all tracked download jobs in insertion order.
    #[must_use]
    pub fn jobs(&self) -> Vec<DownloadRecord> {
        let Ok(guard) = self.ctx.state.lock() else {
            return Vec::new();
        };
        guard
            .order
            .iter()
            .filter_map(|id| guard.jobs.get(id).map(|j| j.record.clone()))
            .collect()
    }

    /// Returns a snapshot of a single download job by `id`.
    #[must_use]
    pub fn get(&self, id: &DownloadId) -> Option<DownloadRecord> {
        let guard = self.ctx.state.lock().ok()?;
        guard.jobs.get(id).map(|j| j.record.clone())
    }

    /// Signals all worker threads to shut down cleanly and joins them.
    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.ctx.state.lock() {
            guard.shutdown = true;
            for job in guard.jobs.values() {
                if matches!(
                    job.record.status,
                    DownloadStatus::Downloading | DownloadStatus::Muxing
                ) {
                    job.signal.store(SIGNAL_PAUSED, Ordering::Release);
                }
            }
        }
        self.ctx.wake.notify_all();
        if let Ok(mut workers) = self.workers.lock() {
            for handle in workers.drain(..) {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for DownloadManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_loop(ctx: Arc<WorkerContext>) {
    loop {
        let next_job = {
            let Ok(mut guard) = ctx.state.lock() else {
                return;
            };
            while guard.ready_queue.is_empty() && !guard.shutdown {
                guard = match ctx.wake.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if guard.shutdown {
                return;
            }
            let Some(job_id) = guard.ready_queue.pop_front() else {
                continue;
            };
            let Some(job) = guard.jobs.get_mut(&job_id) else {
                continue;
            };
            if job.signal.load(Ordering::Acquire) != SIGNAL_RUNNING {
                continue;
            }
            job.record.status = DownloadStatus::Downloading;
            job.record.error_message = None;
            let req = job.request.clone();
            let sig = Arc::clone(&job.signal);
            let progress = DownloadProgress {
                id: job_id.clone(),
                status: DownloadStatus::Downloading,
                bytes_downloaded: job.record.bytes_downloaded,
                total_bytes: job.record.total_bytes,
                bytes_per_sec: 0,
                eta_secs: None,
            };
            broadcast_locked(&mut guard.subscribers, DownloadEvent::Progress { progress });
            (job_id, req, sig)
        };

        let (job_id, request, signal) = next_job;
        execute_job(&ctx, &job_id, &request, &signal);
    }
}

fn execute_job(
    ctx: &WorkerContext,
    job_id: &DownloadId,
    request: &DownloadRequest,
    signal: &AtomicU8,
) {
    let final_path = resolve_target_path(request);

    // Captions-only with direct caption URL.
    if request.kind == DownloadKind::SubtitlesOnly
        && let Some(ref caption_url) = request.caption_url
    {
        run_direct_transfer(ctx, job_id, caption_url, &final_path, request, signal);
        return;
    }

    // Separate video + audio streams: download both then mux with ffmpeg.
    if request.kind == DownloadKind::VideoAndAudio
        && let (Some(video_url), Some(audio_url)) = (&request.stream_url, &request.audio_url)
    {
        run_adaptive_mux_download(
            ctx,
            job_id,
            video_url,
            audio_url,
            &final_path,
            request,
            signal,
        );
        return;
    }

    // Single direct progressive or audio-only stream URL.
    if let Some(ref direct_url) = request.stream_url {
        run_direct_transfer(ctx, job_id, direct_url, &final_path, request, signal);
        return;
    }

    // Fallback to managed yt-dlp + ffmpeg runtime pack pipeline.
    let toolchain = DownloaderToolchain::discover(&ctx.config.packs_root, ctx.config.binary_policy);
    let sidecars = SidecarPolicy {
        include_captions: request.caption_url.is_some(),
        include_thumbnail: request.thumbnail_url.is_some(),
    };

    let params = YtDlpRunParams {
        video_id: &request.video_id,
        kind: request.kind,
        quality: request.quality,
        output_path: &final_path,
        sidecars,
        proxy_url: ctx.config.proxy_url.as_deref(),
    };
    let result = run_ytdlp_download(&toolchain, &params, signal, |prog| {
        update_progress(
            ctx,
            job_id,
            DownloadStatus::Downloading,
            prog.downloaded_bytes,
            prog.total_bytes,
            prog.bytes_per_sec,
            prog.eta_secs,
        );
    });

    match result {
        Ok(YtDlpRunOutcome::Completed) => {
            finish_completed(ctx, job_id, &final_path, Vec::new());
        }
        Ok(YtDlpRunOutcome::Paused) => finish_paused(ctx, job_id),
        Ok(YtDlpRunOutcome::Cancelled) => finish_cancelled(ctx, job_id),
        Err(err) => finish_failed(ctx, job_id, err.to_string()),
    }
}

fn run_direct_transfer(
    ctx: &WorkerContext,
    job_id: &DownloadId,
    url: &str,
    final_path: &Path,
    request: &DownloadRequest,
    signal: &AtomicU8,
) {
    let outcome = download_resumable(&ctx.agent, url, final_path, signal, |prog| {
        update_progress(
            ctx,
            job_id,
            DownloadStatus::Downloading,
            prog.bytes_downloaded,
            prog.total_bytes,
            prog.bytes_per_sec,
            prog.eta_secs,
        );
    });

    match outcome {
        Ok(TransferOutcome::Completed {
            final_path: out, ..
        }) => {
            let sidecars = fetch_optional_sidecars(&ctx.agent, request, &out);
            finish_completed(ctx, job_id, &out, sidecars);
        }
        Ok(TransferOutcome::Paused {
            bytes_downloaded,
            total_bytes,
        }) => {
            update_progress(
                ctx,
                job_id,
                DownloadStatus::Paused,
                bytes_downloaded,
                total_bytes,
                0,
                None,
            );
            finish_paused(ctx, job_id);
        }
        Ok(TransferOutcome::Cancelled) => finish_cancelled(ctx, job_id),
        Err(err) => finish_failed(ctx, job_id, err.to_string()),
    }
}

fn run_adaptive_mux_download(
    ctx: &WorkerContext,
    job_id: &DownloadId,
    video_url: &str,
    audio_url: &str,
    final_path: &Path,
    request: &DownloadRequest,
    signal: &AtomicU8,
) {
    let toolchain = DownloaderToolchain::discover(&ctx.config.packs_root, ctx.config.binary_policy);
    if toolchain.ffmpeg_path.is_none() {
        finish_failed(
            ctx,
            job_id,
            DownloadError::RuntimeMissing(
                "ffmpeg runtime pack is required to mux adaptive video and audio".to_owned(),
            )
            .to_string(),
        );
        return;
    }

    let video_temp = with_suffix(final_path, ".video.tmp");
    let audio_temp = with_suffix(final_path, ".audio.tmp");

    let video_res = download_resumable(&ctx.agent, video_url, &video_temp, signal, |prog| {
        update_progress(
            ctx,
            job_id,
            DownloadStatus::Downloading,
            prog.bytes_downloaded,
            prog.total_bytes,
            prog.bytes_per_sec,
            prog.eta_secs,
        );
    });

    let video_bytes = match video_res {
        Ok(TransferOutcome::Completed { total_bytes, .. }) => total_bytes,
        Ok(TransferOutcome::Paused { .. }) => {
            finish_paused(ctx, job_id);
            return;
        }
        Ok(TransferOutcome::Cancelled) => {
            let _ = fs::remove_file(&video_temp);
            let _ = fs::remove_file(&audio_temp);
            finish_cancelled(ctx, job_id);
            return;
        }
        Err(err) => {
            finish_failed(ctx, job_id, err.to_string());
            return;
        }
    };

    let audio_res = download_resumable(&ctx.agent, audio_url, &audio_temp, signal, |prog| {
        update_progress(
            ctx,
            job_id,
            DownloadStatus::Downloading,
            video_bytes.saturating_add(prog.bytes_downloaded),
            prog.total_bytes.map(|t| video_bytes.saturating_add(t)),
            prog.bytes_per_sec,
            prog.eta_secs,
        );
    });

    match audio_res {
        Ok(TransferOutcome::Completed { .. }) => {}
        Ok(TransferOutcome::Paused { .. }) => {
            finish_paused(ctx, job_id);
            return;
        }
        Ok(TransferOutcome::Cancelled) => {
            let _ = fs::remove_file(&video_temp);
            let _ = fs::remove_file(&audio_temp);
            finish_cancelled(ctx, job_id);
            return;
        }
        Err(err) => {
            finish_failed(ctx, job_id, err.to_string());
            return;
        }
    }

    update_status_only(ctx, job_id, DownloadStatus::Muxing);
    let mux_res = mux_video_and_audio(
        toolchain.ffmpeg_path.as_deref(),
        &video_temp,
        &audio_temp,
        final_path,
    );
    let _ = fs::remove_file(&video_temp);
    let _ = fs::remove_file(&audio_temp);

    match mux_res {
        Ok(()) => {
            let sidecars = fetch_optional_sidecars(&ctx.agent, request, final_path);
            finish_completed(ctx, job_id, final_path, sidecars);
        }
        Err(err) => finish_failed(ctx, job_id, err.to_string()),
    }
}

fn fetch_optional_sidecars(
    agent: &ureq::Agent,
    request: &DownloadRequest,
    primary_output: &Path,
) -> Vec<String> {
    let mut written = Vec::new();
    if request.kind != DownloadKind::SubtitlesOnly
        && let Some(ref cap_url) = request.caption_url
    {
        let cap_path = primary_output.with_extension("vtt");
        if let Ok(saved) = download_sidecar_file(agent, cap_url, &cap_path) {
            written.push(saved.to_string_lossy().into_owned());
        }
    }
    if let Some(ref thumb_url) = request.thumbnail_url {
        let ext = if thumb_url.contains(".webp") {
            "webp"
        } else if thumb_url.contains(".png") {
            "png"
        } else {
            "jpg"
        };
        let thumb_path = primary_output.with_extension(ext);
        if let Ok(saved) = download_sidecar_file(agent, thumb_url, &thumb_path) {
            written.push(saved.to_string_lossy().into_owned());
        }
    }
    written
}

fn resolve_target_path(request: &DownloadRequest) -> PathBuf {
    let ext = default_extension_for_kind(request.kind);
    let ctx = FilenameContext {
        video_id: &request.video_id,
        title: &request.title,
        channel_name: request.channel_name.as_deref(),
        kind: request.kind,
        quality: request.quality,
        extension: ext,
    };
    format_output_path(
        &request.output_dir,
        request.filename_template.as_deref(),
        &ctx,
    )
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn update_progress(
    ctx: &WorkerContext,
    id: &DownloadId,
    status: DownloadStatus,
    bytes_downloaded: u64,
    total_bytes: Option<u64>,
    bytes_per_sec: u64,
    eta_secs: Option<u64>,
) {
    let Ok(mut guard) = ctx.state.lock() else {
        return;
    };
    if let Some(job) = guard.jobs.get_mut(id) {
        job.record.status = status;
        job.record.bytes_downloaded = bytes_downloaded;
        job.record.total_bytes = total_bytes;
    }
    let progress = DownloadProgress {
        id: id.clone(),
        status,
        bytes_downloaded,
        total_bytes,
        bytes_per_sec,
        eta_secs,
    };
    broadcast_locked(&mut guard.subscribers, DownloadEvent::Progress { progress });
}

fn update_status_only(ctx: &WorkerContext, id: &DownloadId, status: DownloadStatus) {
    let Ok(mut guard) = ctx.state.lock() else {
        return;
    };
    let progress = if let Some(job) = guard.jobs.get_mut(id) {
        job.record.status = status;
        Some(DownloadProgress {
            id: id.clone(),
            status,
            bytes_downloaded: job.record.bytes_downloaded,
            total_bytes: job.record.total_bytes,
            bytes_per_sec: 0,
            eta_secs: None,
        })
    } else {
        None
    };
    if let Some(progress) = progress {
        broadcast_locked(&mut guard.subscribers, DownloadEvent::Progress { progress });
    }
}

fn finish_completed(
    ctx: &WorkerContext,
    id: &DownloadId,
    output_path: &Path,
    sidecar_paths: Vec<String>,
) {
    let Ok(mut guard) = ctx.state.lock() else {
        return;
    };
    let record = if let Some(job) = guard.jobs.get_mut(id) {
        job.record.status = DownloadStatus::Completed;
        job.record.output_path = Some(output_path.to_string_lossy().into_owned());
        job.record.error_message = None;
        Some(job.record.clone())
    } else {
        None
    };
    if let Some(record) = record {
        broadcast_locked(
            &mut guard.subscribers,
            DownloadEvent::Completed {
                record,
                sidecar_paths,
            },
        );
    }
}

fn finish_paused(ctx: &WorkerContext, id: &DownloadId) {
    let Ok(mut guard) = ctx.state.lock() else {
        return;
    };
    let bytes = if let Some(job) = guard.jobs.get_mut(id) {
        job.record.status = DownloadStatus::Paused;
        job.record.bytes_downloaded
    } else {
        0
    };
    broadcast_locked(
        &mut guard.subscribers,
        DownloadEvent::Paused {
            id: id.clone(),
            bytes_downloaded: bytes,
        },
    );
}

fn finish_cancelled(ctx: &WorkerContext, id: &DownloadId) {
    let Ok(mut guard) = ctx.state.lock() else {
        return;
    };
    if let Some(job) = guard.jobs.get_mut(id) {
        job.record.status = DownloadStatus::Cancelled;
    }
    broadcast_locked(
        &mut guard.subscribers,
        DownloadEvent::Cancelled { id: id.clone() },
    );
}

fn finish_failed(ctx: &WorkerContext, id: &DownloadId, error: String) {
    let Ok(mut guard) = ctx.state.lock() else {
        return;
    };
    if let Some(job) = guard.jobs.get_mut(id) {
        job.record.status = DownloadStatus::Failed;
        job.record.error_message = Some(error.clone());
    }
    broadcast_locked(
        &mut guard.subscribers,
        DownloadEvent::Failed {
            id: id.clone(),
            error,
        },
    );
}

fn broadcast_locked(subscribers: &mut Vec<mpsc::Sender<DownloadEvent>>, event: DownloadEvent) {
    subscribers.retain(|tx| tx.send(event.clone()).is_ok());
}
