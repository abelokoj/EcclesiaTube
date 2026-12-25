//! Localization engine supporting 56 built-in embedded UI locales, automatic OS language
//! detection (`"system"`), automatic RTL layout direction switching, and drop-in external
//! community JSON language packs (`<data_dir>/locales/<bcp47>.json`).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

use nsh_core::i18n::{Translations, add_translations, set_locale};
use nsh_core::platform::Locale as NshLocale;
use nsh_core::prelude::{
    LayoutDirection, SharedString, locale as nsh_locale, locale_settings, try_global, try_os,
    untracked,
};

const EN_JSON: &str = include_str!("../../../../app/locales/en.json");

struct BuiltinLocaleDef {
    tag: &'static str,
    native_name: &'static str,
    english_name: &'static str,
    raw_json: &'static str,
}

const BUILTIN_LOCALES: [BuiltinLocaleDef; 56] = [
    BuiltinLocaleDef {
        tag: "en",
        native_name: "English",
        english_name: "English",
        raw_json: EN_JSON,
    },
    BuiltinLocaleDef {
        tag: "ar",
        native_name: "العربية",
        english_name: "Arabic",
        raw_json: include_str!("../../../../app/locales/ar.json"),
    },
    BuiltinLocaleDef {
        tag: "bg",
        native_name: "Български",
        english_name: "Bulgarian",
        raw_json: include_str!("../../../../app/locales/bg.json"),
    },
    BuiltinLocaleDef {
        tag: "bn",
        native_name: "বাংলা",
        english_name: "Bengali",
        raw_json: include_str!("../../../../app/locales/bn.json"),
    },
    BuiltinLocaleDef {
        tag: "ca",
        native_name: "Català",
        english_name: "Catalan",
        raw_json: include_str!("../../../../app/locales/ca.json"),
    },
    BuiltinLocaleDef {
        tag: "cs",
        native_name: "Čeština",
        english_name: "Czech",
        raw_json: include_str!("../../../../app/locales/cs.json"),
    },
    BuiltinLocaleDef {
        tag: "da",
        native_name: "Dansk",
        english_name: "Danish",
        raw_json: include_str!("../../../../app/locales/da.json"),
    },
    BuiltinLocaleDef {
        tag: "de",
        native_name: "Deutsch",
        english_name: "German",
        raw_json: include_str!("../../../../app/locales/de.json"),
    },
    BuiltinLocaleDef {
        tag: "el",
        native_name: "Ελληνικά",
        english_name: "Greek",
        raw_json: include_str!("../../../../app/locales/el.json"),
    },
    BuiltinLocaleDef {
        tag: "es",
        native_name: "Español",
        english_name: "Spanish",
        raw_json: include_str!("../../../../app/locales/es.json"),
    },
    BuiltinLocaleDef {
        tag: "et",
        native_name: "Eesti",
        english_name: "Estonian",
        raw_json: include_str!("../../../../app/locales/et.json"),
    },
    BuiltinLocaleDef {
        tag: "fa",
        native_name: "فارسی",
        english_name: "Persian",
        raw_json: include_str!("../../../../app/locales/fa.json"),
    },
    BuiltinLocaleDef {
        tag: "fi",
        native_name: "Suomi",
        english_name: "Finnish",
        raw_json: include_str!("../../../../app/locales/fi.json"),
    },
    BuiltinLocaleDef {
        tag: "fr",
        native_name: "Français",
        english_name: "French",
        raw_json: include_str!("../../../../app/locales/fr.json"),
    },
    BuiltinLocaleDef {
        tag: "gu",
        native_name: "ગુજરાતી",
        english_name: "Gujarati",
        raw_json: include_str!("../../../../app/locales/gu.json"),
    },
    BuiltinLocaleDef {
        tag: "hi",
        native_name: "हिन्दी",
        english_name: "Hindi",
        raw_json: include_str!("../../../../app/locales/hi.json"),
    },
    BuiltinLocaleDef {
        tag: "hr",
        native_name: "Hrvatski",
        english_name: "Croatian",
        raw_json: include_str!("../../../../app/locales/hr.json"),
    },
    BuiltinLocaleDef {
        tag: "hu",
        native_name: "Magyar",
        english_name: "Hungarian",
        raw_json: include_str!("../../../../app/locales/hu.json"),
    },
    BuiltinLocaleDef {
        tag: "id",
        native_name: "Bahasa Indonesia",
        english_name: "Indonesian",
        raw_json: include_str!("../../../../app/locales/id.json"),
    },
    BuiltinLocaleDef {
        tag: "is",
        native_name: "Íslenska",
        english_name: "Icelandic",
        raw_json: include_str!("../../../../app/locales/is.json"),
    },
    BuiltinLocaleDef {
        tag: "it",
        native_name: "Italiano",
        english_name: "Italian",
        raw_json: include_str!("../../../../app/locales/it.json"),
    },
    BuiltinLocaleDef {
        tag: "he",
        native_name: "עברית",
        english_name: "Hebrew",
        raw_json: include_str!("../../../../app/locales/he.json"),
    },
    BuiltinLocaleDef {
        tag: "ja",
        native_name: "日本語",
        english_name: "Japanese",
        raw_json: include_str!("../../../../app/locales/ja.json"),
    },
    BuiltinLocaleDef {
        tag: "kn",
        native_name: "ಕನ್ನಡ",
        english_name: "Kannada",
        raw_json: include_str!("../../../../app/locales/kn.json"),
    },
    BuiltinLocaleDef {
        tag: "ko",
        native_name: "한국어",
        english_name: "Korean",
        raw_json: include_str!("../../../../app/locales/ko.json"),
    },
    BuiltinLocaleDef {
        tag: "lt",
        native_name: "Lietuvių",
        english_name: "Lithuanian",
        raw_json: include_str!("../../../../app/locales/lt.json"),
    },
    BuiltinLocaleDef {
        tag: "lv",
        native_name: "Latviešu",
        english_name: "Latvian",
        raw_json: include_str!("../../../../app/locales/lv.json"),
    },
    BuiltinLocaleDef {
        tag: "ml",
        native_name: "മലയാളം",
        english_name: "Malayalam",
        raw_json: include_str!("../../../../app/locales/ml.json"),
    },
    BuiltinLocaleDef {
        tag: "mr",
        native_name: "मराठी",
        english_name: "Marathi",
        raw_json: include_str!("../../../../app/locales/mr.json"),
    },
    BuiltinLocaleDef {
        tag: "nl",
        native_name: "Nederlands",
        english_name: "Dutch",
        raw_json: include_str!("../../../../app/locales/nl.json"),
    },
    BuiltinLocaleDef {
        tag: "no",
        native_name: "Norsk",
        english_name: "Norwegian",
        raw_json: include_str!("../../../../app/locales/no.json"),
    },
    BuiltinLocaleDef {
        tag: "pa",
        native_name: "ਪੰਜਾਬੀ",
        english_name: "Punjabi",
        raw_json: include_str!("../../../../app/locales/pa.json"),
    },
    BuiltinLocaleDef {
        tag: "pl",
        native_name: "Polski",
        english_name: "Polish",
        raw_json: include_str!("../../../../app/locales/pl.json"),
    },
    BuiltinLocaleDef {
        tag: "pt",
        native_name: "Português",
        english_name: "Portuguese",
        raw_json: include_str!("../../../../app/locales/pt.json"),
    },
    BuiltinLocaleDef {
        tag: "pt-BR",
        native_name: "Português (Brasil)",
        english_name: "Portuguese (Brazil)",
        raw_json: include_str!("../../../../app/locales/pt-BR.json"),
    },
    BuiltinLocaleDef {
        tag: "ro",
        native_name: "Română",
        english_name: "Romanian",
        raw_json: include_str!("../../../../app/locales/ro.json"),
    },
    BuiltinLocaleDef {
        tag: "ru",
        native_name: "Русский",
        english_name: "Russian",
        raw_json: include_str!("../../../../app/locales/ru.json"),
    },
    BuiltinLocaleDef {
        tag: "sk",
        native_name: "Slovenčina",
        english_name: "Slovak",
        raw_json: include_str!("../../../../app/locales/sk.json"),
    },
    BuiltinLocaleDef {
        tag: "sl",
        native_name: "Slovenščina",
        english_name: "Slovenian",
        raw_json: include_str!("../../../../app/locales/sl.json"),
    },
    BuiltinLocaleDef {
        tag: "sv",
        native_name: "Svenska",
        english_name: "Swedish",
        raw_json: include_str!("../../../../app/locales/sv.json"),
    },
    BuiltinLocaleDef {
        tag: "sw",
        native_name: "Kiswahili",
        english_name: "Swahili",
        raw_json: include_str!("../../../../app/locales/sw.json"),
    },
    BuiltinLocaleDef {
        tag: "ta",
        native_name: "தமிழ்",
        english_name: "Tamil",
        raw_json: include_str!("../../../../app/locales/ta.json"),
    },
    BuiltinLocaleDef {
        tag: "te",
        native_name: "తెలుగు",
        english_name: "Telugu",
        raw_json: include_str!("../../../../app/locales/te.json"),
    },
    BuiltinLocaleDef {
        tag: "th",
        native_name: "ไทย",
        english_name: "Thai",
        raw_json: include_str!("../../../../app/locales/th.json"),
    },
    BuiltinLocaleDef {
        tag: "tr",
        native_name: "Türkçe",
        english_name: "Turkish",
        raw_json: include_str!("../../../../app/locales/tr.json"),
    },
    BuiltinLocaleDef {
        tag: "uk",
        native_name: "Українська",
        english_name: "Ukrainian",
        raw_json: include_str!("../../../../app/locales/uk.json"),
    },
    BuiltinLocaleDef {
        tag: "ur",
        native_name: "اردو",
        english_name: "Urdu",
        raw_json: include_str!("../../../../app/locales/ur.json"),
    },
    BuiltinLocaleDef {
        tag: "vi",
        native_name: "Tiếng Việt",
        english_name: "Vietnamese",
        raw_json: include_str!("../../../../app/locales/vi.json"),
    },
    BuiltinLocaleDef {
        tag: "zh-CN",
        native_name: "简体中文",
        english_name: "Chinese (Simplified)",
        raw_json: include_str!("../../../../app/locales/zh-CN.json"),
    },
    BuiltinLocaleDef {
        tag: "zh-TW",
        native_name: "繁體中文",
        english_name: "Chinese (Traditional)",
        raw_json: include_str!("../../../../app/locales/zh-TW.json"),
    },
    BuiltinLocaleDef {
        tag: "zu",
        native_name: "isiZulu",
        english_name: "Zulu",
        raw_json: include_str!("../../../../app/locales/zu.json"),
    },
    BuiltinLocaleDef {
        tag: "ug",
        native_name: "ئۇيغۇرچە",
        english_name: "Uyghur",
        raw_json: include_str!("../../../../app/locales/ug.json"),
    },
    BuiltinLocaleDef {
        tag: "yo",
        native_name: "Yorùbá",
        english_name: "Yoruba",
        raw_json: include_str!("../../../../app/locales/yo.json"),
    },
    BuiltinLocaleDef {
        tag: "ig",
        native_name: "Igbo",
        english_name: "Igbo",
        raw_json: include_str!("../../../../app/locales/ig.json"),
    },
    BuiltinLocaleDef {
        tag: "ha",
        native_name: "Hausa",
        english_name: "Hausa",
        raw_json: include_str!("../../../../app/locales/ha.json"),
    },
    BuiltinLocaleDef {
        tag: "am",
        native_name: "አማርኛ",
        english_name: "Amharic",
        raw_json: include_str!("../../../../app/locales/am.json"),
    },
];

