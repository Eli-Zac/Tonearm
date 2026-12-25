// Snow that falls over the start of the landing page onto a deep blanket along
// the top of `ledge`. The mouse ploughs it: pushed snow gathers into snowballs,
// which grow as they roll, tip off the ends, and can be picked up and thrown.
// Three put one on another are a snowman, who walks about; a fourth is too
// many, and they fall in a heap.

import { BALL, LIGHT, ball as ballPaper, blanket, underside } from "./paper.js";
import { dressBody, dressHead } from "./snowman.js";

const COLUMN = 4; // px across, for each height kept of the settled snow
const DEEPEST = 72;
const CLEAR = 22; // left between the snow and the words above it
const BULGE = 5; // how far it hangs past the ledge's ends
const FILLS = 80; // seconds of falling snow in the whole blanket
const REPOSE = 0.45; // the steepest slope the snow holds
const SOFT = 5; // columns to each side that a height is drawn with
const HAND = 15; // the mouse's radius against the snow
const PUSH = 200; // px/s, a slower hand is reaching for a ball, not pushing it
const BIGGEST = 24; // a snowball's radius
const BALLS = 12; // lying about, besides those stacked, before no more are made
const TALLEST = 3;
const GRAVITY = 480;
const HARD = 560; // px/s, a hit that breaks snowballs: a fall of 330 px
const FASTEST = 700; // px/s, for a ball thrown
const HASTE = 1800; // px/s, for a ball held
const GATHERS = 7000; // px/s², how soon a held ball gets there
const SKIMS = 600; // px/s, faster across a ball than anyone sets one down on it
const CLINGS = 40; // px the hand goes in over the ledge before a ball beside it climbs

const TOUCHED = 2.5; // seconds a snowman looks at where a finger was
const BLINK = 0.24; // seconds

const clamp = (v, low, high) => Math.max(low, Math.min(high, v));
const between = (low, high) => low + Math.random() * (high - low);
const area = (r) => Math.PI * r * r;
const radius = (a) => Math.sqrt(a / Math.PI);
/** How much of the way to go in `dt`, for something nearing its goal at `rate` a second. */
const ease = (rate, dt) => 1 - Math.exp(-rate * dt);

