//! The benchmark catalog: a fixed, seeded set of names at the size the spec measures at (2,000).

const LATIN: &[&str] = &[
    "Alpha", "Bolt", "Cedar", "Delta", "Echo", "Flux", "Grove", "Harbor", "Iris", "Juniper", "Kite", "Lumen",
    "Maple", "Nova", "Orbit", "Pixel", "Quartz", "Raven", "Summit", "Tidal", "Umber", "Vector", "Willow",
    "Xenon", "Yarrow", "Zephyr", "Studio", "Player", "Editor", "Manager", "Viewer", "Tools", "Center",
    "Client", "Server", "Helper", "Notes", "Paint", "Sync", "Cloud", "Code", "Mail", "Music", "Photo",
];

const HAN: &str = "微信网易云音乐记事本计算器腾讯会议银行客户端编辑器文件夹图片视频下载管理浏览器播放设置\
    系统工具助手中心安全输入法翻译地图天气日历相机邮件阅读办公表格文档演示笔记录屏截图压缩解压游戏商店\
    直播新闻购物支付钱包健康运动学习词典字典画图设计开发终端数据备份同步云盘传输远程桌面会话聊天电话短信";

/// Deterministic xorshift generator, so every run builds the same catalog.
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

/// `count` names: about two fifths Latin words, two fifths Han, one fifth mixed.
pub fn bench_names(count: usize) -> Vec<String> {
    let han: Vec<char> = HAN.chars().filter(|c| !c.is_whitespace()).collect();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut names = Vec::with_capacity(count);
    for i in 0..count {
        let mut name = String::new();
        match i % 5 {
            0 | 1 => {
                for w in 0..1 + rng.below(3) {
                    if w > 0 {
                        name.push(' ');
                    }
                    name.push_str(LATIN[rng.below(LATIN.len())]);
                }
            }
            2 | 3 => {
                for _ in 0..2 + rng.below(5) {
                    name.push(han[rng.below(han.len())]);
                }
            }
            _ => {
                name.push_str(LATIN[rng.below(LATIN.len())]);
                for _ in 0..2 + rng.below(3) {
                    name.push(han[rng.below(han.len())]);
                }
            }
        }
        name.push_str(&format!(" {i}"));
        names.push(name);
    }
    names
}
