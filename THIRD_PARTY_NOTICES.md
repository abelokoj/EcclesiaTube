# Third-Party Notices

Ecclesia Tube incorporates and links against open-source software components. Direct and transitive Rust crate dependencies are locked in `Cargo.lock` and audited via `deny.toml`.

## Core Linked Rust Libraries

| Component | License | Purpose |
| --- | --- | --- |
| **Native Shell (`nsh-*`)** | Apache-2.0 | Cross-platform pure-Rust native desktop UI runtime and widgets. |
| **SQLite via `rusqlite` (bundled)** | Public Domain / MIT | Embedded relational database engine (WAL mode and FTS5 full-text search). |
| **`rustypipe`** | GPL-3.0 | Pure-Rust YouTube metadata and feed extraction client. |
| **`souvlaki`** | MIT | Cross-platform OS media controls (Windows SMTC, macOS Now Playing, Linux MPRIS2). |
| **`ureq`** | MIT / Apache-2.0 | Synchronous HTTP/TLS client with platform certificate verification. |
| **`quick-xml`** | MIT | High-performance XML/Atom RSS feed parser. |
| **`ed25519-dalek` & `sha2`** | BSD-3-Clause / MIT / Apache-2.0 | Ed25519 signature verification and SHA-256 hashing for signed runtime packs and k-anonymity lookups. |
| **`argon2`** | MIT / Apache-2.0 | Password hashing for local parental control locks. |
| **`libloading`** | ISC | Dynamic shared library loader for optional `libmpv` playback runtimes. |
| **`windows` & `windows-numerics`** | MIT / Apache-2.0 | Safe Rust bindings for Windows Direct2D, Direct3D 11, DXGI, DirectComposition, and Shell APIs. |
| **`clap`, `serde`, `serde_json`, `toml`, `thiserror`, `regex`, `base64`, `png`, `zip`** | MIT / Apache-2.0 | CLI argument parsing, serialization, configuration, error modeling, PNG screenshot encoding, and archive handling. |

## Optional User-Installed Runtimes & External Services

The following optional runtimes and third-party services are not bundled inside the core Ecclesia Tube executable and remain governed by their respective upstream licenses and policies:

- **`libmpv` (mpv media player)**: GPL-2.0-or-later / LGPL-2.1-or-later (dynamically loaded when installed as an optional pack or detected on the host system).
- **`yt-dlp` & `FFmpeg`**: Unlicense / LGPL-2.1-or-later / GPL-2.0-or-later (optional downloadable pack or host tools for fallback extraction and offline downloads).
- **Loro**: MIT (optional CRDT sync runtime).
- **SponsorBlock & DeArrow**: Opt-in community crowd-sourced segment and branding APIs queried with SHA-256 hash-prefix k-anonymity.
