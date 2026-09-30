// Gamepad Shell - on-screen keyboard word suggestions
//
// A frequency-ranked word list per language (data/osk/dict/<lang>.txt -
// see that directory's README for where they come from) and the two
// lookups the suggestion strip needs: prefix completion ("keyb" ->
// keyboard) and single-edit correction ("teh" -> the). Matching is
// accent- and case-insensitive (typing "cafe" offers "café"), and the
// typed word's capitalisation is carried over to whatever is suggested.
//
// Deliberately stateless with respect to the user: nothing typed is ever
// learned or written to disk. The system-wide keyboard types into games
// and apps without knowing whether the field is a password, so a learned
// dictionary would be a plain-text log of whatever passwords were typed.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

/// Compile-time default; see settings_audio_ui.rs's identical constant.
const PKGDATADIR: &str = "/usr/share/gamepad-shell";

pub struct Word {
    /// As it should be typed, e.g. "café", "I".
    pub text: String,
    /// Lower-cased, accents folded - the matching key, e.g. "cafe", "i".
    pub key: String,
    /// ln(count / top count): 0.0 for the most common word, negative for
    /// the rest.
    pub log_freq: f32,
}

pub struct Dictionary {
    /// Sorted by `key`, so a prefix is a contiguous range.
    words: Vec<Word>,
    /// Word indices by (first, last) character of `key` - how the swipe
    /// decoder narrows 15k words down to the few dozen worth scoring.
    by_ends: HashMap<(char, char), Vec<u32>>,
}

/// Lower-cases and strips diacritics from Latin letters, so that "Émile",
/// "emile" and "EMILE" all match each other. Characters outside the table
/// are just lower-cased.
pub fn fold(c: char) -> char {
    let lower = c.to_lowercase().next().unwrap_or(c);
    match lower {
        'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' | 'ā' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' => 'i',
        'ł' => 'l',
        'ñ' | 'ń' => 'n',
        'ò' | 'ó' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' => 'o',
        'ś' | 'š' => 's',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
        'ý' | 'ÿ' => 'y',
        'ž' | 'ź' | 'ż' => 'z',
        other => other,
    }
}

pub fn fold_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let lower = c.to_lowercase().next().unwrap_or(c);
        match lower {
            'ß' => out.push_str("ss"),
            'œ' => out.push_str("oe"),
            'æ' => out.push_str("ae"),
            _ => out.push(fold(lower)),
        }
    }
    out
}

/// Applies the capitalisation someone started typing to a suggestion:
/// "He" -> "Hello", "HE" -> "HELLO", "he" -> "hello". A dictionary word
/// that is itself capitalised ("I", a name) keeps that regardless.
pub fn match_case(typed: &str, word: &str) -> String {
    let mut typed_chars = typed.chars();
    let first_upper = typed_chars.next().is_some_and(char::is_uppercase);
    let all_upper = first_upper && typed.chars().count() > 1 && typed.chars().all(|c| !c.is_lowercase());
    if all_upper {
        return word.to_uppercase();
    }
    if first_upper {
        let mut chars = word.chars();
        return match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => String::new(),
        };
    }
    word.to_string()
}

impl Dictionary {
    /// `word count` per line, most frequent first (the order is not
    /// relied on - counts are).
    pub fn parse(text: &str) -> Dictionary {
        let mut raw: Vec<(String, f64)> = Vec::new();
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let (Some(word), Some(count)) = (parts.next(), parts.next()) else { continue };
            let Ok(count) = count.parse::<f64>() else { continue };
            if count > 0.0 {
                raw.push((word.to_string(), count));
            }
        }
        let top = raw.iter().map(|(_, c)| *c).fold(1.0, f64::max);

        let mut words: Vec<Word> = raw
            .into_iter()
            .map(|(text, count)| Word { key: fold_str(&text), text, log_freq: (count / top).ln() as f32 })
            .collect();
        words.sort_by(|a, b| a.key.cmp(&b.key).then(b.log_freq.total_cmp(&a.log_freq)));

        let mut by_ends: HashMap<(char, char), Vec<u32>> = HashMap::new();
        for (index, word) in words.iter().enumerate() {
            if let (Some(first), Some(last)) = (word.key.chars().next(), word.key.chars().last()) {
                by_ends.entry((first, last)).or_default().push(index as u32);
            }
        }

        Dictionary { words, by_ends }
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn word(&self, index: u32) -> &Word {
        &self.words[index as usize]
    }

