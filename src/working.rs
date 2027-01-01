//! What is on its way, each thing by a name of its own, so the button for it
//! shows a spinner from the press until it is done: `busy: Working.on(name)`
//! in the window (ui/loading.slint), `begin(name)` where the work starts.

use crate::{on_ui, App, Working};
use slint::{ComponentHandle, Timer};
use std::time::{Duration, Instant};

/// How long a spinner shows at least: one gone sooner is only a flicker.
const LEAST: Duration = Duration::from_millis(400);

/// Something on its way. Moved along with the work and dropped once it is
/// done, however it ends, so no button is left waiting for ever.
pub(crate) struct Doing {
    name: String,
    since: Instant,
}

impl Drop for Doing {
    fn drop(&mut self) {
        let name = std::mem::take(&mut self.name);
        let left = LEAST.saturating_sub(self.since.elapsed());
        on_ui(move |app| {
            let weak = std::rc::Rc::downgrade(app);
            Timer::single_shot(left, move || {
                if let Some(app) = weak.upgrade() {
                    app.working.borrow_mut().remove(&name);
                    app.show_working();
                }
            });
        });
    }
}

impl App {
    /// Starts `name`. None while it is on its way already, so a second press
    /// does nothing.
    pub(crate) fn begin(&self, name: impl Into<String>) -> Option<Doing> {
        let name = name.into();
        if !self.working.borrow_mut().insert(name.clone()) {
            return None;
        }
        self.show_working();
        Some(Doing { name, since: Instant::now() })
    }

    /// Whether anything whose name starts with `start` is on its way.
    pub(crate) fn working(&self, start: &str) -> bool {
        self.working.borrow().iter().any(|name| name.starts_with(start))
    }

    fn show_working(&self) {
        let shown = self.ui.global::<Working>();
        shown.set_turn(shown.get_turn().wrapping_add(1));
    }
}
