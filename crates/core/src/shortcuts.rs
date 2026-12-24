//! Remappable keyboard shortcut registry with desktop and Vim presets plus conflict detection.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

/// Physical or logical key code bound inside a [`KeyChord`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyCode {
    /// Letter `A`.
    A,
    /// Letter `B`.
    B,
    /// Letter `C`.
    C,
    /// Letter `D`.
    D,
    /// Letter `E`.
    E,
    /// Letter `F`.
    F,
    /// Letter `G`.
    G,
    /// Letter `H`.
    H,
    /// Letter `I`.
    I,
    /// Letter `J`.
    J,
    /// Letter `K`.
    K,
    /// Letter `L`.
    L,
    /// Letter `M`.
    M,
    /// Letter `N`.
    N,
    /// Letter `O`.
    O,
    /// Letter `P`.
    P,
    /// Letter `Q`.
    Q,
    /// Letter `R`.
    R,
    /// Letter `S`.
    S,
    /// Letter `T`.
    T,
    /// Letter `U`.
    U,
    /// Letter `V`.
    V,
    /// Letter `W`.
    W,
    /// Letter `X`.
    X,
    /// Letter `Y`.
    Y,
    /// Letter `Z`.
    Z,
    /// Top-row digit `0`.
    Digit0,
    /// Top-row digit `1`.
    Digit1,
    /// Top-row digit `2`.
    Digit2,
    /// Top-row digit `3`.
    Digit3,
    /// Top-row digit `4`.
    Digit4,
    /// Top-row digit `5`.
    Digit5,
    /// Top-row digit `6`.
    Digit6,
    /// Top-row digit `7`.
    Digit7,
    /// Top-row digit `8`.
    Digit8,
    /// Top-row digit `9`.
    Digit9,
    /// Space bar.
    Space,
    /// Enter / Return key.
    Enter,
    /// Escape key.
    Escape,
    /// Tab key.
    Tab,
    /// Backspace key.
    Backspace,
    /// Delete key.
    Delete,
    /// Home key.
    Home,
    /// End key.
    End,
    /// Page Up key.
    PageUp,
    /// Page Down key.
    PageDown,
    /// Up arrow key.
    ArrowUp,
    /// Down arrow key.
    ArrowDown,
    /// Left arrow key.
    ArrowLeft,
    /// Right arrow key.
    ArrowRight,
    /// Comma key (`,`).
    Comma,
    /// Period key (`.`).
    Period,
    /// Slash key (`/`).
    Slash,
    /// Semicolon key (`;`).
    Semicolon,
    /// Left bracket key (`[`).
    BracketLeft,
    /// Right bracket key (`]`).
    BracketRight,
    /// Minus key (`-`).
    Minus,
    /// Equals key (`=`).
    Equal,
    /// Function key `F1`.
    F1,
    /// Function key `F2`.
    F2,
    /// Function key `F3`.
    F3,
    /// Function key `F4`.
    F4,
    /// Function key `F5`.
    F5,
    /// Function key `F6`.
    F6,
    /// Function key `F7`.
    F7,
    /// Function key `F8`.
    F8,
    /// Function key `F9`.
    F9,
    /// Function key `F10`.
    F10,
    /// Function key `F11`.
    F11,
    /// Function key `F12`.
    F12,
    /// Hardware media play/pause key.
    MediaPlayPause,
    /// Hardware media next track key.
    MediaNext,
    /// Hardware media previous track key.
    MediaPrev,
    /// Hardware media stop key.
    MediaStop,
}

impl KeyCode {
    /// Canonical string token for serialization and UI keycap display.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
            Self::E => "E",
            Self::F => "F",
            Self::G => "G",
            Self::H => "H",
            Self::I => "I",
            Self::J => "J",
            Self::K => "K",
            Self::L => "L",
            Self::M => "M",
            Self::N => "N",
            Self::O => "O",
            Self::P => "P",
            Self::Q => "Q",
            Self::R => "R",
            Self::S => "S",
            Self::T => "T",
            Self::U => "U",
            Self::V => "V",
            Self::W => "W",
            Self::X => "X",
            Self::Y => "Y",
            Self::Z => "Z",
            Self::Digit0 => "0",
            Self::Digit1 => "1",
            Self::Digit2 => "2",
            Self::Digit3 => "3",
            Self::Digit4 => "4",
            Self::Digit5 => "5",
            Self::Digit6 => "6",
            Self::Digit7 => "7",
            Self::Digit8 => "8",
            Self::Digit9 => "9",
            Self::Space => "Space",
            Self::Enter => "Enter",
            Self::Escape => "Escape",
            Self::Tab => "Tab",
            Self::Backspace => "Backspace",
            Self::Delete => "Delete",
            Self::Home => "Home",
            Self::End => "End",
            Self::PageUp => "PageUp",
            Self::PageDown => "PageDown",
            Self::ArrowUp => "ArrowUp",
            Self::ArrowDown => "ArrowDown",
            Self::ArrowLeft => "ArrowLeft",
            Self::ArrowRight => "ArrowRight",
            Self::Comma => "Comma",
            Self::Period => "Period",
            Self::Slash => "Slash",
            Self::Semicolon => "Semicolon",
            Self::BracketLeft => "BracketLeft",
            Self::BracketRight => "BracketRight",
            Self::Minus => "Minus",
            Self::Equal => "Equal",
            Self::F1 => "F1",
            Self::F2 => "F2",
            Self::F3 => "F3",
            Self::F4 => "F4",
            Self::F5 => "F5",
            Self::F6 => "F6",
            Self::F7 => "F7",
            Self::F8 => "F8",
            Self::F9 => "F9",
            Self::F10 => "F10",
            Self::F11 => "F11",
            Self::F12 => "F12",
            Self::MediaPlayPause => "MediaPlayPause",
            Self::MediaNext => "MediaNext",
            Self::MediaPrev => "MediaPrev",
            Self::MediaStop => "MediaStop",
        }
    }
}

