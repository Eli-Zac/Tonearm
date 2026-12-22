//! Undo and redo, the same in every editor on both apps (the mix editor,
//! Edit order): each change keeps what came before it, undo goes back one
//! and redo forward again, and a new change after an undo drops what was
//! undone. An editor keeps its state itself and hands the history the
//! state it is leaving.

/// The states an editor can go back to, and those undone to go forward to
/// again, newest last in each.
#[derive(Clone, Debug, PartialEq)]
pub struct History<T> {
    past: Vec<T>,
    undone: Vec<T>,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self { past: Vec::new(), undone: Vec::new() }
    }
}

impl<T> History<T> {
    /// A history as an app kept it (`parts`).
    pub fn from_parts(past: Vec<T>, undone: Vec<T>) -> Self {
        Self { past, undone }
    }

    /// The states to go back to and forward to, for an app to keep.
    pub fn into_parts(self) -> (Vec<T>, Vec<T>) {
        (self.past, self.undone)
    }

    /// A change is made, leaving `before`.
    pub fn changed(&mut self, before: T) {
        self.past.push(before);
        self.undone.clear();
    }

    /// The state to go back to from `now`, if any.
    pub fn undo(&mut self, now: T) -> Option<T> {
        let back = self.past.pop()?;
        self.undone.push(now);
        Some(back)
    }

    /// The state undone last, to go forward to again from `now`, if any.
    pub fn redo(&mut self, now: T) -> Option<T> {
        let again = self.undone.pop()?;
        self.past.push(now);
        Some(again)
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_and_redo_walk_the_changes() {
        let mut history = History::default();
        let mut state = 1;
        for next in [2, 3] {
            history.changed(state);
            state = next;
        }
        state = history.undo(state).unwrap();
        assert_eq!(state, 2);
        state = history.undo(state).unwrap();
        assert_eq!(state, 1);
        assert_eq!(history.undo(state), None);
        state = history.redo(state).unwrap();
        assert_eq!(state, 2);
        assert!(history.can_undo() && history.can_redo());
    }

    #[test]
    fn a_change_after_an_undo_drops_what_was_undone() {
        let mut history = History::default();
        history.changed(1);
        let state = history.undo(2).unwrap();
        history.changed(state);
        assert!(!history.can_redo());
        assert_eq!(history.into_parts(), (vec![1], vec![]));
    }

    #[test]
    fn an_app_keeps_it_in_parts() {
        let mut history = History::default();
        history.changed("a");
        let (past, undone) = history.clone().into_parts();
        assert_eq!(History::from_parts(past, undone), history);
    }
}
