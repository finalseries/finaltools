//! The index and the installed plug-ins put together: what the store page lists for a search, what each row's
//! mark says, and which installed plug-in the index has a newer version of.

use ft_plugin_core::manifest::{Files, Plugin};
use ft_plugin_core::version::Version;

use crate::index::Entry;

/// Where a listed plug-in stands against what is installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Not installed; this build can install it.
    Available,
    /// Not installed, and built for another host API.
    NeedsNewerHost,
    /// Installed at the index's version (or a newer one).
    Installed(Version),
    /// Installed at an older version than the index offers.
    Updatable { installed: Version },
    /// Its folder is there and does not load, so it has no version; this build can install the entry over it.
    Broken,
}

/// One row of the store page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing<'a> {
    pub entry: &'a Entry,
    pub standing: Standing,
}

/// Short names and inferred terms use launcher matching. Keep prose searches linear.
pub fn found(entry: &Entry, query: &str) -> bool {
    use ft_common::{
        concepts::{plugin_phrases, plugin_synonyms},
        han::simplify,
        matcher::Matcher,
        name::IndexedName,
        text::Query,
    };

    let needle = simplify(query.trim()).to_lowercase();
    let Some(q) = Query::parse(&needle) else { return true };
    let mut matcher = Matcher::new();
    let mut hit = |s: &str| matcher.match_name(&q, &IndexedName::new(&simplify(s))).is_some();
    if hit(&entry.id)
        || hit(&entry.name)
        || entry.keywords.iter().any(|k| hit(k))
        || simplify(&entry.author).to_lowercase().contains(&needle)
        || simplify(&entry.description).to_lowercase().contains(&needle)
    {
        return true;
    }
    let terms = plugin_synonyms(&entry.id, &entry.name, &entry.keywords, &entry.description);
    terms.iter().chain(plugin_phrases(&terms)).any(|term| hit(term))
}

fn standing(entry: &Entry, installed: &[Plugin], broken: &[&str]) -> Standing {
    if broken.contains(&entry.id.as_str()) {
        return if entry.runnable() { Standing::Broken } else { Standing::NeedsNewerHost };
    }
    match installed.iter().find(|p| p.id == entry.id) {
        Some(p) if p.version < entry.version && entry.runnable() => Standing::Updatable { installed: p.version },
        Some(p) => Standing::Installed(p.version),
        None if entry.runnable() => Standing::Available,
        None => Standing::NeedsNewerHost,
    }
}

/// The index's plug-ins found by `query`, in the index's order, each with its standing against the installed
/// plug-ins that load and the ids of folders that do not.
pub fn listings<'a>(index: &'a [Entry], installed: &[Plugin], broken: &[&str], query: &str) -> Vec<Listing<'a>> {
    index.iter().filter(|e| found(e, query)).map(|e| Listing { entry: e, standing: standing(e, installed, broken) }).collect()
}

/// What a version asks for beyond what the installed one has: file access it did not have and hosts it did not list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Added {
    pub files: Files,
    /// In the entry's order.
    pub net: Vec<String>,
}

impl Added {
    pub fn is_empty(&self) -> bool {
        !self.files.read && !self.files.write && self.net.is_empty()
    }
}

/// The permissions `entry` asks for that the installed plug-in (with `files` and `net`) does not have; an update
/// that adds any is shown and confirmed before it is installed.
pub fn added_permissions(files: Files, net: &[String], entry: &Entry) -> Added {
    Added {
        files: Files { read: entry.files.read && !files.read, write: entry.files.write && !files.write },
        net: entry.net.iter().filter(|h| !net.contains(h)).cloned().collect(),
    }
}