impl fmt::Display for KeyCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing a [`KeyChord`] string fails.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseKeyChordError {
    /// Chord string was empty.
    #[error("key chord must not be empty")]
    Empty,
    /// Modifier token was not recognized.
    #[error("unknown modifier token: {0}")]
    UnknownModifier(String),
    /// Key token was not recognized.
    #[error("unknown key token: {0}")]
    UnknownKey(String),
}

impl FromStr for KeyCode {
    type Err = ParseKeyChordError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "a" => Ok(Self::A),
            "b" => Ok(Self::B),
            "c" => Ok(Self::C),
            "d" => Ok(Self::D),
            "e" => Ok(Self::E),
            "f" => Ok(Self::F),
            "g" => Ok(Self::G),
            "h" => Ok(Self::H),
            "i" => Ok(Self::I),
            "j" => Ok(Self::J),
            "k" => Ok(Self::K),
            "l" => Ok(Self::L),
            "m" => Ok(Self::M),
            "n" => Ok(Self::N),
            "o" => Ok(Self::O),
            "p" => Ok(Self::P),
            "q" => Ok(Self::Q),
            "r" => Ok(Self::R),
            "s" => Ok(Self::S),
            "t" => Ok(Self::T),
            "u" => Ok(Self::U),
            "v" => Ok(Self::V),
            "w" => Ok(Self::W),
            "x" => Ok(Self::X),
            "y" => Ok(Self::Y),
            "z" => Ok(Self::Z),
            "0" | "digit0" => Ok(Self::Digit0),
            "1" | "digit1" => Ok(Self::Digit1),
            "2" | "digit2" => Ok(Self::Digit2),
            "3" | "digit3" => Ok(Self::Digit3),
            "4" | "digit4" => Ok(Self::Digit4),
            "5" | "digit5" => Ok(Self::Digit5),
            "6" | "digit6" => Ok(Self::Digit6),
            "7" | "digit7" => Ok(Self::Digit7),
            "8" | "digit8" => Ok(Self::Digit8),
            "9" | "digit9" => Ok(Self::Digit9),
            "space" => Ok(Self::Space),
            "enter" | "return" => Ok(Self::Enter),
            "escape" | "esc" => Ok(Self::Escape),
            "tab" => Ok(Self::Tab),
            "backspace" => Ok(Self::Backspace),
            "delete" | "del" => Ok(Self::Delete),
            "home" => Ok(Self::Home),
            "end" => Ok(Self::End),
            "pageup" => Ok(Self::PageUp),
            "pagedown" => Ok(Self::PageDown),
            "arrowup" | "up" => Ok(Self::ArrowUp),
            "arrowdown" | "down" => Ok(Self::ArrowDown),
            "arrowleft" | "left" => Ok(Self::ArrowLeft),
            "arrowright" | "right" => Ok(Self::ArrowRight),
            "comma" | "," => Ok(Self::Comma),
            "period" | "." => Ok(Self::Period),
            "slash" | "/" => Ok(Self::Slash),
            "semicolon" | ";" => Ok(Self::Semicolon),
            "bracketleft" | "[" => Ok(Self::BracketLeft),
            "bracketright" | "]" => Ok(Self::BracketRight),
            "minus" | "-" => Ok(Self::Minus),
            "equal" | "=" => Ok(Self::Equal),
            "f1" => Ok(Self::F1),
            "f2" => Ok(Self::F2),
            "f3" => Ok(Self::F3),
            "f4" => Ok(Self::F4),
            "f5" => Ok(Self::F5),
            "f6" => Ok(Self::F6),
            "f7" => Ok(Self::F7),
            "f8" => Ok(Self::F8),
            "f9" => Ok(Self::F9),
            "f10" => Ok(Self::F10),
            "f11" => Ok(Self::F11),
            "f12" => Ok(Self::F12),
            "mediaplaypause" => Ok(Self::MediaPlayPause),
            "medianext" => Ok(Self::MediaNext),
            "mediaprev" => Ok(Self::MediaPrev),
            "mediastop" => Ok(Self::MediaStop),
            other => Err(ParseKeyChordError::UnknownKey(other.to_owned())),
        }
    }
}

/// Modifier key combination held alongside a [`KeyCode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Modifiers {
    /// Control (or Command on macOS when mapped to primary modifier).
    pub ctrl: bool,
    /// Alt / Option modifier.
    pub alt: bool,
    /// Shift modifier.
    pub shift: bool,
    /// Meta / Super / Command modifier.
    pub meta: bool,
}

impl Modifiers {
    /// No modifier keys pressed.
    pub const NONE: Self = Self {
        ctrl: false,
        alt: false,
        shift: false,
        meta: false,
    };
    /// Control modifier only.
    pub const CTRL: Self = Self {
        ctrl: true,
        alt: false,
        shift: false,
        meta: false,
    };
    /// Alt modifier only.
    pub const ALT: Self = Self {
        ctrl: false,
        alt: true,
        shift: false,
        meta: false,
    };
    /// Shift modifier only.
    pub const SHIFT: Self = Self {
        ctrl: false,
        alt: false,
        shift: true,
        meta: false,
    };
    /// Control + Shift modifiers.
    pub const CTRL_SHIFT: Self = Self {
        ctrl: true,
        alt: false,
        shift: true,
        meta: false,
    };
}

