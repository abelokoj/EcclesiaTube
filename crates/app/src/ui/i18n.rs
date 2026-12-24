//! Localization engine loading `app/locales/en.json` and `app/locales/ar.json`
//! with live NSH 0.11 `set_locale` and LTR <-> RTL layout direction switching.

use std::collections::HashMap;
use std::sync::OnceLock;

use nsh_core::prelude::*;

const EN_JSON: &str = include_str!("../../../../app/locales/en.json");
const AR_JSON: &str = include_str!("../../../../app/locales/ar.json");

/// Supported interface locales with strict 1:1 key parity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UiLocale {
    /// English (LTR).
    #[default]
    English,
    /// Arabic (RTL).
    Arabic,
}

impl UiLocale {
    /// BCP-47 language tag matching `app/locales/<tag>.json`.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Arabic => "ar",
        }
    }

    /// Native display name shown in language pickers.
    #[must_use]
    pub const fn native_label(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Arabic => "العربية (Arabic)",
        }
    }

    /// Parses a stored locale tag (`"en"`, `"ar"`, `"ar-SA"`, etc.) into a [`UiLocale`].
    #[must_use]
    pub fn from_tag(tag: &str) -> Self {
        let lower = tag.trim().to_ascii_lowercase();
        if lower == "ar" || lower.starts_with("ar-") || lower.starts_with("ar_") {
            Self::Arabic
        } else {
            Self::English
        }
    }
}

/// Returns `true` when `locale` lays out right-to-left.
#[must_use]
pub const fn is_rtl(locale: UiLocale) -> bool {
    matches!(locale, UiLocale::Arabic)
}

/// Returns the NSH [`LayoutDirection`] for `locale`.
#[must_use]
pub const fn layout_direction(locale: UiLocale) -> LayoutDirection {
    if is_rtl(locale) {
        LayoutDirection::Rtl
    } else {
        LayoutDirection::Ltr
    }
}

fn en_map() -> &'static HashMap<String, String> {
    static MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    MAP.get_or_init(|| serde_json::from_str(EN_JSON).unwrap_or_default())
}

fn ar_map() -> &'static HashMap<String, String> {
    static MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    MAP.get_or_init(|| serde_json::from_str(AR_JSON).unwrap_or_default())
}

/// Installs the embedded `en` and `ar` locale tables into NSH's global translation store
/// and activates `initial_locale`.
pub fn install_translations(initial_locale: UiLocale) {
    let mut bundle: HashMap<String, HashMap<String, String>> = HashMap::with_capacity(2);
    bundle.insert("en".to_owned(), en_map().clone());
    bundle.insert("ar".to_owned(), ar_map().clone());
    add_translations(bundle);
    apply_locale(initial_locale);
}

/// Switches the active NSH locale (updating `t!`, `locale()`, and native RTL direction live).
pub fn apply_locale(locale: UiLocale) {
    let parsed = nsh_core::platform::Locale::parse(locale.tag());
    set_locale(parsed);
}

/// Looks up a translation string for `key` in `locale`, falling back to English then `key`.
#[must_use]
pub fn tr(locale: UiLocale, key: &str) -> SharedString {
    let primary = match locale {
        UiLocale::English => en_map(),
        UiLocale::Arabic => ar_map(),
    };
    if let Some(val) = primary.get(key) {
        return SharedString::from(val.as_str());
    }
    if let Some(val) = en_map().get(key) {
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn en_and_ar_locales_have_strict_one_to_one_key_parity() {
        let en_keys: BTreeSet<&str> = en_map().keys().map(String::as_str).collect();
        let ar_keys: BTreeSet<&str> = ar_map().keys().map(String::as_str).collect();
        assert!(!en_keys.is_empty(), "en.json must not be empty");
        assert_eq!(en_keys, ar_keys, "en.json and ar.json keys must match 1:1");
    }

    #[test]
    fn arabic_locale_flips_layout_direction_to_rtl() {
        assert_eq!(layout_direction(UiLocale::English), LayoutDirection::Ltr);
        assert_eq!(layout_direction(UiLocale::Arabic), LayoutDirection::Rtl);
        assert!(is_rtl(UiLocale::Arabic));
        assert!(!is_rtl(UiLocale::English));
    }

    #[test]
    fn placeholder_interpolation_substitutes_variables() {
        let en = tr_with(UiLocale::English, "tabs.tab_list_title", &[("count", "4")]);
        let ar = tr_with(UiLocale::Arabic, "tabs.tab_list_title", &[("count", "4")]);
        assert_eq!(en.as_ref(), "Open tabs (4)");
        assert!(ar.as_ref().contains('4'));
    }
}
