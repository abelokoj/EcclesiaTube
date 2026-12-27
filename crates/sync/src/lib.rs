//! Optional zero-knowledge CRDT multi-device sync engine (ECSP v1 authenticated encryption,
//! deterministic delta/CRDT merge across profiles, folders, subscriptions, playlists, watch
//! history, and non-sensitive settings, plus local folder, WebDAV, and LAN peer transports).

pub mod crdt;
pub mod crypto;
pub mod transport;

use std::path::PathBuf;

use ecclesia_tube_core::SyncTransportKind;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use crdt::{
    LogicalClock, LwwRecord, MergeSummary, SyncState, SyncedPlaylist, SyncedSubscription,
    VersionStamp, is_sensitive_or_local_setting_key,
};
pub use crypto::{
    ECSP_PROTOCOL_VERSION, ECSP_WIRE_MAGIC, KdfProfile, open_envelope, seal_envelope,
    seal_envelope_with_profile,
};
pub use transport::{
    LanPeerListener, LanPeerTransport, LocalFolderTransport, RemoteEnvelopeRef, SyncTransport,
    WebDavCredentials, WebDavTransport,
};

/// Configuration for optional encrypted multi-device sync.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SyncConfig {
    /// Selected sync transport (`Disabled` by default).
    pub transport: SyncTransportKind,
    /// Local or mounted directory used when `transport == SyncTransportKind::LocalFolder`.
    pub folder_path: Option<PathBuf>,
    /// Remote WebDAV endpoint URL used when `transport == SyncTransportKind::WebDav`.
    pub webdav_url: Option<String>,
    /// Human-readable device label included inside encrypted peer envelopes.
    pub device_name: String,
}

/// Encrypted CRDT delta envelope exchanged across devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncEnvelope {
    /// Envelope wire protocol version (`1` for ECSP v1).
    pub protocol_version: u16,
    /// Monotonic logical clock of the emitting peer.
    pub lamport_clock: u64,
    /// Nonce bytes for authenticated encryption.
    pub nonce: Vec<u8>,
    /// Authenticated ciphertext containing KDF metadata, encrypted CRDT state, and MAC tag.
    pub ciphertext: Vec<u8>,
}

/// Observable status of the sync coordinator.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SyncStatus {
    /// Active transport mode.
    pub transport: SyncTransportKind,
    /// Last successful sync timestamp in Unix epoch seconds.
    pub last_synced_unix: Option<i64>,
    /// Pending local delta count awaiting push.
    pub pending_deltas: usize,
}

/// Error returned during encrypted CRDT sync operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum SyncError {
    /// Sync is disabled in configuration.
    #[error("sync is disabled")]
    Disabled,
    /// Configured transport is missing required settings.
    #[error("invalid sync configuration: {0}")]
    InvalidConfig(String),
    /// Envelope authentication tag or decryption failed.
    #[error("encrypted sync envelope authentication failed")]
    AuthenticationFailed,
    /// Underlying transport or I/O failure.
    #[error("sync transport error: {0}")]
    Transport(String),
    /// Attempted to place a parental secret or machine-local setting key into sync state.
    #[error("sensitive or local-only setting key cannot be synced: {0}")]
    SensitiveKeyBlocked(String),
    /// Cryptographic primitive initialization or KDF failure.
    #[error("sync cryptography error: {0}")]
    Crypto(String),
    /// Canonical JSON serialization or deserialization failure.
    #[error("sync payload serialization error: {0}")]
    Serialization(String),
}

/// Coordinator managing local-first encrypted CRDT sync state and transport exchanges.
#[derive(Debug, Clone)]
pub struct SyncCoordinator {
    config: SyncConfig,
    status: SyncStatus,
    kdf_profile: KdfProfile,
}

impl SyncCoordinator {
    /// Creates a new coordinator from `config` using [`KdfProfile::Standard`].
    #[must_use]
    pub fn new(config: SyncConfig) -> Self {
        let transport = config.transport;
        Self {
            config,
            status: SyncStatus {
                transport,
                last_synced_unix: None,
                pending_deltas: 0,
            },
            kdf_profile: KdfProfile::Standard,
        }
    }

    /// Configures the Argon2id [`KdfProfile`] used when sealing outbound envelopes.
    #[must_use]
    pub const fn with_kdf_profile(mut self, profile: KdfProfile) -> Self {
        self.kdf_profile = profile;
        self
    }

    /// Returns the active [`SyncConfig`].
    #[must_use]
    pub fn config(&self) -> &SyncConfig {
        &self.config
    }