/// Complete key combination (`modifiers + key`) assigned to a [`ShortcutAction`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyChord {
    /// Primary key.
    pub key: KeyCode,
    /// Held modifiers.
    pub modifiers: Modifiers,
}

impl KeyChord {
    /// Creates a chord with no modifiers.
    #[must_use]
    pub const fn bare(key: KeyCode) -> Self {
        Self {
            key,
            modifiers: Modifiers::NONE,
        }
    }

    /// Creates a chord with explicit `modifiers`.
    #[must_use]
    pub const fn new(key: KeyCode, modifiers: Modifiers) -> Self {
        Self { key, modifiers }
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.modifiers.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.modifiers.alt {
            f.write_str("Alt+")?;
        }
        if self.modifiers.shift {
            f.write_str("Shift+")?;
        }
        if self.modifiers.meta {
            f.write_str("Meta+")?;
        }
        f.write_str(self.key.as_str())
    }
}

impl FromStr for KeyChord {
    type Err = ParseKeyChordError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err(ParseKeyChordError::Empty);
        }
        let parts: Vec<&str> = trimmed.split('+').map(str::trim).collect();
        let Some((last, mods)) = parts.split_last() else {
            return Err(ParseKeyChordError::Empty);
        };
        let mut modifiers = Modifiers::NONE;
        for token in mods {
            match token.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => modifiers.ctrl = true,
                "alt" | "option" => modifiers.alt = true,
                "shift" => modifiers.shift = true,
                "meta" | "cmd" | "super" => modifiers.meta = true,
                other => return Err(ParseKeyChordError::UnknownModifier(other.to_owned())),
            }
        }
        let key = KeyCode::from_str(last)?;
        Ok(Self { key, modifiers })
    }
}

impl Serialize for KeyChord {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for KeyChord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::from_str(&raw).map_err(serde::de::Error::custom)
    }
}

/// Active focus scope determining when a shortcut triggers and whether two bindings conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShortcutScope {
    /// Active across every view in the window.
    Global,
    /// Active while the Watch stage / video player has focus.
    Player,
    /// Active in browsing views (feeds, channels, playlists, history, search).
    BrowseList,
}

impl ShortcutScope {
    /// Returns `true` when two scopes can be active simultaneously and thus collide on the same chord.
    #[must_use]
    pub const fn overlaps(self, other: Self) -> bool {
        matches!(self, Self::Global)
            || matches!(other, Self::Global)
            || matches!(
                (self, other),
                (Self::Player, Self::Player) | (Self::BrowseList, Self::BrowseList)
            )
    }
}

/// Built-in keyboard shortcut layout preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShortcutPreset {
    /// Standard desktop video player and multi-tab navigation shortcuts.
    #[default]
    DefaultDesktop,
    /// Vim-inspired modal list and tab navigation shortcuts paired with player controls.
    VimNavigation,
}

/// Policy controlling how [`ShortcutRegistry::bind`] handles an existing colliding binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictPolicy {
    /// Reject the new binding and return [`ShortcutConflict`].
    Reject,
    /// Unbind any conflicting action in an overlapping scope and assign the new chord.
    ReassignAndUnbindExisting,
}

