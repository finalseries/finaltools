//! Nothing that depends only on the name is rebuilt for a query: matching a name that does not match
//! allocates nothing. The only test in its binary, so the counting allocator sees no other test's work.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

use ft_launcher_core::matcher::Matcher;
use ft_launcher_core::name::IndexedName;
use ft_launcher_core::text::Query;

struct Counting;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

// SAFETY: forwards every call to the system allocator unchanged; only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller's layout, passed on.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: a pointer this allocator returned, with its layout.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: a pointer this allocator returned, with its layout.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn a_name_that_does_not_match_costs_no_allocation() {
    let names: Vec<IndexedName> = (0..3000)
        .map(|i| match i % 3 {
            0 => IndexedName::new(&format!("CodeBlocks{}2022·绿色工具", i % 10)),
            1 => IndexedName::new("绿色·工具 Pro 版本"),
            _ => IndexedName::new("Visual Studio Code 编辑器 2022"),
        })
        .collect();
    // Misses at the first character, and misses after following a name for a while.
    let queries: Vec<Query> = ["z", "cbx", "lvsx", "vscx", "lvsegongjux"].iter().map(|q| Query::parse(q).unwrap()).collect();
    let mut m = Matcher::new();
    // The matcher's own scratch space grows on first use; it is reused afterwards.
    for q in &queries {
        for n in &names {
            m.match_name(q, n);
        }
    }
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    let mut hits = 0;
    for q in &queries {
        for n in &names {
            hits += usize::from(m.match_name(q, n).is_some());
        }
    }
    let allocations = ALLOCATIONS.load(Ordering::Relaxed) - before;
    assert_eq!(hits, 0, "every query misses every name");
    assert_eq!(allocations, 0, "{allocations} allocations for {} misses", queries.len() * names.len());
}
