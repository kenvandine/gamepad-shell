// Gamepad Shell - swipe (gesture) typing decoder
//
// Turns a finger path across the letter keys into ranked word guesses,
// after the SHARK2 approach (Kristensson & Zhai, 2004): every candidate
// word has an "ideal" path - straight lines through its letters' key
// centers - and the gesture is compared against each ideal path twice,
// once in place (did the finger actually pass over these keys?) and once
// with position and scale normalised away (is it the right *shape*,
// allowing for a sloppy thumb that drew the right figure a bit off to
// one side?). Both distances, plus the word's frequency, give a score.
//
// Scoring all 15k words per gesture would still be fast, but the first
// and last letters are almost always near where the finger went down and
// came up, so candidates are narrowed to words starting near the start
// point and ending near the end point first (`Dictionary::with_ends()`),
// which leaves tens to a few hundred to score.
//
// Coordinates are in key widths (1.0 = one key's width), so none of this
// cares about pixels, display scale or panel size - see
// `Keyboard`'s gesture handler for the conversion.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;

use super::predict::{fold_str, Dictionary};

/// Points each path is resampled to before comparing.
const SAMPLES: usize = 32;

/// How far (key widths) a start/end point may be from a key's center for
/// that key to count as a candidate first/last letter.
const END_RADIUS: f64 = 1.1;

/// Scoring weights. Defaults tuned on the 400 most common English words,
/// swiped cleanly and sloppily over the real key geometry (keys wider
/// than tall - rows ~0.62 key widths apart); see `tests::accuracy`.
#[derive(Debug, Clone, Copy)]
pub struct Params {
    /// Gaussian width of the mean in-place distance (key widths).
    pub sigma_location: f64,
    /// Gaussian width of the mean shape distance (normalised).
    pub sigma_shape: f64,
    /// Where the finger went down and lifted off are the most deliberate
    /// parts of a swipe - "hello" and "help" differ only in whether the
    /// path ends on o or p, which the whole-path averages barely register.
    pub sigma_endpoint: f64,
    /// Weight of ln(word frequency).
    pub freq_weight: f64,
}

impl Default for Params {
    fn default() -> Params {
        Params { sigma_location: 0.45, sigma_shape: 0.12, sigma_endpoint: 0.4, freq_weight: 0.2 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyCenter {
    /// Lower-case letter, as printed on the key (`ü`, not `u`).
    pub ch: char,
    pub x: f64,
    pub y: f64,
}

type Point = (f64, f64);

fn dist(a: Point, b: Point) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

fn path_length(points: &[Point]) -> f64 {
    points.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// `SAMPLES` points evenly spaced along the path. A zero-length path (a
/// single point, or a word like "ll" on one key) resamples to that point
/// repeated.
fn resample(points: &[Point]) -> Vec<Point> {
    let total = path_length(points);
    if points.len() < 2 || total <= f64::EPSILON {
        return vec![points[0]; SAMPLES];
    }
    let step = total / (SAMPLES - 1) as f64;
    let mut out = Vec::with_capacity(SAMPLES);
    out.push(points[0]);
    let mut carried = 0.0;
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let seg = dist(a, b);
        if seg <= f64::EPSILON {
            continue;
        }
        let mut t = step - carried;
        while t <= seg + 1e-9 && out.len() < SAMPLES {
            let f = t / seg;
            out.push((a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f));
            t += step;
        }
        carried = seg - (t - step);
    }
    while out.len() < SAMPLES {
        out.push(*points.last().unwrap());
    }
    out
}

/// Translated to its centroid and scaled so its bounding box's longer
/// side is 1 - what "same shape" compares.
fn normalise(points: &[Point]) -> Vec<Point> {
    let n = points.len() as f64;
    let cx = points.iter().map(|p| p.0).sum::<f64>() / n;
    let cy = points.iter().map(|p| p.1).sum::<f64>() / n;
    let (min_x, max_x) = points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.0), hi.max(p.0)));
    let (min_y, max_y) = points.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.1), hi.max(p.1)));
    let scale = (max_x - min_x).max(max_y - min_y).max(1e-6);
    points.iter().map(|p| ((p.0 - cx) / scale, (p.1 - cy) / scale)).collect()
}

fn mean_distance(a: &[Point], b: &[Point]) -> f64 {
    a.iter().zip(b).map(|(p, q)| dist(*p, *q)).sum::<f64>() / a.len() as f64
}

/// Whether a path is long and wandering enough to be a swipe rather than
/// a tap that slid a little - the keyboard's gesture handler only starts
/// treating a touch as a swipe once this holds.
pub fn looks_like_swipe(points: &[Point]) -> bool {
    points.len() >= 2 && path_length(points) >= 1.2
}