static BUILTIN_MAPS: [OnceLock<HashMap<String, String>>; BUILTIN_LOCALES.len()] =
    [const { OnceLock::new() }; BUILTIN_LOCALES.len()];

static HAS_EXTERNAL_PACKS: AtomicBool = AtomicBool::new(false);
static SYSTEM_LOCALE_CANDIDATES: OnceLock<Vec<String>> = OnceLock::new();

struct ExternalLocalePack {
    tag: String,
    strings: HashMap<String, String>,
}

fn external_packs() -> &'static RwLock<HashMap<String, ExternalLocalePack>> {
    static PACKS: OnceLock<RwLock<HashMap<String, ExternalLocalePack>>> = OnceLock::new();
    PACKS.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Zero-allocation, `Copy` interface locale holding a canonical BCP-47 tag (or `"system"`).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct UiLocale {
    buf: [u8; 16],
    len: u8,
}

impl UiLocale {
    /// English (`"en"`), left-to-right default interface locale.
    #[allow(non_upper_case_globals)]
    pub const English: Self = Self::from_static("en");

    /// Arabic (`"ar"`), right-to-left interface locale.
    #[allow(non_upper_case_globals)]
    pub const Arabic: Self = Self::from_static("ar");

    /// Automatic operating-system language detection (`"system"`).
    #[allow(non_upper_case_globals)]
    pub const System: Self = Self::from_static("system");

