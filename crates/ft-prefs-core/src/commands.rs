//! The 指令 page's model (REQ-424 to REQ-427): every command the program knows as one row, the filter by category and
//! by name, what each row allows, and the list of aliases. Pure: the page draws what this gives and sends the edits
//! back to the app, which applies them through 01's session, `preferences.json` and 03's `actions.json`.

use ft_actions_core::registry::{Builtin, ContentKind, Named, CONTENT, NAMED};
use ft_actions_core::settings::ActionSettings;
use ft_common::matcher::Matcher;
use ft_common::name::IndexedName;
use ft_common::summon::Hotkey;
use ft_common::text::Query;
use ft_launcher_core::catalog::{EntryKey, LaunchTarget};
use ft_launcher_core::search::SearchSet;
use ft_launcher_core::user::{AliasError, UserData};

use crate::prefs::Prefs;

/// The four kinds of command REQ-424 lists, in the order the page shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// An entry from the system's sources (01's REQ-20).
    System,
    /// 自添条目 (01's REQ-30).
    UserItem,
    /// 命名动作 (03's 2.1).
    Named,
    /// 内容动作 (03's 2.2).
    Content,
}

impl Category {
    pub const ALL: [Category; 4] = [Category::System, Category::UserItem, Category::Named, Category::Content];

    pub fn title(self) -> &'static str {
        match self {
            Category::System => "系统条目",
            Category::UserItem => "自添条目",
            Category::Named => "命名动作",
            Category::Content => "内容动作",
        }
    }
}

/// The rows of the category list: 全部, then each category.
pub const FILTERS: [Option<Category>; 5] =
    [None, Some(Category::System), Some(Category::UserItem), Some(Category::Named), Some(Category::Content)];

pub fn filter_title(f: Option<Category>) -> &'static str {
    f.map_or("全部", Category::title)
}

/// What a row is.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CommandId {
    Entry(EntryKey),
    Named(Named),
    Content(ContentKind),
}

impl CommandId {
    /// The key it is pinned, recent, aliased and bound by; a content action has none (03's REQ-305).
    pub fn key(&self) -> Option<EntryKey> {
        match self {
            CommandId::Entry(k) => Some(k.clone()),
            CommandId::Named(n) => Some(EntryKey::for_named(*n)),
            CommandId::Content(_) => None,
        }
    }

    /// The built-in action 03's switch turns off; `None` for an entry.
    pub fn builtin(&self) -> Option<Builtin> {
        match self {
            CommandId::Entry(_) => None,
            CommandId::Named(n) => Some(Builtin::Named(*n)),
            CommandId::Content(c) => Some(Builtin::Content(*c)),
        }
    }
}

/// One command as the overview shows it (REQ-424).
#[derive(Clone, Debug)]
pub struct Row {
    pub id: CommandId,
    pub category: Category,
    pub name: String,
    /// An entry's target: the file its open location selects, else what its launch hands to the system.
    pub location: Option<String>,
    pub aliases: Vec<String>,
    /// The command hotkeys bound to it, named as every text names a hotkey.
    pub hotkeys: Vec<String>,
    pub pinned: bool,
    pub disabled: bool,
    /// A user item whose path is gone (01's REQ-32).
    pub broken: bool,
    /// Every name the search matches: the display name, aliases and synonyms of an entry, the lookup names of an action.
    names: Vec<IndexedName>,
}

/// Something a row may be asked to do (REQ-425, REQ-426).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Pin,
    Disable,
    Alias,
    Remove,
    /// 绑定快捷键 (REQ-425): a new command hotkey for the row, on 快捷键.
    Bind,
}

impl Row {
    /// Line 1: the name, the category and the marks that hold.
    pub fn line1(&self) -> String {
        let mut s = format!("{}　{}", self.name, self.category.title());
        for (on, mark) in [(self.pinned, text::PINNED), (self.disabled, text::DISABLED), (self.broken, text::BROKEN)] {
            if on {
                s.push('　');
                s.push_str(mark);
            }
        }
        s
    }