    pub fn with_ends(&self, first: char, last: char) -> &[u32] {
        self.by_ends.get(&(first, last)).map(Vec::as_slice).unwrap_or(&[])
    }

    fn prefix_range(&self, key: &str) -> &[Word] {
        let start = self.words.partition_point(|w| w.key.as_str() < key);
        let end = start + self.words[start..].partition_point(|w| w.key.starts_with(key));
        &self.words[start..end]
    }

    pub fn contains(&self, word: &str) -> bool {
        let key = fold_str(word);
        self.prefix_range(&key).iter().any(|w| w.key == key)
    }

    /// Up to `limit` suggestions for a partly typed word, most likely
    /// first: completions of it, then (if it is at least three letters
    /// and too few completions exist) single-edit corrections. The typed
    /// word itself is never suggested back. Case follows `typed`.
    pub fn suggest(&self, typed: &str, limit: usize) -> Vec<String> {
        if typed.is_empty() || limit == 0 {
            return Vec::new();
        }
        let key = fold_str(typed);

        let mut completions: Vec<&Word> = self.prefix_range(&key).iter().filter(|w| w.text != typed).collect();
        // An exact accent-folded match ("cafe" -> "café") is the most
        // useful thing to offer, whatever its frequency.
        completions.sort_by(|a, b| (b.key == key).cmp(&(a.key == key)).then(b.log_freq.total_cmp(&a.log_freq)));

        let mut out: Vec<String> = Vec::new();
        for word in completions {
            let cased = match_case(typed, &word.text);
            if cased != typed && !out.contains(&cased) {
                out.push(cased);
            }
            if out.len() == limit {
                return out;
            }
        }

        if key.chars().count() >= 3 && !self.contains(typed) {
            for cased in self.corrections(&key).into_iter().map(|w| match_case(typed, &w.text)) {
                if !out.contains(&cased) {
                    out.push(cased);
                }
                if out.len() == limit {
                    break;
                }
            }
        }
        out
    }

    /// Words one edit (insert/delete/substitute/transpose) away from
    /// `key`, most frequent first. A linear scan, but length- and
    /// first-letter-filtered so it only fully compares a few hundred.
    fn corrections(&self, key: &str) -> Vec<&Word> {
        let chars: Vec<char> = key.chars().collect();
        let len = chars.len();
        let mut found: Vec<&Word> = self
            .words
            .iter()
            .filter(|w| {
                let wlen = w.key.chars().count();
                wlen.abs_diff(len) <= 1 && within_one_edit(&chars, &w.key.chars().collect::<Vec<_>>())
            })
            .collect();
        found.sort_by(|a, b| b.log_freq.total_cmp(&a.log_freq));
        found.truncate(8);
        found
    }
}

/// Optimal-string-alignment distance <= 1, without building the matrix.
fn within_one_edit(a: &[char], b: &[char]) -> bool {
    if a == b {
        return false;
    }
    match a.len() as isize - b.len() as isize {
        0 => {
            let diffs: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
            match diffs.as_slice() {
                [_] => true,
                [i, j] => *j == i + 1 && a[*i] == b[*j] && a[*j] == b[*i],
                _ => false,
            }
        }
        1 | -1 => {
            let (long, short) = if a.len() > b.len() { (a, b) } else { (b, a) };
            let skip = (0..short.len()).find(|&i| long[i] != short[i]).unwrap_or(short.len());
            long[skip + 1..] == short[skip..]
        }
        _ => false,
    }
}

// ---------------------------------------------------------------- loading

