//! Every built-in action, one row each (spec 2.1, 2.3, 2.4, 2.5, 2.7).
//!
//! Ids are stable: the pinned and recent lists, learning and `actions.json` store them.

use crate::action::Power;
use crate::content::{FileKind, Rule, TextForm};
use crate::search::SEARCH_TEXT_LIMIT;

/// A named action, found by its names (REQ-308). The only actions that can be pinned, recent or learned
/// (REQ-305): the stores for those take this type, and no content action converts into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Named {
    Lock,
    Sleep,
    SignOut,
    Restart,
    ShutDown,
    ClearUsageHistory,
    WindowInfo,
    ClipboardHistory,
    Screenshot,
    ColorPicker,
    /// 04-preferences' 加入不呼出名单 (its REQ-422): the origin window's program goes on the do-not-summon list.
    NoSummonAdd,
    /// 04-preferences' 退出 (its REQ-407): the one close path of the program.
    Quit,
    /// 04-preferences' 设置 (its REQ-401 way 1): opens the settings window. Never switched off (its SAFE-401).
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NamedRow {
    pub action: Named,
    pub id: &'static str,
    /// The first Chinese name the spec gives.
    pub display: &'static str,
    /// Every lookup name, the display name first: the spec's Simplified Chinese and English names, then
    /// Traditional Chinese ones.
    pub names: &'static [&'static str],
    /// REQ-311: a confirm step comes before it runs, from every place it can be run (SAFE-301).
    pub confirm: bool,
}

/// In the order of [`Named`].
pub static NAMED: [NamedRow; 13] = [
    NamedRow {
        action: Named::Lock,
        id: "lock",
        display: "锁屏",
        names: &["锁屏", "锁定屏幕", "Lock Screen", "鎖屏", "鎖定螢幕"],
        confirm: false,
    },
    NamedRow { action: Named::Sleep, id: "sleep", display: "睡眠", names: &["睡眠", "Sleep"], confirm: false },
    NamedRow {
        action: Named::SignOut,
        id: "sign-out",
        display: "注销",
        names: &["注销", "退出登录", "Sign Out", "Log Off", "Log Out", "Logout", "退出登入", "登出", "註銷"],
        confirm: true,
    },
    NamedRow {
        action: Named::Restart, id: "restart", display: "重启", names: &["重启", "Restart", "Reboot", "重新启动", "重新啟動", "重啟"], confirm: true
    },
    NamedRow {
        action: Named::ShutDown,
        id: "shut-down",
        display: "关机",
        names: &["关机", "Shutdown", "Power Off", "关闭电脑", "關閉電腦", "關機"],
        confirm: true,
    },
    NamedRow {
        action: Named::ClearUsageHistory,
        id: "clear-usage-history",
        display: "清空使用历史",
        names: &[
            "清空使用历史",
            "Clear History",
            "清空使用记录",
            "清除使用历史",
            "清除使用歷史",
            "清除使用紀錄",
            "清除使用記錄",
            "清空使用歷史",
            "清空使用紀錄",
        ],
        confirm: true,
    },
    NamedRow {
        action: Named::WindowInfo,
        id: "window-info",
        display: "窗口信息",
        names: &["窗口信息", "Window Info", "視窗資訊", "窗口資訊"],
        confirm: false,
    },
    NamedRow {
        action: Named::ClipboardHistory,
        id: "clipboard-history",
        display: "剪贴板历史",
        names: &["剪贴板历史", "Clipboard History", "剪貼簿歷史", "剪貼板歷史"],
        confirm: false,
    },
    NamedRow {
        action: Named::Screenshot,
        id: "screenshot",
        display: "截图",
        names: &["截图", "截屏", "Screenshot", "屏幕截图", "截圖", "螢幕截圖"],
        confirm: false,
    },
    NamedRow {
        action: Named::ColorPicker,
        id: "color-picker",
        display: "取色",
        names: &["取色", "屏幕取色", "Color Picker", "颜色选择器", "顏色選擇器", "吸管", "Eyedropper", "螢幕取色"],
        confirm: false,
    },
    NamedRow {
        action: Named::NoSummonAdd,
        id: "no-summon-add",
        display: "加入不呼出名单",
        names: &["加入不呼出名单", "Add to Do-Not-Summon List", "加入不呼出名單"],
        confirm: false,
    },
    NamedRow {
        action: Named::Quit,
        id: "quit",
        display: "退出 FinalTools",
        names: &["退出 FinalTools", "Quit FinalTools", "Exit FinalTools", "退出", "Quit", "Exit"],
        confirm: false,
    },
    NamedRow {
        action: Named::Settings,
        id: "settings",
        display: "FinalTools 设置",
        names: &[
            "FinalTools 设置",
            "FinalTools Settings",
            "FinalTools 設置",
            "FinalTools 設定",
            "FinalTools 偏好设置",
            "FinalTools 偏好設置",
            "FinalTools 偏好設定",
            "FinalTools Preferences",
            "设置",
            "偏好设置",
            "Settings",
            "Preferences",
            "設定",
            "偏好設定",
            "設置",
            "偏好設置",
        ],
        confirm: false,
    },
];

