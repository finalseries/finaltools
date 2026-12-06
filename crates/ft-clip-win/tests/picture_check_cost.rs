//! What checking a picture's kept pixels costs (REQ-243): the time and the bytes read to stream one 1920 × 1080
//! pixel file against its checksum, and nine of them, a first screen of picture rows. A measurement for the
//! owner's choice, not a check: ignored by default, run on purpose with
//!
//! ```text
//! cargo test --release -p ft-clip-win --test picture_check_cost -- --ignored --nocapture
//! ```
//!
//! The files were just written, so they are read from the system's file cache; a read from the disk itself
//! adds the disk's time for the same bytes.

mod support;

use std::time::Instant;

use ft_clip_core::capture::Decision;
use ft_clip_core::content::Content;
use ft_clip_core::model::ItemId;
use ft_clip_core::settings::ClipSettings;
use ft_clip_core::store::blob::{BlobKind, BlobName};
use ft_clip_win::store::{FileStore, Opened};
use support::*;

const ROWS: usize = 9;
const ROUNDS: usize = 5;

fn id_of(d: Decision) -> ItemId {
    match d {
        Decision::Added(id) | Decision::Refreshed(id) => id,
        other => panic!("not kept: {other:?}"),
    }
}

#[test]
#[ignore = "a measurement, run on purpose"]
fn the_cost_of_checking_picture_pixels() {
    let dir = TempDir::new("check-cost");
    let mut ids: Vec<ItemId> = Vec::new();
    {
        let Opened { mut store, mut history, .. } = FileStore::open(dir.path(), ClipSettings::default());
        for k in 0..ROWS as u32 {
            ids.push(id_of(copy(&mut history, &mut store, &Content::Image(picture(k + 1, 1920, 1080)), T0)));
        }
    }
    let bytes = |id: ItemId| std::fs::metadata(dir.path().join("blobs").join(BlobName::new(id, BlobKind::Pixels).file_name())).unwrap().len();
    let mut one = Vec::new();
    let mut screen = Vec::new();
    for _ in 0..ROUNDS {
        // A fresh start each round, so no answer is remembered.
        let Opened { mut store, .. } = FileStore::open(dir.path(), ClipSettings::default());
        let t = Instant::now();
        assert!(store.check_image(ids[0]));
        one.push(t.elapsed().as_secs_f64() * 1000.0);
        let Opened { mut store, .. } = FileStore::open(dir.path(), ClipSettings::default());
        let t = Instant::now();
        for id in &ids {
            assert!(store.check_image(*id));
        }
        screen.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let fmt = |v: &[f64]| v.iter().map(|x| format!("{x:.1}")).collect::<Vec<_>>().join(" ");
    println!("one 1920 x 1080 pixel file: {} bytes read; ms per check over {ROUNDS} rounds: {}", bytes(ids[0]), fmt(&one));
    println!("{ROWS} of them, a first screen of picture rows: {} bytes read; ms over {ROUNDS} rounds: {}", ids.iter().map(|i| bytes(*i)).sum::<u64>(), fmt(&screen));
}