pub struct Decoder {
    centers: HashMap<char, Point>,
    params: Params,
}

impl Decoder {
    pub fn new(keys: &[KeyCenter]) -> Decoder {
        Decoder::with_params(keys, Params::default())
    }

    pub fn with_params(keys: &[KeyCenter], params: Params) -> Decoder {
        Decoder { centers: keys.iter().map(|k| (k.ch, (k.x, k.y))).collect(), params }
    }

    fn keys_near(&self, point: Point) -> Vec<char> {
        let mut near: Vec<(char, f64)> =
            self.centers.iter().map(|(&c, &p)| (c, dist(p, point))).filter(|(_, d)| *d <= END_RADIUS).collect();
        near.sort_by(|a, b| a.1.total_cmp(&b.1));
        near.truncate(4);
        near.into_iter().map(|(c, _)| c).collect()
    }

    /// The ideal path for a word, or None if some letter is not on these
    /// keys (a word with a letter from another script, say). A letter's
    /// own key wins (ö on a German layout); failing that, its accent-free
    /// fold (é through the e key on a US layout, where é is a long-press
    /// alternate), and ß/œ/æ through the keys they fold to (s-s, o-e,
    /// a-e) on layouts without them.
    fn ideal(&self, word: &str) -> Option<Vec<Point>> {
        let mut points: Vec<Point> = Vec::new();
        let mut push = |p: Point| {
            if points.last() != Some(&p) {
                points.push(p);
            }
        };
        for c in word.chars().flat_map(char::to_lowercase) {
            if let Some(&p) = self.centers.get(&c) {
                push(p);
                continue;
            }
            for folded in fold_str(c.encode_utf8(&mut [0; 4])).chars() {
                push(*self.centers.get(&folded)?);
            }
        }
        Some(points)
    }

