//! Undo and redo for the phone's editors, as the desktop's: the app keeps
//! each editor's history (`MixHistory`, `OrderHistory`) and these work it
//! with the core's `History`, handing back the new history and the state
//! to show.

use tonearm_core::undo::History;

use crate::mix::MixSettings;
use crate::reorder::ReorderDrag;

/// The mix editor's settings to go back to, and those undone, newest last.
#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct MixHistory {
    pub past: Vec<MixSettings>,
    pub undone: Vec<MixSettings>,
}

/// An undo or redo in the mix editor: the history after it, and the
/// settings to show.
#[derive(uniffi::Record, Clone, Debug)]
pub struct MixStep {
    pub history: MixHistory,
    pub settings: MixSettings,
}

/// Edit order's drags to go back to, and those undone, newest last.
#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct OrderHistory {
    pub past: Vec<Vec<ReorderDrag>>,
    pub undone: Vec<Vec<ReorderDrag>>,
}

/// An undo or redo in Edit order: the history after it, and the drags to
/// show.
#[derive(uniffi::Record, Clone, Debug)]
pub struct OrderStep {
    pub history: OrderHistory,
    pub drags: Vec<ReorderDrag>,
}

/// One step back (`back`) or forward from `now`, as the parts of a history.
fn step<T>((past, undone): (Vec<T>, Vec<T>), now: T, back: bool) -> Option<((Vec<T>, Vec<T>), T)> {
    let mut history = History::from_parts(past, undone);
    let to = if back { history.undo(now) } else { history.redo(now) }?;
    Some((history.into_parts(), to))
}

/// A change made, leaving `before`.
fn changed<T>((past, undone): (Vec<T>, Vec<T>), before: T) -> (Vec<T>, Vec<T>) {
    let mut history = History::from_parts(past, undone);
    history.changed(before);
    history.into_parts()
}

/// The mix editor changed the settings, leaving `before`.
#[uniffi::export]
pub fn mix_history_changed(history: MixHistory, before: MixSettings) -> MixHistory {
    let (past, undone) = changed((history.past, history.undone), before);
    MixHistory { past, undone }
}

/// Undo (`back`) or redo in the mix editor, from `now`; none when there is
/// nothing that way.
#[uniffi::export]
pub fn mix_history_step(history: MixHistory, now: MixSettings, back: bool) -> Option<MixStep> {
    let ((past, undone), settings) = step((history.past, history.undone), now, back)?;
    Some(MixStep { history: MixHistory { past, undone }, settings })
}

/// Edit order took a drag, leaving `before`.
#[uniffi::export]
pub fn order_history_changed(history: OrderHistory, before: Vec<ReorderDrag>) -> OrderHistory {
    let (past, undone) = changed((history.past, history.undone), before);
    OrderHistory { past, undone }
}

/// Undo (`back`) or redo in Edit order, from `now`; none when there is
/// nothing that way.
#[uniffi::export]
pub fn order_history_step(history: OrderHistory, now: Vec<ReorderDrag>, back: bool) -> Option<OrderStep> {
    let ((past, undone), drags) = step((history.past, history.undone), now, back)?;
    Some(OrderStep { history: OrderHistory { past, undone }, drags })
}