    /// Returns the latest [`SyncStatus`].
    #[must_use]
    pub fn status(&self) -> &SyncStatus {
        &self.status
    }

    /// Increments the count of local changes awaiting an outbound sync push.
    pub fn mark_pending_delta(&mut self) {
        self.status.pending_deltas = self.status.pending_deltas.saturating_add(1);
    }

    /// Encrypts and pushes `state` (or delta) over `transport`, updating sync status on success.
    ///
    /// # Errors
    /// Returns [`SyncError::Disabled`] when sync is disabled, or crypto/transport errors.
    pub fn push_state(
        &mut self,
        transport: &dyn SyncTransport,
        state: &SyncState,
        passphrase: &str,
        now_unix: i64,
    ) -> Result<String, SyncError> {
        if matches!(self.config.transport, SyncTransportKind::Disabled) {
            return Err(SyncError::Disabled);
        }
        let device_id = if self.config.device_name.trim().is_empty() {
            "device"
        } else {
            self.config.device_name.trim()
        };
        let envelope =
            seal_envelope_with_profile(state, passphrase, state.max_lamport(), self.kdf_profile)?;
        let remote_id = transport.push_envelope(device_id, &envelope)?;
        self.status.last_synced_unix = Some(now_unix);
        self.status.pending_deltas = 0;
        Ok(remote_id)
    }

