//! The background of expanded Now playing: the cover blurred to a soft
//! wash of its colours, flowing slowly like ink in water. Pixels are RGBA,
//! four bytes each, row by row. The results are small; the app stretches
//! them smoothly over the whole view.

/// How many pixels a side the still backdrop is worked out at.
pub const BASE: usize = 32;
/// How many pixels a side each frame of the flow is.
pub const FRAME: usize = 64;
/// How many pixels a side a frame is once `stretch`ed for showing.
pub const SHOWN: usize = 256;

/// A very blurred copy of the `width` by `height` picture `rgba`: shrunk to
/// `BASE` pixels a side by averaging, then softened twice more so no block
/// edges show when it is stretched. `BASE * BASE * 4` bytes.
pub fn backdrop(rgba: &[u8], width: usize, height: usize) -> Vec<u8> {
    let (w, h, n) = (width, height, BASE);
    let mut small = vec![[0f32; 3]; n * n];
    if w > 0 && h > 0 && rgba.len() >= w * h * 4 {
        for y in 0..n {
            let (y0, y1) = (y * h / n, ((y + 1) * h / n).max(y * h / n + 1).min(h));
            for x in 0..n {
                let (x0, x1) = (x * w / n, ((x + 1) * w / n).max(x * w / n + 1).min(w));
                let mut sum = [0f32; 3];
                for yy in y0..y1 {
                    for p in rgba[(yy * w + x0) * 4..(yy * w + x1) * 4].chunks_exact(4) {
                        sum[0] += p[0] as f32;
                        sum[1] += p[1] as f32;
                        sum[2] += p[2] as f32;
                    }
                }
                let count = ((y1 - y0) * (x1 - x0)).max(1) as f32;
                small[y * n + x] = [sum[0] / count, sum[1] / count, sum[2] / count];
            }
        }
    }
    // Two passes of a 5 by 5 box, edges held.
    for _ in 0..2 {
        let before = small.clone();
        for y in 0..n {
            for x in 0..n {
                let mut sum = [0f32; 3];
                for dy in -2i32..=2 {
                    for dx in -2i32..=2 {
                        let yy = (y as i32 + dy).clamp(0, n as i32 - 1) as usize;
                        let xx = (x as i32 + dx).clamp(0, n as i32 - 1) as usize;
                        let p = before[yy * n + xx];
                        sum[0] += p[0];
                        sum[1] += p[1];
                        sum[2] += p[2];
                    }
                }
                small[y * n + x] = [sum[0] / 25.0, sum[1] / 25.0, sum[2] / 25.0];
            }
        }
    }
    // A light cover would make a light background, and white words on it
    // hard to read. Each pixel is held to a brightness the words stand out
    // on, keeping its colour; darker covers are left as they are.
    const BRIGHTEST: f32 = 96.0;
    let mut out = Vec::with_capacity(n * n * 4);
    for s in &small {
        let luma = 0.2126 * s[0] + 0.7152 * s[1] + 0.0722 * s[2];
        let k = if luma > BRIGHTEST { BRIGHTEST / luma } else { 1.0 };
        out.extend_from_slice(&[(s[0] * k) as u8, (s[1] * k) as u8, (s[2] * k) as u8, 255]);
    }
    out
}

/// `base`, a `width` by `height` backdrop, flowing like liquid at `t`
/// seconds. Each point reads its colour from somewhere else, and where it
/// reads from is itself pushed around by a slower current, twice over, so
/// the colours curl, fold and swirl into one another like ink in water,
/// and never repeat quite the same. Zoomed in, so the edges never show,
/// and a little more saturated, so the movement reads. `FRAME * FRAME * 4`
/// bytes.
///
/// Made many times a second, so the slow current, which only varies along
/// one axis at a time, is worked out once a row and once a column.
pub fn wave(base: &[u8], width: usize, height: usize, t: f32) -> Vec<u8> {
    bytes(&wave_frame(base, width, height, t))
}

/// `wave`, enlarged smoothly to `SHOWN` pixels a side for showing.
pub fn wave_shown(base: &[u8], width: usize, height: usize, t: f32) -> Vec<u8> {
    stretch_frame(&wave_frame(base, width, height, t), FRAME)
}