    /// Builds a [`UiLocale`] from a static ASCII BCP-47 tag (up to 16 bytes).
    #[must_use]
    pub const fn from_static(tag: &'static str) -> Self {
        let bytes = tag.as_bytes();
        let mut buf = [0u8; 16];
        let limit = if bytes.len() < 16 { bytes.len() } else { 16 };
        let mut i = 0;
        while i < limit {
            buf[i] = bytes[i];
            i += 1;
        }
        Self {
            buf,
            len: limit as u8,
        }
    }

    /// Returns the canonical BCP-47 tag (for example `"en"`, `"zh-CN"`, or `"system"`).
    #[must_use]
    pub fn tag(&self) -> &str {
        let len = usize::from(self.len).min(self.buf.len());
        std::str::from_utf8(&self.buf[..len]).unwrap_or("en")
    }

    /// Resolves `"system"` to the detected OS locale tag, or returns `self.tag()` unchanged.
    #[must_use]
    pub fn resolved_tag(&self) -> String {
        if self.tag() == "system" {
            detect_system_locale_tag()
        } else {
            self.tag().to_owned()
        }
    }

    /// Parses and normalizes a locale tag (`"en"`, `"ar-SA"`, `"zh_CN"`, `"zh-rCN"`,
    /// `"pt_BR"`, `"iw"`, `"in"`, `"system"`, or any valid external BCP-47 tag up to 16 ASCII
    /// characters) into a [`UiLocale`].
    #[must_use]
    pub fn from_tag(tag: &str) -> Self {
        let trimmed = tag.trim();
        if trimmed.is_empty() {
            return Self::English;
        }
        if trimmed.eq_ignore_ascii_case("system") || trimmed.eq_ignore_ascii_case("auto") {
            return Self::System;
        }
        let Some(normalized) = normalize_bcp47_tag(trimmed) else {
            return Self::English;
        };
        if let Some(matched) = resolve_supported_tag(&normalized) {
            return Self::from_ascii_bytes(&matched);
        }
        Self::from_ascii_bytes(&normalized)
    }

    /// Human-readable native display label shown in language selectors (for example
    /// `"Auto (System)"`, `"English"`, `"العربية (Arabic)"`, or `"Yorùbá (Yoruba)"`).
    #[must_use]
    pub fn native_label(&self) -> String {
        let tag = self.tag();
        if tag == "system" {
            return "Auto (System)".to_owned();
        }
        if let Some(def) = find_builtin_def(tag) {
            return format_native_label(def.native_name, def.english_name);
        }
        tag.to_owned()
    }

    /// Detects the active operating-system language and maps it to the closest supported
    /// built-in or external locale tag, defaulting to `"en"`.
    #[must_use]
    pub fn detect_system_locale_tag() -> String {
        detect_system_locale_tag()
    }

    fn from_ascii_bytes(tag: &str) -> Self {
        let bytes = tag.as_bytes();
        if bytes.is_empty() || bytes.len() > 16 || !bytes.iter().all(u8::is_ascii) {
            return Self::English;
        }
        let mut buf = [0u8; 16];
        buf[..bytes.len()].copy_from_slice(bytes);
        Self {
            buf,
            len: bytes.len() as u8,
        }
    }
}

impl Default for UiLocale {
    fn default() -> Self {
        Self::English
    }
}

impl fmt::Debug for UiLocale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("UiLocale").field(&self.tag()).finish()
    }
}

impl fmt::Display for UiLocale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.tag())
    }
}

impl AsRef<str> for UiLocale {
    fn as_ref(&self) -> &str {
        self.tag()
    }
}

/// Metadata describing an available interface locale entry for pickers and diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleMeta {
    /// Canonical BCP-47 tag (or `"system"` for automatic OS language detection).
    pub tag: String,
    /// Native display name written in the language's own script.
    pub native_name: String,
    /// English name used for search and accessibility labels.
    pub english_name: String,
    /// Whether this locale lays out right-to-left.
    pub is_rtl: bool,
    /// Whether this locale is loaded from or overridden by an external JSON file.
    pub is_external: bool,
    /// Number of translated keys currently available for this locale.
    pub translated_keys: usize,
    /// Total number of reference keys defined in `en.json`.
    pub total_keys: usize,
}