/// Every remappable command in Ecclesia Tube.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShortcutAction {
    /// Toggle play / pause (primary).
    PlayPause,
    /// Toggle play / pause (secondary key, such as `K`).
    PlayPauseAlt,
    /// Seek backward by `skip_interval_secs`.
    SeekBackward,
    /// Seek forward by `skip_interval_secs`.
    SeekForward,
    /// Seek backward by `2x skip_interval_secs`.
    SeekBackwardLong,
    /// Seek forward by `2x skip_interval_secs`.
    SeekForwardLong,
    /// Jump to previous chapter.
    PrevChapter,
    /// Jump to next chapter.
    NextChapter,
    /// Decrease playback speed.
    SpeedDown,
    /// Increase playback speed.
    SpeedUp,
    /// Reset playback speed to `1.0x`.
    SpeedReset,
    /// Increase volume by 5%.
    VolumeUp,
    /// Decrease volume by 5%.
    VolumeDown,
    /// Toggle audio mute.
    ToggleMute,
    /// Toggle captions/subtitles.
    ToggleCaptions,
    /// Increase caption font size.
    CaptionSizeUp,
    /// Decrease caption font size.
    CaptionSizeDown,
    /// Toggle OS fullscreen playback.
    ToggleFullscreen,
    /// Toggle viewport full-window playback.
    ToggleFullWindow,
    /// Exit full-window or modal overlay.
    ExitOverlay,
    /// Toggle cinema theatre mode.
    ToggleTheatre,
    /// Toggle docked corner mini-player.
    ToggleMiniPlayer,
    /// Toggle floating picture-in-picture window.
    TogglePip,
    /// Seek to 0% (beginning of video).
    SeekStart,
    /// Seek to end of video.
    SeekEnd,
    /// Seek to 10% of duration.
    SeekPercent10,
    /// Seek to 20% of duration.
    SeekPercent20,
    /// Seek to 30% of duration.
    SeekPercent30,
    /// Seek to 40% of duration.
    SeekPercent40,
    /// Seek to 50% of duration.
    SeekPercent50,
    /// Seek to 60% of duration.
    SeekPercent60,
    /// Seek to 70% of duration.
    SeekPercent70,
    /// Seek to 80% of duration.
    SeekPercent80,
    /// Seek to 90% of duration.
    SeekPercent90,
    /// Step backward one video frame while paused.
    PrevFrame,
    /// Step forward one video frame while paused.
    NextFrame,
    /// Toggle Stats for Nerds telemetry overlay.
    ToggleStatsForNerds,
    /// Capture current frame screenshot.
    TakeScreenshot,
    /// Play next item in Watch Queue or playlist.
    NextVideo,
    /// Play previous item in Watch Queue or playlist.
    PrevVideo,
    /// Mark A-B loop start timestamp.
    SetAbLoopStart,
    /// Mark A-B loop end timestamp.
    SetAbLoopEnd,
    /// Clear active A-B loop.
    ClearAbLoop,
    /// Toggle interactive transcript panel.
    ToggleTranscript,
    /// Unskip the most recently skipped SponsorBlock segment.
    SponsorBlockUnskip,
    /// Toggle lights-out cinema backdrop dimming.
    ToggleCinemaDimming,
    /// Toggle audio volume booster (`1x..=10x`).
    ToggleVolumeBoost,
    /// Toggle real-time video color filters.
    ToggleVideoFilters,
    /// Toggle whole-video repeat loop.
    ToggleLoopVideo,
    /// Flip video horizontally (mirror).
    FlipVideoHorizontal,
    /// Rotate video 90 degrees clockwise.
    RotateVideo90,
    /// Increase playback speed by fine `speed_step`.
    SpeedIncrementFine,
    /// Decrease playback speed by fine `speed_step`.
    SpeedDecrementFine,
    /// Capture frame-accurate screenshot via the enhancement pipeline.
    CaptureScreenshot,
    /// Open centered Command Palette (`Ctrl+K`).
    OpenCommandPalette,
    /// Focus top search bar.
    FocusSearch,
    /// Open keyboard shortcuts reference dialog.
    ShowShortcutsHelp,
    /// Navigate back in active tab history.
    NavigateBack,
    /// Navigate forward in active tab history.
    NavigateForward,
    /// Refresh current subscription feed or page.
    RefreshFeed,
    /// Open Settings window/view.
    OpenSettings,
    /// Open Watch History view.
    OpenHistory,
    /// Open Ephemeral Watch Queue drawer/view.
    ToggleQueueDrawer,
    /// Open a new desktop tab.
    NewTab,
    /// Close active tab.
    CloseTab,
    /// Switch to next tab.
    NextTab,
    /// Switch to previous tab.
    PrevTab,
    /// Reopen most recently closed tab.
    ReopenClosedTab,
    /// Increase UI zoom level.
    ZoomIn,
    /// Decrease UI zoom level.
    ZoomOut,
    /// Reset UI zoom level to 100%.
    ZoomReset,
    /// Focus in-page search box.
    FindInPage,
    /// Mark focused video card as watched.
    MarkWatched,
    /// Move list focus down one item.
    ListMoveDown,
    /// Move list focus up one item.
    ListMoveUp,
    /// Open focused list item.
    ListOpenSelected,
    /// Jump to top of list.
    ListTop,
    /// Jump to bottom of list.
    ListBottom,
}

impl ShortcutAction {
    /// All supported shortcut actions in stable ordering.
    pub const ALL: [Self; 78] = [
        Self::PlayPause,
        Self::PlayPauseAlt,
        Self::SeekBackward,
        Self::SeekForward,
        Self::SeekBackwardLong,
        Self::SeekForwardLong,
        Self::PrevChapter,
        Self::NextChapter,
        Self::SpeedDown,
        Self::SpeedUp,
        Self::SpeedReset,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::ToggleMute,
        Self::ToggleCaptions,
        Self::CaptionSizeUp,
        Self::CaptionSizeDown,
        Self::ToggleFullscreen,
        Self::ToggleFullWindow,
        Self::ExitOverlay,
        Self::ToggleTheatre,
        Self::ToggleMiniPlayer,
        Self::TogglePip,
        Self::SeekStart,
        Self::SeekEnd,
        Self::SeekPercent10,
        Self::SeekPercent20,
        Self::SeekPercent30,
        Self::SeekPercent40,
        Self::SeekPercent50,
        Self::SeekPercent60,
        Self::SeekPercent70,
        Self::SeekPercent80,
        Self::SeekPercent90,
        Self::PrevFrame,
        Self::NextFrame,
        Self::ToggleStatsForNerds,
        Self::TakeScreenshot,
        Self::NextVideo,
        Self::PrevVideo,
        Self::SetAbLoopStart,
        Self::SetAbLoopEnd,
        Self::ClearAbLoop,
        Self::ToggleTranscript,
        Self::SponsorBlockUnskip,
        Self::ToggleCinemaDimming,
        Self::ToggleVolumeBoost,
        Self::ToggleVideoFilters,
        Self::ToggleLoopVideo,
        Self::FlipVideoHorizontal,
        Self::RotateVideo90,
        Self::SpeedIncrementFine,
        Self::SpeedDecrementFine,
        Self::CaptureScreenshot,
        Self::OpenCommandPalette,
        Self::FocusSearch,
        Self::ShowShortcutsHelp,
        Self::NavigateBack,
        Self::NavigateForward,
        Self::RefreshFeed,
        Self::OpenSettings,
        Self::OpenHistory,
        Self::ToggleQueueDrawer,
        Self::NewTab,
        Self::CloseTab,
        Self::NextTab,
        Self::PrevTab,
        Self::ReopenClosedTab,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ZoomReset,
        Self::FindInPage,
        Self::MarkWatched,
        Self::ListMoveDown,
        Self::ListMoveUp,
        Self::ListOpenSelected,
        Self::ListTop,
        Self::ListBottom,
    ];

