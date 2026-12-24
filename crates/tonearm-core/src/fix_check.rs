//! How well songs' beat lines agree with mixes fixed by ear. A fix says
//! two songs' beats meet at those exact times, which no beat tracker knows,
//! so fixes grade beat lines: an analysis whose beats and bars meet where
//! the fixes put them is the better one (step 4 of docs/automix-plan.md).

use crate::analysis::Analysis;
use crate::transition::{Fixed, Settings};

/// How far apart beats that meet may be, in beats: a sixteenth of one.
const BEAT_OFF: f64 = 0.0625;

/// How a pair's beat lines sit against one fix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Agreement {
    /// The middle of how far each of the old song's beats in the mix lands
    /// from the new song's nearest beat, in the new song's beats: 0 on
    /// them, 0.5 halfway between.
    pub beat_off: f64,
    /// The share of the old song's bar lines in the mix that land on one of
    /// the new song's, of those landing on a beat at all.
    pub bars_met: f64,
    /// How many of the old song's beats were in the mix.
    pub beats: usize,
}

impl Agreement {
    /// Beats within a sixteenth of each other and most bar lines meeting:
    /// what a fix by ear sounds like on good beat lines.
    pub fn holds(&self) -> bool {
        self.beat_off <= BEAT_OFF && self.bars_met >= 0.75
    }
}

/// How `out`'s and `inn`'s beat lines meet through mix `fix`: each of the
/// old song's beats while it plays, taken to the new song's time at the
/// new song's speed, against the new song's nearest tracked beat.
pub fn agreement(out: &Analysis, inn: &Analysis, fix: &Fixed) -> Option<Agreement> {
    let end = fix.out_at + fix.length;
    let in_time = |t: f64| fix.in_from + (t - fix.out_at) * fix.speed;
    let nearest = |s: f64| -> Option<usize> {
        let at = inn.beats.partition_point(|&b| (b as f64) < s);
        [at.checked_sub(1), Some(at)]
            .into_iter()
            .flatten()
            .filter(|&i| i < inn.beats.len())
            .min_by(|&a, &b| (inn.beats[a] as f64 - s).abs().total_cmp(&(inn.beats[b] as f64 - s).abs()))
    };
    let inn_beat = inn.beat();
    let mut offs = Vec::new();
    for &b in out.beats.iter().filter(|&&b| (b as f64) >= fix.out_at - 0.05 && (b as f64) < end) {
        let s = in_time(b as f64);
        if s < 0.0 {
            continue;
        }
        let Some(i) = nearest(s) else { continue };
        offs.push(((s - inn.beats[i] as f64) / inn_beat).abs().min(0.5));
    }
    if offs.len() < 4 {
        return None;
    }
    offs.sort_by(f64::total_cmp);
    let beat_off = offs[offs.len() / 2];
    // Bar lines: each of the old song's downbeats in the mix, on a beat
    // of the new song (within a quarter beat), and that beat a downbeat.
    let is_down = |t: f32| inn.downbeats.iter().any(|&d| (d - t).abs() < 0.02);
    let (mut met, mut landed) = (0usize, 0usize);
    for &d in out.downbeats.iter().filter(|&&d| (d as f64) >= fix.out_at - 0.05 && (d as f64) < end) {
        let s = in_time(d as f64);
        let Some(i) = nearest(s).filter(|&i| ((s - inn.beats[i] as f64) / inn_beat).abs() < 0.25) else { continue };
        landed += 1;
        if is_down(inn.beats[i]) {
            met += 1;
        }
    }
    let bars_met = if landed == 0 { 0.0 } else { met as f64 / landed as f64 };
    Some(Agreement { beat_off, bars_met, beats: offs.len() })
}