/// Detects the operating-system language from NSH platform locale settings (or POSIX
/// environment variables `LC_ALL`/`LC_MESSAGES`/`LANG`/`LANGUAGE`) and maps it to the
/// closest supported built-in or external locale tag, defaulting to `"en"`.
#[must_use]
pub fn detect_system_locale_tag() -> String {
    if let Some(captured) = SYSTEM_LOCALE_CANDIDATES.get() {
        for raw in captured {
            if let Some(matched) = match_candidate_to_supported(raw) {
                return matched;
            }
        }
    } else if try_os().is_some() {
        let mut live = Vec::new();
        let settings = untracked(locale_settings);
        for lang in settings.languages.iter() {
            live.push(lang.as_str().to_owned());
        }
        let current = untracked(nsh_locale);
        live.push(current.as_str().to_owned());
        for raw in &live {
            if let Some(matched) = match_candidate_to_supported(raw) {
                return matched;
            }
        }
    }

    for env_key in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
        if let Ok(raw_val) = std::env::var(env_key) {
            for part in raw_val.split(':') {
                let candidate = part.trim();
                if candidate.is_empty()
                    || candidate.eq_ignore_ascii_case("C")
                    || candidate.eq_ignore_ascii_case("POSIX")
                {
                    continue;
                }
                if let Some(matched) = match_candidate_to_supported(candidate) {
                    return matched;
                }
            }
        }
    }

    "en".to_owned()
}

/// Returns `true` when `tag` denotes a right-to-left language or script (`ar`, `he`, `iw`,
/// `fa`, `ur`, `ug`, `ps`, `sd`, `yi`, `ckb`, `dv`, `syr`).
#[must_use]
pub fn is_rtl_tag(tag: &str) -> bool {
    let clean = tag.trim().split(['.', '@']).next().unwrap_or_default();
    let mut parts = clean.split(['-', '_']).filter(|part| !part.is_empty());
    let Some(first) = parts.next() else {
        return false;
    };
    let base = first.to_ascii_lowercase();
    for part in parts {
        if part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
            let script = format!(
                "{}{}",
                part.as_bytes()[0].to_ascii_uppercase() as char,
                part[1..].to_ascii_lowercase()
            );
            return matches!(
                script.as_str(),
                "Arab" | "Hebr" | "Thaa" | "Syrc" | "Nkoo" | "Adlm" | "Rohg"
            );
        }
    }
    matches!(
        base.as_str(),
        "ar" | "he" | "iw" | "fa" | "ur" | "ug" | "ps" | "sd" | "yi" | "ckb" | "dv" | "syr"
    )
}

/// Returns `true` when `locale` lays out right-to-left.
#[must_use]
pub fn is_rtl(locale: UiLocale) -> bool {
    is_rtl_tag(&locale.resolved_tag())
}

/// Returns the NSH [`LayoutDirection`] for `locale`.
#[must_use]
pub fn layout_direction(locale: UiLocale) -> LayoutDirection {
    if is_rtl(locale) {
        LayoutDirection::Rtl
    } else {
        LayoutDirection::Ltr
    }
}

/// Returns `"system"` (Auto-detect OS language), followed by all 56 built-in locales and
/// any loaded external drop-in locale packs.
#[must_use]
pub fn available_locales() -> Vec<LocaleMeta> {
    let total_keys = en_map().len();
    let packs_guard = external_packs().read().unwrap_or_else(|e| e.into_inner());

    let mut out = Vec::with_capacity(1 + BUILTIN_LOCALES.len() + packs_guard.len());

    let resolved_system = detect_system_locale_tag();
    let system_translated = count_translated_keys(&resolved_system, &packs_guard);
    out.push(LocaleMeta {
        tag: "system".to_owned(),
        native_name: "Auto (System)".to_owned(),
        english_name: "Auto-detect OS language".to_owned(),
        is_rtl: is_rtl_tag(&resolved_system),
        is_external: false,
        translated_keys: system_translated,
        total_keys,
    });

    for (idx, def) in BUILTIN_LOCALES.iter().enumerate() {
        let builtin = builtin_map_by_index(idx);
        let ext = packs_guard.get(def.tag);
        let translated_keys = match ext {
            Some(pack) => count_merged_keys(builtin, &pack.strings),
            None => builtin.len(),
        };
        out.push(LocaleMeta {
            tag: def.tag.to_owned(),
            native_name: def.native_name.to_owned(),
            english_name: def.english_name.to_owned(),
            is_rtl: is_rtl_tag(def.tag),
            is_external: ext.is_some(),
            translated_keys,
            total_keys,
        });
    }

    let mut extra_tags: Vec<&ExternalLocalePack> = packs_guard
        .values()
        .filter(|pack| find_builtin_index(&pack.tag).is_none())
        .collect();
    extra_tags.sort_by(|a, b| a.tag.cmp(&b.tag));

    for pack in extra_tags {
        out.push(LocaleMeta {
            tag: pack.tag.clone(),
            native_name: pack.tag.clone(),
            english_name: pack.tag.clone(),
            is_rtl: is_rtl_tag(&pack.tag),
            is_external: true,
            translated_keys: pack.strings.len(),
            total_keys,
        });
    }

    out
}