    /// Execution scope used to resolve chords and detect conflicts.
    #[must_use]
    pub const fn scope(self) -> ShortcutScope {
        match self {
            Self::OpenCommandPalette
            | Self::FocusSearch
            | Self::ShowShortcutsHelp
            | Self::NavigateBack
            | Self::NavigateForward
            | Self::OpenSettings
            | Self::OpenHistory
            | Self::ToggleQueueDrawer
            | Self::NewTab
            | Self::CloseTab
            | Self::NextTab
            | Self::PrevTab
            | Self::ReopenClosedTab
            | Self::ZoomIn
            | Self::ZoomOut
            | Self::ZoomReset
            | Self::FindInPage
            | Self::ExitOverlay => ShortcutScope::Global,
            Self::RefreshFeed
            | Self::MarkWatched
            | Self::ListMoveDown
            | Self::ListMoveUp
            | Self::ListOpenSelected
            | Self::ListTop
            | Self::ListBottom => ShortcutScope::BrowseList,
            _ => ShortcutScope::Player,
        }
    }
}

/// Collision between two actions mapped to the same [`KeyChord`] in overlapping scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("shortcut conflict on {chord}: {existing:?} collides with {incoming:?}")]
pub struct ShortcutConflict {
    /// Colliding key chord.
    pub chord: KeyChord,
    /// Action that already owned `chord`.
    pub existing: ShortcutAction,
    /// Action attempting to claim `chord`.
    pub incoming: ShortcutAction,
}

/// Runtime keyboard shortcut registry supporting presets, remapping, and conflict detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutRegistry {
    preset: ShortcutPreset,
    bindings: BTreeMap<ShortcutAction, KeyChord>,
}

impl Default for ShortcutRegistry {
    fn default() -> Self {
        Self::from_preset(ShortcutPreset::DefaultDesktop)
    }
}

impl ShortcutRegistry {
    /// Constructs a conflict-free registry populated from `preset`.
    #[must_use]
    pub fn from_preset(preset: ShortcutPreset) -> Self {
        let bindings = preset_bindings(preset);
        Self { preset, bindings }
    }

    /// Returns the active base [`ShortcutPreset`].
    #[must_use]
    pub const fn preset(&self) -> ShortcutPreset {
        self.preset
    }

    /// Applies persisted custom bindings and explicitly unbound actions on top of the active preset.
    pub fn apply_overrides(
        &mut self,
        custom: &BTreeMap<ShortcutAction, KeyChord>,
        unbound: &BTreeSet<ShortcutAction>,
    ) {
        for action in unbound {
            self.bindings.remove(action);
        }
        for (&action, &chord) in custom {
            if !unbound.contains(&action) {
                self.bindings.insert(action, chord);
            }
        }
    }

    /// Exports only the diff relative to the active base preset for compact settings persistence.
    #[must_use]
    pub fn to_overrides(&self) -> (BTreeMap<ShortcutAction, KeyChord>, BTreeSet<ShortcutAction>) {
        let defaults = preset_bindings(self.preset);
        let mut custom = BTreeMap::new();
        let mut unbound = BTreeSet::new();

        for action in ShortcutAction::ALL {
            match (self.bindings.get(&action), defaults.get(&action)) {
                (Some(&cur), Some(&def)) if cur != def => {
                    custom.insert(action, cur);
                }
                (Some(&cur), None) => {
                    custom.insert(action, cur);
                }
                (None, Some(_)) => {
                    unbound.insert(action);
                }
                _ => {}
            }
        }
        (custom, unbound)
    }

    /// Assigns `chord` to `action` under `policy`.
    ///
    /// # Errors
    /// Returns [`ShortcutConflict`] when `policy == ConflictPolicy::Reject` and another action
    /// in an overlapping [`ShortcutScope`] already owns `chord`.
    pub fn bind(
        &mut self,
        action: ShortcutAction,
        chord: KeyChord,
        policy: ConflictPolicy,
    ) -> Result<(), ShortcutConflict> {
        let colliding: Vec<ShortcutAction> = self
            .bindings
            .iter()
            .filter_map(|(&other, &other_chord)| {
                if other != action && other_chord == chord && other.scope().overlaps(action.scope())
                {
                    Some(other)
                } else {
                    None
                }
            })
            .collect();

        if let Some(&first) = colliding.first() {
            match policy {
                ConflictPolicy::Reject => {
                    return Err(ShortcutConflict {
                        chord,
                        existing: first,
                        incoming: action,
                    });
                }
                ConflictPolicy::ReassignAndUnbindExisting => {
                    for other in colliding {
                        self.bindings.remove(&other);
                    }
                }
            }
        }

        self.bindings.insert(action, chord);
        Ok(())
    }

    /// Removes any key binding for `action`.
    pub fn unbind(&mut self, action: ShortcutAction) {
        self.bindings.remove(&action);
    }