    /// Line 2: the target, the aliases and the hotkeys, those it has.
    pub fn line2(&self) -> String {
        let mut parts = Vec::new();
        if let Some(l) = &self.location {
            parts.push(format!("{}{l}", text::LOCATION));
        }
        if !self.aliases.is_empty() {
            parts.push(format!("{}{}", text::ALIASES, self.aliases.join("、")));
        }
        if !self.hotkeys.is_empty() {
            parts.push(format!("{}{}", text::HOTKEYS, self.hotkeys.join("、")));
        }
        parts.join(text::JOIN)
    }

    /// Everything the two lines may cut, whole, one field a line, for the details under the overview (REQ-424): the
    /// name, the category with the marks that hold, the target, the aliases and the hotkeys, those it has.
    pub fn details(&self) -> String {
        let mut lines = vec![format!("{}{}", text::NAME, self.name)];
        let marks: Vec<&str> =
            [(self.pinned, text::PINNED), (self.disabled, text::DISABLED), (self.broken, text::BROKEN)].iter().filter(|(on, _)| *on).map(|(_, m)| *m).collect();
        let mut category = format!("{}{}", text::CATEGORY, self.category.title());
        if !marks.is_empty() {
            category.push_str(text::JOIN);
            category.push_str(&marks.join("、"));
        }
        lines.push(category);
        lines.extend(self.location.iter().map(|l| format!("{}{l}", text::LOCATION)));
        if !self.aliases.is_empty() {
            lines.push(format!("{}{}", text::ALIASES, self.aliases.join("、")));
        }
        if !self.hotkeys.is_empty() {
            lines.push(format!("{}{}", text::HOTKEYS, self.hotkeys.join("、")));
        }
        lines.join("\n")
    }

    /// Whether the row allows `op`, and if not, the line that says why.
    pub fn allows(&self, op: Op) -> Result<(), &'static str> {
        match (op, &self.id) {
            (Op::Pin, CommandId::Content(_)) => Err(text::NO_PIN),
            (Op::Disable, CommandId::Named(Named::Settings)) => Err(text::NO_DISABLE_SETTINGS),
            (Op::Alias, CommandId::Named(_) | CommandId::Content(_)) => Err(text::NO_ALIAS),
            (Op::Remove, _) if self.category != Category::UserItem => Err(text::NO_REMOVE),
            // REQ-425: anything but a content action can be a command hotkey's target; a disabled one too (REQ-419:
            // its row is marked and a press says it is disabled).
            (Op::Bind, CommandId::Content(_)) => Err(text::NO_BIND),
            _ => Ok(()),
        }
    }

    pub fn matches(&self, q: &Query, m: &mut Matcher) -> bool {
        self.names.iter().any(|n| m.match_name(q, n).is_some())
    }
}

/// What the rows are built from.
pub struct Inputs<'a> {
    /// Every entry, disabled ones included, with its aliases: 01's session's search set.
    pub entries: &'a SearchSet,
    pub user: &'a UserData,
    pub actions: &'a ActionSettings,
    pub prefs: &'a Prefs,
    /// Whether this build runs a named action; one it does not run shows nowhere, so not here either.
    pub runs: fn(Named) -> bool,
    /// The name every text gives a hotkey.
    pub hotkey_name: &'a dyn Fn(Hotkey) -> String,
}

