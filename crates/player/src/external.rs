//! External desktop media player presets, executable discovery, and shell-free process spawning.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

use ecclesia_tube_core::ExternalPlayerPreset;

use crate::PlayerCoordinatorError;

/// All 10 supported external desktop media player presets in Settings display order.
pub const ALL_EXTERNAL_PRESETS: [ExternalPlayerPreset; 10] = [
    ExternalPlayerPreset::Mpv,
    ExternalPlayerPreset::Vlc,
    ExternalPlayerPreset::Iina,
    ExternalPlayerPreset::Celluloid,
    ExternalPlayerPreset::Smplayer,
    ExternalPlayerPreset::MpcBe,
    ExternalPlayerPreset::MpcHc,
    ExternalPlayerPreset::PotPlayer,
    ExternalPlayerPreset::Clapper,
    ExternalPlayerPreset::Haruna,
];

/// Constructed command invocation for an external desktop media player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalPlayerCommand {
    /// Executable name or absolute override path.
    pub executable: PathBuf,
    /// Ordered command-line arguments (passed directly via `Command::args`, never via a shell).
    pub args: Vec<String>,
}

/// Returns the human-readable display name for an [`ExternalPlayerPreset`].
#[must_use]
pub const fn preset_display_name(preset: ExternalPlayerPreset) -> &'static str {
    match preset {
        ExternalPlayerPreset::Mpv => "mpv",
        ExternalPlayerPreset::Vlc => "VLC",
        ExternalPlayerPreset::Iina => "IINA",
        ExternalPlayerPreset::Celluloid => "Celluloid",
        ExternalPlayerPreset::Smplayer => "SMPlayer",
        ExternalPlayerPreset::MpcBe => "MPC-BE",
        ExternalPlayerPreset::MpcHc => "MPC-HC",
        ExternalPlayerPreset::PotPlayer => "PotPlayer",
        ExternalPlayerPreset::Clapper => "Clapper",
        ExternalPlayerPreset::Haruna => "Haruna",
    }
}

/// Returns the default executable name for an [`ExternalPlayerPreset`].
#[must_use]
pub const fn default_executable(preset: ExternalPlayerPreset) -> &'static str {
    match preset {
        ExternalPlayerPreset::Mpv => "mpv",
        ExternalPlayerPreset::Vlc => "vlc",
        ExternalPlayerPreset::Iina => "iina",
        ExternalPlayerPreset::Celluloid => "celluloid",
        ExternalPlayerPreset::Smplayer => "smplayer",
        ExternalPlayerPreset::MpcBe => "mpc-be64",
        ExternalPlayerPreset::MpcHc => "mpc-hc64",
        ExternalPlayerPreset::PotPlayer => "potplayermini64",
        ExternalPlayerPreset::Clapper => "clapper",
        ExternalPlayerPreset::Haruna => "haruna",
    }
}

