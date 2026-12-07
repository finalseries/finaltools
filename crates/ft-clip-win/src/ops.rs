//! The history window's commands, run off the window's thread in the order given (plan 1.6): a take may wait up
//! to the write deadline (REQ-286), a clear may remove thousands of items, and the paste waits for the origin to
//! come to the front. Each answer is queued, then the window is told by a posted message.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Instant;

use ft_clip_core::history::{Clear, Refusal};
use ft_clip_core::model::ItemId;
use ft_clip_core::settings::TakeMode;

use crate::engine::{Engine, TakeReply};
use crate::paste::{deliver, Delivered};

/// A command of the history window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// `ticket` comes back with the answer, so the window can tell it from an earlier take's.
    Take { ticket: u64, id: ItemId, mode: TakeMode },
    Pin(ItemId),
    Unpin(ItemId),
    Delete(ItemId),
    Clear(Clear),
    /// After a take that wrote: wait for `origin` to be in front, then paste or only settle the held modifiers
    /// (REQ-279, REQ-280, REQ-284). `origin` is a window handle.
    Deliver { origin: Option<isize>, paste: bool },
}

/// The answer to an [`Op`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    Take { ticket: u64, id: ItemId, reply: TakeReply },
    /// A pin, unpin, delete or clear; the change itself reaches the window as the engine's change message.
    Changed(Result<(), Refusal>),
    Delivered { paste: bool, outcome: Delivered },
}

/// The thread that runs the commands. It ends when [`Ops::stop`] is called or the value is dropped.
pub struct Ops {
    tx: Option<Sender<Op>>,
    rx: Receiver<Done>,
    thread: Option<JoinHandle<()>>,
}

impl Ops {
    /// Starts the thread; `notify` is the window and message posted after each answer is queued.
    pub fn start(engine: Arc<Engine>, notify: (isize, u32)) -> Option<Ops> {
        let (tx, ops) = mpsc::channel::<Op>();
        let (done, rx) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("clip-ops".into())
            .spawn(move || {
                // When the last take's write to the clipboard completed: the paste's floor counts from it.
                let mut written: Option<Instant> = None;
                for op in ops {
                    let answer = run(&engine, op, &mut written);
                    if done.send(answer).is_err() {
                        break;
                    }
                    crate::sys::post(notify.0, notify.1);
                }
            })
            .ok()?;
        Some(Ops { tx: Some(tx), rx, thread: Some(thread) })
    }

    /// Queues a command; false when the thread has ended.
    pub fn send(&self, op: Op) -> bool {
        self.tx.as_ref().is_some_and(|t| t.send(op).is_ok())
    }

    /// The answers queued so far.
    pub fn answers(&self) -> Vec<Done> {
        self.rx.try_iter().collect()
    }

    /// Lets the queued commands finish, then joins the thread.
    pub fn stop(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Ops {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(engine: &Engine, op: Op, written: &mut Option<Instant>) -> Done {
    match op {
        Op::Take { ticket, id, mode } => {
            let reply = engine.take(id, mode);
            *written = reply.result.is_ok().then(Instant::now);
            Done::Take { ticket, id, reply }
        }
        Op::Pin(id) => Done::Changed(engine.pin(id)),
        Op::Unpin(id) => Done::Changed(engine.unpin(id)),
        Op::Delete(id) => Done::Changed(engine.delete(id)),
        Op::Clear(c) => Done::Changed(engine.clear(c).map(|_| ())),
        Op::Deliver { origin, paste } => Done::Delivered { paste, outcome: deliver(origin, paste, written.take()) },
    }
}
