//! Resumable HTTP `Range` byte transfer engine with pause/cancel checks and sidecar fetches.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use crate::DownloadError;

/// Streaming buffer chunk size (32 KiB) balancing throughput and rapid pause/cancel responsiveness.
const TRANSFER_CHUNK_BYTES: usize = 32 * 1024;

/// Minimum elapsed interval between progress notifications to avoid flooding UI listeners.
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(80);

/// Atomic per-job cooperative signal polled during active network transfers.
pub(crate) const SIGNAL_RUNNING: u8 = 0;
pub(crate) const SIGNAL_PAUSED: u8 = 1;
pub(crate) const SIGNAL_CANCELLED: u8 = 2;

/// Outcome of a cooperative resumable HTTP file download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TransferOutcome {
    /// Download finished and the finalized file is located at `final_path`.
    Completed {
        final_path: PathBuf,
        total_bytes: u64,
    },
    /// Download paused cleanly with partial bytes retained on disk for future HTTP `Range` resume.
    Paused {
        bytes_downloaded: u64,
        total_bytes: Option<u64>,
    },
    /// Download cancelled and temporary `.part` file removed.
    Cancelled,
}

/// Progress snapshot emitted while streaming bytes over HTTP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TransferProgress {
    pub(crate) bytes_downloaded: u64,
    pub(crate) total_bytes: Option<u64>,
    pub(crate) bytes_per_sec: u64,
    pub(crate) eta_secs: Option<u64>,
}

/// Returns the temporary `.part` path corresponding to `final_path`.
#[must_use]
pub fn part_path_for(final_path: &Path) -> PathBuf {
    let mut os = final_path.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

/// Downloads `url` to `final_path` using a `.part` staging file and HTTP `Range` resumption when
/// partial bytes already exist on disk.
pub(crate) fn download_resumable(
    agent: &ureq::Agent,
    url: &str,
    final_path: &Path,
    signal: &AtomicU8,
    mut on_progress: impl FnMut(TransferProgress),
) -> Result<TransferOutcome, DownloadError> {
    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent).map_err(|e| DownloadError::Io(e.to_string()))?;
    }

    let part_path = part_path_for(final_path);
    let existing_len = fs::metadata(&part_path).map_or(0, |meta| meta.len());

    let mut req = agent.get(url);
    if existing_len > 0 {
        req = req.header("Range", &format!("bytes={existing_len}-"));
    }

    let mut response = match req.call() {
        Ok(resp) => resp,
        Err(ureq::Error::StatusCode(416)) if existing_len > 0 => {
            // Local partial file exceeds or equals server length; restart cleanly from byte 0.
            let _ = fs::remove_file(&part_path);
            agent
                .get(url)
                .call()
                .map_err(|err| DownloadError::Io(format!("http restart failed: {err}")))?
        }
        Err(err) => return Err(DownloadError::Io(format!("http download failed: {err}"))),
    };

    let status = response.status().as_u16();
    let (resumed_offset, total_bytes) = if status == 206 && existing_len > 0 {
        let total = parse_content_range_total(
            response
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok()),
        )
        .or_else(|| {
            response
                .body()
                .content_length()
                .map(|rem| existing_len.saturating_add(rem))
        });
        (existing_len, total)
    } else {
        (0, response.body().content_length())
    };

    let mut file = if resumed_offset > 0 {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&part_path)
            .map_err(|e| DownloadError::Io(e.to_string()))?
    } else {
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&part_path)
            .map_err(|e| DownloadError::Io(e.to_string()))?
    };

    let mut reader = response.body_mut().as_reader();
    let mut buf = [0u8; TRANSFER_CHUNK_BYTES];
    let mut downloaded = resumed_offset;
    let started = Instant::now();
    let mut session_bytes: u64 = 0;
    let mut last_emit = Instant::now();

    on_progress(TransferProgress {
        bytes_downloaded: downloaded,
        total_bytes,
        bytes_per_sec: 0,
        eta_secs: None,
    });

    loop {
        match signal.load(Ordering::Acquire) {
            SIGNAL_PAUSED => {
                let _ = file.flush();
                return Ok(TransferOutcome::Paused {
                    bytes_downloaded: downloaded,
                    total_bytes,
                });
            }
            SIGNAL_CANCELLED => {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return Ok(TransferOutcome::Cancelled);
            }
            _ => {}
        }

        let read = reader
            .read(&mut buf)
            .map_err(|e| DownloadError::Io(format!("stream read error: {e}")))?;
        if read == 0 {
            break;
        }
        file.write_all(&buf[..read])
            .map_err(|e| DownloadError::Io(format!("file write error: {e}")))?;

        downloaded = downloaded.saturating_add(read as u64);
        session_bytes = session_bytes.saturating_add(read as u64);

        if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
            let speed = compute_speed(session_bytes, started.elapsed());
            let eta = compute_eta(downloaded, total_bytes, speed);
            on_progress(TransferProgress {
                bytes_downloaded: downloaded,
                total_bytes,
                bytes_per_sec: speed,
                eta_secs: eta,
            });
            last_emit = Instant::now();
        }
    }

    file.flush()
        .map_err(|e| DownloadError::Io(format!("file flush error: {e}")))?;
    drop(file);

    if final_path.exists() {
        let _ = fs::remove_file(final_path);
    }
    fs::rename(&part_path, final_path)
        .map_err(|e| DownloadError::Io(format!("finalize rename failed: {e}")))?;

    let final_speed = compute_speed(session_bytes, started.elapsed());
    on_progress(TransferProgress {
        bytes_downloaded: downloaded,
        total_bytes: total_bytes.or(Some(downloaded)),
        bytes_per_sec: final_speed,
        eta_secs: Some(0),
    });

    Ok(TransferOutcome::Completed {
        final_path: final_path.to_path_buf(),
        total_bytes: downloaded,
    })
}

/// Downloads a small sidecar asset (captions or thumbnail) to `dest_path`.
pub(crate) fn download_sidecar_file(
    agent: &ureq::Agent,
    url: &str,
    dest_path: &Path,
) -> Result<PathBuf, DownloadError> {
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent).map_err(|e| DownloadError::Io(e.to_string()))?;
    }
    let mut response = agent
        .get(url)
        .call()
        .map_err(|err| DownloadError::Io(format!("sidecar fetch failed: {err}")))?;
    let mut reader = response.body_mut().as_reader();
    let mut file = fs::File::create(dest_path).map_err(|e| DownloadError::Io(e.to_string()))?;
    std::io::copy(&mut reader, &mut file)
        .map_err(|e| DownloadError::Io(format!("sidecar write failed: {e}")))?;
    file.flush().map_err(|e| DownloadError::Io(e.to_string()))?;
    Ok(dest_path.to_path_buf())
}

/// Parses the total entity length from an HTTP `Content-Range: bytes start-end/total` header.
#[must_use]
pub fn parse_content_range_total(header_value: Option<&str>) -> Option<u64> {
    let raw = header_value?.trim();
    let (_, total_str) = raw.split_once('/')?;
    if total_str == "*" {
        return None;
    }
    total_str.trim().parse::<u64>().ok()
}

fn compute_speed(bytes: u64, elapsed: Duration) -> u64 {
    let secs = elapsed.as_secs_f64();
    if secs <= 0.001 {
        return bytes;
    }
    (bytes as f64 / secs) as u64
}

fn compute_eta(downloaded: u64, total: Option<u64>, speed_bps: u64) -> Option<u64> {
    let total_bytes = total?;
    if speed_bps == 0 {
        return None;
    }
    let remaining = total_bytes.saturating_sub(downloaded);
    Some(remaining / speed_bps)
}