/// Scans `locales_dir` for `*.json` files, parses flat `HashMap<String, String>` tables,
/// registers each valid BCP-47 file stem live (extending or overriding built-ins), pushes
/// updates into NSH's translation store, and returns the number of packs loaded.
pub fn load_external_locale_packs(locales_dir: &Path) -> usize {
    if !locales_dir.is_dir() {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(locales_dir) else {
        return 0;
    };

    let mut loaded_packs: Vec<(String, HashMap<String, String>)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_json = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
        if !is_json {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem.eq_ignore_ascii_case("system") || stem.eq_ignore_ascii_case("auto") {
            continue;
        }
        let Some(clean_tag) = normalize_bcp47_tag(stem) else {
            continue;
        };
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<HashMap<String, String>>(&raw) else {
            continue;
        };
        if parsed.is_empty() {
            continue;
        }
        loaded_packs.push((clean_tag, parsed));
    }

    if loaded_packs.is_empty() {
        return 0;
    }

    let count = loaded_packs.len();
    let mut nsh_bundle: HashMap<String, HashMap<String, String>> = HashMap::with_capacity(count);
    {
        let mut guard = external_packs().write().unwrap_or_else(|e| e.into_inner());
        for (tag, strings) in loaded_packs {
            nsh_bundle.insert(tag.clone(), strings.clone());
            guard.insert(tag.clone(), ExternalLocalePack { tag, strings });
        }
    }
    HAS_EXTERNAL_PACKS.store(true, Ordering::Release);

    if try_global::<Translations>().is_some() {
        add_translations(nsh_bundle);
    }

    count
}

/// Validates `raw_json` as a non-empty `HashMap<String, String>`, writes
/// `<locales_dir>/<clean_tag>.json`, reloads it live into memory and NSH, and returns its
/// [`LocaleMeta`].
pub fn import_external_locale_json(
    locales_dir: &Path,
    bcp47_tag: &str,
    raw_json: &str,
) -> Result<LocaleMeta, String> {
    let trimmed = bcp47_tag.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("system")
        || trimmed.eq_ignore_ascii_case("auto")
    {
        return Err("Invalid BCP-47 language tag".to_owned());
    }
    let Some(clean_tag) = normalize_bcp47_tag(trimmed) else {
        return Err(
            "Invalid BCP-47 language tag (expected 2 to 16 ASCII characters, e.g. \"es\" or \"zh-CN\")"
                .to_owned(),
        );
    };

    let parsed: HashMap<String, String> =
        serde_json::from_str(raw_json).map_err(|err| format!("Invalid locale JSON map: {err}"))?;
    if parsed.is_empty() {
        return Err("Locale JSON must contain at least one translation key".to_owned());
    }

    std::fs::create_dir_all(locales_dir)
        .map_err(|err| format!("Failed to create locales directory: {err}"))?;
    let dest = locales_dir.join(format!("{clean_tag}.json"));
    std::fs::write(&dest, raw_json)
        .map_err(|err| format!("Failed to write locale file {}: {err}", dest.display()))?;

    let mut nsh_bundle = HashMap::with_capacity(1);
    nsh_bundle.insert(clean_tag.clone(), parsed.clone());

    {
        let mut guard = external_packs().write().unwrap_or_else(|e| e.into_inner());
        guard.insert(
            clean_tag.clone(),
            ExternalLocalePack {
                tag: clean_tag.clone(),
                strings: parsed.clone(),
            },
        );
    }
    HAS_EXTERNAL_PACKS.store(true, Ordering::Release);

    if try_global::<Translations>().is_some() {
        add_translations(nsh_bundle);
    }

    let total_keys = en_map().len();
    let (native_name, english_name, translated_keys) = match find_builtin_index(&clean_tag) {
        Some(idx) => {
            let def = &BUILTIN_LOCALES[idx];
            let merged = count_merged_keys(builtin_map_by_index(idx), &parsed);
            (
                def.native_name.to_owned(),
                def.english_name.to_owned(),
                merged,
            )
        }
        None => (clean_tag.clone(), clean_tag.clone(), parsed.len()),
    };

    Ok(LocaleMeta {
        tag: clean_tag.clone(),
        native_name,
        english_name,
        is_rtl: is_rtl_tag(&clean_tag),
        is_external: true,
        translated_keys,
        total_keys,
    })
}

/// Returns the embedded English (`en.json`) reference template so users can translate the
/// application into any additional BCP-47 language pack.
#[must_use]
pub fn export_english_template_json() -> &'static str {
    EN_JSON
}

/// Installs all 56 embedded locale tables plus any loaded external packs into NSH's global
/// translation store and activates `initial_locale`.
pub fn install_translations(initial_locale: UiLocale) {
    capture_system_locale_candidates();

    if try_global::<Translations>().is_some() {
        let mut bundle: HashMap<String, HashMap<String, String>> =
            HashMap::with_capacity(BUILTIN_LOCALES.len());
        for (idx, def) in BUILTIN_LOCALES.iter().enumerate() {
            bundle.insert(def.tag.to_owned(), builtin_map_by_index(idx).clone());
        }
        if HAS_EXTERNAL_PACKS.load(Ordering::Acquire) {
            let guard = external_packs().read().unwrap_or_else(|e| e.into_inner());
            for pack in guard.values() {
                bundle
                    .entry(pack.tag.clone())
                    .or_default()
                    .extend(pack.strings.clone());
            }
        }
        add_translations(bundle);
    }

    apply_locale(initial_locale);
}

/// Switches the active NSH locale (updating `t!`, `locale()`, and native RTL direction live).
pub fn apply_locale(locale: UiLocale) {
    if try_os().is_none() {
        return;
    }
    let resolved = locale.resolved_tag();
    let parsed = NshLocale::parse(&resolved);
    set_locale(parsed);
}