/// `wave`'s colours, kept as fractions so nothing is rounded until shown.
fn wave_frame(base: &[u8], width: usize, height: usize, t: f32) -> Vec<[f32; 3]> {
    let n = FRAME;
    let (w, h) = (width, height);
    let mut out = vec![[0f32; 3]; n * n];
    if w < 2 || h < 2 || base.len() < w * h * 4 {
        return out;
    }
    let at = |x: usize, y: usize| {
        let i = (y.min(h - 1) * w + x.min(w - 1)) * 4;
        [base[i] as f32, base[i + 1] as f32, base[i + 2] as f32]
    };
    // -1 to 1 across the image.
    let coord = |i: usize| i as f32 / (n - 1) as f32 * 2.0 - 1.0;
    // The slow current's parts: those along x, and those along y.
    let mut along_x = [[0f32; 2]; FRAME];
    let mut along_y = [[0f32; 2]; FRAME];
    for i in 0..n {
        let c = coord(i);
        along_x[i] = [(c * 1.7 + t * 0.21).sin(), 0.5 * (c * 2.3 + t * 0.23).cos()];
        along_y[i] = [0.5 * (c * 2.9 - t * 0.17).sin(), (c * 1.9 - t * 0.19).cos()];
    }
    for y in 0..n {
        let v = coord(y);
        for x in 0..n {
            let u = coord(x);
            // The slow current.
            let qx = along_x[x][0] + along_y[y][0];
            let qy = along_y[y][1] + along_x[x][1];
            // The current it carries, which curls the colours.
            let rx = ((u + 0.9 * qx) * 2.1 + t * 0.29).sin();
            let ry = ((v + 0.9 * qy) * 2.4 - t * 0.25).cos();
            let (su, sv) = (u * 0.55 + 0.32 * rx, v * 0.55 + 0.32 * ry);
            let fx = (su * 0.5 + 0.5).clamp(0.0, 1.0) * (w - 1) as f32;
            let fy = (sv * 0.5 + 0.5).clamp(0.0, 1.0) * (h - 1) as f32;
            let (x0, y0) = (fx as usize, fy as usize);
            let (ax, ay) = (fx - x0 as f32, fy - y0 as f32);
            let (p00, p10, p01, p11) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1));
            let mut c = [0f32; 3];
            for k in 0..3 {
                let top = p00[k] + (p10[k] - p00[k]) * ax;
                let bottom = p01[k] + (p11[k] - p01[k]) * ax;
                c[k] = top + (bottom - top) * ay;
            }
            // Pushed away from grey, so the colours stand apart as they flow.
            let grey = (c[0] + c[1] + c[2]) / 3.0;
            let o = &mut out[y * n + x];
            for k in 0..3 {
                o[k] = (grey + (c[k] - grey) * 1.35).clamp(0.0, 255.0);
            }
        }
    }
    // Where the flow folds over itself it leaves a crease. Two light
    // softenings melt those into the rest.
    let mut copy = out.clone();
    for _ in 0..2 {
        copy.copy_from_slice(&out);
        for y in 0..n {
            for x in 0..n {
                let mut sum = [0f32; 3];
                let mut count = 0.0;
                for yy in y.saturating_sub(1)..(y + 2).min(n) {
                    for xx in x.saturating_sub(1)..(x + 2).min(n) {
                        let p = copy[yy * n + xx];
                        sum[0] += p[0];
                        sum[1] += p[1];
                        sum[2] += p[2];
                        count += 1.0;
                    }
                }
                out[y * n + x] = [sum[0] / count, sum[1] / count, sum[2] / count];
            }
        }
    }
    out
}

/// `mesh_look` drawn into a frame, `FRAME * FRAME * 4` bytes, as `wave` is:
/// for the phone, which enlarges it smoothly as it draws.
pub fn mesh(base: &[u8], width: usize, height: usize, t: f32) -> Vec<u8> {
    bytes(&mesh_frame(base, width, height, t))
}

