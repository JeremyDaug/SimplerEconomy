//! # Par
//!
//! Runs one day phase over many actors on a fixed set of worker threads.
//!
//! A phase used to spawn one OS thread per actor, which cost more than the
//! work itself for the light phases. Here each phase starts at most
//! [`workers`] threads, the calling thread among them, and they take the
//! actors in small batches from a shared queue until none are left.
//!
//! The actors are handed out in id order. With one worker, set by the
//! `SIMPLER_THREADS` environment variable, every phase runs on the calling
//! thread in id order, which makes a run repeat exactly from process to
//! process.

use crate::game::util::HashMap;
use std::sync::{Mutex, OnceLock};

/// # Workers
///
/// Threads a phase runs on: `SIMPLER_THREADS` when it is set to a whole
/// number of at least 1, and otherwise the machine's available parallelism.
/// Read once per process.
pub fn workers() -> usize {
    static WORKERS: OnceLock<usize> = OnceLock::new();
    *WORKERS.get_or_init(|| {
        std::env::var("SIMPLER_THREADS")
            .ok()
            .and_then(|value| value.trim().parse::<usize>().ok())
            .filter(|&count| count >= 1)
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |count| count.get()))
    })
}

/// # By Id
///
/// The values of `map`, lowest key first.
pub fn by_id<T>(map: &mut HashMap<usize, T>) -> Vec<&mut T> {
    let mut entries: Vec<(&usize, &mut T)> = map.iter_mut().collect();
    entries.sort_unstable_by_key(|(id, _)| **id);
    entries.into_iter().map(|(_, value)| value).collect()
}

/// # For Each Mut
///
/// Runs `work` on every item, on up to [`workers`] threads.
///
/// Items are taken in list order, a few at a time, by whichever worker is
/// free. With one worker, or one item, they run on the calling thread in
/// list order. A panic in `work` reaches the caller once every worker
/// has stopped.
pub fn for_each_mut<T: Send>(mut items: Vec<&mut T>, work: impl Fn(&mut T) + Sync) {
    let threads = workers().min(items.len());
    if threads <= 1 {
        for item in items {
            work(item);
        }
        return;
    }
    // Small batches keep the workers busy when some actors take far longer.
    let batch = (items.len() / (threads * 4)).max(1);
    let queue = Mutex::new(items.chunks_mut(batch));
    let drain = || loop {
        let next = queue.lock().expect("no worker panics while holding the queue").next();
        let Some(part) = next else { break };
        for item in part.iter_mut() {
            work(item);
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            scope.spawn(drain);
        }
        drain();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_every_item_once() {
        let mut values: Vec<u64> = (0..1000).collect();
        for_each_mut(values.iter_mut().collect(), |value| *value *= 2);
        assert!(values.iter().enumerate().all(|(at, &value)| value == 2 * at as u64));
    }

    #[test]
    fn list_values_lowest_id_first() {
        let mut map: HashMap<usize, usize> = (0..50).map(|id| (id * 7 % 50, id)).collect();
        let ids: Vec<usize> = by_id(&mut map).into_iter().map(|value| *value * 7 % 50).collect();
        assert_eq!(ids, (0..50).collect::<Vec<_>>());
    }
}
