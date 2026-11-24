// Gamepad Shell - on-screen keyboard layouts
//
// Pure data: what keys exist, where, how wide, and what they do. Nothing
// here knows about GTK or Wayland - `super::keyboard` turns a `Layout` into
// widgets, `super::nav` moves a controller cursor over its geometry, and
// `crate::vkbd`'s keymap is built from `all_typable_chars()` so every
// character any layout can produce is guaranteed typeable.
//
// Every layout shares the same PC-style shape (a handheld is a PC: games
// want Esc/Tab/Ctrl/Alt/arrows/F-keys, not a phone keyboard) and the same
// Symbols and Function layers. Only the Letters layer is per-language, and
// it is written as four short token strings - see `letters_layer()` - so
// adding a language is mostly a data change: add a `LayoutSpec` to
// `LAYOUTS`, and optionally drop a word list into data/osk/dict/ for
// suggestions and swipe typing.
//
// Widths are in quarter-key units so 1.25u/1.75u/2.25u keys (the usual
// keyboard proportions) are exact integers; every row totals
// `ROW_UNITS` (15 keys wide), which `tests::every_row_is_full_width`
// enforces for every layer of every layout.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeSet;
use std::sync::OnceLock;

use crate::i18n::N_;

/// One key-width unit, in the quarter-units `Key::width` is measured in.
pub const U: u8 = 4;

/// Every row of every layer is exactly this wide (15 keys).
pub const ROW_UNITS: u8 = 15 * U;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LayerId {
    Letters,
    Symbols,
    Function,
}

