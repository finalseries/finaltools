//! Test builds only: where this process's private bytes are, written to a file on request (the measurement
//! harness sends `WM_MEMPROBE`). It reads the process from inside: the heaps (`HeapSummary`, and `HeapWalk` for
//! the address ranges each heap owns), every region of the address space (`VirtualQuery`), the threads
//! (a tool-help snapshot) and the loaded modules.
//!
//! What counts toward private bytes: committed private regions, and the writable or copy-on-write pages of
//! mapped images. A private region belongs to a heap when its allocation is one the heap's walk reported; it is
//! a thread stack when its allocation holds a guard page; everything else is listed by allocation.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Memory::{
    GetProcessHeap, GetProcessHeaps, HeapLock, HeapSummary, HeapUnlock, HeapWalk, VirtualQuery, HEAP_SUMMARY, MEMORY_BASIC_INFORMATION, MEM_COMMIT,
    MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READWRITE, PAGE_WRITECOPY,
    PROCESS_HEAP_ENTRY,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, K32EnumProcessModules, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};

/// Sent by the measurement harness; the window writes the report and returns 1.
pub const WM_MEMPROBE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x30;

/// The test build's allocator: the system's, counting the bytes Rust code holds, so the report can tell this
/// program's own allocations from those of the system's components in the same heap.
pub struct Counting;

static RUST_LIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

// SAFETY: every call is passed on to the system allocator unchanged; only a counter is kept beside it.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        // SAFETY: the caller's contract is passed on.
        let p = unsafe { std::alloc::System.alloc(layout) };
        if !p.is_null() {
            RUST_LIVE.fetch_add(layout.size(), std::sync::atomic::Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        // SAFETY: as above.
        unsafe { std::alloc::System.dealloc(ptr, layout) };
        RUST_LIVE.fetch_sub(layout.size(), std::sync::atomic::Ordering::Relaxed);
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        // SAFETY: as above.
        let p = unsafe { std::alloc::System.alloc_zeroed(layout) };
        if !p.is_null() {
            RUST_LIVE.fetch_add(layout.size(), std::sync::atomic::Ordering::Relaxed);
        }
        p
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        // SAFETY: as above.
        let p = unsafe { std::alloc::System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            RUST_LIVE.fetch_sub(layout.size(), std::sync::atomic::Ordering::Relaxed);
            RUST_LIVE.fetch_add(new_size, std::sync::atomic::Ordering::Relaxed);
        }
        p
    }
}

const REGION: u16 = 1;
const BUSY: u16 = 4;

struct Heap {
    handle: usize,
    default: bool,
    summary: Option<(usize, usize, usize)>,
    busy: usize,
    blocks: usize,
    /// Allocation bases of the address ranges the heap's walk reported.
    allocations: BTreeSet<usize>,
    walked: bool,
    /// The default heap's busy blocks by size: count and bytes.
    sizes: BTreeMap<usize, (usize, usize)>,
}

