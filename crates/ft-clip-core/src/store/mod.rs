//! The store of the history as byte work (plan 1.3): the records of `history.log`, the files of `blobs\`, the
//! steps that keep a change or kill an item, loading with recovery, the sweep and compaction. Nothing here
//! touches a file: the Windows crate reads and writes the bytes and runs the [`ledger::Step`]s.
//!
//! On-disk layout, under `<data folder>\clipboard\`:
//! - `history.log`: a head and framed records ([`frame`], [`record`]);
//! - `blobs\<id>.txt`, `blobs\<id>.px`, `blobs\<id>.th`: large texts, pixels and thumbnails ([`blob`]).

pub mod blob;
mod bytes;
pub mod compact;
pub mod crc;
pub mod frame;
pub mod ledger;
pub mod load;
pub mod record;