/// Looks up a translation string for `key` in `locale`, checking external packs first, then
/// built-in tables, then English (`en.json`), and finally returning `key` unchanged.
#[must_use]
pub fn tr(locale: UiLocale, key: &str) -> SharedString {
    let resolved_owned: String;
    let tag: &str = if locale.tag() == "system" {
        resolved_owned = detect_system_locale_tag();
        &resolved_owned
    } else {
        locale.tag()
    };

    if HAS_EXTERNAL_PACKS.load(Ordering::Acquire) {
        let guard = external_packs().read().unwrap_or_else(|e| e.into_inner());
        if let Some(val) = lookup_in_external(tag, key, &guard) {
            return SharedString::from(val);
        }
    }

    if let Some(val) = lookup_in_builtins(tag, key) {
        return SharedString::from(val);
    }

    if tag != "en"
        && let Some(val) = en_map().get(key)
    {
        return SharedString::from(val.as_str());
    }

    SharedString::from(key.to_owned())
}

/// Looks up `key` in `locale` and substitutes `%{name}` placeholders from `vars`.
#[must_use]
pub fn tr_with(locale: UiLocale, key: &str, vars: &[(&str, &str)]) -> SharedString {
    let mut text = tr(locale, key).to_string();
    for (name, value) in vars {
        let token = format!("%{{{name}}}");
        text = text.replace(&token, value);
    }
    SharedString::from(text)
}

fn en_map() -> &'static HashMap<String, String> {
    builtin_map_by_index(0)
}

fn builtin_map_by_index(index: usize) -> &'static HashMap<String, String> {
    BUILTIN_MAPS[index]
        .get_or_init(|| serde_json::from_str(BUILTIN_LOCALES[index].raw_json).unwrap_or_default())
}

fn find_builtin_index(tag: &str) -> Option<usize> {
    BUILTIN_LOCALES
        .iter()
        .position(|def| def.tag.eq_ignore_ascii_case(tag))
}

fn find_builtin_def(tag: &str) -> Option<&'static BuiltinLocaleDef> {
    find_builtin_index(tag).map(|idx| &BUILTIN_LOCALES[idx])
}

fn format_native_label(native_name: &str, english_name: &str) -> String {
    if native_name == english_name {
        native_name.to_owned()
    } else {
        format!("{native_name} ({english_name})")
    }
}

fn capture_system_locale_candidates() {
    if SYSTEM_LOCALE_CANDIDATES.get().is_some() || try_os().is_none() {
        return;
    }
    let mut candidates = Vec::new();
    let settings = untracked(locale_settings);
    for lang in settings.languages.iter() {
        candidates.push(lang.as_str().to_owned());
    }
    let current = untracked(nsh_locale);
    let current_str = current.as_str().to_owned();
    if !candidates.contains(&current_str) {
        candidates.push(current_str);
    }
    let _ = SYSTEM_LOCALE_CANDIDATES.set(candidates);
}

fn normalize_bcp47_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let before_modifier = trimmed.split(['.', '@']).next().unwrap_or_default();
    let mut normalized_parts: Vec<String> = Vec::new();

    for part in before_modifier.split(['-', '_']) {
        if part.is_empty() {
            if normalized_parts.is_empty() {
                return None;
            }
            continue;
        }
        if normalized_parts.is_empty() {
            if !(2..=3).contains(&part.len()) || !part.bytes().all(|b| b.is_ascii_alphabetic()) {
                return None;
            }
            let lang = match part.to_ascii_lowercase().as_str() {
                "iw" => "he".to_owned(),
                "in" => "id".to_owned(),
                "ji" => "yi".to_owned(),
                other => other.to_owned(),
            };
            normalized_parts.push(lang);
            continue;
        }

        // Android resource region notation (e.g. zh-rCN -> zh-CN, pt-rBR -> pt-BR).
        if part.len() == 3
            && (part.starts_with('r') || part.starts_with('R'))
            && part.as_bytes()[1].is_ascii_alphabetic()
            && part.as_bytes()[2].is_ascii_alphabetic()
        {
            normalized_parts.push(part[1..].to_ascii_uppercase());
            continue;
        }

        if !part.bytes().all(|b| b.is_ascii_alphanumeric()) || part.len() > 8 {
            return None;
        }

        let formatted = if part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
            let mut s = part.to_ascii_lowercase();
            if let Some(first) = s.as_bytes().first().copied() {
                let first_char = first.to_ascii_uppercase() as char;
                s.replace_range(..1, &first_char.to_string());
            }
            s
        } else if part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
            part.to_ascii_uppercase()
        } else if part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit()) {
            part.to_owned()
        } else {
            part.to_ascii_lowercase()
        };
        normalized_parts.push(formatted);
    }

    if normalized_parts.is_empty() {
        return None;
    }

    let joined = normalized_parts.join("-");
    if joined.len() <= 16 && joined.is_ascii() {
        Some(joined)
    } else {
        // Drop trailing subtags if needed so standard language+region fits within 16 bytes.
        while normalized_parts.len() > 1 {
            normalized_parts.pop();
            let candidate = normalized_parts.join("-");
            if candidate.len() <= 16 && candidate.is_ascii() {
                return Some(candidate);
            }
        }
        None
    }
}

fn match_candidate_to_supported(raw: &str) -> Option<String> {
    let normalized = normalize_bcp47_tag(raw)?;
    resolve_supported_tag(&normalized)
}

fn resolve_supported_tag(normalized: &str) -> Option<String> {
    // 1. Exact match in external drop-in packs.
    if HAS_EXTERNAL_PACKS.load(Ordering::Acquire) {
        let guard = external_packs().read().unwrap_or_else(|e| e.into_inner());
        if let Some(pack) = find_external_case_insensitive(&guard, normalized) {
            return Some(pack.tag.clone());
        }
    }

    // 2. Exact match in built-in locales.
    if let Some(def) = find_builtin_def(normalized) {
        return Some(def.tag.to_owned());
    }

    // 3. Chinese script/region and Norwegian Bokmal/Nynorsk canonical mappings.
    if let Some(alias) = map_regional_builtin_alias(normalized) {
        return Some(alias.to_owned());
    }

    // 4. Progressive prefix fallback across external packs then built-ins.
    let mut prefix = normalized;
    while let Some(dash) = prefix.rfind('-') {
        prefix = &prefix[..dash];
        if HAS_EXTERNAL_PACKS.load(Ordering::Acquire) {
            let guard = external_packs().read().unwrap_or_else(|e| e.into_inner());
            if let Some(pack) = find_external_case_insensitive(&guard, prefix) {
                return Some(pack.tag.clone());
            }
        }
        if let Some(def) = find_builtin_def(prefix) {
            return Some(def.tag.to_owned());
        }
    }

    None
}

