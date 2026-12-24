//! Zip-Slip, symlink, and decompression-bomb safe archive inspection and extraction.

use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};

use zip::ZipArchive;
use zip::read::ZipFile;

use crate::error::PackError;

/// Unix `S_IFMT` file-type mask for POSIX archive mode bits.
const UNIX_FILE_TYPE_MASK: u32 = 0o170_000;
/// Unix `S_IFLNK` symbolic link file-type bitmask.
const UNIX_SYMLINK_TYPE: u32 = 0o120_000;
/// Streaming buffer size when extracting archive entries (64 KiB).
const EXTRACT_CHUNK_BYTES: usize = 64 * 1024;

/// Safety bounds enforced during ZIP archive inspection and extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractLimits {
    /// Maximum number of entries allowed in a single pack archive.
    pub max_entries: usize,
    /// Maximum cumulative decompressed bytes allowed across all entries.
    pub max_total_bytes: u64,
    /// Maximum decompressed bytes allowed for any single archive entry.
    pub max_single_file_bytes: u64,
}

impl Default for ExtractLimits {
    fn default() -> Self {
        Self {
            max_entries: 2_048,
            max_total_bytes: 512 * 1024 * 1024,
            max_single_file_bytes: 300 * 1024 * 1024,
        }
    }
}

/// Inspects a ZIP archive in memory and returns validated relative entry paths.
///
/// Rejects path traversal (`..`), absolute paths, drive prefixes, symlinks, Windows reserved
/// device filenames, and archives exceeding [`ExtractLimits::default`].
///
/// # Errors
/// Returns [`PackError::UnsafeArchiveEntry`], [`PackError::ArchiveLimitExceeded`], or
/// [`PackError::Install`] on malformed or unsafe archive contents.
pub fn inspect_zip_entries(archive_bytes: &[u8]) -> Result<Vec<String>, PackError> {
    inspect_zip_entries_with_limits(archive_bytes, ExtractLimits::default())
}

/// Inspects a ZIP archive in memory under custom [`ExtractLimits`].
///
/// # Errors
/// Returns [`PackError::UnsafeArchiveEntry`], [`PackError::ArchiveLimitExceeded`], or
/// [`PackError::Install`] if validation fails.
pub fn inspect_zip_entries_with_limits(
    archive_bytes: &[u8],
    limits: ExtractLimits,
) -> Result<Vec<String>, PackError> {
    let mut archive = ZipArchive::new(Cursor::new(archive_bytes))
        .map_err(|err| PackError::Install(err.to_string()))?;
    if archive.len() > limits.max_entries {
        return Err(PackError::ArchiveLimitExceeded(format!(
            "archive has {} entries, exceeding limit {}",
            archive.len(),
            limits.max_entries
        )));
    }

    let mut names = Vec::with_capacity(archive.len());
    let mut declared_total: u64 = 0;

    for idx in 0..archive.len() {
        let entry = archive
            .by_index(idx)
            .map_err(|err| PackError::Install(err.to_string()))?;
        let safe_rel = validate_zip_entry(&entry)?;
        if entry.size() > limits.max_single_file_bytes {
            return Err(PackError::ArchiveLimitExceeded(format!(
                "entry {} declares {} bytes, exceeding single-file limit {}",
                safe_rel.display(),
                entry.size(),
                limits.max_single_file_bytes
            )));
        }
        declared_total = declared_total.saturating_add(entry.size());
        if declared_total > limits.max_total_bytes {
            return Err(PackError::ArchiveLimitExceeded(format!(
                "archive declared size exceeds total limit {} bytes",
                limits.max_total_bytes
            )));
        }
        names.push(normalize_rel_display(&safe_rel));
    }

    Ok(names)
}

/// Safely extracts a ZIP archive from `archive_path` into `dest_dir`.
///
/// Returns relative paths of all extracted files (directories excluded).
///
/// # Errors
/// Returns [`PackError`] if any entry is unsafe, exceeds `limits`, or cannot be written.
pub fn safe_extract_zip_file(
    archive_path: &Path,
    dest_dir: &Path,
    limits: ExtractLimits,
) -> Result<Vec<PathBuf>, PackError> {
    let file = File::open(archive_path)?;
    safe_extract_zip_reader(file, dest_dir, limits)
}

/// Safely extracts a ZIP archive from in-memory `archive_bytes` into `dest_dir`.
///
/// Returns relative paths of all extracted files (directories excluded).
///
/// # Errors
/// Returns [`PackError`] if any entry is unsafe, exceeds `limits`, or cannot be written.
pub fn safe_extract_zip_bytes(
    archive_bytes: &[u8],
    dest_dir: &Path,
    limits: ExtractLimits,
) -> Result<Vec<PathBuf>, PackError> {
    safe_extract_zip_reader(Cursor::new(archive_bytes), dest_dir, limits)
}