impl LayerId {
    /// The Select/View button's cycle order - see `Keyboard::cycle_layer()`.
    pub fn next(self) -> LayerId {
        match self {
            LayerId::Letters => LayerId::Symbols,
            LayerId::Symbols => LayerId::Function,
            LayerId::Function => LayerId::Letters,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Modifier {
    Shift,
    Ctrl,
    Alt,
}

/// Non-character keys - everything that maps to a fixed evdev keycode
/// rather than to whatever keycode happens to produce a given character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Special {
    Escape,
    Tab,
    Enter,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Left,
    Right,
    Up,
    Down,
    PrintScreen,
    ScrollLock,
    Pause,
    Menu,
    /// F1-F12.
    F(u8),
}

impl Special {
    /// Keys that auto-repeat while held (touch or controller) - editing
    /// and cursor movement, the same set a hardware keyboard user leans on
    /// key-repeat for. Deliberately not Enter/Tab/Esc: repeating those is
    /// never what anyone wants from a held on-screen key.
    pub fn repeats(self) -> bool {
        matches!(
            self,
            Special::Backspace
                | Special::Delete
                | Special::Left
                | Special::Right
                | Special::Up
                | Special::Down
                | Special::PageUp
                | Special::PageDown
        )
    }
}

/// One-tap editing shortcuts on the Function layer - a controller user has
/// no comfortable way to chord Ctrl+V, and pasting a Steam Guard code or a
/// password from the clipboard is exactly the kind of thing a handheld
/// needs to make easy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shortcut {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Find,
    Save,
    /// Alt+Tab - the compositor turns this into its own app switcher (see
    /// compositor/window_manager.cpp's handle_global_event()), or passes
    /// it to the focused app in single-app mode.
    AltTab,
}

impl Shortcut {
    /// The Ctrl (or Alt) + character this shortcut is sent as, for targets
    /// that can only speak key events (the virtual keyboard).
    pub fn chord(self) -> (Modifier, char) {
        match self {
            Shortcut::Undo => (Modifier::Ctrl, 'z'),
            Shortcut::Redo => (Modifier::Ctrl, 'y'),
            Shortcut::Cut => (Modifier::Ctrl, 'x'),
            Shortcut::Copy => (Modifier::Ctrl, 'c'),
            Shortcut::Paste => (Modifier::Ctrl, 'v'),
            Shortcut::SelectAll => (Modifier::Ctrl, 'a'),
            Shortcut::Find => (Modifier::Ctrl, 'f'),
            Shortcut::Save => (Modifier::Ctrl, 's'),
            Shortcut::AltTab => (Modifier::Alt, '\t'),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// A character key. `shifted` is what Shift produces: the upper case
    /// letter for letters, the symbol printed above it otherwise (`1`/`!`).
    Char { base: char, shifted: char },
    Space,
    Special(Special),
    Modifier(Modifier),
    CapsLock,
    Layer(LayerId),
    Shortcut(Shortcut),
    /// Empty space, for rows that are deliberately not packed edge to
    /// edge. Never selectable.
    Spacer,
}

/// Whether Caps Lock applies to a key: a letter whose Shift form is its
/// own upper case. Not German `ß?`, whose Shift form is `?` - Caps Lock
/// must not turn ß into a question mark.
pub fn is_cased_letter(base: char, shifted: char) -> bool {
    base.is_alphabetic() && shifted != base && single_upper(base) == shifted
}

impl Action {
    pub fn is_letter(&self) -> bool {
        matches!(self, Action::Char { base, .. } if base.is_alphabetic())
    }

    /// Whether a controller cursor can land on this key.
    pub fn selectable(&self) -> bool {
        !matches!(self, Action::Spacer)
    }

    /// The character this key types for a given shift/caps state. Caps
    /// Lock only affects letters, and Shift+Caps gives lower case again -
    /// the same rules a physical keyboard follows.
    pub fn output_char(&self, shift: bool, caps: bool) -> Option<char> {
        match *self {
            Action::Char { base, shifted } => {
                let use_shifted = if is_cased_letter(base, shifted) { shift ^ caps } else { shift };
                Some(if use_shifted { shifted } else { base })
            }
            Action::Space => Some(' '),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub action: Action,
    /// Fixed label for non-character keys. Character keys are labelled
    /// from their `Action::Char` at draw time instead, since the label
    /// changes with Shift/Caps.
    pub label: &'static str,
    /// Quarter-key units - see `U`.
    pub width: u8,
    /// Long-press / hold-A alternates (accents, currency, typographic
    /// quotes...), lower case - `alternates_for()` upper-cases them along
    /// with the key itself.
    pub alternates: Vec<char>,
}

impl Key {
    fn special(action: Action, label: &'static str, width: u8) -> Key {
        Key { action, label, width, alternates: Vec::new() }
    }

    fn char_key(base: char, shifted: char) -> Key {
        Key { action: Action::Char { base, shifted }, label: "", width: U, alternates: alternates_for(base) }
    }

    /// The alternates to offer for the current shift/caps state, in the
    /// same case as the key's own label.
    pub fn alternates_for_state(&self, shift: bool, caps: bool) -> Vec<char> {
        let upper = match self.action {
            Action::Char { base, shifted } if is_cased_letter(base, shifted) => shift ^ caps,
            _ => false,
        };
        self.alternates.iter().map(|&c| if upper { single_upper(c) } else { c }).collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub keys: Vec<Key>,
}

impl Row {
    pub fn width(&self) -> u32 {
        self.keys.iter().map(|k| k.width as u32).sum()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub id: LayerId,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// Stable identifier, stored in GSettings (`osk-layouts`/`osk-layout`).
    pub id: &'static str,
    /// Native-language name, shown on the space bar and in Settings.
    pub name: &'static str,
    /// Two-letter badge for the layout switcher button.
    pub short: &'static str,
    /// ISO 639-1 code - picks the word list (data/osk/dict/<lang>.txt).
    pub lang: &'static str,
    pub layers: Vec<Layer>,
}

impl Layout {
    pub fn layer(&self, id: LayerId) -> &Layer {
        self.layers.iter().find(|layer| layer.id == id).expect("every layout has every layer")
    }
}

/// `c`'s upper case if it has a single-character one (so not `ß`, whose
/// upper case is "SS"), else `c` itself.
pub fn single_upper(c: char) -> char {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

// ------------------------------------------------------------ alternates

/// Shared long-press alternates, covering the accented letters of every
/// Latin-script language a layout here exists for, plus the typographic
/// punctuation and currency people otherwise have no way to type. Shared
/// rather than per-layout so a French speaker on the US layout (or anyone
/// typing a name) still reaches `é` - the same thing every phone keyboard
/// does.
fn alternates_for(base: char) -> Vec<char> {
    let alts = match base {
        'a' => "àáâäæãåā",
        'c' => "çćč",
        'e' => "éèêëēėę",
        'i' => "íìîïīį",
        'l' => "ł",
        'n' => "ñń",
        'o' => "óòôöœøōõ",
        's' => "ßśš",
        'u' => "úùûüū",
        'y' => "ýÿ",
        'z' => "žźż",
        '$' | '4' => "€£¥¢",
        '?' => "¿",
        '!' | '1' => "¡",
        '"' => "«»“”„",
        '\'' => "‘’",
        '-' => "–—",
        '.' => "…",
        '*' | '8' => "•",
        '0' => "°",
        '<' => "«",
        '>' => "»",
        _ => "",
    };
    alts.chars().filter(|&c| c != base).collect()
}

// ------------------------------------------------------------ builders

/// Space-separated tokens, one key each: a one-character token is a
/// letter/symbol whose shifted form is its upper case (or itself), a
/// two-character token is `base` then `shifted`.
fn tokens(spec: &str) -> Vec<Key> {
    spec.split(' ')
        .filter(|token| !token.is_empty())
        .map(|token| {
            let mut chars = token.chars();
            let base = chars.next().expect("non-empty token");
            let shifted = chars.next().unwrap_or_else(|| single_upper(base));
            assert!(chars.next().is_none(), "token {token:?} is more than two characters");
            Key::char_key(base, shifted)
        })
        .collect()
}

/// Assembles a row and stretches one key to make it exactly `ROW_UNITS`
/// wide: `flex` if given, else the last of `mid`. Every row needs one
/// odd-sized key somewhere (Backspace, Enter, the right Shift...) and this
/// keeps each layout's data free of width arithmetic.
fn row(left: Vec<Key>, mut mid: Vec<Key>, flex: Option<Key>, right: Vec<Key>) -> Row {
    let fixed: u32 = left.iter().chain(mid.iter()).chain(right.iter()).map(|k| k.width as u32).sum();
    let mut keys = left;
    match flex {
        Some(mut flex) => {
            flex.width = (ROW_UNITS as u32 - fixed) as u8;
            keys.append(&mut mid);
            keys.push(flex);
        }
        None => {
            let mut last = mid.pop().expect("a row with no flex key needs at least one key");
            last.width = (ROW_UNITS as u32 - (fixed - last.width as u32)) as u8;
            keys.append(&mut mid);
            keys.push(last);
        }
    }
    keys.extend(right);
    Row { keys }
}

fn sp(special: Special, label: &'static str, width: u8) -> Key {
    Key::special(Action::Special(special), label, width)
}

fn modifier(m: Modifier, label: &'static str, width: u8) -> Key {
    Key::special(Action::Modifier(m), label, width)
}

fn layer_key(target: LayerId, label: &'static str, width: u8) -> Key {
    Key::special(Action::Layer(target), label, width)
}

fn shortcut(s: Shortcut, label: &'static str, width: u8) -> Key {
    Key::special(Action::Shortcut(s), label, width)
}

/// The row every layer ends with, so Space/arrows/modifiers never move
/// when switching layers: only the layer key's label changes.
fn bottom_row(layer: LayerId) -> Row {
    let layer_switch = match layer {
        LayerId::Letters => layer_key(LayerId::Symbols, "&123", 5),
        _ => layer_key(LayerId::Letters, "ABC", 5),
    };
    row(
        vec![sp(Special::Escape, "Esc", 5), modifier(Modifier::Ctrl, "Ctrl", 5), modifier(Modifier::Alt, "Alt", 5), layer_switch],
        vec![],
        Some(Key::special(Action::Space, "", 0)),
        vec![sp(Special::Left, "\u{2190}", U), sp(Special::Up, "\u{2191}", U), sp(Special::Down, "\u{2193}", U), sp(Special::Right, "\u{2192}", U)],
    )
}

/// The four per-language rows, top to bottom: number row (Backspace
/// fills its right end), then the three letter rows, whose left edges are
/// Tab, Caps Lock and Shift. `row1`'s own last key stretches to fill;
/// `row2`/`row3` end in Enter/Shift, which do.
struct LettersSpec {
    row0: &'static str,
    row1: &'static str,
    row2: &'static str,
    row3: &'static str,
}

fn letters_layer(spec: &LettersSpec) -> Layer {
    Layer {
        id: LayerId::Letters,
        rows: vec![
            row(vec![], tokens(spec.row0), Some(sp(Special::Backspace, "\u{232b}", 0)), vec![]),
            row(vec![sp(Special::Tab, "Tab", 6)], tokens(spec.row1), None, vec![]),
            row(vec![Key::special(Action::CapsLock, "Caps", 7)], tokens(spec.row2), Some(sp(Special::Enter, "Enter", 0)), vec![]),
            row(vec![modifier(Modifier::Shift, "\u{21e7}", 9)], tokens(spec.row3), Some(modifier(Modifier::Shift, "\u{21e7}", 0)), vec![]),
            bottom_row(LayerId::Letters),
        ],
    }
}

/// One-tap access to every printable ASCII symbol (no Shift needed), a
/// numpad block for digits, and the common non-ASCII symbols - the layer
/// for IP addresses, times, and passwords.
fn symbols_layer() -> Layer {
    Layer {
        id: LayerId::Symbols,
        rows: vec![
            row(vec![], tokens("! @ # $ % ^ & * ( ) 7 8 9"), Some(sp(Special::Backspace, "\u{232b}", 0)), vec![]),
            row(vec![], tokens("~ ` - _ = + [ ] { } 4 5 6"), Some(sp(Special::Enter, "Enter", 0)), vec![]),
            row(vec![], tokens("< > / \\ | ; : ' \" ? 1 2 3 ,"), None, vec![]),
            row(
                vec![],
                {
                    let mut keys = tokens("€ £ ¥ ¢ ° § ¿ ¡ « »");
                    let mut zero = tokens("0");
                    zero[0].width = 2 * U;
                    keys.append(&mut zero);
                    keys.append(&mut tokens("."));
                    keys
                },
                Some(layer_key(LayerId::Function, "Fn", 0)),
                vec![],
            ),
            bottom_row(LayerId::Symbols),
        ],
    }
}

/// F-keys, the navigation cluster, and one-tap editing shortcuts.
fn function_layer() -> Layer {
    const F_LABELS: [&str; 12] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"];
    let f_keys: Vec<Key> = (1..=12u8).map(|n| sp(Special::F(n), F_LABELS[n as usize - 1], U)).collect();

    Layer {
        id: LayerId::Function,
        rows: vec![
            row(vec![sp(Special::Escape, "Esc", 6)], f_keys, Some(sp(Special::Delete, "Del", 0)), vec![]),
            row(
                vec![sp(Special::Tab, "Tab", 6), sp(Special::Insert, "Ins", 6), sp(Special::Home, "Home", 6), sp(Special::PageUp, "PgUp", 6)],
                vec![shortcut(Shortcut::Undo, "Undo", 9), shortcut(Shortcut::Cut, "Cut", 9), shortcut(Shortcut::Copy, "Copy", 9)],
                Some(shortcut(Shortcut::Paste, "Paste", 0)),
                vec![],
            ),
            row(
                vec![Key::special(Action::CapsLock, "Caps", 6), sp(Special::PrintScreen, "PrtSc", 6), sp(Special::End, "End", 6), sp(Special::PageDown, "PgDn", 6)],
                vec![shortcut(Shortcut::Redo, "Redo", 9), shortcut(Shortcut::SelectAll, "Select all", 9), shortcut(Shortcut::Find, "Find", 9)],
                Some(shortcut(Shortcut::Save, "Save", 0)),
                vec![],
            ),
            row(
                vec![modifier(Modifier::Shift, "\u{21e7}", 8), sp(Special::Menu, "Menu", 8), sp(Special::ScrollLock, "ScrLk", 8), sp(Special::Pause, "Pause", 8)],
                vec![shortcut(Shortcut::AltTab, "Alt+Tab", 16)],
                Some(layer_key(LayerId::Symbols, "&123", 0)),
                vec![],
            ),
            bottom_row(LayerId::Function),
        ],
    }
}

// ------------------------------------------------------------ layouts

struct LayoutSpec {
    id: &'static str,
    name: &'static str,
    short: &'static str,
    lang: &'static str,
    letters: LettersSpec,
}

/// US-style number row, shared by the layouts whose real-world number row
/// needs Shift for digits (AZERTY) or is otherwise unhelpful on a
/// touchscreen - digits unshifted is what every phone layout does too.
const US_NUMBER_ROW: &str = "`~ 1! 2@ 3# 4$ 5% 6^ 7& 8* 9( 0) -_ =+";

const LAYOUTS: &[LayoutSpec] = &[
    LayoutSpec {
        id: "us",
        name: N_("English (US)"),
        short: "EN",
        lang: "en",
        letters: LettersSpec {
            row0: US_NUMBER_ROW,
            row1: "q w e r t y u i o p [{ ]} \\|",
            row2: "a s d f g h j k l ;: '\"",
            row3: "z x c v b n m ,< .> /?",
        },
    },
    LayoutSpec {
        id: "gb",
        name: N_("English (UK)"),
        short: "GB",
        lang: "en",
        letters: LettersSpec {
            row0: "`¬ 1! 2\" 3£ 4$ 5% 6^ 7& 8* 9( 0) -_ =+",
            row1: "q w e r t y u i o p [{ ]} #~",
            row2: "a s d f g h j k l ;: '@",
            row3: "\\| z x c v b n m ,< .> /?",
        },
    },
    LayoutSpec {
        id: "de",
        name: N_("Deutsch"),
        short: "DE",
        lang: "de",
        letters: LettersSpec {
            // The real German layout's last number-row key is a dead
            // accent key, useless here (alternates cover accents) - @ and
            // € are far more useful there than hidden behind AltGr.
            row0: "^° 1! 2\" 3§ 4$ 5% 6& 7/ 8( 9) 0= ß? @€",
            row1: "q w e r t z u i o p ü +* #'",
            row2: "a s d f g h j k l ö ä",
            row3: "<> y x c v b n m ,; .: -_",
        },
    },
    LayoutSpec {
        id: "ch",
        name: N_("Deutsch (Schweiz)"),
        short: "CH",
        lang: "de",
        letters: LettersSpec {
            row0: "§° 1+ 2\" 3* 4ç 5% 6& 7/ 8( 9) 0= '? ^`",
            row1: "q w e r t z u i o p ü ¨!",
            row2: "a s d f g h j k l ö ä $£",
            row3: "<> y x c v b n m ,; .: -_",
        },
    },
    LayoutSpec {
        id: "fr",
        name: N_("Fran\u{e7}ais"),
        short: "FR",
        lang: "fr",
        letters: LettersSpec {
            row0: US_NUMBER_ROW,
            row1: "a z e r t y u i o p é è ç",
            row2: "q s d f g h j k l m ù",
            // `.` unshifted (unlike real AZERTY's `;.`) - typing a
            // sentence should not need Shift for every full stop.
            row3: "w x c v b n ,? .; :/ à",
        },
    },
    LayoutSpec {
        id: "ch-fr",
        name: N_("Français (Suisse)"),
        short: "CF",
        lang: "fr",
        letters: LettersSpec {
            row0: "§° 1+ 2\" 3* 4ç 5% 6& 7/ 8( 9) 0= '? ^`",
            row1: "q w e r t z u i o p è ¨!",
            row2: "a s d f g h j k l é à $£",
            row3: "<> y x c v b n m ,; .: -_",
        },
    },
    LayoutSpec {
        id: "be",
        name: N_("Français (Belgique)"),
        short: "BE",
        lang: "fr",
        letters: LettersSpec {
            row0: "²³ 1& 2é 3\" 4' 5( 6§ 7è 8! 9ç 0à )° -_",
            row1: "a z e r t y u i o p ^¨ $*",
            row2: "q s d f g h j k l m ù µ£",
            row3: "<> w x c v b n ,? .; :/ =+",
        },
    },
    LayoutSpec {
        id: "ca-fr",
        name: N_("Français (Canada)"),
        short: "CA",
        lang: "fr",
        letters: LettersSpec {
            row0: "`~ 1! 2@ 3# 4$ 5% 6? 7& 8* 9( 0) -_ =+",
            row1: "q w e r t y u i o p ^¨ çÇ",
            row2: "a s d f g h j k l ;: èÈ àÀ",
            row3: "ùÙ z x c v b n m ,' .\" éÉ",
        },
    },
    LayoutSpec {
        id: "es",
        name: N_("Espa\u{f1}ol"),
        short: "ES",
        lang: "es",
        letters: LettersSpec {
            row0: "ºª 1! 2\" 3· 4$ 5% 6& 7/ 8( 9) 0= '? ¡¿",
            row1: "q w e r t y u i o p `^ +*",
            row2: "a s d f g h j k l ñ ´¨ çÇ",
            row3: "<> z x c v b n m ,; .: -_",
        },
    },
    LayoutSpec {
        id: "latam",
        name: N_("Español (Latinoamérica)"),
        short: "LA",
        lang: "es",
        letters: LettersSpec {
            row0: "|° 1! 2\" 3# 4$ 5% 6& 7/ 8( 9) 0= '? ¿¡",
            row1: "q w e r t y u i o p ´¨ +*",
            row2: "a s d f g h j k l ñ [{ ]}",
            row3: "<> z x c v b n m ,; .: -_",
        },
    },
    LayoutSpec {
        id: "it",
        name: N_("Italiano"),
        short: "IT",
        lang: "it",
        letters: LettersSpec {
            row0: US_NUMBER_ROW,
            row1: "q w e r t y u i o p è ì ù",
            row2: "a s d f g h j k l ò à",
            row3: "z x c v b n m ,; .: '\"",
        },
    },
    LayoutSpec {
        id: "pt",
        name: N_("Português (Portugal)"),
        short: "PT",
        lang: "pt",
        letters: LettersSpec {
            row0: "\\| 1! 2\" 3# 4$ 5% 6& 7/ 8( 9) 0= '? «»",
            row1: "q w e r t y u i o p +* ´`",
            row2: "a s d f g h j k l ç ºª ~^",
            row3: "<> z x c v b n m ,; .: -_",
        },
    },
    LayoutSpec {
        id: "br",
        name: N_("Português (Brasil)"),
        short: "BR",
        lang: "pt",
        letters: LettersSpec {
            row0: "'\" 1! 2@ 3# 4$ 5% 6¨ 7& 8* 9( 0) -_ =+",
            row1: "q w e r t y u i o p ´` [{",
            row2: "a s d f g h j k l ç ~^ ]}",
            // ABNT2's extra `/?` key kept; its `\|` key (left of z) does
            // not fit a letters row, and both are one tap on Symbols.
            row3: "z x c v b n m ,< .> ;: /?",
        },
    },
    LayoutSpec {
        id: "sv",
        name: N_("Svenska"),
        short: "SV",
        lang: "sv",
        letters: SWEDISH_FINNISH_LETTERS,
    },
    // The same keys as Swedish (Finland uses the Swedish layout), but its
    // own language - so its suggestions and swipe typing use a Finnish
    // word list, not Swedish.
    LayoutSpec {
        id: "fi",
        name: N_("Suomi"),
        short: "FI",
        lang: "fi",
        letters: SWEDISH_FINNISH_LETTERS,
    },
];

const SWEDISH_FINNISH_LETTERS: LettersSpec = LettersSpec {
    row0: US_NUMBER_ROW,
    row1: "q w e r t y u i o p å [{ ]}",
    row2: "a s d f g h j k l ö ä",
    row3: "<> z x c v b n m ,; .: /?",
};

/// Every built-in layout, built once.
pub fn all() -> &'static [Layout] {
    static BUILT: OnceLock<Vec<Layout>> = OnceLock::new();
    BUILT.get_or_init(|| {
        LAYOUTS
            .iter()
            .map(|spec| Layout {
                id: spec.id,
                name: spec.name,
                short: spec.short,
                lang: spec.lang,
                layers: vec![letters_layer(&spec.letters), symbols_layer(), function_layer()],
            })
            .collect()
    })
}

pub fn by_id(id: &str) -> Option<&'static Layout> {
    all().iter().find(|layout| layout.id == id)
}

pub fn default_layout() -> &'static Layout {
    &all()[0]
}

/// Best built-in layout for a POSIX locale name like `de_DE.UTF-8` or
/// `en_GB` - an exact territory match first (en_GB -> gb), then the
/// language alone (de_AT -> de). `None` for a language with no layout
/// here.
pub fn for_locale(locale: &str) -> Option<&'static Layout> {
    let locale = locale.split(['.', '@']).next().unwrap_or("");
    let mut parts = locale.split('_');
    let lang = parts.next().unwrap_or("").to_ascii_lowercase();
    let territory = parts.next().unwrap_or("").to_ascii_lowercase();

    match (lang.as_str(), territory.as_str()) {
        ("en", "gb") => by_id("gb"),
        ("de", "ch") => by_id("ch"),
        ("fr", "ch") => by_id("ch-fr"),
        ("fr", "be") => by_id("be"),
        ("fr", "ca") => by_id("ca-fr"),
        ("es", "es") | ("es", "") => by_id("es"),
        ("es", _) => by_id("latam"),
        ("pt", "br") => by_id("br"),
        ("pt", "pt") | ("pt", "") => by_id("pt"),
        _ => all().iter().find(|layout| layout.lang == lang),
    }
}

/// Every character any layer of any layout can type, in any shift state,
/// including every long-press alternate - what `crate::vkbd` needs a
/// keycode for.
pub fn all_typable_chars() -> BTreeSet<char> {
    let mut chars = BTreeSet::new();
    for layout in all() {
        for layer in &layout.layers {
            for row in &layer.rows {
                for key in &row.keys {
                    if let Action::Char { base, shifted } = key.action {
                        chars.insert(base);
                        chars.insert(shifted);
                    }
                    for &alt in &key.alternates {
                        chars.insert(alt);
                        chars.insert(single_upper(alt));
                    }
                }
            }
        }
    }
    chars.insert(' ');
    chars
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_row_is_full_width() {
        for layout in all() {
            for layer in &layout.layers {
                for (index, row) in layer.rows.iter().enumerate() {
                    assert_eq!(row.width(), ROW_UNITS as u32, "{} {:?} row {index} is {} wide", layout.id, layer.id, row.width());
                    for key in &row.keys {
                        assert!(key.width >= U, "{} {:?} row {index} has a key narrower than 1u: {key:?}", layout.id, layer.id);
                    }
                }
            }
        }
    }

    #[test]
    fn layers_have_same_row_count() {
        // Switching layers must never change the keyboard's height.
        for layout in all() {
            for layer in &layout.layers {
                assert_eq!(layer.rows.len(), 5, "{} {:?}", layout.id, layer.id);
            }
        }
    }

    #[test]
    fn layout_ids_are_unique() {
        let ids: HashSet<_> = all().iter().map(|l| l.id).collect();
        assert_eq!(ids.len(), all().len());
    }

    #[test]
    fn every_layout_types_all_ascii_letters_and_digits() {
        for layout in all() {
            let mut typed = HashSet::new();
            for layer in &layout.layers {
                for row in &layer.rows {
                    for key in &row.keys {
                        if let Action::Char { base, shifted } = key.action {
                            typed.insert(base);
                            typed.insert(shifted);
                        }
                    }
                }
            }
            for c in ('a'..='z').chain('A'..='Z').chain('0'..='9') {
                assert!(typed.contains(&c), "{} cannot type {c:?}", layout.id);
            }
        }
    }

    #[test]
    fn every_layout_types_all_printable_ascii() {
        // The Symbols layer is shared, so this holds for any layout - but
        // a future per-layout Symbols layer must keep it true: passwords
        // can contain any of these.
        for layout in all() {
            let mut typed = HashSet::new();
            for row in &layout.layer(LayerId::Symbols).rows {
                for key in &row.keys {
                    if let Action::Char { base, .. } = key.action {
                        typed.insert(base);
                    }
                }
            }
            for c in '!'..='~' {
                if c.is_ascii_alphanumeric() {
                    continue;
                }
                assert!(typed.contains(&c), "{} Symbols layer lacks {c:?}", layout.id);
            }
        }
    }

    #[test]
    fn letters_have_no_duplicate_characters() {
        for layout in all() {
            let mut seen = HashSet::new();
            for row in &layout.layer(LayerId::Letters).rows {
                for key in &row.keys {
                    if let Action::Char { base, shifted } = key.action {
                        assert!(seen.insert(base), "{} duplicates {base:?}", layout.id);
                        if shifted != base {
                            assert!(seen.insert(shifted), "{} duplicates {shifted:?}", layout.id);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_layer_has_the_essential_keys() {
        for layout in all() {
            for layer in &layout.layers {
                let actions: Vec<&Action> = layer.rows.iter().flat_map(|r| r.keys.iter().map(|k| &k.action)).collect();
                assert!(actions.contains(&&Action::Space), "{} {:?} lacks Space", layout.id, layer.id);
                assert!(actions.contains(&&Action::Special(Special::Escape)), "{} {:?} lacks Esc", layout.id, layer.id);
                assert!(actions.iter().any(|a| matches!(a, Action::Layer(_))), "{} {:?} has no way out", layout.id, layer.id);
                for arrow in [Special::Left, Special::Right, Special::Up, Special::Down] {
                    assert!(actions.contains(&&Action::Special(arrow)), "{} {:?} lacks {arrow:?}", layout.id, layer.id);
                }
            }
            let letters: Vec<&Action> =
                layout.layer(LayerId::Letters).rows.iter().flat_map(|r| r.keys.iter().map(|k| &k.action)).collect();
            for needed in [
                Action::Special(Special::Tab),
                Action::Special(Special::Enter),
                Action::Special(Special::Backspace),
                Action::Modifier(Modifier::Shift),
                Action::Modifier(Modifier::Ctrl),
                Action::Modifier(Modifier::Alt),
                Action::CapsLock,
            ] {
                assert!(letters.contains(&&needed), "{} Letters lacks {needed:?}", layout.id);
            }
        }
    }

    #[test]
    fn function_layer_has_all_f_keys() {
        let layer = default_layout().layer(LayerId::Function);
        for n in 1..=12 {
            assert!(layer.rows.iter().any(|r| r.keys.iter().any(|k| k.action == Action::Special(Special::F(n)))), "no F{n}");
        }
    }

    #[test]
    fn output_char_follows_shift_and_caps() {
        let q = Action::Char { base: 'q', shifted: 'Q' };
        assert_eq!(q.output_char(false, false), Some('q'));
        assert_eq!(q.output_char(true, false), Some('Q'));
        assert_eq!(q.output_char(false, true), Some('Q'));
        assert_eq!(q.output_char(true, true), Some('q'));

        let one = Action::Char { base: '1', shifted: '!' };
        assert_eq!(one.output_char(false, true), Some('1'), "caps lock must not shift digits");
        assert_eq!(one.output_char(true, false), Some('!'));

        // German ß? - a letter, but its Shift form is a symbol.
        let eszett = Action::Char { base: 'ß', shifted: '?' };
        assert_eq!(eszett.output_char(false, true), Some('ß'), "caps lock must not turn ß into ?");
        assert_eq!(eszett.output_char(true, false), Some('?'));
    }

    #[test]
    fn alternates_follow_case() {
        let e = tokens("e").remove(0);
        assert!(e.alternates.contains(&'é'));
        assert!(e.alternates_for_state(true, false).contains(&'É'));
        assert!(e.alternates_for_state(false, false).contains(&'é'));
        // ß has no single-character upper case - it stays ß rather than
        // vanishing.
        let s = tokens("s").remove(0);
        assert!(s.alternates_for_state(true, false).contains(&'ß'));
    }

    #[test]
    fn layout_badges_are_unique() {
        let badges: HashSet<_> = all().iter().map(|l| l.short).collect();
        assert_eq!(badges.len(), all().len());
    }

    #[test]
    fn locale_matching() {
        assert_eq!(for_locale("de_DE.UTF-8").map(|l| l.id), Some("de"));
        assert_eq!(for_locale("de_AT").map(|l| l.id), Some("de"));
        assert_eq!(for_locale("de_CH.UTF-8").map(|l| l.id), Some("ch"));
        assert_eq!(for_locale("en_GB.UTF-8").map(|l| l.id), Some("gb"));
        assert_eq!(for_locale("en_US.UTF-8").map(|l| l.id), Some("us"));
        assert_eq!(for_locale("es_ES.UTF-8").map(|l| l.id), Some("es"));
        assert_eq!(for_locale("es_MX.UTF-8").map(|l| l.id), Some("latam"));
        assert_eq!(for_locale("es_AR").map(|l| l.id), Some("latam"));
        assert_eq!(for_locale("es_CO").map(|l| l.id), Some("latam"));
        assert_eq!(for_locale("es_CL").map(|l| l.id), Some("latam"));
        assert_eq!(for_locale("es_419").map(|l| l.id), Some("latam"));
        assert_eq!(for_locale("fr_FR.UTF-8").map(|l| l.id), Some("fr"));
        assert_eq!(for_locale("fr_CH.UTF-8").map(|l| l.id), Some("ch-fr"));
        assert_eq!(for_locale("fr_BE.UTF-8").map(|l| l.id), Some("be"));
        assert_eq!(for_locale("fr_CA.UTF-8").map(|l| l.id), Some("ca-fr"));
        assert_eq!(for_locale("fi_FI.UTF-8").map(|l| l.id), Some("fi"), "Finnish must not get Swedish predictions");
        assert_eq!(for_locale("sv_SE.UTF-8").map(|l| l.id), Some("sv"));
        assert_eq!(for_locale("pt_BR.UTF-8").map(|l| l.id), Some("br"));
        assert_eq!(for_locale("pt_PT.UTF-8").map(|l| l.id), Some("pt"));
        assert_eq!(for_locale("pt.UTF-8").map(|l| l.id), Some("pt"));
        assert_eq!(for_locale("ja_JP.UTF-8"), None);
        assert_eq!(for_locale("C"), None);
    }
}