fn map_regional_builtin_alias(normalized: &str) -> Option<&'static str> {
    let lower = normalized.to_ascii_lowercase();
    if lower == "zh"
        || lower.starts_with("zh-hans")
        || lower == "zh-sg"
        || lower.starts_with("zh-cn")
    {
        return Some("zh-CN");
    }
    if lower.starts_with("zh-hant")
        || lower == "zh-hk"
        || lower == "zh-mo"
        || lower.starts_with("zh-tw")
    {
        return Some("zh-TW");
    }
    if lower == "nb" || lower.starts_with("nb-") || lower == "nn" || lower.starts_with("nn-") {
        return Some("no");
    }
    None
}

fn find_external_case_insensitive<'a>(
    packs: &'a HashMap<String, ExternalLocalePack>,
    tag: &str,
) -> Option<&'a ExternalLocalePack> {
    if let Some(pack) = packs.get(tag) {
        return Some(pack);
    }
    packs
        .values()
        .find(|pack| pack.tag.eq_ignore_ascii_case(tag))
}

fn lookup_in_external(
    tag: &str,
    key: &str,
    packs: &HashMap<String, ExternalLocalePack>,
) -> Option<String> {
    let mut current = Some(tag);
    while let Some(candidate) = current {
        if let Some(pack) = find_external_case_insensitive(packs, candidate)
            && let Some(val) = pack.strings.get(key)
        {
            return Some(val.clone());
        }
        current = candidate.rfind('-').map(|dash| &candidate[..dash]);
    }
    None
}

fn lookup_in_builtins(tag: &str, key: &str) -> Option<&'static str> {
    if let Some(idx) = find_builtin_index(tag)
        && let Some(val) = builtin_map_by_index(idx).get(key)
    {
        return Some(val.as_str());
    }
    if let Some(alias) = map_regional_builtin_alias(tag)
        && let Some(idx) = find_builtin_index(alias)
        && let Some(val) = builtin_map_by_index(idx).get(key)
    {
        return Some(val.as_str());
    }
    let mut prefix = tag;
    while let Some(dash) = prefix.rfind('-') {
        prefix = &prefix[..dash];
        if let Some(idx) = find_builtin_index(prefix)
            && let Some(val) = builtin_map_by_index(idx).get(key)
        {
            return Some(val.as_str());
        }
    }
    None
}

fn count_merged_keys(
    builtin: &HashMap<String, String>,
    external: &HashMap<String, String>,
) -> usize {
    let mut merged: HashSet<&str> = HashSet::with_capacity(builtin.len() + external.len());
    for key in builtin.keys() {
        merged.insert(key.as_str());
    }
    for key in external.keys() {
        merged.insert(key.as_str());
    }
    merged.len()
}

