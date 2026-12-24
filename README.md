# Ecclesia Tube

Ecclesia Tube is a private, local-first desktop video client built in pure Rust with Native Shell (NSH).

## Key Capabilities

- **Local-First Library:** Subscriptions, profiles, nested folders, playlists, watch history, search history, and full-text transcript search are stored locally in an indexed SQLite database (WAL mode + FTS5) with zero account requirement and zero telemetry.
- **Native Desktop Shell:** Multi-tab window frame, workspace/profile switching, persistent corner mini-player, floating picture-in-picture window, keyboard-first navigation, and a centered command palette (`Ctrl+K`).
- **Decoupled Media Extraction:** Pure-Rust extraction (`rustypipe`) and conditional ETag RSS feeds in-process, with optional hot-updatable signed runtime packs (`yt-dlp` and `ffmpeg`) and optional self-hosted privacy proxy instances.
- **Pure-Native Playback Architecture:** Clean `PlayerBackend` boundary powered by dynamically loaded `libmpv` (`hwdec=auto-copy` with zero browser subprocesses), Direct2D native frame compositing inside NSH, an in-process range-chunking stream proxy, and external media player launch presets.
- **Community Enrichment & Focus Controls:** Privacy-preserving SHA-256 hash-prefix SponsorBlock segment skipping, DeArrow title and thumbnail replacement, opt-in dislike statistics, Argon2id-protected parental locks, and granular distraction-free view toggles.
- **Compact Core Footprint:** Heavy optional runtimes ship as Ed25519-verified optional packs rather than bloating the core desktop installer.

## Workspace Layout

- `app/`: NSH application manifest, localization bundles (`en.json`, `ar.json`), and theme definitions.
- `crates/core`: Domain models, strongly typed identifiers, settings schemas, and core service traits (`MediaSource`, `PlayerBackend`).
- `crates/store`: Local SQLite WAL + FTS5 storage, schema migrations, and import/export.
- `crates/sync`: Optional zero-knowledge CRDT multi-device sync contracts.
- `crates/extract`: Decoupled extraction router (`rustypipe`, RSS, sidecar, proxy).
- `crates/enrich`: SponsorBlock, DeArrow, dislike stats, chapters, and transcript enrichment.
- `crates/downloads`: Offline media download queue and muxing coordinator.
- `crates/packs`: Ed25519-verified optional runtime pack installer.
- `crates/player`: Playback controller, `libmpv` dynamic FFI engine, loopback range stream proxy, and external player launcher.
- `crates/player-win`: Windows zero-airspace Direct2D native video surface (`NativeComponent::draw`) and DXGI/DirectComposition support.
- `crates/platform`: OS media controls (`souvlaki`), deep links, and live desktop application icon integration.
- `crates/cli`: Headless command-line companion binary (`ecclesiatube-cli`).
- `crates/app`: Pure-Rust NSH desktop application binary (`ecclesiatube`).
- `crates/xtask`: Zero-dependency workspace verification and packaging CLI (`cargo xtask verify`).
- `platforms/`: Self-contained OS packaging scripts and application icon assets.

## Building & Verification

```sh
cargo xtask verify
cargo run --bin ecclesiatube
cargo run --bin ecclesiatube-cli -- --help
```

## License

Ecclesia Tube is licensed under the GNU Affero General Public License v3.0 only (`AGPL-3.0-only`). See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
