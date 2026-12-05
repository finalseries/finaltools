//! The H vectors of plan 4.1, one test per id, named by it: real copies through the system clipboard of a
//! private window station (another program's writer on a test window), real files in a temporary folder, the
//! real engine thread and clipboard thread, and the store on real files. No application window.
//!
//! Each test runs in its own child process on its own private station (`kit::child`); the parent checks that
//! the operator's clipboard sequence number did not move. Expected zones and outcomes are read from the spec's
//! tables, as the core's vector tests read them.
//!
//! Proven elsewhere and not repeated here: the restart halves of CD-09, CD-12 and CD-13 (the refreshed path
//! list and kinds read back after a restart) are in `store_files.rs` on main,
//! `cd_09_and_cd_13_a_file_refresh_survives_a_restart` and
//! `cd_09_and_cd_12_existing_paths_are_confirmed_by_the_file_system_and_kinds_survive_a_restart`.

#[macro_use]
mod kit;
#[path = "../../ft-clip-core/tests/common/mod.rs"]
mod spec;

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use ft_clip_core::capture::{Decision, Skip};
use ft_clip_core::content::{Alpha, Content, ImageBody, PathKind};
use ft_clip_core::history::Refusal;
use ft_clip_core::model::{Kind, Measure, Time, Zone};
use ft_clip_win::engine::{Event, UpdateOutcome};
use ft_clip_win::IoHooks;
use kit::clip::{self, Fmt};
use kit::*;
use spec::{code_spans, dims, first_number, paragraph, row, zone_cell, zones_at};

fn added(o: UpdateOutcome) -> bool {
    matches!(o, UpdateOutcome::Decided(Decision::Added(_)))
}

/// The log of the whole child goes into the data folder of its first kit, so the scans see it.
fn kit_with_log(k: Kit) -> Kit {
    ft_win_common::util::open_log(k.data.path());
    k
}

/// A folder of real files for path lists.
struct Tree(TempDir);

impl Tree {
    fn new() -> Tree {
        Tree(TempDir::new("files"))
    }
    fn path(&self, rel: &str) -> String {
        self.0.path().join(rel).to_string_lossy().into_owned()
    }
    fn file(&self, rel: &str) -> String {
        let p = self.0.path().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, b"file").unwrap();
        p.to_string_lossy().into_owned()
    }
    fn dir(&self, rel: &str) -> String {
        let p = self.0.path().join(rel);
        fs::create_dir_all(&p).unwrap();
        p.to_string_lossy().into_owned()
    }
}

