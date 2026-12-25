// The site dressed for Christmas. Everything for it is in this folder, and
// season.js loads it in December alone.

document.querySelectorAll('img[src="/logo.svg"]').forEach((img) => (img.src = "/christmas/logo.svg"));
document.querySelector('link[rel="icon"]').href = "/christmas/logo.svg";

const style = document.createElement("style");
style.textContent = `
  .fairy-lights { position: absolute; left: 0; right: 0; top: 0; height: 40px; background: url(/christmas/fairy-lights.svg) repeat-x center top; pointer-events: none; }
  .top > .fairy-lights { top: 100%; }
  #guest { padding-top: 26px; }
  .snow { position: absolute; left: 0; top: 0; width: 100%; z-index: 5; pointer-events: none; }
`;
document.head.append(style);

const lights = document.createElement("div");
lights.className = "fairy-lights";
(document.querySelector("header.top") || document.body).append(lights);

// Snow on the landing page, settling on the video at its top.
const ledge = document.querySelector(".hero .screen");
const still = matchMedia("(prefers-reduced-motion: reduce)").matches || navigator.connection?.saveData;
if (ledge && !still) import("/christmas/snow.js").then(({ snow }) => snow(ledge));
