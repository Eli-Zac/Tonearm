// What turns three stacked snowballs into someone: a face, buttons, arms and
// a pair of headphones.

const COAL = "#20242c";
const CARROT = "#ff8a3d";
const WOOD = "#7a5236";

function dot(g, x, y, r) {
  g.beginPath();
  g.arc(x, y, r, 0, 6.29);
  g.fill();
}

/**
 * Dresses the snowman of `body` and `head`. `facing` runs from -1, looking
 * left, through 0, looking out of the page, to 1; `swing` moves the arms.
 */
export function dress(g, body, head, facing, swing, accent) {
  g.lineCap = "round";
  g.lineJoin = "round";

  g.strokeStyle = WOOD;
  g.lineWidth = Math.max(1.5, body.r * 0.11);
  for (const side of [-1, 1]) {
    const x = body.x + side * body.r * 0.85, y = body.y - body.r * 0.15;
    const handX = x + side * body.r * 0.85, handY = y - body.r * (0.45 + side * swing);
    g.beginPath();
    g.moveTo(x, y);
    g.lineTo(handX, handY);
    g.moveTo(x + (handX - x) * 0.65, y + (handY - y) * 0.65);
    g.lineTo(handX - side * body.r * 0.1, handY - body.r * 0.35);
    g.stroke();
  }

  const look = facing * 0.36;
  g.fillStyle = COAL;
  for (const down of [-0.35, 0.05, 0.45]) dot(g, body.x + look * body.r, body.y + down * body.r, Math.max(1, body.r * 0.09));

  const { x, y, r } = head;
  for (const side of [-1, 1]) dot(g, x + (look + side * 0.3) * r, y - r * 0.18, Math.max(1, r * 0.11));
  for (const at of [-0.36, -0.13, 0.13, 0.36]) dot(g, x + (look + at) * r, y + r * (0.56 - at * at * 1.2), Math.max(0.6, r * 0.055));

  g.fillStyle = CARROT;
  g.beginPath();
  g.moveTo(x + look * r, y - r * 0.02);
  g.lineTo(x + (look + facing * 0.85) * r, y + r * 0.14);
  g.lineTo(x + look * r, y + r * 0.24);
  g.arc(x + look * r, y + r * 0.11, r * 0.13, 0, 6.29);
  g.fill();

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
