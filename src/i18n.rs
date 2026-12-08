//! User interface language. Translations live in `locales/*.yml` and are
//! looked up with `rust_i18n::t!`.

use serde::{Deserialize, Serialize};

/// Languages with a translation file, as (code, native name).
const SUPPORTED: [(&str, &str); 2] = [("en", "English"), ("fr", "Français")];
const DEFAULT: &str = "en";

/// The language chosen in View > Language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    /// Follow the operating system.
    #[default]
    System,
    English,
    French,
}

impl Language {
    pub const ALL: [Language; 3] = [Language::System, Language::English, Language::French];

    /// Name shown in the menu: each language in its own language, so that
    /// it can be found whatever the current one.
    pub fn name(self) -> String {
        match self {
            Language::System => rust_i18n::t!("menu.system_language").into_owned(),
            Language::English => SUPPORTED[0].1.to_owned(),
            Language::French => SUPPORTED[1].1.to_owned(),
        }
    }

    /// Makes this language the current one.
    pub fn apply(self) {
        let code = match self {
            Language::System => best_match(sys_locale::get_locales()),
            Language::English => "en",
            Language::French => "fr",
        };
        rust_i18n::set_locale(code);
    }
}

/// First supported language among the system's preferred locales, which
/// look like `fr-FR`, `fr_FR.UTF-8` or `en`.
fn best_match(locales: impl IntoIterator<Item = String>) -> &'static str {
    locales
        .into_iter()
        .find_map(|l| {
            let lang = l.split(['-', '_', '.', '@']).next().unwrap_or("");
            SUPPORTED
                .iter()
                .find(|(code, _)| lang.eq_ignore_ascii_case(code))
                .map(|(code, _)| *code)
        })
        .unwrap_or(DEFAULT)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn keys(locale: &str) -> BTreeSet<String> {
        crate::_rust_i18n_backend()
            .messages_for_locale(locale)
            .unwrap_or_else(|| panic!("no translations for {locale}"))
            .into_iter()
            .map(|(k, _)| k.into_owned())
            .collect()
    }

    #[test]
    fn locales_have_the_same_keys() {
        let en = keys("en");
        for (code, _) in &SUPPORTED[1..] {
            let other = keys(code);
            let missing: Vec<_> = en.difference(&other).collect();
            let extra: Vec<_> = other.difference(&en).collect();
            assert!(
                missing.is_empty() && extra.is_empty(),
                "{code}.yml: missing {missing:?}, unknown {extra:?}"
            );
        }
    }

    /// Every key passed to `t!` in the sources must be translated.
    #[test]
    fn used_keys_exist() {
        let en = keys("en");
        let mut missing = Vec::new();
        let mut stack = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                stack.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            for (i, m) in src.match_indices("t!(\"") {
                // Skip `format!(`, `assert!(`…
                if src[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let key = src[i + m.len()..].split('"').next().unwrap();
                if !en.contains(key) {
                    missing.push(format!("{}: {key}", path.display()));
                }
            }
        }
        assert!(missing.is_empty(), "untranslated keys: {missing:?}");
    }

    #[test]
    fn picks_the_first_supported_system_locale() {
        let pick = |l: &[&str]| best_match(l.iter().map(|s| s.to_string()));
        assert_eq!(pick(&["fr-FR"]), "fr");
        assert_eq!(pick(&["fr_CA.UTF-8"]), "fr");
        assert_eq!(pick(&["de-DE", "fr-FR", "en-US"]), "fr");
        assert_eq!(pick(&["en-GB", "fr-FR"]), "en");
        assert_eq!(pick(&["de-DE"]), "en");
        assert_eq!(pick(&[]), "en");
    }
}
