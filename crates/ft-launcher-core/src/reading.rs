//! Mandarin readings of Han characters, without tones, and where each common reading comes from.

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

/// Words whose common readings the spec fixes: 银行 (M-24, R-09) and 音乐 (M-07, M-08). Nothing else.
pub const WORDS: &[(&str, &[&str])] = &[("银行", &["yin", "hang"]), ("音乐", &["yin", "yue"])];

/// The readings of one Han character as it stands in a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HanReadings {
    pub syllables: Box<[&'static str]>,
    /// Index into `syllables` of the common reading (REQ-47): the reading a word of [`WORDS`] gives the
    /// character, and otherwise the first reading the data lists.
    pub common: usize,
}

/// Readings for each character of `chars`; `None` for a character that has no reading.
pub fn analyse(chars: &[char]) -> Vec<Option<HanReadings>> {
    let mut out: Vec<Option<HanReadings>> = chars
        .iter()
        .map(|&c| {
            let r = readings(c);
            (!r.is_empty()).then(|| HanReadings { syllables: r.into(), common: 0 })
        })
        .collect();
    let mut i = 0;
    while i < chars.len() {
        let hit = WORDS.iter().find(|(w, _)| {
            let wc: Vec<char> = w.chars().collect();
            chars[i..].starts_with(&wc)
        });
        match hit {
            Some((w, syl)) => {
                let n = w.chars().count();
                for (k, s) in syl.iter().enumerate() {
                    if let Some(h) = out[i + k].as_mut() {
                        if let Some(pos) = h.syllables.iter().position(|x| x == s) {
                            h.common = pos;
                        }
                    }
                }
                i += n;
            }
            None => i += 1,
        }
    }
    out
}
