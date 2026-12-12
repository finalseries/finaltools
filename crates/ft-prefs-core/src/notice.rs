//! The store's notices, in the project's interface language, and the hold that keeps notices placed close together
//! from replacing one another.
//!
//! A notice window shows one text at a time, and each notice placed replaces the one showing. While a hold is on
//! (at start, and while the window thread drains its mailboxes), the notices of this module are kept back instead;
//! when it ends, the notice placed during it and the held ones are joined into one line and placed once. A hold
//! that held nothing places nothing, so every other notice behaves exactly as before.
//!
//! Every text here is built from fixed words, generated file names and hotkey text: none holds a line break.

use crate::groups::{Group, Holder};

/// What the startup notice says about one holder, fixed at the start cutoff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    /// It runs its defaults (for `userdata.json`: it is empty); its content is in the file of this name.
    Defaults(String),
    /// Its file was set aside at load under this name, and a replacement saved since runs.
    Recovered(String),
}

/// The holder's name in notices.
pub fn label(h: Holder) -> &'static str {
    match h {
        Holder::Group(Group::Launcher) => "输入窗",
        Holder::Group(Group::Clipboard) => "剪贴板历史",
        Holder::Group(Group::Actions) => "动作",
        Holder::Group(Group::Preferences) => "个性化",
        Holder::UserData => "自添条目、别名、固定与使用历史",
    }
}

fn quoted<'a>(found: impl Iterator<Item = &'a Holder>) -> String {
    found.fold(String::new(), |mut out, h| {
        out.push('「');
        out.push_str(label(*h));
        out.push('」');
        out
    })
}

/// The startup notice (REQ-408): the groups that run their defaults and `userdata.json` if it is empty, with the
/// names their contents are kept under, then the groups whose file was replaced in time. `None` when nothing is
/// reported. `found` is in `Group::ALL` order, then `userdata.json`.
pub fn report_notice(found: &[(Holder, Report)]) -> Option<String> {
    let defaults: Vec<(&Holder, &str)> = found
        .iter()
        .filter_map(|(h, r)| match r {
            Report::Defaults(name) => Some((h, name.as_str())),
            Report::Recovered(_) => None,
        })
        .collect();
    let recovered: Vec<(&Holder, &str)> = found
        .iter()
        .filter_map(|(h, r)| match r {
            Report::Recovered(name) => Some((h, name.as_str())),
            Report::Defaults(_) => None,
        })
        .collect();
    let mut parts = Vec::new();
    if !defaults.is_empty() {
        let groups: Vec<&Holder> = defaults.iter().map(|(h, _)| *h).filter(|h| **h != Holder::UserData).collect();
        let user = defaults.iter().any(|(h, _)| **h == Holder::UserData);
        let mut clauses = Vec::new();
        if !groups.is_empty() {
            clauses.push(format!("{}设置无法读取，已改用默认值，其他设置不受影响", quoted(groups.into_iter())));
        }
        if user {
            clauses.push(format!("{}无法读取，现在是空的", quoted([Holder::UserData].iter())));
        }
        let names: Vec<&str> = defaults.iter().map(|(_, n)| *n).collect();
        parts.push(format!("FinalTools：{}。原来的内容仍在数据文件夹中：{}。", clauses.join("；"), names.join("、")));
    }
    if !recovered.is_empty() {
        let names: Vec<&str> = recovered.iter().map(|(_, n)| *n).collect();
        parts.push(format!(
            "FinalTools：{}设置文件启动时无法读取，原来的内容已改名保留为 {}；随后保存的新设置文件已读取并生效。",
            quoted(recovered.iter().map(|(h, _)| *h)),
            names.join("、")
        ));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// The notice for a file the store renamed and kept while running, before writing the current settings (or data)
/// over it. `unread`: it was set aside without being read, because it could not be read since start. `saved`: the
/// write right after the rename succeeded; only then does the notice say so.
pub fn kept_notice(h: Holder, kept: &str, unread: bool, saved: bool) -> String {
    let l = label(h);
    match h {
        Holder::UserData => {
            let tail = if saved { "，并保存了当前数据。" } else { "。当前数据暂时没能保存，程序会再试。" };
            format!("FinalTools：「{l}」的文件启动时无法使用，已改名保留为 {kept}{tail}")
        }
        Holder::Group(_) => {
            let why = if unread { "启动时无法读取" } else { "的内容无法使用" };
            let tail = if saved { "，并保存了当前设置。" } else { "。当前设置暂时没能保存，程序会再试。" };
            format!("FinalTools：「{l}」设置文件{why}，已改名保留为 {kept}{tail}")
        }
    }
}

/// What to place when a hold ends: the notices placed during the hold that are still to be read, in order, then the
/// held notices in order, then the startup report, each identical text once, joined with one space on one line.
/// `None` when that is nothing, or only `showing`, the notice already on screen: nothing new is placed.
pub fn join_notices(showing: &str, placed: &[String], held: &[String], report: Option<&str>) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for text in placed.iter().map(String::as_str).chain(held.iter().map(String::as_str)).chain(report) {
        if !text.is_empty() && !parts.contains(&text) {
            parts.push(text);
        }
    }
    match parts.as_slice() {
        [] => None,
        [only] if *only == showing => None,
        _ => Some(parts.join(" ")),
    }
}

/// A hold of notices: what was placed during it, and what was held.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Held {
    placed: Vec<String>,
    texts: Vec<String>,
}