/// Builds a sanitized [`ExternalPlayerCommand`] for launching `media_url` at `start_offset`.
///
/// # Errors
/// Returns [`PlayerCoordinatorError::InvalidMediaUrl`] if `media_url` does not start with
/// `https://` or `http://` or contains whitespace or control characters.
pub fn build_external_command(
    preset: ExternalPlayerPreset,
    executable_override: Option<&Path>,
    media_url: &str,
    start_offset: Duration,
    playback_rate: Option<f32>,
    extra_args: &[String],
) -> Result<ExternalPlayerCommand, PlayerCoordinatorError> {
    if (!media_url.starts_with("https://") && !media_url.starts_with("http://"))
        || media_url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(PlayerCoordinatorError::InvalidMediaUrl(
            media_url.to_owned(),
        ));
    }

    let executable = executable_override
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(default_executable(preset)));

    let mut args = Vec::new();
    let secs = start_offset.as_secs();
    if matches!(preset, ExternalPlayerPreset::Iina) {
        args.push("--no-stdin".to_owned());
    }
    if secs > 0 {
        match preset {
            ExternalPlayerPreset::Mpv => args.push(format!("--start={secs}")),
            ExternalPlayerPreset::Vlc => args.push(format!("--start-time={secs}")),
            ExternalPlayerPreset::Iina | ExternalPlayerPreset::Celluloid => {
                args.push(format!("--mpv-start={secs}"));
            }
            ExternalPlayerPreset::Smplayer => {
                args.push("-start".to_owned());
                args.push(secs.to_string());
            }
            ExternalPlayerPreset::MpcBe | ExternalPlayerPreset::MpcHc => {
                args.push("/start".to_owned());
                args.push(start_offset.as_millis().to_string());
            }
            ExternalPlayerPreset::PotPlayer => args.push(format!("/seek={secs}")),
            ExternalPlayerPreset::Clapper | ExternalPlayerPreset::Haruna => {}
        }
    }

    if let Some(rate) = playback_rate
        && rate.is_finite()
        && (0.25..=10.0).contains(&rate)
        && (rate - 1.0).abs() > 0.001
    {
        match preset {
            ExternalPlayerPreset::Mpv => args.push(format!("--speed={rate:.2}")),
            ExternalPlayerPreset::Vlc => args.push(format!("--rate={rate:.2}")),
            ExternalPlayerPreset::Iina | ExternalPlayerPreset::Celluloid => {
                args.push(format!("--mpv-speed={rate:.2}"));
            }
            _ => {}
        }
    }

    args.extend(extra_args.iter().cloned());
    args.push(media_url.to_owned());

    Ok(ExternalPlayerCommand { executable, args })
}

/// Searches `executable_override`, `PATH`, and standard OS install directories for `preset`.
#[must_use]
pub fn discover_external_player(
    preset: ExternalPlayerPreset,
    executable_override: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(custom) = executable_override
        && custom.is_file()
    {
        return Some(custom.to_path_buf());
    }

    let names = candidate_executable_names(preset);
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in &names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    well_known_install_paths(preset)
        .into_iter()
        .find(|candidate| candidate.is_file())
}

/// Discovers all installed external media players among the 10 built-in presets.
#[must_use]
pub fn discover_installed_external_players() -> Vec<(ExternalPlayerPreset, PathBuf)> {
    ALL_EXTERNAL_PRESETS
        .iter()
        .filter_map(|&preset| discover_external_player(preset, None).map(|path| (preset, path)))
        .collect()
}

/// Spawns `command` directly via [`Command`] with zero shell interpolation.
///
/// # Errors
/// Returns [`PlayerCoordinatorError::ExternalSpawn`] if the OS fails to start the executable.
pub fn spawn_external_player(
    command: &ExternalPlayerCommand,
) -> Result<Child, PlayerCoordinatorError> {
    Command::new(&command.executable)
        .args(&command.args)
        .spawn()
        .map_err(|err| PlayerCoordinatorError::ExternalSpawn {
            executable: command.executable.clone(),
            detail: err.to_string(),
        })
}

fn candidate_executable_names(preset: ExternalPlayerPreset) -> Vec<String> {
    let base = default_executable(preset);
    #[cfg(target_os = "windows")]
    {
        let mut names = vec![format!("{base}.exe")];
        if matches!(preset, ExternalPlayerPreset::MpcBe) {
            names.push("mpc-be.exe".to_owned());
        } else if matches!(preset, ExternalPlayerPreset::MpcHc) {
            names.push("mpc-hc.exe".to_owned());
        } else if matches!(preset, ExternalPlayerPreset::PotPlayer) {
            names.push("PotPlayerMini64.exe".to_owned());
            names.push("PotPlayerMini.exe".to_owned());
        }
        names
    }
    #[cfg(not(target_os = "windows"))]
    {
        vec![base.to_owned()]
    }
}

