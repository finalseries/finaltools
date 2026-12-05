//! Shared by the window tests: the history session driven over a real history (phase 2) the way the window
//! crate will drive it, with searches answered by the core search, and the screen layout LAYOUT-1 of 01's 4.8.
#![allow(dead_code)]

use ft_clip_core::content::Content;
use ft_clip_core::history::{Refusal, Written};
use ft_clip_core::model::{ItemId, Zone};
use ft_clip_core::search::names::{files_row, search_names, text_row};
use ft_clip_core::search::{hit_ref, search_ref, Item, Query};
use ft_clip_core::session::{Effect, Event, Hit, ItemInfo, Key, Mods, Session, Settings};
use ft_clip_core::settings::TakeMode;
use ft_common::matcher::Matcher;
use ft_common::placement::{Dpi, MonitorInfo, PlaceInput, RectPx};
use ft_common::summon::{Hotkey, SummonGate, SummonPosition};

use crate::common::H;

pub const SPEC_01: &str = include_str!("../../../../specs/01-launcher.md");

pub struct Allow(pub bool);

impl SummonGate for Allow {
    fn allows_summon(&self) -> bool {
        self.0
    }
}

pub fn settings(position: SummonPosition) -> Settings {
    Settings { take: TakeMode::Paste, position, hotkey: ft_clip_core::settings::ClipSettings::HOTKEY }
}

pub const HOTKEY: Hotkey = ft_clip_core::settings::ClipSettings::HOTKEY;

/// A session over a history, and every effect it produced.
pub struct W {
    pub s: Session,
    pub h: H,
    pub at: PlaceInput,
    /// Answer search requests at once; when false they wait in `requests`.
    pub answer: bool,
    pub requests: Vec<ft_clip_core::session::Request>,
    /// What a take's write gives.
    pub write: Result<Written, Refusal>,
    pub log: Vec<Effect>,
}

pub const AT_0: PlaceInput = PlaceInput { pointer_monitor: 0, foreground_monitor: 0 };

impl W {
    pub fn new(h: H, position: SummonPosition, monitors: Vec<MonitorInfo>) -> W {
        let mut w = W {
            s: Session::new(settings(position), monitors, None, Box::new(Allow(true))),
            h,
            at: AT_0,
            answer: true,
            requests: Vec::new(),
            write: Ok(Written { skipped_paths: 0 }),
            log: Vec::new(),
        };
        w.publish();
        w
    }

    /// One monitor of 1920 × 1080 at 100 %, the taskbar at the bottom.
    pub fn plain(h: H) -> W {
        W::new(h, SummonPosition::PointerMonitor, one_monitor())
    }

    /// The history's items as the engine publishes them.
    pub fn infos(&mut self) -> Vec<ItemInfo> {
        let (pinned, normal) = self.h.zones();
        let mut out = Vec::new();
        for (zone, labels) in [(Zone::Pinned, pinned), (Zone::Normal, normal)] {
            for l in labels {
                let id = self.h.id(&l);
                let kind = self.h.store.bodies[&id].kind();
                out.push(ItemInfo { id, kind, zone });
            }
        }
        out
    }

    pub fn publish(&mut self) -> Vec<Effect> {
        let infos = self.infos();
        self.ev(Event::HistoryChanged(infos))
    }

    /// Feeds one event and carries out what it asks of the engine and the worker; returns its own effects.
    pub fn ev(&mut self, e: Event) -> Vec<Effect> {
        let fx = self.s.handle(e);
        self.log.extend(fx.iter().cloned());
        for f in &fx {
            self.carry(f.clone());
        }
        fx
    }

    fn carry(&mut self, f: Effect) {
        match f {
            Effect::Search(req) => {
                if self.answer {
                    let found = self.search(&req);
                    self.ev(found);
                } else {
                    self.requests.push(req);
                }
            }
            Effect::Take { id, .. } => {
                let write = self.write;
                let now = self.h.now;
                let r = self.h.h.take(id, now, &mut self.h.store, |_| write);
                self.ev(Event::TakeDone(r));
            }
            Effect::Pin(id) => {
                let now = self.h.now;
                let r = self.h.h.pin(id, now, &mut self.h.store);
                self.after(r);
            }
            Effect::Unpin(id) => {
                let now = self.h.now;
                let r = self.h.h.unpin(id, now, &mut self.h.store);
                self.after(r);
            }
            Effect::Delete(id) => {
                let now = self.h.now;
                let r = self.h.h.delete(id, now, &mut self.h.store);
                self.after(r);
            }
            Effect::Clear(c) => {
                let now = self.h.now;
                let r = self.h.h.clear(c, now, &mut self.h.store).map(|_| ());
                self.after(r);
            }
            _ => {}
        }
    }

