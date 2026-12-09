// The landing page is static files (public/). This only runs for Party links,
// /party/<code>, which all show public/party.html, friend links,
// /u/<username>, which show public/user.html, and shared transitions,
// /t/<id>, which show public/transition.html; each page reads the code or
// name from the address. Phones with Tonearm open these links in the app
// instead (public/.well-known/assetlinks.json).
//
// A shared transition's page is filled in here, before it is sent: a link
// preview (Discord, a chat app) reads only the HTML, so the titles, the
// cover and the clip go in its meta tags.

interface Env {
  ASSETS: { fetch(req: Request): Promise<Response> };
}

const API = "https://api.tonearm.eli-zac.dev";

/** /t/<id>.mp3: the clip as a file to keep, named after its two songs. */
async function download(id: string): Promise<Response> {
  const [answer, clip] = await Promise.all([
    fetch(`${API}/v1/transitions/${id}`).catch(() => null),
    fetch(`${API}/v1/transitions/${id}/clip`).catch(() => null),
  ]);
  if (!answer?.ok || !clip?.ok) return new Response("This link has expired", { status: 404 });
  const t: any = await answer.json();
  // No characters Windows or a header refuses.
  const name = `${t.out.title} into ${t.in.title}`.replace(/[\\/:*?"<>|\u0000-\u001f]/g, "").replace(/\s+/g, " ").trim().slice(0, 120).toWellFormed();
  const plain = name.replace(/[^\x20-\x7e]/g, "_");
  const exact = encodeURIComponent(name).replace(/['()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
  const headers = new Headers({
    "content-type": "audio/mpeg",
    "content-disposition": `attachment; filename="${plain}.mp3"; filename*=UTF-8''${exact}.mp3`,
    "cache-control": "no-store",
    "x-robots-tag": "noindex",
  });
  const length = clip.headers.get("content-length");
  if (length) headers.set("content-length", length);
  return new Response(clip.body, { headers });
}

async function transition(req: Request, env: Env, url: URL): Promise<Response> {
  const page = await env.ASSETS.fetch(new Request(new URL("/transition", url), req));
  const id = url.pathname.split("/").filter(Boolean)[1] ?? "";
  if (!/^[A-Za-z0-9]{6,20}$/.test(id)) return page;
  const answer = await fetch(`${API}/v1/transitions/${id}`).catch(() => null);
  const t: any = answer?.ok ? await answer.json() : null;
  if (!t?.out) return page;
  const title = `${t.out.title} → ${t.in.title}`;
  const description = [
    `${t.out.artist || t.out.title} into ${t.in.artist || t.in.title}`,
    t.by ? `shared by ${t.by}` : t.auto ? "mixed by Auto mix" : "",
  ]
    .filter(Boolean)
    .join(", ");
  const cover = t.out.cover || t.in.cover || "";
  const meta: [string, string][] = [
    ["og:title", title],
    ["og:description", description],
    ["og:url", `${url.origin}/t/${id}`],
    ["og:type", "music.song"],
    ["twitter:title", title],
    ["twitter:description", description],
  ];
  if (cover) meta.push(["og:image", cover], ["twitter:image", cover]);
  if (t.clip) {
    meta.push(
      ["og:audio", t.clip],
      ["og:audio:secure_url", t.clip],
      ["og:audio:type", "audio/mpeg"],
      ["twitter:card", "player"],
      ["twitter:player:stream", t.clip],
      ["twitter:player:stream:content_type", "audio/mpeg"],
    );
  } else {
    meta.push(["twitter:card", "summary"]);
  }
  const escape = (s: string) => s.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");
  const tags = meta.map(([k, v]) => `<meta ${k.startsWith("og:") ? "property" : "name"}="${k}" content="${escape(v)}">`).join("");
  // The share itself, so the page needn't ask again. "<" escaped keeps it inside its script tag.
  const data = `<script type="application/json" id="data">${JSON.stringify(t).replace(/</g, "\\u003c")}</script>`;
  return new HTMLRewriter()
    .on('meta[property^="og:"]', { element: (e) => e.remove() })
    .on("title", { element: (e) => e.setInnerContent(`${title} · Tonearm`) })
    .on("head", { element: (e) => e.append(tags + data, { html: true }) })
    .transform(page);
}

export default {
  async fetch(req: Request, env: Env): Promise<Response> {
    const url = new URL(req.url);
    if (url.pathname.startsWith("/party/")) {
      return env.ASSETS.fetch(new Request(new URL("/party", url), req));
    }
    if (url.pathname.startsWith("/u/")) {
      return env.ASSETS.fetch(new Request(new URL("/user", url), req));
    }
    const clip = url.pathname.match(/^\/t\/([A-Za-z0-9]{6,20})\.mp3$/);
    if (clip) return download(clip[1]);
    if (url.pathname.startsWith("/t/")) return transition(req, env, url);
    return env.ASSETS.fetch(req);
  },
};
