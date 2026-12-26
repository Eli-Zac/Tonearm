//! Answers looked up once and kept by key, newest last: found ahead for the
//! next song, or for one played again, they are there at once.

use std::sync::{Arc, Mutex, OnceLock};

type Slot<T> = Arc<OnceLock<Option<T>>>;

pub struct Kept<T> {
    slots: Mutex<Vec<(String, Slot<T>)>>,
    most: usize,
}

impl<T: Clone> Kept<T> {
    pub const fn new(most: usize) -> Self {
        Kept { slots: Mutex::new(Vec::new()), most }
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, Vec<(String, Slot<T>)>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What was found for `key` already, without looking.
    pub fn get(&self, key: &str) -> Option<T> {
        self.slots().iter().find(|(k, _)| k == key).and_then(|(_, slot)| slot.get().cloned().flatten())
    }

    /// What is kept for `key`, else what `find` finds. Asked for while it is
    /// being found, it waits for that instead of asking twice. None isn't
    /// kept: the next ask tries again.
    pub fn get_or(&self, key: &str, find: impl FnOnce() -> Option<T>) -> Option<T> {
        let slot = {
            let mut slots = self.slots();
            match slots.iter().find(|(k, _)| k == key) {
                Some((_, slot)) => slot.clone(),
                None => {
                    if slots.len() >= self.most {
                        slots.remove(0);
                    }
                    let slot = Slot::default();
                    slots.push((key.to_string(), slot.clone()));
                    slot
                }
            }
        };
        let found = slot.get_or_init(find).clone();
        if found.is_none() {
            self.slots().retain(|(_, kept)| !Arc::ptr_eq(kept, &slot));
        }
        found
    }

    /// Changes what is kept. One still being found is left as it comes.
    pub fn change(&self, mut change: impl FnMut(&mut T)) {
        for (_, slot) in self.slots().iter_mut() {
            if let Some(Some(kept)) = slot.get() {
                let mut kept = kept.clone();
                change(&mut kept);
                *slot = Arc::new(OnceLock::from(Some(kept)));
            }
        }
    }

    /// Lets go of what is kept for `key`, for the next ask to find anew.
    pub fn forget(&self, key: &str) {
        self.slots().retain(|(k, _)| k != key);
    }

    pub fn clear(&self) {
        self.slots().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn an_answer_is_found_once_and_a_failure_asked_for_again() {
        let kept: Kept<u32> = Kept::new(2);
        assert_eq!(kept.get_or("a", || None), None);
        assert_eq!(kept.get_or("a", || Some(1)), Some(1));
        assert_eq!(kept.get_or("a", || panic!("asked twice")), Some(1));
        kept.get_or("b", || Some(2));
        kept.get_or("c", || Some(3));
        assert_eq!((kept.get("a"), kept.get("b"), kept.get("c")), (None, Some(2), Some(3)), "the oldest makes room");
        kept.change(|n| *n *= 10);
        assert_eq!((kept.get("b"), kept.get("c")), (Some(20), Some(30)));
        kept.forget("b");
        assert_eq!((kept.get("b"), kept.get("c")), (None, Some(30)));
        kept.clear();
        assert_eq!(kept.get("c"), None);
    }

    #[test]
    fn asks_at_the_same_time_share_one_look_up() {
        static KEPT: Kept<u32> = Kept::new(4);
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let asks: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(|| {
                    KEPT.get_or("song", || {
                        ASKED.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        Some(7)
                    })
                })
            })
            .collect();
        assert!(asks.into_iter().all(|ask| ask.join().unwrap() == Some(7)));
        assert_eq!(ASKED.load(Ordering::SeqCst), 1);
    }
}
