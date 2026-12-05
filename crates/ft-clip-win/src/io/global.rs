//! Global memory blocks, the currency of the clipboard: read in place while the clipboard is open, or made
//! before it is opened and handed over by `SetClipboardData`.

use std::marker::PhantomData;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};

/// The bytes of a clipboard block, locked for as long as this lives. Valid only while the clipboard stays open,
/// which the borrow of `'open` stands for.
pub(crate) struct Locked<'open> {
    h: HGLOBAL,
    ptr: *const u8,
    len: usize,
    _open: PhantomData<&'open ()>,
}

impl<'open> Locked<'open> {
    /// Locks the block behind a handle `GetClipboardData` returned; `None` for a null handle or a failed lock.
    ///
    /// # Safety
    /// `h` must be a global memory handle the open clipboard holds, and the clipboard must stay open for `'open`.
    pub(crate) unsafe fn new(h: HANDLE) -> Option<Locked<'open>> {
        if h.is_invalid() {
            return None;
        }
        let h = HGLOBAL(h.0);
        // SAFETY: `h` is a clipboard block (the caller's guarantee); locking a movable block is how it is read.
        let (len, ptr) = unsafe { (GlobalSize(h), GlobalLock(h)) };
        if ptr.is_null() {
            return None;
        }
        Some(Locked { h, ptr: ptr as *const u8, len, _open: PhantomData })
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        // SAFETY: the block is locked, `len` is its size, and it outlives `self`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    /// The block as UTF-16 code units, up to the first NUL or the end of the block.
    pub(crate) fn units_to_nul(&self) -> &[u16] {
        let all: &[u16] = if self.ptr.align_offset(2) == 0 {
            // SAFETY: aligned for `u16`, inside the locked block of `len` bytes.
            unsafe { std::slice::from_raw_parts(self.ptr as *const u16, self.len / 2) }
        } else {
            &[]
        };
        let end = all.iter().position(|&u| u == 0).unwrap_or(all.len());
        &all[..end]
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: balances the `GlobalLock` of `new`. A zero result only says the lock count reached zero.
        let _ = unsafe { GlobalUnlock(self.h) };
    }
}

/// A block this program made and has not handed over yet; freed when dropped.
pub(crate) struct Block(HGLOBAL);

// SAFETY: a movable global block is not tied to a thread; it is created on one thread and handed over on the
// clipboard thread.
unsafe impl Send for Block {}

impl Block {
    /// A movable block holding `bytes`; `None` when it cannot be allocated.
    pub(crate) fn new(bytes: &[u8]) -> Option<Block> {
        // SAFETY: plain allocation; the block is filled below while locked, then unlocked.
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).ok()?;
            let block = Block(h);
            let p = GlobalLock(h) as *mut u8;
            if p.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(h);
            Some(block)
        }
    }

    /// The handle, for `SetClipboardData`; the block stays owned until [`Block::given`].
    pub(crate) fn handle(&self) -> HANDLE {
        HANDLE(self.0 .0)
    }

    /// The clipboard took the block: it is no longer freed here.
    pub(crate) fn given(self) {
        std::mem::forget(self);
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: the block is still this program's (not handed over), so freeing it once here is right.
        let _ = unsafe { GlobalFree(Some(self.0)) };
    }
}
