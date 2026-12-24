//! No graphics card runs the better voice model here yet: only on Windows.

use ort::session::Session;
use std::path::Path;

pub(super) struct Card {
    pub(super) name: String,
}

impl Card {
    pub(super) fn best() -> Result<Card, String> {
        Err("this needs a Windows computer for now".into())
    }

    pub(super) fn session(&self, _model: &Path) -> Result<Session, String> {
        Err("no graphics card".into())
    }

    pub(super) fn has_room(&self) -> bool {
        false
    }

    pub(super) fn spilled(&self) -> bool {
        false
    }
}
