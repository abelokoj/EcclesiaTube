//! Ed25519-signed optional runtime pack registry, digest verification, safe archive unpacker,
//! atomic installer with rollback, and binary discovery.
//!
//! Keeps the core desktop installer compact (`<= 20 MB`) while delivering heavy optional runtimes
//! (`libmpv`, `yt-dlp`, `ffmpeg`, `bgutil-pot`, offline transcription, extra fonts) verified
//! strictly against a compiled-in maintainer Ed25519 verifying key.

pub mod archive;
pub mod discovery;
pub mod error;
pub mod installer;
pub mod manifest;
pub mod updater;
pub mod verify;
pub mod whisper;

pub use archive::{
    ExtractLimits, inspect_zip_entries, inspect_zip_entries_with_limits, safe_extract_zip_bytes,
    safe_extract_zip_file,
};
pub use discovery::{
    BinaryOrigin, BinarySearchPolicy, DiscoveredBinary, common_install_dirs, discover_binary,
    discover_binary_with_override, find_binary_in_common_locations, find_binary_in_dir,
    find_binary_in_installed_packs, find_binary_on_path,
};
pub use error::PackError;
pub use installer::{InstalledPackReceipt, PackDownloadProgress, PackManager, TargetCheckPolicy};
pub use manifest::{
    PackCatalog, PackManifest, RuntimeBinary, canonical_manifest_payload, current_target_triple,
    parse_catalog_json, parse_manifest_json, validate_manifest_fields,
};
pub use updater::{
    DEFAULT_GITHUB_RELEASES_API_URL, ReleaseAsset, ReleaseInfo, SemVer, UpdateCheckPolicy,
    UpdateCheckResult, UpdateChecker, compare_semver, parse_github_release_json, parse_semver,
};
pub use verify::{
    MAINTAINER_ED25519_PUBLIC_KEY, decode_signature_b64, maintainer_verifying_key, sha256_file,
    sha256_hex, sha256_reader, verify_archive_digest, verify_ed25519_signature, verify_file_digest,
    verify_manifest_signature,
};
pub use whisper::{
    WhisperModelTier, WhisperStatus, inspect_whisper_pack, parse_vtt_or_srt_to_cues,
    transcribe_media_with_whisper,
};

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use ecclesia_tube_core::{PackId, PackKind};
    use ed25519_dalek::{Signer, SigningKey};
    use sha2::{Digest, Sha256};
    use tempfile::TempDir;
    use zip::write::{SimpleFileOptions, ZipWriter};

    use super::*;

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<PackManager>();
        assert_send_sync::<PackManifest>();
        assert_send_sync::<PackError>();
        assert_send_sync::<DiscoveredBinary>();
    };

    fn ephemeral_test_keypair(label: &str) -> (SigningKey, [u8; 32]) {
        let seed_hash =
            Sha256::digest(format!("ecclesia-tube-ephemeral-test-key:{label}").as_bytes());
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&seed_hash[..32]);
        let signing = SigningKey::from_bytes(&seed);
        let verifying = signing.verifying_key().to_bytes();
        (signing, verifying)
    }

    fn build_zip(entries: &[(&str, &[u8], Option<u32>)]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut buf);
            for (name, content, mode) in entries {
                let mut opts = SimpleFileOptions::default();
                if let Some(m) = mode {
                    opts = opts.unix_permissions(*m);
                }
                writer.start_file(*name, opts).expect("start zip entry");
                writer.write_all(content).expect("write zip content");
            }
            writer.finish().expect("finish zip");
        }
        buf.into_inner()
    }

    fn sign_manifest(mut manifest: PackManifest, signing_key: &SigningKey) -> PackManifest {
        let payload = canonical_manifest_payload(&manifest);
        let sig = signing_key.sign(&payload);
        manifest.signature_b64 = STANDARD.encode(sig.to_bytes());
        manifest
    }

    #[test]
    fn compiled_in_maintainer_key_is_valid_non_rfc_curve_point() {
        let key = maintainer_verifying_key().expect("maintainer key must be valid Curve25519");
        assert_eq!(key.to_bytes(), MAINTAINER_ED25519_PUBLIC_KEY);
        assert_ne!(MAINTAINER_ED25519_PUBLIC_KEY, [0u8; 32]);
        // Must never match RFC 8032 test vector 1 public key (`d75a9801...`).
        assert_ne!(
            &MAINTAINER_ED25519_PUBLIC_KEY[..4],
            &[0xd7, 0x5a, 0x98, 0x01]
        );
    }

    #[test]
    fn digest_verification_accepts_matching_bytes_and_rejects_tampering() {
        let payload = b"ecclesia-tube-pack-payload";
        let expected = sha256_hex(payload);
        assert!(verify_archive_digest(payload, &expected).is_ok());
        assert!(verify_archive_digest(b"tampered", &expected).is_err());
    }

    #[test]
    fn streaming_file_digest_matches_in_memory_sha256() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("blob.bin");
        let data = vec![0x5Au8; 150_000];
        std::fs::write(&path, &data).expect("write blob");

        let expected = sha256_hex(&data);
        let verified_len = verify_file_digest(&path, &expected, Some(data.len() as u64))
            .expect("verify file digest");
        assert_eq!(verified_len, data.len() as u64);

        assert!(matches!(
            verify_file_digest(&path, &expected, Some(data.len() as u64 + 1)),
            Err(PackError::SizeMismatch { .. })
        ));
    }

    #[test]
    fn manifest_signature_rejects_field_tampering_and_wrong_key() {
        let (signing, verifying) = ephemeral_test_keypair("manifest-tamper");
        let archive = build_zip(&[("bin/yt-dlp.exe", b"binary-bytes", Some(0o755))]);
        let manifest = sign_manifest(
            PackManifest {
                id: PackId::try_new("extractor-pack").expect("pack id"),
                kind: PackKind::ExtractorAndDownloads,
                version: "2026.12.0".to_owned(),
                target: current_target_triple().to_owned(),
                download_url: "https://releases.ecclesiasoft.example/extractor.zip".to_owned(),
                sha256_hex: sha256_hex(&archive),
                size_bytes: archive.len() as u64,
                signature_b64: String::new(),
                binaries: vec!["bin/yt-dlp.exe".to_owned()],
                min_app_version: Some("0.1.0".to_owned()),
            },
            &signing,
        );

        // Fails against compiled-in production maintainer key.
        assert!(matches!(
            verify_manifest_signature(&manifest),
            Err(PackError::InvalidSignature)
        ));

        // Succeeds against the ephemeral test verifying key.
        assert!(crate::verify::verify_manifest_signature_with_key(&manifest, &verifying).is_ok());

        // Mutating any signed field invalidates the signature.
        let mut tampered_url = manifest.clone();
        tampered_url.download_url = "https://evil.example/extractor.zip".to_owned();
        assert!(matches!(
            crate::verify::verify_manifest_signature_with_key(&tampered_url, &verifying),
            Err(PackError::InvalidSignature)
        ));

        let mut tampered_size = manifest;
        tampered_size.size_bytes += 1;
        assert!(matches!(
            crate::verify::verify_manifest_signature_with_key(&tampered_size, &verifying),
            Err(PackError::InvalidSignature)
        ));
    }

    #[test]
    fn archive_unpacker_rejects_zip_slip_symlinks_reserved_names_and_bombs() {
        let dir = TempDir::new().expect("tempdir");

        let traversal = build_zip(&[("../outside.txt", b"escape", None)]);
        assert!(matches!(
            inspect_zip_entries(&traversal),
            Err(PackError::UnsafeArchiveEntry(_))
        ));
        assert!(matches!(
            safe_extract_zip_bytes(&traversal, dir.path(), ExtractLimits::default()),
            Err(PackError::UnsafeArchiveEntry(_))
        ));

        let symlink = {
            let mut buf = Cursor::new(Vec::new());
            {
                let mut writer = ZipWriter::new(&mut buf);
                writer
                    .add_symlink("bin/link", "/etc/passwd", SimpleFileOptions::default())
                    .expect("add symlink");
                writer.finish().expect("finish zip");
            }
            buf.into_inner()
        };
        assert!(matches!(
            inspect_zip_entries(&symlink),
            Err(PackError::UnsafeArchiveEntry(_))
        ));

        let reserved = build_zip(&[("bin/CON.txt", b"device", None)]);
        assert!(matches!(
            inspect_zip_entries(&reserved),
            Err(PackError::UnsafeArchiveEntry(_))
        ));

        let bomb = build_zip(&[("payload.bin", &vec![b'A'; 4096], None)]);
        let tight = ExtractLimits {
            max_entries: 4,
            max_total_bytes: 1024,
            max_single_file_bytes: 1024,
        };
        assert!(matches!(
            safe_extract_zip_bytes(&bomb, dir.path(), tight),
            Err(PackError::ArchiveLimitExceeded(_))
        ));
    }

    #[test]
    fn atomic_install_upgrade_discovery_and_uninstall_work_end_to_end() {
        let root = TempDir::new().expect("tempdir");
        let (signing, verifying) = ephemeral_test_keypair("install-e2e");
        let manager = PackManager::new(root.path().to_path_buf()).with_test_key(verifying);

        let ytdlp_name = RuntimeBinary::YtDlp.candidate_filenames()[0];
        let ffmpeg_name = RuntimeBinary::Ffmpeg.candidate_filenames()[0];
        let v1_bytes = build_zip(&[
            (&format!("bin/{ytdlp_name}"), b"yt-dlp-v1", Some(0o755)),
            (&format!("bin/{ffmpeg_name}"), b"ffmpeg-v1", Some(0o755)),
        ]);
        let v1_path = root.path().join("v1.zip");
        std::fs::write(&v1_path, &v1_bytes).expect("write v1 zip");

        let pack_id = PackId::try_new("extractor-downloads").expect("pack id");
        let manifest_v1 = sign_manifest(
            PackManifest {
                id: pack_id.clone(),
                kind: PackKind::ExtractorAndDownloads,
                version: "1.0.0".to_owned(),
                target: current_target_triple().to_owned(),
                download_url: "https://releases.ecclesiasoft.example/v1.zip".to_owned(),
                sha256_hex: sha256_hex(&v1_bytes),
                size_bytes: v1_bytes.len() as u64,
                signature_b64: String::new(),
                binaries: vec![format!("bin/{ytdlp_name}"), format!("bin/{ffmpeg_name}")],
                min_app_version: None,
            },
            &signing,
        );

        let receipt_v1 = manager
            .install_from_archive_file(&manifest_v1, &v1_path)
            .expect("install v1");
        assert_eq!(receipt_v1.version, "1.0.0");
        assert_eq!(receipt_v1.files.len(), 2);

        let found_yt = manager
            .discover_binary(RuntimeBinary::YtDlp, BinarySearchPolicy::PackOnly)
            .expect("discover yt-dlp in pack");
        assert_eq!(found_yt.origin, BinaryOrigin::ManagedPack(pack_id.clone()));
        assert_eq!(
            std::fs::read(&found_yt.path).expect("read yt-dlp"),
            b"yt-dlp-v1"
        );

        // Upgrade atomically to v2.
        let v2_bytes = build_zip(&[(&format!("bin/{ytdlp_name}"), b"yt-dlp-v2", Some(0o755))]);
        let v2_path = root.path().join("v2.zip");
        std::fs::write(&v2_path, &v2_bytes).expect("write v2 zip");
        let manifest_v2 = sign_manifest(
            PackManifest {
                version: "2.0.0".to_owned(),
                download_url: "https://releases.ecclesiasoft.example/v2.zip".to_owned(),
                sha256_hex: sha256_hex(&v2_bytes),
                size_bytes: v2_bytes.len() as u64,
                binaries: vec![format!("bin/{ytdlp_name}")],
                ..manifest_v1
            },
            &signing,
        );

        let receipt_v2 = manager
            .install_from_archive_file(&manifest_v2, &v2_path)
            .expect("upgrade to v2");
        assert_eq!(receipt_v2.version, "2.0.0");
        assert_eq!(
            std::fs::read(&found_yt.path).expect("read upgraded yt-dlp"),
            b"yt-dlp-v2"
        );
        assert_eq!(manager.list_installed().expect("list").len(), 1);

        manager.uninstall(&pack_id).expect("uninstall");
        assert!(manager.get_installed(&pack_id).expect("get").is_none());
        assert!(
            manager
                .discover_binary(RuntimeBinary::YtDlp, BinarySearchPolicy::PackOnly)
                .is_none()
        );
    }

    #[test]
    fn download_and_install_verifies_loopback_stream_and_reports_progress() {
        let root = TempDir::new().expect("tempdir");
        let (signing, verifying) = ephemeral_test_keypair("loopback-dl");
        let manager = PackManager::new(root.path().to_path_buf())
            .with_test_key(verifying)
            .allow_loopback_http_for_tests();

        let libmpv_name = RuntimeBinary::Libmpv.candidate_filenames()[0];
        let zip_bytes = build_zip(&[(libmpv_name, b"fake-libmpv-binary-bytes", None)]);
        let body = zip_bytes.clone();

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut req = [0u8; 1024];
            let _ = stream.read(&mut req);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(header.as_bytes()).expect("write header");
            stream.write_all(&body).expect("write body");
            stream.flush().expect("flush");
        });

        let manifest = sign_manifest(
            PackManifest {
                id: PackId::try_new("libmpv-runtime").expect("pack id"),
                kind: PackKind::LibmpvRuntime,
                version: "0.42.0".to_owned(),
                target: current_target_triple().to_owned(),
                download_url: format!("http://{addr}/libmpv.zip"),
                sha256_hex: sha256_hex(&zip_bytes),
                size_bytes: zip_bytes.len() as u64,
                signature_b64: String::new(),
                binaries: vec![libmpv_name.to_owned()],
                min_app_version: None,
            },
            &signing,
        );

        let agent = ureq::Agent::new_with_defaults();
        let mut progress_events = Vec::new();
        let receipt = manager
            .download_and_install(
                &manifest,
                &agent,
                Some(&mut |ev| progress_events.push(ev.bytes_downloaded)),
            )
            .expect("download and install");

        server.join().expect("server thread");
        assert_eq!(receipt.version, "0.42.0");
        assert_eq!(
            progress_events.last().copied(),
            Some(zip_bytes.len() as u64)
        );
        assert!(
            manager
                .discover_binary(RuntimeBinary::Libmpv, BinarySearchPolicy::PackOnly)
                .is_some()
        );
    }

    #[test]
    fn production_manager_rejects_plain_http_download_urls() {
        let root = TempDir::new().expect("tempdir");
        let (signing, verifying) = ephemeral_test_keypair("reject-http");
        let manager = PackManager::new(root.path().to_path_buf()).with_test_key(verifying);
        let zip_bytes = build_zip(&[("tool.bin", b"1234", None)]);
        let manifest = sign_manifest(
            PackManifest {
                id: PackId::try_new("insecure-pack").expect("id"),
                kind: PackKind::ExtraFonts,
                version: "1.0.0".to_owned(),
                target: current_target_triple().to_owned(),
                download_url: "http://example.com/pack.zip".to_owned(),
                sha256_hex: sha256_hex(&zip_bytes),
                size_bytes: zip_bytes.len() as u64,
                signature_b64: String::new(),
                binaries: Vec::new(),
                min_app_version: None,
            },
            &signing,
        );
        let agent = ureq::Agent::new_with_defaults();
        assert!(matches!(
            manager.download_and_install(&manifest, &agent, None),
            Err(PackError::InsecureUrl(_))
        ));
    }

    #[test]
    fn explicit_override_and_common_libmpv_install_dirs_work() {
        let dir = TempDir::new().expect("tempdir");
        let dll_name = RuntimeBinary::Libmpv.candidate_filenames()[0];
        let fake_dll = dir.path().join(dll_name);
        std::fs::write(&fake_dll, b"fake-libmpv").expect("write fake dll");

        // Direct file override wins immediately.
        let found_file = discover_binary_with_override(
            Some(&fake_dll),
            dir.path(),
            RuntimeBinary::Libmpv,
            BinarySearchPolicy::PackOnly,
        )
        .expect("discover explicit file");
        assert_eq!(found_file.origin, BinaryOrigin::ExplicitOverride);
        assert_eq!(found_file.path, fake_dll);

        // Directory override locates candidate filename inside the folder.
        let found_dir = discover_binary_with_override(
            Some(dir.path()),
            dir.path(),
            RuntimeBinary::Libmpv,
            BinarySearchPolicy::PackOnly,
        )
        .expect("discover explicit dir");
        assert_eq!(found_dir.origin, BinaryOrigin::ExplicitOverride);
        assert_eq!(found_dir.path, fake_dll);

        let common = common_install_dirs(RuntimeBinary::Libmpv);
        assert!(
            !common.is_empty(),
            "libmpv common install directories must be populated"
        );
        #[cfg(target_os = "windows")]
        {
            let joined: Vec<String> = common
                .iter()
                .map(|p| p.to_string_lossy().to_ascii_lowercase())
                .collect();
            assert!(joined.iter().any(|p| p.ends_with("\\mpv")));
            assert!(joined.iter().any(|p| p.ends_with("\\namida")));
            assert!(joined.iter().any(|p| p.ends_with("\\appflowy")));
            assert!(joined.iter().any(|p| p.ends_with("\\implay")));
            assert!(joined.iter().any(|p| p.ends_with("\\svp 4")));
            assert!(joined.iter().any(|p| p.contains("chocolatey\\lib\\mpv")));
        }
    }

    #[test]
    fn update_checker_is_disabled_by_default_and_compares_semver_releases_over_loopback() {
        assert_eq!(UpdateCheckPolicy::default(), UpdateCheckPolicy::Disabled);

        let v_alpha = parse_semver("v1.0.0-alpha.1").expect("alpha");
        let v_beta = parse_semver("1.0.0-beta.2").expect("beta");
        let v_rc = parse_semver("1.0.0-rc.1").expect("rc");
        let v_stable = parse_semver("1.0.0").expect("stable");
        let v_next = parse_semver("v1.1.0+build42").expect("next");
        assert!(v_alpha < v_beta);
        assert!(v_beta < v_rc);
        assert!(v_rc < v_stable);
        assert!(v_stable < v_next);

        // Disabled policy performs zero network I/O.
        let disabled = UpdateChecker::with_endpoint_and_agent(
            "http://127.0.0.1:1/unreachable",
            UpdateCheckPolicy::Disabled,
            ureq::Agent::new_with_defaults(),
        );
        assert_eq!(
            disabled.check_for_update("0.1.0").expect("disabled"),
            UpdateCheckResult::Disabled
        );

        // Loopback GitHub Releases API response detects newer stable release.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("addr");
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut s, _) = listener.accept().expect("accept");
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let body = serde_json::json!({
                    "tag_name": "v0.3.0",
                    "name": "Ecclesia Tube 0.3.0",
                    "body": "Instant seek and full parity release",
                    "html_url": "https://github.com/abelokoj/EcclesiaTube/releases/tag/v0.3.0",
                    "published_at": "2026-12-24T12:00:00Z",
                    "prerelease": false,
                    "draft": false,
                    "assets": [{
                        "name": "EcclesiaTube-0.3.0-x86_64.msi",
                        "browser_download_url": "https://github.com/abelokoj/EcclesiaTube/releases/download/v0.3.0/EcclesiaTube-0.3.0-x86_64.msi",
                        "size": 12582912,
                        "content_type": "application/octet-stream"
                    }]
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });

        let checker = UpdateChecker::with_endpoint_and_agent(
            format!("http://{addr}/releases/latest"),
            UpdateCheckPolicy::Enabled,
            ureq::Agent::new_with_defaults(),
        );
        match checker.check_for_update("0.1.0").expect("update available") {
            UpdateCheckResult::UpdateAvailable { current, release } => {
                assert_eq!(current.to_string(), "0.1.0");
                assert_eq!(release.version.to_string(), "0.3.0");
                assert_eq!(release.assets.len(), 1);
            }
            other => panic!("expected UpdateAvailable, got {other:?}"),
        }
        assert!(matches!(
            checker.check_for_update("0.3.0").expect("up to date"),
            UpdateCheckResult::UpToDate { .. }
        ));
        server.join().expect("server");
    }
}
