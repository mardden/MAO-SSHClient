//! The two languages of the screen: Brazilian Portuguese and US English.
//!
//! Every text is written in both, side by side, where it is used:
//!
//! ```ignore
//! ui.label(tr!("Salvar", "Save"));                                  // &'static str
//! let text = trf!("Conectando a {host}…", "Connecting to {host}…"); // String, as format!
//! ```
//!
//! The language is one for the whole program and can change while it runs. It follows the system
//! unless the person picks one in Settings; that choice is kept in a small file of its own, outside
//! the vault, so the lock screen already speaks it. Nothing in it is secret.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    /// Português (Brasil).
    Pt,
    /// English (US).
    En,
}

/// What the person picked in Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The system's language.
    Auto,
    Pinned(Lang),
}

// Portuguese until `start` runs, so tests read the texts they always did.
static CURRENT: AtomicU8 = AtomicU8::new(0);

thread_local! {
    // Only for tests, which run side by side: a language for this thread alone.
    static OVERRIDE: std::cell::Cell<Option<Lang>> = const { std::cell::Cell::new(None) };
}

pub fn lang() -> Lang {
    if let Some(lang) = OVERRIDE.with(|o| o.get()) {
        return lang;
    }
    if CURRENT.load(Ordering::Relaxed) == 1 { Lang::En } else { Lang::Pt }
}

/// Runs `f` with this thread in `lang`, without touching the rest of the program. For tests.
#[doc(hidden)]
pub fn with_lang<T>(lang: Lang, f: impl FnOnce() -> T) -> T {
    let before = OVERRIDE.with(|o| o.replace(Some(lang)));
    let result = f();
    OVERRIDE.with(|o| o.set(before));
    result
}

pub fn is_en() -> bool {
    lang() == Lang::En
}

pub fn set(lang: Lang) {
    CURRENT.store(if lang == Lang::En { 1 } else { 0 }, Ordering::Relaxed);
}

impl Lang {
    /// "pt-BR" or "en-US".
    pub fn code(self) -> &'static str {
        match self {
            Self::Pt => "pt-BR",
            Self::En => "en-US",
        }
    }

    /// Its own name, in itself: what the language list shows.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pt => "Português (Brasil)",
            Self::En => "English (US)",
        }
    }

    /// "pt-BR", "pt_BR.UTF-8", "en", "EN-us"… Anything Portuguese is Portuguese; anything else, English.
    pub fn parse(text: &str) -> Option<Self> {
        let main = text.trim().split(['-', '_', '.', '@']).next()?.to_ascii_lowercase();
        match main.as_str() {
            "pt" => Some(Self::Pt),
            "" | "c" | "posix" => None,
            _ => Some(Self::En),
        }
    }

    /// Only "pt…" or "en…": what may be typed on the command line.
    pub fn from_code(text: &str) -> Option<Self> {
        match text.trim().split(['-', '_']).next()?.to_ascii_lowercase().as_str() {
            "pt" => Some(Self::Pt),
            "en" => Some(Self::En),
            _ => None,
        }
    }
}

/// The system's language: Portuguese when it is Portuguese, English otherwise.
pub fn system() -> Lang {
    sys_locale::get_locales().find_map(|l| Lang::parse(&l)).unwrap_or(Lang::En)
}

fn choice_file() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("mao-sshclient").join("language"))
}

/// What the person picked before, or Auto.
pub fn choice() -> Choice {
    let text = choice_file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    match text.trim() {
        "pt-BR" => Choice::Pinned(Lang::Pt),
        "en-US" => Choice::Pinned(Lang::En),
        _ => Choice::Auto,
    }
}

impl Choice {
    pub fn lang(self) -> Lang {
        match self {
            Self::Auto => system(),
            Self::Pinned(lang) => lang,
        }
    }
}

/// Keeps the choice for the next time and switches to it now.
pub fn choose(choice: Choice) -> std::io::Result<()> {
    set(choice.lang());
    let Some(file) = choice_file() else { return Ok(()) };
    match choice {
        Choice::Auto => match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
        Choice::Pinned(lang) => {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&file, lang.code())
        }
    }
}

/// Sets the language the program starts in: the one asked for on the command line, else the
/// person's choice, else the system's.
pub fn start(asked: Option<Lang>) {
    set(asked.unwrap_or_else(|| choice().lang()));
}

/// A text in both languages; gives the one in use. Both must be plain literals.
#[macro_export]
macro_rules! tr {
    ($pt:literal, $en:literal $(,)?) => {
        if $crate::i18n::is_en() { $en } else { $pt }
    };
}

/// Like `format!`, with the text in both languages. Both see the same values.
#[macro_export]
macro_rules! trf {
    ($pt:literal, $en:literal $(, $($arg:tt)*)?) => {
        if $crate::i18n::is_en() { format!($en $(, $($arg)*)?) } else { format!($pt $(, $($arg)*)?) }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_read_from_system_names() {
        for (text, lang) in [
            ("pt-BR", Some(Lang::Pt)),
            ("pt_BR.UTF-8", Some(Lang::Pt)),
            ("pt", Some(Lang::Pt)),
            ("PT-pt", Some(Lang::Pt)),
            ("en-US", Some(Lang::En)),
            ("es-ES", Some(Lang::En)),
            ("C", None),
            ("", None),
        ] {
            assert_eq!(Lang::parse(text), lang, "{text:?}");
        }
        assert_eq!(Lang::from_code("en-US"), Some(Lang::En));
        assert_eq!(Lang::from_code("pt_BR"), Some(Lang::Pt));
        assert_eq!(Lang::from_code("xx"), None, "a typed language must be one of the two");
    }

    #[test]
    fn texts_follow_the_language() {
        let host = "web";
        with_lang(Lang::En, || {
            assert_eq!(tr!("Salvar", "Save"), "Save");
            assert_eq!(trf!("Conectando a {host}…", "Connecting to {host}…"), "Connecting to web…");
            assert_eq!(trf!("{} de {}", "{} of {}", 1, 2), "1 of 2");
        });
        with_lang(Lang::Pt, || {
            assert_eq!(tr!("Salvar", "Save"), "Salvar");
            assert_eq!(trf!("Conectando a {host}…", "Connecting to {host}…"), "Conectando a web…");
        });
    }
}