/// Another spelling of a path: forward slashes, the drive letter and the last two components in other case.
fn respelled(p: &str) -> String {
    let mut parts: Vec<String> = p.split('\\').map(str::to_string).collect();
    let n = parts.len();
    parts[0] = parts[0].to_lowercase();
    parts[n - 1] = parts[n - 1].to_uppercase();
    parts[n - 2] = parts[n - 2].to_uppercase();
    parts.join("/")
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

/// One real copy into an empty history, checked against the 期望 cell.
fn ck(id: &str, formats: Vec<Fmt>) -> Kit {
    let mut k = Kit::new();
    let o = k.copy(id, formats);
    match ck_expected(id) {
        Some(kind) => {
            assert!(added(o), "{id}: {o:?}");
            assert_eq!(k.entry(id).unwrap().kind(), kind, "{id}");
            assert_eq!(k.readouts().total, 1, "{id}");
        }
        None => {
            assert!(matches!(o, UpdateOutcome::Decided(Decision::Skipped(_)) | UpdateOutcome::Skipped(_)), "{id}: {o:?}");
            assert!(k.content_of_any().is_none(), "{id}");
            assert_eq!(k.readouts().total, 0, "{id}");
        }
    }
    k
}

/// Why each update the kit saw was not collected.
fn skips(k: &Kit) -> Vec<Skip> {
    k.seen
        .iter()
        .filter_map(|e| match e {
            Event::Update { outcome: UpdateOutcome::Skipped(s) | UpdateOutcome::Decided(Decision::Skipped(s)), .. } => Some(*s),
            _ => None,
        })
        .collect()
}

fn bitmap(seed: u32, w: u32, h: u32) -> Fmt {
    let p = opaque(seed, w, h);
    Fmt::Bitmap { width: w, height: h, rows: p.pixels().to_vec() }
}

fn text_of(c: Option<Content>) -> String {
    match c {
        Some(Content::Text(t)) => String::from_utf16(t.units()).unwrap(),
        other => panic!("not a text: {}", other.is_some()),
    }
}

fn paths_of(c: Option<Content>) -> Vec<(String, PathKind)> {
    match c {
        Some(Content::Files(f)) => f.paths().iter().map(|p| (p.path.clone(), p.kind)).collect(),
        other => panic!("not a file list: {}", other.is_some()),
    }
}

/// CK-19, CK-20 (REQ-217, REQ-240): a `CF_DIB` whose header gives a width or height of 0, and nothing else.
/// Not collected, no item and no placeholder, and the clipboard still holds that content.
fn zero_size(id: &str) {
    let cell = row(id)[1];
    let (w, h) = (number_after(cell, "宽为") as u32, number_after(cell, "高为") as i32);
    assert!(w == 0 || h == 0, "{id}: {cell}");
    let block = clip::dib(w, h, 32, 0, &[]);
    let k = ck(id, vec![Fmt::Raw(clip::cf::DIB, block.clone())]);
    assert_eq!(skips(&k).len(), 1, "{id}: {:?}", k.seen);
    assert!(k.snapshot().normal.is_empty() && k.snapshot().pinned.is_empty(), "{id}: no placeholder item");
    let held = clip::reading(|| clip::data(clip::cf::DIB)).expect("the bitmap is still on the clipboard");
    assert_eq!(&held[..block.len()], &block[..], "{id}: the clipboard holds the same content");
}

// ---- 4.2 ----------------------------------------------------------------------------------------------------

/// The data a format is given by the text after its name in a 附带的格式 cell.
fn format_data(after: &str) -> Vec<u8> {
    if after.contains("= 0") {
        vec![0, 0, 0, 0]
    } else if after.contains("= 1") {
        vec![1, 0, 0, 0]
    } else if after.contains("数据长度为 0") || after.contains("数据为空") {
        Vec::new()
    } else {
        b"any".to_vec()
    }
}

/// A row of 4.2 as written, copied for real. A refused copy leaves no trace: no item, readouts unchanged, and
/// neither its text nor its pixels anywhere in the data folder, the log included.
fn cs(id: &str) {
    let c = row(id);
    let main = c[1];
    let mut formats = Vec::new();
    let mut needles: Vec<Vec<u8>> = Vec::new();
    if main.starts_with("文本") {
        let t = code_spans(main).remove(0);
        needles.push(t.as_bytes().to_vec());
        needles.push(t.encode_utf16().flat_map(u16::to_le_bytes).collect());
        formats.push(Fmt::Text(t));
    } else {
        assert!(main.starts_with("位图"), "{id}: {main}");
        let (w, h) = dims(main);
        let p = picture(7, w, h);
        let mid = p.pixels().len() / 2;
        needles.push(p.pixels()[mid..mid + 32].to_vec());
        formats.push(image_v5(&p));
    }
    let parts: Vec<&str> = c[2].split('`').collect();
    for i in (1..parts.len()).step_by(2) {
        formats.push(Fmt::Named(parts[i].to_string(), format_data(parts.get(i + 1).copied().unwrap_or(""))));
    }
    let mut k = kit_with_log(Kit::new());
    let before = k.readouts();
    let o = k.copy(id, formats);
    if c[3].starts_with("不收录") {
        assert_eq!(o, UpdateOutcome::Skipped(Skip::Sensitive), "{id}");
        let after = k.readouts();
        assert_eq!((after.total, after.image_bytes), (before.total, before.image_bytes), "{id}");
        assert_eq!(after, before, "{id}: the readouts are unchanged");
        ft_win_common::util::flush_log(std::time::Duration::from_secs(2));
        k.stop();
        let files = files_under(k.data.path());
        assert!(files.iter().any(|(p, _)| p.ends_with("launcher.log")), "{id}: the log is in the scanned folder");
        for n in &needles {
            let found: Vec<&PathBuf> = files.iter().filter(|(_, b)| contains(b, n)).map(|(p, _)| p).collect();
            assert!(found.is_empty(), "{id}: the refused content is in {found:?}");
        }
    } else {
        assert!(c[3].starts_with("收录"), "{id}: {}", c[3]);
        assert!(added(o), "{id}: {o:?}");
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
    fn check(&mut self, k: &Kit, id: &str) -> bool {
        self.want = zones_at(id, &self.want);
        assert_eq!(k.zones(), self.want, "{id}");
        id == self.last
    }
}

/// A process the test starts and ends, standing for another application in the foreground (CD-06): the
/// system's command processor, waiting on its input, with no window.
struct Other(Child);

impl Other {
    fn start() -> Other {
        let exe = Path::new(&std::env::var("SystemRoot").expect("the system folder")).join("System32").join("cmd.exe");
        let child = Command::new(exe)
            .arg("/q")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .expect("start the other application");
        Other(child)
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn cd_sequence(last: &'static str) {
    let mut s = Steps::new(last);
    let fg = Arc::new(AtomicU32::new(std::process::id()));
    let mut k = Kit::with_hooks(Default::default(), IoHooks { foreground: Some(fg.clone()), ..IoHooks::default() });
    for t in ["alpha", "beta", "gamma"] {
        assert!(added(k.copy_text(t)), "{t}");
        k.tick();
    }
    if s.check(&k, "CD-01") {
        return;
    }
    assert_eq!(k.copy_text("alpha"), UpdateOutcome::Decided(Decision::Refreshed(k.id("alpha"))));
    assert_eq!(k.readouts().total, 3);
    k.tick();
    if s.check(&k, "CD-02") {
        return;
    }
    assert!(added(k.copy_text("Alpha")));
    k.tick();
    if s.check(&k, "CD-03") {
        return;
    }
    assert!(added(k.copy_text("alpha↵")));
    k.tick();
    if s.check(&k, "CD-04") {
        return;
    }
    k.pin("beta").unwrap();
    k.tick();
    if s.check(&k, "CD-05") {
        return;
    }
    let first = k.entry("beta").unwrap().source();
    let other = Other::start();
    fg.store(other.0.id(), Ordering::SeqCst);
    assert_eq!(k.copy_text("beta"), UpdateOutcome::Decided(Decision::Refreshed(k.id("beta"))), "CD-06");
    fg.store(std::process::id(), Ordering::SeqCst);
    let beta = k.entry("beta").unwrap();
    assert_ne!(beta.source(), first, "CD-06: the source is the other application");
    let name = k.engine().source_name(beta.source()).expect("CD-06: the other application is named");
    let mine = k.engine().source_name(first).expect("the first source is named");
    assert_ne!(name, mine, "CD-06");
    assert_eq!(beta.last_used(), k.now(), "CD-06: refreshed");
    assert_eq!(beta.zone(), Zone::Pinned, "CD-06");
    k.tick();
    if s.check(&k, "CD-06") {
        return;
    }
    for _ in 0..2 {
        let r = k.take("gamma");
        assert!(r.result.is_ok(), "CD-07: {r:?}");
        assert_eq!(clip::reading(clip::text).as_deref(), Some("gamma"), "CD-07");
        k.tick();
        s.want = zones_at("CD-07", &s.want);
        assert_eq!(k.zones(), s.want, "CD-07");
        assert_eq!(k.readouts().total, 5, "CD-07");
    }
    if "CD-07" == last {
        return;
    }
    let r = k.take("beta");
    assert!(r.result.is_ok(), "CD-08: {r:?}");
    assert_eq!(k.entry("beta").unwrap().last_used(), k.now(), "CD-08");
    assert_eq!(k.readouts().total, 5, "CD-08");
    assert!(k.settle(200).iter().all(|e| !matches!(e, Event::Update { outcome: UpdateOutcome::Decided(_), .. })), "CD-08: no copy");
    s.check(&k, "CD-08");
}

fn cl_sequence(last: &'static str) {
    let mut s = Steps::new(last);
    let mut k = Kit::set_up(|s| s.max_items = 3);
    for t in ["T1", "T2", "T3", "T4"] {
        k.copy_text(t);
        k.tick();
    }
    if s.check(&k, "CL-01") {
        return;
    }
    k.pin("T2").unwrap();
    for t in ["T5", "T6"] {
        k.copy_text(t);
        k.tick();
    }
    if s.check(&k, "CL-02") {
        return;
    }
    k.unpin("T2").unwrap();
    if s.check(&k, "CL-03") {
        return;
    }
    k.settings(|s| s.max_items = 1).unwrap();
    s.want = zones_at("CL-04", &s.want);
    assert_eq!(k.zones(), s.want, "CL-04, at 1");
    k.settings(|s| s.max_items = 3).unwrap();
    s.check(&k, "CL-04");
}

const SIDE: u32 = 1000;

/// The number in a cell after `marker`.
fn number_after(cell: &str, marker: &str) -> u64 {
    first_number(&cell[cell.find(marker).unwrap_or_else(|| panic!("no {marker} in {cell}"))..])
}

fn cg_sequence(last: &'static str) {
    let mut s = Steps::new(last);
    let files = Tree::new();
    let mut k = Kit::set_up(|s| s.image_total = 12_000_000);
    let img = |n: u32| picture(n, SIDE, SIDE);
    for n in 1..=3 {
        assert!(added(k.copy_image(&format!("I{n}"), &img(n))));
        k.tick();
    }
    if s.check(&k, "CG-09") {
        return;
    }
    k.copy_image("I4", &img(4));
    k.tick();
    if s.check(&k, "CG-10") {
        return;
    }
    k.pin("I2").unwrap();
    k.copy_image("I5", &img(5));
    k.tick();
    if s.check(&k, "CG-11") {
        return;
    }
    k.pin("I4").unwrap();
    k.pin("I5").unwrap();
    assert_eq!(k.copy_image("I6", &img(6)), UpdateOutcome::Decided(Decision::ImageQuota), "CG-12");
    k.tick();
    if s.check(&k, "CG-12") {
        return;
    }
    k.copy_text("x");
    k.tick();
    if s.check(&k, "CG-13") {
        return;
    }
    k.unpin("I5").unwrap();
    k.tick();
    if s.check(&k, "CG-14") {
        return;
    }
    k.settings(|s| s.image_total = 4_000_000).unwrap();
    assert_eq!(k.readouts().image_bytes, number_after(row("CG-15")[3], "读数为"), "CG-15");
    if s.check(&k, "CG-15") {
        return;
    }
    assert_eq!(k.copy_image("I6", &img(6)), UpdateOutcome::Decided(Decision::ImageQuota), "CG-16");
    k.tick();
    assert!(added(k.copy_text("y")), "CG-16");
    k.tick();
    let f = files.file(r"t\a.txt");
    assert!(added(k.copy_files("F", &[&f])), "CG-16");
    k.tick();
    if s.check(&k, "CG-16") {
        return;
    }
    k.unpin("I4").unwrap();
    assert_eq!(k.readouts().image_bytes, number_after(row("CG-17")[3], "图片总和为"), "CG-17");
    s.check(&k, "CG-17");
}

/// The normal zone a CG paragraph expects: `普通区为 X、Y——…`.
fn paragraph_normal(id: &str) -> Vec<String> {
    let p = paragraph(id);
    let start = p.find("普通区为").unwrap() + "普通区为".len();
    let end = start + p[start..].find("——").unwrap();
    zone_cell(p[start..end].trim(), &[])
}

// ---- 4.4: expiry --------------------------------------------------------------------------------------------

/// 保留天数 = 1, E1 copied at t.
fn e1() -> Kit {
    let mut k = Kit::set_up(|s| s.retention_days = 1);
    assert!(added(k.copy_text("E1")));
    k
}

fn shown(k: &Kit, label: &str) -> bool {
    let (p, n) = k.zones();
    p.iter().chain(&n).any(|l| l == label)
}

/// Moves the clock to `t` as a change of the system time, and waits until the engine has handled it.
fn at(k: &mut Kit, t: Time) {
    k.set_now(t);
}

/// The engine removes an expired item on its own timer, without being asked for the history: a `Changed`
/// event comes after the clock moves past the expiry.
fn expires_on_its_own(k: &mut Kit, t: Time) {
    // Everything the engine reported so far is passed over; a call answered by the engine thread orders it.
    let _ = k.engine().settings();
    k.drain();
    at(k, t);
    let end = std::time::Instant::now() + PATIENCE;
    loop {
        assert!(std::time::Instant::now() < end, "no removal at expiry");
        if k.next_event() == Event::Changed {
            return;
        }
    }
}

// ---- the vectors --------------------------------------------------------------------------------------------

const REPORT: &str = r"资料\报告 2026.txt";

isolated! {
    fn ck_01() {
        let hello = code_spans(row("CK-01")[1]).remove(0);
        let k = ck("CK-01", vec![Fmt::Text(hello.clone())]);
        assert_eq!(text_of(k.content("CK-01")), hello);
    }
    fn ck_03() {
        let k = ck("CK-03", vec![Fmt::Text("第一季度".into()), bitmap(1, 640, 480)]);
        assert_eq!(text_of(k.content("CK-03")), "第一季度");
        assert_eq!(k.readouts().image, 0);
    }
    fn ck_04() {
        let k = ck("CK-04", vec![bitmap(1, 640, 480)]);
        assert_eq!(k.entry("CK-04").unwrap().measure(), Measure::Image { width: 640, height: 480 });
        match k.content("CK-04") {
            Some(Content::Image(i)) => assert_eq!(i.pixels(), opaque(1, 640, 480).pixels(), "the pixels as written"),
            _ => panic!("no picture"),
        }
    }
    fn ck_05() {
        ck("CK-05", vec![bitmap(1, 640, 480), Fmt::Text("   \n\t".into())]);
    }
    fn ck_06() {
        ck("CK-06", vec![bitmap(1, 640, 480), Fmt::Named("HTML Format".into(), b"<b>x</b>".to_vec())]);
    }
    fn ck_07() {
        let t = Tree::new();
        let report = t.file(REPORT);
        let k = ck("CK-07", vec![Fmt::Files(vec![report.clone()]), Fmt::Text(report.clone())]);
        assert_eq!(k.entry("CK-07").unwrap().measure(), Measure::Files { files: 1, folders: 0, unknown: 0 });
        assert_eq!(k.readouts().text, 0);
        assert_eq!(paths_of(k.content("CK-07")), vec![(report, PathKind::File)]);
    }
    fn ck_08() {
        let t = Tree::new();
        let png = t.file(r"资料\图.png");
        let k = ck("CK-08", vec![Fmt::Files(vec![png])]);
        assert_eq!(k.readouts().image, 0);
    }
    fn ck_09() {
        let t = Tree::new();
        let paths = vec![t.file(r"t\a.txt"), t.file(r"t\b.txt"), t.file(r"t\c.txt"), t.dir(r"t\dir")];
        let k = ck("CK-09", vec![Fmt::Files(paths.clone())]);
        assert_eq!(k.entry("CK-09").unwrap().measure(), Measure::Files { files: 3, folders: 1, unknown: 0 });
        let kept = paths_of(k.content("CK-09"));
        assert_eq!(kept.iter().map(|p| p.0.clone()).collect::<Vec<_>>(), paths);
        assert!(kept[0].0.ends_with("a.txt"));
    }
    fn ck_10() {
        let k = ck("CK-10", vec![Fmt::Text("  ".into())]);
        assert_eq!(skips(&k), vec![Skip::Blank]);
    }
    fn ck_11() {
        let k = ck("CK-11", vec![Fmt::Named("FinalTools Private Format".into(), b"private".to_vec())]);
        assert_eq!(skips(&k), vec![Skip::Unsupported]);
    }
    fn ck_12() {
        ck("CK-12", vec![Fmt::Named("FileGroupDescriptorW".into(), vec![0; 64]), Fmt::Named("FileContents".into(), b"mail".to_vec())]);
    }
    fn ck_13() {
        ck("CK-13", vec![]);
        let mut k = Kit::new();
        assert!(added(k.copy_text("x")));
        let n = clip::empty();
        assert_eq!(k.update(n), UpdateOutcome::Skipped(Skip::Unsupported));
        assert_eq!(k.zones(), (vec![], strings(&["x"])));
    }
    fn ck_14() {
        let t = Tree::new();
        let a = t.file(r"t\a.txt");
        let k = ck("CK-14", vec![Fmt::Files(vec![a]), Fmt::Named("Preferred DropEffect".into(), vec![2, 0, 0, 0])]);
        assert_eq!(k.entry("CK-14").unwrap().measure(), Measure::Files { files: 1, folders: 0, unknown: 0 });
    }
    fn ck_15() {
        let t = Tree::new();
        let report = t.file(REPORT);
        let mut k = Kit::new();
        assert!(added(k.copy("files", vec![Fmt::Files(vec![report.clone()]), Fmt::Text(report.clone())])));
        k.tick();
        assert!(code_spans(row("CK-15")[1])[0].ends_with(REPORT));
        assert!(added(k.copy("text", vec![Fmt::Text(report)])));
        assert_eq!(k.normal(), strings(&["text", "files"]));
        let r = k.readouts();
        assert_eq!((r.text, r.files), (1, 1));
    }
    fn ck_16() {
        ck("CK-16", vec![Fmt::Named("HTML Format".into(), b"<p>x</p>".to_vec()), Fmt::Named("Rich Text Format".into(), b"{\\rtf1 x}".to_vec())]);
    }
    fn ck_19() { zero_size("CK-19") }
    fn ck_20() { zero_size("CK-20") }
    fn ck_18() {
        ck("CK-18", vec![Fmt::Named("PNG".into(), vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10])]);
    }

    fn cs_01() { cs("CS-01") }
    fn cs_02() { cs("CS-02") }
    fn cs_03() { cs("CS-03") }
    fn cs_04() { cs("CS-04") }
    fn cs_05() { cs("CS-05") }
    fn cs_06() { cs("CS-06") }
    fn cs_07() { cs("CS-07") }
    fn cs_08() {
        let mut k = Kit::new();
        k.copy_text("abc");
        k.tick();
        k.copy_text("def");
        k.tick();
        let before = k.entry("abc").unwrap();
        let o = k.copy("abc again", vec![Fmt::Text("abc".into()), Fmt::Named("ExcludeClipboardContentFromMonitorProcessing".into(), vec![])]);
        assert_eq!(o, UpdateOutcome::Skipped(Skip::Sensitive));
        assert_eq!(k.normal(), strings(&["def", "abc"]));
        assert_eq!(k.entry("abc").unwrap(), before);
    }
    fn cs_09() { cs("CS-09") }
    fn cs_10() { cs("CS-10") }

    fn cd_01() { cd_sequence("CD-01") }
    fn cd_02() { cd_sequence("CD-02") }
    fn cd_03() { cd_sequence("CD-03") }
    fn cd_04() { cd_sequence("CD-04") }
    fn cd_05() { cd_sequence("CD-05") }
    fn cd_06() { cd_sequence("CD-06") }
    fn cd_07() { cd_sequence("CD-07") }
    fn cd_08() { cd_sequence("CD-08") }
    fn cd_09() {
        let t = Tree::new();
        let one = t.file(r"x\1.txt");
        let two = t.file(r"x\2.txt");
        let mut k = Kit::new();
        assert!(added(k.copy_files("files", &[&one, &two])));
        k.tick();
        k.copy_text("mid");
        k.tick();
        let again = [respelled(&two), one.clone()];
        assert_ne!(again[0], two);
        assert_eq!(k.copy_files("again", &[&again[0], &again[1]]), UpdateOutcome::Decided(Decision::Refreshed(k.id("files"))));
        assert_eq!(k.normal(), strings(&["files", "mid"]));
        let kept: Vec<String> = paths_of(k.content("files")).into_iter().map(|p| p.0).collect();
        assert_eq!(kept, again.to_vec(), "the order of the later copy");
    }
    fn cd_10() {
        let mut k = Kit::new();
        assert!(added(k.copy_image("G", &picture(1, 32, 32))));
        k.tick();
        k.copy_text("mid");
        k.tick();
        assert_eq!(k.copy_image("G again", &picture(1, 32, 32)), UpdateOutcome::Decided(Decision::Refreshed(k.id("G"))));
        assert_eq!(k.normal(), strings(&["G", "mid"]));
    }
    fn cd_11() {
        let mut k = Kit::new();
        let g = picture(1, 32, 32);
        assert!(added(k.copy_image("G", &g)));
        let mut px = g.pixels().to_vec();
        px[4 * 100] ^= 1;
        let g2 = ImageBody::new(32, 32, px, Alpha::Declared).unwrap();
        assert!(added(k.copy_image("G'", &g2)));
        assert_eq!(k.readouts().image, 2);
    }
    fn cd_12() {
        let t = Tree::new();
        let n = t.file(r"x\n");
        let mut k = Kit::new();
        assert!(added(k.copy_files("n", &[&n])));
        assert_eq!(paths_of(k.content("n"))[0].1, PathKind::File);
        k.tick();
        fs::remove_file(&n).unwrap();
        fs::create_dir(&n).unwrap();
        assert_eq!(k.copy_files("n again", &[&n]), UpdateOutcome::Decided(Decision::Refreshed(k.id("n"))));
        assert_eq!(k.readouts().total, 1);
        assert_eq!(k.entry("n").unwrap().measure(), Measure::Files { files: 0, folders: 1, unknown: 0 });
        assert_eq!(paths_of(k.content("n"))[0].1, PathKind::Folder);
    }
    fn cd_13() {
        let t = Tree::new();
        let gone = t.path(r"gone\A.txt");
        assert!(!Path::new(&gone).exists());
        let mut k = Kit::new();
        assert!(added(k.copy_files("gone", &[&gone])));
        assert_eq!(paths_of(k.content("gone"))[0].1, PathKind::Unknown);
        k.tick();
        let other = t.path(r"GONE\a.TXT");
        assert_eq!(k.copy_files("again", &[&other]), UpdateOutcome::Decided(Decision::Refreshed(k.id("gone"))));
        assert_eq!(k.readouts().total, 1);
    }

    fn cl_01() { cl_sequence("CL-01") }
    fn cl_02() { cl_sequence("CL-02") }
    fn cl_03() { cl_sequence("CL-03") }
    fn cl_04() { cl_sequence("CL-04") }
    fn cl_05() {
        let mut k = e1();
        at(&mut k, kit::T0.plus(Time::DAY));
        assert!(shown(&k, "E1"), "exactly 24 hours is not expired");
        expires_on_its_own(&mut k, kit::T0.plus(Time::DAY + MINUTE));
        assert!(!shown(&k, "E1"));
        assert_eq!(k.readouts().total, 0);
        assert_eq!(k.take("E1").result, Err(Refusal::Gone));
    }
    fn cl_06() {
        let mut k = e1();
        k.pin("E1").unwrap();
        at(&mut k, kit::T0.plus(2 * Time::DAY));
        assert_eq!(k.zones().0, strings(&["E1"]));
    }
    fn cl_07() {
        let mut k = e1();
        at(&mut k, kit::T0.plus(23 * Time::HOUR));
        assert_eq!(k.copy_text("E1"), UpdateOutcome::Decided(Decision::Refreshed(k.id("E1"))));
        at(&mut k, kit::T0.plus(30 * Time::HOUR));
        assert!(shown(&k, "E1"));
        expires_on_its_own(&mut k, kit::T0.plus(47 * Time::HOUR + MINUTE));
        assert!(!shown(&k, "E1"));
    }
    fn cl_08() {
        let mut k = e1();
        k.pin("E1").unwrap();
        at(&mut k, kit::T0.plus(72 * Time::HOUR));
        k.unpin("E1").unwrap();
        assert_eq!(k.zones(), (vec![], strings(&["E1"])));
        expires_on_its_own(&mut k, kit::T0.plus(96 * Time::HOUR + MINUTE));
        assert!(!shown(&k, "E1"));
    }
    fn cl_09() {
        let mut k = e1();
        at(&mut k, kit::T0.plus(-10 * Time::DAY));
        assert!(shown(&k, "E1"));
        assert_eq!(k.readouts().total, 1);
    }
    fn cl_10() {
        let mut k = e1();
        let id = k.id("E1");
        expires_on_its_own(&mut k, kit::T0.plus(Time::DAY + MINUTE));
        assert!(!shown(&k, "E1"));
        at(&mut k, kit::T0.plus(Time::HOUR));
        assert!(!shown(&k, "E1"), "the clock set back does not bring it back");
        assert_eq!(k.take("E1").result, Err(Refusal::Gone));
        assert!(k.engine().content(id).is_none(), "its content is deleted");
        // Nor does a restart.
        k.restart();
        assert!(!shown(&k, "E1"));
    }

    fn cg_03() {
        let n = first_number(row("CG-03")[1]) as usize;
        assert!(row("CG-03")[2].starts_with("收录"));
        let mut k = Kit::new();
        assert!(added(k.copy("甲", vec![Fmt::Text("甲".repeat(n))])));
        assert_eq!(text_of(k.content("甲")).chars().count(), n);
    }
    fn cg_04() {
        let n = first_number(row("CG-04")[1]) as usize;
        assert!(row("CG-04")[2].starts_with("不收录"));
        let mut k = Kit::new();
        assert_eq!(k.copy("甲", vec![Fmt::Text("甲".repeat(n))]), UpdateOutcome::Skipped(Skip::TooLarge));
        assert_eq!(k.readouts().total, 0);
    }
    fn cg_05() {
        let (w, h) = dims(row("CG-05")[1]);
        assert!(row("CG-05")[2].starts_with("收录"));
        let mut k = Kit::new();
        let img = ImageBody::new(w, h, vec![0x40; (w * h * 4) as usize], Alpha::Declared).unwrap();
        assert!(added(k.copy_image("big", &img)));
        assert_eq!(k.entry("big").unwrap().measure(), Measure::Image { width: w, height: h });
    }
    fn cg_06() {
        let (w, h) = dims(row("CG-06")[1]);
        assert!(row("CG-06")[2].starts_with("不收录"));
        let mut k = Kit::new();
        // A bitmap handle whose pixels were never set: refused on its size alone.
        assert_eq!(k.copy("big", vec![Fmt::BlankBitmap { width: w, height: h }]), UpdateOutcome::Skipped(Skip::TooLarge));
        assert_eq!(k.readouts().total, 0);
    }
    fn cg_07() {
        let n = first_number(row("CG-07")[1]);
        assert!(row("CG-07")[2].starts_with("收录"));
        let t = Tree::new();
        let paths: Vec<String> = (1..=n).map(|i| t.file(&format!(r"t\{i}.txt"))).collect();
        let mut k = Kit::set_up(|s| s.file_list_limit = 3);
        assert!(added(k.copy("list", vec![Fmt::Files(paths)])));
    }
    fn cg_08() {
        let n = first_number(row("CG-08")[1]);
        assert!(row("CG-08")[2].starts_with("不收录"));
        let t = Tree::new();
        let paths: Vec<String> = (1..=n).map(|i| t.file(&format!(r"t\{i}.txt"))).collect();
        let mut k = Kit::set_up(|s| s.file_list_limit = 3);
        assert_eq!(k.copy("list", vec![Fmt::Files(paths)]), UpdateOutcome::Skipped(Skip::TooLarge));
        assert_eq!(k.readouts().total, 0);
    }
    fn cg_09() { cg_sequence("CG-09") }
    fn cg_10() { cg_sequence("CG-10") }
    fn cg_11() { cg_sequence("CG-11") }
    fn cg_12() { cg_sequence("CG-12") }
    fn cg_13() { cg_sequence("CG-13") }
    fn cg_14() { cg_sequence("CG-14") }
    fn cg_15() { cg_sequence("CG-15") }
    fn cg_16() { cg_sequence("CG-16") }
    fn cg_17() { cg_sequence("CG-17") }
    fn cg_18() {
        let mut k = Kit::set_up(|s| {
            s.max_items = 2;
            s.image_total = 4_000_000;
        });
        k.copy_text("T1");
        k.tick();
        k.copy_image("I1", &picture(1, SIDE, SIDE));
        k.tick();
        k.copy_image("I2", &picture(2, SIDE, SIDE));
        assert_eq!(k.normal(), paragraph_normal("CG-18"));
    }
    fn cg_19() {
        let mut k = Kit::new();
        k.copy_text("T1");
        k.tick();
        k.copy_image("I1", &picture(1, SIDE, SIDE));
        k.tick();
        k.copy_image("I2", &picture(2, SIDE, SIDE));
        k.settings(|s| {
            s.max_items = 2;
            s.image_total = 4_000_000;
        })
        .unwrap();
        assert_eq!(k.normal(), paragraph_normal("CG-19"));
    }

    fn ct_11() {
        // The launcher's data files beside the clipboard's, in the same data folder.
        let k0 = Kit::new();
        let data = k0.data.path().to_path_buf();
        let settings = data.join("settings.json");
        let user = data.join("userdata.json");
        fs::write(&settings, br#"{"hotkey":"alt+space"}"#).unwrap();
        fs::write(&user, br#"{"pinned":["a"],"recent":["b"],"learning":{"a":3}}"#).unwrap();
        let before = (fs::read(&settings).unwrap(), fs::read(&user).unwrap());
        let mut k = k0;
        k.copy_text("A");
        k.pin("A").unwrap();
        k.copy_text("B");
        assert_eq!(k.clear(None, true), Ok(2));
        assert_eq!(k.zones(), (vec![], vec![]));
        k.stop();
        assert_eq!((fs::read(&settings).unwrap(), fs::read(&user).unwrap()), before, "the launcher's data is unchanged");
    }

    fn cr_02() {
        let mut k = Kit::new();
        assert!(added(k.copy_text("before")));
        k.stop();
        // `offline` is copied while the program is not running.
        k.writer.text("offline");
        k.restart();
        assert!(k.settle(300).iter().all(|e| !matches!(e, Event::Update { .. })), "nothing is handled at start");
        assert_eq!(k.zones(), (vec![], strings(&["before"])));
    }
    fn cr_03() {
        let mut k = Kit::new();
        assert!(added(k.copy_text("before")));
        k.stop();
        k.writer.text("offline");
        k.restart();
        assert_eq!(k.zones(), (vec![], strings(&["before"])));
        k.tick();
        assert!(added(k.copy_text("offline")));
        assert_eq!(k.normal(), strings(&["offline", "before"]));
    }
    fn cr_04() {
        let mut k = Kit::new();
        k.copy_text("existing");
        k.tick();
        k.settings(|s| s.record = false).unwrap();
        assert_eq!(k.copy_text("paused"), UpdateOutcome::Skipped(Skip::Off));
        let r = k.take("existing");
        assert!(r.result.is_ok(), "{r:?}");
        assert_eq!(clip::reading(clip::text).as_deref(), Some("existing"));
        // Something else is copied while recording is off, then recording is switched on: neither is collected.
        let paused = k.writer.text("paused");
        assert_eq!(k.update(paused), UpdateOutcome::Skipped(Skip::Off));
        k.settings(|s| s.record = true).unwrap();
        k.engine().catch_up();
        assert!(k.settle(300).iter().all(|e| !matches!(e, Event::Update { outcome: UpdateOutcome::Decided(_), .. })), "paused is not collected late");
        k.tick();
        assert!(added(k.copy_text("resumed")));
        assert_eq!(k.normal(), strings(&["resumed", "existing"]));
    }
    fn cr_08() {
        // Two ways to make the history unreadable without deleting it, as the store's own test of CR-08 does:
        // the log's head (the start sets the log aside) and the records themselves (the log stays in place).
        for head in [true, false] {
            let mut k = Kit::new();
            for t in ["k1", "k2", "k3"] {
                assert!(added(k.copy_text(t)), "{t}");
                k.tick();
            }
            k.stop();
            let dir = k.data.path().join("clipboard");
            let path = dir.join("history.log");
            let mut log = fs::read(&path).unwrap();
            if head {
                log[0] ^= 0xFF;
                log[24] ^= 0xFF;
            } else {
                for t in ["k1", "k2", "k3"] {
                    let needle: Vec<u8> = t.encode_utf16().flat_map(u16::to_le_bytes).collect();
                    let at = log.windows(needle.len()).position(|w| w == needle).expect("the record");
                    log[at] ^= 0x20;
                }
            }
            fs::write(&path, &log).unwrap();
            k.restart();
            assert_eq!(k.engine().open_report().set_aside.is_some(), head, "head: {head}");
            assert_eq!(k.zones(), (vec![], vec![]), "the history is empty; head: {head}");
            let r1 = k.readouts().disk_bytes;
            k.stop();
            // Taken away where the start left it: the set-aside file beside the log. Damage inside the log is
            // not separable from it; the start's compaction dropped it there already.
            let aside: Vec<PathBuf> = fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("history.log.unreadable-"))
                .map(|e| e.path())
                .collect();
            assert_eq!(aside.len(), usize::from(head));
            for a in &aside {
                fs::remove_file(a).unwrap();
            }
            k.restart();
            assert_eq!(k.zones(), (vec![], vec![]));
            let r2 = k.readouts().disk_bytes;
            assert_eq!(r1, r2, "R1 = R2; head: {head}");
            k.tick();
            assert!(added(k.copy_text("k4")), "collecting goes on; head: {head}");
        }
    }
    fn cr_05_rounds_01_to_08() { cr_05_rounds(1..=8) }
    fn cr_05_rounds_09_to_16() { cr_05_rounds(9..=16) }
    fn cr_05_rounds_17_to_24() { cr_05_rounds(17..=24) }
    fn cr_05_rounds_25_to_32() { cr_05_rounds(25..=32) }
    fn cr_07() {
        let mut k = Kit::new();
        // The other program writes `locked` and keeps the clipboard busy past the read deadline.
        let hold = ft_clip_win::engine::READ_DEADLINE_MS + 700;
        let locked = k.writer.put_then_hold(vec![Fmt::Text("locked".into())], hold);
        let o = k.update(locked);
        assert!(matches!(o, UpdateOutcome::GaveUp | UpdateOutcome::Decided(Decision::Added(_))), "{o:?}");
        println!("cr_07: locked -> {o:?}");
        std::thread::sleep(std::time::Duration::from_millis(hold));
        k.tick();
        assert!(added(k.copy_text("after")));
        assert_eq!(k.normal()[0], "after");
    }
}

/// CR-05: 20 copies 0.1 s apart, each round on a fresh history; the 20 front rows are the copies newest first.
fn cr_05_rounds(rounds: std::ops::RangeInclusive<u32>) {
    for round in rounds {
        let mut k = Kit::new();
        let mut seqs = Vec::new();
        for i in 1..=20 {
            seqs.push(k.writer.text(&format!("n{i:02}")));
            k.tick();
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        for (i, s) in seqs.into_iter().enumerate() {
            let o = k.update(s);
            match o {
                UpdateOutcome::Decided(Decision::Added(id)) => {
                    k.labels.insert(id, format!("n{:02}", i + 1));
                }
                other => panic!("round {round}: n{:02}: {other:?}", i + 1),
            }
        }
        let want: Vec<String> = (1..=20).rev().map(|i| format!("n{i:02}")).collect();
        assert_eq!(k.normal()[..20], want[..], "round {round}");
    }
}

/// The H ids of plan 4.1, read from its table, each with a test above.
#[test]
fn every_h_vector_of_plan_4_1_has_a_test() {
    const PLAN: &str = include_str!("../../../docs/02-clipboard/plan.md");
    const SRC: &str = include_str!("h_vectors.rs");
    let table: Vec<&str> = PLAN.lines().filter(|l| l.starts_with("| ") && l.contains(" to ") && l.split('|').count() == 7).collect();
    let mut want = Vec::new();
    for line in table {
        let c: Vec<&str> = line.split('|').map(str::trim).collect();
        let (group, h) = (c[1], c[3]);
        let Some((first, _)) = group.split_once('-') else { continue };
        if !first.chars().all(|ch| ch.is_ascii_uppercase()) || h.is_empty() {
            continue;
        }
        let last = first_number(&group[group.find(" to ").unwrap()..]) as u32;
        let h = h.split(" (").next().unwrap();
        let ids: Vec<u32> = if h == "all" {
            (1..=last).collect()
        } else {
            h.split(", ")
                .flat_map(|part| match part.split_once(" to ") {
                    Some((a, b)) => (a.parse::<u32>().unwrap()..=b.parse().unwrap()).collect::<Vec<_>>(),
                    None => vec![part.parse().unwrap()],
                })
                .collect()
        };
        want.extend(ids.into_iter().map(|n| format!("{first}-{n:02}")));
    }
    let count_row = PLAN.lines().find(|l| l.starts_with("| **Count")).expect("the count row");
    let h_count = first_number(count_row.split('|').nth(3).unwrap()) as usize;
    assert_eq!(want.len(), h_count, "the H ids add up to the table's count: {want:?}");
    // The tests of this file, by the id each names.
    let mut tested: Vec<String> = SRC
        .lines()
        .filter_map(|l| l.trim().strip_prefix("fn "))
        .filter_map(|l| l.split('(').next())
        .filter(|n| n.len() >= 5 && n.as_bytes()[2] == b'_' && n[3..5].chars().all(|c| c.is_ascii_digit()))
        .map(|n| n[..5].to_uppercase().replace('_', "-"))
        .collect();
    tested.sort();
    tested.dedup();
    want.sort();
    assert_eq!(tested, want, "every H id of plan 4.1 has a test, and no other id");
}