impl Held {
    pub fn new() -> Held {
        Held::default()
    }

    /// A notice placed during the hold; `showing` is the notice that was on screen just before it, empty once it was
    /// hidden. The last notice placed during the hold, hidden since, stays hidden: it was on screen and is gone.
    pub fn place(&mut self, text: &str, showing: &str) {
        if showing.is_empty() {
            self.placed.pop();
        }
        self.placed.push(text.to_string());
    }

    /// A notice held rather than placed.
    pub fn push(&mut self, text: String) {
        self.texts.push(text);
    }

    /// What to place when the hold ends, `showing` being the notice on screen (empty once hidden): every notice
    /// placed during the hold and not hidden since, in order, so a notice from before the hold is not repeated and
    /// none placed during it is lost; then the held texts; then `report`. `None`: place nothing.
    pub fn release(mut self, showing: &str, report: Option<&str>) -> Option<String> {
        if showing.is_empty() {
            self.placed.pop();
        }
        join_notices(showing, &self.placed, &self.texts, report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: Holder = Holder::Group(Group::Launcher);
    const C: Holder = Holder::Group(Group::Clipboard);
    const A: Holder = Holder::Group(Group::Actions);
    const P: Holder = Holder::Group(Group::Preferences);
    const U: Holder = Holder::UserData;

    /// The names `set_aside` gives, `<name>.unreadable-<seconds>[-n]`.
    fn kept_names() -> Vec<String> {
        let mut out = Vec::new();
        for file in ["settings.json", "clipboard.json", "actions.json", "preferences.json", "userdata.json"] {
            out.push(format!("{file}.unreadable-1797016455"));
            out.push(format!("{file}.unreadable-1797016455-12"));
        }
        out
    }

    fn one_line(t: &str) -> bool {
        !t.contains(['\n', '\r', '\t'])
    }

    fn d(n: &str) -> Report {
        Report::Defaults(n.into())
    }

    #[test]
    fn notice_texts() {
        assert_eq!(report_notice(&[]), None);
        assert_eq!(
            report_notice(&[(C, d("clipboard.json.unreadable-1797016455"))]).unwrap(),
            "FinalTools：「剪贴板历史」设置无法读取，已改用默认值，其他设置不受影响。原来的内容仍在数据文件夹中：clipboard.json.unreadable-1797016455。"
        );
        assert_eq!(
            report_notice(&[(A, d("actions.json.unreadable-1")), (P, d("preferences.json.unreadable-1"))]).unwrap(),
            "FinalTools：「动作」「个性化」设置无法读取，已改用默认值，其他设置不受影响。原来的内容仍在数据文件夹中：actions.json.unreadable-1、preferences.json.unreadable-1。"
        );
        assert_eq!(
            report_notice(&[(U, d("userdata.json.unreadable-1"))]).unwrap(),
            "FinalTools：「自添条目、别名、固定与使用历史」无法读取，现在是空的。原来的内容仍在数据文件夹中：userdata.json.unreadable-1。"
        );
        assert_eq!(
            report_notice(&[(C, d("clipboard.json.unreadable-1")), (U, d("userdata.json"))]).unwrap(),
            "FinalTools：「剪贴板历史」设置无法读取，已改用默认值，其他设置不受影响；「自添条目、别名、固定与使用历史」无法读取，现在是空的。原来的内容仍在数据文件夹中：clipboard.json.unreadable-1、userdata.json。"
        );
        let recovered = "FinalTools：「输入窗」设置文件启动时无法读取，原来的内容已改名保留为 settings.json.unreadable-1；随后保存的新设置文件已读取并生效。";
        assert_eq!(report_notice(&[(L, Report::Recovered("settings.json.unreadable-1".into()))]).unwrap(), recovered);
        assert!(!recovered.contains("默认值"));
        assert_eq!(
            report_notice(&[(L, Report::Recovered("settings.json.unreadable-1".into())), (A, Report::Recovered("actions.json.unreadable-1".into()))]).unwrap(),
            "FinalTools：「输入窗」「动作」设置文件启动时无法读取，原来的内容已改名保留为 settings.json.unreadable-1、actions.json.unreadable-1；随后保存的新设置文件已读取并生效。"
        );
        let both = report_notice(&[(L, Report::Recovered("settings.json.unreadable-1".into())), (C, d("clipboard.json.unreadable-1"))]).unwrap();
        assert_eq!(both, format!("{} {recovered}", report_notice(&[(C, d("clipboard.json.unreadable-1"))]).unwrap()), "defaults, then recovered");

        let k = "settings.json.unreadable-1";
        assert_eq!(kept_notice(L, k, false, true), "FinalTools：「输入窗」设置文件的内容无法使用，已改名保留为 settings.json.unreadable-1，并保存了当前设置。");
        assert_eq!(kept_notice(L, k, false, false), "FinalTools：「输入窗」设置文件的内容无法使用，已改名保留为 settings.json.unreadable-1。当前设置暂时没能保存，程序会再试。");
        assert_eq!(kept_notice(L, k, true, true), "FinalTools：「输入窗」设置文件启动时无法读取，已改名保留为 settings.json.unreadable-1，并保存了当前设置。");
        assert_eq!(kept_notice(L, k, true, false), "FinalTools：「输入窗」设置文件启动时无法读取，已改名保留为 settings.json.unreadable-1。当前设置暂时没能保存，程序会再试。");
        let u = "userdata.json.unreadable-1";
        assert_eq!(kept_notice(U, u, true, true), "FinalTools：「自添条目、别名、固定与使用历史」的文件启动时无法使用，已改名保留为 userdata.json.unreadable-1，并保存了当前数据。");
        assert_eq!(kept_notice(U, u, true, false), "FinalTools：「自添条目、别名、固定与使用历史」的文件启动时无法使用，已改名保留为 userdata.json.unreadable-1。当前数据暂时没能保存，程序会再试。");

        let holders = [L, C, A, P, U];
        for name in kept_names() {
            for h in holders {
                for unread in [false, true] {
                    for saved in [false, true] {
                        let t = kept_notice(h, &name, unread, saved);
                        assert!(one_line(&t), "{t:?}");
                        assert!(t.contains(&name));
                        assert_eq!(t.contains("并保存了"), saved, "{t}");
                    }
                }
            }
        }
        let names = kept_names();
        let all: Vec<(Holder, Report)> = holders.iter().zip(&names).map(|(h, n)| (*h, d(n))).collect();
        assert!(one_line(&report_notice(&all).unwrap()));
        let rec: Vec<(Holder, Report)> = holders[..4].iter().zip(&names).map(|(h, n)| (*h, Report::Recovered(n.clone()))).collect();
        assert!(one_line(&report_notice(&rec).unwrap()));
    }

    const TAKEN: &str = "FinalTools：快捷键 Alt+Shift+V 已被其他程序占用，暂时无法用它呼出剪贴板历史。请在设置中更换剪贴板历史的快捷键。";
    const LAUNCHER_TAKEN: &str = "FinalTools：快捷键 Ctrl+Alt+Shift+F9 已被其他程序占用，暂时无法用它呼出输入窗。请在设置中更换快捷键；在此之前，再次启动 FinalTools 即可呼出输入窗。";
    const BAD_FORM: &str = "FinalTools：保存的呼出快捷键 K 不是可用的组合，没有启用。请在设置中更换快捷键；在此之前，再次启动 FinalTools 即可呼出输入窗。";

    #[test]
    fn held_notices() {
        let v = |t: &[&str]| t.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(join_notices("", &[], &[], None), None);
        assert_eq!(join_notices("showing", &v(&["showing"]), &[], None), None, "only the notice on screen: nothing new");
        assert_eq!(join_notices("", &[], &[], Some("r")), Some("r".into()));
        assert_eq!(join_notices("s", &v(&["s"]), &v(&["a", "b"]), Some("r")), Some("s a b r".into()));
        assert_eq!(join_notices("b", &v(&["a", "b", "a"]), &v(&["b"]), None), Some("a b".into()), "each identical text once");
        // The startup join (v2 finding 11): the taken notice placed during the hold, the held bad-form notice, the
        // report; nothing cut, one line.
        let report = report_notice(&[(C, d("clipboard.json.unreadable-1797016455"))]).unwrap();
        let mut start = Held::new();
        start.place(TAKEN, "");
        start.push(BAD_FORM.into());
        let shown = start.release(TAKEN, Some(&report)).unwrap();
        assert_eq!(shown, format!("{TAKEN} {BAD_FORM} {report}"));
        assert!(one_line(&shown));
        // Codex 3: two notices placed during one hold, both hotkeys taken, and a reset: all three are named, in order.
        let mut start = Held::new();
        start.place(LAUNCHER_TAKEN, "");
        start.place(TAKEN, LAUNCHER_TAKEN);
        assert_eq!(start.release(TAKEN, Some(&report)), Some(format!("{LAUNCHER_TAKEN} {TAKEN} {report}")));
        // The same text placed twice is named once.
        let mut start = Held::new();
        start.place(TAKEN, "");
        start.place(TAKEN, TAKEN);
        assert_eq!(start.release(TAKEN, None), None, "it is the one on screen");
        // S-09 and CW-09: a taken notice and nothing held places nothing new.
        let mut start = Held::new();
        start.place(TAKEN, "");
        assert_eq!(start.release(TAKEN, None), None);
        // A drain (v3 finding 5): a notice from before it is not repeated; the taken retry placed in it and the held
        // bad-form notice are both shown.
        let mut drain = Held::new();
        drain.push(BAD_FORM.into());
        assert_eq!(drain.clone().release("FinalTools：较早的通知。", None), Some(BAD_FORM.into()));
        drain.place(TAKEN, "FinalTools：较早的通知。");
        assert_eq!(drain.release(TAKEN, None), Some(format!("{TAKEN} {BAD_FORM}")));
        // A drain that held nothing and placed one notice places nothing more.
        let mut drain = Held::new();
        drain.place(TAKEN, "FinalTools：较早的通知。");
        assert_eq!(drain.release(TAKEN, None), None);
        // A notice hidden during the hold stays hidden: at the release, or before a later placement.
        let mut hidden = Held::new();
        hidden.place(TAKEN, "");
        assert_eq!(hidden.clone().release("", None), None);
        hidden.push(BAD_FORM.into());
        assert_eq!(hidden.clone().release("", None), Some(BAD_FORM.into()));
        hidden.place(LAUNCHER_TAKEN, "");
        assert_eq!(hidden.release(LAUNCHER_TAKEN, None), Some(format!("{LAUNCHER_TAKEN} {BAD_FORM}")));
        // One placed and replaced unseen, the second hidden: the first is still to be read.
        let mut replaced = Held::new();
        replaced.place(LAUNCHER_TAKEN, "");
        replaced.place(TAKEN, LAUNCHER_TAKEN);
        assert_eq!(replaced.release("", None), Some(LAUNCHER_TAKEN.into()));
        // Two kept files in one drain (v3 finding 7): one notice names both.
        let mut kept = Held::new();
        kept.push(kept_notice(L, "settings.json.unreadable-1", false, true));
        kept.push(kept_notice(U, "userdata.json.unreadable-1", true, true));
        let both = kept.release("", None).unwrap();
        assert!(both.contains("settings.json.unreadable-1") && both.contains("userdata.json.unreadable-1"), "{both}");
    }
}