fn count_translated_keys(tag: &str, packs: &HashMap<String, ExternalLocalePack>) -> usize {
    let ext = find_external_case_insensitive(packs, tag);
    match (find_builtin_index(tag), ext) {
        (Some(idx), Some(pack)) => count_merged_keys(builtin_map_by_index(idx), &pack.strings),
        (Some(idx), None) => builtin_map_by_index(idx).len(),
        (None, Some(pack)) => pack.strings.len(),
        (None, None) => en_map().len(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    use super::*;

    fn unique_test_dir(label: &str) -> std::path::PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        std::env::temp_dir().join(format!(
            "ecclesiatube_i18n_{label}_{}_{seq}",
            std::process::id()
        ))
    }

    #[test]
    fn en_and_ar_locales_have_strict_one_to_one_key_parity() {
        let en_keys: BTreeSet<&str> = en_map().keys().map(String::as_str).collect();
        let ar_idx = find_builtin_index("ar").expect("ar locale must exist");
        let ar_keys: BTreeSet<&str> = builtin_map_by_index(ar_idx)
            .keys()
            .map(String::as_str)
            .collect();
        assert!(!en_keys.is_empty(), "en.json must not be empty");
        assert_eq!(en_keys, ar_keys, "en.json and ar.json keys must match 1:1");
        for required in [
            "workspace.online",
            "workspace.local_media",
            "local_media.title",
            "recap.title",
            "player.equalizer",
            "i18n.auto_system",
        ] {
            assert!(
                en_keys.contains(required),
                "missing required key {required}"
            );
        }
    }

    #[test]
    fn all_56_builtin_locales_parse_cleanly_with_no_em_dashes() {
        assert_eq!(BUILTIN_LOCALES.len(), 56);
        let mut seen_tags = BTreeSet::new();
        for (idx, def) in BUILTIN_LOCALES.iter().enumerate() {
            assert!(
                seen_tags.insert(def.tag),
                "duplicate built-in locale tag: {}",
                def.tag
            );
            assert!(
                def.tag.len() <= 16 && def.tag.is_ascii(),
                "built-in locale tag exceeds 16 ASCII bytes: {}",
                def.tag
            );
            assert!(
                !def.raw_json.contains('\u{2014}'),
                "locale {} must not contain U+2014 em-dash",
                def.tag
            );
            let parsed: HashMap<String, String> = serde_json::from_str(def.raw_json)
                .unwrap_or_else(|err| panic!("locale {} failed JSON parse: {err}", def.tag));
            assert!(
                !parsed.is_empty(),
                "locale {} JSON map must not be empty",
                def.tag
            );
            assert_eq!(builtin_map_by_index(idx).len(), parsed.len());
        }
    }

    #[test]
    fn rtl_detection_matches_rtl_and_ltr_languages() {
        for rtl_tag in [
            "ar", "he", "iw", "fa", "ur", "ug", "ps", "sd", "yi", "ckb", "dv", "syr",
        ] {
            assert!(is_rtl_tag(rtl_tag), "{rtl_tag} must be detected as RTL");
        }
        for rtl_locale in [
            UiLocale::Arabic,
            UiLocale::from_tag("he"),
            UiLocale::from_tag("fa"),
            UiLocale::from_tag("ur"),
            UiLocale::from_tag("ug"),
        ] {
            assert!(is_rtl(rtl_locale), "{rtl_locale} must be RTL");
            assert_eq!(layout_direction(rtl_locale), LayoutDirection::Rtl);
        }

        for ltr_tag in [
            "en", "fr", "yo", "zh-CN", "zh-TW", "pt-BR", "ja", "ko", "am",
        ] {
            assert!(!is_rtl_tag(ltr_tag), "{ltr_tag} must be detected as LTR");
            let loc = UiLocale::from_tag(ltr_tag);
            assert!(!is_rtl(loc), "{loc} must be LTR");
            assert_eq!(layout_direction(loc), LayoutDirection::Ltr);
        }
    }

    #[test]
    fn from_tag_normalizes_legacy_android_and_regional_tags() {
        assert_eq!(UiLocale::from_tag("zh_CN").tag(), "zh-CN");
        assert_eq!(UiLocale::from_tag("zh-rCN").tag(), "zh-CN");
        assert_eq!(UiLocale::from_tag("zh_TW").tag(), "zh-TW");
        assert_eq!(UiLocale::from_tag("zh-rTW").tag(), "zh-TW");
        assert_eq!(UiLocale::from_tag("pt_BR").tag(), "pt-BR");
        assert_eq!(UiLocale::from_tag("pt-PT").tag(), "pt");
        assert_eq!(UiLocale::from_tag("iw").tag(), "he");
        assert_eq!(UiLocale::from_tag("in").tag(), "id");
        assert_eq!(UiLocale::from_tag("nb-NO").tag(), "no");
        assert_eq!(UiLocale::from_tag("ar-SA"), UiLocale::Arabic);
        assert_eq!(UiLocale::from_tag("system"), UiLocale::System);
        assert_eq!(UiLocale::from_tag("   "), UiLocale::English);
        assert_eq!(UiLocale::from_tag("eo").tag(), "eo");

        assert_eq!(UiLocale::System.native_label(), "Auto (System)");
        assert_eq!(UiLocale::English.native_label(), "English");
        assert_eq!(UiLocale::Arabic.native_label(), "العربية (Arabic)");
        assert_eq!(UiLocale::from_tag("yo").native_label(), "Yorùbá (Yoruba)");
    }

    #[test]
    fn placeholder_interpolation_substitutes_variables() {
        let en = tr_with(UiLocale::English, "tabs.tab_list_title", &[("count", "4")]);
        let ar = tr_with(UiLocale::Arabic, "tabs.tab_list_title", &[("count", "4")]);
        let yo = tr_with(
            UiLocale::from_tag("yo"),
            "tabs.tab_list_title",
            &[("count", "4")],
        );
        assert_eq!(en.as_ref(), "Open tabs (4)");
        assert!(ar.as_ref().contains('4'));
        assert!(yo.as_ref().contains('4'));
    }

    #[test]
    fn external_locale_pack_loading_and_english_fallback() {
        let dir = unique_test_dir("packs");
        std::fs::create_dir_all(&dir).expect("create temp locales dir");

        let eo_json = r#"{"nav.settings":"Agordoj","workspace.local_media":"Lokaj dosieroj"}"#;
        std::fs::write(dir.join("eo.json"), eo_json).expect("write eo.json");

        let count = load_external_locale_packs(&dir);
        assert_eq!(count, 1);

        let eo = UiLocale::from_tag("eo");
        assert_eq!(tr(eo, "nav.settings").as_ref(), "Agordoj");
        assert_eq!(tr(eo, "workspace.local_media").as_ref(), "Lokaj dosieroj");
        // Missing keys fall back to English cleanly.
        assert_eq!(tr(eo, "app.name").as_ref(), "Ecclesia Tube");

        let imported = import_external_locale_json(
            &dir,
            "ia",
            r#"{"nav.settings":"Configurationes","recap.title":"Resumo del anno"}"#,
        )
        .expect("import valid external locale pack");
        assert_eq!(imported.tag, "ia");
        assert!(imported.is_external);
        assert!(!imported.is_rtl);
        assert_eq!(imported.translated_keys, 2);
        assert_eq!(imported.total_keys, en_map().len());
        assert_eq!(
            tr(UiLocale::from_tag("ia"), "recap.title").as_ref(),
            "Resumo del anno"
        );
        assert_eq!(tr(UiLocale::from_tag("ia"), "common.save").as_ref(), "Save");

        let catalog = available_locales();
        assert_eq!(catalog.first().map(|m| m.tag.as_str()), Some("system"));
        assert!(catalog.len() >= 59);
        assert!(catalog.iter().any(|m| m.tag == "eo" && m.is_external));
        assert!(catalog.iter().any(|m| m.tag == "ia" && m.is_external));

        let template: HashMap<String, String> =
            serde_json::from_str(export_english_template_json()).expect("valid English template");
        assert_eq!(template.len(), en_map().len());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
