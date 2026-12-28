//! Tonearm Mixes' making card on Windows, as the phone's (DjMakingCard.kt):
//! a record spinning at the right, the arm moving in as the work gets
//! done, a playful word typed out and untyped with the plain line under it
//! fading, and a bar for each step, filling as it really gets done.
//!
//! Easter eggs: now and then the DJ has a booth mishap and sorts it out
//! with a wink (the mixes carry on underneath); a click on the card bumps
//! the turntable, and poking on, the DJ notices.
//!
//! One timer drives it all, a frame at a time, while Home shows the card:
//! it asks the core how the making goes, plays the words and eggs from a
//! list of timed events, moves the deck and sets `DjCard` for the UI. The
//! state is kept for the making, not the card: scrolled away and back, it
//! carries on with the line it was on.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::{Color, ComponentHandle, Model, SharedString, Timer, TimerMode, VecModel};

use crate::{AppWindow, DjBit, DjCard};

// The deck, in its own 112 x 112 units, in a real turntable's proportions.
const CENTRE: (f32, f32) = (50.0, 63.0);
const PIVOT: (f32, f32) = (95.0, 19.0);
const OUTER: f32 = 30.0;
const INNER: f32 = 16.0;
const BEND: f32 = 24.0;

fn arm() -> f32 {
    (PIVOT.0 - CENTRE.0).hypot(PIVOT.1 - CENTRE.1) * 1.07 - 17.4 + 14.0
}

/// Where the needle is with the arm turned `degrees` from pointing right.
fn needle(degrees: f32) -> (f32, f32) {
    let (a, b) = (degrees.to_radians(), BEND.to_radians());
    let hx = arm() - 14.0 + 19.0 * b.cos();
    let hy = 19.0 * b.sin();
    (PIVOT.0 + hx * a.cos() - hy * a.sin(), PIVOT.1 + hx * a.sin() + hy * a.cos())
}

/// The arm's turn that puts the needle `r` from the spindle, swung in from
/// its rest: the side of the record nearest the pivot.
fn arm_for(r: f32) -> f32 {
    let mut d = 80.0;
    while d <= 220.0 {
        let (x, y) = needle(d);
        if (x - CENTRE.0).hypot(y - CENTRE.1) <= r {
            return d;
        }
        d += 0.05;
    }
    140.0
}

/// The four steps the bars show, each a part or two of the making as the
/// core reports it (your music; radios, then checking new artists; mixing;
/// covers), and how long each usually takes, in seconds.
const STEP_NAMES: [&str; 4] = ["Your music", "New songs", "Mixing", "Covers"];
const STEP_OF_PART: [usize; 5] = [0, 1, 1, 2, 3];
const STEP_SECONDS: [f32; 4] = [5.0, 25.0, 2.0, 8.0];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Egg {
    Backwards,
    TooFast,
    Dusty,
    Snack,
    Bumped,
}

type Lines = ((&'static str, &'static str), (&'static str, &'static str));

const CHANCE_EGGS: [(Egg, Lines); 4] = [
    (Egg::Backwards, (("Hold up…", "this one's playing backwards"), ("That's better…", "right way round now"))),
    (Egg::TooFast, (("Wheee…", "someone bumped the speed"), ("Phew…", "back to normal speed"))),
    (Egg::Dusty, (("Achoo…", "this record's a bit dusty"), ("Squeaky clean…", "back to it"))),
    (Egg::Snack, (("Hang on…", "the DJ's grabbing a snack"), ("Back…", "crumbs and all"))),
];

/// What the DJ says to a click: the first poke's, then fussier. Past the
/// last kind it keeps to that one. Never the reaction just shown.
const POKES: [&[Lines]; 3] = [
    &[
        (("Oops…", "bumped the turntable"), ("Smooth…", "nobody saw that")),
        (("Whoa…", "who knocked the table?"), ("Sorted…", "still in the groove")),
        (("Eek…", "the needle jumped"), ("Caught it…", "right back on")),
    ],
    &[
        (("Hey…", "hands off the decks"), ("Fine…", "back to it")),
        (("Psst…", "the DJ's working here"), ("Alright…", "carrying on")),
        (("Careful…", "that's a rare one"), ("Phew…", "not a scratch")),
    ],
    &[
        (("Okay okay…", "the DJ's trying here"), ("Still going…", "nearly there")),
        (("Seriously…", "you're up to something"), ("Unbothered…", "still mixing")),
        (("Ahem…", "requests go in the queue"), ("Noted…", "back to the decks")),
        (("Really…", "again?"), ("Very funny…", "on with the show")),
    ],
];