/// Every command: the system entries, then the user items, each by name; then the named and the content actions in
/// their tables' order.
pub fn rows(i: &Inputs<'_>) -> Vec<Row> {
    let hotkeys_of = |key: &EntryKey| -> Vec<String> {
        i.prefs.command_hotkeys.iter().filter(|c| c.target.key() == key).map(|c| (i.hotkey_name)(c.hotkey)).collect()
    };
    let mut entries: Vec<Row> = i
        .entries
        .items
        .iter()
        .map(|item| {
            let e = &item.entry;
            let location = e.location.clone().or_else(|| match e.launch_target() {
                LaunchTarget::ShellFile { file, .. } => Some(file.clone()),
                LaunchTarget::Packaged { app_id } => Some(app_id.clone()),
            });
            let mut names = vec![e.name.clone()];
            names.extend(e.synonyms.iter().cloned());
            names.extend(item.aliases.iter().map(|a| a.name.clone()));
            Row {
                id: CommandId::Entry(e.key.clone()),
                category: if e.is_system() { Category::System } else { Category::UserItem },
                name: e.name.display.to_string(),
                location,
                aliases: item.aliases.iter().map(|a| a.text.to_string()).collect(),
                hotkeys: hotkeys_of(&e.key),
                pinned: i.user.pinned.contains(&e.key),
                disabled: i.prefs.disabled_entries.contains(&e.key),
                broken: e.broken,
                names,
            }
        })
        .collect();
    entries.sort_by(|a, b| (a.category, &a.name, &a.id).cmp(&(b.category, &b.name, &b.id)));
    let named = NAMED.iter().filter(|r| (i.runs)(r.action)).map(|r| {
        let key = EntryKey::for_named(r.action);
        Row {
            id: CommandId::Named(r.action),
            category: Category::Named,
            name: r.display.to_string(),
            location: None,
            aliases: Vec::new(),
            hotkeys: hotkeys_of(&key),
            pinned: i.user.pinned.contains(&key),
            disabled: r.action != Named::Settings && !i.actions.enabled(r.action),
            broken: false,
            names: r.names.iter().map(|n| IndexedName::new(n)).collect(),
        }
    });
    let content = CONTENT.iter().map(|r| Row {
        id: CommandId::Content(r.kind),
        category: Category::Content,
        name: r.display.to_string(),
        location: None,
        aliases: Vec::new(),
        hotkeys: Vec::new(),
        pinned: false,
        disabled: !i.actions.enabled(Builtin::Content(r.kind)),
        broken: false,
        names: r.names.iter().map(|n| IndexedName::new(n)).collect(),
    });
    entries.extend(named);
    entries.extend(content);
    entries
}

/// The rows the page lists for a category (`None` for 全部) and a search text, by index into `rows`, in their order.
/// A text that is empty after REQ-41 folding filters nothing; otherwise a row is listed when 01's matcher (01's 2.5)
/// matches any of its names.
pub fn filter(rows: &[Row], category: Option<Category>, query: &str, m: &mut Matcher) -> Vec<usize> {
    let q = Query::parse(query);
    rows.iter()
        .enumerate()
        .filter(|(_, r)| category.is_none_or(|c| r.category == c))
        .filter(|(_, r)| q.as_ref().is_none_or(|q| r.matches(q, m)))
        .map(|(i, _)| i)
        .collect()
}

/// The user items whose path is gone, which 移除全部失效项 removes.
pub fn broken_items(rows: &[Row]) -> Vec<EntryKey> {
    rows.iter()
        .filter(|r| r.category == Category::UserItem && r.broken)
        .filter_map(|r| r.id.key())
        .collect()
}

/// One alias with its entry (REQ-427).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AliasRow {
    pub key: EntryKey,
    pub alias: String,
    /// The entry's name; `None` when the entry is not there.
    pub owner: Option<String>,
    /// The entry is gone: the catalog has been read whole and holds no such entry.
    pub lost: bool,
}

impl AliasRow {
    /// `alias　→　owner`; an entry that is gone is named by the identity its key keeps (a path, or a source's own
    /// id) and marked （已失效）; （条目读取中） only while the catalog is not read whole.
    pub fn line(&self) -> String {
        match (&self.owner, self.lost) {
            (Some(owner), _) => format!("{}　→　{owner}", self.alias),
            (None, true) => {
                let k = self.key.as_str();
                let identity = k.split_once('|').map_or(k, |(_, rest)| rest);
                format!("{}　→　{identity}{}", self.alias, text::LOST)
            }
            (None, false) => format!("{}　→　{}", self.alias, text::UNKNOWN_OWNER),
        }
    }
}

/// Every alias, by entry name and then in the entry's own order. `scanned`: the catalog has been read whole, so an
/// entry it lacks is gone rather than not read yet.
pub fn alias_rows(entries: &SearchSet, user: &UserData, scanned: bool) -> Vec<AliasRow> {
    let mut out: Vec<AliasRow> = Vec::new();
    for (key, list) in &user.aliases {
        let owner = entries.get(key).map(|i| i.entry.name.display.to_string());
        let lost = owner.is_none() && scanned;
        out.extend(list.iter().map(|a| AliasRow { key: key.clone(), alias: a.clone(), owner: owner.clone(), lost }));
    }
    out.sort_by(|a, b| (a.owner.is_none(), &a.owner, &a.key).cmp(&(b.owner.is_none(), &b.owner, &b.key)));
    out
}