    /// Restores `action` to its default chord in the active preset.
    pub fn reset_action(&mut self, action: ShortcutAction) {
        let defaults = preset_bindings(self.preset);
        match defaults.get(&action) {
            Some(&chord) => {
                self.bindings.insert(action, chord);
            }
            None => {
                self.bindings.remove(&action);
            }
        }
    }

    /// Resets all actions to the active preset defaults.
    pub fn reset_all(&mut self) {
        self.bindings = preset_bindings(self.preset);
    }

    /// Scans the registry and returns every conflicting pair of bindings in overlapping scopes.
    #[must_use]
    pub fn detect_conflicts(&self) -> Vec<ShortcutConflict> {
        let items: Vec<(ShortcutAction, KeyChord)> =
            self.bindings.iter().map(|(&a, &c)| (a, c)).collect();
        let mut conflicts = Vec::new();
        for (idx, &(left_action, left_chord)) in items.iter().enumerate() {
            for &(right_action, right_chord) in items.iter().skip(idx + 1) {
                if left_chord == right_chord && left_action.scope().overlaps(right_action.scope()) {
                    conflicts.push(ShortcutConflict {
                        chord: left_chord,
                        existing: left_action,
                        incoming: right_action,
                    });
                }
            }
        }
        conflicts
    }

    /// Resolves `chord` in the given `scope`, preferring scope-local bindings before global ones.
    #[must_use]
    pub fn lookup(&self, chord: &KeyChord, scope: ShortcutScope) -> Option<ShortcutAction> {
        let mut global_match = None;
        for (&action, &bound) in &self.bindings {
            if bound != *chord {
                continue;
            }
            if action.scope() == scope {
                return Some(action);
            }
            if action.scope() == ShortcutScope::Global {
                global_match = Some(action);
            }
        }
        global_match
    }

    /// Returns the currently bound chord for `action`, if any.
    #[must_use]
    pub fn chord_for(&self, action: ShortcutAction) -> Option<KeyChord> {
        self.bindings.get(&action).copied()
    }

    /// Returns all known actions paired with their active chord (or `None` if unbound).
    #[must_use]
    pub fn all_bindings(&self) -> Vec<(ShortcutAction, Option<KeyChord>)> {
        ShortcutAction::ALL
            .iter()
            .map(|&action| (action, self.chord_for(action)))
            .collect()
    }
}

