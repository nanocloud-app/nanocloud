//! What is waiting to become a thumbnail, and what is not worth trying.
//!
//! The newest request is served first. A browser asks for what is scrolled
//! into view, so when requests pile up, the latest ones are what the user is
//! looking at and the oldest are what they scrolled past. The queue is
//! bounded: when it is full, the oldest job is given up.
//!
//! Requests for the same version of the same file share one job.

use std::{
    collections::{HashSet, VecDeque},
    fs::Metadata,
    path::PathBuf,
    sync::Arc,
};

use tokio::sync::oneshot;

use super::render::Thumb;
use crate::fs::ops;

/// One version of one file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    /// The resolved, absolute path.
    pub path: PathBuf,
    pub size: u64,
    /// Modification time in unix seconds, as folder listings report it.
    pub mtime: Option<i64>,
}

impl Key {
    pub fn of(path: PathBuf, metadata: &Metadata) -> Self {
        Self {
            path,
            size: metadata.len(),
            mtime: ops::modified_unix(metadata),
        }
    }
}

/// The answer to a request.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// Made from this version of the file, which can be newer than the one
    /// asked for.
    Thumb {
        thumb: Arc<Thumb>,
        size: u64,
        mtime: Option<i64>,
    },
    /// This file gets no thumbnail: unsupported, invalid, too large, or it
    /// stopped the helper.
    NoThumbnail,
    /// Not now; asking again later may work.
    Busy,
    /// The program file was replaced; only a restart helps.
    RestartNeeded,
}

pub type Waiter = oneshot::Sender<Outcome>;

struct Job {
    key: Key,
    /// The path inside the storage, for log messages.
    name: String,
    waiters: Vec<Waiter>,
}

impl Job {
    fn answer(self, outcome: &Outcome) {
        for waiter in self.waiters {
            // The request may be gone by now.
            let _ = waiter.send(outcome.clone());
        }
    }

    /// Whether any request still waits for it.
    fn wanted(&self) -> bool {
        self.waiters.iter().any(|waiter| !waiter.is_closed())
    }
}

pub struct Queue {
    /// Oldest first: the last one is served next.
    waiting: VecDeque<Job>,
    /// The job being worked on, so that new requests for it join it.
    running: Option<Job>,
    limit: usize,
}

impl Queue {
    pub fn new(limit: usize) -> Self {
        Self {
            waiting: VecDeque::new(),
            running: None,
            limit,
        }
    }

    /// Adds a request.
    pub fn push(&mut self, key: Key, name: String, waiter: Waiter) {
        if let Some(job) = self.running.as_mut().filter(|job| job.key == key) {
            job.waiters.push(waiter);
            return;
        }
        let job = match self.waiting.iter().position(|job| job.key == key) {
            // Asked for again, so it is on screen now: back to the front.
            Some(index) => self.waiting.remove(index).map(|mut job| {
                job.waiters.push(waiter);
                job
            }),
            None => Some(Job {
                key,
                name,
                waiters: vec![waiter],
            }),
        };
        self.waiting.extend(job);
        if self.waiting.len() > self.limit {
            self.waiting.retain(Job::wanted);
        }
        if self.waiting.len() > self.limit
            && let Some(oldest) = self.waiting.pop_front()
        {
            oldest.answer(&Outcome::Busy);
        }
    }

    /// Takes the newest job that somebody still waits for, and returns its
    /// file.
    pub fn start_next(&mut self) -> Option<(Key, String)> {
        while let Some(job) = self.waiting.pop_back() {
            if job.wanted() {
                let file = (job.key.clone(), job.name.clone());
                self.running = Some(job);
                return Some(file);
            }
        }
        None
    }

    /// Answers everyone who waits for the running job.
    pub fn finish(&mut self, outcome: &Outcome) {
        if let Some(job) = self.running.take() {
            job.answer(outcome);
        }
    }

    /// Gives up every job, the running one included.
    pub fn clear(&mut self, outcome: &Outcome) {
        self.running
            .take()
            .into_iter()
            .chain(self.waiting.drain(..))
            .for_each(|job| job.answer(outcome));
    }
}

/// Files that could not be made into a thumbnail, so that they are not tried
/// again until they change. Bounded: the oldest are forgotten first. Kept in
/// memory only; a restart tries everything once more.
pub struct Failed {
    keys: HashSet<Key>,
    order: VecDeque<Key>,
    limit: usize,
}

impl Failed {
    pub fn new(limit: usize) -> Self {
        Self {
            keys: HashSet::new(),
            order: VecDeque::new(),
            limit,
        }
    }

    pub fn insert(&mut self, key: Key) {
        if self.keys.insert(key.clone()) {
            self.order.push_back(key);
            if self.order.len() > self.limit
                && let Some(oldest) = self.order.pop_front()
            {
                self.keys.remove(&oldest);
            }
        }
    }

    pub fn contains(&self, key: &Key) -> bool {
        self.keys.contains(key)
    }
}

#[cfg(test)]
mod tests {
    use oneshot::{Receiver, error::TryRecvError};

