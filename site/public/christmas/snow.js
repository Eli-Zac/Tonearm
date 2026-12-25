// Snow that falls over the start of the landing page and settles along the
// top of `ledge`. The mouse ploughs it: pushed snow gathers into snowballs,
// which grow as they roll, tip off the ends, and can be picked up and thrown.

const COLUMN = 4; // px across, for each height kept of the settled snow
const DEEPEST = 34;
const REPOSE = 0.6; // the steepest slope the snow holds
const HAND = 15; // the mouse's radius against the snow
const BIGGEST = 34; // a snowball's radius
const BALLS = 8;
const GRAVITY = 1500;

const clamp = (v, low, high) => Math.max(low, Math.min(high, v));
const area = (r) => Math.PI * r * r;
const radius = (a) => Math.sqrt(a / Math.PI);

export function snow(ledge) {
  const canvas = document.createElement("canvas");
  canvas.className = "snow";
  canvas.setAttribute("aria-hidden", "true");
  document.body.append(canvas);
  const g = canvas.getContext("2d");

  let width = 0, height = 0;
  let left = 0, right = 0, top = 0, corner = 0; // the ledge, on the page
  let heights = new Float32Array(0);
  let flakes = [];
  let balls = [];
  const hand = { x: 0, y: 0, vx: 0, vy: 0, at: 0, holding: null, scooped: 0 };

  // ------------------------------------------------------------- the ledge

  const inside = (x) => x > left && x < right;
  const column = (x) => clamp(Math.floor((x - left) / COLUMN), 0, heights.length - 1);
  const middle = (i) => left + (i + 0.5) * COLUMN;
  /** Where the ledge itself is at `x`, following its round corners. */
  const base = (x) => {
    const into = corner - Math.min(x - left, right - x);
    return into <= 0 ? top : top + corner - Math.sqrt(Math.max(0, corner * corner - into * into));
  };
  const surface = (x) => base(x) - heights[column(x)];
  /** The most snow that stays at a column: it thins out towards the ends. */
  const holds = (i) => Math.min(DEEPEST, 2 + Math.min(i, heights.length - 1 - i) * COLUMN * REPOSE);

  /** Spreads `amount` (px²) of snow in a soft mound around `x`. */
  function settle(x, amount, reach = 8) {
    const at = column(x);
    let weights = 0;
    for (let i = -reach; i <= reach; i++) weights += 1 + Math.cos((Math.PI * i) / (reach + 1));
    for (let i = -reach; i <= reach; i++) {
      const to = at + i;
      if (to < 0 || to >= heights.length) continue;
      heights[to] = Math.min(holds(to), heights[to] + ((1 + Math.cos((Math.PI * i) / (reach + 1))) / weights) * (amount / COLUMN));
    }
  }

  /** Lets snow slide where it stands too steep, and slowly soften elsewhere. */
  function slump(dt) {
    const step = COLUMN * REPOSE;
    for (let i = 1; i < heights.length; i++) {
      const over = heights[i] - heights[i - 1];
      const slide = over * dt * 1.2 + Math.max(0, Math.abs(over) - step) * 0.25 * Math.sign(over);
      heights[i] -= slide;
      heights[i - 1] += slide;
    }
  }

  function fit() {
    const scale = Math.min(devicePixelRatio, 2);
    const box = ledge.getBoundingClientRect();
    left = box.left + scrollX;
    right = box.right + scrollX;
    top = box.top + scrollY;
    corner = parseFloat(getComputedStyle(ledge).borderTopLeftRadius) || 0;
    width = document.documentElement.clientWidth;
    height = Math.round(top + 220);
    canvas.style.height = `${height}px`;
    canvas.width = width * scale;
    canvas.height = height * scale;
    g.setTransform(scale, 0, 0, scale, 0, 0);

    const old = heights;
    heights = new Float32Array(Math.max(1, Math.round((right - left) / COLUMN)));
    if (old.length) heights.forEach((_, i) => (heights[i] = old[Math.floor((i * old.length) / heights.length)]));

    const count = clamp(Math.round(width / 11), 34, 120);
    flakes.length = Math.min(flakes.length, count);
    while (flakes.length < count) flakes.push(flake(Math.random() * height));
  }

  // ------------------------------------------------------------ what moves

  /** `near` runs from 0 far away, small, slow and faint, to 1 close by. */
  function flake(y) {
    return { x: Math.random() * width, y, near: Math.random(), sway: Math.random() * 6.28 };
  }

  function fall(f, dt, now) {
    f.y += (20 + 34 * f.near) * dt;
    f.x += Math.sin(now / 1700 + f.sway) * (4 + 8 * f.near) * dt;
    const landed = inside(f.x) && f.y > surface(f.x);
    // One that starts below the ledge's top, on a page just opened, is put back quietly.
    if (landed && f.y < top + 12) settle(f.x, 60 + 90 * f.near);
    if (landed || f.y > height) Object.assign(f, flake(-5));
  }

  /** A puff of loose snow, thrown up and gone in a moment. */
  let spray = [];
  function puff(x, y, vx, vy, count) {
    for (let i = 0; i < count && spray.length < 160; i++) {
      spray.push({
        x, y, life: 1, r: 0.8 + Math.random() * 1.8,
        vx: vx * (0.3 + Math.random() * 0.6) + (Math.random() - 0.5) * 130,
        vy: vy * 0.4 - Math.random() * 170,
      });
    }
  }

  function burst(ball) {
    puff(ball.x, ball.y, ball.vx * 0.4, 0, Math.round(10 + ball.r));
    if (inside(ball.x)) settle(ball.x, area(ball.r), Math.round((ball.r * 2) / COLUMN));
    ball.gone = true;
  }

  function move(ball, dt) {
    if (ball === hand.holding) {
      ball.x = hand.x;
      ball.y = hand.y;
      return;
    }
    const before = ball.x;
    ball.vy += GRAVITY * dt;
    ball.x += ball.vx * dt;
    ball.y += ball.vy * dt;
    if (ball.y > height + ball.r || ball.x < -ball.r || ball.x > width + ball.r) ball.gone = true;
    // Below the ledge's top it has gone past an end, and keeps falling.
    if (!inside(ball.x) || ball.y > base(ball.x) + 4) return;

    const ground = surface(ball.x);
    if (ball.y + ball.r < ground) return;
    if (ball.vy > 620) return burst(ball);
    ball.y = ground - ball.r;
    ball.vy = 0;

    const reach = Math.max(8, ball.r * 0.8);
    const slope = (surface(clamp(ball.x + reach, left + 1, right - 1)) - surface(clamp(ball.x - reach, left + 1, right - 1))) / (2 * reach);
    ball.vx += slope * GRAVITY * 0.35 * dt;
    ball.vx *= Math.exp(-1.5 * dt);
    if (Math.abs(ball.vx) < 5 && Math.abs(slope) < 0.25) ball.vx = 0;
    const rolled = ball.x - before;
    ball.turn += rolled / ball.r;

    // Rolling picks up the snow under it and leaves a track.
    if (Math.abs(rolled) > 0.05 && ball.r < BIGGEST) {
      let taken = 0;
      for (let i = column(ball.x - ball.r * 0.6); i <= column(ball.x + ball.r * 0.6); i++) {
        const take = Math.min(heights[i], Math.abs(rolled) * 0.07);
        heights[i] -= take;
        taken += take * COLUMN;
      }
      ball.r = Math.min(BIGGEST, radius(area(ball.r) + taken));
    }
  }

  /** Two balls that meet share their speed, and stand apart. */
  function part(a, b) {
    const dx = b.x - a.x, dy = b.y - a.y;
    const apart = Math.hypot(dx, dy) || 1;
    const over = a.r + b.r - apart;
    if (over <= 0 || a === hand.holding || b === hand.holding) return;
    a.x -= ((dx / apart) * over) / 2;
    b.x += ((dx / apart) * over) / 2;
    if ((b.vx - a.vx) * dx < 0) [a.vx, b.vx] = [b.vx * 0.8, a.vx * 0.8];
  }

  // -------------------------------------------------------------- the hand

  /** Ploughs the snow where the hand is, `way` the direction it goes. */
  function plough(x, y, way) {
    if (y > top + HAND || y < top - DEEPEST - HAND) return;
    let taken = 0;
    for (let i = column(x - HAND); i <= column(x + HAND); i++) {
      const off = middle(i) - x;
      if (Math.abs(off) >= HAND) continue;
      const under = y + Math.sqrt(HAND * HAND - off * off);
      const left_ = clamp(base(middle(i)) - under, 0, DEEPEST);
      if (heights[i] <= left_) continue;
      taken += (heights[i] - left_) * COLUMN;
      heights[i] = left_;
    }
    if (!taken) return;
    if (Math.random() < 0.3) puff(x + way * HAND, y, hand.vx * 0.3, 0, 1);

    // Most goes into the ball being pushed, the rest heaps up ahead.
    const ahead = x + way * (HAND + 6);
    const ball = balls.find((b) => (b.x - x) * way > 0 && Math.abs(b.x - x) < HAND + b.r + 10 && b.r < BIGGEST);
    if (ball) {
      ball.r = Math.min(BIGGEST, radius(area(ball.r) + taken * 0.5));
      taken *= 0.4;
    } else {
      hand.scooped += taken * 0.5;
      taken *= 0.5;
      if (hand.scooped > area(7) && inside(ahead)) {
        const r = radius(hand.scooped);
        balls.push({ x: x + way * (HAND + r), y: surface(ahead) - r, vx: hand.vx * 0.5, vy: 0, r, turn: 0 });
        hand.scooped = 0;
        if (balls.length > BALLS) burst(balls[0]);
      }
    }
    if (inside(ahead)) settle(ahead, taken, 4);
  }

  /** Pushes a ball the hand has run into. */
  function shove(ball) {
    const dx = ball.x - hand.x, dy = ball.y - hand.y;
    const apart = Math.hypot(dx, dy) || 1;
    const over = ball.r + HAND * 0.5 - apart;
    if (over <= 0) return;
    ball.x += (dx / apart) * over;
    ball.vx = clamp(hand.vx, -900, 900) * 0.9;
    if (hand.vy < -250) ball.vy = clamp(hand.vy, -800, 0) * 0.7;
  }

  function moved(e) {
    const seconds = Math.max(0.004, (e.timeStamp - hand.at) / 1000);
    const from = { x: hand.x, y: hand.y };
    hand.x = e.pageX;
    hand.y = e.pageY;
    const dx = hand.x - from.x, dy = hand.y - from.y;
    const fresh = seconds < 0.12; // else the mouse has just come back
    hand.vx = fresh ? hand.vx * 0.5 + (dx / seconds) * 0.5 : 0;
    hand.vy = fresh ? hand.vy * 0.5 + (dy / seconds) * 0.5 : 0;
    hand.at = e.timeStamp;
    const over = balls.some((b) => Math.hypot(b.x - hand.x, b.y - hand.y) < b.r);
    document.documentElement.style.cursor = hand.holding ? "grabbing" : over ? "grab" : "";
    if (!fresh || hand.holding) return;
    const steps = Math.min(60, Math.ceil(Math.hypot(dx, dy) / COLUMN));
    for (let i = 1; i <= steps; i++) {
      plough(from.x + (dx * i) / steps, from.y + (dy * i) / steps, Math.sign(dx) || 1);
    }
    balls.forEach(shove);
  }

  function pressed(e) {
    hand.holding = balls.find((b) => Math.hypot(b.x - e.pageX, b.y - e.pageY) < b.r + 4) ?? null;
    if (hand.holding) e.preventDefault(); // no text picked while throwing
  }

  function released(e) {
    const ball = hand.holding;
    if (!ball) return;
    hand.holding = null;
    document.documentElement.style.cursor = "";
    const still = e.timeStamp - hand.at > 90;
    ball.vx = still ? 0 : clamp(hand.vx, -1400, 1400);
    ball.vy = still ? 0 : clamp(hand.vy, -1100, 1100);
  }

  // --------------------------------------------------------------- drawing

  function draw(now) {
    g.clearRect(0, 0, width, height);
    for (const f of flakes) {
      const fade = clamp((height - f.y) / 200, 0, 1);
      const x = f.x, r = 1.2 + 2 * f.near;
      g.globalAlpha = fade * (0.25 + 0.5 * f.near);
      g.fillStyle = "#fff";
      g.beginPath();
      g.arc(x, f.y, r, 0, 6.29);
      g.fill();
    }
    g.globalAlpha = 1;

    const white = g.createLinearGradient(0, top - DEEPEST, 0, top + corner);
    white.addColorStop(0, "#ffffff");
    white.addColorStop(1, "#cfdcee");
    g.fillStyle = white;
    g.beginPath();
    g.moveTo(left, base(left));
    for (let i = 0; i < heights.length; i++) {
      const x = middle(i), y = base(x) - heights[i];
      const nextX = i + 1 < heights.length ? middle(i + 1) : right;
      const nextY = i + 1 < heights.length ? base(nextX) - heights[i + 1] : base(right);
      g.quadraticCurveTo(x, y, (x + nextX) / 2, (y + nextY) / 2);
    }
    g.lineTo(right, base(right));
    for (let i = heights.length - 1; i >= 0; i--) g.lineTo(middle(i), base(middle(i)) + Math.min(1, heights[i]));
    g.closePath();
    g.fill();

    for (const ball of balls) {
      g.save();
      g.translate(ball.x, ball.y);
      const shade = g.createRadialGradient(-ball.r * 0.35, -ball.r * 0.4, ball.r * 0.1, 0, 0, ball.r);
      shade.addColorStop(0, "#ffffff");
      shade.addColorStop(0.65, "#eaf1fa");
      shade.addColorStop(1, "#b9cae0");
      g.fillStyle = shade;
      g.beginPath();
      g.arc(0, 0, ball.r, 0, 6.29);
      g.fill();
      // Faint creases, going round with it.
      g.rotate(ball.turn);
      g.strokeStyle = "#8fa8c84d";
      g.lineWidth = Math.max(1, ball.r * 0.06);
      g.lineCap = "round";
      for (const [far, from, long] of [[0.72, 0.3, 0.7], [0.5, 2.2, 0.9], [0.78, 3.9, 0.5], [0.3, 5, 1.1]]) {
        g.beginPath();
        g.arc(0, 0, far * ball.r, from, from + long);
        g.stroke();
      }
      g.restore();
    }

    g.fillStyle = "#fff";
    for (const s of spray) {
      g.globalAlpha = s.life * 0.9;
      g.beginPath();
      g.arc(s.x, s.y, s.r, 0, 6.29);
      g.fill();
    }
    g.globalAlpha = 1;
  }

  let frame = 0, last = 0;
  function step(now) {
    const dt = Math.min(0.04, (now - last) / 1000);
    last = now;
    for (const f of flakes) fall(f, dt, now);
    for (const ball of balls) move(ball, dt);
    for (let i = 0; i < balls.length; i++) for (let j = 0; j < i; j++) part(balls[j], balls[i]);
    balls = balls.filter((b) => !b.gone);
    for (const s of spray) {
      s.vy += GRAVITY * 0.5 * dt;
      s.x += s.vx * dt;
      s.y += s.vy * dt;
      s.life -= dt * 1.6;
    }
    spray = spray.filter((s) => s.life > 0);
    slump(dt);
    draw(now);
    frame = requestAnimationFrame(step);
  }

  fit();
  new ResizeObserver(fit).observe(document.body);
  addEventListener("pointermove", moved, { passive: true });
  addEventListener("pointerdown", pressed);
  addEventListener("pointerup", released);
  addEventListener("pointercancel", released);
  // Falls only while the start of the page is on screen.
  new IntersectionObserver(([entry]) => {
    cancelAnimationFrame(frame);
    last = performance.now();
    if (entry.isIntersecting) frame = requestAnimationFrame(step);
  }).observe(canvas);
}