fn safe_extract_zip_reader<R: Read + Seek>(
    reader: R,
    dest_dir: &Path,
    limits: ExtractLimits,
) -> Result<Vec<PathBuf>, PackError> {
    let mut archive = ZipArchive::new(reader).map_err(|err| PackError::Install(err.to_string()))?;
    if archive.len() > limits.max_entries {
        return Err(PackError::ArchiveLimitExceeded(format!(
            "archive has {} entries, exceeding limit {}",
            archive.len(),
            limits.max_entries
        )));
    }

    fs::create_dir_all(dest_dir)?;
    ensure_not_symlink(dest_dir)?;

    let mut extracted_files = Vec::new();
    let mut cumulative_bytes: u64 = 0;

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|err| PackError::Install(err.to_string()))?;
        let rel_path = validate_zip_entry(&entry)?;
        let target_path = dest_dir.join(&rel_path);

        if entry.is_dir() {
            create_safe_dirs(dest_dir, &rel_path)?;
            continue;
        }

        if let Some(parent_rel) = rel_path.parent()
            && !parent_rel.as_os_str().is_empty()
        {
            create_safe_dirs(dest_dir, parent_rel)?;
        }

        if target_path.exists() {
            ensure_not_symlink(&target_path)?;
        }

        let mut out_file = File::create(&target_path)?;
        let written = copy_bounded(
            &mut entry,
            &mut out_file,
            limits.max_single_file_bytes,
            limits.max_total_bytes.saturating_sub(cumulative_bytes),
            &rel_path,
        )?;
        out_file.flush()?;
        cumulative_bytes = cumulative_bytes.saturating_add(written);

        #[cfg(unix)]
        apply_unix_permissions(&target_path, entry.unix_mode())?;

        extracted_files.push(rel_path);
    }

    Ok(extracted_files)
}

fn validate_zip_entry<R: Read>(entry: &ZipFile<'_, R>) -> Result<PathBuf, PackError> {
    let raw_name = entry.name().map_or_else(
        |_| "<invalid utf-8 entry>".to_owned(),
        std::borrow::Cow::into_owned,
    );

    if entry.is_symlink() {
        return Err(PackError::UnsafeArchiveEntry(format!(
            "symlink entry forbidden: {raw_name}"
        )));
    }
    if let Some(mode) = entry.unix_mode()
        && (mode & UNIX_FILE_TYPE_MASK) == UNIX_SYMLINK_TYPE
    {
        return Err(PackError::UnsafeArchiveEntry(format!(
            "posix symlink mode forbidden: {raw_name}"
        )));
    }
    if raw_name.contains('\0')
        || raw_name.starts_with('/')
        || raw_name.starts_with('\\')
        || has_windows_drive_prefix(&raw_name)
    {
        return Err(PackError::UnsafeArchiveEntry(format!(
            "absolute or prefixed path forbidden: {raw_name}"
        )));
    }
    if raw_name
        .split(['/', '\\'])
        .any(|segment| segment == ".." || is_windows_reserved_name(segment))
    {
        return Err(PackError::UnsafeArchiveEntry(format!(
            "traversal or reserved segment forbidden: {raw_name}"
        )));
    }

    let Some(enclosed) = entry.enclosed_name() else {
        return Err(PackError::UnsafeArchiveEntry(format!(
            "path escapes destination root: {raw_name}"
        )));
    };

    let mut clean = PathBuf::new();
    for component in enclosed.components() {
        match component {
            Component::Normal(part) => {
                let Some(part_str) = part.to_str() else {
                    return Err(PackError::UnsafeArchiveEntry(format!(
                        "non-utf8 path component: {raw_name}"
                    )));
                };
                if is_windows_reserved_name(part_str) {
                    return Err(PackError::UnsafeArchiveEntry(format!(
                        "reserved device filename forbidden: {raw_name}"
                    )));
                }
                clean.push(part);
            }
            Component::Prefix(_)
            | Component::RootDir
            | Component::ParentDir
            | Component::CurDir => {
                return Err(PackError::UnsafeArchiveEntry(format!(
                    "non-normal path component rejected: {raw_name}"
                )));
            }
        }
    }

    if clean.as_os_str().is_empty() {
        return Err(PackError::UnsafeArchiveEntry(format!(
            "empty archive entry path: {raw_name}"
        )));
    }

    Ok(clean)
}

fn has_windows_drive_prefix(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_windows_reserved_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment).trim_end();
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn create_safe_dirs(root: &Path, rel_dir: &Path) -> Result<(), PackError> {
    let mut cursor = root.to_path_buf();
    for component in rel_dir.components() {
        if let Component::Normal(seg) = component {
            cursor.push(seg);
            if cursor.exists() {
                ensure_not_symlink(&cursor)?;
                if !cursor.is_dir() {
                    return Err(PackError::UnsafeArchiveEntry(format!(
                        "expected directory at {}",
                        cursor.display()
                    )));
                }
            } else {
                fs::create_dir(&cursor)?;
            }
        }
    }
    Ok(())
}

fn ensure_not_symlink(path: &Path) -> Result<(), PackError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(PackError::UnsafeArchiveEntry(format!(
            "destination path is a symlink: {}",
            path.display()
        )));
    }
    Ok(())
}

fn copy_bounded<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    max_single: u64,
    remaining_total: u64,
    rel_path: &Path,
) -> Result<u64, PackError> {
    let cap = max_single.min(remaining_total);
    let mut buf = [0u8; EXTRACT_CHUNK_BYTES];
    let mut written: u64 = 0;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let next = written.saturating_add(n as u64);
        if next > cap {
            return Err(PackError::ArchiveLimitExceeded(format!(
                "decompressed stream for {} exceeded limit ({cap} bytes)",
                rel_path.display()
            )));
        }
        writer.write_all(&buf[..n])?;
        written = next;
    }

    Ok(written)
}

fn normalize_rel_display(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(seg) => Some(seg.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(unix)]
fn apply_unix_permissions(path: &Path, unix_mode: Option<u32>) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    if let Some(mode) = unix_mode {
        let sanitized = mode & 0o755;
        if sanitized != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(sanitized))?;
        }
    }
    Ok(())
}
