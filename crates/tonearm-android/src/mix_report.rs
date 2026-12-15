//! Report last mix (docs/mix-reports.md): what the phone's sheet shows and
//! sends, for the last mix heard.

use crate::{Tonearm, TonearmError};
use tonearm_core::mix_report;

/// One end of the last mix, as the sheet shows it.
#[derive(uniffi::Record, Clone)]
pub struct ReportSide {
    pub title: String,
    pub artist: String,
    /// The cover's link: from the queue, else the song's own.
    pub cover: String,
}

/// The last mix heard, for the report sheet.
#[derive(uniffi::Record, Clone)]
pub struct LastMix {
    pub from: ReportSide,
    pub to: ReportSide,
    /// "Mixed in 2 min ago".
    pub mixed: String,
}

/// A reason offered on the sheet.
#[derive(uniffi::Record, Clone)]
pub struct ReportReason {
    pub key: String,
    pub label: String,
}

#[uniffi::export]
impl Tonearm {
    /// The last mix heard, when it can be reported.
    pub fn last_mix(&self) -> Option<LastMix> {
        let last = mix_report::last()?;
        let queue = self.queue.lock().unwrap();
        let side = |s: &mix_report::Side| {
            let song = queue.items().iter().find(|q| q.video_id == s.video_id);
            ReportSide {
                title: if s.title.is_empty() { "Unknown song".into() } else { s.title.clone() },
                artist: s.artist.clone(),
                cover: song.map(|q| q.cover.clone()).or_else(|| s.item().map(|i| i.thumb)).unwrap_or_default(),
            }
        };
        Some(LastMix { from: side(&last.from), to: side(&last.to), mixed: mix_report::when(&last) })
    }

    pub fn mix_report_reasons(&self) -> Vec<ReportReason> {
        mix_report::REASONS.iter().map(|(k, l)| ReportReason { key: (*k).into(), label: (*l).into() }).collect()
    }

    /// Developer accounts: the Auto mix just heard, as "old into new",
    /// for the one-tap rating strip; None when not asking.
    pub fn mix_asking(&self) -> Option<String> {
        let playing = self.queue.lock().unwrap().current().map(|q| q.video_id.clone()).unwrap_or_default();
        tonearm_core::mix_lessons::asking(&playing).map(|(a, b)| format!("{a} into {b}"))
    }

    /// Rates the mix asked about (good, early, late or beats), or with None
    /// closes the strip.
    pub fn rate_mix(&self, rating: Option<String>) {
        tonearm_core::mix_lessons::rate(rating.as_deref());
    }

    /// Sends the report: `reasons` are keys from `mix_report_reasons`.
    pub fn send_mix_report(&self, reasons: Vec<String>, note: String) -> Result<(), TonearmError> {
        Ok(mix_report::send(&reasons, &note)?)
    }
}