    /// Up to `limit` words, best first, as they appear in the dictionary
    /// (the caller applies Shift/Caps).
    pub fn decode(&self, path: &[Point], dict: &Dictionary, limit: usize) -> Vec<String> {
        if path.len() < 2 || dict.is_empty() {
            return Vec::new();
        }
        let gesture = resample(path);
        let gesture_shape = normalise(&gesture);
        let gesture_len = path_length(path);

        // The dictionary indexes words by folded first/last letter.
        let folded = |keys: Vec<char>| {
            // fold_str, not fold: a ß key starts/ends words keyed "ss".
            let mut out: Vec<char> =
                keys.into_iter().map(|c| fold_str(c.encode_utf8(&mut [0; 4])).chars().next().unwrap_or(c)).collect();
            out.dedup();
            out.sort_unstable();
            out.dedup();
            out
        };
        let starts = folded(self.keys_near(path[0]));
        let ends = folded(self.keys_near(*path.last().unwrap()));

        let mut scored: Vec<(f64, u32)> = Vec::new();
        for &first in &starts {
            for &last in &ends {
                for &index in dict.with_ends(first, last) {
                    let word = dict.word(index);
                    if word.key.chars().count() < 2 {
                        continue;
                    }
                    let Some(ideal) = self.ideal(&word.text) else { continue };
                    // A word whose ideal path is wildly longer or shorter
                    // than the finger's is not worth resampling for.
                    let ideal_len = path_length(&ideal);
                    if ideal_len > gesture_len * 2.5 + 1.0 || gesture_len > ideal_len * 2.5 + 2.0 {
                        continue;
                    }
                    let endpoints = dist(ideal[0], path[0]) + dist(*ideal.last().unwrap(), *path.last().unwrap());
                    let ideal = resample(&ideal);
                    let location = mean_distance(&gesture, &ideal);
                    let shape = mean_distance(&gesture_shape, &normalise(&ideal));
                    let p = &self.params;
                    let score = -0.5 * (location / p.sigma_location).powi(2)
                        - 0.5 * (shape / p.sigma_shape).powi(2)
                        - 0.5 * (endpoints / p.sigma_endpoint).powi(2)
                        + p.freq_weight * word.log_freq as f64;
                    scored.push((score, index));
                }
            }
        }
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));

        let mut out: Vec<String> = Vec::new();
        for (_, index) in scored {
            let text = &dict.word(index).text;
            if !out.contains(text) {
                out.push(text.clone());
            }
            if out.len() == limit {
                break;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osk::layout::{self, Action, LayerId};
    use crate::osk::predict;

    const ROW_PITCH: f64 = 0.62;

    /// Key centers straight from the layout geometry, rows 0.62 key widths
    /// apart - the real keys' pitch (84px wide, 52px row pitch at 1280px).
    fn us_centers() -> Vec<KeyCenter> {
        let layer = layout::default_layout().layer(LayerId::Letters);
        let mut out = Vec::new();
        for (row_index, row) in layer.rows.iter().enumerate() {
            let mut start = 0u32;
            for key in &row.keys {
                if let Action::Char { base, .. } = key.action {
                    if base.is_alphabetic() {
                        let x = (start as f64 + key.width as f64 / 2.0) / layout::U as f64;
                        out.push(KeyCenter { ch: base, x, y: row_index as f64 * ROW_PITCH });
                    }
                }
                start += key.width as u32;
            }
        }
        out
    }

    /// A finger path for `word`: its ideal path, densely interpolated, with
    /// a deterministic wobble of up to `noise` key widths - no RNG, so
    /// failures are reproducible.
    fn gesture(decoder: &Decoder, word: &str, noise: f64) -> Vec<Point> {
        let ideal = decoder.ideal(word).unwrap();
        let mut out = Vec::new();
        for w in ideal.windows(2) {
            for step in 0..8 {
                let f = step as f64 / 8.0;
                out.push((w[0].0 + (w[1].0 - w[0].0) * f, w[0].1 + (w[1].1 - w[0].1) * f));
            }
        }
        out.push(*ideal.last().unwrap());
        out.iter()
            .enumerate()
            .map(|(i, p)| {
                let phase = i as f64 * 0.9;
                (p.0 + noise * phase.sin(), p.1 + noise * 0.7 * (phase * 1.3).cos())
            })
            .collect()
    }

    const WORDS: &[&str] = &[
        "hello", "world", "the", "game", "keyboard", "quick", "brown", "steam", "friend", "thanks", "play", "what", "you",
        "going", "because", "people", "question", "about", "good", "right",
    ];

    #[test]
    fn decodes_common_words() {
        let dict = predict::dictionary("en").unwrap();
        let decoder = Decoder::new(&us_centers());
        for word in WORDS {
            let result = decoder.decode(&gesture(&decoder, word, 0.0), &dict, 3);
            assert_eq!(result.first().map(String::as_str), Some(*word), "clean swipe for {word:?} gave {result:?}");
        }
    }

    #[test]
    fn decodes_sloppy_swipes() {
        let dict = predict::dictionary("en").unwrap();
        let decoder = Decoder::new(&us_centers());
        let mut top1 = 0;
        for word in WORDS {
            let result = decoder.decode(&gesture(&decoder, word, 0.3), &dict, 3);
            assert!(result.iter().any(|w| w == word), "sloppy swipe for {word:?} gave {result:?}");
            if result.first().map(String::as_str) == Some(*word) {
                top1 += 1;
            }
        }
        assert!(top1 * 10 >= WORDS.len() * 8, "only {top1}/{} sloppy swipes decoded top-1", WORDS.len());
    }

    #[test]
    fn offset_swipe_still_decodes_by_shape() {
        // The whole figure drawn half a key to the right and a bit low -
        // the shape term is what rescues this.
        let dict = predict::dictionary("en").unwrap();
        let decoder = Decoder::new(&us_centers());
        for word in ["hello", "keyboard", "people"] {
            let path: Vec<Point> = gesture(&decoder, word, 0.0).into_iter().map(|(x, y)| (x + 0.45, y + 0.2)).collect();
            let result = decoder.decode(&path, &dict, 3);
            assert!(result.iter().any(|w| w == word), "offset swipe for {word:?} gave {result:?}");
        }
    }

    /// The most common `n` plain lower-case English words of 2+ letters.
    fn common_words(n: usize) -> Vec<String> {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../data/osk/dict/en.txt")).unwrap();
        text.lines()
            .map(|l| l.split(' ').next().unwrap().to_string())
            .filter(|w| w.len() >= 2 && w.chars().all(|c| c.is_ascii_lowercase()))
            .take(n)
            .collect()
    }

    /// (top-1, top-3) hits over `words`, each swiped with `noise`.
    fn score(params: Params, words: &[String], noise: f64) -> (usize, usize) {
        let dict = predict::dictionary("en").unwrap();
        let decoder = Decoder::with_params(&us_centers(), params);
        let (mut top1, mut top3) = (0, 0);
        for word in words {
            let result = decoder.decode(&gesture(&decoder, word, noise), &dict, 3);
            top1 += usize::from(result.first() == Some(word));
            top3 += usize::from(result.contains(word));
        }
        (top1, top3)
    }

    #[test]
    fn accuracy() {
        // A floor, not a target: common words must decode reliably with
        // the shipped weights, clean and sloppy. The misses left are
        // genuinely ambiguous paths (to/too, of/off, or/our) - which is
        // what the alternatives strip is for.
        let words = common_words(200);
        for noise in [0.0, 0.3] {
            let (top1, top3) = score(Params::default(), &words, noise);
            assert!(top1 * 100 >= words.len() * 88, "noise {noise}: top-1 {top1}/{}", words.len());
            assert!(top3 * 100 >= words.len() * 97, "noise {noise}: top-3 {top3}/{}", words.len());
        }
    }

    /// Weight sweep for re-tuning: `cargo test --release -- --ignored
    /// tune_weights --nocapture`.
    #[test]
    #[ignore]
    fn tune_weights() {
        let words = common_words(400);
        for sigma_endpoint in [0.3, 0.4, 0.5] {
            for freq_weight in [0.2, 0.3, 0.35, 0.45] {
                for sigma_location in [0.35, 0.45, 0.6] {
                    let params = Params { sigma_endpoint, freq_weight, sigma_location, ..Params::default() };
                    let clean = score(params, &words, 0.0);
                    let sloppy = score(params, &words, 0.3);
                    eprintln!("TUNE {params:?} clean {clean:?} sloppy {sloppy:?} sum1 {}", clean.0 + sloppy.0);
                }
            }
        }
    }

    #[test]
    fn taps_are_not_swipes() {
        assert!(!looks_like_swipe(&[(1.0, 1.0)]));
        assert!(!looks_like_swipe(&[(1.0, 1.0), (1.3, 1.1)]));
        assert!(looks_like_swipe(&[(1.0, 1.0), (3.0, 1.0)]));
    }

    #[test]
    fn resample_is_even() {
        let points = resample(&[(0.0, 0.0), (10.0, 0.0)]);
        assert_eq!(points.len(), SAMPLES);
        let step = 10.0 / (SAMPLES - 1) as f64;
        for (i, p) in points.iter().enumerate() {
            assert!((p.0 - step * i as f64).abs() < 1e-6, "{i}: {p:?}");
        }
    }

    #[test]
    fn german_umlauts_decode_on_german_layout() {
        let dict = predict::dictionary("de").unwrap();
        let layer = layout::by_id("de").unwrap().layer(LayerId::Letters);
        let mut centers = Vec::new();
        for (row_index, row) in layer.rows.iter().enumerate() {
            let mut start = 0u32;
            for key in &row.keys {
                if let Action::Char { base, .. } = key.action {
                    if base.is_alphabetic() {
                        let x = (start as f64 + key.width as f64 / 2.0) / layout::U as f64;
                        centers.push(KeyCenter { ch: base, x, y: row_index as f64 * ROW_PITCH });
                    }
                }
                start += key.width as u32;
            }
        }
        // ö/ü have their own keys here: a swipe through ö must decode to
        // the umlauted word, spelled correctly, and must not have moved
        // the plain o key's position in the process.
        let decoder = Decoder::new(&centers);
        for word in ["danke", "schön", "für", "morgen"] {
            let result = decoder.decode(&gesture(&decoder, word, 0.0), &dict, 3);
            assert_eq!(result.first().map(String::as_str), Some(word), "{result:?}");
        }
    }

    fn layout_centers(id: &str) -> Vec<KeyCenter> {
        let layer = layout::by_id(id).unwrap().layer(LayerId::Letters);
        let mut centers = Vec::new();
        for (row_index, row) in layer.rows.iter().enumerate() {
            let mut start = 0u32;
            for key in &row.keys {
                if let Action::Char { base, .. } = key.action {
                    if base.is_alphabetic() {
                        let x = (start as f64 + key.width as f64 / 2.0) / layout::U as f64;
                        centers.push(KeyCenter { ch: base, x, y: row_index as f64 * ROW_PITCH });
                    }
                }
                start += key.width as u32;
            }
        }
        centers
    }

    #[test]
    fn eszett_decodes_through_s_s_on_swiss_layout() {
        // The Swiss German layout has no ß key: "straße" is swiped as
        // s-t-r-a-s-s-e and must still be suggested, spelled with ß.
        let dict = predict::dictionary("de").unwrap();
        let decoder = Decoder::new(&layout_centers("ch"));
        assert!(!decoder.centers.contains_key(&'ß'));
        for word in ["straße", "groß"] {
            let result = decoder.decode(&gesture(&decoder, word, 0.0), &dict, 3);
            assert!(result.iter().any(|w| w == word), "swipe for {word:?} gave {result:?}");
        }
    }
}