    /// Fetches all remote envelopes from `transport`, authenticates and decrypts each with
    /// `passphrase`, and deterministically merges them into `local_state`.
    ///
    /// # Errors
    /// Returns [`SyncError::Disabled`] when sync is disabled, or authentication/transport errors.
    pub fn pull_and_merge(
        &mut self,
        transport: &dyn SyncTransport,
        local_state: &mut SyncState,
        clock: &mut LogicalClock,
        passphrase: &str,
        now_unix: i64,
    ) -> Result<MergeSummary, SyncError> {
        if matches!(self.config.transport, SyncTransportKind::Disabled) {
            return Err(SyncError::Disabled);
        }
        let refs = transport.list_envelopes()?;
        let mut combined = MergeSummary::default();
        for env_ref in refs {
            let envelope = transport.fetch_envelope(&env_ref.id)?;
            let remote_state = open_envelope(&envelope, passphrase)?;
            clock.observe(remote_state.max_lamport());
            let delta = local_state.merge(&remote_state);
            combined.profiles_merged += delta.profiles_merged;
            combined.folders_merged += delta.folders_merged;
            combined.subscriptions_merged += delta.subscriptions_merged;
            combined.playlists_merged += delta.playlists_merged;
            combined.history_merged += delta.history_merged;
            combined.settings_merged += delta.settings_merged;
        }
        self.status.last_synced_unix = Some(now_unix);
        Ok(combined)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
    use std::sync::{Arc, Mutex};
    use std::thread;

    use ecclesia_tube_core::{
        AppIconStyle, AppSettings, ChannelId, FeedKind, FolderId, HistoryEntry, PlaylistEntry,
        PlaylistId, PlaylistSummary, Profile, ProfileId, Subscription, SubscriptionFolder, VideoId,
        VideoSummary,
    };

    use super::*;

    const _: () = {
        const fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<SyncCoordinator>();
        assert_send_sync::<SyncState>();
        assert_send_sync::<SyncEnvelope>();
        assert_send_sync::<LocalFolderTransport>();
        assert_send_sync::<WebDavTransport>();
        assert_send_sync::<LanPeerTransport>();
    };

    fn sample_video(id: &str, title: &str) -> VideoSummary {
        VideoSummary {
            id: VideoId::try_new(id).expect("vid"),
            title: title.to_owned(),
            channel_id: ChannelId::try_new("UC_sync_chan").expect("cid"),
            channel_name: "Sync Channel".to_owned(),
            duration_secs: Some(600),
            view_count: Some(100),
            published_unix: Some(1_700_000_000),
            thumbnail_url: None,
            kind: FeedKind::Videos,
            is_live: false,
            is_upcoming: false,
        }
    }

    #[test]
    fn hmac_sha256_matches_rfc_4231_vector_2() {
        // RFC 4231 Test Case 2: key = "Jefe", data = "what do ya want for nothing?"
        let mac = crypto::hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn ecsp_v1_envelope_round_trips_and_rejects_tampering() {
        let mut clock = LogicalClock::new("desktop-a");
        let mut state = SyncState::new();
        state.put_profile(
            Profile {
                id: ProfileId::try_new("work").expect("pid"),
                name: "Work".to_owned(),
                badge_color_hex: "#2563EB".to_owned(),
                is_all_channels: false,
                kind: ecclesia_tube_core::WorkspaceKind::Online,
                created_at_unix: 100,
            },
            &mut clock,
            100,
        );

        let envelope = seal_envelope_with_profile(
            &state,
            "zero-knowledge-passphrase",
            clock.current(),
            KdfProfile::Interactive,
        )
        .expect("seal");
        assert_eq!(envelope.protocol_version, ECSP_PROTOCOL_VERSION);

        // Wire bytes round-trip.
        let wire = envelope.to_wire_bytes();
        let decoded_env = SyncEnvelope::from_wire_bytes(&wire).expect("wire decode");
        assert_eq!(decoded_env, envelope);

        // Correct passphrase decrypts cleanly.
        let opened = open_envelope(&decoded_env, "zero-knowledge-passphrase").expect("open");
        assert_eq!(opened, state);

        // Wrong passphrase fails authentication.
        assert_eq!(
            open_envelope(&decoded_env, "wrong-passphrase"),
            Err(SyncError::AuthenticationFailed)
        );

        // Tampered ciphertext bit fails authentication.
        let mut tampered_ct = decoded_env.clone();
        let last_idx = tampered_ct.ciphertext.len() - 1;
        tampered_ct.ciphertext[last_idx] ^= 0x01;
        assert_eq!(
            open_envelope(&tampered_ct, "zero-knowledge-passphrase"),
            Err(SyncError::AuthenticationFailed)
        );

        // Tampered Lamport clock (AAD metadata) fails authentication.
        let mut tampered_clock = decoded_env;
        tampered_clock.lamport_clock += 1;
        assert_eq!(
            open_envelope(&tampered_clock, "zero-knowledge-passphrase"),
            Err(SyncError::AuthenticationFailed)
        );
    }

    #[test]
    fn concurrent_edits_across_two_devices_converge_deterministically() {
        let mut clock_a = LogicalClock::new("device-alpha");
        let mut clock_b = LogicalClock::new("device-beta");
        let mut state_a = SyncState::new();
        let mut state_b = SyncState::new();

        let all_profile = ProfileId::try_new("all-channels").expect("pid");
        let shared_pl = PlaylistId::try_new("pl-shared").expect("pl");
        let folder_a = FolderId::try_new("f-systems").expect("fa");

        // Shared baseline playlist created on A and replicated to B.
        state_a.put_playlist_summary(
            PlaylistSummary {
                id: shared_pl.clone(),
                title: "Shared Study".to_owned(),
                description: "Initial".to_owned(),
                item_count: 0,
                thumbnail_url: None,
                is_local: true,
                is_protected: false,
                updated_at_unix: 100,
            },
            &mut clock_a,
            100,
        );
        state_b.merge(&state_a);
        clock_b.observe(state_b.max_lamport());

        // Concurrent edits while offline:
        // Device A adds folder, subscription, playlist entry E1, history progress, and setting.
        state_a.put_folder(
            SubscriptionFolder {
                id: folder_a.clone(),
                profile_id: all_profile.clone(),
                parent_id: None,
                name: "Systems".to_owned(),
                sort_order: 1,
            },
            &mut clock_a,
            200,
        );
        state_a.put_subscription(
            SyncedSubscription {
                profile_id: all_profile.clone(),
                subscription: Subscription {
                    channel_id: ChannelId::try_new("UC_alpha").expect("cid"),
                    channel_name: "Alpha Channel".to_owned(),
                    avatar_url: None,
                    subscriber_count: Some(125_000),
                    folder_id: Some(folder_a),
                    rss_etag: None,
                    subscribed_at_unix: 201,
                },
                folder_ids: Vec::new(),
                channel_override: None,
            },
            &mut clock_a,
            201,
        );
        state_a.put_playlist_item(
            &shared_pl,
            PlaylistEntry {
                entry_id: "entry-a".to_owned(),
                video: sample_video("vidA", "Alpha Talk"),
                position: 0,
                added_at_unix: 202,
            },
            &mut clock_a,
            202,
        );
        state_a.put_history_entry(
            HistoryEntry {
                video: sample_video("vidShared", "Shared Lecture"),
                progress_secs: 120,
                watched_at_unix: 203,
                last_playlist_id: Some(shared_pl.clone()),
            },
            &mut clock_a,
            203,
        );
        let mut settings_a = AppSettings::default();
        settings_a.appearance.app_icon = AppIconStyle::TitaniumJade;
        settings_a.parental.passphrase_hash = Some("$argon2id$never-sync-this".to_owned());
        settings_a.sync.folder_path = Some("/machine-a/local/sync".to_owned());
        state_a
            .apply_app_settings(&settings_a, &mut clock_a, 204)
            .expect("apply settings A");

        // Device B concurrently adds different subscription, playlist entry E2, later history progress,
        // and updates a different non-sensitive setting.
        state_b.put_subscription(
            SyncedSubscription {
                profile_id: all_profile,
                subscription: Subscription {
                    channel_id: ChannelId::try_new("UC_beta").expect("cid"),
                    channel_name: "Beta Channel".to_owned(),
                    avatar_url: None,
                    subscriber_count: Some(64_200),
                    folder_id: None,
                    rss_etag: None,
                    subscribed_at_unix: 205,
                },
                folder_ids: Vec::new(),
                channel_override: None,
            },
            &mut clock_b,
            205,
        );
        state_b.put_playlist_item(
            &shared_pl,
            PlaylistEntry {
                entry_id: "entry-b".to_owned(),
                video: sample_video("vidB", "Beta Talk"),
                position: 1,
                added_at_unix: 206,
            },
            &mut clock_b,
            206,
        );
        state_b.put_history_entry(
            HistoryEntry {
                video: sample_video("vidShared", "Shared Lecture"),
                progress_secs: 450,
                watched_at_unix: 250,
                last_playlist_id: Some(shared_pl.clone()),
            },
            &mut clock_b,
            250,
        );
        let mut settings_b = AppSettings::default();
        settings_b.player.loudness_normalization = true;
        state_b
            .apply_app_settings(&settings_b, &mut clock_b, 251)
            .expect("apply settings B");

        // Sensitive and machine-local keys are strictly blocked from direct sync insertion.
        assert!(matches!(
            state_a.put_setting("parental.passphrase_hash", "\"leak\"", &mut clock_a, 260),
            Err(SyncError::SensitiveKeyBlocked(_))
        ));
        assert!(matches!(
            state_a.put_setting("sync.folder_path", "\"/local/path\"", &mut clock_a, 261),
            Err(SyncError::SensitiveKeyBlocked(_))
        ));

        // Merge in BOTH directions (A <- B and B <- A) and verify bit-identical convergence!
        let mut merged_ab = state_a.clone();
        merged_ab.merge(&state_b);
        let mut merged_ba = state_b.clone();
        merged_ba.merge(&state_a);
        assert_eq!(merged_ab, merged_ba);

        // Idempotence: merging again produces zero changes.
        let noop = merged_ab.merge(&state_b);
        assert_eq!(noop.total_changes(), 0);

        // Both concurrent playlist items survived!
        let pl = merged_ab.playlists.get(&shared_pl).expect("playlist");
        assert!(pl.items.contains_key("entry-a"));
        assert!(pl.items.contains_key("entry-b"));
        assert_eq!(merged_ab.subscriptions.len(), 2);

        // Materialized settings contain BOTH non-sensitive changes, ZERO parental passphrase,
        // and preserve machine-local `sync.folder_path` from the local base settings!
        let mut local_base = AppSettings::default();
        local_base.sync.folder_path = Some("/machine-b/local/sync".to_owned());
        let materialized = merged_ab
            .materialize_app_settings(&local_base)
            .expect("materialize");
        assert_eq!(materialized.appearance.app_icon, AppIconStyle::TitaniumJade);
        assert!(materialized.player.loudness_normalization);
        assert!(materialized.parental.passphrase_hash.is_none());
        assert_eq!(
            materialized.sync.folder_path.as_deref(),
            Some("/machine-b/local/sync")
        );
    }

    #[test]
    fn local_folder_transport_syncs_two_coordinators_end_to_end() {
        let dir = tempfile::tempdir().expect("tempdir");
        let transport = LocalFolderTransport::new(dir.path().to_path_buf());

        let mut coord_a = SyncCoordinator::new(SyncConfig {
            transport: SyncTransportKind::LocalFolder,
            folder_path: Some(dir.path().to_path_buf()),
            webdav_url: None,
            device_name: "workstation-a".to_owned(),
        })
        .with_kdf_profile(KdfProfile::Interactive);

        let mut coord_b = SyncCoordinator::new(SyncConfig {
            transport: SyncTransportKind::LocalFolder,
            folder_path: Some(dir.path().to_path_buf()),
            webdav_url: None,
            device_name: "laptop-b".to_owned(),
        })
        .with_kdf_profile(KdfProfile::Interactive);

        let mut clock_a = LogicalClock::new("workstation-a");
        let mut state_a = SyncState::new();
        state_a.put_history_entry(
            HistoryEntry {
                video: sample_video("vid123", "Encrypted Sync Test"),
                progress_secs: 90,
                watched_at_unix: 500,
                last_playlist_id: None,
            },
            &mut clock_a,
            500,
        );

        coord_a
            .push_state(&transport, &state_a, "shared-family-passphrase", 501)
            .expect("push from A");

        let mut clock_b = LogicalClock::new("laptop-b");
        let mut state_b = SyncState::new();
        let merged = coord_b
            .pull_and_merge(
                &transport,
                &mut state_b,
                &mut clock_b,
                "shared-family-passphrase",
                505,
            )
            .expect("pull on B");
        assert_eq!(merged.history_merged, 1);
        assert_eq!(state_b, state_a);
    }

    #[test]
    fn lan_peer_transport_and_webdav_transport_exchange_encrypted_envelopes() {
        // 1. LAN peer end-to-end over loopback TCP.
        let listener = LanPeerListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
            .expect("bind lan peer");
        let lan_addr = listener.local_addr().expect("lan addr");
        let lan_thread = thread::spawn(move || {
            for _ in 0..3 {
                listener.handle_one().expect("handle lan req");
            }
        });

        let lan = LanPeerTransport::new(lan_addr);
        let mut clock = LogicalClock::new("peer-1");
        let mut state = SyncState::new();
        state.put_history_entry(
            HistoryEntry {
                video: sample_video("lanVid", "LAN Video"),
                progress_secs: 42,
                watched_at_unix: 900,
                last_playlist_id: None,
            },
            &mut clock,
            900,
        );
        let env = seal_envelope_with_profile(&state, "lan-secret", 1, KdfProfile::Interactive)
            .expect("seal");
        let id = lan.push_envelope("peer-1", &env).expect("lan push");
        let refs = lan.list_envelopes().expect("lan list");
        assert_eq!(refs.len(), 1);
        let fetched = lan.fetch_envelope(&id).expect("lan fetch");
        assert_eq!(open_envelope(&fetched, "lan-secret").expect("open"), state);
        lan_thread.join().expect("lan thread");

        // 2. WebDAV transport end-to-end over loopback HTTP server.
        let dav_listener = TcpListener::bind("127.0.0.1:0").expect("bind dav");
        let dav_addr = dav_listener.local_addr().expect("dav addr");
        let files: Arc<Mutex<std::collections::BTreeMap<String, Vec<u8>>>> =
            Arc::new(Mutex::new(std::collections::BTreeMap::new()));
        let files_srv = Arc::clone(&files);

        let dav_thread = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = dav_listener.accept().expect("accept");
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let n = stream.read(&mut tmp).expect("read");
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let headers = String::from_utf8_lossy(&buf[..pos]);
                        for line in headers.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.trim().eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(hend) = header_end
                        && buf.len() >= hend + content_len
                    {
                        break;
                    }
                }
                let hend = header_end.unwrap_or(buf.len());
                let req_head = String::from_utf8_lossy(&buf[..hend]);
                let first_line = req_head.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("/");
                let body = buf[hend..].to_vec();

                if method == "PUT" {
                    let name = path.trim_start_matches('/').to_owned();
                    files_srv.lock().expect("lock").insert(name, body);
                    stream
                        .write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .expect("write");
                } else if method == "GET" && path == "/" {
                    let listing: String = files_srv
                        .lock()
                        .expect("lock")
                        .keys()
                        .map(|k| format!("<a href=\"/{k}\">{k}</a>\n"))
                        .collect();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{listing}",
                        listing.len()
                    );
                    stream.write_all(resp.as_bytes()).expect("write");
                } else if method == "GET" {
                    let name = path.trim_start_matches('/');
                    let data = files_srv
                        .lock()
                        .expect("lock")
                        .get(name)
                        .cloned()
                        .unwrap_or_default();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        data.len()
                    );
                    stream.write_all(resp.as_bytes()).expect("write");
                    stream.write_all(&data).expect("write body");
                }
                stream.flush().expect("flush");
            }
        });

        let dav = WebDavTransport::try_new(
            format!("http://{dav_addr}"),
            Some(WebDavCredentials {
                username: "alice".to_owned(),
                password: "token".to_owned(),
            }),
        )
        .expect("dav client");
        let dav_id = dav.push_envelope("dav-dev", &env).expect("dav push");
        let dav_refs = dav.list_envelopes().expect("dav list");
        assert_eq!(dav_refs.len(), 1);
        let dav_fetched = dav.fetch_envelope(&dav_id).expect("dav fetch");
        assert_eq!(
            open_envelope(&dav_fetched, "lan-secret").expect("dav open"),
            state
        );
        dav_thread.join().expect("dav thread");
    }
}
