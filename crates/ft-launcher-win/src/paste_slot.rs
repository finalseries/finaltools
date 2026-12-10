//! The paste key's request for the files on the clipboard (03's REQ-328), shared by the window thread and the one
//! reader thread that serves it.
//!
//! - **One request.** A paste key with files on the clipboard wants a read for the clipboard number seen at the key,
//!   under the settings in force at that key. A later paste key, of text or of files, or a hide ends the request in
//!   force; a key of files makes a new one, with its own settings.
//! - **One reader.** A reader started for a request serves, when its read ends, the request then in force: it
//!   publishes its answer only when that request is still the one it read for, and reads again for a newer one,
//!   under that one's settings. A paste key while a reader is out starts no second thread.
//! - **Nothing outlives the showing.** An answer is kept only for the request in force; a hide or a later key drops
//!   it, also when the message announcing it could not be posted. `Debug` shows a count, never a path.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

/// A reader's answer: the paths of the files to attach, or nothing to attach.
pub struct PasteRead(Option<Vec<String>>);

impl fmt::Debug for PasteRead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Some(p) => write!(f, "PasteRead(files: {})", p.len()),
            None => f.write_str("PasteRead(nothing)"),
        }
    }
}

/// A request: its ticket, the clipboard number at its key and the settings in force at its key.
#[derive(Clone)]
pub struct Request<S> {
    ticket: u64,
    number: u32,
    settings: S,
}

struct State<S> {
    tickets: u64,
    /// The request in force.
    wanted: Option<Request<S>>,
    /// A reader thread is out.
    reading: bool,
    /// The answer to the request in force, until the window takes it.
    answer: Option<(u64, PasteRead)>,
}

/// See the module documentation. `S` is the settings a read is made under.
pub struct PasteSlot<S>(Arc<Mutex<State<S>>>);

impl<S> Default for PasteSlot<S> {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State { tickets: 0, wanted: None, reading: false, answer: None })))
    }
}

impl<S> Clone for PasteSlot<S> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<S> fmt::Debug for PasteSlot<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.lock();
        f.debug_struct("PasteSlot").field("wanted", &s.wanted.is_some()).field("reading", &s.reading).field("answer", &s.answer).finish()
    }
}

impl<S> PasteSlot<S> {
    fn lock(&self) -> MutexGuard<'_, State<S>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl<S: Clone> PasteSlot<S> {
    /// A paste key with files on the clipboard, whose number is `number`, under `settings`: ends the request in force
    /// and makes this one. Returns the request a new reader must serve, or `None` when a reader is out (it serves
    /// this one next, under these settings).
    pub fn want(&self, number: u32, settings: S) -> Option<Request<S>> {
        let mut s = self.lock();
        s.tickets += 1;
        let request = Request { ticket: s.tickets, number, settings };
        s.wanted = Some(request.clone());
        s.answer = None;
        if s.reading {
            return None;
        }
        s.reading = true;
        Some(request)
    }

    /// A hide, or a paste key of text: ends the request in force and drops an answer not taken yet.
    pub fn end(&self) {
        let mut s = self.lock();
        s.wanted = None;
        s.answer = None;
    }

    /// The reader could not be started for the request [`PasteSlot::want`] gave: no reader is out.
    pub fn abandon(&self) {
        let mut s = self.lock();
        s.reading = false;
        s.wanted = None;
    }

    /// The reader thread's work: reads with `read` for `first`, then for each newer request in force when a read
    /// ends, each under its own request's settings, until the request in force is the one just read for (its answer
    /// is kept; returns true, for the caller to announce it) or none is (returns false: nothing to announce).
    pub fn serve(&self, first: Request<S>, mut read: impl FnMut(&S, u32) -> Option<Vec<String>>) -> bool {
        let mut request = first;
        loop {
            let files = read(&request.settings, request.number);
            let mut s = self.lock();
            match &s.wanted {
                Some(w) if w.ticket == request.ticket => {
                    s.reading = false;
                    s.answer = Some((request.ticket, PasteRead(files)));
                    return true;
                }
                Some(w) => request = w.clone(),
                None => {
                    s.reading = false;
                    return false;
                }
            }
        }
    }

