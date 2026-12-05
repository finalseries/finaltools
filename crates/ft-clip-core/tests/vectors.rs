//! One test per vector of groups CK, CS, CD, CL, CG, CT and CR of chapter 4, named by its id, testing the
//! part of the vector the core decides. Expected zones and outcomes are read from the spec's tables.

mod common;

use common::*;
use ft_clip_core::capture::{Decision, Skip, CAN_INCLUDE_IN_HISTORY};
use ft_clip_core::content::{Alpha, Content, ImageBody, PathKind};
use ft_clip_core::dib::{self, DibError, Form, BI_RGB};
use ft_clip_core::history::{Op, Refusal, Written};
use ft_clip_core::settings::ClipSettings;
use ft_clip_core::model::{Kind, Measure, SourceId, Time, Zone};
use ft_clip_core::store::blob::Listed;
use ft_clip_core::store::frame::{LogHead, Sync};
use ft_clip_core::store::ledger::record_frame;
use ft_clip_core::store::load::load;
use ft_clip_core::store::record::{Cause, Record};

use PathKind::{File, Folder, Unknown};

macro_rules! vectors {
    ($($name:ident $body:block)*) => {
        $( #[test] fn $name() $body )*
        /// The ids tested above.
        const TESTED: &[&str] = &[$(stringify!($name)),*];
    };
}

fn added(d: Decision) -> bool {
    matches!(d, Decision::Added(_))
}

// ---- 4.1 ----------------------------------------------------------------------------------------------------

/// The kind of item the 期望 cell names, or `None` for 不收录 and 不产生历史项.
fn ck_expected(id: &str) -> Option<Kind> {
    let e = row(id)[2];
    [("文本项", Kind::Text), ("图片项", Kind::Image), ("文件项", Kind::Files)]
        .into_iter()
        .find(|(word, _)| e.starts_with(word))
        .map(|(_, k)| k)
        .or_else(|| {
            assert!(e.starts_with("不收录") || e.starts_with("不产生历史项"), "{id}: {e}");
            None
        })
}

/// One copy into an empty history, checked against the 期望 cell.
fn ck(id: &str, clip: FakeClip) -> H {
    let mut h = H::new();
    let d = h.copy(id, &clip);
    match ck_expected(id) {
        Some(kind) => {
            assert!(added(d), "{id}: {d:?}");
            assert_eq!(h.entry(id).unwrap().kind(), kind, "{id}");
            assert_eq!(h.readouts().total, 1, "{id}");
        }
        None => {
            assert!(matches!(d, Decision::Skipped(_)), "{id}: {d:?}");
            assert_eq!(h.readouts().total, 0, "{id}");
            assert!(h.store.log.is_empty(), "{id}");
        }
    }
    h
}

const REPORT: &str = r"D:\资料\报告 2026.txt";

/// A standard bitmap of `w` × `h` pixels at 32 bits under a 124-byte header (`CF_DIBV5`) with `BI_RGB`, the
/// standard colour masks and `alpha_mask`, rows bottom-up, each pixel's fourth byte `fourth`. `w` × `h` may be 0.
fn dib_v5(w: i32, h: i32, alpha_mask: u32, fourth: u8) -> Vec<u8> {
    let mut b = vec![0u8; 124];
    let put = |b: &mut Vec<u8>, at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
    put(&mut b, 0, &124u32.to_le_bytes());
    put(&mut b, 4, &w.to_le_bytes());
    put(&mut b, 8, &h.to_le_bytes());
    put(&mut b, 12, &1u16.to_le_bytes());
    put(&mut b, 14, &32u16.to_le_bytes());
    put(&mut b, 16, &BI_RGB.to_le_bytes());
    for (i, m) in [0x00FF_0000u32, 0x0000_FF00, 0x0000_00FF, alpha_mask].iter().enumerate() {
        put(&mut b, 40 + 4 * i, &m.to_le_bytes());
    }
    for i in 0..(w.max(0) * h.unsigned_abs() as i32) as usize {
        b.extend_from_slice(&[i as u8, (i * 3) as u8, (i * 7) as u8, fourth]);
    }
    b
}

/// CK-19, CK-20: a standard bitmap whose header gives a side of 0, and nothing else, is not collected; the
/// reader gives no picture for it, and with text beside it the text decides (REQ-217).
fn ck_zero_side(id: &str) {
    let cell = row(id)[1];
    let w = number_after(cell, "宽为") as u32;
    let hh = number_after(cell, "高为") as u32;
    assert!(w == 0 || hh == 0, "{id}: {cell}");
    let clip = FakeClip::new().bitmap(w, hh);
    let mut h = ck(id, clip.clone());
    assert_eq!(h.copy("again", &clip), Decision::Skipped(Skip::Unsupported), "{id}");
    assert_eq!(h.zones(), (vec![], vec![]), "{id}: no item, no placeholder");
    assert_eq!(dib::peek(&dib_v5(w as i32, hh as i32, 0, 0)), Err(DibError::Empty), "{id}");
    // The other content decides as if no bitmap were there.
    assert!(added(h.copy("text", &clip.clone().text("x"))), "{id}");
    assert_eq!(h.entry("text").unwrap().kind(), Kind::Text, "{id}");
    assert_eq!(h.copy("blank", &clip.clone().text("  ")), Decision::Skipped(Skip::Blank), "{id}");
    assert_eq!(h.readouts().image, 0, "{id}");
}

// ---- 4.2 ----------------------------------------------------------------------------------------------------

/// The data a format is given by the text after its name in a 附带的格式 cell.
fn format_data(after: &str) -> Option<Vec<u8>> {
    Some(if after.contains("= 0") {
        vec![0, 0, 0, 0]
    } else if after.contains("= 1") {
        vec![1, 0, 0, 0]
    } else if after.contains("数据长度为 0") || after.contains("数据为空") {
        Vec::new()
    } else {
        b"any".to_vec()
    })
}

/// A row of 4.2 as written: the main content, the formats with their data, and the expectation.
fn cs(id: &str) {
    let c = row(id);
    let main = c[1];
    let mut clip = if main.starts_with("文本") {
        FakeClip::new().text(&code_spans(main)[0])
    } else {
        assert!(main.starts_with("位图"), "{id}: {main}");
        let (w, h) = dims(main);
        FakeClip::new().image(picture(7, w, h))
    };
    let parts: Vec<&str> = c[2].split('`').collect();
    for i in (1..parts.len()).step_by(2) {
        clip = clip.format(parts[i], format_data(parts.get(i + 1).copied().unwrap_or("")));
    }
    let mut h = H::new();
    let d = h.copy(id, &clip);
    if c[3].starts_with("不收录") {
        assert_eq!(d, Decision::Skipped(Skip::Sensitive), "{id}");
        // Nothing past the format names was read, nothing reached the store, the readouts are unchanged.
        assert_eq!(clip.reads.get(), 0, "{id}");
        assert!(h.store.log.is_empty() && h.store.bodies.is_empty(), "{id}");
        assert_eq!(h.readouts(), Default::default(), "{id}");
    } else {
        assert!(c[3].starts_with("收录"), "{id}: {}", c[3]);
        assert!(added(d), "{id}: {d:?}");
    }
}

// ---- 4.3 to 4.5, 4.10: sequences ----------------------------------------------------------------------------

/// Runs a sequence table step by step: after each step the zones must be the table's. Stops after `last`.
struct Steps {
    want: (Vec<String>, Vec<String>),
    last: &'static str,
}

impl Steps {
    fn new(last: &'static str) -> Steps {
        Steps { want: (Vec::new(), Vec::new()), last }
    }

    /// Checks step `id`; true when it is the last one to run.
    fn check(&mut self, h: &mut H, id: &str) -> bool {
        self.want = zones_at(id, &self.want);
        assert_eq!(h.zones(), self.want, "{id}");
        id == self.last
    }
}

fn tick(h: &mut H) {
    h.now = h.now.plus(1_000);
}

fn cd_sequence(last: &'static str) {
    let mut s = Steps::new(last);
    let mut h = H::new();
    for t in ["alpha", "beta", "gamma"] {
        assert!(added(h.copy_text(t)));
        tick(&mut h);
    }
    if s.check(&mut h, "CD-01") {
        return;
    }
    assert_eq!(h.copy_text("alpha"), Decision::Refreshed(h.id("alpha")));
    assert_eq!(h.readouts().total, 3);
    tick(&mut h);
    if s.check(&mut h, "CD-02") {
        return;
    }
    assert!(added(h.copy_text("Alpha")));
    tick(&mut h);
    if s.check(&mut h, "CD-03") {
        return;
    }
    assert!(added(h.copy_text("alpha↵")));
    tick(&mut h);
    if s.check(&mut h, "CD-04") {
        return;
    }
    h.pin("beta").unwrap();
    tick(&mut h);
    if s.check(&mut h, "CD-05") {
        return;
    }
    let other = SourceId(2);
    let d = h.copy("beta", &FakeClip::new().text("beta").source(other));
    assert_eq!(d, Decision::Refreshed(h.id("beta")));
    let beta = h.entry("beta").unwrap();
    assert_eq!((beta.source(), beta.last_used()), (other, h.now), "CD-06");
    tick(&mut h);
    if s.check(&mut h, "CD-06") {
        return;
    }
    for _ in 0..2 {
        h.take("gamma").unwrap();
        tick(&mut h);
        s.want = zones_at("CD-07", &s.want);
        assert_eq!(h.zones(), s.want, "CD-07");
        assert_eq!(h.readouts().total, 5, "CD-07");
    }
    if "CD-07" == last {
        return;
    }
    h.take("beta").unwrap();
    assert_eq!(h.entry("beta").unwrap().last_used(), h.now, "CD-08");
    assert_eq!(h.readouts().total, 5, "CD-08");
    s.check(&mut h, "CD-08");
}

fn cl_sequence(last: &'static str) {
    let mut s = Steps::new(last);
    let mut h = H::set_up(|s| s.max_items = 3);
    for t in ["T1", "T2", "T3", "T4"] {
        h.copy_text(t);
        tick(&mut h);
    }
    if s.check(&mut h, "CL-01") {
        return;
    }
    h.pin("T2").unwrap();
    for t in ["T5", "T6"] {
        h.copy_text(t);
        tick(&mut h);
    }
    if s.check(&mut h, "CL-02") {
        return;
    }
    h.unpin("T2").unwrap();
    if s.check(&mut h, "CL-03") {
        return;
    }
    h.settings(|s| s.max_items = 1).unwrap();
    s.want = zones_at("CL-04", &s.want);
    assert_eq!(h.zones(), s.want, "CL-04, at 1");
    h.settings(|s| s.max_items = 3).unwrap();
    s.check(&mut h, "CL-04");
}

const SIDE: u32 = 1000;

/// The number in a cell after `marker`.
fn number_after(cell: &str, marker: &str) -> u64 {
    first_number(&cell[cell.find(marker).unwrap_or_else(|| panic!("no {marker} in {cell}"))..])
}

fn cg_sequence(last: &'static str) {
    let mut s = Steps::new(last);
    let mut h = H::set_up(|s| s.image_total = 12_000_000);
    let img = |n: u8| picture(n, SIDE, SIDE);
    for n in 1..=3 {
        assert!(added(h.copy_image(&format!("I{n}"), img(n))));
        tick(&mut h);
    }
    if s.check(&mut h, "CG-09") {
        return;
    }
    h.copy_image("I4", img(4));
    tick(&mut h);
    if s.check(&mut h, "CG-10") {
        return;
    }
    h.pin("I2").unwrap();
    h.copy_image("I5", img(5));
    tick(&mut h);
    if s.check(&mut h, "CG-11") {
        return;
    }
    h.pin("I4").unwrap();
    h.pin("I5").unwrap();
    assert_eq!(h.copy_image("I6", img(6)), Decision::ImageQuota, "CG-12");
    tick(&mut h);
    if s.check(&mut h, "CG-12") {
        return;
    }
    h.copy_text("x");
    tick(&mut h);
    if s.check(&mut h, "CG-13") {
        return;
    }
    h.unpin("I5").unwrap();
    tick(&mut h);
    if s.check(&mut h, "CG-14") {
        return;
    }
    h.settings(|s| s.image_total = 4_000_000).unwrap();
    assert_eq!(h.readouts().image_bytes, number_after(row("CG-15")[3], "读数为"), "CG-15");
    if s.check(&mut h, "CG-15") {
        return;
    }
    assert_eq!(h.copy_image("I6", img(6)), Decision::ImageQuota, "CG-16");
    tick(&mut h);
    assert!(added(h.copy_text("y")), "CG-16");
    tick(&mut h);
    assert!(added(h.copy_files("F", &[(r"D:\t\a.txt", File)])), "CG-16");
    tick(&mut h);
    if s.check(&mut h, "CG-16") {
        return;
    }
    h.unpin("I4").unwrap();
    assert_eq!(h.readouts().image_bytes, number_after(row("CG-17")[3], "图片总和为"), "CG-17");
    s.check(&mut h, "CG-17");
}

/// The normal zone a CG paragraph expects: `普通区为 X、Y——…`.
fn paragraph_normal(id: &str) -> Vec<String> {
    let p = paragraph(id);
    let start = p.find("普通区为").unwrap() + "普通区为".len();
    let end = start + p[start..].find("——").unwrap();
    zone_cell(p[start..end].trim(), &[])
}

fn ct_sequence(last: &'static str) {
    let mut s = Steps::new(last);
    let mut h = H::new();
    for t in ["A", "B", "C"] {
        h.copy_text(t);
        tick(&mut h);
    }
    h.copy_image("I1", picture(1, 64, 64));
    tick(&mut h);
    h.copy_files("F1", &[(r"D:\t\f1.txt", File)]);
    tick(&mut h);
    assert_eq!(h.normal(), strings(&["F1", "I1", "C", "B", "A"]));
    h.pin("A").unwrap();
    tick(&mut h);
    if s.check(&mut h, "CT-01") {
        return;
    }
    h.pin("C").unwrap();
    tick(&mut h);
    if s.check(&mut h, "CT-02") {
        return;
    }
    h = h.restart();
    if s.check(&mut h, "CT-03") {
        return;
    }
    h.unpin("A").unwrap();
    tick(&mut h);
    if s.check(&mut h, "CT-04") {
        return;
    }
    let i1 = h.id("I1");
    h.delete("I1").unwrap();
    assert!(!h.store.bodies.contains_key(&i1), "CT-05: the content of I1 is deleted");
    if s.check(&mut h, "CT-05") {
        return;
    }
    let b = h.id("B");
    h.take("B").unwrap();
    h.delete("B").unwrap();
    assert!(!h.store.bodies.contains_key(&b), "CT-06");
    if s.check(&mut h, "CT-06") {
        return;
    }
    // CT-07: the user cancels, so no clear is made.
    if s.check(&mut h, "CT-07") {
        return;
    }
    assert_eq!(h.clear(Some(Kind::Files), false), Ok(1));
    if s.check(&mut h, "CT-08") {
        return;
    }
    assert_eq!(h.clear(None, false), Ok(1));
    if s.check(&mut h, "CT-09") {
        return;
    }
    assert_eq!(h.clear(None, true), Ok(1));
    assert_eq!(h.readouts().total, 0, "CT-10");
    assert!(h.store.bodies.is_empty(), "CT-10");
    s.check(&mut h, "CT-10");
}

// ---- 4.4: expiry ----------------------------------------------------------------------------------------------

/// 保留天数 = 1, E1 copied at t.
fn e1() -> H {
    let mut h = H::set_up(|s| s.retention_days = 1);
    h.copy_text("E1");
    h
}

fn shown(h: &mut H, label: &str) -> bool {
    let (p, n) = h.zones();
    p.iter().chain(&n).any(|l| l == label)
}

vectors! {
    ck_01 {
        let hello = code_spans(row("CK-01")[1]).remove(0);
        let h = ck("CK-01", FakeClip::new().text(&hello));
        assert_eq!(h.store.text_of(h.id("CK-01")), hello);
    }
    ck_02 {
        let clip = FakeClip::new().text("标题").named("Rich Text Format").named("HTML Format");
        let h = ck("CK-02", clip);
        assert_eq!(h.store.text_of(h.id("CK-02")), "标题");
    }
    ck_03 {
        let mut h = ck("CK-03", FakeClip::new().text("第一季度").image(picture(1, 640, 480)));
        assert_eq!(h.readouts().image, 0);
    }
    ck_04 {
        let mut h = ck("CK-04", FakeClip::new().image(picture(1, 640, 480)));
        assert_eq!(h.entry("CK-04").unwrap().measure(), Measure::Image { width: 640, height: 480 });
    }
    ck_05 {
        ck("CK-05", FakeClip::new().image(picture(1, 640, 480)).text("   \n\t"));
    }
    ck_06 {
        ck("CK-06", FakeClip::new().image(picture(1, 640, 480)).named("HTML Format"));
    }
    ck_07 {
        let mut h = ck("CK-07", FakeClip::new().files(&[(REPORT, File)]).text(REPORT));
        assert_eq!(h.entry("CK-07").unwrap().measure(), Measure::Files { files: 1, folders: 0, unknown: 0 });
        assert_eq!(h.readouts().text, 0);
    }
    ck_08 {
        let mut h = ck("CK-08", FakeClip::new().files(&[(r"D:\资料\图.png", File)]));
        assert_eq!(h.readouts().image, 0);
    }
    ck_09 {
        let paths = [(r"D:\t\a.txt", File), (r"D:\t\b.txt", File), (r"D:\t\c.txt", File), (r"D:\t\dir", Folder)];
        let mut h = ck("CK-09", FakeClip::new().files(&paths));
        assert_eq!(h.entry("CK-09").unwrap().measure(), Measure::Files { files: 3, folders: 1, unknown: 0 });
        let first = h.store.paths_of(h.id("CK-09")).remove(0).0;
        assert_eq!(ft_common::pathkey::file_name(&first), "a.txt");
    }
    ck_10 {
        let mut h = H::new();
        assert_eq!(h.copy_text("  "), Decision::Skipped(Skip::Blank));
        ck("CK-10", FakeClip::new().text("  "));
    }
    ck_11 {
        let mut h = ck("CK-11", FakeClip::new().named("FinalTools Private Format"));
        assert_eq!(h.copy("x", &FakeClip::new().named("FinalTools Private Format")), Decision::Skipped(Skip::Unsupported));
    }
    ck_12 {
        ck("CK-12", FakeClip::new().named("FileGroupDescriptorW").named("FileContents"));
    }
    ck_13 {
        ck("CK-13", FakeClip::new());
        // With history already there, it is unchanged.
        let mut h = H::new();
        h.copy_text("x");
        assert_eq!(h.copy("cleared", &FakeClip::new()), Decision::Skipped(Skip::Unsupported));
        assert_eq!(h.zones(), (vec![], strings(&["x"])));
    }
    ck_14 {
        let cut = FakeClip::new().files(&[(r"D:\t\a.txt", File)]).format("Preferred DropEffect", Some(vec![2, 0, 0, 0]));
        let mut h = ck("CK-14", cut);
        assert_eq!(h.entry("CK-14").unwrap().measure(), Measure::Files { files: 1, folders: 0, unknown: 0 });
    }
    ck_15 {
        let mut h = H::new();
        h.copy("files", &FakeClip::new().files(&[(REPORT, File)]).text(REPORT));
        tick(&mut h);
        let path = code_spans(row("CK-15")[1]).remove(0);
        assert_eq!(path, REPORT);
        assert!(added(h.copy("text", &FakeClip::new().text(&path))));
        assert_eq!(h.normal(), strings(&["text", "files"]));
        let r = h.readouts();
        assert_eq!((r.text, r.files), (1, 1));
    }
    ck_16 {
        ck("CK-16", FakeClip::new().named("HTML Format").named("Rich Text Format"));
    }
    ck_17 {
        let mut h = ck("CK-17", FakeClip::new().files(&[(r"D:\t\a.txt", File), (r"D:\t\none.txt", Unknown)]));
        assert_eq!(h.entry("CK-17").unwrap().measure(), Measure::Files { files: 1, folders: 0, unknown: 1 });
        assert_eq!(h.store.paths_of(h.id("CK-17")).len(), 2);
    }
    ck_18 {
        let mut h = ck("CK-18", FakeClip::new().named("PNG"));
        assert_eq!(h.copy("x", &FakeClip::new().named("PNG")), Decision::Skipped(Skip::Unsupported));
    }
    ck_19 { ck_zero_side("CK-19") }
    ck_20 {
        assert!(row("CK-20")[2].contains("同 CK-19"));
        ck_zero_side("CK-20")
    }

    cs_01 { cs("CS-01") }
    cs_02 { cs("CS-02") }
    cs_03 { cs("CS-03") }
    cs_04 { cs("CS-04") }
    cs_05 { cs("CS-05") }
    cs_06 { cs("CS-06") }
    cs_07 { cs("CS-07") }
    cs_08 {
        let mut h = H::new();
        h.copy_text("abc");
        tick(&mut h);
        h.copy_text("def");
        tick(&mut h);
        let before = h.entry("abc").unwrap();
        let clip = FakeClip::new().text("abc").named("ExcludeClipboardContentFromMonitorProcessing");
        assert_eq!(h.copy("abc again", &clip), Decision::Skipped(Skip::Sensitive));
        assert_eq!(h.normal(), strings(&["def", "abc"]));
        assert_eq!(h.entry("abc").unwrap(), before);
    }
    cs_09 { cs("CS-09") }
    cs_10 { cs("CS-10") }

    cd_01 { cd_sequence("CD-01") }
    cd_02 { cd_sequence("CD-02") }
    cd_03 { cd_sequence("CD-03") }
    cd_04 { cd_sequence("CD-04") }
    cd_05 { cd_sequence("CD-05") }
    cd_06 { cd_sequence("CD-06") }
    cd_07 { cd_sequence("CD-07") }
    cd_08 { cd_sequence("CD-08") }
    cd_09 {
        let mut h = H::new();
        h.copy_files("files", &[(r"D:\x\1.txt", File), (r"D:\x\2.txt", File)]);
        tick(&mut h);
        h.copy_text("mid");
        tick(&mut h);
        let again = [("d:/X/2.TXT", File), (r"D:\x\1.txt", File)];
        assert_eq!(h.copy_files("again", &again), Decision::Refreshed(h.id("files")));
        assert_eq!(h.normal(), strings(&["files", "mid"]));
        let kept: Vec<String> = h.store.paths_of(h.id("files")).into_iter().map(|p| p.0).collect();
        assert_eq!(kept, strings(&["d:/X/2.TXT", r"D:\x\1.txt"]));
    }
    cd_10 {
        let mut h = H::new();
        h.copy_image("G", picture(1, 32, 32));
        tick(&mut h);
        h.copy_text("mid");
        tick(&mut h);
        assert_eq!(h.copy_image("G again", picture(1, 32, 32)), Decision::Refreshed(h.id("G")));
        assert_eq!(h.normal(), strings(&["G", "mid"]));
    }
    cd_11 {
        let mut h = H::new();
        h.copy_image("G", picture(1, 32, 32));
        let g = picture(1, 32, 32);
        let mut px = g.pixels().to_vec();
        px[4 * 100] ^= 1;
        let g2 = ImageBody::new(32, 32, px, Alpha::Declared).unwrap();
        assert!(added(h.copy_image("G'", g2)));
        assert_eq!(h.readouts().image, 2);
    }
    cd_12 {
        let mut h = H::new();
        h.copy_files("n", &[(r"D:\x\n", File)]);
        tick(&mut h);
        assert_eq!(h.copy_files("n again", &[(r"D:\x\n", Folder)]), Decision::Refreshed(h.id("n")));
        assert_eq!(h.readouts().total, 1);
        assert_eq!(h.entry("n").unwrap().measure(), Measure::Files { files: 0, folders: 1, unknown: 0 });
        assert_eq!(h.store.paths_of(h.id("n"))[0].1, Folder);
    }
    cd_13 {
        let mut h = H::new();
        h.copy_files("gone", &[(r"D:\gone\A.txt", Unknown)]);
        tick(&mut h);
        assert_eq!(h.copy_files("again", &[(r"d:\GONE\a.TXT", Unknown)]), Decision::Refreshed(h.id("gone")));
        assert_eq!(h.readouts().total, 1);
    }
    cd_14 {
        let bgr: Vec<u8> = (0..16 * 16).flat_map(|i| [i as u8, (i * 3) as u8, (i * 7) as u8, 0]).collect();
        let g1 = ImageBody::new(16, 16, bgr.clone(), Alpha::Padding).unwrap();
        let g2_px: Vec<u8> = bgr.chunks(4).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
        let g2 = ImageBody::new(16, 16, g2_px, Alpha::Padding).unwrap();
        let mut h = H::new();
        h.copy_image("G1", g1);
        tick(&mut h);
        assert_eq!(h.copy_image("G2", g2), Decision::Refreshed(h.id("G1")));
        assert_eq!(h.readouts().total, 1);
        // What a take writes back is fully opaque.
        assert!(h.store.pixels_of(h.id("G1")).chunks(4).all(|p| p[3] == 255));
    }
    cd_15 {
        let c = row("CD-15");
        assert!(c[1].contains("CF_DIBV5") && c[1].contains("BI_RGB") && c[1].contains("0xFF000000"), "{}", c[1]);
        assert_eq!(first_number(&c[1][c[1].find("全为").unwrap()..]), 128);
        assert!(c[2].starts_with("历史共 2 条图片项"), "{}", c[2]);
        // Both bitmaps through the reader: BI_RGB with an alpha mask that is not 0 declares alpha (REQ-221).
        let g3 = dib::read(&dib_v5(16, 16, 0xFF00_0000, 128), u64::MAX).unwrap();
        let g4 = dib::read(&dib_v5(16, 16, 0xFF00_0000, 255), u64::MAX).unwrap();
        let mut h = H::new();
        assert!(added(h.copy_image("G3", g3)));
        tick(&mut h);
        assert!(added(h.copy_image("G4", g4)), "alpha differs, so the content differs");
        assert_eq!(h.readouts().image, 2);
        assert_eq!(h.normal(), strings(&["G4", "G3"]));
        // Taking G3 writes its picture back with its alpha: half transparent, as copied.
        h.take("G3").unwrap();
        let Content::Image(kept) = &h.store.bodies[&h.id("G3")] else { panic!() };
        assert!(kept.pixels().chunks(4).all(|p| p[3] == 128));
        let written = dib::read(&dib::write(kept, Form::V5).unwrap(), u64::MAX).unwrap();
        assert!(written.pixels() == kept.pixels());
    }

    cl_01 { cl_sequence("CL-01") }
    cl_02 { cl_sequence("CL-02") }
    cl_03 { cl_sequence("CL-03") }
    cl_04 { cl_sequence("CL-04") }
    cl_05 {
        let mut h = e1();
        h.at(T0.plus(Time::DAY));
        assert!(shown(&mut h, "E1"), "exactly 24 hours is not expired");
        h.at(T0.plus(Time::DAY + MINUTE));
        assert!(!shown(&mut h, "E1"));
        assert_eq!(h.readouts().total, 0);
        assert_eq!(h.take("E1"), Err(Refusal::Gone));
    }
    cl_06 {
        let mut h = e1();
        h.pin("E1").unwrap();
        h.at(T0.plus(2 * Time::DAY));
        assert_eq!(h.zones().0, strings(&["E1"]));
    }
    cl_07 {
        let mut h = e1();
        h.at(T0.plus(23 * Time::HOUR));
        assert_eq!(h.copy_text("E1"), Decision::Refreshed(h.id("E1")));
        h.at(T0.plus(30 * Time::HOUR));
        assert!(shown(&mut h, "E1"));
        h.at(T0.plus(47 * Time::HOUR + MINUTE));
        assert!(!shown(&mut h, "E1"));
    }
    cl_08 {
        let mut h = e1();
        h.pin("E1").unwrap();
        h.at(T0.plus(72 * Time::HOUR));
        h.unpin("E1").unwrap();
        assert_eq!(h.zones(), (vec![], strings(&["E1"])));
        h.at(T0.plus(96 * Time::HOUR + MINUTE));
        assert!(!shown(&mut h, "E1"));
    }
    cl_09 {
        let mut h = e1();
        h.at(T0.plus(-10 * Time::DAY));
        assert!(shown(&mut h, "E1"));
        assert_eq!(h.readouts().total, 1);
    }
    cl_10 {
        let mut h = e1();
        h.at(T0.plus(Time::DAY + MINUTE));
        assert!(!shown(&mut h, "E1"));
        h.at(T0.plus(Time::HOUR));
        assert!(!shown(&mut h, "E1"), "the clock set back does not bring it back");
        assert_eq!(h.take("E1"), Err(Refusal::Gone));
        assert!(h.store.bodies.is_empty(), "its content is deleted");
        // Nor does a restart.
        assert!(!shown(&mut h.restart(), "E1"));
    }

    cg_01 {
        let n = first_number(row("CG-01")[1]) as usize;
        assert!(row("CG-01")[2].starts_with("收录"));
        let mut h = H::new();
        assert!(added(h.copy("a", &FakeClip::new().text(&"a".repeat(n)))));
        assert_eq!(h.store.text_of(h.id("a")).len(), n);
    }
    cg_02 {
        let n = first_number(row("CG-02")[1]) as usize;
        assert!(row("CG-02")[2].starts_with("不收录"));
        let mut h = H::new();
        assert_eq!(h.copy("a", &FakeClip::new().text(&"a".repeat(n))), Decision::Skipped(Skip::TooLarge));
        assert_eq!(h.readouts().total, 0);
    }
    cg_03 {
        let n = first_number(row("CG-03")[1]) as usize;
        assert!(row("CG-03")[2].starts_with("收录"));
        let mut h = H::new();
        assert!(added(h.copy("甲", &FakeClip::new().text(&"甲".repeat(n)))));
    }
    cg_04 {
        let n = first_number(row("CG-04")[1]) as usize;
        assert!(row("CG-04")[2].starts_with("不收录"));
        let mut h = H::new();
        assert_eq!(h.copy("甲", &FakeClip::new().text(&"甲".repeat(n))), Decision::Skipped(Skip::TooLarge));
        assert_eq!(h.readouts().total, 0);
    }
    cg_05 {
        let (w, hh) = dims(row("CG-05")[1]);
        assert!(row("CG-05")[2].starts_with("收录"));
        let mut h = H::new();
        let img = ImageBody::new(w, hh, vec![0x40; (w * hh * 4) as usize], Alpha::Declared).unwrap();
        assert!(added(h.copy_image("big", img)));
    }
    cg_06 {
        let (w, hh) = dims(row("CG-06")[1]);
        assert!(row("CG-06")[2].starts_with("不收录"));
        let mut h = H::new();
        // Refused on the bitmap header alone: the pixels are never read.
        let clip = FakeClip::new().bitmap(w, hh);
        assert_eq!(h.copy("big", &clip), Decision::Skipped(Skip::TooLarge));
        assert_eq!(clip.reads.get(), 1, "the shape only");
        assert_eq!(h.readouts().total, 0);
    }
    cg_07 {
        let n = first_number(row("CG-07")[1]);
        assert!(row("CG-07")[2].starts_with("收录"));
        let mut h = H::set_up(|s| s.file_list_limit = 3);
        let paths: Vec<String> = (1..=n).map(|i| format!(r"D:\t\{i}.txt")).collect();
        let list: Vec<(&str, PathKind)> = paths.iter().map(|p| (p.as_str(), File)).collect();
        assert!(added(h.copy_files("list", &list)));
    }
    cg_08 {
        let n = first_number(row("CG-08")[1]);
        assert!(row("CG-08")[2].starts_with("不收录"));
        let mut h = H::set_up(|s| s.file_list_limit = 3);
        let paths: Vec<String> = (1..=n).map(|i| format!(r"D:\t\{i}.txt")).collect();
        let list: Vec<(&str, PathKind)> = paths.iter().map(|p| (p.as_str(), File)).collect();
        assert_eq!(h.copy_files("list", &list), Decision::Skipped(Skip::TooLarge));
    }
    cg_09 { cg_sequence("CG-09") }
    cg_10 { cg_sequence("CG-10") }
    cg_11 { cg_sequence("CG-11") }
    cg_12 { cg_sequence("CG-12") }
    cg_13 { cg_sequence("CG-13") }
    cg_14 { cg_sequence("CG-14") }
    cg_15 { cg_sequence("CG-15") }
    cg_16 { cg_sequence("CG-16") }
    cg_17 { cg_sequence("CG-17") }
    cg_18 {
        let mut h = H::set_up(|s| {
            s.max_items = 2;
            s.image_total = 4_000_000;
        });
        h.copy_text("T1");
        tick(&mut h);
        h.copy_image("I1", picture(1, SIDE, SIDE));
        tick(&mut h);
        h.copy_image("I2", picture(2, SIDE, SIDE));
        assert_eq!(h.normal(), paragraph_normal("CG-18"));
    }
    cg_19 {
        let mut h = H::new();
        h.copy_text("T1");
        tick(&mut h);
        h.copy_image("I1", picture(1, SIDE, SIDE));
        tick(&mut h);
        h.copy_image("I2", picture(2, SIDE, SIDE));
        h.settings(|s| {
            s.max_items = 2;
            s.image_total = 4_000_000;
        })
        .unwrap();
        assert_eq!(h.normal(), paragraph_normal("CG-19"));
    }

    ct_01 { ct_sequence("CT-01") }
    ct_02 { ct_sequence("CT-02") }
    ct_03 { ct_sequence("CT-03") }
    ct_04 { ct_sequence("CT-04") }
    ct_05 { ct_sequence("CT-05") }
    ct_06 { ct_sequence("CT-06") }
    ct_07 { ct_sequence("CT-07") }
    ct_08 { ct_sequence("CT-08") }
    ct_09 { ct_sequence("CT-09") }
    ct_10 { ct_sequence("CT-10") }
    ct_11 {
        let mut h = H::new();
        h.copy_text("A");
        h.pin("A").unwrap();
        h.copy_text("B");
        assert_eq!(h.clear(None, true), Ok(2));
        assert_eq!(h.zones(), (vec![], vec![]));
        // The launcher's pinned and recent areas and its learning live in ft-launcher-core, which this crate
        // does not depend on, so a clear here cannot reach them (REQ-296).
        let manifest = include_str!("../Cargo.toml");
        assert!(!manifest.contains("ft-launcher"));
    }

    cr_01 {
        let mut h = H::new();
        h.copy("text", &FakeClip::new().text("text").source(SourceId(3)));
        tick(&mut h);
        h.copy_image("image", picture(1, 64, 48));
        tick(&mut h);
        h.copy_files("files", &[(r"D:\t\a.txt", File)]);
        tick(&mut h);
        h.pin("text").unwrap();
        let before = h.zones();
        let entries: Vec<_> = ["text", "image", "files"].iter().map(|l| h.entry(l).unwrap()).collect();
        let mut r = h.restart();
        assert_eq!(r.zones(), before);
        for (l, e) in ["text", "image", "files"].iter().zip(entries) {
            assert_eq!(r.entry(l).unwrap(), e, "{l}");
        }
        assert_eq!(r.entry("text").unwrap().zone(), Zone::Pinned);
    }
    cr_02 {
        let mut h = H::new();
        h.copy_text("before");
        // `offline` is copied while the program is not running: nothing reaches the history or the store.
        let mut r = h.restart();
        assert_eq!(r.zones(), (vec![], strings(&["before"])));
    }
    cr_03 {
        let mut h = H::new().restart();
        assert!(added(h.copy_text("offline")));
        assert_eq!(h.normal(), strings(&["offline"]));
    }
    cr_04 {
        let mut h = H::new();
        h.copy_text("existing");
        tick(&mut h);
        h.settings(|s| s.record = false).unwrap();
        let paused = FakeClip::new().text("paused");
        assert_eq!(h.copy("paused", &paused), Decision::Skipped(Skip::Off));
        assert_eq!(paused.reads.get(), 0, "nothing is read while recording is off");
        assert_eq!(h.take("existing"), Ok(Written { skipped_paths: 0 }));
        h.settings(|s| s.record = true).unwrap();
        tick(&mut h);
        assert!(added(h.copy_text("resumed")));
        assert_eq!(h.normal(), strings(&["resumed", "existing"]));
    }
    cr_05 {
        let mut h = H::new();
        for i in 1..=20 {
            assert!(added(h.copy_text(&format!("n{i:02}"))));
            h.now = h.now.plus(100);
        }
        let want: Vec<String> = (1..=20).rev().map(|i| format!("n{i:02}")).collect();
        assert_eq!(h.normal()[..20], want[..]);
    }
    cr_06 {
        let mut h = H::new();
        let a = SourceId(42);
        h.copy("from-a", &FakeClip::new().text("from-a").source(a));
        assert_eq!(h.entry("from-a").unwrap().source(), a);
    }
    cr_07 {
        let mut h = H::new();
        assert_eq!(h.copy("locked", &FakeClip::new().text("locked").unreadable()), Decision::Skipped(Skip::Unreadable));
        tick(&mut h);
        assert!(added(h.copy_text("after")));
        assert_eq!(h.normal(), strings(&["after"]));
    }
    cr_08 {
        let c = row("CR-08");
        assert!(c[2].contains("R1 = R2"), "{}", c[2]);
        // k1, k2, k3 as the store's log keeps them, beside a source name.
        let mut h = H::new();
        for k in ["k1", "k2", "k3"] {
            assert!(added(h.copy_text(k)));
            tick(&mut h);
        }
        let sync = Sync::new([0x5A, 0x17, 0xC3, 0x08, 0x91, 0x6E, 0x2D, 0xF4]).unwrap();
        let mut log = LogHead { sync }.encode().to_vec();
        log.extend(record_frame(sync, &Record::Source { id: SourceId(1), name: "app".into() }).unwrap());
        for change in &h.store.log {
            let Op::Add { id, .. } = change.op else { continue };
            let r = Record::from_change(change, h.store.bodies.get(&id), Cause::Delete).unwrap();
            log.extend(record_frame(sync, &r).unwrap());
        }
        let listing: Vec<Listed> = Vec::new();
        assert_eq!(load(&log, &listing).ok().unwrap().ledger.len(), 3, "readable before the damage");
        // The data made unreadable without removing it: one byte of each text flipped.
        for k in ["k1", "k2", "k3"] {
            let needle: Vec<u8> = k.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let at = log.windows(needle.len()).position(|w| w == needle).unwrap();
            log[at] ^= 0x20;
        }
        let first = load(&log, &listing).ok().unwrap();
        let mut started = first.history(ClipSettings::default());
        assert_eq!(started.at(T0, &mut h.store).normal().count(), 0, "the history is empty");
        let r1 = first.ledger.held_bytes(|_| 0);
        // The data taken away: a store that starts from nothing.
        let second = load(&LogHead { sync }.encode(), &listing).ok().unwrap();
        let r2 = second.ledger.held_bytes(|_| 0);
        assert_eq!(r1, r2, "R1 = R2");
        // Collecting goes on.
        let d = started.collect(&FakeClip::new().text("k4"), h.now, &mut h.store);
        assert!(added(d));
    }
}

/// Every id of the groups this crate decides has a test above, and no test names an id the spec lacks.
#[test]
fn every_vector_of_the_core_groups_has_a_test() {
    let tested: Vec<String> = TESTED.iter().map(|t| t.to_uppercase().replace('_', "-")).collect();
    for group in ["CK", "CS", "CD", "CL", "CG", "CT", "CR"] {
        let spec = spec_ids(group);
        let ours: Vec<String> = tested.iter().filter(|t| t.starts_with(&format!("{group}-"))).cloned().collect();
        assert_eq!(ours, spec, "{group}");
    }
    assert_eq!(tested.len(), 93);
}

/// The CS table holds the format data the tests above read from it.
#[test]
fn cs_rows_name_the_formats_the_tests_use() {
    assert_eq!(code_spans(row("CS-02")[2]), vec![CAN_INCLUDE_IN_HISTORY]);
    assert_eq!(format_data(row("CS-02")[2]), Some(vec![0, 0, 0, 0]));
    assert_eq!(format_data(row("CS-06")[2]), Some(vec![]));
}
