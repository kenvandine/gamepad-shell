# On-screen keyboard word lists

One file per language (`<lang>.txt`, ISO 639-1 code), one word per line
as `word count`, most frequent first. Loaded lazily by
`shell/src/osk/predict.rs` for word suggestions and swipe typing, and
matched to a keyboard layout through that layout's `lang` field (see
`shell/src/osk/layout.rs`). A layout whose language has no file here
simply shows no suggestions.

The Portuguese `pt.txt` list is Brazilian-dominant (for example, `você` is
very frequent) and intentionally serves both the `pt` (Portugal) and `br`
(Brazil) keyboard layouts until a separate European Portuguese list is
available.

Each file is the top 15,000 purely alphabetic entries of the matching
2018 list from Hermit Dave's FrequencyWords project, built from the
OpenSubtitles2018 corpus:

    https://github.com/hermitdave/FrequencyWords

Those lists are licensed CC-BY-SA-4.0 (content) - see
https://creativecommons.org/licenses/by-sa/4.0/. CC-BY-SA-4.0 is
one-way compatible with GPL-3.0, and these derived files are
distributed under the same CC-BY-SA-4.0 terms.

Regenerating (or adding a language): take `content/2018/<lang>/<lang>_50k.txt`,
keep lines whose word is purely alphabetic (`str.isalpha()`), drop
single-letter words other than real ones (a, i, y, o, e, à, å, ä, ö),
de-duplicate, and truncate to 15,000 lines. English's `i` is stored as
`I`.