fn dict_dirs() -> Vec<PathBuf> {
    let pkgdatadir = match std::env::var_os("GAMEPAD_PKGDATADIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(PKGDATADIR),
    };
    // Not glib::user_data_dir(): GLib caches the XDG directories on first
    // use, and the unit tests that point XDG_* at temporary directories
    // (toplevels.rs, app_catalog.rs) share this process - resolving it by
    // hand keeps a dictionary lookup from freezing the real paths under
    // them. Same approach as device_profile.rs's user config lookup.
    let user_data = std::env::var_os("XDG_DATA_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    let mut dirs: Vec<PathBuf> = user_data.map(|dir| dir.join("gamepad-shell/osk/dict")).into_iter().collect();
    dirs.extend([

        pkgdatadir.join("osk/dict"),
        // Source tree, so `cargo run` works without an install step - the
        // same fallback settings_audio_ui.rs's test tone uses.
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../data/osk/dict")),
    ]);
    dirs
}

thread_local! {
    static CACHE: RefCell<HashMap<String, Option<Rc<Dictionary>>>> = RefCell::new(HashMap::new());
}

/// The word list for an ISO 639-1 language code, loaded on first use and
/// cached for the process lifetime (including a miss, so an unsupported
/// language costs one lookup, not one per keystroke). A user's own
/// ~/.local/share/gamepad-shell/osk/dict/<lang>.txt overrides the shipped
/// one.
pub fn dictionary(lang: &str) -> Option<Rc<Dictionary>> {
    CACHE.with(|cache| {
        cache
            .borrow_mut()
            .entry(lang.to_string())
            .or_insert_with(|| {
                let file = format!("{lang}.txt");
                let text = dict_dirs().into_iter().find_map(|dir| std::fs::read_to_string(dir.join(&file)).ok())?;
                let dict = Dictionary::parse(&text);
                tracing::debug!(lang, words = dict.len(), "loaded on-screen keyboard dictionary");
                Some(Rc::new(dict))
            })
            .clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny() -> Dictionary {
        Dictionary::parse("the 1000\nthey 500\nthere 400\nthen 300\nhello 200\nhelp 150\ncafé 50\nI 900\nkeyboard 20\n")
    }

    #[test]
    fn completes_by_frequency() {
        let dict = tiny();
        assert_eq!(dict.suggest("th", 3), vec!["the", "they", "there"]);
        assert_eq!(dict.suggest("hel", 3), vec!["hello", "help"]);
    }

    #[test]
    fn never_suggests_the_typed_word_back() {
        let dict = tiny();
        assert!(!dict.suggest("the", 3).contains(&"the".to_string()));
        assert_eq!(dict.suggest("the", 3), vec!["they", "there", "then"]);
    }

    #[test]
    fn carries_capitalisation() {
        let dict = tiny();
        assert_eq!(dict.suggest("Hel", 1), vec!["Hello"]);
        assert_eq!(dict.suggest("HEL", 1), vec!["HELLO"]);
        // "I" is capitalised in the dictionary itself, so a lone "i"
        // offers the fix.
        assert_eq!(dict.suggest("i", 1), vec!["I"]);
    }

    #[test]
    fn accent_insensitive() {
        let dict = tiny();
        assert_eq!(dict.suggest("cafe", 1), vec!["café"]);
        assert_eq!(dict.suggest("caf", 1), vec!["café"]);
        assert!(dict.contains("CAFÉ"));
    }

    #[test]
    fn folds_ligatures_and_eszett() {
        assert_eq!(fold_str("Straße"), "strasse");
        assert_eq!(fold_str("cœur"), "coeur");
        assert_eq!(fold_str("æther"), "aether");
    }

    #[test]
    fn corrects_single_typos() {
        let dict = tiny();
        assert_eq!(dict.suggest("teh", 1), vec!["the"], "transposition");
        assert_eq!(dict.suggest("keybaord", 1), vec!["keyboard"], "transposition mid-word");
        assert_eq!(dict.suggest("helo", 3)[0], "hello", "missing letter");
        assert!(dict.suggest("hwllo", 3).contains(&"hello".to_string()), "substitution");
    }

    #[test]
    fn edit_distance_helper() {
        let d = |a: &str, b: &str| within_one_edit(&a.chars().collect::<Vec<_>>(), &b.chars().collect::<Vec<_>>());
        assert!(d("abc", "abd"));
        assert!(d("abc", "acb"));
        assert!(d("abc", "ab"));
        assert!(d("ab", "abc"));
        assert!(d("abc", "xabc"));
        assert!(!d("abc", "abc"));
        assert!(!d("abc", "cba"));
        assert!(!d("abc", "a"));
    }

    #[test]
    fn empty_input_suggests_nothing() {
        assert!(tiny().suggest("", 3).is_empty());
    }

    #[test]
    fn shipped_dictionaries_load() {
        for lang in ["en", "de", "fr", "es", "it", "pt", "sv", "fi"] {
            let dict = dictionary(lang).unwrap_or_else(|| panic!("no dictionary for {lang}"));
            assert!(dict.len() > 10_000, "{lang} has only {} words", dict.len());
        }
        for layout in crate::osk::layout::all() {
            assert!(dictionary(layout.lang).is_some(), "no dictionary for {} ({})", layout.id, layout.lang);
        }
        assert!(dictionary("xx").is_none());
        let en = dictionary("en").unwrap();
        assert_eq!(en.suggest("keyb", 1), vec!["keyboard"]);
        assert!(en.contains("the"));
    }
}
