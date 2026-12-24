//! Discovery of installed runtime pack binaries and host system executables.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use ecclesia_tube_core::PackId;
use serde::{Deserialize, Serialize};

use crate::installer::RECEIPT_FILENAME;
use crate::manifest::RuntimeBinary;

/// Search order policy used when resolving an optional runtime binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BinarySearchPolicy {
    /// Prefer managed packs first, then the application directory, then system `PATH`.
    #[default]
    PackFirstThenSystem,
    /// Search only inside managed Ecclesia Tube packs.
    PackOnly,
    /// Search only the application directory and system `PATH`.
    SystemOnly,
}

/// Origin where a runtime binary was located.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "origin", content = "pack_id", rename_all = "kebab-case")]
pub enum BinaryOrigin {
    /// Provided by an explicit user path or environment variable override.
    ExplicitOverride,
    /// Provided by an installed signed runtime pack.
    ManagedPack(PackId),
    /// Found alongside the running Ecclesia Tube executable.
    AppDir,
    /// Found on the operating system `PATH`.
    SystemPath,
    /// Found in a common host installation directory.
    SystemInstall,
}

/// Resolved filesystem location and origin for a runtime binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredBinary {
    /// Requested runtime binary kind.
    pub binary: RuntimeBinary,
    /// Absolute or resolved filesystem path to the binary or shared library.
    pub path: PathBuf,
    /// Where the binary was discovered.
    pub origin: BinaryOrigin,
}

/// Discovers `binary` using `policy` against `packs_root` and host directories.
#[must_use]
pub fn discover_binary(
    packs_root: &Path,
    binary: RuntimeBinary,
    policy: BinarySearchPolicy,
) -> Option<DiscoveredBinary> {
    discover_binary_with_override(None, packs_root, binary, policy)
}

/// Discovers `binary` checking an optional `explicit_override` path first, followed by the
/// managed runtime packs directory, executable directory, system `PATH`, and common platform
/// installation locations according to `policy`.
#[must_use]
pub fn discover_binary_with_override(
    explicit_override: Option<&Path>,
    packs_root: &Path,
    binary: RuntimeBinary,
    policy: BinarySearchPolicy,
) -> Option<DiscoveredBinary> {
    if let Some(override_path) = explicit_override
        && let Some(resolved) = resolve_override_path(override_path, binary)
    {
        return Some(DiscoveredBinary {
            binary,
            path: resolved,
            origin: BinaryOrigin::ExplicitOverride,
        });
    }

    if policy != BinarySearchPolicy::PackOnly
        && let Some(env_path) = env_override_path(binary)
        && let Some(resolved) = resolve_override_path(&env_path, binary)
    {
        return Some(DiscoveredBinary {
            binary,
            path: resolved,
            origin: BinaryOrigin::ExplicitOverride,
        });
    }

    if matches!(
        policy,
        BinarySearchPolicy::PackFirstThenSystem | BinarySearchPolicy::PackOnly
    ) && let Some(found) = find_binary_in_installed_packs(packs_root, binary)
    {
        return Some(found);
    }

    if matches!(
        policy,
        BinarySearchPolicy::PackFirstThenSystem | BinarySearchPolicy::SystemOnly
    ) {
        if let Some(app_dir) = env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            && let Some(path) = find_binary_in_dir(&app_dir, binary)
        {
            return Some(DiscoveredBinary {
                binary,
                path,
                origin: BinaryOrigin::AppDir,
            });
        }
        if let Some(path) = find_binary_on_path(binary) {
            return Some(DiscoveredBinary {
                binary,
                path,
                origin: BinaryOrigin::SystemPath,
            });
        }
        if let Some(path) = find_binary_in_common_locations(binary) {
            return Some(DiscoveredBinary {
                binary,
                path,
                origin: BinaryOrigin::SystemInstall,
            });
        }
    }

    None
}

