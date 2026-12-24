//! Embeds all 6 approved v4 application icons into `ecclesiatube.exe` as Windows PE
//! `RT_GROUP_ICON` resources `1..=6`:
//!   - `RT_GROUP_ICON 1`: Aluminum Sapphire (Default)
//!   - `RT_GROUP_ICON 2`: Satin Gold Onyx
//!   - `RT_GROUP_ICON 3`: Silver Ruby Pearl
//!   - `RT_GROUP_ICON 4`: Titanium Jade
//!   - `RT_GROUP_ICON 5`: Aluminum Amethyst
//!   - `RT_GROUP_ICON 6`: Studio Cinema
//!
//! Writes a standard 32-bit Win32 `.res` file directly without requiring `rc.exe` on `PATH`;
//! the MSVC linker consumes `.res` inputs via `cargo:rustc-link-arg-bins`.

use std::{env, fs, path::PathBuf};

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
/// `MOVEABLE | PURE | DISCARDABLE`, matching standard Windows resource compiler flags.
const ICON_FLAGS: u16 = 0x1030;

const EMBEDDED_ICONS: &[(u16, &str)] = &[
    (1, "app-icon-01-aluminum-sapphire.ico"),
    (2, "app-icon-02-satin-gold-onyx.ico"),
    (3, "app-icon-03-silver-ruby-pearl.ico"),
    (4, "app-icon-04-titanium-jade.ico"),
    (5, "app-icon-05-aluminum-amethyst.ico"),
    (6, "app-icon-06-studio-cinema.ico"),
];

fn main() {
    let manifest =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let app_icons_dir = manifest.join("../../platforms/windows/app_icons");

    for &(_, file) in EMBEDDED_ICONS {
        println!(
            "cargo:rerun-if-changed={}",
            app_icons_dir.join(file).display()
        );
    }

    let windows_msvc = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !windows_msvc {
        return;
    }

    let mut groups: Vec<(u16, Vec<u8>)> = Vec::with_capacity(EMBEDDED_ICONS.len());
    for &(group_id, file) in EMBEDDED_ICONS {
        let path = app_icons_dir.join(file);
        let bytes = fs::read(&path)
            .unwrap_or_else(|err| panic!("failed to read app icon {}: {err}", path.display()));
        groups.push((group_id, bytes));
    }

    let res_path =
        PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("ecclesiatube.res");
    fs::write(&res_path, build_multi_icon_res(&groups)).expect("failed to write ecclesiatube.res");
    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}

/// Builds a binary Win32 `.res` image containing every sub-image across `groups` with globally
/// unique `RT_ICON` IDs (`1..`) and each icon directory header as `RT_GROUP_ICON` `group_id`.
fn build_multi_icon_res(groups: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    // Standard empty leading header record required at offset 0 of every 32-bit `.res` file.
    push_record(&mut out, 0, 0, 0, &[]);

    let mut next_icon_id: u16 = 1;
    for (group_id, ico) in groups {
        let word = |at: usize| u16::from_le_bytes([ico[at], ico[at + 1]]);
        let dword = |at: usize| u32::from_le_bytes(ico[at..at + 4].try_into().expect("four bytes"));
        assert!(
            ico.len() >= 6 && word(0) == 0 && word(2) == 1,
            "icon group {group_id} is not a valid .ico file"
        );

        let count = word(4);
        let mut group = Vec::with_capacity(6 + 14 * usize::from(count));
        group.extend_from_slice(&[0, 0, 1, 0]);
        group.extend_from_slice(&count.to_le_bytes());

        for i in 0..count {
            let entry = 6 + 16 * usize::from(i);
            let size = dword(entry + 8) as usize;
            let offset = dword(entry + 12) as usize;
            let icon_id = next_icon_id;
            next_icon_id = next_icon_id
                .checked_add(1)
                .expect("icon resource id overflow");
            push_record(
                &mut out,
                RT_ICON,
                icon_id,
                ICON_FLAGS,
                &ico[offset..offset + size],
            );
            // Copy ICONDIRENTRY fields (12 bytes) + 2-byte resource ID (replacing 4-byte file offset).
            group.extend_from_slice(&ico[entry..entry + 12]);
            group.extend_from_slice(&icon_id.to_le_bytes());
        }

        push_record(&mut out, RT_GROUP_ICON, *group_id, ICON_FLAGS, &group);
    }
    out
}

/// Appends one language-neutral ordinal-named resource record, 4-byte aligned.
fn push_record(out: &mut Vec<u8>, kind: u16, name: u16, flags: u16, data: &[u8]) {
    let ordinal = |v: u16| [0xff, 0xff, v.to_le_bytes()[0], v.to_le_bytes()[1]];
    let size = u32::try_from(data.len()).expect("icon resource under 4 GiB");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&ordinal(kind));
    out.extend_from_slice(&ordinal(name));
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // LanguageId
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    out.resize(out.len().next_multiple_of(4), 0);
}
