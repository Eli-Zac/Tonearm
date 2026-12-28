//! A tiny fixed thread pool for blocking network work.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};

type Job = Box<dyn FnOnce() + Send>;

/// Jobs waiting, by the group they were asked for in, and whether the pool
/// is gone.
#[derive(Default)]
struct Waiting {
    groups: BTreeMap<u64, VecDeque<Job>>,
    closed: bool,
}

pub struct Pool(Arc<(Mutex<Waiting>, Condvar)>);

impl Pool {
    pub fn new(name: &str, threads: usize) -> Self {
        let shared = Arc::<(Mutex<Waiting>, Condvar)>::default();
        for i in 0..threads {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name(format!("{name}{i}"))
                .stack_size(1024 * 1024)
                .spawn(move || while let Some(job) = next(&shared) {
                    job();
                })
                .expect("cannot start a worker thread");
        }
        Pool(shared)
    }

    pub fn run(&self, job: impl FnOnce() + Send + 'static) {
        self.run_in(0, job);
    }

    /// Runs `job` before any of a lower group, and after its own group's.
    pub fn run_in(&self, group: u64, job: impl FnOnce() + Send + 'static) {
        self.0 .0.lock().unwrap().groups.entry(group).or_default().push_back(Box::new(job));
        self.0 .1.notify_one();
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.0 .0.lock().unwrap().closed = true;
        self.0 .1.notify_all();
    }
}

/// The next job, waiting for one. None once the pool is gone and all are done.
fn next((waiting, came): &(Mutex<Waiting>, Condvar)) -> Option<Job> {
    let mut waiting = waiting.lock().unwrap();
    loop {
        if let Some(mut group) = waiting.groups.last_entry() {
            let job = group.get_mut().pop_front();
            if group.get().is_empty() {
                group.remove();
            }
            return job;
        }
        if waiting.closed {
            return None;
        }
        waiting = came.wait(waiting).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::Pool;
    use std::sync::mpsc::channel;

    #[test]
    fn the_newest_group_goes_first_and_each_in_its_order() {
        let pool = Pool::new("test", 1);
        let ((started, starts), (go, waits), (done, order)) = (channel(), channel::<()>(), channel());
        pool.run(move || {
            started.send(()).unwrap();
            waits.recv().unwrap();
        });
        starts.recv().unwrap();
        for (group, n) in [(1, 10), (1, 11), (2, 20), (2, 21)] {
            let done = done.clone();
            pool.run_in(group, move || done.send(n).unwrap());
        }
        go.send(()).unwrap();
        drop((pool, done));
        assert_eq!(order.iter().collect::<Vec<_>>(), [20, 21, 10, 11]);
    }
}