    use super::*;

    fn key(name: &str) -> Key {
        Key {
            path: PathBuf::from(name),
            size: 1,
            mtime: Some(2),
        }
    }

    fn push(queue: &mut Queue, name: &str) -> Receiver<Outcome> {
        let (waiter, answer) = oneshot::channel();
        queue.push(key(name), name.to_string(), waiter);
        answer
    }

    fn next(queue: &mut Queue) -> Option<String> {
        queue.start_next().map(|(_, name)| name)
    }

    #[test]
    fn newest_requests_are_served_first() {
        let mut queue = Queue::new(8);
        let _answers = [push(&mut queue, "a"), push(&mut queue, "b")];
        assert_eq!(next(&mut queue).as_deref(), Some("b"));
        let _newer = push(&mut queue, "c");
        assert_eq!(next(&mut queue).as_deref(), Some("c"));
        assert_eq!(next(&mut queue).as_deref(), Some("a"));
        assert_eq!(next(&mut queue), None);
    }

    #[test]
    fn requests_for_one_file_share_a_job() {
        let mut queue = Queue::new(8);
        let mut first = push(&mut queue, "a");
        let _other = push(&mut queue, "b");
        let mut second = push(&mut queue, "a");
        // Asked for again, "a" is served before "b".
        assert_eq!(next(&mut queue).as_deref(), Some("a"));
        queue.finish(&Outcome::NoThumbnail);
        assert!(matches!(first.try_recv(), Ok(Outcome::NoThumbnail)));
        assert!(matches!(second.try_recv(), Ok(Outcome::NoThumbnail)));
        assert_eq!(next(&mut queue).as_deref(), Some("b"));
    }

    #[test]
    fn a_changed_file_gets_a_new_job() {
        let mut queue = Queue::new(8);
        let _first = push(&mut queue, "a");
        let (waiter, _second) = oneshot::channel();
        let changed = Key {
            size: 9,
            ..key("a")
        };
        queue.push(changed.clone(), "a".to_string(), waiter);
        assert_eq!(queue.start_next().map(|(key, _)| key), Some(changed));
        assert_eq!(queue.start_next().map(|(key, _)| key), Some(key("a")));
    }

    #[test]
    fn a_request_for_the_file_being_rendered_joins_it() {
        let mut queue = Queue::new(8);
        let _first = push(&mut queue, "a");
        assert_eq!(next(&mut queue).as_deref(), Some("a"));
        let mut late = push(&mut queue, "a");
        assert_eq!(next(&mut queue), None);
        // Taking no new job must not forget the running one.
        queue.finish(&Outcome::Busy);
        assert!(matches!(late.try_recv(), Ok(Outcome::Busy)));
    }

    #[test]
    fn a_full_queue_gives_up_the_oldest_job() {
        let mut queue = Queue::new(2);
        let mut oldest = push(&mut queue, "a");
        let mut middle = push(&mut queue, "b");
        let _newest = push(&mut queue, "c");
        assert!(matches!(oldest.try_recv(), Ok(Outcome::Busy)));
        assert!(matches!(middle.try_recv(), Err(TryRecvError::Empty)));
        assert_eq!(next(&mut queue).as_deref(), Some("c"));
        assert_eq!(next(&mut queue).as_deref(), Some("b"));
        assert_eq!(next(&mut queue), None);
    }

    #[test]
    fn a_full_queue_drops_abandoned_jobs_first() {
        let mut queue = Queue::new(2);
        let mut oldest = push(&mut queue, "a");
        drop(push(&mut queue, "b"));
        let _newest = push(&mut queue, "c");
        assert!(matches!(oldest.try_recv(), Err(TryRecvError::Empty)));
    }

    #[test]
    fn jobs_nobody_waits_for_are_skipped() {
        let mut queue = Queue::new(8);
        let _wanted = push(&mut queue, "a");
        drop(push(&mut queue, "b"));
        assert_eq!(next(&mut queue).as_deref(), Some("a"));

        // One of two requests gone: the job still counts.
        let gone = push(&mut queue, "c");
        let _stays = push(&mut queue, "c");
        drop(gone);
        assert_eq!(next(&mut queue).as_deref(), Some("c"));
    }

    #[test]
    fn clearing_the_queue_answers_every_waiter() {
        let mut queue = Queue::new(8);
        let mut running = push(&mut queue, "a");
        next(&mut queue);
        let mut waiting = push(&mut queue, "b");
        queue.clear(&Outcome::Busy);
        assert!(matches!(running.try_recv(), Ok(Outcome::Busy)));
        assert!(matches!(waiting.try_recv(), Ok(Outcome::Busy)));
        assert_eq!(next(&mut queue), None);
    }

    #[test]
    fn failed_files_are_remembered_up_to_the_limit() {
        let mut failed = Failed::new(2);
        for name in ["a", "b", "b", "c"] {
            failed.insert(key(name));
        }
        assert!(!failed.contains(&key("a")));
        assert!(failed.contains(&key("b")) && failed.contains(&key("c")));
    }
}