/// A line's chance of being followed by an egg once the cooldown is over,
/// the lines that must come between two, and the most a making shows by
/// chance. Clicks are the user's own and always answered.
const EGG_CHANCE: f32 = 0.06;
const COOLDOWN: u32 = 5;
const CHANCE_MOST: u32 = 1;
/// An egg's first line stays up at least this long, so it can be read.
const OOPS_HOLD: f64 = 2.6;
/// How long each line stays up once typed.
const LINE_HOLD: f64 = 3.0;

/// Something the words or the deck do at a set time.
enum Event {
    Word(String),
    Line(String),
    LineTo(f32),
    Speed(f32),
    Kick(f32),
    Played,
}

struct Speck {
    at: (f32, f32),
    size: f32,
    delay: f32,
    drift: (f32, f32),
}

struct Crumb {
    at: (f32, f32),
    size: f32,
    drift: (f32, f32),
    born: f64,
}

struct Card {
    clock: Instant,
    events: Vec<(f64, Event)>,
    // The words: what shows, what it will be once the events queued are
    // played, and when they're done.
    word: String,
    word_after: String,
    line: String,
    line_alpha: f32,
    line_goal: f32,
    words_free: f64,
    next_line: f64,
    last_line: Option<(&'static str, &'static str)>,
    // The deck.
    spin: f32,
    speed: f32,
    speed_goal: f32,
    kick: f32,
    kick_goal: f32,
    across: f32,
    // How the making goes, and when the part, and its count, last changed.
    progress: Option<(u8, u32, u32)>,
    part_at: f64,
    done_at: f64,
    polled: f64,
    // The eggs.
    egg: Option<(Egg, f64)>,
    playing: bool,
    queued: Option<(Egg, Lines)>,
    since: u32,
    lucky: u32,
    last_egg: Option<Egg>,
    pokes: usize,
    last_poke: f64,
    last_reaction: Option<Lines>,
    specks: Vec<Speck>,
    crumbs: Vec<Crumb>,
    seed: u32,
    started: bool,
    last_frame: f64,
    bits_shown: bool,
    /// Made: when. The bars fill, the needle reaches the label, it says so.
    finished: Option<f64>,
    /// "All done" seen: when the card began to shrink to its strip.
    shrunk: Option<f64>,
}

