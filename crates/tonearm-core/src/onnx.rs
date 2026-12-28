//! Neural networks, run on this device through ONNX Runtime.

use ort::session::Session;
use std::sync::OnceLock;

/// The runtime, set up once. None when it cannot be.
fn environment() -> Option<&'static ort::environment::Environment> {
    static ENVIRONMENT: OnceLock<Option<ort::environment::Environment>> = OnceLock::new();
    ENVIRONMENT
        .get_or_init(|| {
            #[cfg(not(target_os = "android"))]
            let runtime = ort::init();
            #[cfg(target_os = "android")]
            let runtime = ort::init_from("libonnxruntime.so").map_err(|e| eprintln!("onnx: {e}")).ok()?;
            runtime.with_name("tonearm").build().map_err(|e| eprintln!("onnx: {e}")).ok()
        })
        .as_ref()
}

/// Whether this build has the runtime: Android's may be without it.
pub fn ready() -> bool {
    environment().is_some()
}

/// Starts a model's own threads as far back as the thread that runs it, which
/// Windows doesn't do by itself.
#[cfg(windows)]
struct Behind;

#[cfg(windows)]
impl ort::environment::ThreadManager for Behind {
    type Thread = std::thread::JoinHandle<()>;

    fn create(&self, work: impl FnOnce() + Send + 'static) -> ort::Result<Self::Thread> {
        let thread = std::thread::Builder::new().name("model".into());
        thread.spawn(|| { crate::karaoke::step_back(); work() }).map_err(ort::Error::wrap)
    }

    fn join(thread: Self::Thread) -> ort::Result<()> {
        thread.join().map_err(|_| ort::Error::new("a model's thread panicked"))
    }
}

/// A model from its file's bytes, ready to run.
pub fn session(model: &[u8]) -> Result<Session, ort::Error> {
    // Two threads: it runs in the background while songs play. Without
    // the arena, what a run takes goes back when it ends instead of
    // being kept for the next one. The memory plan stays: runs are a
    // third slower without it.
    let session = Session::builder(environment().ok_or_else(|| ort::Error::new("no runtime"))?)?
        .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()])?
        .with_intra_threads(2)?;
    #[cfg(windows)]
    let session = session.with_thread_manager(Behind)?;
    let mut session = session;
    session.commit_from_memory(model)
}

/// A model run on graphics card `card`, by its number in Windows' list.
#[cfg(windows)]
pub fn session_on_card(model: &std::path::Path, card: i32) -> Result<Session, ort::Error> {
    // DirectML runs a model's steps in order and plans its memory itself.
    Session::builder(environment().ok_or_else(|| ort::Error::new("no runtime"))?)?
        .with_execution_providers([ort::ep::DirectML::default().with_device_id(card).build().error_on_failure()])?
        .with_memory_pattern(false)?
        .with_parallel_execution(false)?
        // Fused into one step, a big model asks for its memory all at once and
        // spills out of the card's own: 11 s a pass on an 8 GB card, where step
        // by step it takes 0.8 s and half the memory.
        .with_config_entry("ep.dml.disable_graph_fusion", "1")?
        .commit_from_file(model)
}

#[cfg(all(test, windows))]
mod tests {
    /// Times a separator on a graphics card: `PROBE_MODEL` its file,
    /// `PROBE_CARD` the card's number.
    #[test]
    #[ignore]
    fn probe_card() {
        let model = std::env::var("PROBE_MODEL").unwrap();
        let card = std::env::var("PROBE_CARD").unwrap().parse().unwrap();
        let began = std::time::Instant::now();
        let mut session = super::session_on_card(model.as_ref(), card).unwrap();
        println!("loaded in {:.1} s", began.elapsed().as_secs_f32());
        let sound: Vec<f32> = (0..4 * 1025 * 801).map(|i| (i as f32 * 0.7).sin() * 5.0).collect();
        for _ in 0..5 {
            let began = std::time::Instant::now();
            let input = ort::value::Tensor::from_array(([1usize, 4, 1025, 801], sound.clone())).unwrap();
            let out = session.run(ort::inputs![input]).unwrap();
            let (shape, voice) = out[0].try_extract_tensor::<f32>().unwrap();
            let sum: f64 = voice.iter().map(|v| v.abs() as f64).sum();
            println!("{:.2} s, {shape:?}, {sum:.1}", began.elapsed().as_secs_f32());
        }
    }
}
