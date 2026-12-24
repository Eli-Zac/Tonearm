//! A song's tempo, key and beat lines, worked out with the neural network for
//! where its bars start: the analysis every device then uses, where the phone
//! would make a rougher one (docs/community-analysis.md).

use super::{Candidate, Failed, Job, LIST};
use crate::{analysis, analysis_share, library};

/// Those of the most `played` songs nobody has fully analysed. Blocks on the
/// network, and keeps the analyses it finds there.
pub fn most_played(played: &[Candidate]) -> Vec<Candidate> {
    let lacking = || played.iter().filter(|song| !library::has_analysis(song.id()));
    analysis_share::fetch_many(&lacking().map(|song| song.id().to_string()).collect::<Vec<_>>());
    lacking().take(LIST).cloned().collect()
}

pub(super) fn make(job: &Job) -> Result<(), Failed> {
    job.wait(job.busy);
    if job.stopped() {
        return Err(Failed::Stopped);
    }
    job.part(0.0);
    if library::has_analysis(job.song) {
        return Ok(());
    }
    analysis::analyze_now(job.song, job.file()?).map_err(Failed::Song)
}
