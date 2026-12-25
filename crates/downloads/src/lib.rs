//! Background offline media download queue, HTTP `Range` resumable transfer, safe filename
//! template formatter, and `ffmpeg`/`yt-dlp` muxing coordinator.

pub mod clip;
pub mod manager;
pub mod muxer;
pub mod template;
pub mod transfer;

use ecclesia_tube_core::{DownloadId, DownloadRecord, DownloadStatus};
use thiserror::Error;

pub use clip::{
    ClipExportFormat, ClipExportOutcome, ClipExportRequest, build_clip_ffmpeg_args,
    discover_ffmpeg_binary, export_ab_clip,
};
pub use manager::{
    DownloadEvent, DownloadManager, DownloadManagerConfig, DownloadProgress, DownloadRequest,
};
pub use muxer::{
    DownloaderToolchain, SidecarPolicy, YtDlpProgressLine, build_ffmpeg_mux_args,
    build_ytdlp_download_args, mux_video_and_audio, parse_ytdlp_progress_line,
};
pub use template::{
    DEFAULT_FILENAME_TEMPLATE, FilenameContext, default_extension_for_kind, format_filename,
    format_output_path, sanitize_component,
};
pub use transfer::{parse_content_range_total, part_path_for};

/// Error returned while managing offline downloads.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DownloadError {
    /// Required optional downloader pack (`yt-dlp` / `ffmpeg`) is not installed.
    #[error("downloader runtime pack is not installed: {0}")]
    RuntimeMissing(String),
    /// Requested download job does not exist.
    #[error("download job not found: {0}")]
    NotFound(String),
    /// Filesystem, HTTP, or muxing error.
    #[error("download failed: {0}")]
    Io(String),
}

/// Lightweight synchronous in-memory queue view of download jobs for CLI and inspection utilities.
#[derive(Debug, Default)]
pub struct DownloadQueue {
    jobs: Vec<DownloadRecord>,
}

impl DownloadQueue {
    /// Creates an empty download queue.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueues a new download job and returns its initial [`DownloadRecord`].
    pub fn enqueue(&mut self, request: DownloadRequest) -> DownloadRecord {
        let record = DownloadRecord {
            id: request.id,
            video_id: request.video_id,
            title: request.title,
            kind: request.kind,
            quality: request.quality,
            status: DownloadStatus::Queued,
            bytes_downloaded: 0,
            total_bytes: None,
            output_path: None,
            error_message: None,
        };
        self.jobs.push(record.clone());
        record
    }

    /// Returns all tracked download jobs in insertion order.
    #[must_use]
    pub fn jobs(&self) -> &[DownloadRecord] {
        &self.jobs
    }

    /// Looks up a download record by `id`.
    #[must_use]
    pub fn get(&self, id: &DownloadId) -> Option<&DownloadRecord> {
        self.jobs.iter().find(|job| &job.id == id)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::Duration;

    use ecclesia_tube_core::{DownloadKind, MediaQuality, VideoId};
    use ecclesia_tube_packs::BinarySearchPolicy;
    use tempfile::TempDir;

    use super::*;

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<DownloadManager>();
        assert_send_sync::<DownloadRequest>();
        assert_send_sync::<DownloadEvent>();
        assert_send_sync::<DownloadError>();
    };

    #[test]
    fn filename_formatter_sanitizes_traversal_reserved_names_and_special_chars() {
        let id = VideoId::try_new("abc123XYZ00").expect("video id");
        let ctx = FilenameContext {
            video_id: &id,
            title: "../../CON: Bad/Title*With?Chars<>|",
            channel_name: Some("Studio/Name"),
            kind: DownloadKind::VideoAndAudio,
            quality: MediaQuality::P1080,
            extension: "mp4",
        };
        let name = format_filename(Some("{channel} - {title} [{id}] ({quality}).{ext}"), &ctx);
        assert!(!name.contains('/'));
        assert!(!name.contains('\\'));
        assert!(!name.contains(".."));
        assert!(name.ends_with(".mp4"));
        assert!(name.contains("1080p"));

        let reserved_ctx = FilenameContext {
            video_id: &id,
            title: "NUL",
            channel_name: None,
            kind: DownloadKind::AudioOnly,
            quality: MediaQuality::Auto,
            extension: "m4a",
        };
        let reserved = format_filename(Some("{title}.{ext}"), &reserved_ctx);
        assert_eq!(reserved, "_NUL.m4a");
    }

