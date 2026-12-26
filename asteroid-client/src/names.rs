//! NameChanger's names, where the chat (a crate below the game's) can reach them: the real one and
//! the one to show instead. The mod sets them each tick.
//!
//! The chat's text type can't be named from this crate, so the part that walks a text is a function
//! of the game module `asteroid_tab`, handed over once as [`set_renamer`] and called through `Any`.
use std::{
    any::Any,
    sync::{Mutex, OnceLock},
};

type Renamer = fn(&mut dyn Any, &str, &str);

static NAMES: Mutex<Option<(String, String)>> = Mutex::new(None);
static RENAMER: OnceLock<Renamer> = OnceLock::new();

pub fn set(names: Option<(String, String)>) {
    if let Ok(mut n) = NAMES.lock() {
        *n = names;
    }
}
/// The name shown, when NameChanger is on.
pub fn shown() -> Option<String> {
    NAMES.lock().ok()?.as_ref().map(|n| n.1.clone())
}
pub fn set_renamer(renamer: Renamer) {
    let _ = RENAMER.set(renamer);
}
/// A line on its way to the chat: `text` is the game's text type.
pub fn rename(text: &mut dyn Any) {
    let Some(renamer) = RENAMER.get() else {
        return;
    };
    let names = NAMES.lock().ok().and_then(|n| n.clone());
    if let Some((real, shown)) = names {
        renamer(text, &real, &shown);
    }
}
/// `text` with each `real` replaced by `shown`, whatever its case; None when
/// `real` is not in it, or `shown` already is (a rename applied twice).
pub fn replace(text: &str, real: &str, shown: &str) -> Option<String> {
    // ASCII lowering keeps every byte index, so matches found in `lower` cut `text` too.
    let lower = text.to_ascii_lowercase();
    let (needle, done) = (real.to_ascii_lowercase(), shown.to_ascii_lowercase());
    // A new name that holds the old one ("Steve" to "Steve2") would grow on each pass.
    let twice = done.contains(&needle) && lower.contains(&done);
    if needle.is_empty() || !lower.contains(&needle) || twice {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(i) = lower[at..].find(&needle) {
        out.push_str(&text[at..at + i]);
        out.push_str(shown);
        at += i + needle.len();
    }
    out.push_str(&text[at..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::replace;

    #[test]
    fn replaces_whatever_the_case() {
        assert_eq!(replace("<Steve> hi steve", "Steve", "Bob").as_deref(), Some("<Bob> hi Bob"));
        assert_eq!(replace("nothing here", "Steve", "Bob"), None);
        assert_eq!(replace("", "Steve", "Bob"), None);
    }
    #[test]
    fn a_line_naming_both_is_still_changed() {
        assert_eq!(replace("Bob hit Steve", "Steve", "Bob").as_deref(), Some("Bob hit Bob"));
    }
    #[test]
    fn a_longer_name_does_not_grow() {
        assert_eq!(replace("Steve", "Steve", "Steve2").as_deref(), Some("Steve2"));
        assert_eq!(replace("Steve2", "Steve", "Steve2"), None);
    }
    #[test]
    fn keeps_other_letters_whole() {
        assert_eq!(replace("žluťoučký Steve ☃", "steve", "Ně").as_deref(), Some("žluťoučký Ně ☃"));
    }
}