    fn after(&mut self, r: Result<(), Refusal>) {
        match r {
            Ok(()) => {
                self.publish();
            }
            Err(e) => {
                self.ev(Event::Refused(e));
            }
        }
    }

    /// The worker's answer to a request: the reference search, with row text for each hit.
    pub fn search(&mut self, req: &ft_clip_core::session::Request) -> Event {
        let infos = self.infos();
        let items: Vec<Item> = infos
            .iter()
            .map(|i| Item { id: i.id, kind: i.kind, names: search_names(&self.h.store.bodies[&i.id]) })
            .collect();
        let q = Query::parse(&req.query);
        let mut m = Matcher::new();
        let hits = search_ref(q.as_ref(), req.filter, &items, &mut m)
            .into_iter()
            .map(|(id, hit)| Hit { id, text: hit.map(|h| self.row_text(id, h.name, &h.marks)) })
            .collect();
        Event::Found { generation: req.generation, hits }
    }

    fn row_text(&self, id: ItemId, name: usize, marks: &[u32]) -> ft_clip_core::search::names::RowText {
        match &self.h.store.bodies[&id] {
            Content::Text(t) => text_row(t.units(), marks),
            Content::Files(f) => files_row(f.paths(), Some((name, marks))),
            Content::Image(_) => unreachable!("an image never hits"),
        }
    }

    /// Answers the waiting request `i` (in the order they were made).
    pub fn answer_request(&mut self, i: usize) -> Vec<Effect> {
        let req = self.requests[i].clone();
        let found = self.search(&req);
        self.ev(found)
    }

    pub fn summon(&mut self) -> Vec<Effect> {
        let at = self.at;
        self.ev(Event::Hotkey { focused: false, at })
    }

    pub fn toggle(&mut self) -> Vec<Effect> {
        let at = self.at;
        self.ev(Event::Hotkey { focused: true, at })
    }

    pub fn key(&mut self, key: Key) -> Vec<Effect> {
        self.ev(Event::Key { key, mods: Mods::NONE, composing: false })
    }

    pub fn chord(&mut self, key: Key, mods: Mods) -> Vec<Effect> {
        self.ev(Event::Key { key, mods, composing: false })
    }

    pub fn type_text(&mut self, t: &str) -> Vec<Effect> {
        self.ev(Event::TextChanged(t.to_string()))
    }

    /// The labels of the listed rows.
    pub fn rows(&self) -> Vec<String> {
        self.s.view().rows.iter().map(|r| self.h.labels[&r.id].clone()).collect()
    }

    /// The highlighted row, counted from 1, and its label.
    pub fn highlighted(&self) -> Option<(usize, String)> {
        let v = self.s.view();
        v.selected.map(|s| (s + 1, self.h.labels[&v.rows[s].id].clone()))
    }

    pub fn copy(&mut self, label: &str) {
        self.h.now = self.h.now.plus(1_000);
        self.h.copy_text(label);
        self.publish();
    }

    pub fn row_hits(&self, label: &str, q: &str) -> bool {
        let id = self.h.id(label);
        hit_ref(&Query::parse(q).unwrap(), &search_names(&self.h.store.bodies[&id]), &mut Matcher::new()).is_some()
    }
}

/// A history of texts copied in order, so the list shows them last first.
pub fn texts(labels: &[&str]) -> H {
    let mut h = H::new();
    for l in labels {
        h.now = h.now.plus(1_000);
        h.copy_text(l);
    }
    h
}

/// Five items; the list shows them as 1 to 5.
pub fn five() -> W {
    let mut w = W::plain(texts(&["epsilon", "delta", "gamma", "beta", "alpha"]));
    w.summon();
    w
}

