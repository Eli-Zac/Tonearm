//! Makes Flowing's frames on a thread of its own. Each takes a few
//! milliseconds, 15 to 30 times a second: made on the window's thread, it
//! made the window miss frames on a fast screen. The window only swaps in
//! what is ready.

use crate::{blur, cover_fade};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::sync::{mpsc, OnceLock};

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// What a frame is made from.
pub struct Job {
    pub base: Pixels,
    /// The last song's colours, and how far the fade from them is (0 to 1).
    pub last: Option<(Pixels, f32)>,
    /// The flow's clock, in seconds.
    pub t: f32,
    /// The window's size in logical pixels, which the shade is laid against.
    pub canvas: (f32, f32),
    pub fades: [Option<cover_fade::Place>; cover_fade::SLOTS],
}

pub struct Frame {
    pub wash: Pixels,
    /// The fades over the cover cut from `wash`, and where each was for.
    pub fades: [Option<(cover_fade::Place, Pixels)>; cover_fade::SLOTS],
}

impl Job {
    fn make(self) -> Frame {
        let mut wash = blur::wave(&self.base, self.t);
        if let Some((last, k)) = &self.last {
            wash = blur::mix(&blur::wave(last, self.t), &wash, *k);
        }
        // Its shade baked in (see `blur::shade`).
        blur::shade(&mut wash, self.canvas.0, self.canvas.1);
        let fades = self.fades.map(|place| place.map(|place| (place, cover_fade::picture(&place, &wash))));
        Frame { wash, fades }
    }
}

/// Makes `job`'s frame on the flow's thread, then calls `done` there.
pub fn make(job: Job, done: impl FnOnce(Frame) + Send + 'static) {
    type Work = Box<dyn FnOnce() + Send>;
    static THREAD: OnceLock<mpsc::Sender<Work>> = OnceLock::new();
    let thread = THREAD.get_or_init(|| {
        let (send, jobs) = mpsc::channel::<Work>();
        std::thread::spawn(move || jobs.into_iter().for_each(|work| work()));
        send
    });
    let _ = thread.send(Box::new(move || done(job.make())));
}
