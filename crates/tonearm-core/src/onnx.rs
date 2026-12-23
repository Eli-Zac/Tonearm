//! Neural networks, run on this computer through ONNX Runtime.

use ort::session::Session;
use std::sync::OnceLock;

/// The runtime, set up once. None when it cannot be.
fn environment() -> Option<&'static ort::environment::Environment> {
    static ENVIRONMENT: OnceLock<Option<ort::environment::Environment>> = OnceLock::new();
    ENVIRONMENT
        .get_or_init(|| ort::init().with_name("tonearm").build().map_err(|e| eprintln!("onnx: {e}")).ok())
        .as_ref()
}

/// A model from its file's bytes, ready to run.
pub fn session(model: &[u8]) -> Result<Session, ort::Error> {
    // Two threads: it runs in the background while songs play. Without
    // the arena, what a run takes goes back when it ends instead of
    // being kept for the next one. The memory plan stays: runs are a
    // third slower without it.
    Session::builder(environment().ok_or_else(|| ort::Error::new("no runtime"))?)?
        .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()])?
        .with_intra_threads(2)?
        .commit_from_memory(model)
}
