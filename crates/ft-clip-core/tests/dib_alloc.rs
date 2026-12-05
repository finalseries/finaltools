//! REQ-240, REQ-247: the bitmap reader and the record decoder allocate nothing sized by a field they have not
//! checked against the bytes they were given. An allocator that records the largest single request made on this
//! test's thread proves it. This file holds one test, so no other test shares the counter.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use ft_clip_core::dib::{peek, read, BI_RGB};
use ft_clip_core::settings::MB;
use ft_clip_core::store::record::{Record, RecordKind};

struct Counting;

thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static LARGEST: Cell<usize> = const { Cell::new(0) };
}

fn note(size: usize) {
    let _ = ARMED.try_with(|armed| {
        if armed.get() {
            let _ = LARGEST.try_with(|l| l.set(l.get().max(size)));
        }
    });
}

// SAFETY: every call is passed to the system allocator unchanged; the wrapper only records sizes in
// thread-local cells that need no allocation.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note(new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// The largest single allocation `f` makes.
fn largest(f: impl FnOnce()) -> usize {
    LARGEST.with(|l| l.set(0));
    ARMED.with(|a| a.set(true));
    f();
    ARMED.with(|a| a.set(false));
    LARGEST.with(|l| l.get())
}

fn header(w: i32, h: i32, bpp: u16) -> Vec<u8> {
    let mut b = vec![0u8; 40];
    b[0..4].copy_from_slice(&40u32.to_le_bytes());
    b[4..8].copy_from_slice(&w.to_le_bytes());
    b[8..12].copy_from_slice(&h.to_le_bytes());
    b[12..14].copy_from_slice(&1u16.to_le_bytes());
    b[14..16].copy_from_slice(&bpp.to_le_bytes());
    b[16..20].copy_from_slice(&BI_RGB.to_le_bytes());
    b
}

#[test]
fn req_240_allocations_are_bounded_by_checked_sizes() {
    // Headers that claim up to 2^62 pixels over a few bytes: refused with no allocation at all.
    for (w, h, bpp) in [(i32::MAX, i32::MAX, 32), (i32::MAX, i32::MIN, 1), (65_536, 65_536, 24), (1 << 20, 1 << 10, 8)] {
        let mut b = header(w, h, bpp);
        b.extend_from_slice(&[0; 4096]);
        assert_eq!(largest(|| assert!(peek(&b).is_err())), 0);
        assert_eq!(largest(|| assert!(read(&b, u64::MAX).is_err())), 0);
    }
    // Rows that are present but over the limit: refused before the picture is allocated.
    let mut b = header(1024, 1024, 1);
    b.extend_from_slice(&[0; 8]);
    b.extend_from_slice(&[0; 128 * 1024]);
    assert_eq!(largest(|| assert!(read(&b, MB).is_err())), 0);
    // Within the limit: the one allocation is the picture, 4 bytes a pixel.
    let got = largest(|| assert!(read(&b, 4 * MB).is_ok()));
    assert_eq!(got, 4 * 1024 * 1024);

    // Record payloads whose counts claim more than the bytes hold allocate nothing for them.
    let mut payload = vec![0u8; 64];
    payload[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    for kind in [RecordKind::Pin, RecordKind::Source] {
        assert!(largest(|| assert!(Record::decode(kind, 0, &payload).is_err())) <= payload.len());
    }
    let mut remove = vec![1u8];
    remove.extend_from_slice(&u32::MAX.to_le_bytes());
    remove.extend_from_slice(&[0; 64]);
    assert_eq!(largest(|| assert!(Record::decode(RecordKind::Remove, 0, &remove).is_err())), 0);
}