/// The index entry that is a newer, runnable version of the installed plug-in `p`.
pub fn update_for<'a>(p: &Plugin, index: &'a [Entry]) -> Option<&'a Entry> {
    index.iter().find(|e| e.id == p.id && e.version > p.version && e.runnable())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{self, EntryFile};
    use ft_plugin_core::manifest::{self, Manifest};

    fn entries(list: &[(&str, &str, u32)]) -> Vec<Entry> {
        let plugins: Vec<EntryFile> = list
            .iter()
            .map(|(id, v, api)| {
                let mut e = crate::package::tests::entry_of(&Manifest { id: id.to_string(), name: format!("{id} tool"), version: v.to_string(), keywords: vec![id.to_string(), "工具".into()], ..crate::package::tests::manifest() }).to_file();
                e.api = *api;
                e
            })
            .collect();
        index::decode(&index::encode(&index::File { v: 1, generated: 0, plugins }), crate::RELEASES).unwrap().plugins
    }

    fn installed(list: &[(&str, &str)]) -> Vec<Plugin> {
        list.iter().map(|(id, v)| manifest::check(&Manifest { id: id.to_string(), version: v.to_string(), ..crate::package::tests::manifest() }).unwrap()).collect()
    }

    #[test]
    fn localized_compression_search() {
        let mut e = entries(&[("tinyimg", "1.0.0", 1)]).pop().unwrap();
        e.name = "图片压缩".into();
        for q in ["壓縮", "compress", "yasuo", "ys", "tpys", "圖片", "圖片壓縮", "nyim", "image compress"] {
            assert!(found(&e, q), "{q}");
        }
    }

    #[test]
    fn a_search_finds_by_id_name_author_description_or_keyword_without_case() {
        let idx = entries(&[("echo", "0.1.0", 1), ("unit-convert", "1.0.0", 1)]);
        let ids = |q: &str| listings(&idx, &[], &[], q).iter().map(|l| l.entry.id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids(""), ["echo", "unit-convert"]);
        assert_eq!(ids("  "), ["echo", "unit-convert"]);
        assert_eq!(ids("ECHO"), ["echo"]);
        assert_eq!(ids("convert tool"), ["unit-convert"]);
        assert_eq!(ids("finaltools"), ["echo", "unit-convert"], "the author");
        assert_eq!(ids("test plug"), ["echo", "unit-convert"], "the description");
        assert_eq!(ids("工具"), ["echo", "unit-convert"], "a keyword");
        assert_eq!(ids("zzz"), Vec::<&str>::new());
    }

    #[test]
    fn each_listing_stands_against_what_is_installed() {
        let idx = entries(&[("echo", "0.2.0", 1), ("unit-convert", "1.0.0", 1), ("future", "1.0.0", 2), ("same", "1.0.0", 1), ("ahead", "1.0.0", 1)]);
        let inst = installed(&[("echo", "0.1.0"), ("same", "1.0.0"), ("ahead", "2.0.0")]);
        let standings: Vec<Standing> = listings(&idx, &inst, &[], "").into_iter().map(|l| l.standing).collect();
        let v = |s: &str| Version::parse(s).unwrap();
        assert_eq!(standings, [Standing::Updatable { installed: v("0.1.0") }, Standing::Available, Standing::NeedsNewerHost, Standing::Installed(v("1.0.0")), Standing::Installed(v("2.0.0"))]);
        assert_eq!(update_for(&inst[0], &idx).map(|e| e.version), Some(v("0.2.0")));
        assert_eq!(update_for(&inst[1], &idx), None, "the same version");
        assert_eq!(update_for(&inst[2], &idx), None, "a newer one installed");
        // A newer version for another host API is not an update.
        let idx = entries(&[("echo", "0.3.0", 2)]);
        assert_eq!(update_for(&inst[0], &idx), None);
        assert_eq!(listings(&idx, &inst, &[], "").remove(0).standing, Standing::Installed(v("0.1.0")));
    }

    #[test]
    fn a_folder_that_does_not_load_stands_apart_with_no_version() {
        let idx = entries(&[("echo", "0.2.0", 1), ("future", "1.0.0", 2)]);
        let standings: Vec<Standing> = listings(&idx, &[], &["echo", "future"], "").into_iter().map(|l| l.standing).collect();
        assert_eq!(standings, [Standing::Broken, Standing::NeedsNewerHost], "never an update from 0.0.0");
    }

    #[test]
    fn the_permissions_a_new_version_adds_are_what_the_installed_one_lacks() {
        use ft_plugin_core::manifest::{FileAccess, Permissions};
        let with = |files: Vec<FileAccess>, net: &[&str]| {
            let mut e = crate::package::tests::entry_of(&crate::package::tests::manifest()).to_file();
            e.permissions = Permissions { files, net: net.iter().map(|s| s.to_string()).collect() };
            index::decode(&index::encode(&index::File { v: 1, generated: 0, plugins: vec![e] }), crate::RELEASES).unwrap().plugins.remove(0)
        };
        let read = Files { read: true, write: false };
        let hosts = |h: &[&str]| h.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // The same: nothing added.
        let same = added_permissions(read, &hosts(&["a.com"]), &with(vec![FileAccess::Read], &["a.com"]));
        assert!(same.is_empty(), "{same:?}");
        // Fewer: nothing added.
        assert!(added_permissions(Files { read: true, write: true }, &hosts(&["a.com", "b.com"]), &with(vec![FileAccess::Read], &["b.com"])).is_empty());
        // Writing and a host added, in the entry's order.
        let added = added_permissions(read, &hosts(&["a.com"]), &with(vec![FileAccess::Read, FileAccess::Write], &["c.com", "a.com", "b.com"]));
        assert_eq!(added, Added { files: Files { read: false, write: true }, net: hosts(&["c.com", "b.com"]) });
        assert!(!added.is_empty());
        // From nothing at all.
        let added = added_permissions(Files::default(), &[], &with(vec![FileAccess::Read], &[]));
        assert_eq!(added, Added { files: read, net: vec![] });
    }
}
