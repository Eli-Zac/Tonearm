//! What a page's download button says, the same in both apps: each only
//! draws it.

use super::{is_downloaded, lists, progress, waiting, Held};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    NotYet,
    Coming,
    Saved,
}

#[derive(Clone, PartialEq, Debug)]
pub struct PageDownload {
    pub step: Step,
    /// How much of it is here, 0 to 1, songs part done counted as such.
    pub far: f32,
    /// What the button says while it is on its way, before the percentage:
    /// `short` where the row has no room for `label`. Empty otherwise.
    pub label: &'static str,
    pub short: &'static str,
    /// None while it waits.
    pub percent: Option<u8>,
}

impl PageDownload {
    /// The state in full: "Download", "Downloading 12%", "Waiting for Wi-Fi"
    /// or "Downloaded".
    pub fn words(&self) -> String {
        match (self.step, self.percent) {
            (Step::NotYet, _) => "Download".into(),
            (Step::Saved, _) => "Downloaded".into(),
            (Step::Coming, Some(percent)) => format!("{} {percent}%", self.label),
            (Step::Coming, None) => self.label.into(),
        }
    }
}

/// The state of the page with these songs. `list` is its page id, for one
/// that downloads whole: of one kept, the songs the page is still loading
/// count from the start. None with no songs to download.
pub fn of(list: Option<&str>, songs: &[String]) -> Option<PageDownload> {
    let to_find = list.and_then(lists::to_find);
    let asking = to_find.is_some();
    let wanted = asking || list.is_some_and(lists::is_kept);
    let queued = waiting::queued();
    let kept = list.filter(|_| !songs.is_empty()).map(lists::songs_of).unwrap_or_default();
    let parts: Vec<Part> = whole(songs, &kept)
        .into_iter()
        .map(|id| match () {
            _ if is_downloaded(id) => Part::Saved,
            _ if queued.contains(id) => Part::Coming(progress(id)),
            _ => Part::Missing,
        })
        // A Spotify list's songs aren't on the page's list until found.
        .chain(std::iter::repeat_n(Part::Missing, to_find.unwrap_or(0)))
        .collect();
    state(&parts, wanted, asking, waiting::held())
}

/// The songs on the page and the others of its list, each once.
fn whole<'a>(page: &'a [String], list: &'a [String]) -> Vec<&'a String> {
    let mut seen = HashSet::new();
    page.iter().chain(list).filter(|id| seen.insert(*id)).collect()
}

#[derive(Clone, PartialEq)]
enum Part {
    Saved,
    Coming(f32),
    Missing,
}

/// A page is on its way once it was asked for itself (`wanted`), or all it
/// lacks is coming: a song of it downloading for something else is not that.
fn state(parts: &[Part], wanted: bool, asking: bool, held: Option<Held>) -> Option<PageDownload> {
    if parts.is_empty() {
        return None;
    }
    let far = parts
        .iter()
        .map(|part| match part {
            Part::Saved => 1.0,
            Part::Coming(far) => *far,
            Part::Missing => 0.0,
        })
        .sum::<f32>()
        / parts.len() as f32;
    let any = parts.iter().any(|part| matches!(part, Part::Coming(_)));
    let missing = parts.contains(&Part::Missing);
    let still = |step| PageDownload { step, far, label: "", short: "", percent: None };
    Some(if !any && !missing {
        still(Step::Saved)
    } else if asking || any && (wanted || !missing) {
        match held.filter(|_| any) {
            Some(held) => PageDownload { label: held.words(), short: held.short(), ..still(Step::Coming) },
            None => PageDownload { label: "Downloading", percent: Some((far * 100.0).min(99.0) as u8), ..still(Step::Coming) },
        }
    } else {
        still(Step::NotYet)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Part::{Coming, Missing, Saved};

    fn said(parts: &[Part], wanted: bool, asking: bool) -> (Step, String) {
        let now = state(parts, wanted, asking, None).unwrap();
        (now.step, now.words())
    }

    #[test]
    fn one_song_on_its_way_is_not_the_page() {
        assert_eq!(said(&[Coming(0.0), Missing], false, false).0, Step::NotYet);
        assert_eq!(said(&[Coming(0.5), Missing], true, false), (Step::Coming, "Downloading 25%".into()));
        assert_eq!(said(&[Coming(0.5), Saved], false, false), (Step::Coming, "Downloading 75%".into()));
    }

    #[test]
    fn a_page_answers_the_moment_it_is_asked_for() {
        assert_eq!(said(&[Missing, Missing], false, true), (Step::Coming, "Downloading 0%".into()));
        assert_eq!(said(&[Missing, Saved], true, false).0, Step::NotYet, "kept, with nothing coming");
        assert_eq!(said(&[Saved, Coming(0.0), Missing, Missing], true, true), (Step::Coming, "Downloading 25%".into()), "some still to be found");
    }

    #[test]
    fn it_ends_downloaded_and_never_says_a_hundred_before() {
        assert_eq!(said(&[Saved, Saved], false, false), (Step::Saved, "Downloaded".into()));
        assert_eq!(said(&[Saved, Coming(1.0)], true, false).1, "Downloading 99%");
        assert_eq!(state(&[], true, true, None), None);
    }

    #[test]
    fn a_page_still_loading_counts_its_whole_list() {
        let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let list = ids(&["a", "b", "c", "d"]);
        assert_eq!(whole(&ids(&["a", "b"]), &list), ["a", "b", "c", "d"]);
        assert_eq!(whole(&list, &list), ["a", "b", "c", "d"]);
        assert_eq!(whole(&ids(&["a", "new"]), &[]), ["a", "new"]);
    }

    #[test]
    fn it_says_what_it_waits_for() {
        let now = state(&[Coming(0.0)], true, false, Some(Held::Wifi)).unwrap();
        assert_eq!((now.step, now.words().as_str()), (Step::Coming, "Waiting for Wi-Fi"));
        assert_eq!((now.short, now.percent), ("Waiting", None));
    }
}