/// Every mix fixed by ear on this computer with its exact times, as (from,
/// to, times): the newest saved by hand for each pair (`mix_judgements`),
/// left out where it was left on Auto, made by an assistant, or loops the
/// old song. Times come
/// from the saved mix itself, or the same pair's frozen times where the
/// judgement was saved before exact times were kept.
pub fn fixes() -> Vec<(String, String, Fixed)> {
    let frozen: Vec<(String, String, Option<Fixed>)> = crate::library::transitions()
        .into_iter()
        .map(|(a, b, json)| (a, b, Settings::from_json(&json).and_then(|s| s.fixed)))
        .collect();
    crate::library::mix_judgements()
        .into_iter()
        .filter_map(|(from, to, json)| {
            let saved = Settings::from_json(&json).filter(by_ear)?;
            let times = saved.fixed.or_else(|| {
                frozen.iter().find(|(a, b, _)| *a == from && *b == to).and_then(|(_, _, f)| *f)
            })?;
            Some((from, to, times))
        })
        .collect()
}

/// A mix the user dragged themselves, with the old song running on through
/// it: a loop repeats part of it, so its beats no longer do.
fn by_ear(s: &Settings) -> bool {
    !s.assistant && (s.out_shift != 0.0 || s.in_shift != 0.0 || s.bars != 0) && s.looping == crate::transition::Looping::None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(bpm: f64, first: f64, length: f64) -> Analysis {
        let beat = 60.0 / bpm;
        let beats: Vec<f32> = (0..).map(|k| (first + k as f64 * beat) as f32).take_while(|&b| (b as f64) < length).collect();
        let downbeats = beats.iter().step_by(4).copied().collect();
        Analysis {
            length: length as f32,
            bpm: bpm as f32,
            bpm_confidence: 1.0,
            grid_start: first as f32,
            beats,
            downbeats,
            key: None,
            key_confidence: 0.0,
            waveform: Vec::new(),
        }
    }

    fn fix(out_at: f64, in_from: f64, speed: f64) -> Fixed {
        Fixed { out_at, in_from, length: 16.0, speed, beat: 0.5, out_loop: None, versions: (0, 0) }
    }

    /// This computer's fixes against its beat lines, as analysed and as
    /// straightened (what timing reads): `cargo test -p tonearm-core --lib
    /// probe_fix_check -- --ignored --nocapture`. Read only.
    #[test]
    #[ignore]
    fn probe_fix_check() {
        let mut fixes = fixes();
        let judged = crate::library::mix_judgements();
        // Judgements from before exact times were kept: their times as the
        // app freezes them, planned on the beat lines stored now.
        let exact = fixes.len();
        for (from, to, json) in &judged {
            if fixes.iter().any(|(a, b, _)| a == from && b == to) {
                continue;
            }
            let Some(saved) = Settings::from_json(json).filter(by_ear) else { continue };
            let (Some(a), Some(b)) = (crate::library::analysis(from), crate::library::analysis(to)) else { continue };
            if let Some(f) = crate::transition::fixed_with(&saved, Some(&a), a.length as f64, Some(&b), 8.0, None) {
                fixes.push((from.clone(), to.clone(), f));
            }
        }
        println!("{exact} with exact times, {} planned from their drags", fixes.len() - exact);
        let dragged = judged
            .iter()
            .filter_map(|(_, _, j)| Settings::from_json(j))
            .filter(|s| !s.assistant && (s.out_shift != 0.0 || s.in_shift != 0.0 || s.bars != 0))
            .count();
        println!(
            "{} judgements, {dragged} dragged, {} saved mixes; {} fixes by ear with exact times",
            judged.len(),
            crate::library::transitions().len(),
            fixes.len()
        );
        // FIX_IDS=<file>: the fixed songs' ids, one a line, for the finders.
        if let Ok(path) = std::env::var("FIX_IDS") {
            let mut ids: Vec<&str> = fixes.iter().flat_map(|(a, b, _)| [a.as_str(), b.as_str()]).collect();
            ids.sort();
            ids.dedup();
            std::fs::write(&path, ids.join("\n")).unwrap();
            println!("{} song ids written to {path}", ids.len());
        }
        // FOUND=<json>: each finder's beats and bars by song (finders.py),
        // scored on songs every finder has heard, the rest of each song's
        // analysis as stored.
        let found: serde_json::Value = std::env::var("FOUND")
            .ok()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(serde_json::Value::Null);
        let mut names: Vec<String> = found
            .as_object()
            .into_iter()
            .flat_map(|o| o.values())
            .filter_map(|v| v.as_object())
            .flat_map(|o| o.keys().cloned())
            .collect();
        names.sort();
        names.dedup();
        let heard = |id: &str, name: &str| -> Option<(Vec<f32>, Vec<f32>)> {
            let v = &found[id][name];
            let list = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect());
            Some((list("beats")?, list("downbeats")?))
        };
        let by_all = |id: &str| found.is_null() || names.iter().all(|n| heard(id, n).is_some());
        let read = |id: &str, a: &Analysis, way: &str| -> Option<Analysis> {
            match way {
                "as analysed" => Some(a.clone()),
                "straightened" => Some(a.straightened().unwrap_or_else(|| a.clone())),
                "steady" => {
                    let a = a.straightened().unwrap_or_else(|| a.clone());
                    Some(a.steady_bars().unwrap_or(a))
                }
                name => {
                    let finder = name.strip_suffix(" steady");
                    let (beats, downbeats) = heard(id, finder.unwrap_or(name))?;
                    let a = Analysis { beats, downbeats, ..a.clone() };
                    Some(finder.and_then(|_| a.straightened().unwrap_or_else(|| a.clone()).steady_bars()).unwrap_or(a))
                }
            }
        };
        let ways: Vec<String> = ["as analysed".to_string(), "straightened".to_string(), "steady".to_string()].into_iter().chain(names.iter().flat_map(|n| [n.clone(), format!("{n} steady")])).collect();
        for name in &ways {
            let name = name.as_str();
            let (mut held, mut counted, mut offs) = (0, 0, Vec::new());
            for (from, to, fix) in &fixes {
                if !by_all(from) || !by_all(to) {
                    continue;
                }
                let (Some(a), Some(b)) = (crate::library::analysis(from), crate::library::analysis(to)) else { continue };
                let (Some(a), Some(b)) = (read(from, &a, name), read(to, &b, name)) else { continue };
                let Some(g) = agreement(&a, &b, fix) else { continue };
                counted += 1;
                held += usize::from(g.holds());
                offs.push(g.beat_off);
                if !g.holds() {
                    println!("  off  {name:<12} {from}>{to} beat {:.3} bars {:.2} ({} beats)", g.beat_off, g.bars_met, g.beats);
                }
            }
            offs.sort_by(f64::total_cmp);
            let mid = offs.get(offs.len() / 2).copied().unwrap_or(0.0);
            let met = offs.iter().filter(|&&o| o <= BEAT_OFF).count();
            println!("{name}: {held} of {counted} hold, the beats alone in {met}, middle beat off {mid:.3}");
        }
    }

    /// Where each fix in PAIRS ("from>to,...") puts the old song's bar starts
    /// in the new song's bars, by Tonearm's lines (straightened) and by each
    /// finder in FOUND: the beat of the new bar each lands on (1 = its
    /// downbeat), and how many beats each song's bars hold there. Run with
    /// the probe_fix_check variables. Read only.
    #[test]
    #[ignore]
    fn probe_bar_offsets() {
        let pairs: Vec<(String, String)> = std::env::var("PAIRS")
            .unwrap_or_default()
            .split(',')
            .filter_map(|p| p.split_once('>').map(|(a, b)| (a.to_string(), b.to_string())))
            .collect();
        let found: serde_json::Value = std::env::var("FOUND")
            .ok()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(serde_json::Value::Null);
        let finder = |id: &str, name: &str, a: &Analysis| -> Option<Analysis> {
            let v = &found[id][name];
            let list = |k: &str| -> Option<Vec<f32>> {
                v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect())
            };
            Some(Analysis { beats: list("beats")?, downbeats: list("downbeats")?, ..a.clone() })
        };
        // Beats per bar between downbeats inside [from, to).
        let bar_sizes = |a: &Analysis, from: f64, to: f64| -> Vec<usize> {
            let downs: Vec<f32> = a.downbeats.iter().copied().filter(|&d| (d as f64) >= from && (d as f64) < to).collect();
            downs
                .windows(2)
                .map(|w| a.beats.iter().filter(|&&b| b >= w[0] - 0.02 && b < w[1] - 0.02).count())
                .collect()
        };
        // Which beat of its bar the new song's beat nearest `s` is (1-based).
        let beat_of_bar = |inn: &Analysis, s: f64| -> Option<usize> {
            let i = inn.beats.iter().enumerate().min_by(|a, b| (*a.1 as f64 - s).abs().total_cmp(&(*b.1 as f64 - s).abs()))?.0;
            if ((inn.beats[i] as f64 - s) / inn.beat()).abs() > 0.25 {
                return None;
            }
            let down = inn.downbeats.iter().rev().find(|&&d| d <= inn.beats[i] + 0.02)?;
            Some(inn.beats.iter().filter(|&&b| b >= down - 0.02 && b < inn.beats[i] - 0.02).count() + 1)
        };
        let fixes = fixes();
        for (from, to) in &pairs {
            let Some((_, _, fix)) = fixes.iter().find(|(a, b, _)| a == from && b == to) else {
                println!("{from}>{to}: no fix");
                continue;
            };
            let (Some(a), Some(b)) = (crate::library::analysis(from), crate::library::analysis(to)) else { continue };
            println!(
                "\n{from}>{to}: out_at {:.2} in_from {:.2} length {:.2} speed {:.3}; bpm {:.1} > {:.1}",
                fix.out_at, fix.in_from, fix.length, fix.speed, a.bpm, b.bpm
            );
            let end = fix.out_at + fix.length;
            let in_end = fix.in_from + fix.length * fix.speed;
            let ways: Vec<(&str, Option<(Analysis, Analysis)>)> = vec![
                ("tonearm", Some((a.straightened().unwrap_or_else(|| a.clone()), b.straightened().unwrap_or_else(|| b.clone())))),
                ("madmom", finder(from, "madmom", &a).zip(finder(to, "madmom", &b))),
                ("beat_this", finder(from, "beat_this", &a).zip(finder(to, "beat_this", &b))),
            ];
            for (name, both) in ways {
                let Some((out, inn)) = both else { continue };
                let lands: Vec<String> = out
                    .downbeats
                    .iter()
                    .filter(|&&d| (d as f64) >= fix.out_at - 0.05 && (d as f64) < end)
                    .map(|&d| beat_of_bar(&inn, fix.in_from + (d as f64 - fix.out_at) * fix.speed).map_or("-".into(), |n| n.to_string()))
                    .collect();
                println!(
                    "  {name:<9} old bars land on new beat {}  | bar sizes old {:?} new {:?}",
                    lands.join(" "),
                    bar_sizes(&out, fix.out_at, end),
                    bar_sizes(&inn, fix.in_from, in_end)
                );
            }
        }
    }

    #[test]
    fn a_fix_on_both_songs_bars_holds() {
        let (out, inn) = (grid(120.0, 0.0, 200.0), grid(120.0, 0.0, 200.0));
        let a = agreement(&out, &inn, &fix(100.0, 20.0, 1.0)).unwrap();
        assert!(a.beat_off < 0.01 && a.bars_met > 0.99 && a.holds(), "{a:?}");
    }

    #[test]
    fn beat_lines_a_beat_off_the_fix_meet_beats_but_not_bars() {
        let (out, inn) = (grid(120.0, 0.0, 200.0), grid(120.0, 0.5, 200.0));
        let a = agreement(&out, &inn, &fix(100.0, 20.0, 1.0)).unwrap();
        assert!(a.beat_off < 0.01 && a.bars_met < 0.01 && !a.holds(), "{a:?}");
    }

    #[test]
    fn beat_lines_half_a_beat_off_the_fix_fail() {
        let (out, inn) = (grid(120.0, 0.0, 200.0), grid(120.0, 0.25, 200.0));
        let a = agreement(&out, &inn, &fix(100.0, 20.0, 1.0)).unwrap();
        assert!((a.beat_off - 0.5).abs() < 0.01 && !a.holds(), "{a:?}");
    }

    #[test]
    fn a_new_song_at_another_speed_is_read_at_it() {
        // 100 bpm into 125 bpm played at 0.8 to match: still on its beats.
        let (out, inn) = (grid(100.0, 0.0, 200.0), grid(125.0, 0.0, 200.0));
        let a = agreement(&out, &inn, &Fixed { beat: 0.6, ..fix(96.0, 19.2, 0.8) }).unwrap();
        assert!(a.beat_off < 0.01 && a.holds(), "{a:?}");
    }
}