/// The cover's main colours: up to `k` groups of like pixels in `base`,
/// each as its average colour and the share of the picture it covers,
/// most covered first.
fn palette(base: &[u8], width: usize, height: usize, k: usize) -> Vec<([f32; 3], f32)> {
    let pixels: Vec<[f32; 3]> = base
        .chunks_exact(4)
        .take(width * height)
        .map(|p| [p[0] as f32, p[1] as f32, p[2] as f32])
        .collect();
    if pixels.is_empty() {
        return Vec::new();
    }
    let dist = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2);
    // Started apart: each next centre the pixel farthest from those so far.
    let mut centres = vec![pixels[pixels.len() / 2]];
    while centres.len() < k {
        let far = pixels
            .iter()
            .copied()
            .max_by(|a, b| {
                let da = centres.iter().map(|c| dist(*a, *c)).fold(f32::MAX, f32::min);
                let db = centres.iter().map(|c| dist(*b, *c)).fold(f32::MAX, f32::min);
                da.total_cmp(&db)
            })
            .unwrap();
        if centres.iter().any(|c| dist(*c, far) < 1.0) {
            break;
        }
        centres.push(far);
    }
    let mut counts = vec![0usize; centres.len()];
    for _ in 0..8 {
        let mut sums = vec![[0f32; 3]; centres.len()];
        counts.iter_mut().for_each(|c| *c = 0);
        for p in &pixels {
            let (best, _) = centres
                .iter()
                .enumerate()
                .map(|(i, c)| (i, dist(*p, *c)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            for j in 0..3 {
                sums[best][j] += p[j];
            }
            counts[best] += 1;
        }
        for (i, c) in centres.iter_mut().enumerate() {
            if counts[i] > 0 {
                let n = counts[i] as f32;
                *c = [sums[i][0] / n, sums[i][1] / n, sums[i][2] / n];
            }
        }
    }
    let total = pixels.len() as f32;
    let mut out: Vec<([f32; 3], f32)> = centres
        .into_iter()
        .zip(counts)
        .filter(|(_, n)| *n > 0)
        .map(|(c, n)| (c, n as f32 / total))
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

/// The mesh at a moment: a ground colour, and soft round patches of colour
/// over it, each fading out from its middle. The desktop draws this itself
/// with smooth gradients at the window's full size; the phone gets it
/// drawn into a small frame (`mesh`).
#[derive(Clone, Debug, PartialEq)]
pub struct MeshLook {
    pub ground: [f32; 3],
    /// Each patch's colour, and its middle, 0 to 1 across and down.
    pub patches: Vec<([f32; 3], f32, f32)>,
}

/// How far each patch reaches, as a share of the longer side.
pub const MESH_REACH: f32 = 0.62;
/// How strong a patch is at its middle.
pub const MESH_STRENGTH: f32 = 0.85;

/// How strong a patch is a share `d` of its reach from its middle: a
/// smooth falloff to nothing at the rim, so no edge shows where it ends.
pub fn mesh_falloff(d: f32) -> f32 {
    let d = d.clamp(0.0, 1.0);
    MESH_STRENGTH * (1.0 - d * d * d * (d * (d * 6.0 - 15.0) + 10.0))
}

/// The mesh of `base`, a `width` by `height` backdrop, at `t` seconds: the
/// cover's four main colours, each home in a quarter of the view and
/// drifting slowly around it, on paths whose speeds share no rhythm, so
/// they never line up the same way twice. The ground is the main colour,
/// darker.
pub fn mesh_look(base: &[u8], width: usize, height: usize, t: f32) -> MeshLook {
    if width < 2 || height < 2 || base.len() < width * height * 4 {
        return MeshLook { ground: [0.0; 3], patches: Vec::new() };
    }
    // Each patch's home, and its speed (radians a second) round it.
    const HOMES: [(f32, f32, f32); 4] = [(0.20, 0.25, 0.071), (0.80, 0.20, -0.053), (0.75, 0.80, 0.061), (0.25, 0.75, -0.083)];
    let colours = palette(base, width, height, HOMES.len());
    let rich = |c: [f32; 3]| {
        // A little richer, so the patches read as separate colours.
        let grey = (c[0] + c[1] + c[2]) / 3.0;
        [0, 1, 2].map(|k| (grey + (c[k] - grey) * 1.4).clamp(0.0, 255.0))
    };
    let ground = colours.first().map_or([0.0; 3], |(c, _)| rich(*c).map(|v| v * 0.55));
    let patches = (0..HOMES.len())
        .filter_map(|i| {
            // Fewer colours than patches: they take turns.
            let (c, _) = colours.get(i % colours.len().max(1))?;
            let (hx, hy, speed) = HOMES[i];
            let phase = t * speed + i as f32 * 1.7;
            let x = hx + 0.16 * phase.cos();
            let y = hy + 0.16 * (phase * 0.9 + i as f32 * 0.6).sin();
            Some((rich(*c), x, y))
        })
        .collect();
    MeshLook { ground, patches }
}

/// `a` turning into `b`: all `a` at `k` 0, all `b` at 1. Patches pair up in
/// order; where one look has more, the extras fade in or out.
pub fn mix_looks(a: &MeshLook, b: &MeshLook, k: f32) -> MeshLook {
    let k = k.clamp(0.0, 1.0);
    let lerp = |x: [f32; 3], y: [f32; 3]| [0, 1, 2].map(|i| x[i] + (y[i] - x[i]) * k);
    let count = a.patches.len().max(b.patches.len());
    let patches = (0..count)
        .map(|i| match (a.patches.get(i), b.patches.get(i)) {
            (Some(p), Some(q)) => (lerp(p.0, q.0), p.1 + (q.1 - p.1) * k, p.2 + (q.2 - p.2) * k),
            (Some(p), None) => (lerp(p.0, a.ground), p.1, p.2),
            (None, Some(q)) => (lerp(b.ground, q.0), q.1, q.2),
            (None, None) => unreachable!(),
        })
        .collect();
    MeshLook { ground: lerp(a.ground, b.ground), patches }
}

fn mesh_frame(base: &[u8], width: usize, height: usize, t: f32) -> Vec<[f32; 3]> {
    let n = FRAME;
    let look = mesh_look(base, width, height, t);
    let mut out = vec![look.ground; n * n];
    for yy in 0..n {
        let v = yy as f32 / (n - 1) as f32;
        for xx in 0..n {
            let u = xx as f32 / (n - 1) as f32;
            let mut c = look.ground;
            // Laid one over another, as the desktop draws them.
            for (colour, x, y) in &look.patches {
                let d = ((u - x).powi(2) + (v - y).powi(2)).sqrt() / MESH_REACH;
                let a = mesh_falloff(d);
                for k in 0..3 {
                    c[k] += (colour[k] - c[k]) * a;
                }
            }
            out[yy * n + xx] = c;
        }
    }
    out
}

/// `frame`, `n` pixels a side, enlarged to `SHOWN` pixels a side for
/// showing. Stretched straight by the window, a small frame shows its
/// pixels as faint creases; enlarged here along a smooth curve first, the
/// window's stretch has none to show. No grain against banding: the window
/// enlarges this again several times over, which turned grain into blotches.
fn stretch_frame(frame: &[[f32; 3]], n: usize) -> Vec<u8> {
    let m = SHOWN;
    // For each shown pixel along a side: the four frame pixels it reads
    // from and how much of each, along a Catmull-Rom curve.
    let taps: Vec<([usize; 4], [f32; 4])> = (0..m)
        .map(|i| {
            let f = ((i as f32 + 0.5) * n as f32 / m as f32 - 0.5).clamp(0.0, (n - 1) as f32);
            let i0 = f.floor() as isize;
            let a = f - i0 as f32;
            let at = |d: isize| (i0 + d).clamp(0, n as isize - 1) as usize;
            let (a2, a3) = (a * a, a * a * a);
            let w = [
                0.5 * (-a3 + 2.0 * a2 - a),
                0.5 * (3.0 * a3 - 5.0 * a2 + 2.0),
                0.5 * (-3.0 * a3 + 4.0 * a2 + a),
                0.5 * (a3 - a2),
            ];
            ([at(-1), at(0), at(1), at(2)], w)
        })
        .collect();
    // Across first: n rows of m.
    let mut wide = vec![[0f32; 3]; n * m];
    for y in 0..n {
        let row = &frame[y * n..(y + 1) * n];
        for (x, (i, w)) in taps.iter().enumerate() {
            let mut c = [0f32; 3];
            for j in 0..4 {
                let p = row[i[j]];
                c[0] += p[0] * w[j];
                c[1] += p[1] * w[j];
                c[2] += p[2] * w[j];
            }
            wide[y * m + x] = c;
        }
    }
    // Then down.
    let mut out = vec![0u8; m * m * 4];
    for (y, (i, w)) in taps.iter().enumerate() {
        for x in 0..m {
            let mut c = [0f32; 3];
            for j in 0..4 {
                let p = wide[i[j] * m + x];
                c[0] += p[0] * w[j];
                c[1] += p[1] * w[j];
                c[2] += p[2] * w[j];
            }
            let o = (y * m + x) * 4;
            for k in 0..3 {
                out[o + k] = (c[k] + 0.5).clamp(0.0, 255.0) as u8;
            }
            out[o + 3] = 255;
        }
    }
    out
}

fn bytes(frame: &[[f32; 3]]) -> Vec<u8> {
    frame.iter().flat_map(|c| [c[0] as u8, c[1] as u8, c[2] as u8, 255]).collect()
}
