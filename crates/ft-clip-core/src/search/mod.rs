//! Search of the history (REQ-265 to REQ-272) in bounded memory and time (plan 1.5).
//!
//! The matcher of `ft-common` is the only definition of a hit: an item hits when one of its search names
//! (REQ-267) matches Q under 01's section 2.5. No ranking is applied: hits keep the zone order (REQ-265), and of
//! a match only the characters to mark are used (REQ-270).
//!
//! Two paths give the same answer. The reference path ([`hit_ref`]) indexes every search name whole and asks
//! the matcher. The fast path ([`FastIndex`]) never indexes a long name whole: it searches the literal form in
//! the name's folded text ([`ft_common::name::flat`]) and runs the other forms on a head of the name, which
//! gives their answer on the whole name when it holds more units than Q has characters. The differential test
//! holds the two equal.

pub mod bench;
mod fast;
pub mod names;

pub use fast::{Caps, Cost, FastIndex, Found, NameSource};
pub use ft_common::text::Query;

use ft_common::matcher::Matcher;
use ft_common::name::IndexedName;

use crate::model::{ItemId, Kind};

/// REQ-269: the four type filters, in the order Tab steps through them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Filter {
    All,
    Text,
    Image,
    Files,
}

impl Filter {
    pub const ORDER: [Filter; 4] = [Filter::All, Filter::Text, Filter::Image, Filter::Files];

    pub fn admits(self, kind: Kind) -> bool {
        match self {
            Filter::All => true,
            Filter::Text => kind == Kind::Text,
            Filter::Image => kind == Kind::Image,
            Filter::Files => kind == Kind::Files,
        }
    }

    /// The next filter, from the last back to the first.
    pub fn next(self) -> Filter {
        let i = Filter::ORDER.iter().position(|f| *f == self).unwrap_or(0);
        Filter::ORDER[(i + 1) % 4]
    }

    pub fn prev(self) -> Filter {
        let i = Filter::ORDER.iter().position(|f| *f == self).unwrap_or(0);
        Filter::ORDER[(i + 3) % 4]
    }
}

/// One item as the search sees it, in the zone order of REQ-227.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: ItemId,
    pub kind: Kind,
    /// The search names of REQ-267, in path order ([`names::search_names`]).
    pub names: Vec<String>,
}

/// An item that hit: the first of its search names that matches, in path order (REQ-270), and the characters
/// of that name to mark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub name: usize,
    /// Character indices of the name, ascending.
    pub marks: Vec<u32>,
}

/// The characters to mark when `q` matches `name`: the first literal occurrence when the literal form hits
/// (REQ-42), else the characters the matcher's match used (01's REQ-51). `None` when `q` does not match.
pub fn marks_ref(q: &Query, name: &IndexedName, m: &mut Matcher) -> Option<Vec<u32>> {
    let found = m.match_name(q, name)?;
    Some(match name.flat.find(&*q.key) {
        Some(at) => {
            let first = name.flat[..at].chars().count();
            let mut marks = name.flat_src[first..first + q.chars.len()].to_vec();
            marks.dedup();
            marks
        }
        None => found.highlights,
    })
}

/// The reference path: every search name indexed whole (REQ-266).
pub fn hit_ref(q: &Query, names: &[String], m: &mut Matcher) -> Option<Hit> {
    names.iter().enumerate().find_map(|(k, n)| marks_ref(q, &IndexedName::new(n), m).map(|marks| Hit { name: k, marks }))
}

/// The reference search: the items `filter` admits that hit `q`, in their given order; every one of them when
/// `q` is `None`, the empty query (REQ-265, REQ-269).
pub fn search_ref(q: Option<&Query>, filter: Filter, items: &[Item], m: &mut Matcher) -> Vec<(ItemId, Option<Hit>)> {
    items
        .iter()
        .filter(|it| filter.admits(it.kind))
        .filter_map(|it| match q {
            None => Some((it.id, None)),
            Some(q) => hit_ref(q, &it.names, m).map(|h| (it.id, Some(h))),
        })
        .collect()
}