/// Returns well-known host installation directories scanned for `binary` after `PATH`.
#[must_use]
pub fn common_install_dirs(binary: RuntimeBinary) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if binary != RuntimeBinary::Libmpv {
        return dirs;
    }

    #[cfg(target_os = "windows")]
    {
        let program_files = env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        for sub in ["mpv", "mpv.net", "namida", "ImPlay", "SVP 4"] {
            dirs.push(program_files.join(sub));
        }
        dirs.push(program_files.join("SVP 4").join("mpv64"));

        let program_files_x86 = env::var_os("ProgramFiles(x86)")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
        dirs.push(program_files_x86.join("AppFlowy"));
        dirs.push(program_files_x86.join("SVP 4"));
        dirs.push(program_files_x86.join("SVP 4").join("mpv64"));

        if let Some(profile) = env::var_os("USERPROFILE").map(PathBuf::from) {
            let scoop = profile.join("scoop");
            dirs.push(scoop.join("apps").join("mpv").join("current"));
            dirs.push(scoop.join("apps").join("mpv-git").join("current"));
            dirs.push(scoop.join("apps").join("mpv.net").join("current"));
            dirs.push(scoop.join("shims"));
        }

        if let Some(local_app_data) = env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            let programs = local_app_data.join("Programs");
            for sub in ["mpv", "mpv.net", "ImPlay", "AppFlowy"] {
                dirs.push(programs.join(sub));
            }
        }

        let program_data = env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        let choco_mpv = program_data.join("chocolatey").join("lib").join("mpv");
        dirs.push(choco_mpv.clone());
        dirs.push(choco_mpv.join("tools"));
        dirs.push(
            program_data
                .join("chocolatey")
                .join("lib")
                .join("mpv.install")
                .join("tools"),
        );
    }

    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/opt/homebrew/lib"));
        dirs.push(PathBuf::from("/usr/local/lib"));
        dirs.push(PathBuf::from("/Applications/IINA.app/Contents/Frameworks"));
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        dirs.push(PathBuf::from("/usr/lib"));
        dirs.push(PathBuf::from("/usr/lib64"));
        dirs.push(PathBuf::from("/usr/lib/x86_64-linux-gnu"));
        dirs.push(PathBuf::from("/usr/lib/aarch64-linux-gnu"));
        dirs.push(PathBuf::from("/usr/local/lib"));
    }

    dirs
}

/// Searches well-known platform installation directories for `binary`.
#[must_use]
pub fn find_binary_in_common_locations(binary: RuntimeBinary) -> Option<PathBuf> {
    for dir in common_install_dirs(binary) {
        if !dir.is_dir() {
            continue;
        }
        if let Some(found) = find_binary_in_dir_recursive(&dir, binary, 2) {
            return Some(found);
        }
    }
    None
}

fn resolve_override_path(path: &Path, binary: RuntimeBinary) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    if path.is_dir() {
        return find_binary_in_dir(path, binary);
    }
    None
}

fn env_override_path(binary: RuntimeBinary) -> Option<PathBuf> {
    let key = match binary {
        RuntimeBinary::Libmpv => "ECCLESIATUBE_LIBMPV_PATH",
        RuntimeBinary::YtDlp => "ECCLESIATUBE_YTDLP_PATH",
        RuntimeBinary::Ffmpeg => "ECCLESIATUBE_FFMPEG_PATH",
        RuntimeBinary::BgutilPot => "ECCLESIATUBE_BGUTIL_POT_PATH",
    };
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

/// Searches `packs_root/installed/*` for a verified installed pack containing `binary`.
#[must_use]
pub fn find_binary_in_installed_packs(
    packs_root: &Path,
    binary: RuntimeBinary,
) -> Option<DiscoveredBinary> {
    let installed_root = packs_root.join("installed");
    let entries = fs::read_dir(&installed_root).ok()?;
    let mut pack_dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    pack_dirs.sort();

    for pack_dir in pack_dirs {
        let receipt_path = pack_dir.join(RECEIPT_FILENAME);
        if !receipt_path.is_file() {
            continue;
        }
        let Some(folder_name) = pack_dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Ok(pack_id) = PackId::try_new(folder_name) else {
            continue;
        };
        if let Some(path) = find_binary_in_dir_recursive(&pack_dir, binary, 3) {
            return Some(DiscoveredBinary {
                binary,
                path,
                origin: BinaryOrigin::ManagedPack(pack_id),
            });
        }
    }
    None
}

/// Searches a single directory (non-recursively) for any candidate filename of `binary`.
#[must_use]
pub fn find_binary_in_dir(dir: &Path, binary: RuntimeBinary) -> Option<PathBuf> {
    for candidate in binary.candidate_filenames() {
        let path = dir.join(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// Searches the system `PATH` environment variable for `binary`.
#[must_use]
pub fn find_binary_on_path(binary: RuntimeBinary) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        if let Some(found) = find_binary_in_dir(&dir, binary) {
            return Some(found);
        }
    }
    None
}

fn find_binary_in_dir_recursive(
    dir: &Path,
    binary: RuntimeBinary,
    max_depth: usize,
) -> Option<PathBuf> {
    if let Some(found) = find_binary_in_dir(dir, binary) {
        return Some(found);
    }
    if max_depth == 0 {
        return None;
    }
    let entries = fs::read_dir(dir).ok()?;
    let mut subdirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    subdirs.sort();

    for sub in subdirs {
        if let Some(found) = find_binary_in_dir_recursive(&sub, binary, max_depth - 1) {
            return Some(found);
        }
    }
    None
}