/// The line for an alias refused by 01's rule.
pub fn alias_refusal(e: &AliasError) -> String {
    match e {
        AliasError::Empty => text::ALIAS_EMPTY.to_string(),
        AliasError::Same(old) => text::alias_same(old),
        AliasError::NoSuchAlias => text::PICK_ALIAS.to_string(),
    }
}

/// The page's texts (REQ-424 to REQ-427).
pub mod text {
    pub const TITLE: &str = "指令";
    pub const QUERY: &str = "查找";
    pub const ALIASES_TITLE: &str = "别名";
    pub const PINNED: &str = "已固定";
    pub const DISABLED: &str = "已停用";
    pub const BROKEN: &str = "已失效";
    pub const NAME: &str = "名称：";
    pub const CATEGORY: &str = "类别：";
    pub const LOCATION: &str = "位置：";
    pub const ALIASES: &str = "别名：";
    pub const HOTKEYS: &str = "快捷键：";
    pub const JOIN: &str = "　·　";
    pub const PIN: &str = "固定";
    pub const UNPIN: &str = "取消固定";
    pub const DISABLE: &str = "停用";
    pub const ENABLE: &str = "启用";
    pub const REMOVE: &str = "移除";
    pub const ADD_FILE: &str = "添加文件…";
    pub const ADD_FOLDER: &str = "添加文件夹…";
    pub const REMOVE_BROKEN: &str = "移除全部失效项";
    pub const CANCEL: &str = "取消";
    pub const REMOVE_ALL: &str = "全部移除";
    pub const ADD_ALIAS: &str = "新增别名";
    pub const RENAME_ALIAS: &str = "修改";
    pub const DELETE_ALIAS: &str = "删除";
    pub const BIND: &str = "绑定快捷键";
    pub const NO_BIND: &str = "内容动作不能绑定快捷键。";
    pub const LOST: &str = "（已失效）";
    /// The entry of an alias while the catalog is still being read.
    pub const UNKNOWN_OWNER: &str = "（条目读取中）";
    pub const NO_PIN: &str = "内容动作不能固定。";
    pub const NO_DISABLE_SETTINGS: &str = "「FinalTools 设置」不能停用。";
    pub const NO_ALIAS: &str = "只有条目可以设置别名。";
    pub const NO_REMOVE: &str = "只能移除自添条目。";
    pub const PICK_COMMAND: &str = "请先选择一个指令。";
    pub const PICK_ENTRY: &str = "请先在上方清单里选择一个条目。";
    pub const PICK_ALIAS: &str = "请先在别名清单里选择一个别名。";
    pub const NO_BROKEN: &str = "没有已失效的自添条目。";
    /// While 全部移除 checks the items again before it removes them.
    pub const CHECKING: &str = "正在确认这些条目是否仍然失效…";
    /// The failed items are no longer the ones the confirm row named: it asks again with the new count.
    pub const BROKEN_CHANGED: &str = "已失效的条目有变化，请重新确认。";
    /// 移除全部失效项 while its last check is still pending. It does not promise that waiting helps: a check that
    /// never returns stays pending until the page goes, so it says what lets the user try again.
    pub const CHECK_PENDING: &str = "上一次的确认还没有结束，不能再次确认。切换到其他页面再回来，或重新打开设置，即可重新开始。";
    /// The check could not start, or ended without an answer.
    pub const CHECK_LOST: &str = "确认没有完成，未移除任何条目。";
    /// A 移除 row whose item changed since it was shown: the click removed nothing and the row is shown again.
    pub const ITEM_CHANGED: &str = "这个条目有变化，请重新确认。";
    /// A check's answer came while another confirm row is open: nothing was removed, and that row stays.
    pub const CHANGED_DURING_CHECK: &str = "确认期间自添条目有变化，未移除任何条目。";
    pub const ALIAS_EMPTY: &str = "别名不能为空。";
    pub const GONE: &str = "这个指令已经不在了。";

    pub fn exists(name: &str) -> String {
        format!("「{name}」已经在自添条目里。")
    }

    /// After adding: `added` new items, `existing` already there.
    pub fn added(added: usize, existing: usize) -> String {
        if existing == 0 {
            format!("已添加 {added} 个条目。")
        } else {
            format!("已添加 {added} 个条目，{existing} 个已经存在。")
        }
    }

    pub fn confirm_remove(name: &str) -> String {
        format!("移除自添条目「{name}」？它的别名、固定与使用历史会一并删除。")
    }

