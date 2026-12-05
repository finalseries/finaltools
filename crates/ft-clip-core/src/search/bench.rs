//! The search benchmark of spike S4 (design.md section 6): a fixed, seeded history at the spec's benchmark size
//! (3.1: 1,600 texts, 300 file items of 1 to 5 paths, 100 images), the texts at the long end, 2,000 characters
//! each: two fifths Latin prose, two fifths Han prose, one fifth mixed. Used by the cost test and the release
//! bench; nothing here is used by the program.

use super::Item;
use crate::model::{ItemId, Kind};

const LATIN: &[&str] = &[
    "alpha", "bolt", "cedar", "delta", "echo", "flux", "grove", "harbor", "iris", "juniper", "kite", "lumen", "maple", "nova",
    "orbit", "pixel", "quartz", "raven", "summit", "tidal", "umber", "vector", "willow", "xenon", "yarrow", "zephyr", "studio",
    "player", "editor", "manager", "viewer", "tools", "center", "client", "server", "helper", "notes", "paint", "sync", "cloud",
    "code", "mail", "music", "photo", "release", "report", "the", "of", "and", "to", "in", "for", "with", "on", "at", "by",
];

const HAN: &str = "微信网易云音乐记事本计算器腾讯会议银行客户端编辑器文件夹图片视频下载管理浏览器播放设置系统工具助手中心安全输入法\
    翻译地图天气日历相机邮件阅读办公表格文档演示笔记录屏截图压缩解压游戏商店直播新闻购物支付钱包健康运动学习词典字典画图设计开发终端数据\
    备份同步云盘传输远程桌面会话聊天电话短信";

/// Deterministic xorshift generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn latin(rng: &mut Rng, out: &mut String) {
    let w = LATIN[rng.below(LATIN.len())];
    if rng.below(8) == 0 {
        let mut c = w.chars();
        if let Some(f) = c.next() {
            out.push(f.to_ascii_uppercase());
            out.extend(c);
        }
    } else {
        out.push_str(w);
    }
    out.push(if rng.below(12) == 0 { ',' } else { ' ' });
}

fn han(rng: &mut Rng, han: &[char], out: &mut String) {
    for _ in 0..2 + rng.below(6) {
        out.push(han[rng.below(han.len())]);
    }
    out.push(if rng.below(3) == 0 { '。' } else { '，' });
}

/// A text of exactly `chars` characters: `style` 0 Latin prose, 1 Han prose, 2 mixed.
pub fn text(seed: u64, style: usize, chars: usize) -> String {
    let hans: Vec<char> = HAN.chars().filter(|c| !c.is_whitespace()).collect();
    let mut rng = Rng(seed | 1);
    let mut s = String::new();
    let mut count = 0;
    while count < chars {
        let before = s.len();
        match style {
            0 => latin(&mut rng, &mut s),
            1 => han(&mut rng, &hans, &mut s),
            _ => {
                if rng.below(2) == 0 {
                    latin(&mut rng, &mut s)
                } else {
                    han(&mut rng, &hans, &mut s)
                }
            }
        }
        count += s[before..].chars().count();
    }
    s.chars().take(chars).collect()
}

/// The benchmark history in zone order: texts of `text_chars` characters, then file items, then images.
pub fn history(text_chars: usize) -> Vec<Item> {
    let mut items = Vec::with_capacity(2_000);
    let mut rng = Rng(0x5EED_0002_C11B_0A2D);
    for i in 0..1_600u64 {
        let style = match i % 5 {
            0 | 1 => 0,
            2 | 3 => 1,
            _ => 2,
        };
        let t = text(rng.next(), style, text_chars);
        items.push(Item { id: ItemId(i + 1), kind: Kind::Text, names: vec![t] });
    }
    let hans: Vec<char> = HAN.chars().filter(|c| !c.is_whitespace()).collect();
    for i in 0..300u64 {
        let n = 1 + rng.below(5);
        let names = (0..n)
            .map(|k| {
                if rng.below(2) == 0 {
                    format!("{} {} {}.txt", LATIN[rng.below(LATIN.len())], LATIN[rng.below(LATIN.len())], 2000 + i + k as u64)
                } else {
                    let mut s: String = (0..2 + rng.below(4)).map(|_| hans[rng.below(hans.len())]).collect();
                    s.push_str(".xlsx");
                    s
                }
            })
            .collect();
        items.push(Item { id: ItemId(1_601 + i), kind: Kind::Files, names });
    }
    for i in 0..100u64 {
        items.push(Item { id: ItemId(1_901 + i), kind: Kind::Image, names: Vec::new() });
    }
    items
}

/// Nine queries; the bench and the cost test search every prefix of each, 86 keys. The long one is the query
/// whose prefixes S4 found slow before the head sized to the query.
pub const QUERIES: [&str; 9] =
    ["alpha bolt cedar delta echo flux grove harbor", "weixin", "wx", "微信支付", "release", "zzqqxx", "needle", "2026", "yinyue"];

/// Every prefix of every query of [`QUERIES`], in order.
pub fn keys() -> Vec<String> {
    let mut out = Vec::new();
    for q in QUERIES {
        let chars: Vec<char> = q.chars().collect();
        for n in 1..=chars.len() {
            out.push(chars[..n].iter().collect());
        }
    }
    out
}
