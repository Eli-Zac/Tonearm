// The snow's look: matt, like cut paper, in a warm off-white with patches of
// a greyer shade whose edges break up into grain. Drawn once, then reused.

export const LIGHT = "#e9e9e7";
const light = [233, 233, 231];

const smooth = (from, to, v) => {
  const t = Math.min(1, Math.max(0, (v - from) / (to - from)));
  return t * t * (3 - 2 * t);
};

/** A sheet of it. `shade` and `cover` give how shaded and how solid each
 *  point is, 0 to 1; the grain is thickest where the shade is halfway. */
function sheet(width, height, shade, cover, dark) {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const g = canvas.getContext("2d");
  const image = g.createImageData(width, height);
  for (let i = 0; i < width * height; i++) {
    const x = i % width, y = Math.floor(i / width);
    const s = shade(x, y);
    const amount = 0.4 * s + (Math.random() < s ? 0.6 : 0) - Math.random() * 0.12;
    for (let c = 0; c < 3; c++) image.data[i * 4 + c] = light[c] - dark * amount;
    image.data[i * 4 + 3] = 255 * cover(x, y);
  }
  g.putImageData(image, 0, 0);
  return canvas;
}

const TILE = [840, 280];
const turn = 2 * Math.PI;

/** The blanket's: broad bands leaning across it, from edge to edge of the tile. */
export const blanket = () =>
  sheet(...TILE, (x, y) => {
    const across = x / TILE[0], down = y / TILE[1];
    const lean = 3 * across + down + 0.16 * Math.sin(turn * across) + 0.05 * Math.sin(turn * (2 * across + down));
    return 0.1 + 0.85 * smooth(-0.6, 0.7, Math.sin(turn * lean));
  }, () => 1, 18);

export const BALL = 128; // px across, drawn smaller

/** A snowball's: one patch of shade on it, and a rim not quite round. */
export const ball = () =>
  sheet(BALL, BALL, (x, y) => smooth(-0.25, 0.45, (x + y - BALL) / BALL + 0.12 * Math.sin(x / 13)), (x, y) => {
    const dx = x + 0.5 - BALL / 2, dy = y + 0.5 - BALL / 2;
    const angle = Math.atan2(dy, dx);
    const rim = (BALL / 2 - 1) * (0.97 + 0.018 * Math.sin(3 * angle + 1) + 0.012 * Math.sin(5 * angle));
    return smooth(-1.5, 1.5, rim - Math.hypot(dx, dy));
  }, 26);

/** The shadow a ball keeps on its underside as it turns, over the ball's own. */
export function underside() {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = BALL;
  const g = canvas.getContext("2d");
  const image = g.createImageData(BALL, BALL);
  for (let i = 0; i < BALL * BALL; i++) {
    const x = (i % BALL) + 0.5 - BALL / 2, y = Math.floor(i / BALL) + 0.5 - BALL / 2;
    if (Math.hypot(x, y) > BALL * 0.475) continue;
    const s = smooth(0.4, 0.62, Math.hypot(x + BALL * 0.1, y + BALL * 0.14) / BALL);
    image.data.set([120, 120, 124, 255 * (0.16 * s + (Math.random() < s ? 0.16 : 0))], i * 4);
  }
  g.putImageData(image, 0, 0);
  return canvas;
}
