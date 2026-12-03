//! Mandarin readings of Han characters, without tones.

use pinyin::{Pinyin, ToPinyinMulti};

/// The readings of `ch` with tones removed, duplicates dropped, in the order the data lists them.
/// Empty when `ch` has no reading.
pub fn readings(ch: char) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    if let Some(multi) = ch.to_pinyin_multi() {
        for p in multi.into_iter().map(Pinyin::plain) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}