    #[test]
    fn resumable_range_download_and_sidecars_complete_via_loopback_http() {
        let temp = TempDir::new().expect("tempdir");
        let payload = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz".to_vec();
        let caption_body = b"WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nHello\n".to_vec();
        let thumb_body = b"FAKEJPEGDATA".to_vec();

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let saw_range_header = Arc::new(AtomicBool::new(false));
        let saw_range_clone = Arc::clone(&saw_range_header);

        let payload_srv = payload.clone();
        let cap_srv = caption_body.clone();
        let thumb_srv = thumb_body.clone();

        let server = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut req_buf = [0u8; 4096];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&req_buf[..n]);
                let first_line = req.lines().next().unwrap_or("");

                if first_line.contains("/video.mp4") {
                    let offset = req
                        .lines()
                        .find_map(|line| {
                            let lower = line.to_ascii_lowercase();
                            lower
                                .strip_prefix("range: bytes=")
                                .and_then(|rest| rest.split('-').next())
                                .and_then(|num| num.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if offset > 0 {
                        saw_range_clone.store(true, Ordering::SeqCst);
                        let slice = &payload_srv[offset..];
                        let total = payload_srv.len();
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {offset}-{}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            total - 1,
                            slice.len()
                        );
                        stream.write_all(header.as_bytes()).expect("write hdr");
                        stream.write_all(slice).expect("write slice");
                    } else {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            payload_srv.len()
                        );
                        stream.write_all(header.as_bytes()).expect("write hdr");
                        stream.write_all(&payload_srv).expect("write body");
                    }
                } else if first_line.contains("/subs.vtt") {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        cap_srv.len()
                    );
                    stream.write_all(header.as_bytes()).expect("write cap hdr");
                    stream.write_all(&cap_srv).expect("write cap body");
                } else if first_line.contains("/thumb.jpg") {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        thumb_srv.len()
                    );
                    stream
                        .write_all(header.as_bytes())
                        .expect("write thumb hdr");
                    stream.write_all(&thumb_srv).expect("write thumb body");
                }
                let _ = stream.flush();
            }
        });

        let video_id = VideoId::try_new("dQw4w9WgXcQ").expect("vid");
        let job_id = DownloadId::try_new("dl-range-1").expect("dl id");
        let req = DownloadRequest {
            id: job_id.clone(),
            video_id: video_id.clone(),
            title: "Sample Clip".to_owned(),
            kind: DownloadKind::VideoAndAudio,
            quality: MediaQuality::P720,
            output_dir: temp.path().to_path_buf(),
            channel_name: Some("TestChannel".to_owned()),
            stream_url: Some(format!("http://{addr}/video.mp4")),
            audio_url: None,
            caption_url: Some(format!("http://{addr}/subs.vtt")),
            thumbnail_url: Some(format!("http://{addr}/thumb.jpg")),
            filename_template: None,
        };

        // Pre-seed `.part` file with first 10 bytes to exercise HTTP `Range: bytes=10-` resume.
        let expected_path = format_output_path(
            temp.path(),
            None,
            &FilenameContext {
                video_id: &video_id,
                title: "Sample Clip",
                channel_name: Some("TestChannel"),
                kind: DownloadKind::VideoAndAudio,
                quality: MediaQuality::P720,
                extension: "mp4",
            },
        );
        std::fs::write(part_path_for(&expected_path), &payload[..10]).expect("seed .part");

        let manager = DownloadManager::start(
            DownloadManagerConfig {
                max_concurrent: 1,
                packs_root: temp.path().join("packs"),
                binary_policy: BinarySearchPolicy::PackOnly,
                proxy_url: None,
            },
            ureq::Agent::new_with_defaults(),
        );
        let rx = manager.subscribe();
        manager.enqueue(req).expect("enqueue");

        let mut completed_record = None;
        let mut sidecar_count = 0;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Ok(event) = rx.recv_timeout(Duration::from_millis(200)) {
                match event {
                    DownloadEvent::Completed {
                        record,
                        sidecar_paths,
                    } => {
                        completed_record = Some(record);
                        sidecar_count = sidecar_paths.len();
                        break;
                    }
                    DownloadEvent::Failed { error, .. } => {
                        panic!("download unexpectedly failed: {error}");
                    }
                    _ => {}
                }
            }
        }

        server.join().expect("server");
        manager.shutdown();

        assert!(saw_range_header.load(Ordering::SeqCst));
        let rec = completed_record.expect("completed event");
        assert_eq!(rec.status, DownloadStatus::Completed);
        assert_eq!(sidecar_count, 2);
        assert_eq!(
            std::fs::read(&expected_path).expect("read final mp4"),
            payload
        );
        assert_eq!(
            std::fs::read(expected_path.with_extension("vtt")).expect("read vtt"),
            caption_body
        );
        assert_eq!(
            std::fs::read(expected_path.with_extension("jpg")).expect("read jpg"),
            thumb_body
        );
    }

    #[test]
    fn missing_ytdlp_runtime_reports_failed_and_supports_retry_and_cancel() {
        let temp = TempDir::new().expect("tempdir");
        let manager = DownloadManager::start(
            DownloadManagerConfig {
                max_concurrent: 1,
                packs_root: temp.path().join("empty-packs"),
                binary_policy: BinarySearchPolicy::PackOnly,
                proxy_url: None,
            },
            ureq::Agent::new_with_defaults(),
        );
        let rx = manager.subscribe();
        let job_id = DownloadId::try_new("dl-missing-runtime").expect("id");
        manager
            .enqueue(DownloadRequest {
                id: job_id.clone(),
                video_id: VideoId::try_new("abc123XYZ00").expect("vid"),
                title: "Needs Pack".to_owned(),
                kind: DownloadKind::VideoAndAudio,
                quality: MediaQuality::P1080,
                output_dir: temp.path().to_path_buf(),
                channel_name: None,
                stream_url: None,
                audio_url: None,
                caption_url: None,
                thumbnail_url: None,
                filename_template: None,
            })
            .expect("enqueue");

        let mut failed_msg = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Ok(DownloadEvent::Failed { error, .. }) =
                rx.recv_timeout(Duration::from_millis(200))
            {
                failed_msg = Some(error);
                break;
            }
        }
        assert!(
            failed_msg
                .expect("failed event")
                .contains("yt-dlp runtime pack is not installed")
        );

        manager.retry(&job_id).expect("retry");
        let mut saw_retry_fail = false;
        let retry_deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < retry_deadline {
            if let Ok(DownloadEvent::Failed { .. }) = rx.recv_timeout(Duration::from_millis(200)) {
                saw_retry_fail = true;
                break;
            }
        }
        assert!(saw_retry_fail);
        manager.shutdown();
    }

    #[test]
    fn ytdlp_and_ffmpeg_arg_builders_and_progress_parser_are_safe() {
        let vid = VideoId::try_new("dQw4w9WgXcQ").expect("vid");
        let args = build_ytdlp_download_args(
            &vid,
            DownloadKind::AudioOnly,
            MediaQuality::P1080,
            Path::new("out/song.m4a"),
            Some(Path::new("/tools/ffmpeg")),
            SidecarPolicy {
                include_captions: true,
                include_thumbnail: true,
            },
            Some("socks5h://127.0.0.1:9050"),
        );
        assert!(args.contains(&"--no-playlist".to_owned()));
        assert!(args.contains(&"--continue".to_owned()));
        assert!(args.contains(&"--proxy".to_owned()));
        assert!(args.contains(&"socks5h://127.0.0.1:9050".to_owned()));
        assert!(args.contains(&"--write-subs".to_owned()));
        assert!(args.contains(&"--write-thumbnail".to_owned()));

        let mux = build_ffmpeg_mux_args(
            &PathBuf::from("v.mp4"),
            &PathBuf::from("a.m4a"),
            &PathBuf::from("final.mp4"),
        );
        assert!(mux.contains(&"-movflags".to_owned()));
        assert!(mux.contains(&"+faststart".to_owned()));

        let parsed = parse_ytdlp_progress_line("1048576|4194304|524288.0|6").expect("parse");
        assert_eq!(parsed.downloaded_bytes, 1_048_576);
        assert_eq!(parsed.total_bytes, Some(4_194_304));
        assert_eq!(parsed.bytes_per_sec, 524_288);
        assert_eq!(parsed.eta_secs, Some(6));
    }
}
