//! Settings' Sound sync page: `tonearm_core::sound_sync`'s outputs, and a
//! slider for each one's extra delay.

use crate::{App, SoundOutput};
use slint::{Model, ModelRc, SharedString, VecModel};
use tonearm_core::sound_sync;

impl App {
    /// Every output played through, the one playing first.
    pub(crate) fn sound_sync_show(&self) {
        let steps = sound_sync::steps();
        let step = |ms: i32| steps.iter().position(|s| *s == ms).unwrap_or_default() as i32;
        let labels = sound_sync::labels().into_iter().map(SharedString::from).collect::<Vec<_>>();
        self.ui.set_sound_labels(ModelRc::new(VecModel::from(labels)));
        self.ui.set_sound_unmoved(step(0));
        let outputs = sound_sync::outputs().into_iter().enumerate().map(|(i, output)| SoundOutput {
            line: if i == 0 { "Playing now".into() } else { format!("Last used {}", tonearm_core::words::ago(output.used as i64 * 1000)).into() },
            step: step(output.extra_ms),
            name: output.name.into(),
        });
        self.ui.set_sound_outputs(ModelRc::new(VecModel::from(outputs.collect::<Vec<_>>())));
    }

    pub(crate) fn sound_sync_moved(&self, index: i32, step: i32) {
        let (outputs, index) = (self.ui.get_sound_outputs(), index as usize);
        let (Some(output), Some(ms)) = (outputs.row_data(index), sound_sync::steps().get(step as usize).copied()) else { return };
        let name = output.name.to_string();
        // The one row, so its knob glides to its stop.
        outputs.set_row_data(index, SoundOutput { step, ..output });
        self.disk.run(move || sound_sync::set_extra(&name, ms));
    }

    /// Where the song is as it is heard, for the lyrics and the cover's
    /// pulse, from the player's place `time`: the output's extra delay later,
    /// unless another device plays it.
    pub(crate) fn heard_time(&self, time: u64, remote: bool) -> u64 {
        if remote || self.is_casting() {
            return time;
        }
        time.saturating_add_signed(-i64::from(sound_sync::extra_ms()))
    }
}
