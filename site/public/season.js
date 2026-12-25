// Dresses the site for Christmas through December, by the visitor's own
// clock: the logo in its hat, fairy lights along the top, and snow over the
// start of the landing page. `?christmas=1` or `?christmas=0` shows it on or
// off on any date.
(() => {
  const asked = new URLSearchParams(location.search).get("christmas");
  const on = asked ? asked === "1" : new Date().getMonth() === 11;
  if (!on) return;

  document.querySelectorAll('img[src="/logo.svg"]').forEach((img) => (img.src = "/logo-christmas.svg"));
  document.querySelector('link[rel="icon"]').href = "/logo-christmas.svg";

  const style = document.createElement("style");
  style.textContent = `
    .fairy-lights { position: absolute; left: 0; right: 0; top: 0; height: 40px; background: url(/fairy-lights.svg) repeat-x center top; pointer-events: none; }
    .top > .fairy-lights { top: 100%; }
    .snow { position: absolute; left: 0; top: 0; width: 100%; height: 100vh; pointer-events: none; }
  `;
  document.head.append(style);

  const lights = document.createElement("div");
  lights.className = "fairy-lights";
  const header = document.querySelector("header.top");
  (header || document.body).append(lights);

  const still = matchMedia("(prefers-reduced-motion: reduce)").matches || navigator.connection?.saveData;
  if (header && !still) snow();

  function snow() {
    const canvas = document.createElement("canvas");
    canvas.className = "snow";
    canvas.setAttribute("aria-hidden", "true");
    document.body.append(canvas);
    const g = canvas.getContext("2d");
    let width, height;
    const fit = () => {
      const scale = Math.min(devicePixelRatio, 2);
      width = canvas.clientWidth;
      height = canvas.clientHeight;
      canvas.width = width * scale;
      canvas.height = height * scale;
      g.setTransform(scale, 0, 0, scale, 0, 0);
    };
    fit();
    addEventListener("resize", fit);

    // `near` runs from 0 far away, small, slow and faint, to 1 close by.
    const flakes = Array.from({ length: Math.min(70, Math.round(width / 16)) }, () => ({
      x: Math.random(), y: Math.random(), near: Math.random(), sway: Math.random() * 6.28,
    }));
    let frame = 0;
    const draw = (now) => {
      g.clearRect(0, 0, width, height);
      for (const { x, y, near, sway } of flakes) {
        const fall = ((now / 1000) * (18 + 30 * near) + y * height) % (height + 10) - 5;
        const drift = x * width + Math.sin(now / 1700 + sway) * (6 + 10 * near);
        // Gone before the bottom, so the snow has no edge there.
        const fade = Math.min(1, 2 * (1 - fall / height));
        g.fillStyle = `rgba(255, 255, 255, ${Math.max(0, fade) * (0.2 + 0.45 * near)})`;
        g.beginPath();
        g.arc(drift, fall, 1.2 + 2.2 * near, 0, 6.29);
        g.fill();
      }
      frame = requestAnimationFrame(draw);
    };
    // Falls only while the start of the page is on screen.
    new IntersectionObserver(([entry]) => {
      cancelAnimationFrame(frame);
      if (entry.isIntersecting) frame = requestAnimationFrame(draw);
    }).observe(canvas);
  }
})();