impl Card {
    fn new() -> Self {
        Card {
            clock: Instant::now(),
            events: Vec::new(),
            word: String::new(),
            word_after: String::new(),
            line: String::new(),
            line_alpha: 0.0,
            line_goal: 0.0,
            words_free: 0.0,
            next_line: 0.0,
            last_line: None,
            spin: 0.0,
            speed: 1.0,
            speed_goal: 1.0,
            kick: 0.0,
            kick_goal: 0.0,
            across: 0.0,
            progress: None,
            part_at: 0.0,
            done_at: 0.0,
            polled: -1.0,
            egg: None,
            playing: false,
            queued: None,
            since: 0,
            lucky: 0,
            last_egg: None,
            pokes: 0,
            last_poke: -100.0,
            last_reaction: None,
            specks: Vec::new(),
            crumbs: Vec::new(),
            seed: 0x9e37_79b9 ^ std::process::id(),
            started: false,
            last_frame: 0.0,
            bits_shown: false,
            finished: None,
            shrunk: None,
        }
    }

    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    /// 0 to 1, a little random.
    fn random(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed % 10_000) as f32 / 10_000.0
    }

    fn at(&mut self, t: f64, e: Event) {
        self.events.push((t, e));
    }

    /// The words from `from`: untype the last, type the next, the line
    /// under fading out and in. When they're done.
    fn change(&mut self, from: f64, (word, line): (&str, &str), first: bool) -> f64 {
        let mut t = from;
        if !first {
            self.at(t, Event::LineTo(0.0));
            let now: Vec<char> = self.word_after.chars().collect();
            for n in (0..now.len()).rev() {
                t += 0.028;
                self.at(t, Event::Word(now[..n].iter().collect()));
            }
            t += 0.16;
        }
        self.at(t, Event::Line(line.into()));
        let chars: Vec<char> = word.chars().collect();
        for n in 1..=chars.len() {
            t += 0.055;
            self.at(t, Event::Word(chars[..n].iter().collect()));
        }
        self.at(t, Event::LineTo(1.0));
        self.word_after = word.into();
        t + 0.28
    }

    /// A line for the part the making is on, never the one just shown.
    fn pick_line(&mut self) -> (&'static str, &'static str) {
        let part = self.progress.map(|p| p.0).unwrap_or(0);
        let all = tonearm_core::dj::lines(part);
        let left: Vec<_> = all.iter().filter(|l| Some(**l) != self.last_line).collect();
        let pick = if left.is_empty() { all[0] } else { *left[(self.random() * left.len() as f32) as usize % left.len()] };
        self.last_line = Some(pick);
        pick
    }

    /// An egg: its act on the deck and its two lines, the first held so
    /// it can be read, the second once the act is over.
    fn play(&mut self, now: f64, egg: Egg, (oops, fixed): Lines) {
        self.playing = true;
        self.egg = Some((egg, now));
        let act_end = match egg {
            Egg::Backwards => {
                self.at(now, Event::Speed(-1.0));
                self.at(now + 2.6, Event::Speed(1.0));
                2.6
            }
            Egg::TooFast => {
                self.at(now, Event::Speed(4.0));
                self.at(now + 2.6, Event::Speed(1.0));
                2.6
            }
            Egg::Bumped => {
                // The card jolts, the needle skids out and bounces back.
                self.at(now, Event::Kick(26.0));
                self.at(now, Event::Speed(0.4));
                self.at(now + 0.26, Event::Kick(-5.0));
                self.at(now + 0.5, Event::Kick(6.0));
                self.at(now + 0.72, Event::Kick(0.0));
                self.at(now + 0.72, Event::Speed(1.0));
                0.72
            }
            Egg::Dusty => {
                // The arm lifts and the record stops; dust settles on it,
                // then a breath blows it off the edge.
                self.at(now, Event::Kick(16.0));
                self.at(now, Event::Speed(0.0));
                self.specks = (0..18)
                    .map(|_| {
                        let r = 19.0 + self.random() * 17.0;
                        let a = self.random() * std::f32::consts::TAU;
                        Speck {
                            at: (CENTRE.0 + r * a.cos(), CENTRE.1 + r * a.sin()),
                            size: 0.5 + self.random() * 0.9,
                            delay: self.random() * 0.5,
                            drift: (-50.0 - self.random() * 40.0, -6.0 + self.random() * 10.0),
                        }
                    })
                    .collect();
                self.at(now + 2.6, Event::Kick(0.0));
                self.at(now + 2.6, Event::Speed(1.0));
                2.6
            }
            Egg::Snack => {
                // The record winds down; a donut pops up and goes in
                // three bites, crumbs falling.
                self.at(now, Event::Speed(0.15));
                self.crumbs.clear();
                self.at(now + 2.66, Event::Speed(1.0));
                2.66
            }
        };
        let typed = self.change(now, oops, false);
        let held = typed.max(now + act_end) + OOPS_HOLD;
        let done = self.change(held, fixed, false);
        self.at(done, Event::Played);
        self.words_free = done;
        self.next_line = done + LINE_HOLD;
        self.since = 0;
        self.last_egg = Some(egg);
    }

    /// A click bumps the turntable; poking again soon after, the DJ notices.
    fn poke(&mut self) {
        if self.playing || self.queued.is_some() || self.finished.is_some() {
            return;
        }
        let now = self.now();
        self.pokes = if now - self.last_poke < 20.0 { (self.pokes + 1).min(POKES.len() - 1) } else { 0 };
        self.last_poke = now;
        let all = POKES[self.pokes];
        let left: Vec<&Lines> = all.iter().filter(|l| Some(**l) != self.last_reaction).collect();
        let pick = *left[(self.random() * left.len() as f32) as usize % left.len()];
        self.last_reaction = Some(pick);
        self.queued = Some((Egg::Bumped, pick));
        self.next_line = now;
    }

    /// Today's mixes are made: the last line, and nothing after. When the
    /// card has been seen finished and can shrink to its strip.
    fn finish(&mut self) -> f64 {
        if let Some(at) = self.finished {
            return at;
        }
        let now = self.now();
        self.queued = None;
        // The line showing is up its full time first, and "All done" as long.
        let from = self.next_line.max(self.words_free).max(now);
        let last = if tonearm_core::dj::any_made() { ("All done…", "here are today's mixes") } else { tonearm_core::dj::NONE_MADE.0 };
        let typed = self.change(from, last, false);
        self.words_free = typed;
        self.next_line = f64::INFINITY;
        let at = typed + LINE_HOLD;
        self.finished = Some(at);
        at
    }

    /// How full the step's bar is, 0 to 1, from what the core reports.
    fn step_fill(&self, now: f64) -> f32 {
        let Some((part, done, of)) = self.progress else { return 0.0 };
        let part = part as usize;
        let step = STEP_OF_PART.get(part).copied().unwrap_or(3);
        let parts = STEP_OF_PART.iter().filter(|s| **s == step).count();
        let first = STEP_OF_PART.iter().position(|s| *s == step).unwrap_or(0);
        let within = if of > 0 {
            let creep = if done < of { 0.6 * (1.0 - (-(now - self.done_at) as f32 / 1.5).exp()) } else { 0.0 };
            ((done as f32 + creep) / of as f32).clamp(0.0, 1.0)
        } else {
            0.9 * (1.0 - (-(now - self.part_at) as f32 / 2.5).exp())
        };
        ((part - first) as f32 + within) / parts as f32
    }

    /// A frame: what's due plays, the deck moves, the next line or egg
    /// comes when it's time.
    fn frame(&mut self) {
        let now = self.now();
        let dt = ((now - self.last_frame) as f32).min(0.05);
        self.last_frame = now;
        if now - self.polled >= 0.5 {
            self.polled = now;
            let next = tonearm_core::dj::progress();
            if let Some(n) = next {
                match self.progress {
                    Some(was) if was.0 == n.0 => {
                        if was.1 != n.1 {
                            self.done_at = now;
                        }
                    }
                    _ => {
                        self.part_at = now;
                        self.done_at = now;
                    }
                }
                self.progress = Some(n);
            }
        }
        if !self.started {
            self.started = true;
            if self.word.is_empty() {
                let line = self.pick_line();
                self.words_free = self.change(now, line, true);
            } else {
                self.line_alpha = 1.0;
                self.line_goal = 1.0;
                self.words_free = now;
            }
            self.next_line = self.words_free + LINE_HOLD;
        }
        // Due events, in order.
        if self.events.iter().any(|(t, _)| *t <= now) {
            self.events.sort_by(|a, b| a.0.total_cmp(&b.0));
            let due = self.events.iter().take_while(|(t, _)| *t <= now).count();
            for (_, e) in self.events.drain(..due).collect::<Vec<_>>() {
                match e {
                    Event::Word(w) => self.word = w,
                    Event::Line(l) => self.line = l,
                    Event::LineTo(a) => self.line_goal = a,
                    Event::Speed(s) => self.speed_goal = s,
                    Event::Kick(k) => self.kick_goal = k,
                    Event::Played => {
                        self.playing = false;
                        self.egg = None;
                        self.specks.clear();
                        self.crumbs.clear();
                    }
                }
            }
        }
        // The next line, or an egg.
        if !self.playing && now >= self.next_line && now >= self.words_free {
            if let Some((egg, lines)) = self.queued.take() {
                self.play(now, egg, lines);
            } else if self.since >= COOLDOWN && self.lucky < CHANCE_MOST && self.random() < EGG_CHANCE {
                let left: Vec<(Egg, Lines)> = CHANCE_EGGS.iter().copied().filter(|(e, _)| Some(*e) != self.last_egg).collect();
                let (egg, lines) = left[(self.random() * left.len() as f32) as usize % left.len()];
                self.lucky += 1;
                self.play(now, egg, lines);
            } else {
                self.since += 1;
                let line = self.pick_line();
                self.words_free = self.change(now, line, false);
                self.next_line = self.words_free + LINE_HOLD;
            }
        }
        // The deck.
        self.speed += (self.speed_goal - self.speed) * (dt * 4.0).min(1.0);
        self.kick += (self.kick_goal - self.kick) * (dt * 14.0).min(1.0);
        self.spin = (self.spin + dt * self.speed * 200.0 + 360.0) % 360.0;
        let goal = match self.progress {
            // Shrunk to the strip, the arm is back at its rest.
            _ if self.shrunk.is_some() => -0.55,
            _ if self.finished.is_some() => 1.0,
            None => 0.04,
            Some((part, ..)) => {
                let step = STEP_OF_PART.get(part as usize).copied().unwrap_or(3);
                let before: f32 = STEP_SECONDS[..step].iter().sum();
                let total: f32 = STEP_SECONDS.iter().sum();
                0.04 + 0.96 * (before + self.step_fill(now) * STEP_SECONDS[step]) / total
            }
        };
        self.across += (goal - self.across) * (dt * 2.4).min(1.0);
        let step = (1.0 / 0.28) * dt;
        self.line_alpha = if self.line_goal > self.line_alpha {
            (self.line_alpha + step).min(self.line_goal)
        } else {
            (self.line_alpha - step).max(self.line_goal)
        };
    }

    /// The bump's jolt: pixels across and degrees of tilt.
    fn shake(&self, now: f64) -> (f32, f32) {
        let Some((Egg::Bumped, from)) = self.egg else { return (0.0, 0.0) };
        let t = ((now - from) / 0.62) as f32;
        if !(0.0..1.0).contains(&t) {
            return (0.0, 0.0);
        }
        let keys = [0.0, 0.12, 0.26, 0.40, 0.56, 0.72, 1.0];
        let xs = [0.0, -7.0, 6.0, -4.0, 3.0, -1.5, 0.0];
        let rs = [0.0, -1.4, 1.1, -0.6, 0.35, -0.15, 0.0];
        let mut i = 0;
        while i < keys.len() - 2 && t > keys[i + 1] {
            i += 1;
        }
        let f = (t - keys[i]) / (keys[i + 1] - keys[i]);
        (xs[i] + (xs[i + 1] - xs[i]) * f, rs[i] + (rs[i + 1] - rs[i]) * f)
    }

    /// The donut: how far it's up, and its bites so far.
    fn donut(&mut self, now: f64) -> (f32, i32) {
        let Some((Egg::Snack, from)) = self.egg else { return (0.0, 0) };
        let t = now - from;
        let bites = [0.8, 1.32, 1.84].iter().filter(|b| t >= **b).count() as i32;
        // Each bite drops crumbs.
        let crumb_from = [(24.0, 82.0), (22.0, 95.0), (9.0, 90.0)];
        while (self.crumbs.len() as i32) < bites * 4 {
            let b = self.crumbs.len() / 4;
            let (x, y) = crumb_from[b];
            let at = (x - 3.0 + self.random() * 4.0, y);
            let size = 0.6 + self.random() * 0.6;
            let drift = (-4.0 + self.random() * 8.0, 10.0 + self.random() * 8.0);
            self.crumbs.push(Crumb { at, size, drift, born: from + [0.8, 1.32, 1.84][b] });
        }
        let up = if t < 0.42 {
            let p = (t / 0.42) as f32;
            1.0 - (1.0 - p) * (1.0 - p)
        } else if t < 2.36 {
            1.0
        } else {
            (1.0 - ((t - 2.36) / 0.25) as f32).max(0.0)
        };
        (up, bites)
    }

    /// Dust, breath and crumbs, where they are now.
    fn bits(&self, now: f64) -> Vec<DjBit> {
        let mut out = Vec::new();
        let dot = |x: f32, y: f32, r: f32, a: f32, c: Color| DjBit { x: x - r, y: y - r, w: 2.0 * r, h: 2.0 * r, a, c };
        if let Some((Egg::Dusty, from)) = self.egg {
            let t = (now - from) as f32;
            let dust_in = ((t - 0.35) / 0.95).clamp(0.0, 1.0);
            let dust_off = ((t - 1.5) / 1.1).clamp(0.0, 1.0);
            for s in &self.specks {
                let appear = ((dust_in * 1.5 - s.delay) * 2.0).clamp(0.0, 1.0);
                let start = (112.0 - s.at.0) / 112.0 * 0.35;
                let blow = ((dust_off - start) / 0.55).clamp(0.0, 1.0);
                let e = 1.0 - (1.0 - blow) * (1.0 - blow);
                let a = 0.9 * appear * (1.0 - blow);
                if a > 0.0 {
                    out.push(dot(s.at.0 + s.drift.0 * e, s.at.1 + s.drift.1 * e, s.size, a, Color::from_rgb_u8(0xef, 0xe6, 0xd8)));
                }
            }
            // Three breaths sweep in from the right.
            for i in 0..3 {
                let g = ((dust_off - i as f32 * 0.06) / 0.6).clamp(0.0, 1.0);
                if g <= 0.0 || g >= 1.0 {
                    continue;
                }
                let a = if g < 0.25 { g / 0.25 * 0.75 } else { 0.75 * (1.0 - (g - 0.25) / 0.75) };
                let h = 2.2 - i as f32 * 0.4;
                let x = 112.0 - g * 150.0;
                out.push(DjBit { x, y: 44.0 + i as f32 * 14.0 - h / 2.0 - g * 4.0, w: 34.0, h, a, c: Color::from_rgb_u8(255, 255, 255) });
            }
        }
        for c in &self.crumbs {
            let t = ((now - c.born) / 0.6).clamp(0.0, 1.0) as f32;
            if t > 0.0 && t < 1.0 {
                let e = t * t;
                out.push(dot(c.at.0 + c.drift.0 * e, c.at.1 + c.drift.1 * e, c.size, 1.0 - t, Color::from_rgb_u8(0xd9, 0x95, 0x4f)));
            }
        }
        out
    }

    /// Back in view: an egg cut short leaves the deck as it should be.
    fn reset_eggs(&mut self) {
        self.events.clear();
        self.egg = None;
        self.playing = false;
        self.queued = None;
        self.specks.clear();
        self.crumbs.clear();
        self.speed_goal = if self.shrunk.is_some() { 0.3 } else { 1.0 };
        self.kick_goal = 0.0;
        self.word = self.word_after.clone();
        self.started = false;
        self.last_frame = self.now();
    }
}