export function snow(ledge) {
  const canvas = document.createElement("canvas");
  canvas.className = "snow";
  canvas.setAttribute("aria-hidden", "true");
  document.body.append(canvas);
  const g = canvas.getContext("2d");
  const accent = getComputedStyle(document.documentElement).getPropertyValue("--accent");

  let width = 0, height = 0;
  let below = 0; // how far down a falling ball is followed, a screen past the ledge
  let floor = 0; // where the flakes have faded out
  let left = 0, right = 0, top = 0, corner = 0; // the ledge, on the page
  let deepest = DEEPEST;
  let owed = 0; // px² of snow fallen, that the next flake to land brings
  let heights = new Float32Array(0);
  let shown = new Float32Array(0); // the heights as drawn, on their way there
  let flakes = [];
  let balls = [];
  let melting = []; // broken balls, sinking into the snow
  let spray = [];
  const hand = { x: 0, y: 0, vx: 0, vy: 0, at: 0, reach: 0, over: null, holding: null, gripX: 0, gripY: 0, speed: 0, grabbed: false, seenX: 0, seenY: 0, still: Infinity, touch: false, scooped: 0 };

  // ------------------------------------------------------------- the ledge

  const inside = (x) => x > left && x < right;
  const column = (x) => clamp(Math.floor((x - left) / COLUMN), 0, heights.length - 1);
  const middle = (i) => left + (i + 0.5) * COLUMN;
  /** Where the ledge itself is at `x`, following its round corners. */
  const base = (x) => {
    const into = corner - Math.min(x - left, right - x);
    return into <= 0 ? top : top + corner - Math.sqrt(Math.max(0, corner * corner - into * into));
  };
  const surface = (x) => base(x) - shown[column(x)];
  /** The most snow that stays at a column: the ends round off. */
  const holds = (i) => {
    const into = Math.min(1, (Math.min(i, heights.length - 1 - i) + 0.5) * COLUMN / (deepest * 0.9));
    return deepest * Math.sqrt(1 - (1 - into) ** 2.4);
  };
  /** The dunes snow falls into and settles back to: a few long swells. */
  const swells = (i) => {
    const x = i * COLUMN;
    return holds(i) * (0.7 + 0.14 * Math.sin(x / 88 + 3.6) + 0.1 * Math.sin(x / 141 + 0.9) + 0.05 * Math.sin(x / 47));
  };
  let dunes = new Float32Array(0);
  let whole = 0; // px² of snow in them
  const dune = (i) => dunes[i];

  /** Spreads `amount` (px²) of snow in a soft mound around `x`, no higher than `most`. */
  function settle(x, amount, reach, most = holds) {
    const at = column(x);
    let weights = 0;
    for (let i = -reach; i <= reach; i++) weights += 1 + Math.cos((Math.PI * i) / (reach + 1));
    for (let i = -reach; i <= reach; i++) {
      const to = at + i;
      if (to < 0 || to >= heights.length) continue;
      heights[to] = Math.min(Math.max(heights[to], most(to)), heights[to] + ((1 + Math.cos((Math.PI * i) / (reach + 1))) / weights) * (amount / COLUMN));
    }
  }

  /** Lets snow slide where it stands too steep, and slowly go back to dunes elsewhere. */
  function slump(dt) {
    for (let i = 1; i < heights.length; i++) {
      const full = Math.min(1, (heights[i] + heights[i - 1]) / (dunes[i] + dunes[i - 1])); // thin snow lies flat
      const over = heights[i] - heights[i - 1] - full * (dunes[i] - dunes[i - 1]);
      const slide = over * 0.12 * dt + Math.max(0, Math.abs(over) - COLUMN * REPOSE) * 0.5 * ease(1, dt) * Math.sign(over);
      heights[i] -= slide;
      heights[i - 1] += slide;
    }
    // Drawn a little behind, and rounded off.
    const nearer = ease(6, dt);
    for (let i = 0; i < heights.length; i++) {
      heights[i] = Math.min(heights[i], holds(i));
      let sum = 0;
      for (let j = -SOFT; j <= SOFT; j++) sum += heights[clamp(i + j, 0, heights.length - 1)];
      const rounded = sum / (2 * SOFT + 1);
      const end = holds(i) / deepest; // left as they are at the round ends
      shown[i] += (heights[i] + (rounded - heights[i]) * end ** 6 - shown[i]) * nearer;
    }
  }

  /** Makes the canvas end at `bottom`. */
  function reach(bottom) {
    const scale = canvas.width / width;
    height = bottom;
    canvas.style.height = `${height}px`;
    canvas.height = height * scale;
    g.setTransform(scale, 0, 0, scale, 0, 0);
  }

  const stretched = (old, length) => Float32Array.from({ length }, (_, i) => old[Math.floor((i * old.length) / length)] ?? 0);

  function fit() {
    const scale = Math.min(devicePixelRatio, 2);
    const box = ledge.getBoundingClientRect();
    left = box.left + scrollX;
    right = box.right + scrollX;
    top = box.top + scrollY;
    corner = parseFloat(getComputedStyle(ledge).borderTopLeftRadius) || 0;
    width = document.documentElement.clientWidth;
    deepest = clamp(parseFloat(getComputedStyle(ledge.closest(".clip")).marginTop) - CLEAR, 24, DEEPEST);
    floor = Math.round(top + 220);
    below = Math.round(Math.min(top + Math.max(innerHeight, 220), document.body.offsetHeight));
    canvas.width = width * scale;
    reach(floor);

    const columns = Math.max(1, Math.round((right - left) / COLUMN));
    const first = !heights.length;
    heights = stretched(heights, columns);
    shown = stretched(shown, columns);
    dunes = heights.map((_, i) => swells(i));
    whole = dunes.reduce((sum, h) => sum + h * COLUMN, 0);
    if (first) heights = dunes.map((h) => h * 0.06);

    const count = clamp(Math.round(width / 15), 30, 100);
    flakes.length = Math.min(flakes.length, count);
    while (flakes.length < count) flakes.push(flake(Math.random() * floor));
  }

  // ------------------------------------------------------------- the flakes

  /** A flake's torn shape, about 1 px from its middle to its edge. */
  function scrap() {
    const path = new Path2D();
    const corners = 4 + Math.floor(Math.random() * 3);
    for (let i = 0; i < corners; i++) {
      const angle = ((i + Math.random() * 0.6) / corners) * 6.28, far = 0.6 + Math.random() * 0.7;
      path.lineTo(Math.cos(angle) * far, Math.sin(angle) * far);
    }
    path.closePath();
    return path;
  }

  function drawScrap({ scrap, x, y }, size, angle) {
    g.save();
    g.translate(x, y);
    g.rotate(angle);
    g.scale(size, size);
    g.fill(scrap);
    g.restore();
  }

  /** `near` runs from 0 far away, small, slow and faint, to 1 close by. */
  function flake(y) {
    return { x: Math.random() * width, y, near: Math.random(), sway: Math.random() * 6.28, scrap: scrap() };
  }

  function fall(f, dt, now) {
    f.y += (11 + 19 * f.near) * dt;
    f.x += Math.sin(now / 2600 + f.sway) * (5 + 10 * f.near) * dt;
    const landed = inside(f.x) && f.y > surface(f.x);
    // One that starts below the ledge's top, on a page just opened, is put back quietly.
    if (landed && f.y < top + 12) {
      settle(f.x, owed, 16, dune);
      owed = 0;
    }
    if (landed || f.y > floor) Object.assign(f, flake(-5));
  }

  /** A puff of loose snow, thrown up and drifting off. */
  function puff(x, y, vx, count) {
    for (let i = 0; i < count && spray.length < 160; i++) {
      spray.push({
        x, y, life: 1, r: 0.9 + Math.random() * 1.8, scrap: scrap(),
        vx: vx * (0.3 + Math.random() * 0.6) + (Math.random() - 0.5) * 110,
        vy: -Math.random() * 120,
      });
    }
  }

  function drift(s, dt) {
    s.vx *= Math.exp(-1.6 * dt);
    s.vy += (70 - s.vy) * ease(1.6, dt);
    s.x += s.vx * dt;
    s.y += s.vy * dt;
    s.life -= dt * 0.7;
  }

  // ------------------------------------------------------------- the stacks

  const above = (ball) => balls.find((b) => b.on === ball);
  /** Every ball of the stack `ball` is in, from the bottom up. */
  function stack(ball) {
    while (ball.on) ball = ball.on;
    const all = [];
    for (let b = ball; b; b = above(b)) all.push(b);
    return all;
  }
  const alone = (ball) => !ball.gone && !ball.on && !above(ball) && ball !== hand.holding;

  /** The whole stack `ball` is in sinks into a pile of snow. */
  function burst(ball) {
    const all = stack(ball);
    let amount = 0;
    for (const b of all) {
      puff(b.x, b.y, b.vx * 0.4, Math.round(6 + b.r * 0.6));
      amount += area(b.full);
      b.gone = true;
      melting.push(b);
    }
    if (inside(ball.x)) settle(ball.x, amount, Math.max(8, Math.ceil(amount / (COLUMN * 28))));
  }

  function melt(ball, dt) {
    ball.r *= Math.exp(-3.2 * dt);
    ball.vx *= Math.exp(-3 * dt);
    ball.vy += GRAVITY * dt;
    ball.x += ball.vx * dt;
    ball.y += ball.vy * dt;
    if (!inside(ball.x) || ball.y > base(ball.x) + 4) return;
    const ground = surface(ball.x) - ball.r * 0.6;
    if (ball.y > ground) {
      ball.y += (ground - ball.y) * ease(10, dt);
      ball.vy *= Math.exp(-30 * dt);
    }
  }

  /** A ball let go of meets the others: one it comes down on carries it. */
  function meet(ball) {
    const own = stack(ball);
    for (const other of balls) {
      const dx = ball.x - other.x, dy = ball.y - other.y, near = ball.r + other.r;
      if (own.includes(other) || other.gone || Math.hypot(dx, dy) > near) continue;
      const theirs = stack(other);
      if (theirs[0] === hand.holding) continue;
      const lands = !above(other) && Math.abs(dx) < near * 0.6 && dy < other.r * 0.5;
      const smashed = Math.hypot(ball.vx, ball.vy) > HARD;
      if (smashed || (lands && own.length + theirs.length > TALLEST)) {
        burst(other);
        return burst(ball);
      }
      if (!lands) continue;
      Object.assign(ball, { on: other, lean: dx, lift: dy + seat(other, ball), vx: 0, vy: 0, loose: false });
      if (own.length + theirs.length === TALLEST) {
        Object.assign(theirs[0], someone());
        puff(ball.x, ball.y, 0, 8);
      }
      return;
    }
  }

  /** How far over `under` a ball sits, a little sunk into it. */
  const seat = (under, ball) => (under.r + ball.r) * 0.84;

  /** Keeps the balls of a stack on the one at its foot, leaning as it is moved. */
  function carry([foot, ...rest], dt) {
    let under = foot;
    for (const ball of rest) {
      ball.lean = clamp((ball.lean - foot.vx * dt * 0.25) * Math.exp(-5 * dt), -under.r * 1.2, under.r * 1.2);
      ball.lift *= Math.exp(-7 * dt);
      ball.x = under.x + ball.lean;
      ball.y = under.y - seat(under, ball) + ball.lift;
      under = ball;
    }
  }

  /** A new snowman, with ways of his own so that no two move in step. */
  const someone = () => ({
    way: 1, pace: 0, rock: 0, step: 0, dressed: 0,
    strolls: false, mood: between(1.5, 4), brisk: between(0.75, 1.2), // his wanders
    breath: between(0, 6.28), breathes: between(1.2, 1.8), blink: between(1, 5),
    lookX: 0, lookY: 0, aimX: 0, aimY: 0, turns: between(5, 8), // where he looks, and how soon
    glanceX: 0, glanceY: 0, glance: 0, patience: between(3, 7),
  });

  /** A snowman's stroll: some steps, a rest, some more, often another way. */
  function walk(man, dt) {
    man.mood -= dt;
    if (man.mood < 0) {
      man.strolls = !man.strolls;
      man.mood = man.strolls ? between(3, 9) : between(2.5, 8);
      if (man.strolls) man.way = Math.random() < (man.x - left) / (right - left) ? -1 : 1;
    }
    const room = man.r + corner * 0.5;
    if (man.x < left + room) man.way = 1;
    if (man.x > right - room) man.way = -1;
    // He goes round the other way when the hand is close.
    if (Math.hypot(hand.x - man.x, hand.y - man.y) < man.r + HAND) man.way = Math.sign(man.x - hand.x) || 1;
    man.pace += ((man.strolls ? man.way : 0) - man.pace) * ease(1.8, dt);
    man.rock += ((man.strolls ? 1 : 0) - man.rock) * ease(1.8, dt);
    man.x += man.pace * man.brisk * (8 + man.r * 0.35) * dt;
    man.step += man.rock * man.brisk * 3.4 * dt;
  }

  /** What a snowman does wherever he is: breathe, blink, and look at the hand,
   *  or about him once it has been still for a while. */
  function live([man, , head], dt) {
    man.breath += man.breathes * dt;
    man.blink -= dt;
    if (man.blink < -BLINK) man.blink = Math.random() < 0.2 ? 0.15 : between(2, 6.5);

    let x, y;
    if (hand.still < (hand.touch ? TOUCHED : man.patience)) {
      const dx = hand.seenX + scrollX - head.x, dy = hand.seenY + scrollY - head.y;
      const far = Math.hypot(dx, dy) + head.r * 2;
      x = dx / far;
      y = dy / far;
      man.glance = 0;
    } else {
      man.glance -= dt;
      if (man.glance < 0) {
        man.glance = between(1.5, 5);
        man.glanceX = between(-0.8, 0.8);
        man.glanceY = between(-0.4, 0.3);
      }
      x = clamp(man.glanceX * (1 - Math.abs(man.pace) * 0.7) + man.pace * 0.7, -1, 1);
      y = man.glanceY;
    }
    // Eased twice over, so that a turn starts as softly as it ends.
    const nearer = ease(man.turns, dt);
    man.aimX += (x - man.aimX) * nearer;
    man.aimY += (y - man.aimY) * nearer;
    man.lookX += (man.aimX - man.lookX) * nearer;
    man.lookY += (man.aimY - man.lookY) * nearer;
  }

  // -------------------------------------------------------------- the balls

  /** Puts a ball that has moved from `x`, `y` back off the ledge: on its top,
   *  round its corner, or beside it. */
  function clear(ball, x, y) {
    const { r } = ball;
    if (ball.x <= left - r || ball.x >= right + r || ball.y <= top - r) return;
    const beside = y > top + corner;
    const side = (beside ? x : ball.x) < (left + right) / 2 ? -1 : 1;
    const turnsAt = side < 0 ? left + corner : right - corner;
    const out = (ball.x - turnsAt) * side, down = ball.y - top - corner;
    if (down > 0 && (beside || out > 0)) ball.x = turnsAt + side * (corner + r);
    else if (out <= 0) ball.y = top - r;
    else {
      const far = Math.max(1, (corner + r) / Math.hypot(out, down));
      ball.x = turnsAt + side * out * far;
      ball.y = top + corner + down * far;
    }
  }

  /** Whether `ball` is being set down on `other`, not pushed into its side. */
  const onto = (ball, other) =>
    !other.gone && !above(other) && Math.abs(ball.vx) < SKIMS &&
    Math.abs(ball.x - other.x) < (ball.r + other.r) * 0.6 && ball.y < other.y - (ball.r + other.r) * 0.45;

  /** How far up off the ledge the snow a held ball comes to bears it. */
  const ride = ({ x, r }) => Math.max(0, Math.max(shown[column(x - r - 36)], shown[column(x + r + 36)]) - r * 1.3);

  /** Where the hand would have the held ball: over the ledge, never lower than
   *  the snow bears it, nor than a ball it is being set down on. */
  function goal(ball, own) {
    let x = hand.x + hand.gripX, y = hand.y + hand.gripY;
    const under = balls.find((b) => !own.includes(b) && onto(ball, b));
    if (under) y = Math.min(y, under.y - seat(under, ball));
    const into = Math.min(x - left, right - x) + ball.r;
    const lowest = top - ball.r - ride(ball);
    if (into <= 0 || y <= lowest) return [x, y];
    const beside = ball.y > top + corner;
    if (beside && into < CLINGS) x = ball.x;
    else if (beside || into >= corner + ball.r) y = lowest;
    return [x, y];
  }

  /** The held ball trails the hand, and keeps its own speed when let go. */
  function follow(ball, dt) {
    const { x, y } = ball;
    const own = stack(ball);
    const [toX, toY] = goal(ball, own);
    const far = Math.hypot(toX - x, toY - y) || 1;
    const step = Math.min(far * ease(13, dt), Math.min(HASTE, hand.speed + GATHERS * dt) * dt);
    hand.speed = step / dt;
    ball.x += ((toX - x) * step) / far;
    ball.y += ((toY - y) * step) / far;
    clear(ball, x, y);
    const dx = ball.x - x, dy = ball.y - y;
    ball.vx += (clamp(dx / dt, -FASTEST, FASTEST) - ball.vx) * ease(16, dt);
    ball.vy += (clamp(dy / dt, -FASTEST, FASTEST) - ball.vy) * ease(16, dt);
    if (inside(ball.x) && ball.y + ball.r > surface(ball.x) - 2) {
      ball.turn += dx / ball.r;
      if (own.length === 1) gather(ball, Math.abs(dx));
    }
    wade(ball);
    knock(ball, own, dt);
    if (own.length < TALLEST) return;
    ball.pace -= ball.pace * ease(4, dt);
    ball.rock += (1 - ball.rock) * ease(4, dt);
    ball.step += dt * 6; // he kicks
  }

  /** A held ball shoves the snow ahead, and leaves its track open. */
  function wade(ball) {
    const taken = carve(ball.x, ball.y, ball.r) * 0.6;
    if (!taken) return;
    const ahead = 0.5 + clamp(ball.vx / 200, -0.5, 0.5);
    for (const [way, share] of [[1, ahead], [-1, 1 - ahead]]) {
      const x = ball.x + way * (ball.r + 8);
      if (inside(x)) settle(x, taken * share, 6);
    }
  }

  /** A held ball pushes aside those it meets, and nudges a stack along. */
  function knock(ball, own, dt) {
    for (const other of balls) {
      if (other.gone || own.includes(other) || onto(ball, other)) continue;
      const near = ball.r + other.r, dx = other.x - ball.x;
      // The snow between them pushes one that lies higher.
      const buried = ball.y <= top && other.y < ball.y && !other.on && !other.loose && inside(other.x);
      const dy = buried ? 0 : other.y - ball.y;
      if (Math.hypot(dx, dy) >= near) continue;
      const [foot, ...rest] = stack(other);
      const way = Math.sign(dx) || 1;
      const shift = way * (Math.sqrt(near * near - dy * dy) - Math.abs(dx)) * ease(rest.length ? 8 : 30, dt);
      foot.x += shift;
      foot.way = way;
      if (rest.length) foot.vx += (clamp(ball.vx, -90, 90) - foot.vx) * ease(8, dt);
      else {
        foot.turn += shift / foot.r;
        if (dx * ball.vx > 0) foot.push = clamp(ball.vx * 1.1, -450, 450);
      }
    }
  }

  function move(ball, dt) {
    if (ball.gone) return;
    ball.r += (ball.full - ball.r) * ease(4, dt);
    if (ball.on) return;
    if (ball === hand.holding) return follow(ball, dt);
    const { x: before, y: from } = ball;
    ball.vx += (ball.push - ball.vx) * ease(ball.push ? 5 : 0, dt);
    ball.push *= Math.exp(-6 * dt);
    if (Math.abs(ball.push) < 10) ball.push = 0;
    ball.vy += GRAVITY * dt;
    ball.x += ball.vx * dt;
    ball.y += ball.vy * dt;
    const all = stack(ball);
    const tall = 2 * BIGGEST * TALLEST;
    if (ball.y > below + tall || ball.x < -ball.r || ball.x > width + ball.r) return all.forEach((b) => (b.gone = true));
    if (ball.loose) meet(ball);
    if (ball.on || ball.gone) return;
    // Past an end, it falls beside the ledge.
    if (!inside(ball.x) || ball.y > base(ball.x) + 4) return clear(ball, before, from);

    const ground = surface(ball.x) - ball.r;
    if (ball.y < ground) return;
    if (ball.vy > HARD) return burst(ball);
    // The snow gives, and lifts it back.
    ball.vy *= Math.exp(-30 * dt);
    ball.y += (ground - ball.y) * ease(9, dt);
    ball.loose = false;
    if (all.length > 1) {
      ball.vx *= Math.exp(-6 * dt);
      if (all.length === TALLEST) walk(ball, dt);
      return;
    }
    roll(ball, dt);
    ball.turn += (ball.x - before) / ball.r;
    gather(ball, Math.abs(ball.x - before));
  }

  function roll(ball, dt) {
    const reach = Math.max(8, ball.r * 0.8);
    const slope = (surface(clamp(ball.x + reach, left + 1, right - 1)) - surface(clamp(ball.x - reach, left + 1, right - 1))) / (2 * reach);
    ball.vx += Math.sign(slope) * Math.max(0, Math.abs(slope) - 0.2) * GRAVITY * 0.5 * dt;
    // One the hand is reaching for waits for it.
    const awaited = ball === hand.over && Math.hypot(hand.vx, hand.vy) < PUSH;
    ball.vx *= Math.exp((awaited ? -8 : -1) * dt);
  }

  /** Rolling picks up the snow under the ball, less of it the bigger it is, and
   *  leaves a track. */
  function gather(ball, rolled) {
    if (ball.full >= BIGGEST) return;
    const depth = rolled * 0.12 * (1 - (0.95 * ball.full) / BIGGEST);
    let taken = 0;
    for (let i = column(ball.x - ball.r * 0.6); i <= column(ball.x + ball.r * 0.6); i++) {
      const take = Math.min(heights[i], depth);
      heights[i] -= take;
      taken += take * COLUMN;
    }
    ball.full = Math.min(BIGGEST, radius(area(ball.full) + taken));
  }

  /** Two balls that meet share their speed, and drift apart. A stack stands
   *  where it is, and a snowman turns back. */
  function part(a, b, dt) {
    if (a.on || b.on || a.gone || b.gone || a === hand.holding || b === hand.holding) return;
    const dx = b.x - a.x, dy = b.y - a.y;
    const apart = Math.hypot(dx, dy) || 1;
    if (apart >= a.r + b.r) return;
    const over = (dx / apart) * (a.r + b.r - apart) * ease(12, dt);
    const firmA = !!above(a), firmB = !!above(b);
    const share = firmA === firmB ? 0.5 : firmA ? 0 : 1;
    a.x -= over * share;
    b.x += over * (1 - share);
    b.way = Math.sign(dx) || 1;
    a.way = -b.way;
    if ((b.vx - a.vx) * dx >= 0) return;
    if (firmA || firmB) [a.vx, b.vx] = [firmA ? 0 : -a.vx * 0.4, firmB ? 0 : -b.vx * 0.4];
    else [a.vx, b.vx] = [b.vx * 0.8, a.vx * 0.8];
  }

  // -------------------------------------------------------------- the hand

  /** Takes the snow from around something round at `x`, `y`, and says how much. */
  function carve(x, y, r) {
    let taken = 0;
    if (y > top + r || y < top - deepest - r) return taken;
    for (let i = column(x - r); i <= column(x + r); i++) {
      const off = middle(i) - x;
      if (Math.abs(off) >= r) continue;
      const under = y + Math.sqrt(r * r - off * off);
      const stays = clamp(base(middle(i)) - under, 0, deepest);
      if (heights[i] <= stays) continue;
      taken += (heights[i] - stays) * COLUMN;
      heights[i] = stays;
    }
    return taken;
  }

  /** Ploughs the snow where the hand is, `way` the direction it goes. */
  function plough(x, y, way) {
    let taken = carve(x, y, HAND);
    if (!taken) return;
    if (Math.random() < 0.3) puff(x + way * HAND, y, hand.vx * 0.3, 1);

    // Most goes into the ball being pushed, the rest heaps up ahead.
    const ahead = x + way * (HAND + 6);
    const ball = balls.find((b) => alone(b) && (b.x - x) * way > 0 && Math.abs(b.x - x) < HAND + b.r + 10 && b.full < BIGGEST);
    if (ball) {
      ball.full = Math.min(BIGGEST, radius(area(ball.full) + taken * 0.12));
      taken *= 0.8;
    } else if (balls.filter(alone).length < BALLS) {
      hand.scooped += taken * 0.12;
      taken *= 0.8;
      if (hand.scooped > area(7) && inside(ahead)) {
        const full = radius(hand.scooped);
        balls.push({ x: x + way * (HAND + full), y: surface(ahead), vx: 0, vy: 0, push: hand.vx * 0.5, r: 1, full, turn: 0, on: null });
        hand.scooped = 0;
      }
    }
    if (inside(ahead)) settle(ahead, taken, 6);
  }

  /** The ball under the hand, the nearest if there are a few. */
  function touched() {
    const far = (b) => Math.hypot(b.x - hand.x, b.y - hand.y) - b.r;
    const [ball] = balls.filter((b) => !b.gone && far(b) < hand.reach).sort((a, b) => far(a) - far(b));
    return ball ?? null;
  }

  /** Sets a ball going that the hand has run into. */
  function shove(ball) {
    if (!alone(ball) || Math.abs(hand.vx) < PUSH) return;
    if (Math.hypot(ball.x - hand.x, ball.y - hand.y) < ball.r + HAND) ball.push = clamp(hand.vx, -450, 450);
  }

  /** Notes where on the screen the hand was last seen. */
  function seen(e) {
    Object.assign(hand, { seenX: e.clientX, seenY: e.clientY, still: 0, touch: e.pointerType === "touch" });
  }

  function moved(e) {
    seen(e);
    const seconds = Math.max(0.004, (e.timeStamp - hand.at) / 1000);
    const from = { x: hand.x, y: hand.y };
    hand.x = e.pageX;
    hand.y = e.pageY;
    const dx = hand.x - from.x, dy = hand.y - from.y;
    const fresh = seconds < 0.12; // else the mouse has just come back
    const nearer = ease(45, seconds);
    hand.vx = fresh ? hand.vx + (dx / seconds - hand.vx) * nearer : 0;
    hand.vy = fresh ? hand.vy + (dy / seconds - hand.vy) * nearer : 0;
    hand.at = e.timeStamp;
    hand.reach = e.pointerType === "touch" ? 20 : 10;
    // Going up or down it is on its way through, not sweeping the ledge.
    if (!fresh || hand.holding || Math.abs(hand.vy) > Math.abs(hand.vx) * 0.6) return;
    const steps = Math.min(60, Math.ceil(Math.hypot(dx, dy) / COLUMN));
    for (let i = 1; i <= steps; i++) {
      plough(from.x + (dx * i) / steps, from.y + (dy * i) / steps, Math.sign(dx) || 1);
    }
    balls.forEach(shove);
  }

  /** Takes hold of a ball, with those standing on it. */
  function pressed(e) {
    seen(e);
    Object.assign(hand, { x: e.pageX, y: e.pageY, vx: 0, vy: 0, at: e.timeStamp, reach: e.pointerType === "touch" ? 20 : 10 });
    const ball = touched();
    hand.holding = ball;
    hand.speed = 0;
    hand.grabbed = !!ball;
    if (!ball) return;
    Object.assign(ball, { on: null, vx: 0, vy: 0, push: 0 });
    hand.gripX = ball.x - hand.x;
    hand.gripY = ball.y - hand.y;
  }

  function released() {
    if (!hand.holding) return;
    hand.holding.loose = true;
    hand.holding = null;
    setTimeout(() => (hand.grabbed = false), 50); // after its click
  }

  /** Keeps the page from scrolling, picking text or following a link with a
   *  ball in the hand. */
  function ours(e) {
    if (!hand.grabbed) return;
    e.preventDefault();
    e.stopPropagation();
  }

  /** The hand between its moves: it slows, and balls come and go under it. */
  function rest(dt) {
    hand.still += dt;
    hand.vx *= Math.exp(-6 * dt);
    hand.vy *= Math.exp(-6 * dt);
    hand.over = hand.holding ?? touched();
    const cursor = hand.holding ? "grabbing" : hand.over ? "grab" : "";
    const { style } = document.documentElement;
    if (style.cursor !== cursor) style.cursor = cursor;
  }

  // --------------------------------------------------------------- drawing

  const paper = g.createPattern(blanket(), "repeat");
  const round = ballPaper(), shadow = underside();

  function drawBall(ball) {
    const size = (2 * ball.r) / BALL;
    g.save();
    g.translate(ball.x, ball.y);
    g.scale(size, size);
    g.drawImage(shadow, -BALL / 2, -BALL / 2);
    g.rotate(ball.turn);
    g.globalCompositeOperation = "destination-over";
    g.drawImage(round, -BALL / 2, -BALL / 2);
    g.restore();
  }

  const dusk = g.createRadialGradient(0, 0, 0.55, 0, 0, 1);
  dusk.addColorStop(0, "rgb(70 70 78 / 0.35)");
  dusk.addColorStop(1, "rgb(70 70 78 / 0)");

  /** The soft shadow on the snow around a ball that touches it. */
  function drawContact({ x, y, r }) {
    if (!inside(x)) return;
    g.save();
    g.globalCompositeOperation = "source-atop"; // on the snow alone
    g.globalAlpha = clamp(1 - (surface(x) - y - r) / r, 0, 1);
    g.translate(x, y + r * 0.25);
    g.scale(r * 1.6, r * 1.4);
    g.fillStyle = dusk;
    g.fillRect(-1, -1, 2, 2);
    g.restore();
  }

  /** A snowman rocks from side to side about his foot, lifting a little with
   *  each step, and swells and sways a little as he breathes. */
  function drawMan(all, dt) {
    const [foot, body, head] = all;
    const swing = Math.sin(foot.step) * foot.rock;
    const ground = foot.y + foot.r;
    foot.dressed += (1 - foot.dressed) * ease(3, dt);
    g.save();
    g.translate(foot.x, ground - swing * swing * foot.r * 0.1);
    const breath = Math.sin(foot.breath), { lookX, lookY } = foot;
    g.rotate(swing * 0.05 + Math.sin(foot.breath * 0.43) * 0.014);
    g.scale(1 - breath * 0.007, 1 + breath * 0.014);
    g.translate(-foot.x, -ground);
    drawBall(foot);
    drawBall(body);
    g.globalAlpha = foot.dressed;
    dressBody(g, body, foot.pace * 0.8 + lookX * 0.2, swing * 0.2 + breath * 0.04);
    g.globalAlpha = 1;
    g.translate(lookX * head.r * 0.08, lookY * head.r * 0.05);
    drawBall(head);
    g.globalAlpha = foot.dressed;
    dressHead(g, head, lookX, lookY, foot.blink > 0 ? 1 : Math.abs(1 + (2 * foot.blink) / BLINK), accent);
    g.restore();
  }

  /** Hangs over the ledge's top in an uneven wave, lower at its ends. */
  const hem = (x) => {
    const end = Math.max(0, 1 - Math.min(x - left, right - x) / (corner * 3 + 1));
    return top + 4 + 1.8 * Math.sin(x / 43) + 1.2 * Math.sin(x / 23 + 2) + corner * end * end;
  };

  function drawBlanket() {
    const last = shown.length - 1;
    // Where it has been cleared, the ledge's bare top shows.
    const lower = (i) => base(middle(i)) + (hem(middle(i)) - base(middle(i))) * Math.min(1, shown[i] / 8);
    const upper = (i) => base(middle(i)) - shown[i];
    const out = (i) => BULGE * Math.min(1, shown[i] / 12);
    g.fillStyle = paper;
    g.beginPath();
    g.moveTo(left, lower(0));
    g.bezierCurveTo(left - out(0) * 1.3, lower(0), left - out(0) * 1.3, upper(0), middle(1), upper(1));
    for (let i = 1; i < last; i++) g.quadraticCurveTo(middle(i), upper(i), (middle(i) + middle(i + 1)) / 2, (upper(i) + upper(i + 1)) / 2);
    g.bezierCurveTo(right + out(last) * 1.3, upper(last), right + out(last) * 1.3, lower(last), right, lower(last));
    for (let i = last; i >= 0; i--) g.lineTo(middle(i), lower(i));
    g.closePath();
    g.fill();
  }

  function draw(dt) {
    g.clearRect(0, 0, width, height);
    g.fillStyle = LIGHT;
    for (const f of flakes) {
      g.globalAlpha = clamp((floor - f.y) / 200, 0, 1) * (0.35 + 0.5 * f.near);
      drawScrap(f, 1 + 1.3 * f.near, f.sway + f.y / 90);
    }
    g.globalAlpha = 1;
    melting.forEach(drawBall);
    drawBlanket();

    // The one in the hand goes over the rest.
    const feet = balls.filter((b) => !b.on).sort((a, b) => (a === hand.holding) - (b === hand.holding));
    feet.forEach(drawContact);
    for (const foot of feet) {
      const all = stack(foot);
      if (all.length === TALLEST) drawMan(all, dt);
      else all.forEach(drawBall);
    }

    g.fillStyle = LIGHT;
    for (const s of spray) {
      g.globalAlpha = s.life * s.life * 0.9;
      drawScrap(s, s.r, s.life * 4);
    }
    g.globalAlpha = 1;
  }

  let frame = 0, last = 0;
  function step(now) {
    const dt = clamp((now - last) / 1000, 0.001, 0.04);
    last = now;
    owed += (whole / FILLS) * dt;
    rest(dt);
    for (const f of flakes) fall(f, dt, now);
    for (const ball of balls) move(ball, dt);
    for (let i = 0; i < balls.length; i++) for (let j = 0; j < i; j++) part(balls[j], balls[i], dt);
    balls = balls.filter((b) => !b.gone);
    for (const ball of balls) {
      if (ball.on) continue;
      const all = stack(ball);
      carry(all, dt);
      if (all.length === TALLEST) live(all, dt);
    }
    for (const ball of melting) melt(ball, dt);
    melting = melting.filter((b) => b.r > 0.5);
    for (const s of spray) drift(s, dt);
    spray = spray.filter((s) => s.life > 0);
    slump(dt);
    // Only as tall as it needs to be: a big canvas is slow to draw.
    const bottom = [...balls, ...melting].some((b) => b.y > top + BIGGEST) ? below : floor;
    if (height !== bottom) reach(bottom);
    draw(dt);
    frame = requestAnimationFrame(step);
  }

  // A finger going sideways sweeps the snow; up and down it scrolls as ever.
  ledge.closest(".hero").style.touchAction = "pan-y pinch-zoom";
  fit();
  new ResizeObserver(fit).observe(document.body);
  addEventListener("pointermove", moved, { passive: true });
  addEventListener("pointerdown", pressed);
  addEventListener("pointerup", released);
  addEventListener("pointercancel", released);
  document.documentElement.addEventListener("pointerleave", (e) => {
    if (e.pointerType === "mouse") hand.still = Infinity;
  });
  for (const type of ["mousedown", "touchstart", "click"]) addEventListener(type, ours, { capture: true, passive: false });
  // Falls only while the start of the page is on screen.
  new IntersectionObserver(([entry]) => {
    cancelAnimationFrame(frame);
    last = performance.now();
    if (entry.isIntersecting) frame = requestAnimationFrame(step);
  }).observe(canvas);
}