fn well_known_install_paths(preset: ExternalPlayerPreset) -> Vec<PathBuf> {
    #[cfg_attr(
        not(any(target_os = "windows", target_os = "macos")),
        allow(unused_mut)
    )]
    let mut paths = Vec::new();
    #[cfg(target_os = "windows")]
    {
        let roots: Vec<PathBuf> = [
            std::env::var_os("ProgramFiles"),
            std::env::var_os("ProgramFiles(x86)"),
            std::env::var_os("LOCALAPPDATA"),
        ]
        .into_iter()
        .flatten()
        .map(PathBuf::from)
        .collect();

        for root in roots {
            match preset {
                ExternalPlayerPreset::Mpv => {
                    paths.push(root.join("mpv").join("mpv.exe"));
                    paths.push(root.join("Programs").join("mpv").join("mpv.exe"));
                }
                ExternalPlayerPreset::Vlc => {
                    paths.push(root.join("VideoLAN").join("VLC").join("vlc.exe"));
                }
                ExternalPlayerPreset::Smplayer => {
                    paths.push(root.join("SMPlayer").join("smplayer.exe"));
                }
                ExternalPlayerPreset::MpcBe => {
                    paths.push(root.join("MPC-BE x64").join("mpc-be64.exe"));
                    paths.push(root.join("MPC-BE").join("mpc-be.exe"));
                }
                ExternalPlayerPreset::MpcHc => {
                    paths.push(root.join("MPC-HC").join("mpc-hc64.exe"));
                    paths.push(root.join("MPC-HC").join("mpc-hc.exe"));
                }
                ExternalPlayerPreset::PotPlayer => {
                    paths.push(
                        root.join("DAUM")
                            .join("PotPlayer")
                            .join("PotPlayerMini64.exe"),
                    );
                    paths.push(
                        root.join("DAUM")
                            .join("PotPlayer")
                            .join("PotPlayerMini.exe"),
                    );
                }
                _ => {}
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        match preset {
            ExternalPlayerPreset::Iina => {
                paths.push(PathBuf::from(
                    "/Applications/IINA.app/Contents/MacOS/iina-cli",
                ));
            }
            ExternalPlayerPreset::Vlc => {
                paths.push(PathBuf::from("/Applications/VLC.app/Contents/MacOS/VLC"));
            }
            ExternalPlayerPreset::Mpv => {
                paths.push(PathBuf::from("/Applications/mpv.app/Contents/MacOS/mpv"));
                paths.push(PathBuf::from("/opt/homebrew/bin/mpv"));
            }
            _ => {}
        }
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let _ = preset;
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_commands_for_all_ten_presets_with_offset_and_rate() {
        for preset in ALL_EXTERNAL_PRESETS {
            assert!(!preset_display_name(preset).is_empty());
            assert!(!default_executable(preset).is_empty());
            let cmd = build_external_command(
                preset,
                None,
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
                Duration::from_secs(95),
                Some(1.5),
                &[],
            )
            .expect("build command");
            assert_eq!(
                cmd.args.last().map(String::as_str),
                Some("https://www.youtube.com/watch?v=dQw4w9WgXcQ")
            );
        }

        let mpv = build_external_command(
            ExternalPlayerPreset::Mpv,
            None,
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            Duration::from_secs(95),
            Some(1.5),
            &["--fs".to_owned()],
        )
        .expect("build mpv");
        assert_eq!(
            mpv.args,
            vec![
                "--start=95",
                "--speed=1.50",
                "--fs",
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
            ]
        );
    }

    #[test]
    fn rejects_non_http_and_injection_urls() {
        assert!(
            build_external_command(
                ExternalPlayerPreset::Vlc,
                None,
                "file:///etc/passwd",
                Duration::ZERO,
                None,
                &[],
            )
            .is_err()
        );
        assert!(
            build_external_command(
                ExternalPlayerPreset::Mpv,
                None,
                "https://example.invalid/video\n--evil",
                Duration::ZERO,
                None,
                &[],
            )
            .is_err()
        );
    }
}