fn preset_bindings(preset: ShortcutPreset) -> BTreeMap<ShortcutAction, KeyChord> {
    let mut map = BTreeMap::new();
    let pairs: &[(ShortcutAction, KeyChord)] = &[
        // Player core
        (ShortcutAction::PlayPause, KeyChord::bare(KeyCode::Space)),
        (ShortcutAction::PlayPauseAlt, KeyChord::bare(KeyCode::K)),
        (
            ShortcutAction::SeekBackward,
            KeyChord::bare(KeyCode::ArrowLeft),
        ),
        (
            ShortcutAction::SeekForward,
            KeyChord::bare(KeyCode::ArrowRight),
        ),
        (ShortcutAction::SeekBackwardLong, KeyChord::bare(KeyCode::J)),
        (ShortcutAction::SeekForwardLong, KeyChord::bare(KeyCode::L)),
        (
            ShortcutAction::PrevChapter,
            KeyChord::new(KeyCode::ArrowLeft, Modifiers::CTRL),
        ),
        (
            ShortcutAction::NextChapter,
            KeyChord::new(KeyCode::ArrowRight, Modifiers::CTRL),
        ),
        (
            ShortcutAction::SpeedDown,
            KeyChord::new(KeyCode::Comma, Modifiers::SHIFT),
        ),
        (
            ShortcutAction::SpeedUp,
            KeyChord::new(KeyCode::Period, Modifiers::SHIFT),
        ),
        (
            ShortcutAction::SpeedReset,
            KeyChord::new(KeyCode::Digit0, Modifiers::ALT),
        ),
        (ShortcutAction::VolumeUp, KeyChord::bare(KeyCode::ArrowUp)),
        (
            ShortcutAction::VolumeDown,
            KeyChord::bare(KeyCode::ArrowDown),
        ),
        (ShortcutAction::ToggleMute, KeyChord::bare(KeyCode::M)),
        (ShortcutAction::ToggleCaptions, KeyChord::bare(KeyCode::C)),
        (
            ShortcutAction::CaptionSizeUp,
            KeyChord::new(KeyCode::Equal, Modifiers::SHIFT),
        ),
        (
            ShortcutAction::CaptionSizeDown,
            KeyChord::new(KeyCode::Minus, Modifiers::SHIFT),
        ),
        (ShortcutAction::ToggleFullscreen, KeyChord::bare(KeyCode::F)),
        (ShortcutAction::ToggleFullWindow, KeyChord::bare(KeyCode::S)),
        (ShortcutAction::ExitOverlay, KeyChord::bare(KeyCode::Escape)),
        (ShortcutAction::ToggleTheatre, KeyChord::bare(KeyCode::T)),
        (ShortcutAction::ToggleMiniPlayer, KeyChord::bare(KeyCode::W)),
        (ShortcutAction::TogglePip, KeyChord::bare(KeyCode::I)),
        (ShortcutAction::SeekStart, KeyChord::bare(KeyCode::Home)),
        (ShortcutAction::SeekEnd, KeyChord::bare(KeyCode::End)),
        (
            ShortcutAction::SeekPercent10,
            KeyChord::bare(KeyCode::Digit1),
        ),
        (
            ShortcutAction::SeekPercent20,
            KeyChord::bare(KeyCode::Digit2),
        ),
        (
            ShortcutAction::SeekPercent30,
            KeyChord::bare(KeyCode::Digit3),
        ),
        (
            ShortcutAction::SeekPercent40,
            KeyChord::bare(KeyCode::Digit4),
        ),
        (
            ShortcutAction::SeekPercent50,
            KeyChord::bare(KeyCode::Digit5),
        ),
        (
            ShortcutAction::SeekPercent60,
            KeyChord::bare(KeyCode::Digit6),
        ),
        (
            ShortcutAction::SeekPercent70,
            KeyChord::bare(KeyCode::Digit7),
        ),
        (
            ShortcutAction::SeekPercent80,
            KeyChord::bare(KeyCode::Digit8),
        ),
        (
            ShortcutAction::SeekPercent90,
            KeyChord::bare(KeyCode::Digit9),
        ),
        (ShortcutAction::PrevFrame, KeyChord::bare(KeyCode::Comma)),
        (ShortcutAction::NextFrame, KeyChord::bare(KeyCode::Period)),
        (
            ShortcutAction::ToggleStatsForNerds,
            KeyChord::bare(KeyCode::D),
        ),
        (ShortcutAction::TakeScreenshot, KeyChord::bare(KeyCode::U)),
        (
            ShortcutAction::NextVideo,
            KeyChord::new(KeyCode::N, Modifiers::SHIFT),
        ),
        (
            ShortcutAction::PrevVideo,
            KeyChord::new(KeyCode::P, Modifiers::SHIFT),
        ),
        (
            ShortcutAction::SetAbLoopStart,
            KeyChord::bare(KeyCode::BracketLeft),
        ),
        (
            ShortcutAction::SetAbLoopEnd,
            KeyChord::bare(KeyCode::BracketRight),
        ),
        (
            ShortcutAction::ClearAbLoop,
            KeyChord::new(KeyCode::BracketRight, Modifiers::SHIFT),
        ),
        (
            ShortcutAction::ToggleTranscript,
            KeyChord::new(KeyCode::T, Modifiers::SHIFT),
        ),
        (
            ShortcutAction::SponsorBlockUnskip,
            KeyChord::new(KeyCode::U, Modifiers::SHIFT),
        ),
        (
            ShortcutAction::ToggleCinemaDimming,
            KeyChord::new(KeyCode::C, Modifiers::ALT),
        ),
        (
            ShortcutAction::ToggleVolumeBoost,
            KeyChord::new(KeyCode::B, Modifiers::ALT),
        ),
        (
            ShortcutAction::ToggleVideoFilters,
            KeyChord::new(KeyCode::V, Modifiers::ALT),
        ),
        (
            ShortcutAction::ToggleLoopVideo,
            KeyChord::new(KeyCode::L, Modifiers::SHIFT),
        ),
        (
            ShortcutAction::FlipVideoHorizontal,
            KeyChord::new(KeyCode::F, Modifiers::ALT),
        ),
        (
            ShortcutAction::RotateVideo90,
            KeyChord::new(KeyCode::R, Modifiers::ALT),
        ),
        (
            ShortcutAction::SpeedIncrementFine,
            KeyChord::new(KeyCode::Period, Modifiers::ALT),
        ),
        (
            ShortcutAction::SpeedDecrementFine,
            KeyChord::new(KeyCode::Comma, Modifiers::ALT),
        ),
        (
            ShortcutAction::CaptureScreenshot,
            KeyChord::new(KeyCode::S, Modifiers::ALT),
        ),
        // Global shell & tab navigation
        (
            ShortcutAction::OpenCommandPalette,
            KeyChord::new(KeyCode::K, Modifiers::CTRL),
        ),
        (
            ShortcutAction::FocusSearch,
            KeyChord::new(KeyCode::L, Modifiers::CTRL),
        ),
        (
            ShortcutAction::ShowShortcutsHelp,
            KeyChord::new(KeyCode::Slash, Modifiers::SHIFT),
        ),
        (
            ShortcutAction::NavigateBack,
            KeyChord::new(KeyCode::ArrowLeft, Modifiers::ALT),
        ),
        (
            ShortcutAction::NavigateForward,
            KeyChord::new(KeyCode::ArrowRight, Modifiers::ALT),
        ),
        (
            ShortcutAction::OpenSettings,
            KeyChord::new(KeyCode::Comma, Modifiers::CTRL),
        ),
        (
            ShortcutAction::OpenHistory,
            KeyChord::new(KeyCode::H, Modifiers::CTRL),
        ),
        (
            ShortcutAction::ToggleQueueDrawer,
            KeyChord::new(KeyCode::Q, Modifiers::CTRL),
        ),
        (
            ShortcutAction::NewTab,
            KeyChord::new(KeyCode::T, Modifiers::CTRL),
        ),
        (
            ShortcutAction::CloseTab,
            KeyChord::new(KeyCode::W, Modifiers::CTRL),
        ),
        (
            ShortcutAction::NextTab,
            KeyChord::new(KeyCode::Tab, Modifiers::CTRL),
        ),
        (
            ShortcutAction::PrevTab,
            KeyChord::new(KeyCode::Tab, Modifiers::CTRL_SHIFT),
        ),
        (
            ShortcutAction::ReopenClosedTab,
            KeyChord::new(KeyCode::T, Modifiers::CTRL_SHIFT),
        ),
        (
            ShortcutAction::ZoomIn,
            KeyChord::new(KeyCode::Equal, Modifiers::CTRL),
        ),
        (
            ShortcutAction::ZoomOut,
            KeyChord::new(KeyCode::Minus, Modifiers::CTRL),
        ),
        (
            ShortcutAction::ZoomReset,
            KeyChord::new(KeyCode::Digit0, Modifiers::CTRL),
        ),
        (
            ShortcutAction::FindInPage,
            KeyChord::new(KeyCode::F, Modifiers::CTRL),
        ),
        // Browse list scope
        (ShortcutAction::RefreshFeed, KeyChord::bare(KeyCode::R)),
        (
            ShortcutAction::MarkWatched,
            KeyChord::new(KeyCode::W, Modifiers::SHIFT),
        ),
        (
            ShortcutAction::ListMoveDown,
            KeyChord::bare(KeyCode::ArrowDown),
        ),
        (ShortcutAction::ListMoveUp, KeyChord::bare(KeyCode::ArrowUp)),
        (
            ShortcutAction::ListOpenSelected,
            KeyChord::bare(KeyCode::Enter),
        ),
        (ShortcutAction::ListTop, KeyChord::bare(KeyCode::Home)),
        (ShortcutAction::ListBottom, KeyChord::bare(KeyCode::End)),
    ];

    for &(action, chord) in pairs {
        map.insert(action, chord);
    }

    if matches!(preset, ShortcutPreset::VimNavigation) {
        map.insert(ShortcutAction::ListMoveDown, KeyChord::bare(KeyCode::J));
        map.insert(ShortcutAction::ListMoveUp, KeyChord::bare(KeyCode::K));
        map.insert(ShortcutAction::ListOpenSelected, KeyChord::bare(KeyCode::O));
        map.insert(ShortcutAction::ListTop, KeyChord::bare(KeyCode::G));
        map.insert(
            ShortcutAction::ListBottom,
            KeyChord::new(KeyCode::G, Modifiers::SHIFT),
        );
        map.insert(
            ShortcutAction::FocusSearch,
            KeyChord::new(KeyCode::Slash, Modifiers::CTRL),
        );
        map.insert(
            ShortcutAction::PrevTab,
            KeyChord::new(KeyCode::H, Modifiers::ALT),
        );
        map.insert(
            ShortcutAction::NextTab,
            KeyChord::new(KeyCode::L, Modifiers::ALT),
        );
        map.insert(
            ShortcutAction::NavigateBack,
            KeyChord::new(KeyCode::BracketLeft, Modifiers::CTRL),
        );
        map.insert(
            ShortcutAction::NavigateForward,
            KeyChord::new(KeyCode::BracketRight, Modifiers::CTRL),
        );
    }

    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_and_vim_presets_have_zero_conflicts() {
        let desktop = ShortcutRegistry::from_preset(ShortcutPreset::DefaultDesktop);
        assert!(
            desktop.detect_conflicts().is_empty(),
            "desktop conflicts: {:?}",
            desktop.detect_conflicts()
        );

        let vim = ShortcutRegistry::from_preset(ShortcutPreset::VimNavigation);
        assert!(
            vim.detect_conflicts().is_empty(),
            "vim conflicts: {:?}",
            vim.detect_conflicts()
        );
        assert_eq!(
            vim.lookup(&KeyChord::bare(KeyCode::J), ShortcutScope::BrowseList),
            Some(ShortcutAction::ListMoveDown)
        );
        assert_eq!(
            vim.lookup(&KeyChord::bare(KeyCode::J), ShortcutScope::Player),
            Some(ShortcutAction::SeekBackwardLong)
        );
    }

    #[test]
    fn key_chord_display_and_parse_round_trip() {
        let chord = KeyChord::new(KeyCode::K, Modifiers::CTRL_SHIFT);
        let text = chord.to_string();
        assert_eq!(text, "Ctrl+Shift+K");
        assert_eq!(KeyChord::from_str(&text).expect("parse chord"), chord);
    }

    #[test]
    fn conflict_detection_and_reassignment_work_across_overlapping_scopes() {
        let mut reg = ShortcutRegistry::from_preset(ShortcutPreset::DefaultDesktop);
        // `Ctrl+K` is Global (OpenCommandPalette); assigning it to a Player action conflicts.
        let ctrl_k = KeyChord::new(KeyCode::K, Modifiers::CTRL);
        let err = reg
            .bind(ShortcutAction::ToggleMute, ctrl_k, ConflictPolicy::Reject)
            .expect_err("must detect global collision");
        assert_eq!(err.existing, ShortcutAction::OpenCommandPalette);

        reg.bind(
            ShortcutAction::ToggleMute,
            ctrl_k,
            ConflictPolicy::ReassignAndUnbindExisting,
        )
        .expect("reassign succeeds");
        assert_eq!(reg.chord_for(ShortcutAction::OpenCommandPalette), None);
        assert_eq!(reg.chord_for(ShortcutAction::ToggleMute), Some(ctrl_k));

        let (custom, unbound) = reg.to_overrides();
        assert_eq!(custom.get(&ShortcutAction::ToggleMute), Some(&ctrl_k));
        assert!(unbound.contains(&ShortcutAction::OpenCommandPalette));

        let mut restored = ShortcutRegistry::from_preset(ShortcutPreset::DefaultDesktop);
        restored.apply_overrides(&custom, &unbound);
        assert_eq!(restored, reg);
    }
}