pub fn shown(fx: &[Effect]) -> Option<ft_common::placement::Placement> {
    fx.iter().find_map(|e| match e {
        Effect::Show { placement, .. } => Some(*placement),
        _ => None,
    })
}

pub fn one_monitor() -> Vec<MonitorInfo> {
    let b = RectPx { left: 0, top: 0, right: 1920, bottom: 1080 };
    vec![MonitorInfo { primary: true, bounds: b, work: RectPx { bottom: 1032, ..b }, dpi: Dpi(96) }]
}

// ---- LAYOUT-1 -----------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct LayoutMonitor {
    pub id: String,
    pub primary: bool,
    pub origin: [i32; 2],
    pub size: [i32; 2],
    pub scale: f64,
    pub taskbar: String,
}

fn num_list(line: &str, key: &str) -> Vec<f64> {
    let at = line.find(&format!("\"{key}\": [")).unwrap() + key.len() + 5;
    let end = line[at..].find(']').unwrap() + at;
    line[at..end].split(',').map(|n| n.trim().parse().unwrap()).collect()
}

fn scalar<'a>(line: &'a str, key: &str) -> &'a str {
    let at = line.find(&format!("\"{key}\": ")).unwrap() + key.len() + 4;
    let rest = &line[at..];
    let end = rest.find([',', '}']).unwrap();
    rest[..end].trim().trim_matches('"')
}

/// LAYOUT-1, read from 01's 4.8.
pub fn layout_1() -> Vec<LayoutMonitor> {
    let start = SPEC_01.find("屏幕布局 LAYOUT-1").unwrap();
    let block = &SPEC_01[start..];
    let block = &block[..block.find("\n```\n").unwrap()];
    let out: Vec<LayoutMonitor> = block
        .lines()
        .filter(|l| l.contains("\"id\": \"M"))
        .map(|l| {
            let o = num_list(l, "origin");
            let s = num_list(l, "size");
            LayoutMonitor {
                id: scalar(l, "id").to_string(),
                primary: scalar(l, "primary") == "true",
                origin: [o[0] as i32, o[1] as i32],
                size: [s[0] as i32, s[1] as i32],
                scale: scalar(l, "scale").parse().unwrap(),
                taskbar: scalar(l, "taskbar").to_string(),
            }
        })
        .collect();
    assert_eq!(out.len(), 3);
    out
}

/// Taskbar thickness used for the test layouts, in logical units (as 01's tests use).
pub const TASKBAR_DIP: i32 = 48;

pub fn monitor_info(m: &LayoutMonitor) -> MonitorInfo {
    let dpi = (m.scale * 96.0).round() as u32;
    let bounds = RectPx { left: m.origin[0], top: m.origin[1], right: m.origin[0] + m.size[0], bottom: m.origin[1] + m.size[1] };
    let bar = (TASKBAR_DIP as f64 * m.scale).round() as i32;
    let mut work = bounds;
    match m.taskbar.as_str() {
        "bottom" => work.bottom -= bar,
        "top" => work.top += bar,
        "left" => work.left += bar,
        "right" => work.right -= bar,
        "none" => {}
        other => panic!("taskbar {other}"),
    }
    MonitorInfo { primary: m.primary, bounds, work, dpi: Dpi(dpi) }
}

pub fn monitors(layout: &[LayoutMonitor]) -> Vec<MonitorInfo> {
    layout.iter().map(monitor_info).collect()
}

/// A history of one text on LAYOUT-1.
pub fn on_layout(position: SummonPosition) -> W {
    W::new(texts(&["test"]), position, monitors(&layout_1()))
}

/// Inside the work area of `m`; centred within one pixel when `centred`.
pub fn assert_placed(p: &ft_common::placement::Placement, m: &MonitorInfo, centred: bool) {
    let r = p.max_rect();
    assert!(m.work.contains(&r), "{r:?} not inside {:?}", m.work);
    if centred {
        let (wc, rc) = (m.work.left + m.work.right, r.left + r.right);
        assert!((wc - rc).abs() <= 2, "centre {rc}/2 vs {wc}/2");
    }
}

/// W at a scale, rounded to the pixel (WIN-02).
pub fn scaled(dpi: u32) -> i32 {
    ((ft_clip_core::session::layout::WIDTH_DIP as f64) * dpi as f64 / 96.0).round() as i32
}