thread_local! {
    static CARD: RefCell<Card> = RefCell::new(Card::new());
    static TIMER: Timer = Timer::default();
    static BITS: Rc<VecModel<DjBit>> = Rc::new(VecModel::default());
}

/// How far the card has shrunk to its strip, 0 to 1, eased.
fn shrink(card: &Card, now: f64) -> f32 {
    let Some(from) = card.shrunk else { return 0.0 };
    let t = (((now - from) / 0.7) as f32).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// The strip's two lines: the time left, or with no mixes how they come.
fn count_down(card: &DjCard, next: Instant, words: &str) {
    if !tonearm_core::dj::any_made() {
        let (title, under) = tonearm_core::dj::NONE_MADE.1;
        card.set_count(title.into());
        card.set_come_back(under.into());
        return;
    }
    let left = next.saturating_duration_since(Instant::now()).as_secs();
    card.set_count(format!("Fresh mixes in {}:{:02}:{:02}", left / 3600, left / 60 % 60, left % 60).into());
    card.set_come_back(format!("Come back {words}").into());
}

/// Starts the card, a frame at a time, while `showing` says Home has it,
/// holding still while `covered` says it can't be seen.
/// When the making is over and "All done" has been seen, the card shrinks
/// to a strip counting down to the next mixes, and `done` puts today's in.
pub fn start(ui: &AppWindow, showing: impl Fn() -> bool + 'static, covered: impl Fn() -> bool + 'static, done: impl Fn() + 'static) {
    let global = ui.global::<DjCard>();
    BITS.with(|bits| global.set_bits(bits.clone().into()));
    global.on_poke(|| CARD.with(|c| c.borrow_mut().poke()));
    CARD.with(|c| {
        let mut card = c.borrow_mut();
        // Another making since the last one finished: the card starts afresh.
        if card.finished.is_some() && tonearm_core::dj::progress().is_some() {
            *card = Card::new();
        }
        // Nothing being made, and none seen: the strip from the start.
        if tonearm_core::dj::progress().is_none() && card.progress.is_none() && card.finished.is_none() {
            let long_ago = card.now() - 60.0;
            card.finished = Some(long_ago);
            card.shrunk = Some(long_ago);
            card.speed_goal = 0.3;
            card.speed = 0.3;
            card.across = -0.55;
            card.next_line = f64::INFINITY;
            card.started = true;
        }
        card.reset_eggs();
    });
    let words = tonearm_core::dj::next_in_words();
    let next = std::time::Instant::now() + Duration::from_secs(tonearm_core::dj::seconds_to_next());
    let weak = ui.as_weak();
    let arms = (arm_for(OUTER), arm_for(INNER));
    TIMER.with(|timer| {
        timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let _span = crate::ui_timing::span("dj card");
            let stop = || TIMER.with(|t| t.stop());
            let Some(ui) = weak.upgrade() else { return stop() };
            if !showing() {
                return stop();
            }
            // Out of sight: nothing changes, so nothing is drawn, until it
            // shows again and carries on where its clock has got to.
            if covered() {
                return;
            }
            // Made: the card finishes, is seen to, then shrinks as today's
            // mixes are put in under it.
            if tonearm_core::dj::progress().is_none() {
                let begin = CARD.with(|c| {
                    let mut card = c.borrow_mut();
                    let at = card.finish();
                    let now = card.now();
                    let begin = now >= at && card.shrunk.is_none();
                    if begin {
                        card.shrunk = Some(now);
                        card.speed_goal = 0.3;
                    }
                    begin
                });
                if begin {
                    done();
                }
            }
            // Shrunk to the strip with nothing being made: it holds still and
            // only its countdown changes, once a second, so an idle Home
            // doesn't redraw the window every frame.
            let resting = tonearm_core::dj::progress().is_none()
                && CARD.with(|c| {
                    let card = c.borrow();
                    shrink(&card, card.now()) >= 1.0
                });
            TIMER.with(|t| {
                let every = Duration::from_millis(if resting { 1000 } else { 16 });
                if t.interval() != every {
                    t.set_interval(every);
                }
            });
            if resting {
                let g = ui.global::<DjCard>();
                g.set_small(1.0);
                count_down(&g, next, &words);
                return;
            }
            CARD.with(|c| {
                let mut card = c.borrow_mut();
                card.frame();
                let now = card.now();
                let g = ui.global::<DjCard>();
                g.set_word(SharedString::from(card.word.as_str()));
                g.set_line(SharedString::from(card.line.as_str()));
                g.set_line_alpha(card.line_alpha);
                let step = card.progress.map(|p| STEP_OF_PART.get(p.0 as usize).copied().unwrap_or(3)).unwrap_or(0);
                let finished = card.finished.is_some();
                g.set_small(shrink(&card, now));
                if card.shrunk.is_some() {
                    count_down(&g, next, &words);
                }
                g.set_step(if finished { STEP_NAMES.len() as i32 } else { step as i32 });
                g.set_fill(card.step_fill(now));
                let label = match card.progress {
                    _ if finished && !tonearm_core::dj::any_made() => String::new(),
                    _ if finished => "Ready".to_string(),
                    Some((4, done, of)) if of > 0 => format!("Covers {done} of {of}"),
                    _ => STEP_NAMES[step].to_string(),
                };
                g.set_label(label.into());
                g.set_spin(card.spin);
                let wobble = (now as f32 * 7.0).sin() * 0.12 * card.speed.abs();
                g.set_turn(arms.0 + (arms.1 - arms.0) * card.across - card.kick + wobble);
                let (x, r) = card.shake(now);
                g.set_shake_x(x);
                g.set_shake_r(r);
                let (up, bites) = card.donut(now);
                g.set_donut(up);
                g.set_bites(bites);
                let bits = card.bits(now);
                if !bits.is_empty() || card.bits_shown {
                    card.bits_shown = !bits.is_empty();
                    BITS.with(|m| {
                        if m.row_count() == bits.len() {
                            for (i, b) in bits.into_iter().enumerate() {
                                m.set_row_data(i, b);
                            }
                        } else {
                            m.set_vec(bits);
                        }
                    });
                }
            });
        });
    });
}