/// A content action (spec 2.2): it appears only when its rules hold for the content, and is never pinned,
/// recent or learned (REQ-305).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContentKind {
    OpenUrl,
    GoToPath,
    WebSearch,
    CopyPath,
    OpenInTerminal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentRow {
    pub kind: ContentKind,
    pub id: &'static str,
    /// For web search, the switch's label; each engine's action shows as 用〈名称〉搜索.
    pub display: &'static str,
    /// Lookup names, the display name first. A web search action is also found by its engine's name and its
    /// template's lookup name.
    pub names: &'static [&'static str],
    /// The action appears when any one holds.
    pub rules: &'static [Rule],
}

/// In the order of [`ContentKind`], which is the order they show in: REQ-301's section 2 (the two recognizers,
/// in the fixed order REQ-320 asks for), then its section 3 (web search), then the file actions.
pub static CONTENT: [ContentRow; 5] = [
    ContentRow {
        kind: ContentKind::OpenUrl,
        id: "open-url",
        display: "打开网址",
        names: &["打开网址", "Open URL", "打开链接", "開啟連結", "打開網址", "開啟網址"],
        rules: &[Rule::Text { chars: 1..=usize::MAX, form: TextForm::Url }],
    },
    ContentRow {
        kind: ContentKind::GoToPath,
        id: "go-to-path",
        display: "前往路径",
        names: &["前往路径", "Go to Path", "前往路徑"],
        rules: &[Rule::Text { chars: 1..=usize::MAX, form: TextForm::Path }],
    },
    ContentRow {
        kind: ContentKind::WebSearch,
        id: "web-search",
        display: "网页搜索",
        names: &["网页搜索", "Web Search", "網頁搜索", "網頁搜尋"],
        rules: &[Rule::Text { chars: 1..=SEARCH_TEXT_LIMIT, form: TextForm::Any }],
    },
    ContentRow {
        kind: ContentKind::CopyPath,
        id: "copy-path",
        display: "复制路径",
        names: &["复制路径", "Copy Path", "複製路徑"],
        rules: &[
            Rule::Files { count: 1..=usize::MAX, kind: FileKind::Any, extensions: &[] },
            Rule::Window { file_manager: true, programs: &[] },
        ],
    },
    ContentRow {
        kind: ContentKind::OpenInTerminal,
        id: "open-in-terminal",
        display: "在终端打开",
        names: &["在终端打开", "Open in Terminal", "在終端機開啟", "在終端機打開", "在終端打開"],
        rules: &[
            Rule::Files { count: 1..=1, kind: FileKind::Any, extensions: &[] },
            Rule::Window { file_manager: true, programs: &[] },
        ],
    },
];

const _: () = {
    let mut i = 0;
    while i < NAMED.len() {
        assert!(NAMED[i].action as usize == i, "NAMED follows the order of Named");
        i += 1;
    }
    let mut i = 0;
    while i < CONTENT.len() {
        assert!(CONTENT[i].kind as usize == i, "CONTENT follows the order of ContentKind");
        i += 1;
    }
};

impl Named {
    pub fn row(self) -> &'static NamedRow {
        &NAMED[self as usize]
    }

    pub fn from_id(id: &str) -> Option<Named> {
        NAMED.iter().find(|r| r.id == id).map(|r| r.action)
    }

    /// The system call it makes; `None` for the actions the launcher runs itself or that need a tool.
    pub fn power(self) -> Option<Power> {
        match self {
            Named::Lock => Some(Power::Lock),
            Named::Sleep => Some(Power::Sleep),
            Named::SignOut => Some(Power::SignOut),
            Named::Restart => Some(Power::Restart),
            Named::ShutDown => Some(Power::ShutDown),
            Named::ClearUsageHistory
            | Named::WindowInfo
            | Named::ClipboardHistory
            | Named::Screenshot
            | Named::ColorPicker
            | Named::NoSummonAdd
            | Named::Quit
            | Named::Settings => None,
        }
    }
}

impl NamedRow {
    /// Its first English lookup name.
    pub fn english(&self) -> &'static str {
        self.names.iter().copied().find(|n| n.is_ascii()).expect("every named action has an English name (REQ-308)")
    }
}

impl ContentKind {
    pub fn row(self) -> &'static ContentRow {
        &CONTENT[self as usize]
    }

    pub fn from_id(id: &str) -> Option<ContentKind> {
        CONTENT.iter().find(|r| r.id == id).map(|r| r.kind)
    }
}

/// Any built-in action: what the per-action switches of spec 2.8 turn off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Builtin {
    Named(Named),
    Content(ContentKind),
}

impl Builtin {
    pub fn id(self) -> &'static str {
        match self {
            Builtin::Named(n) => n.row().id,
            Builtin::Content(c) => c.row().id,
        }
    }

    pub fn from_id(id: &str) -> Option<Builtin> {
        Named::from_id(id).map(Builtin::Named).or_else(|| ContentKind::from_id(id).map(Builtin::Content))
    }
}

impl From<Named> for Builtin {
    fn from(n: Named) -> Builtin {
        Builtin::Named(n)
    }
}

impl From<ContentKind> for Builtin {
    fn from(c: ContentKind) -> Builtin {
        Builtin::Content(c)
    }
}