    pub fn confirm_remove_broken(n: usize) -> String {
        format!("移除全部 {n} 个已失效的自添条目？它们的别名、固定与使用历史会一并删除。")
    }

    pub fn removed(n: usize) -> String {
        format!("已移除 {n} 个自添条目。")
    }

    /// Items the check could not say were gone: nothing is removed.
    pub fn unknown_paths(n: usize) -> String {
        format!("有 {n} 个条目无法确认是否仍然失效，未移除任何条目。")
    }

    /// Picked items the system gave no file system path for, left out.
    pub fn unreadable(n: usize) -> String {
        format!("{n} 个所选项目没有文件路径，未添加。")
    }

    pub fn alias_same(old: &str) -> String {
        format!("与这个条目已有的别名「{old}」相同。")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::{CommandHotkey, CommandHotkeys, CommandTarget, DisabledEntries};
    use ft_launcher_core::catalog::{CatalogBuilder, RawItem, RawTarget, ScanOutcome, SourceId, SOURCES};
    use std::collections::HashSet;

    fn app(name: &str) -> RawItem {
        RawItem {
            source: SourceId::StartMenuUser,
            file: Some(format!(r"C:\Menu\{name}.lnk")),
            display_name: name.into(),
            target: RawTarget::File { path: format!(r"C:\Apps\{name}.exe"), arguments: String::new(), working_dir: String::new() },
        }
    }

    struct World {
        apps: Vec<RawItem>,
        missing: HashSet<EntryKey>,
        set: SearchSet,
        user: UserData,
        actions: ActionSettings,
        prefs: Prefs,
    }

    impl World {
        fn new(apps: &[&str], items: &[&str], missing: &[&str]) -> World {
            let mut user = UserData::default();
            for p in items {
                user.add_user_item(p, false);
            }
            let mut w = World {
                apps: apps.iter().map(|a| app(a)).collect(),
                missing: missing.iter().map(|p| EntryKey::for_user_item(p)).collect(),
                set: SearchSet::default(),
                user,
                actions: ActionSettings::default(),
                prefs: Prefs::default(),
            };
            w.reset();
            w
        }

        /// The search set again, after the user data changed.
        fn reset(&mut self) {
            let mut b = CatalogBuilder::new();
            for src in SOURCES {
                let list = if src == SourceId::StartMenuUser { self.apps.clone() } else { Vec::new() };
                b.apply(src, ScanOutcome::Ok(list));
            }
            self.set = SearchSet::new(&b.build(), &self.user, &self.missing);
        }

        fn key_of(&self, name: &str) -> EntryKey {
            self.set.items.iter().find(|i| &*i.entry.name.display == name).unwrap().entry.key.clone()
        }

        fn rows(&self) -> Vec<Row> {
            let name = |hk: Hotkey| format!("vk{}", hk.virtual_key);
            rows(&Inputs { entries: &self.set, user: &self.user, actions: &self.actions, prefs: &self.prefs, runs: |_| true, hotkey_name: &name })
        }
    }

    fn by_name<'a>(rows: &'a [Row], name: &str) -> &'a Row {
        rows.iter().find(|r| r.name == name).unwrap_or_else(|| panic!("{name}"))
    }

    #[test]
    fn req_424_every_command_in_four_categories() {
        let w = World::new(&["Bravo", "Alpha"], &[r"C:\Docs\note.txt"], &[]);
        let rows = w.rows();
        let cats: Vec<(Category, &str)> = rows.iter().map(|r| (r.category, r.name.as_str())).collect();
        assert_eq!(&cats[..3], &[(Category::System, "Alpha"), (Category::System, "Bravo"), (Category::UserItem, "note.txt")]);
        assert_eq!(rows.iter().filter(|r| r.category == Category::Named).count(), NAMED.len());
        assert_eq!(rows.iter().filter(|r| r.category == Category::Content).count(), CONTENT.len());
        assert_eq!(by_name(&rows, "Alpha").location.as_deref(), Some(r"C:\Apps\Alpha.exe"));
        assert_eq!(by_name(&rows, "note.txt").location.as_deref(), Some(r"C:\Docs\note.txt"));
        assert_eq!(by_name(&rows, "关机").location, None);
    }

    #[test]
    fn req_424_a_row_shows_aliases_hotkeys_pin_and_disabled() {
        let mut w = World::new(&["Alpha"], &[r"C:\gone.txt"], &[r"C:\gone.txt"]);
        let alpha = w.key_of("Alpha");
        w.user.add_alias(&alpha, "aa");
        w.user.add_alias(&alpha, "bb");
        w.user.pin(&alpha);
        w.reset();
        w.prefs.disabled_entries = DisabledEntries::new([alpha.clone()]).unwrap();
        let k = Hotkey { ctrl: true, alt: true, shift: false, win: false, virtual_key: 0x4B };
        w.prefs.command_hotkeys = CommandHotkeys::new(vec![CommandHotkey { hotkey: k, target: CommandTarget::new(alpha.clone()).unwrap() }]).unwrap();
        w.actions.disabled.insert(Builtin::Named(Named::ShutDown));
        let rows = w.rows();
        let a = by_name(&rows, "Alpha");
        assert_eq!(a.line1(), "Alpha　系统条目　已固定　已停用");
        assert_eq!(a.line2(), r"位置：C:\Apps\Alpha.exe　·　别名：aa、bb　·　快捷键：vk75");
        assert_eq!(a.details(), "名称：Alpha\n类别：系统条目　·　已固定、已停用\n位置：C:\\Apps\\Alpha.exe\n别名：aa、bb\n快捷键：vk75");
        assert_eq!(by_name(&rows, "关机").details(), "名称：关机\n类别：命名动作　·　已停用");
        assert_eq!(by_name(&rows, "gone.txt").line1(), "gone.txt　自添条目　已失效");
        assert!(by_name(&rows, "关机").disabled);
        assert_eq!(by_name(&rows, "关机").line2(), "");
        assert_eq!(broken_items(&rows), vec![EntryKey::for_user_item(r"C:\gone.txt")]);
    }

    #[test]
    fn req_424_filter_by_category_and_by_name() {
        let mut w = World::new(&["Alpha", "Bravo"], &[r"C:\Docs\note.txt"], &[]);
        let bravo = w.key_of("Bravo");
        w.user.add_alias(&bravo, "browser");
        w.reset();
        let rows = w.rows();
        let mut m = Matcher::new();
        let names = |ix: Vec<usize>| ix.into_iter().map(|i| rows[i].name.clone()).collect::<Vec<_>>();
        assert_eq!(names(filter(&rows, Some(Category::System), "", &mut m)), ["Alpha", "Bravo"]);
        assert_eq!(names(filter(&rows, Some(Category::UserItem), "  ", &mut m)), ["note.txt"]);
        assert_eq!(names(filter(&rows, None, "browser", &mut m)), ["Bravo"], "an alias finds its entry");
        assert_eq!(names(filter(&rows, None, "ＡＬＰ", &mut m)), ["Alpha"], "REQ-41 folding");
        assert_eq!(names(filter(&rows, Some(Category::Named), "guanji", &mut m)), ["关机"], "01's readings");
        assert_eq!(names(filter(&rows, Some(Category::Named), "Shutdown", &mut m)), ["关机"], "every lookup name");
        assert_eq!(names(filter(&rows, Some(Category::Content), "Open URL", &mut m)), ["打开网址"]);
        assert!(filter(&rows, Some(Category::Content), "Alpha", &mut m).is_empty());
        assert_eq!(filter(&rows, None, "", &mut m).len(), rows.len());
    }

    #[test]
    fn localized_system_settings_and_finaltools_are_both_searchable() {
        let mut w = World::new(&["设置", "calc"], &[], &[]);
        w.apps[0].target = RawTarget::Packaged { app_id: "Windows.ImmersiveControlPanel_123!App".into() };
        w.reset();
        let rows = w.rows();
        for q in ["setting", "設定"] {
            let found = filter(&rows, None, q, &mut Matcher::new());
            let names: Vec<_> = found.iter().map(|&i| rows[i].name.as_str()).collect();
            assert!(names.contains(&"设置") && names.contains(&"FinalTools 设置"));
        }
        assert!(filter(&rows, Some(Category::System), "计算器", &mut Matcher::new()).is_empty());
        assert_eq!(text::NO_DISABLE_SETTINGS, "「FinalTools 设置」不能停用。");
    }

    #[test]
    fn req_425_what_each_row_allows() {
        let w = World::new(&["Alpha"], &[r"C:\x.txt"], &[]);
        let rows = w.rows();
        let settings = by_name(&rows, "FinalTools 设置");
        assert_eq!(settings.allows(Op::Disable), Err(text::NO_DISABLE_SETTINGS), "K-420, SAFE-401");
        assert_eq!(settings.allows(Op::Pin), Ok(()));
        let url = by_name(&rows, "打开网址");
        assert_eq!(url.allows(Op::Pin), Err(text::NO_PIN));
        assert_eq!(url.allows(Op::Alias), Err(text::NO_ALIAS));
        assert_eq!(url.allows(Op::Disable), Ok(()));
        assert_eq!(by_name(&rows, "关机").allows(Op::Alias), Err(text::NO_ALIAS));
        assert_eq!(by_name(&rows, "关机").allows(Op::Disable), Ok(()));
        assert_eq!(by_name(&rows, "Alpha").allows(Op::Remove), Err(text::NO_REMOVE));
        assert_eq!(by_name(&rows, "Alpha").allows(Op::Alias), Ok(()));
        assert_eq!(by_name(&rows, "x.txt").allows(Op::Remove), Ok(()));
        assert_eq!(by_name(&rows, "关机").id.key(), Some(EntryKey::for_named(Named::ShutDown)));
        assert_eq!(url.id.key(), None);
        assert_eq!(url.id.builtin(), Some(Builtin::Content(ContentKind::OpenUrl)));
    }

    #[test]
    fn req_427_aliases_with_their_entries_and_lost_ones() {
        let mut w = World::new(&["Alpha"], &[], &[]);
        let alpha = w.key_of("Alpha");
        w.user.add_alias(&alpha, "zz");
        w.user.add_alias(&EntryKey::new("lnk|gone"), "old");
        let rows = alias_rows(&w.set, &w.user, true);
        assert_eq!(rows.iter().map(AliasRow::line).collect::<Vec<_>>(), ["zz　→　Alpha", "old　→　gone（已失效）"]);
        let loading = alias_rows(&w.set, &w.user, false);
        assert!(!loading[1].lost, "not lost before the catalog is read whole");
        assert_eq!(loading[1].line(), "old　→　（条目读取中）");
        assert_eq!(alias_refusal(&AliasError::Same("Web".into())), "与这个条目已有的别名「Web」相同。");
        assert_eq!(alias_refusal(&AliasError::Empty), "别名不能为空。");
    }

    #[test]
    fn texts() {
        assert_eq!(text::added(2, 0), "已添加 2 个条目。");
        assert_eq!(text::added(1, 1), "已添加 1 个条目，1 个已经存在。");
        assert_eq!(text::exists("a.txt"), "「a.txt」已经在自添条目里。");
        assert_eq!(text::confirm_remove_broken(3), "移除全部 3 个已失效的自添条目？它们的别名、固定与使用历史会一并删除。");
        assert_eq!(FILTERS.map(filter_title), ["全部", "系统条目", "自添条目", "命名动作", "内容动作"]);
        assert_eq!(text::unreadable(2), "2 个所选项目没有文件路径，未添加。");
        assert_eq!(text::unknown_paths(1), "有 1 个条目无法确认是否仍然失效，未移除任何条目。");
    }

    /// REQ-425's 绑定快捷键: offered for entries, user items and named actions, a disabled one included; never for a
    /// content action.
    #[test]
    fn every_command_but_a_content_action_can_be_bound() {
        let mut w = World::new(&["Alpha"], &[r"C:\x.txt"], &[]);
        w.prefs.disabled_entries = DisabledEntries::new([w.key_of("Alpha")]).unwrap();
        let rows = w.rows();
        assert!(by_name(&rows, "Alpha").disabled);
        for r in &rows {
            let expected = if r.category == Category::Content { Err(text::NO_BIND) } else { Ok(()) };
            assert_eq!(r.allows(Op::Bind), expected, "{}", r.name);
        }
        assert!(rows.iter().any(|r| r.category == Category::Content), "a content action is listed");
        assert!(rows.iter().any(|r| r.category == Category::Named), "a named action is listed");
        assert_eq!((text::BIND, text::NO_BIND), ("绑定快捷键", "内容动作不能绑定快捷键。"));
    }

}