    /// The window: the files the request in force found, which ends it; `None` when there is no answer for it yet,
    /// or nothing to attach.
    pub fn take(&self) -> Option<Vec<String>> {
        let mut s = self.lock();
        let (ticket, read) = s.answer.take()?;
        if s.wanted.as_ref().is_some_and(|w| w.ticket == ticket) {
            s.wanted = None;
            read.0
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings a request is read under: here only a file limit.
    const LIMIT: u32 = 100;

    fn files(p: &str) -> Option<Vec<String>> {
        Some(vec![p.to_string()])
    }

    #[test]
    fn an_answer_for_the_request_in_force_is_taken_once() {
        let slot = PasteSlot::<u32>::default();
        let first = slot.want(7, LIMIT).expect("a reader starts");
        assert!(slot.serve(first, |_, n| {
            assert_eq!(n, 7, "read for the number at the key");
            files(r"D:\a")
        }));
        assert_eq!(slot.take(), files(r"D:\a"));
        assert_eq!(slot.take(), None, "taken once");
    }

    #[test]
    fn a_read_that_returns_after_a_hide_publishes_nothing() {
        let slot = PasteSlot::<u32>::default();
        let first = slot.want(7, LIMIT).unwrap();
        assert!(!slot.serve(first, |_, _| {
            slot.end();
            files(r"D:\a")
        }));
        assert_eq!(slot.take(), None);
        assert!(slot.lock().answer.is_none(), "nothing kept for anyone");
        assert!(slot.want(8, LIMIT).is_some(), "the reader is done: the next key starts one");
    }

    #[test]
    fn a_hide_drops_an_answer_whose_announcement_was_lost() {
        let slot = PasteSlot::<u32>::default();
        let first = slot.want(7, LIMIT).unwrap();
        assert!(slot.serve(first, |_, _| files(r"D:\a")));
        // The window never got the message; it hides.
        slot.end();
        assert!(slot.lock().answer.is_none());
        assert_eq!(slot.take(), None);
    }

    #[test]
    fn a_read_that_returns_after_a_later_text_paste_key_publishes_nothing() {
        let slot = PasteSlot::<u32>::default();
        let first = slot.want(7, LIMIT).unwrap();
        // A paste key of text ends the request; the box pastes the text.
        assert!(!slot.serve(first, |_, _| {
            slot.end();
            files(r"D:\a")
        }));
        assert_eq!(slot.take(), None);
    }

    #[test]
    fn repeated_keys_start_one_reader_and_only_the_last_key_is_answered() {
        let slot = PasteSlot::<u32>::default();
        let first = slot.want(7, LIMIT).expect("the first key starts the reader");
        let mut numbers = Vec::new();
        let published = slot.serve(first, |_, n| {
            numbers.push(n);
            if n == 7 {
                // Held: the key repeats twice while the first read is out.
                assert!(slot.want(8, LIMIT).is_none(), "no second reader");
                assert!(slot.want(9, LIMIT).is_none(), "no third reader");
                files(r"D:\old")
            } else {
                files(r"D:\new")
            }
        });
        assert!(published);
        assert_eq!(numbers, [7, 9], "the read for 7 is dropped; 8 was ended by 9 before it was read");
        assert_eq!(slot.take(), files(r"D:\new"));
    }

    /// A paste key while a reader is out is read under its own settings, not the first key's: a limit lowered or
    /// raised between the keys holds for the later one.
    #[test]
    fn a_later_key_is_read_under_its_own_settings() {
        for (first_limit, later_limit) in [(100, 1), (1, 100)] {
            let slot = PasteSlot::<u32>::default();
            let first = slot.want(7, first_limit).unwrap();
            let mut reads = Vec::new();
            // Reads two files, as the clipboard's list, under the limit given.
            let published = slot.serve(first, |&limit, n| {
                reads.push((n, limit));
                if n == 7 {
                    assert!(slot.want(8, later_limit).is_none(), "the reader out serves the later key");
                }
                let two = vec![r"D:\a".to_string(), r"D:\b".to_string()];
                (two.len() <= limit as usize).then_some(two)
            });
            assert!(published);
            assert_eq!(reads, [(7, first_limit), (8, later_limit)]);
            let taken = slot.take();
            assert_eq!(taken.is_some(), later_limit >= 2, "the later key's limit decides: {taken:?}");
        }
    }

    #[test]
    fn a_reader_that_could_not_start_leaves_the_slot_free() {
        let slot = PasteSlot::<u32>::default();
        let _ = slot.want(7, LIMIT).unwrap();
        slot.abandon();
        assert!(slot.want(8, LIMIT).is_some());
    }

    #[test]
    fn debug_prints_a_count_never_a_path() {
        let slot = PasteSlot::<u32>::default();
        let first = slot.want(7, LIMIT).unwrap();
        slot.serve(first, |_, _| Some(vec![r"D:\s3cret".into(), r"D:\b".into()]));
        let printed = format!("{slot:?} {:?} {:?}", PasteRead(files(r"D:\s3cret")), PasteRead(None));
        assert!(!printed.contains("s3cret"), "{printed}");
        assert!(printed.contains("files: 2") && printed.contains("PasteRead(nothing)"), "{printed}");
    }
}