fn allocation_of(p: usize) -> Option<usize> {
    let mut mbi = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: querying our own address space into our structure.
    let n = unsafe { VirtualQuery(Some(p as *const _), &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
    (n != 0).then_some(mbi.AllocationBase as usize)
}

fn heaps() -> Vec<Heap> {
    let mut handles = vec![HANDLE::default(); 256];
    // SAFETY: the buffer is ours and its length is passed.
    let n = unsafe { GetProcessHeaps(&mut handles) } as usize;
    handles.truncate(n.min(256));
    // SAFETY: a plain query.
    let default = unsafe { GetProcessHeap() }.map(|h| h.0 as usize).unwrap_or(0);
    let mut out = Vec::new();
    for h in handles {
        let mut heap = Heap {
            handle: h.0 as usize,
            default: h.0 as usize == default,
            summary: None,
            busy: 0,
            blocks: 0,
            allocations: BTreeSet::new(),
            walked: false,
            sizes: BTreeMap::new(),
        };
        let mut s = HEAP_SUMMARY { cb: std::mem::size_of::<HEAP_SUMMARY>() as u32, ..Default::default() };
        // SAFETY: a heap of this process and our structure.
        if unsafe { HeapSummary(h, 0, &mut s) }.as_bool() {
            heap.summary = Some((s.cbAllocated, s.cbCommitted, s.cbReserved));
        }
        // SAFETY: locking a heap of this process for the walk; unlocked below. Entries are only read.
        if unsafe { HeapLock(h) }.is_ok() {
            let mut e = PROCESS_HEAP_ENTRY::default();
            let mut regions: Vec<(usize, usize)> = Vec::new();
            let mut outside: Vec<usize> = Vec::new();
            while unsafe { HeapWalk(h, &mut e) }.is_ok() {
                let p = e.lpData as usize;
                if e.wFlags & REGION != 0 {
                    // SAFETY: the region member is the one set for a region entry.
                    let r = unsafe { e.Anonymous.Region };
                    regions.push((p, p + r.dwCommittedSize as usize + r.dwUnCommittedSize as usize));
                } else if e.wFlags & BUSY != 0 {
                    heap.busy += e.cbData as usize;
                    heap.blocks += 1;
                    if heap.default {
                        let n = e.cbData as usize;
                        // Blocks of 16 KB or more by exact size; smaller ones by power of two.
                        let key = if n >= 16 * 1024 { n } else { n.next_power_of_two() };
                        let slot = heap.sizes.entry(key).or_default();
                        slot.0 += 1;
                        slot.1 += n;
                    }
                    if !regions.iter().any(|&(a, b)| p >= a && p < b) {
                        outside.push(p);
                    }
                }
            }
            // SAFETY: unlocking what was locked above.
            let _ = unsafe { HeapUnlock(h) };
            heap.walked = true;
            for (a, _) in regions {
                heap.allocations.extend(allocation_of(a));
            }
            for p in outside {
                heap.allocations.extend(allocation_of(p));
            }
            heap.allocations.insert(heap.handle);
        }
        out.push(heap);
    }
    out
}

struct Region {
    allocation: usize,
    size: usize,
    committed: bool,
    kind: u32,
    protect: u32,
}

fn regions() -> Vec<Region> {
    let mut out = Vec::new();
    let mut p: usize = 0x10000;
    loop {
        let mut mbi = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: querying our own address space into our structure.
        let n = unsafe { VirtualQuery(Some(p as *const _), &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
        if n == 0 || mbi.RegionSize == 0 {
            break;
        }
        out.push(Region { allocation: mbi.AllocationBase as usize, size: mbi.RegionSize, committed: mbi.State == MEM_COMMIT, kind: mbi.Type.0, protect: mbi.Protect.0 });
        match (mbi.BaseAddress as usize).checked_add(mbi.RegionSize) {
            Some(next) if next > p => p = next,
            _ => break,
        }
    }
    out
}

fn module_name(base: usize) -> String {
    let mut buf = [0u16; 520];
    // SAFETY: the base of a mapped image is its module handle; the buffer is ours.
    let n = unsafe { GetModuleFileNameW(Some(HMODULE(base as *mut _)), &mut buf) } as usize;
    if n == 0 {
        format!("image@{base:#x}")
    } else {
        String::from_utf16_lossy(&buf[..n])
    }
}

/// This process's threads: id and description (the name a thread was given; empty when it has none).
fn threads() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    // SAFETY: a snapshot closed below; the entry is ours and sized.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else { return out };
        let me = GetCurrentProcessId();
        let mut te = THREADENTRY32 { dwSize: std::mem::size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut ok = Thread32First(snap, &mut te).is_ok();
        while ok {
            if te.th32OwnerProcessID == me {
                let d = description(te.th32ThreadID);
                out.push((te.th32ThreadID, format!("{}@{}", if d.is_empty() { "-" } else { &d }, start_of(te.th32ThreadID))));
            }
            ok = Thread32Next(snap, &mut te).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// Where a thread started: the module holding its start address and the offset in it (ntdll's
/// `NtQueryInformationThread` with `ThreadQuerySetWin32StartAddress`, looked up at run time).
fn start_of(tid: u32) -> String {
    use windows::core::s;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleExW, GetModuleHandleW, GetProcAddress, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT};
    use windows::Win32::System::Threading::{OpenThread, THREAD_QUERY_INFORMATION};
    type Query = unsafe extern "system" fn(HANDLE, u32, *mut core::ffi::c_void, u32, *mut u32) -> i32;
    // SAFETY: ntdll is always loaded; the function's signature is the documented one; the handle is closed here.
    unsafe {
        let Ok(ntdll) = GetModuleHandleW(windows::core::w!("ntdll.dll")) else { return String::new() };
        let Some(f) = GetProcAddress(ntdll, s!("NtQueryInformationThread")) else { return String::new() };
        let query: Query = std::mem::transmute(f);
        let Ok(h) = OpenThread(THREAD_QUERY_INFORMATION, false, tid) else { return String::new() };
        let mut start: usize = 0;
        let status = query(h, 9, &mut start as *mut usize as *mut _, std::mem::size_of::<usize>() as u32, std::ptr::null_mut());
        let _ = CloseHandle(h);
        if status != 0 || start == 0 {
            return String::new();
        }
        let mut m = HMODULE::default();
        if GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, windows::core::PCWSTR(start as *const u16), &mut m).is_err() {
            return format!("{start:#x}");
        }
        let mut buf = [0u16; 260];
        let n = GetModuleFileNameW(Some(m), &mut buf) as usize;
        let name = String::from_utf16_lossy(&buf[..n]);
        let base = name.rsplit('\\').next().unwrap_or(&name).to_string();
        format!("{base}+{:#x}", start - m.0 as usize)
    }
}

fn description(tid: u32) -> String {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::System::Threading::{GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
    // SAFETY: a handle opened and closed here; the description's memory is freed with LocalFree as documented.
    unsafe {
        let Ok(h) = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, tid) else { return String::new() };
        let d = GetThreadDescription(h);
        let _ = CloseHandle(h);
        match d {
            Ok(p) => {
                let s = p.to_string().unwrap_or_default();
                let _ = LocalFree(Some(HLOCAL(p.0 as _)));
                s
            }
            Err(_) => String::new(),
        }
    }
}

fn modules() -> Vec<String> {
    let mut mods = vec![HMODULE::default(); 1024];
    let mut needed = 0u32;
    // SAFETY: our own process and buffer, its size passed in bytes.
    let ok = unsafe { K32EnumProcessModules(GetCurrentProcess(), mods.as_mut_ptr(), (mods.len() * std::mem::size_of::<HMODULE>()) as u32, &mut needed) }.as_bool();
    if !ok {
        return Vec::new();
    }
    mods.truncate((needed as usize / std::mem::size_of::<HMODULE>()).min(1024));
    mods.into_iter().map(|m| module_name(m.0 as usize)).collect()
}

fn private_usage() -> usize {
    let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    // SAFETY: our own process and structure, sized in `cb`.
    let _ = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb) };
    c.PrivateUsage
}

/// The report, as `key value...` lines.
pub fn report() -> String {
    let before = private_usage();
    let heaps = heaps();
    let regions = regions();
    let threads = threads();
    let modules = modules();
    let after = private_usage();

    let writable = [PAGE_READWRITE.0, PAGE_WRITECOPY.0, PAGE_EXECUTE_READWRITE.0, PAGE_EXECUTE_WRITECOPY.0];
    let stacks: BTreeSet<usize> = regions.iter().filter(|r| r.kind == MEM_PRIVATE.0 && r.protect & PAGE_GUARD.0 != 0).map(|r| r.allocation).collect();
    let heap_of: BTreeMap<usize, usize> = heaps.iter().flat_map(|h| h.allocations.iter().map(move |&a| (a, h.handle))).collect();
    let mut heap_commit: BTreeMap<usize, usize> = BTreeMap::new();
    let mut stack_commit: BTreeMap<usize, usize> = BTreeMap::new();
    let mut other: BTreeMap<usize, usize> = BTreeMap::new();
    let mut other_protect: BTreeMap<usize, BTreeSet<u32>> = BTreeMap::new();
    let mut images: BTreeMap<usize, usize> = BTreeMap::new();
    let mut mapped = 0usize;
    for r in regions.iter().filter(|r| r.committed) {
        if r.kind == MEM_PRIVATE.0 {
            if let Some(&h) = heap_of.get(&r.allocation) {
                *heap_commit.entry(h).or_default() += r.size;
            } else if stacks.contains(&r.allocation) {
                *stack_commit.entry(r.allocation).or_default() += r.size;
            } else {
                *other.entry(r.allocation).or_default() += r.size;
                other_protect.entry(r.allocation).or_default().insert(r.protect);
            }
        } else if r.kind == MEM_IMAGE.0 {
            if writable.contains(&(r.protect & 0xFF)) {
                *images.entry(r.allocation).or_default() += r.size;
            } else {
                images.entry(r.allocation).or_default();
            }
        } else if r.kind == MEM_MAPPED.0 {
            mapped += r.size;
        }
    }

    let mut s = String::new();
    let _ = writeln!(s, "private {before} {after}");
    let _ = writeln!(s, "threads {}", threads.len());
    for (tid, name) in &threads {
        let _ = writeln!(s, "thread {tid} {}", if name.is_empty() { "-" } else { name });
    }
    let _ = writeln!(s, "rust_live {}", RUST_LIVE.load(std::sync::atomic::Ordering::Relaxed));
    for h in heaps.iter().filter(|h| h.default) {
        for (size, (count, bytes)) in &h.sizes {
            let _ = writeln!(s, "hblock {size} {count} {bytes}");
        }
    }
    for h in &heaps {
        let (alloc, commit, reserve) = h.summary.unwrap_or((0, 0, 0));
        let _ = writeln!(
            s,
            "heap {:#x} default={} walked={} summary_allocated={alloc} summary_committed={commit} summary_reserved={reserve} busy={} blocks={} committed_regions={}",
            h.handle,
            u8::from(h.default),
            u8::from(h.walked),
            h.busy,
            h.blocks,
            heap_commit.get(&h.handle).copied().unwrap_or(0)
        );
    }
    for (base, size) in &stack_commit {
        let _ = writeln!(s, "stack {base:#x} {size}");
    }
    for (base, size) in &other {
        let protect: Vec<String> = other_protect.get(base).map(|p| p.iter().map(|x| format!("{x:#x}")).collect()).unwrap_or_default();
        let _ = writeln!(s, "other {base:#x} {size} {}", protect.join(","));
    }
    for (base, size) in &images {
        let _ = writeln!(s, "image {size} {}", module_name(*base));
    }
    let _ = writeln!(s, "mapped {mapped}");
    for m in &modules {
        let _ = writeln!(s, "module {m}");
    }
    s
}

/// Writes the report to `path`.
pub fn write(path: &Path) {
    let r = report();
    let _ = std::fs::write(path, r);
}
