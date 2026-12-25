// What turns three stacked snowballs into someone: a face, buttons, arms and
// a pair of headphones.

const COAL = "#20242c";
const CARROT = "#ff8a3d";
const WOOD = "#7a5236";

function dot(g, x, y, r, open = 1) {
  g.beginPath();
  g.ellipse(x, y, r, r * open, 0, 0, 6.29);
  g.fill();
}

/** His arms and buttons. `facing` runs from -1, turned left, through 0, out of
 *  the page, to 1; `swing` moves the arms. */
export function dressBody(g, { x, y, r }, facing, swing) {
  g.lineCap = "round";
  g.lineJoin = "round";
  g.strokeStyle = WOOD;
  g.lineWidth = Math.max(1.5, r * 0.11);
  for (const side of [-1, 1]) {
    const fromX = x + side * r * 0.85, fromY = y - r * 0.15;
    const handX = fromX + side * r * 0.85, handY = fromY - r * (0.45 + side * swing);
    g.beginPath();
    g.moveTo(fromX, fromY);
    g.lineTo(handX, handY);
    g.moveTo(fromX + (handX - fromX) * 0.65, fromY + (handY - fromY) * 0.65);
    g.lineTo(handX - side * r * 0.1, handY - r * 0.35);
    g.stroke();
  }
  g.fillStyle = COAL;
  for (const down of [-0.35, 0.05, 0.45]) dot(g, x + facing * 0.36 * r, y + down * r, Math.max(1, r * 0.09));
}

/** His face and headphones. He looks towards `lookX`, `lookY`, each from -1 to
 *  1 and 0 straight out of the page; `open` is how far his eyes are. */
export function dressHead(g, { x, y, r }, lookX, lookY, open, accent) {
  // What is on the head goes round it as it turns.
  const across = (at) => x + Math.sin(lookX * 0.55 + at) * r;
  const level = y + lookY * r * 0.2;

  g.fillStyle = COAL;
  for (const at of [-0.3, 0.3]) dot(g, across(at), level - r * 0.18, Math.max(1, r * 0.11), Math.max(0.12, open));
  for (const at of [-0.38, -0.13, 0.13, 0.38]) dot(g, across(at), level + r * (0.56 - at * at * 1.2), Math.max(0.6, r * 0.055));

  const noseX = across(0), noseY = level + r * 0.11, wide = r * 0.13;
  g.save();
  g.translate(noseX, noseY);
  g.rotate(Math.atan2(lookY, lookX));
  g.fillStyle = CARROT;
  g.beginPath();
  g.arc(0, 0, wide, Math.PI / 2, Math.PI * 1.5);
  g.lineTo(Math.max(wide, Math.hypot(lookX, lookY * 0.55) * r * 0.8), 0);
  g.closePath();
  g.fill();
  g.restore();

  g.strokeStyle = accent;
  g.lineWidth = Math.max(1.5, r * 0.16);
  g.beginPath();
  g.arc(x, y, r * 1.06, Math.PI * 1.02, Math.PI * 1.98);
  g.stroke();
  g.fillStyle = accent;
  for (const side of [-1, 1]) {
    g.beginPath();
    g.roundRect(x + side * r * 1.04 - r * 0.19, y - r * 0.3, r * 0.38, r * 0.66, r * 0.17);
    g.fill();
  }
}
