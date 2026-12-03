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

/// Where the common reading of one Han character in one name comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Basis {
    /// The character has one reading.
    Single,
    /// A word in [`WORDS`] names the reading the character has in that word.
    Word,
    /// Several readings and no word entry: which one is common is not known.
    CharOnly,
}

/// Words whose common readings the spec fixes: 银行 (M-24, R-09) and 音乐 (M-07, M-08). Nothing else.
pub const WORDS: &[(&str, &[&str])] = &[("银行", &["yin", "hang"]), ("音乐", &["yin", "yue"])];

/// The readings of one Han character as it stands in a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HanReadings {
    pub syllables: Box<[&'static str]>,
    /// Index into `syllables` of the common reading; `None` when the basis is `CharOnly`.
    pub common: Option<usize>,
    pub basis: Basis,
}

/// Readings for each character of `chars`; `None` for a character that has no reading.
pub fn analyse(chars: &[char]) -> Vec<Option<HanReadings>> {
    let mut out: Vec<Option<HanReadings>> = chars
        .iter()
        .map(|&c| {
            let r = readings(c);
            match r.len() {
                0 => None,
                1 => Some(HanReadings { syllables: r.into(), common: Some(0), basis: Basis::Single }),
                _ => Some(HanReadings { syllables: r.into(), common: None, basis: Basis::CharOnly }),
            }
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
                            if h.basis != Basis::Single {
                                h.common = Some(pos);
                                h.basis = Basis::Word;
                            }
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
