// The admin dashboard's pages (src/admin.ts): plain HTML with inline script,
// in Tonearm's look. One document serves every page; its script draws the
// page its address names, fetches the numbers from /api/* (read-only), and
// moves between pages without reloading, keeping each page's address.
//
// The script sits in a template string: it uses no backquotes, no dollar
// before a brace, and no backslashes, so what's written is what runs.
import { ICONS } from "./admin-icons";

const icon = (name: string, size = 20) =>
  `<svg class="i" width="${size}" height="${size}" viewBox="0 0 256 256" fill="currentColor" aria-hidden="true"><path d="${ICONS[name]}"/></svg>`;

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

const HEAD = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<meta name="theme-color" content="#08080a">
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<title>Tonearm Developer Dashboard</title>
<style>
  @font-face { font-family: Figtree; font-weight: 400; font-display: swap; src: url(/fonts/Figtree-Regular.ttf) format("truetype"); }
  @font-face { font-family: Figtree; font-weight: 600; font-display: swap; src: url(/fonts/Figtree-SemiBold.ttf) format("truetype"); }
  @font-face { font-family: Figtree; font-weight: 800; font-display: swap; src: url(/fonts/Figtree-ExtraBold.ttf) format("truetype"); }
  :root {
    --bg: #08080a; --island: #131316; --raised: #1c1c21; --hover: #ffffff0a; --line: #ffffff14; --grid: #ffffff0f;
    --text: #f5f5f7; --dim: #9c9ca6; --bar: #c9c9d1; --critical: #ff6b6b; --radius: 14px;
  }
  * { box-sizing: border-box; }
  html, body { background: var(--bg); }
  body { margin: 0; color: var(--text); font: 400 15px/1.5 Figtree, system-ui, sans-serif; -webkit-font-smoothing: antialiased; }
  [hidden] { display: none !important; }
  button, input { font: inherit; color: inherit; }
  a { color: inherit; }
  :focus-visible { outline: 2px solid #ffffffb3; outline-offset: 2px; }
  .i { display: block; flex: none; }
  .btn { display: inline-flex; align-items: center; gap: 8px; height: 38px; padding: 0 16px; border-radius: 999px; border: 0; background: var(--raised); color: var(--text); font-weight: 600; cursor: pointer; text-decoration: none; white-space: nowrap; }
  .btn:hover { background: #26262c; }
  .btn:disabled { opacity: .4; cursor: default; background: var(--raised); }
  .btn.primary { background: var(--text); color: var(--bg); }
  .center { min-height: 100vh; display: grid; place-items: center; padding: 24px; text-align: center; }
  .center .card { max-width: 380px; padding: 28px; }
  .card { background: var(--island); border: 1px solid var(--line); border-radius: var(--radius); }
  h1 { font-weight: 800; font-size: 26px; line-height: 1.2; margin: 0; }
  h2 { font-weight: 800; font-size: 18px; line-height: 1.3; margin: 0; }
  .dim { color: var(--dim); }
  .small { font-size: 13px; }
</style>
</head>`;

export const SIGN_IN_PAGE = (note: string, to: string) => `${HEAD}
<body><div class="center"><div class="card">
  <img src="/logo.svg" width="44" height="44" alt="">
  <h1 style="margin:14px 0 6px">Tonearm Developer Dashboard</h1>
  <p class="dim" style="margin:0 0 20px">${note ? esc(note) : "Sign in with the GitHub account allowed to see the dashboard."}</p>
  <a class="btn primary" href="/login?to=${encodeURIComponent(to)}">Sign in with GitHub</a>
</div></div></body></html>`;

export const NOT_ALLOWED_PAGE = (login: string) => `${HEAD}
<body><div class="center"><div class="card">
  <img src="/logo.svg" width="44" height="44" alt="">
  <h1 style="margin:14px 0 6px">Not allowed</h1>
  <p class="dim" style="margin:0 0 20px">${login ? `The GitHub account <b>${esc(login)}</b> can't` : "This GitHub account can't"} see the dashboard.</p>
  <a class="btn" href="/login">Try another account</a>
</div></div></body></html>`;

// The sidebar's pages, in groups under small headings.
const NAV: { head?: string; items: { path: string; name: string; icon: string }[] }[] = [
  { items: [{ path: "/", name: "Overview", icon: "house" }] },
  { head: "People", items: [{ path: "/accounts", name: "Accounts", icon: "users" }, { path: "/devices", name: "Devices", icon: "devices" }] },
  {
    head: "Content",
    items: [
      { path: "/songs", name: "Songs", icon: "waveform" },
      { path: "/transitions", name: "Transitions", icon: "shuffle" },
      { path: "/dj", name: "DJ mixes", icon: "vinyl-record" },
      { path: "/reports", name: "Mix reports", icon: "warning-circle" },
      { path: "/verified", name: "Verified mixes", icon: "sparkle" },
    ],
  },
  { head: "Live", items: [{ path: "/parties", name: "Parties", icon: "confetti" }] },
  { head: "Server", items: [{ path: "/health", name: "Health", icon: "heartbeat" }, { path: "/storage", name: "Storage", icon: "database" }] },
];

export const PAGE = (login: string) => `${HEAD}
<style>
  :root { --side: 248px; --pad: 32px; --head: 72px; }
  body { overflow-y: scroll; }
  * { scrollbar-width: thin; scrollbar-color: #ffffff26 transparent; }
  .brand span { display: flex; flex-direction: column; line-height: 1.15; }
  .brand small { font-size: 12px; font-weight: 600; color: var(--dim); }
  .nav-head { padding: 18px 14px 6px; font-size: 12px; font-weight: 600; color: var(--dim); white-space: nowrap; }
  .app { display: grid; grid-template-columns: var(--side) minmax(0, 1fr); min-height: 100vh; }

  /* The sidebar: names beside icons when wide, icons alone when narrower,
     and a menu sliding over the page on a phone. */
  .side { position: sticky; top: 0; height: 100vh; display: flex; flex-direction: column; padding: 16px 12px; border-right: 1px solid var(--line); background: var(--bg); overflow-y: auto; }
  .brand { display: flex; align-items: center; gap: 12px; height: 44px; padding: 0 12px; margin-bottom: 16px; text-decoration: none; font-weight: 800; font-size: 17px; white-space: nowrap; }
  .brand img { width: 28px; height: 28px; flex: none; }
  .nav { display: flex; flex-direction: column; gap: 2px; }
  .nav a { display: flex; align-items: center; gap: 12px; height: 42px; padding: 0 14px; border-radius: 10px; color: var(--dim); text-decoration: none; font-weight: 600; white-space: nowrap; }
  .nav a:hover { background: var(--hover); color: var(--text); }
  .nav a[aria-current="page"] { background: var(--raised); color: var(--text); }
  .me { margin-top: auto; display: flex; align-items: center; gap: 10px; padding: 12px 0 0 12px; border-top: 1px solid var(--line); }
  .me img { width: 30px; height: 30px; border-radius: 50%; background: var(--raised); flex: none; }
  .me .who { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 600; font-size: 14px; }
  .me form { margin: 0; }
  .icon-btn { width: 38px; height: 38px; display: grid; place-items: center; border-radius: 10px; border: 0; background: transparent; color: var(--dim); cursor: pointer; flex: none; }
  .icon-btn:hover { background: var(--hover); color: var(--text); }
  .menu-btn, .scrim { display: none; }

  @media (min-width: 721px) and (max-width: 1100px) {
    :root { --side: 76px; }
    .brand { justify-content: center; padding: 0; }
    .nav a { justify-content: center; padding: 0; }
    .brand span, .nav a span, .me .who { display: none; }
    .nav-head { height: 1px; padding: 0; margin: 10px 10px; background: var(--line); font-size: 0; }
    .me { flex-direction: column; padding: 12px 0 0; gap: 8px; }
  }
  @media (max-width: 720px) {
    :root { --pad: 16px; --head: 64px; }
    .app { grid-template-columns: minmax(0, 1fr); }
    .side { position: fixed; left: 0; top: 0; bottom: 0; width: 272px; height: auto; z-index: 30; transform: translateX(-100%); visibility: hidden; transition: transform .22s cubic-bezier(.32, .72, 0, 1), visibility 0s linear .22s; }
    .side.open { transform: none; visibility: visible; transition: transform .22s cubic-bezier(.32, .72, 0, 1), visibility 0s; }
    .scrim { display: block; position: fixed; inset: 0; z-index: 29; background: #000a; opacity: 0; pointer-events: none; transition: opacity .22s; }
    .scrim.open { opacity: 1; pointer-events: auto; }
    .menu-btn { display: grid; margin-left: -8px; }
  }
  @media (prefers-reduced-motion: reduce) { .side, .scrim { transition: none; } .refresh.busy .i { animation: none; } }

  /* The page's header: title, its range, when it was updated, Refresh. */
  .head { position: sticky; top: 0; z-index: 10; height: var(--head); display: flex; align-items: center; gap: 12px; padding: 0 var(--pad); background: #08080ae6; backdrop-filter: blur(14px); -webkit-backdrop-filter: blur(14px); border-bottom: 1px solid var(--line); }
  .head h1 { flex: 1; min-width: 0; font-size: 22px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .updated { color: var(--dim); font-size: 13px; min-width: 104px; text-align: right; white-space: nowrap; }
  .updated.bad { color: var(--critical); }
  .seg { display: flex; flex: none; background: var(--island); border: 1px solid var(--line); border-radius: 999px; padding: 3px; }
  .seg button { border: 0; background: transparent; color: var(--dim); height: 30px; padding: 0 12px; border-radius: 999px; font-weight: 600; font-size: 13px; cursor: pointer; white-space: nowrap; }
  .seg button:hover { color: var(--text); }
  .seg button[aria-pressed="true"] { background: var(--raised); color: var(--text); }
  .refresh.busy .i { animation: spin .9s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
  @media (max-width: 600px) {
    .updated, .refresh span { display: none; }
    .refresh { width: 38px; padding: 0; justify-content: center; }
    .seg button { padding: 0 9px; }
  }

  /* The pages. */
  .view { padding: 24px var(--pad) 64px; display: grid; gap: 28px; align-content: start; }
  .section { display: grid; gap: 12px; min-width: 0; }
  .section-head { display: flex; align-items: baseline; gap: 10px; flex-wrap: wrap; }
  .section-head .note { color: var(--dim); font-size: 13px; }
  .section-head .more { margin-left: auto; color: var(--dim); font-size: 14px; font-weight: 600; text-decoration: none; }
  .section-head .more:hover { color: var(--text); }
  .tiles { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(160px, 100%), 1fr)); gap: 12px; }
  .tile { background: var(--island); border: 1px solid var(--line); border-radius: var(--radius); padding: 16px; min-width: 0; container-type: inline-size; }
  .tile .label { color: var(--dim); font-size: 13px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .tile .value { font-weight: 800; font-size: clamp(18px, 14cqi, 30px); line-height: 38px; height: 38px; margin-top: 2px; font-variant-numeric: tabular-nums; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .tile .sub { color: var(--dim); font-size: 13px; height: 20px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .charts { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(340px, 100%), 1fr)); gap: 12px; }
  .pair { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(460px, 100%), 1fr)); gap: 28px 12px; align-items: start; }
  .chart { background: var(--island); border: 1px solid var(--line); border-radius: var(--radius); padding: 16px 16px 12px; min-width: 0; }
  .chart h3 { font-size: 14px; font-weight: 600; margin: 0; color: var(--dim); }
  .chart .headline { font-weight: 800; font-size: 24px; line-height: 32px; height: 32px; font-variant-numeric: tabular-nums; }
  .chart .headline small { font-size: 13px; font-weight: 600; color: var(--dim); }
  .plot { height: 168px; margin-top: 10px; position: relative; }
  .plot svg { display: block; overflow: visible; }
  .plot .empty { height: 100%; display: grid; place-items: center; color: var(--dim); font-size: 13px; text-align: center; padding: 0 24px; border: 1px dashed var(--line); border-radius: 10px; }
  .col .mark { transition: filter .12s; }
  .col:hover .mark { filter: brightness(1.35); }
  .col .guide, .col .dot { opacity: 0; transition: opacity .12s; }
  .col:hover .guide, .col:hover .dot { opacity: 1; }
  #tip { position: fixed; z-index: 50; pointer-events: none; background: var(--raised); border: 1px solid var(--line); border-radius: 8px; padding: 5px 9px; font-size: 12px; font-weight: 600; white-space: nowrap; transform: translate(-50%, -100%); box-shadow: 0 6px 20px #0008; }
  #tip .d { color: var(--dim); font-weight: 400; }

  .table-card { background: var(--island); border: 1px solid var(--line); border-radius: var(--radius); overflow-x: auto; }
  table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }
  th { text-align: left; color: var(--dim); font-weight: 600; font-size: 13px; padding: 0 16px; height: 42px; border-bottom: 1px solid var(--line); white-space: nowrap; }
  td { padding: 0 16px; height: 46px; border-bottom: 1px solid var(--line); white-space: nowrap; }
  tbody tr:last-child td { border-bottom: 0; }
  td.num, th.num { text-align: right; }
  td.wrap { white-space: normal; }
  td.clip { max-width: 360px; overflow: hidden; text-overflow: ellipsis; }
  .wide { min-width: 640px; }
  .meta { display: none; color: var(--dim); font-size: 13px; }
  /* On a phone a folding table keeps its first column and shows the rest as a line under it. */
  @media (max-width: 600px) {
    .wide.fold { min-width: 0; }
    .fold th:not(:first-child), .fold td:not(:first-child) { display: none; }
    .fold td:first-child { white-space: normal; overflow-wrap: anywhere; height: auto; padding-top: 10px; padding-bottom: 10px; }
    .fold .meta { display: block; }
    .fold .song .t, .fold .song .a { max-width: none; white-space: normal; overflow-wrap: anywhere; }
  }
  th button { all: unset; display: inline-flex; align-items: center; gap: 4px; cursor: pointer; }
  th button:hover { color: var(--text); }
  th button:focus-visible { outline: 2px solid #ffffffb3; outline-offset: 2px; border-radius: 4px; }
  th[aria-sort] button { color: var(--text); }
  th a { display: inline-flex; align-items: center; gap: 4px; color: inherit; text-decoration: none; }
  th a:hover, th[aria-sort] a { color: var(--text); }
  tr.tall td { height: 62px; }
  .song { display: flex; align-items: center; gap: 12px; min-width: 0; }
  .song img { width: 40px; height: 40px; border-radius: 6px; object-fit: cover; background: var(--raised); flex: none; }
  .song > span { min-width: 0; display: flex; flex-direction: column; }
  .song .t { font-weight: 600; max-width: 340px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; text-decoration: none; }
  .song a.t:hover { text-decoration: underline; }
  .song .a { color: var(--dim); font-size: 13px; max-width: 340px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .user { display: inline-flex; align-items: center; gap: 8px; max-width: 100%; padding: 3px 12px 3px 3px; border-radius: 999px;
    background: var(--raised); color: var(--text); font-size: 14px; font-weight: 600; text-decoration: none; vertical-align: middle; }
  a.user:hover { background: #26262c; }
  .user > span:last-child { min-width: 0; max-width: 190px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pfp { flex: none; width: 24px; height: 24px; border-radius: 50%; object-fit: cover; display: inline-grid; place-items: center;
    font-size: 12px; font-weight: 700; color: #fff; position: relative; overflow: hidden; }
  .pfp img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }
  .who-head { display: flex; align-items: center; gap: 16px; }
  .who-head .pfp { width: 56px; height: 56px; font-size: 24px; }
  .who-head > div { min-width: 0; }
  .chips { display: flex; flex-wrap: wrap; gap: 6px; padding: 10px 0; }
  .chip { background: var(--raised); border-radius: 999px; padding: 2px 10px; font-size: 13px; white-space: nowrap; }
  .chip span { color: var(--dim); }
  .out { display: inline-flex; align-items: center; gap: 6px; color: var(--dim); font-weight: 600; text-decoration: none; }
  .out:hover { color: var(--text); }
  code { font: 13px ui-monospace, Consolas, monospace; }
  tr.link { cursor: pointer; }
  tr.link:hover td { background: var(--hover); }
  tr.link a { text-decoration: none; }
  .none { color: var(--dim); padding: 16px; }
  .dev-row { display: flex; align-items: center; justify-content: space-between; gap: 16px; margin-top: 16px; padding: 14px 16px; background: var(--raised); border-radius: 12px; }
  .switch { flex: none; width: 46px; height: 28px; border-radius: 14px; border: 0; padding: 3px; background: #ffffff26; cursor: pointer; }
  .switch span { display: block; width: 22px; height: 22px; border-radius: 11px; background: #fff; transition: transform .15s ease-out; }
  .switch[aria-checked="true"] { background: var(--accent, #ff5a4e); }
  .switch[aria-checked="true"] span { transform: translateX(18px); }
  .switch:focus-visible { outline: 2px solid #fff; outline-offset: 2px; }
  .rep { padding: 16px; border-top: 1px solid var(--line); display: grid; gap: 12px; }
  .rep:first-child { border-top: 0; }
  .rep-head { display: flex; flex-wrap: wrap; align-items: center; gap: 12px 16px; }
  .rep .pairs { display: grid; grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr); align-items: center; gap: 14px; flex: 1 1 520px; min-width: 0; max-width: 760px; }
  .rep .pairs .arrow { color: var(--dim); }
  .rep .count { color: var(--dim); font-size: 13px; white-space: nowrap; }
  .rep .acts { display: flex; gap: 8px; margin-left: auto; }
  td .btn { height: 34px; padding: 0 14px; font-size: 13px; }
  .rep .acts .btn { height: 34px; padding: 0 14px; font-size: 13px; }
  .rep .chips { padding: 0; }
  .rep table { width: 100%; border-collapse: collapse; font-size: 13px; }
  .rep th { text-align: left; font-weight: 500; color: var(--dim); padding: 0 12px 6px 0; white-space: nowrap; }
  .rep td { padding: 8px 12px 8px 0; border-top: 1px solid var(--line); vertical-align: middle; }
  .rep td:last-child, .rep th:last-child { padding-right: 0; text-align: right; white-space: nowrap; }
  .rep .what { color: var(--dim); }
  @media (max-width: 760px) { .rep .acts { margin-left: 0; } .rep thead { display: none; } .rep tr { display: grid; gap: 4px; padding: 8px 0; border-top: 1px solid var(--line); } .rep td { border: 0; padding: 0; } .rep td:last-child { text-align: left; } }
  .detail td { height: auto; padding: 0 16px 14px; background: var(--hover); white-space: normal; }
  .detail pre { margin: 0; padding: 12px; background: var(--bg); border-radius: 10px; font: 12px/1.5 ui-monospace, Consolas, monospace; white-space: pre-wrap; overflow-wrap: anywhere; color: var(--text); }
  .kind { display: inline-flex; align-items: center; gap: 6px; }
  .kind.error { color: var(--critical); }
  .caret { transition: transform .15s; color: var(--dim); }
  tr[aria-expanded="true"] .caret { transform: rotate(180deg); }
  .share { display: flex; align-items: center; gap: 10px; justify-content: flex-end; }
  .share .track { width: 56px; height: 6px; border-radius: 3px; background: var(--grid); overflow: hidden; }
  .share .fill { height: 100%; border-radius: 3px; background: var(--bar); }
  .share .pct { width: 38px; text-align: right; color: var(--dim); }
  .pager { display: flex; align-items: center; gap: 10px; padding: 10px 16px; border-top: 1px solid var(--line); color: var(--dim); font-size: 13px; }
  .pager .count { flex: 1; }
  .pager .btn { height: 32px; padding: 0 12px; font-size: 13px; }

  .tools { display: flex; gap: 12px; align-items: center; flex-wrap: wrap; }
  .search { position: relative; width: 100%; max-width: 420px; }
  .search .i { position: absolute; left: 14px; top: 50%; transform: translateY(-50%); color: var(--dim); pointer-events: none; }
  .search input { width: 100%; height: 42px; padding: 0 16px 0 42px; border-radius: 999px; border: 1px solid var(--line); background: var(--island); outline: none; }
  .search input:focus { border-color: #ffffff40; }
  .search input::-webkit-search-cancel-button { -webkit-appearance: none; appearance: none; }
  .search input { padding-right: 44px; }
  .search .clear { position: absolute; right: 6px; top: 50%; transform: translateY(-50%); width: 32px; height: 32px; border-radius: 16px; border: 0; background: none; color: var(--dim); display: grid; place-items: center; cursor: pointer; }
  .search .clear:hover { background: var(--hover); color: var(--text); }
  .search input:placeholder-shown ~ .clear { display: none; }
  .tabs { display: flex; gap: 6px; flex-wrap: wrap; }
  .tabs a { display: inline-flex; align-items: center; gap: 6px; height: 34px; padding: 0 14px; border-radius: 999px; background: var(--island); border: 1px solid var(--line); color: var(--dim); text-decoration: none; font-weight: 600; font-size: 13px; }
  .tabs a:hover { color: var(--text); }
  .tabs a[aria-current="true"] { background: var(--raised); color: var(--text); border-color: transparent; }
  .tabs .n { color: var(--dim); font-weight: 400; }

  .back { display: inline-flex; align-items: center; gap: 6px; color: var(--dim); text-decoration: none; font-weight: 600; font-size: 14px; justify-self: start; margin-bottom: -12px; }
  .back:hover { color: var(--text); }
  .who-head h2 { font-size: 24px; overflow-wrap: anywhere; }
  .who-head .dim { margin-top: 4px; }
  .facts { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(170px, 100%), 1fr)); gap: 12px; }

  .event-list a { display: grid; grid-template-columns: 120px minmax(0, 1fr); gap: 4px 16px; padding: 12px 16px; border-bottom: 1px solid var(--line); text-decoration: none; }
  .event-list a:last-child { border-bottom: 0; }
  .event-list a:hover { background: var(--hover); }
  .event-list .t { color: var(--dim); font-size: 13px; }
  .event-list .p { font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .event-list .m { grid-column: 2; color: var(--dim); font-size: 13px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  @media (max-width: 600px) { .event-list a { grid-template-columns: minmax(0, 1fr); } .event-list .m { grid-column: 1; } }

  /* Skeletons, as the apps draw them: a band of light sweeps left to right
     across the window, 1100px apart at 550px a second, and each bone shows
     the part of it over where the bone sits, so one wave crosses them all. */
  .sk, .bone { background-color: #ffffff0e; background-image: linear-gradient(90deg, #ffffff00 0, #ffffff16 400px, #ffffff00 800px, #ffffff00 1100px);
    background-size: 1100px 100%; background-attachment: fixed; animation: sweep 2s linear infinite; }
  @keyframes sweep { from { background-position: 0 0; } to { background-position: 1100px 0; } }
  @media (prefers-reduced-motion: reduce) { .sk, .bone { animation: none; } }
  .sk { display: inline-block; height: 1em; border-radius: 6px; vertical-align: middle; }
  .bones { padding: 6px 0; }
  .bones .r { display: flex; align-items: center; gap: 14px; height: 56px; padding: 0 20px; }
  .bones .art { width: 40px; height: 40px; border-radius: 6px; flex: none; }
  .bones .lines { display: flex; flex-direction: column; gap: 8px; flex: 1; }
  .bones .lines span { height: 12px; border-radius: 6px; }
  .bones .lines span + span { height: 10px; }
  .lost { padding: 48px 0; display: grid; gap: 12px; justify-items: start; }
</style>
<body>
<div class="app">
  <aside class="side" id="side" aria-label="Pages">
    <a class="brand" href="/" data-nav><img src="/logo.svg" alt=""><span><b>Tonearm</b><small>Developer Dashboard</small></span></a>
    <nav class="nav">
      ${NAV.map((g) => (g.head ? `<div class="nav-head">${g.head}</div>` : "") + g.items.map((n) => `<a href="${n.path}" data-nav title="${n.name}" aria-label="${n.name}">${icon(n.icon)}<span>${n.name}</span></a>`).join("")).join("\n      ")}
    </nav>
    <div class="me">
      <img src="/avatar" alt="">
      <span class="who" title="${esc(login)}">${esc(login)}</span>
      <form method="post" action="/logout"><button class="icon-btn" title="Sign out" aria-label="Sign out">${icon("sign-out")}</button></form>
    </div>
  </aside>
  <div class="scrim" id="scrim"></div>
  <div class="page">
    <header class="head">
      <button class="icon-btn menu-btn" id="menu" aria-label="Open the menu" aria-controls="side" aria-expanded="false">${icon("list")}</button>
      <h1 id="title"></h1>
      <div class="seg" id="range" role="group" aria-label="Days shown"></div>
      <span class="updated" id="updated" aria-live="polite"></span>
      <button class="btn refresh" id="refresh">${icon("arrow-clockwise", 18)}<span>Refresh</span></button>
    </header>
    <main class="view" id="view"></main>
  </div>
</div>
<div id="tip" hidden></div>
<script>
"use strict";
const ICONS = ${JSON.stringify(ICONS)};
const ic = (name, size) => '<svg class="i" width="' + (size || 20) + '" height="' + (size || 20) + '" viewBox="0 0 256 256" fill="currentColor" aria-hidden="true"><path d="' + ICONS[name] + '"/></svg>';
const byId = (id) => document.getElementById(id);
const esc = (s) => String(s == null ? "" : s).replace(/[&<>"']/g, (c) => "&#" + c.charCodeAt(0) + ";");
const num = (n) => (Number(n) || 0).toLocaleString();
const plural = (n, one, many) => num(n) + " " + (Number(n) === 1 ? one : many);
const sk = (w) => '<span class="sk" style="width:' + w + '"></span>';
// Rows standing in for a list on its way, as the apps' skeleton rows: art,
// a title and a line under it, lengths varied so the stack isn't stamped out.
function skRows(n, art) {
  let out = '<div class="bones" aria-busy="true" aria-label="Loading">';
  for (let i = 0; i < (n || 6); i++) {
    const a = 30 + ((i * 37) % 35), b = 18 + ((i * 23) % 25);
    out += '<div class="r">' + (art === false ? "" : '<span class="bone art"></span>') +
      '<div class="lines"><span class="bone" style="width:' + a + '%"></span><span class="bone" style="width:' + b + '%"></span></div></div>';
  }
  return out + "</div>";
}
const DAY = 86400000;

const ago = (ms) => {
  if (!ms) return "never";
  const s = (Date.now() - ms) / 1000;
  if (s < 90) return "just now";
  if (s < 5400) return Math.round(s / 60) + " min ago";
  if (s < 129600) return Math.round(s / 3600) + " h ago";
  const d = Math.round(s / 86400);
  return d === 1 ? "1 day ago" : d + " days ago";
};
const dateOf = (ms) => ms ? new Date(ms).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" }) : "";
const whenOf = (ms) => new Date(ms).toLocaleString(undefined, { day: "numeric", month: "short", hour: "numeric", minute: "2-digit" });
// A UTC day ("2026-12-11") as the charts label it.
const dayLabel = (day) => new Date(day + "T00:00:00Z").toLocaleDateString(undefined, { day: "numeric", month: "short", timeZone: "UTC" });
const SYSTEMS = { windows: "Windows", mac: "Mac", android: "Android", linux: "Linux", "computer (not reported)": "Computer (older app)", "phone (not reported)": "Phone (older app)" };
const systemName = (s) => SYSTEMS[s] || s;

// ---- Data. Each answer is kept, so a page seen before shows at once and
// updates when the new answer comes.
const cache = new Map();
async function get(path) {
  const answer = await fetch(path, { credentials: "same-origin", headers: { accept: "application/json" } });
  if (answer.status === 401) { location.reload(); throw new Error("signed out"); }
  if (!answer.ok) {
    let why = answer.status;
    try { why = (await answer.json()).error || why; } catch (e) {}
    const err = new Error(String(why));
    err.status = answer.status;
    throw err;
  }
  const body = await answer.json();
  cache.set(path, body);
  return body;
}
// A search box's own clear button: empties it as typing would.
document.addEventListener("click", (e) => {
  const b = e.target.closest && e.target.closest(".search .clear");
  if (!b) return;
  const box = b.parentElement.querySelector("input");
  box.value = "";
  box.dispatchEvent(new Event("input"));
  box.focus();
});
// The dashboard's changes: an account's switches and settling reports.
async function post(path, payload) {
  const answer = await fetch(path, { method: "POST", credentials: "same-origin", headers: { "content-type": "application/json", accept: "application/json" }, body: JSON.stringify(payload) });
  if (answer.status === 401) { location.reload(); throw new Error("signed out"); }
  let body = {};
  try { body = await answer.json(); } catch (e) {}
  if (!answer.ok) throw new Error(body.error || String(answer.status));
  return body;
}

// ---- Charts: one series each, thin bars rounded at the top or a 2px
// line, a quiet grid, and each day's value on hover. Drawn at the plot's
// real width, again whenever that changes.
const charts = new Map();
let chartSeq = 0;

// Every UTC day of the range, oldest first, ending today.
function dayList(n) {
  const out = [];
  const now = Date.now();
  for (let i = n - 1; i >= 0; i--) out.push(new Date(now - i * DAY).toISOString().slice(0, 10));
  return out;
}
// A series over the range from rows of { day, [key] }; days without a row get missing.
function series(n, rows, key, missing) {
  const by = new Map((rows || []).map((r) => [r.day, Number(r[key]) || 0]));
  return dayList(n).map((day) => ({ day: day, value: by.has(day) ? by.get(day) : missing }));
}
// A series from the daily snapshots, with today's number filled from now
// until today's snapshot is taken.
function snapSeries(n, snapshots, key, nowValue) {
  const points = series(n, snapshots, key, null);
  const taken = points.filter((p) => p.value !== null);
  if (taken.length < 2) points.few = "History starts " + dayLabel(taken.length ? taken[0].day : points[points.length - 1].day) + ", and builds from there: a snapshot is saved each day at 04:17 UTC.";
  const last = points[points.length - 1];
  if (last && last.value === null && nowValue != null) { last.value = Number(nowValue) || 0; last.now = true; }
  return points;
}

function chartCard(o) {
  const id = "c" + ++chartSeq;
  if (o.points) charts.set(id, o);
  const headline = o.headline == null ? sk("4ch") : o.headline;
  return '<div class="chart"><h3>' + esc(o.title) + '</h3><div class="headline">' + headline + '</div><div class="plot" data-chart="' + id + '"></div></div>';
}

function niceStep(max) {
  const raw = max / 3;
  const p = Math.pow(10, Math.floor(Math.log10(raw)));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * p >= raw) return Math.max(1, m * p);
  return Math.max(1, 10 * p);
}

function drawPlot(el) {
  const o = charts.get(el.dataset.chart);
  if (!o) return;
  const W = Math.floor(el.clientWidth);
  if (!W || el.dataset.w === String(W)) return;
  el.dataset.w = String(W);
  const points = o.points;
  if (points.few) {
    el.innerHTML = '<div class="empty">' + esc(points.few) + "</div>";
    return;
  }
  if (!points.length || points.every((p) => p.value === null)) {
    el.innerHTML = '<div class="empty">' + esc(o.empty || "Nothing yet.") + "</div>";
    return;
  }
  const H = el.clientHeight || 168, top = 8, bottom = 24;
  const max = Math.max(1, ...points.map((p) => p.value || 0));
  const step = niceStep(max);
  const ceil = Math.ceil(max / step) * step;
  const ticks = [];
  for (let v = 0; v <= ceil + step / 2; v += step) ticks.push(v);
  const left = Math.max(24, Math.max(...ticks.map((t) => num(t).length)) * 7 + 12);
  const plotW = W - left;
  const slot = plotW / points.length;
  const y = (v) => top + (H - bottom - top) * (1 - v / ceil);
  const base = y(0);
  const color = o.critical ? "var(--critical)" : "var(--bar)";
  const unit = o.unit || ["", ""];
  const tipOf = (p) => esc(dayLabel(p.day) + (p.now ? " (so far)" : "") + "|" + (p.value === null ? "no snapshot" : plural(p.value, unit[0], unit[1])));
  let svg = "";
  for (const t of ticks) {
    svg += '<line x1="' + left + '" x2="' + W + '" y1="' + y(t) + '" y2="' + y(t) + '" stroke="' + (t === 0 ? "#ffffff24" : "var(--grid)") + '"/>';
    svg += '<text x="' + (left - 8) + '" y="' + (y(t) + 4) + '" text-anchor="end" font-size="11" fill="var(--dim)">' + num(t) + "</text>";
  }
  if (o.line) {
    let d = "", pen = false;
    points.forEach((p, i) => {
      if (p.value === null) { pen = false; return; }
      d += (pen ? "L" : "M") + (left + (i + 0.5) * slot).toFixed(1) + "," + y(p.value).toFixed(1);
      pen = true;
    });
    svg += '<path d="' + d + '" fill="none" stroke="' + color + '" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>';
    const lastI = points.length - 1 - [...points].reverse().findIndex((p) => p.value !== null);
    const lp = points[lastI];
    svg += '<circle cx="' + (left + (lastI + 0.5) * slot) + '" cy="' + y(lp.value) + '" r="4" fill="' + color + '" stroke="var(--island)" stroke-width="2"/>';
  }
  const gap = Math.max(2, slot * 0.28);
  const bw = Math.max(1, Math.min(28, slot - gap));
  points.forEach((p, i) => {
    const x0 = left + i * slot;
    const cx = x0 + slot / 2;
    let g = '<g class="col" data-tip="' + tipOf(p) + '"><rect class="hit" x="' + x0 + '" y="' + top + '" width="' + slot + '" height="' + (H - top - bottom) + '" fill="transparent"/>';
    if (o.line) {
      if (p.value !== null) {
        g += '<line class="guide" x1="' + cx + '" x2="' + cx + '" y1="' + top + '" y2="' + base + '" stroke="#ffffff30"/>';
        g += '<circle class="dot" cx="' + cx + '" cy="' + y(p.value) + '" r="4.5" fill="' + color + '" stroke="var(--island)" stroke-width="2"/>';
      }
    } else if (p.value) {
      const h = base - y(p.value);
      const r = Math.min(4, bw / 2, h);
      const x = cx - bw / 2;
      g += '<path class="mark" fill="' + color + '" d="M' + x + "," + base + "v" + -(h - r) + "a" + r + "," + r + " 0 0 1 " + r + "," + -r + "h" + (bw - 2 * r) + "a" + r + "," + r + " 0 0 1 " + r + "," + r + "v" + (h - r) + 'z"/>';
    }
    svg += g + "</g>";
  });
  svg += '<text x="' + left + '" y="' + (H - 4) + '" font-size="11" fill="var(--dim)">' + esc(dayLabel(points[0].day)) + "</text>";
  svg += '<text x="' + W + '" y="' + (H - 4) + '" text-anchor="end" font-size="11" fill="var(--dim)">' + esc(dayLabel(points[points.length - 1].day)) + "</text>";
  el.innerHTML = '<svg width="' + W + '" height="' + H + '" role="img" aria-label="' + esc(o.title) + '">' + svg + "</svg>";
}
const drawCharts = () => document.querySelectorAll(".plot[data-chart]").forEach(drawPlot);
let resizeFrame = 0;
new ResizeObserver(() => { cancelAnimationFrame(resizeFrame); resizeFrame = requestAnimationFrame(drawCharts); }).observe(byId("view"));

// The hover label for a chart's day, kept on screen.
const tip = byId("tip");
document.addEventListener("pointerover", (e) => {
  const col = e.target.closest && e.target.closest(".col");
  if (!col) { tip.hidden = true; return; }
  const parts = col.dataset.tip.split("|");
  tip.innerHTML = '<span class="d">' + esc(parts[0]) + "</span> " + esc(parts[1]);
  tip.hidden = false;
  const r = col.querySelector(".hit").getBoundingClientRect();
  const half = tip.offsetWidth / 2;
  tip.style.left = Math.min(innerWidth - half - 8, Math.max(half + 8, r.left + r.width / 2)) + "px";
  tip.style.top = (r.top - 6) + "px";
});
document.addEventListener("pointerout", (e) => { if (!e.relatedTarget) tip.hidden = true; });
addEventListener("scroll", () => (tip.hidden = true), { passive: true });

// ---- Pieces of a page.
const tile = (label, value, sub) =>
  '<div class="tile"><div class="label">' + esc(label) + '</div><div class="value">' + (value == null ? sk("3ch") : value) +
  '</div><div class="sub">' + (sub == null ? "" : esc(sub)) + "</div></div>";
const sectionHead = (title, note, more) =>
  '<div class="section-head"><h2>' + esc(title) + "</h2>" + (note ? '<span class="note">' + esc(note) + "</span>" : "") + (more || "") + "</div>";
const failed = (what, err) => '<div class="none">Couldn' + "'" + "t load " + esc(what) + (err ? ": " + esc(err.message) : "") + ".</div>";

function table(head, rows, empty, cls) {
  if (!rows.length) return '<div class="none">' + esc(empty) + "</div>";
  return '<table class="' + (cls || "") + '"><thead><tr>' + head.map((h) => "<th" + (h.num ? ' class="num"' : "") + ">" + esc(h.label) + "</th>").join("") +
    "</tr></thead><tbody>" + rows.join("") + "</tbody></table>";
}
function pager(page, per, total, hrefOf) {
  if (total <= per && page === 1) return "";
  const first = (page - 1) * per + 1, last = Math.min(total, page * per);
  const pages = Math.max(1, Math.ceil(total / per));
  const link = (to, label, off) => off ? '<button class="btn" disabled>' + label + "</button>" : '<a class="btn" data-nav href="' + esc(hrefOf(to)) + '">' + label + "</a>";
  return '<div class="pager"><span class="count">' + (total ? num(first) + "–" + num(last) + " of " + num(total) : "None") + "</span>" +
    link(page - 1, "Previous", page <= 1) + link(page + 1, "Next", page >= pages) + "</div>";
}
const shareCell = (n, total) => {
  const pct = total ? Math.round((n / total) * 100) : 0;
  return '<td class="num"><div class="share"><span>' + num(n) + '</span><span class="track"><span class="fill" style="display:block;width:' + pct + '%"></span></span><span class="pct">' + pct + "%</span></div></td>";
};
const kindCell = (kind) => kind === "error"
  ? '<span class="kind error">' + ic("warning-circle", 16) + "Error</span>"
  : '<span class="kind">' + ic("warning-circle", 16) + "Limit</span>";

// A page number from the address.
const pageParam = (c, name) => Math.max(1, Math.floor(Number(c.params.get(name || "page"))) || 1);
const KEYS = ["C", "D♭", "D", "E♭", "E", "F", "F♯", "G", "A♭", "A", "B♭", "B"];
// A key number (0-11 major, 12-23 minor) by name and on the Camelot wheel.
function keyName(k) {
  if (k == null) return "";
  const tonic = k % 12, minor = k >= 12;
  const major = minor ? (tonic + 3) % 12 : tonic;
  return KEYS[tonic] + (minor ? " minor" : " major") + " · " + ((major * 7 + 7) % 12 + 1) + (minor ? "A" : "B");
}
function bytes(n) {
  n = Number(n) || 0;
  if (n < 1024) return n + " B";
  if (n < 1048576) return (n / 1024).toFixed(1) + " KB";
  if (n < 1073741824) return (n / 1048576).toFixed(1) + " MB";
  return (n / 1073741824).toFixed(2) + " GB";
}
const thumb = (id) => id ? '<img src="https://i.ytimg.com/vi/' + encodeURIComponent(id) + '/mqdefault.jpg" alt="" loading="lazy">' : '<img alt="">';
const ytm = (id) => "https://music.youtube.com/watch?v=" + encodeURIComponent(id);
// A song: its picture, its title linking to YouTube Music, and its artist.
// waiting: its name is yet to be looked up, which nameWaiting does.
function songCell(id, title, artist, meta, waiting) {
  return '<td><div class="song"' + (waiting && id ? ' data-unnamed="' + esc(id) + '"' : "") + ">" + thumb(id) + "<span>" +
    (id ? '<a class="t" href="' + esc(ytm(id)) + '" target="_blank" rel="noopener">' + esc(title || id) + "</a>" : '<span class="t">' + esc(title || "Unknown song") + "</span>") +
    '<span class="a">' + (title ? esc(artist || "") : waiting ? "Looking up name…" : "No name found") + "</span>" + (meta ? '<span class="meta">' + esc(meta) + "</span>" : "") + "</span></div></td>";
}
// Looks up the names a song table is still waiting for, a batch at a time,
// and writes each into its row.
async function nameWaiting() {
  const cells = [...document.querySelectorAll("[data-unnamed]")];
  for (let i = 0; i < cells.length; i += 40) {
    const batch = cells.slice(i, i + 40);
    let names = [];
    try {
      names = (await get("/api/song-names?ids=" + batch.map((c) => c.dataset.unnamed).join(","))).names;
    } catch (e) {}
    const byVideo = new Map(names.map((n) => [n.video_id, n]));
    for (const cell of batch) {
      const n = byVideo.get(cell.dataset.unnamed);
      cell.removeAttribute("data-unnamed");
      if (n && n.title) cell.querySelector(".t").textContent = n.title;
      cell.querySelector(".a").textContent = n && n.title ? n.artist || "" : "No name found";
    }
  }
}
const who = (x) => x.username ? "@" + x.username : x.email || "";
// An account's profile picture, or its first letter on a colour of its own.
// The letter sits under the picture, so one that fails to load leaves it.
function pfp(id, hash, name) {
  let h = 0;
  for (const ch of String(id || name)) h = (h * 31 + ch.charCodeAt(0)) % 360;
  const letter = (String(name || "?").replace(/^@/, "")[0] || "?").toUpperCase();
  const img = hash ? '<img src="/api/pictures/' + esc(encodeURIComponent(id)) + "?v=" + esc(encodeURIComponent(hash)) + '" alt="" onerror="this.remove()">' : "";
  return '<span class="pfp" style="background:hsl(' + h + ' 45% 38%)" aria-hidden="true">' + esc(letter) + img + "</span>";
}
// An account as a pill: its picture and name, opening its page.
function userPill(id, hash, name) {
  return '<a class="user" data-nav href="/accounts/' + esc(encodeURIComponent(id)) + '">' + pfp(id, hash, name) + "<span>" + esc(name) + "</span></a>";
}
const accountCell = (x) => x.account_id
  ? "<td>" + userPill(x.account_id, x.picture_hash, who(x)) + "</td>"
  : '<td><span class="dim">deleted account</span></td>';
// A column heading that sorts the list it heads, as a link to that order.
function sortTh(label, key, q, firstDir, hrefOf, numeric) {
  const on = q.sort === key;
  const next = on ? (q.dir === "desc" ? "asc" : "desc") : firstDir;
  return "<th" + (numeric ? ' class="num"' : "") + (on ? ' aria-sort="' + (q.dir === "asc" ? "ascending" : "descending") + '"' : "") +
    '><a data-nav href="' + esc(hrefOf(Object.assign({}, q, { sort: key, dir: next, page: 1 }))) + '">' + esc(label) +
    (on ? ic(q.dir === "asc" ? "caret-up" : "caret-down", 14) : "") + "</a></th>";
}
// Songs and what is kept for each, as a table; with sorting when given the list's query and address.
function songTable(a, withAccount, sorting, empty) {
  if (!a.songs.length) return '<div class="none">' + esc(empty) + "</div>";
  const th = (label, key, first, numeric) => sorting ? sortTh(label, key, sorting.q, first, sorting.href, numeric) : "<th" + (numeric ? ' class="num"' : "") + ">" + esc(label) + "</th>";
  const count = (n) => '<td class="num">' + (n ? num(n) : '<span class="dim">–</span>') + "</td>";
  const rows = a.songs.map((x) => {
    const meta = [x.bpm ? Math.round(x.bpm) + " BPM" : "", x.key != null ? keyName(x.key).split(" · ")[0] : "", x.vocals ? "vocals" : "",
      x.mixes ? plural(x.mixes, "mix", "mixes") : "", x.reports ? plural(x.reports, "report", "reports") : "", withAccount ? who(x) : "", ago(x.updated)].filter(Boolean).join(" · ");
    return '<tr class="tall">' + songCell(x.video_id, x.title, x.artist, meta, !x.title && !x.looked_up) +
      '<td class="num">' + (x.bpm ? x.bpm.toFixed(1) : '<span class="dim">–</span>') + "</td><td>" + (x.key != null ? esc(keyName(x.key)) : '<span class="dim">–</span>') +
      "</td><td>" + "v" + x.version + (x.version < a.newest ? ' <span class="dim">older</span>' : "") + '</td><td class="num">' + bytes(x.size) + '</td><td class="num">' + (x.vocals ? bytes(x.vocals) : '<span class="dim">–</span>') + "</td>" +
      count(x.mixes) + count(x.reports) + "<td>" + esc(ago(x.updated)) + "</td>" +
      (withAccount ? accountCell(x) : "") + "</tr>";
  });
  return '<table class="wide fold"><thead><tr>' + th("Song", "title", "asc") + th("BPM", "bpm", "desc", true) + "<th>Key</th><th>Analyser</th>" +
    th("Analysis", "size", "desc", true) + '<th class="num">Vocals</th><th class="num">Verified mixes</th><th class="num">Open reports</th>' + th("Analysed", "newest", "desc") + (withAccount ? th("Account", "account", "asc") : "") + "</tr></thead><tbody>" + rows.join("") + "</tbody></table>";
}
// The Songs list's address, with the defaults left out.
function songHref(q) {
  const p = new URLSearchParams();
  if (q.q) p.set("q", q.q);
  if (q.old) p.set("old", "1");
  if (q.sort !== "newest") p.set("sort", q.sort);
  if (q.dir !== (q.sort === "title" || q.sort === "account" ? "asc" : "desc")) p.set("dir", q.dir);
  if (q.page > 1) p.set("page", String(q.page));
  return "/songs" + (p.toString() ? "?" + p : "");
}

// ---- The pages. Each names the data it needs and fills its parts from
// whatever has come; a part still waiting keeps its size.
const RANGES = [7, 30, 90];
const VIEWS = {
  overview: {
    title: "Overview", ranges: RANGES,
    paths: (c) => ["/api/summary", "/api/live", "/api/history?days=" + c.range, "/api/events?kind=error&per=5"],
    shell: () =>
      '<section class="section">' + sectionHead("Now") + '<div class="tiles" id="tiles"></div></section>' +
      '<section class="section">' + sectionHead("Features") + '<div class="tiles" id="ftiles"></div></section>' +
      '<section class="section">' + sectionHead("Over time") + '<div class="charts" id="charts"></div></section>' +
      '<section class="section" id="errors"></section>',
    fill(c, [s, l, h, e]) {
      const n = s.data, live = l.data;
      byId("tiles").innerHTML = [
        tile("Accounts", n && num(n.accounts), n && "+" + num(n.accounts_new_7d) + " this week"),
        tile("Active today", n && num(n.active_accounts_1d), n && "in the last 24 hours"),
        tile("Active this week", n && num(n.active_accounts_7d), n && "in the last 7 days"),
        tile("Active this month", n && num(n.active_accounts_30d), n && "in the last 30 days"),
        tile("Connected now", live && num(live.connected_devices), live && (live.hubs_capped ? "devices; first " + live.hubs_asked + " accounts asked" : "on Tonearm Connect")),
        tile("Parties now", live && num(live.parties.length), live && (live.parties.length ? plural(live.listeners, "listener", "listeners") : "none running")),
      ].join("");
      byId("ftiles").innerHTML = [
        tile("Profiles", n && num(n.profiles), n && "picked a username"),
        tile("Friendships", n && num(n.friendships), n && "accepted"),
        tile("Song analyses", n && num(n.analyses), n && "+" + num(n.analyses_new_1d) + " today"),
        tile("Transitions shared", n && num(n.transitions), n && "+" + num(n.transitions_new_1d) + " today"),
        tile("DJ mixes today", n && num(n.dj_made_1d), n && "accounts given mixes"),
        tile("Discord linked", n && num(n.discord_links), n && "accounts"),
      ].join("");
      const hist = h.data;
      byId("charts").innerHTML = [
        chartCard({ title: "Active accounts a day", headline: n && num(n.active_accounts_1d), unit: ["account", "accounts"],
          points: hist && n && snapSeries(c.range, hist.snapshots, "active_accounts_1d", n.active_accounts_1d), empty: "Starts with the first daily snapshot." }),
        chartCard({ title: "New accounts a day", headline: n && num(n.accounts_new_1d) + " <small>today</small>", unit: ["account", "accounts"],
          points: hist && series(c.range, hist.new_per_day, "n", 0) }),
        chartCard({ title: "Song analyses shared", headline: n && num(n.analyses) + " <small>+" + num(n.analyses_new_1d) + " today</small>", unit: ["analysis", "analyses"], line: true,
          points: hist && n && snapSeries(c.range, hist.snapshots, "analyses", n.analyses) }),
      ].join("");
      const ev = e.data;
      byId("errors").innerHTML = sectionHead("Latest errors", "", '<a class="more" data-nav href="/health?kind=error">See all</a>') +
        '<div class="table-card">' + (e.error ? failed("errors", e.error) : !ev ? skRows(4, false) :
        !ev.events.length ? '<div class="none">No errors in the last 30 days.</div>' :
        '<div class="event-list">' + ev.events.map((x) =>
          '<a data-nav href="/health?kind=error"><span class="t">' + esc(whenOf(x.at)) + '</span><span class="p">' + esc(x.path) + " · " + x.status + '</span><span class="m">' + esc(x.message) + "</span></a>").join("") + "</div>") + "</div>";
    },
  },

  accounts: {
    title: "Accounts",
    query: (c) => {
      const q = c.params.get("q") || "";
      const sort = ["last_seen", "created", "devices", "email"].includes(c.params.get("sort")) ? c.params.get("sort") : "last_seen";
      const given = c.params.get("dir");
      const dir = given === "asc" || given === "desc" ? given : sort === "email" ? "asc" : "desc";
      const page = Math.max(1, Math.floor(Number(c.params.get("page"))) || 1);
      return { q: q, sort: sort, dir: dir, page: page };
    },
    paths(c) {
      const q = this.query(c);
      return ["/api/accounts?" + new URLSearchParams({ q: q.q, sort: q.sort, dir: q.dir, page: String(q.page) }).toString()];
    },
    shell: (c) =>
      '<div class="tools"><label class="search">' + ic("magnifying-glass", 18) + '<input id="search" type="search" placeholder="Search by email or username" autocomplete="off" spellcheck="false" aria-label="Search accounts"><button type="button" class="clear" aria-label="Clear search">' + ic("x", 16) + '</button></label></div>' +
      '<div class="table-card" id="list"></div>',
    mount(c) {
      const box = byId("search");
      box.value = this.query(c).q;
      let timer = 0;
      box.addEventListener("input", () => {
        clearTimeout(timer);
        timer = setTimeout(() => {
          const q = Object.assign(VIEWS.accounts.query(current), { q: box.value.trim(), page: 1 });
          const params = listParams(q);
          history.replaceState(null, "", "/accounts" + (params.toString() ? "?" + params : ""));
          current = context();
          lastList = location.pathname + location.search;
          seq++;
          load(true);
        }, 250);
      });
    },
    fill(c, [r]) {
      const q = this.query(c);
      if (r.error) { byId("list").innerHTML = failed("accounts", r.error); return; }
      if (!r.data) { byId("list").innerHTML = skRows(6); return; }
      const a = r.data;
      const sortHead = (key, label, numeric) => {
        const on = a.sort === key;
        const next = on && a.dir === "desc" ? "asc" : on ? "desc" : key === "email" ? "asc" : "desc";
        return "<th" + (numeric ? ' class="num"' : "") + (on ? ' aria-sort="' + (a.dir === "asc" ? "ascending" : "descending") + '"' : "") +
          '><button data-sort="' + key + '" data-dir="' + next + '">' + esc(label) + (on ? ic(a.dir === "asc" ? "caret-up" : "caret-down", 14) : "") + "</button></th>";
      };
      const rows = a.accounts.map((x) => {
        const href = "/accounts/" + encodeURIComponent(x.id);
        const meta = (x.username ? "@" + x.username + " · " : "") + plural(x.devices, "device", "devices") + " · seen " + ago(x.last_seen);
        return '<tr class="link" data-href="' + esc(href) + '"><td>' + userPill(x.id, x.picture_hash, x.email) + '<div class="meta">' + esc(meta) + "</div></td><td>" +
          (x.username ? "@" + esc(x.username) : '<span class="dim">none</span>') + '</td><td class="num">' + num(x.devices) + "</td><td>" +
          esc(ago(x.last_seen)) + "</td><td>" + esc(dateOf(x.created)) + "</td></tr>";
      });
      byId("list").innerHTML = !rows.length ? '<div class="none">' + (q.q ? "No accounts match." : "No accounts yet.") + "</div>" :
        '<table class="wide fold"><thead><tr>' + sortHead("email", "Email") + "<th>Username</th>" + sortHead("devices", "Devices", true) +
        sortHead("last_seen", "Last seen") + sortHead("created", "Joined") + "</tr></thead><tbody>" + rows.join("") + "</tbody></table>" +
        pager(a.page, a.per, a.total, (p) => "/accounts?" + listParams(Object.assign({}, q, { page: p })).toString());
    },
  },

  account: {
    title: "Account",
    paths: (c) => ["/api/accounts/" + encodeURIComponent(c.id), "/api/songs?account=" + encodeURIComponent(c.id) + "&page=" + pageParam(c, "apage")],
    shell: () => '<a class="back" data-nav href="' + esc(lastList) + '">' + ic("caret-left", 16) + 'Accounts</a><div id="who" class="section"></div>' +
      '<section class="section">' + sectionHead("Devices") + '<div class="table-card" id="devs"></div></section>' +
      '<section class="section">' + sectionHead("Songs analysed", "shared with everyone") + '<div class="table-card" id="songs"></div></section>',
    fill(c, [r, songs]) {
      const base = "/accounts/" + encodeURIComponent(c.id);
      byId("songs").innerHTML = songs.error ? failed("songs", songs.error) : !songs.data ? skRows(6) :
        songTable(songs.data, false, null, "This account has shared no analyses.") +
        pager(songs.data.page, songs.data.per, songs.data.total, (p) => base + (p > 1 ? "?apage=" + p : ""));
      if (r.error && r.error.status === 404) {
        byId("who").innerHTML = '<div class="who-head"><div><h2>No such account</h2><div class="dim">It may have been deleted.</div></div></div>';
        byId("devs").innerHTML = '<div class="none">None.</div>';
        return;
      }
      if (r.error) { byId("who").innerHTML = failed("the account", r.error); return; }
      const a = r.data;
      if (!a) {
        byId("who").innerHTML = '<div class="who-head"><span class="pfp bone"></span><div><h2>' + sk("14ch") + '</h2><div class="dim">' + sk("22ch") + "</div></div></div>" +
          '<div class="facts">' + Array.from({ length: 8 }, () => tile("", null, "")).join("") + "</div>";
        byId("devs").innerHTML = skRows(6);
        return;
      }
      document.title = a.email + " · Tonearm Developer Dashboard";
      const seen = Math.max(0, ...a.devices.map((d) => d.last_seen || 0));
      byId("who").innerHTML = '<div class="who-head">' + pfp(a.id, a.picture_hash, a.username || a.email) + "<div><h2>" + esc(a.email) + '</h2><div class="dim">' +
        (a.username ? "@" + esc(a.username) + (a.display_name ? " · " + esc(a.display_name) : "") + " · " : "") + "joined " + esc(dateOf(a.created)) + "</div></div></div>" +
        '<div class="facts">' + [
          tile("Devices", num(a.devices.length), ""),
          tile("Last seen", esc(ago(seen)), seen ? whenOf(seen) : ""),
          tile("Friends", num(a.friends), ""),
          tile("Analyses shared", num(a.analyses_shared), ""),
          tile("Transitions shared", num(a.transitions_shared), "live links"),
          tile("Discord", a.discord_linked ? "Linked" : "No", ""),
          tile("Last DJ mixes", a.dj_day ? esc(dayLabel(a.dj_day)) : "None", a.dj_day ? a.dj_day.slice(0, 4) : ""),
          tile("Hosting a Party", a.hosting ? "Yes" : "No", a.hosting ? a.hosting.name : ""),
        ].join("") + "</div>" +
        [
          ["developer", "Developer", "Sees everyone" + "'" + "s mix reports and the Mixes to fix list in the Windows build.", a.developer],
          ["live-dj", "Tonearm DJ", "May use Tonearm DJ. Turned off, a set already playing carries on until it is started again.", a.live_dj],
        ].map(([key, name, about, on]) =>
          '<div class="dev-row"><div><strong>' + name + '</strong><div class="dim">' + about + '</div><div class="dim" id="' + key + '-note" role="status"></div></div>' +
          '<button class="switch" id="' + key + '" role="switch" aria-checked="' + (on ? "true" : "false") + '" aria-label="' + name + '"><span></span></button></div>').join("");
      for (const key of ["developer", "live-dj"]) byId(key).onclick = async (ev) => {
        const b = ev.currentTarget, on = b.getAttribute("aria-checked") !== "true";
        b.setAttribute("aria-checked", String(on));
        b.disabled = true;
        try { await post("/api/accounts/" + encodeURIComponent(a.id) + "/" + key, { on: on }); cache.delete("/api/accounts/" + encodeURIComponent(c.id)); }
        catch (e) { b.setAttribute("aria-checked", String(!on)); byId(key + "-note").textContent = "Couldn" + "'" + "t change it: " + e.message; }
        b.disabled = false;
      };
      byId("devs").innerHTML = table(
        [{ label: "Name" }, { label: "System" }, { label: "Version" }, { label: "Model" }, { label: "Last seen" }, { label: "Added" }],
        a.devices.map((d) => "<tr><td>" + esc(d.name || "Unnamed") + "</td><td>" + esc(systemName(d.platform || d.kind)) + "</td><td>" +
          (d.version ? esc(d.version) : '<span class="dim">older app</span>') + "</td><td>" + esc(d.model) + "</td><td>" + esc(ago(d.last_seen)) + "</td><td>" + esc(dateOf(d.created)) + "</td></tr>"),
        "No devices.", "wide");
    },
  },

  devices: {
    title: "Devices", ranges: RANGES,
    paths: (c) => ["/api/summary", "/api/history?days=" + c.range, "/api/devices"],
    shell: () =>
      '<section class="section">' + sectionHead("Now") + '<div class="tiles" id="tiles"></div></section>' +
      '<section class="section">' + sectionHead("Over time") + '<div class="charts" id="charts"></div></section>' +
      '<div class="pair"><section class="section">' + sectionHead("Systems", "seen in 30 days") + '<div class="table-card" id="systems"></div></section>' +
      '<section class="section">' + sectionHead("Versions", "releases seen in 30 days") + '<div class="table-card" id="versions"></div></section></div>',
    fill(c, [s, h, d]) {
      const n = s.data, hist = h.data, dv = d.data;
      byId("tiles").innerHTML = [
        tile("Devices", n && num(n.devices), n && "signed in to an account"),
        tile("Active today", n && num(n.active_devices_1d), n && "in the last 24 hours"),
        tile("Active this week", n && num(n.active_devices_7d), n && "in the last 7 days"),
        tile("Active this month", n && num(n.active_devices_30d), n && "in the last 30 days"),
      ].join("");
      byId("charts").innerHTML = [
        chartCard({ title: "Active devices a day", headline: n && num(n.active_devices_1d), unit: ["device", "devices"],
          points: hist && n && snapSeries(c.range, hist.snapshots, "active_devices_1d", n.active_devices_1d), empty: "Starts with the first daily snapshot." }),
        chartCard({ title: "Devices active in 7 days", headline: n && num(n.active_devices_7d), unit: ["device", "devices"], line: true,
          points: hist && n && snapSeries(c.range, hist.snapshots, "active_devices_7d", n.active_devices_7d), empty: "Starts with the first daily snapshot." }),
      ].join("");
      if (d.error) { byId("systems").innerHTML = byId("versions").innerHTML = failed("devices", d.error); return; }
      if (!dv) { byId("systems").innerHTML = byId("versions").innerHTML = skRows(4, false); return; }
      const total = dv.systems.reduce((t, x) => t + Number(x.n), 0);
      byId("systems").innerHTML = table([{ label: "System" }, { label: "Devices", num: true }],
        dv.systems.map((x) => "<tr><td>" + esc(systemName(x.system)) + "</td>" + shareCell(x.n, total) + "</tr>"), "No devices seen in 30 days.");
      byId("versions").innerHTML = table([{ label: "System" }, { label: "Version" }, { label: "Devices", num: true }],
        dv.versions.map((x) => "<tr><td>" + esc(systemName(x.system)) + "</td><td>" + (x.version ? esc(x.version) : '<span class="dim">older app</span>') + "</td>" + shareCell(x.n, total) + "</tr>"),
        "No devices seen in 30 days.");
    },
  },

  health: {
    title: "Server health", ranges: [7, 30],
    query: (c) => {
      const k = c.params.get("kind");
      return { kind: k === "error" || k === "limit" ? k : "all", page: Math.max(1, Math.floor(Number(c.params.get("page"))) || 1) };
    },
    paths(c) {
      const q = this.query(c);
      return ["/api/health?days=" + c.range, "/api/events?kind=" + q.kind + "&page=" + q.page];
    },
    shell: () =>
      '<div class="charts" id="charts"></div>' +
      '<section class="section">' + sectionHead("Errors and limit hits", "kept 30 days") + '<div class="tabs" id="tabs"></div><div class="table-card" id="events"></div></section>',
    fill(c, [h, e]) {
      const hd = h.data, q = this.query(c);
      const note = hd && hd.requests_note;
      const per = (kind) => hd && series(c.range, hd.per_day.filter((r) => r.kind === kind), "n", 0);
      const sum = (pts) => pts ? pts.reduce((t, p) => t + (p.value || 0), 0) : null;
      const reqs = hd && hd.requests ? series(c.range, hd.requests, "requests", 0) : hd ? [] : null;
      const fails = hd && hd.requests ? series(c.range, hd.requests, "errors", 0) : hd ? [] : null;
      const total = (pts, label) => hd ? (note ? "<small>Not set up</small>" : num(sum(pts)) + " <small>" + label + "</small>") : null;
      byId("charts").innerHTML = [
        chartCard({ title: "Requests a day", headline: total(reqs, "in " + c.range + " days"), unit: ["request", "requests"], points: reqs, empty: note || "No requests counted." }),
        chartCard({ title: "Failed requests a day (Cloudflare)", headline: total(fails, "in " + c.range + " days"), unit: ["failed request", "failed requests"], critical: true, points: fails, empty: note || "None." }),
        chartCard({ title: "Server errors a day", headline: hd && num(sum(per("error"))) + " <small>in " + c.range + " days</small>", unit: ["error", "errors"], critical: true, points: per("error") }),
        chartCard({ title: "Limit hits a day", headline: hd && num(sum(per("limit"))) + " <small>in " + c.range + " days</small>", unit: ["request turned away", "requests turned away"], points: per("limit") }),
      ].join("");
      const ev = e.data;
      const counts = ev ? ev.counts : null;
      byId("tabs").innerHTML = [["all", "All"], ["error", "Errors"], ["limit", "Limits"]].map((t) =>
        '<a data-nav href="/health' + (t[0] === "all" ? "" : "?kind=" + t[0]) + '"' + (q.kind === t[0] ? ' aria-current="true"' : "") + ">" + t[1] +
        ' <span class="n">' + (counts ? num(counts[t[0]]) : "") + "</span></a>").join("");
      if (e.error) { byId("events").innerHTML = failed("events", e.error); return; }
      if (!ev) { byId("events").innerHTML = skRows(4, false); return; }
      const rows = ev.events.map((x) => {
        const open = expanded.has(x.id);
        return '<tr class="link" data-event="' + x.id + '" aria-expanded="' + open + '" tabindex="0"><td>' + esc(whenOf(x.at)) + '<div class="meta">' + esc((x.kind === "error" ? "Error" : "Limit") + " · " + x.path + " · " + x.status) + "</div></td><td>" + kindCell(x.kind) + "</td><td>" + esc(x.path) +
          '</td><td class="num">' + x.status + '</td><td class="clip">' + esc(x.message) + "</td><td>" + ic("caret-down", 16).replace('class="i"', 'class="i caret"') + "</td></tr>" +
          '<tr class="detail"' + (open ? "" : " hidden") + ' data-detail="' + x.id + '"><td colspan="6"><pre>' + esc(x.message) + "</pre></td></tr>";
      });
      byId("events").innerHTML = !rows.length ? '<div class="none">' + (q.kind === "all" ? "Nothing in the last 30 days." : q.kind === "error" ? "No errors in the last 30 days." : "No limit hits in the last 30 days.") + "</div>" :
        '<table class="wide fold"><thead><tr><th>When</th><th>Kind</th><th>Request</th><th class="num">Status</th><th>Message</th><th></th></tr></thead><tbody>' + rows.join("") + "</tbody></table>" +
        pager(ev.page, ev.per, ev.total, (p) => "/health?" + new URLSearchParams(Object.assign(q.kind === "all" ? {} : { kind: q.kind }, p > 1 ? { page: p } : {})).toString());
    },
  },

  songs: {
    title: "Songs",
    query: (c) => {
      const sort = ["newest", "title", "account", "size", "bpm"].includes(c.params.get("sort")) ? c.params.get("sort") : "newest";
      const given = c.params.get("dir");
      const dir = given === "asc" || given === "desc" ? given : sort === "title" || sort === "account" ? "asc" : "desc";
      return { q: c.params.get("q") || "", sort: sort, dir: dir, old: c.params.get("old") === "1", page: pageParam(c) };
    },
    paths(c) {
      const q = this.query(c);
      return ["/api/songs?" + new URLSearchParams({ q: q.q, sort: q.sort, dir: q.dir, old: q.old ? "1" : "0", page: String(q.page) }).toString()];
    },
    shell: () =>
      '<div class="tools"><label class="search">' + ic("magnifying-glass", 18) + '<input id="search" type="search" placeholder="Search by song, artist or account" autocomplete="off" spellcheck="false" aria-label="Search songs"><button type="button" class="clear" aria-label="Clear search">' + ic("x", 16) + '</button></label><div class="tabs" id="tabs"></div></div>' +
      '<div class="table-card" id="list"></div>',
    mount(c) {
      const box = byId("search");
      box.value = this.query(c).q;
      let timer = 0;
      box.addEventListener("input", () => {
        clearTimeout(timer);
        timer = setTimeout(() => {
          history.replaceState(null, "", songHref(Object.assign(VIEWS.songs.query(current), { q: box.value.trim(), page: 1 })));
          current = context();
          seq++;
          load(true);
        }, 250);
      });
    },
    fill(c, [r]) {
      const q = this.query(c);
      const a = r.data;
      byId("tabs").innerHTML = [[false, "All"], [true, "Older analyser"]].map((t) =>
        '<a data-nav href="' + esc(songHref(Object.assign({}, q, { old: t[0], page: 1 }))) + '"' + (q.old === t[0] ? ' aria-current="true"' : "") + ">" + t[1] +
        ' <span class="n">' + (a ? num(t[0] ? a.counts.old : a.counts.all) : "") + "</span></a>").join("");
      if (r.error) { byId("list").innerHTML = failed("songs", r.error); return; }
      if (!a) { byId("list").innerHTML = skRows(6); return; }
      byId("list").innerHTML = songTable(a, true, { q: q, href: songHref },
        q.q ? "No songs match." : q.old ? "Every song is from the newest analyser (v" + a.newest + ")." : "No songs analysed yet.") +
        pager(a.page, a.per, a.total, (p) => songHref(Object.assign({}, q, { page: p })));
    },
  },

  transitions: {
    title: "Transitions",
    paths: (c) => ["/api/transitions?page=" + pageParam(c)],
    shell: () => '<div class="table-card" id="list"></div>',
    fill(c, [r]) {
      if (r.error) { byId("list").innerHTML = failed("transitions", r.error); return; }
      const t = r.data;
      if (!t) { byId("list").innerHTML = skRows(6); return; }
      const name = (s) => s.title || "Unknown song";
      const rows = t.transitions.map((x) => {
        const meta = who(x) + " · shared " + ago(x.created) + (x.has_clip ? "" : " · no MP3");
        return '<tr class="tall">' + songCell(x.out.video_id, name(x.out) + " → " + name(x.in), [x.out.artist, x.in.artist].filter(Boolean).join(" → "), meta).replace(
          'href="' + esc(ytm(x.out.video_id)) + '"', 'href="' + esc(x.link) + '"') +
          accountCell(x) + "<td>" + esc(ago(x.created)) + "</td><td>" + esc(dateOf(x.expires)) + "</td><td>" + (x.has_clip ? "Yes" : '<span class="dim">Not yet</span>') +
          '</td><td><a class="btn primary" href="' + esc(x.link) + '" target="_blank" rel="noopener">Open' + ic("arrow-square-out", 16) + "</a></td></tr>";
      });
      byId("list").innerHTML = !rows.length ? '<div class="none">No shared transitions right now.</div>' :
        '<table class="wide fold"><thead><tr><th>Mix</th><th>Shared by</th><th>Shared</th><th>Expires</th><th>MP3</th><th>Player</th></tr></thead><tbody>' + rows.join("") + "</tbody></table>" +
        pager(t.page, t.per, t.total, (p) => "/transitions" + (p > 1 ? "?page=" + p : ""));
    },
  },

  dj: {
    title: "DJ mixes",
    paths: (c) => ["/api/dj?page=" + pageParam(c)],
    shell: () => '<div class="table-card" id="list"></div>',
    fill(c, [r]) {
      if (r.error) { byId("list").innerHTML = failed("DJ mixes", r.error); return; }
      const d = r.data;
      if (!d) { byId("list").innerHTML = skRows(6); return; }
      const rows = d.mixes.map((x) => {
        const meta = dayLabel(x.day) + " · " + plural(x.scenes.length, "scene", "scenes") + " · " + x.remakes + " of 5 remakes";
        return "<tr>" + accountCell(x).replace("</td>", '<div class="meta">' + esc(meta) + "</div></td>") + "<td>" + esc(dayLabel(x.day)) + '</td><td class="wrap"><div class="chips">' +
          (x.scenes.length ? x.scenes.map((m) => '<span class="chip">' + esc(m.name) + " <span>" + num(m.songs) + "</span></span>").join("") : '<span class="dim">none</span>') +
          "</div></td><td>" + x.remakes + ' <span class="dim">of 5</span></td><td>' + esc(ago(x.updated)) + (x.maker ? ' <span class="dim">on ' + esc(x.maker) + "</span>" : "") + "</td></tr>";
      });
      byId("list").innerHTML = !rows.length ? '<div class="none">No DJ mixes made yet.</div>' :
        '<table class="wide fold"><thead><tr><th>Account</th><th>Day</th><th>Scenes <span class="dim">and songs in each</span></th><th>Remakes</th><th>Made</th></tr></thead><tbody>' + rows.join("") + "</tbody></table>" +
        pager(d.page, d.per, d.total, (p) => "/dj" + (p > 1 ? "?page=" + p : ""));
    },
  },

  reports: {
    title: "Mix reports",
    status: (c) => ["resolved", "dismissed"].includes(c.params.get("status")) ? c.params.get("status") : "open",
    paths(c) { return ["/api/reports?status=" + this.status(c)]; },
    shell(c) {
      const s = this.status(c);
      const tab = (key, label) => '<a data-nav href="/reports' + (key === "open" ? "" : "?status=" + key) + '"' + (key === s ? ' aria-current="true"' : "") + ">" + label + "</a>";
      return '<div class="tiles" id="tiles"></div>' +
        '<section class="section">' + sectionHead("Reports per 100 mixes", "by release, last 90 days") + '<div class="table-card" id="rel"></div></section>' +
        '<section class="section">' + sectionHead("Reported mixes", "most reported first") +
        '<nav class="tabs" aria-label="Which reports">' + tab("open", "Open") + tab("resolved", "Resolved") + tab("dismissed", "Dismissed") + "</nav>" +
        '<div class="table-card" id="list"></div></section>';
    },
    fill(c, [r]) {
      const d = r.data;
      const reports = d ? d.pairs.reduce((n, p) => n + p.reports.length, 0) : null;
      byId("tiles").innerHTML = [
        tile(d && d.status === "open" ? "Mixes to fix" : "Mixes", d && num(d.pairs.length), d && "pairs reported"),
        tile("Reports", d && num(reports), d && "on those pairs"),
        tile("Corrections", d && num(d.corrections), d && "kept for tuning Auto"),
      ].join("");
      if (r.error) { byId("rel").innerHTML = byId("list").innerHTML = failed("reports", r.error); return; }
      if (!d) { byId("rel").innerHTML = skRows(3, false); byId("list").innerHTML = skRows(5); return; }
      const most = Math.max(0.0001, ...d.releases.map((x) => x.mixes ? x.reports / x.mixes : 0));
      byId("rel").innerHTML = table([{ label: "Version" }, { label: "Mixes played", num: true }, { label: "Reports", num: true }, { label: "Per 100 mixes", num: true }],
        d.releases.map((x) => {
          const rate = x.mixes ? (x.reports / x.mixes) * 100 : null;
          return "<tr><td>" + esc(x.version) + '</td><td class="num">' + num(x.mixes) + '</td><td class="num">' + num(x.reports) + "</td>" +
            (rate == null ? '<td class="num"><span class="dim">no mixes counted</span></td>' :
              '<td class="num"><div class="share"><span>' + rate.toFixed(2) + '</span><span class="track"><span class="fill" style="display:block;width:' + Math.round((rate / 100 / most) * 100) + '%"></span></span></div></td>') + "</tr>";
        }), "No mixes counted yet: the apps start counting from the next release.", "wide");
      const REASON = { early: "Came in too early", late: "Came in too late", beats: "Beats didn" + "'" + "t line up", long: "Too long", short: "Too short",
        vocals: "Vocals clashed", bass: "Bass doubled or muddy", volume: "Volume jumped", other: "Other" };
      const side = (id, title, artist) => '<div class="song">' + thumb(id) + "<span>" + '<a class="t" href="' + esc(ytm(id)) + '" target="_blank" rel="noopener">' + esc(title || id) + "</a>" +
        '<span class="a">' + esc(artist || "") + "</span></span></div>";
      const chose = (ch) => {
        if (!ch) return "";
        const bits = [];
        if (ch.style) bits.push(ch.style);
        if (ch.length != null) bits.push(Number(ch.length).toFixed(1) + " s");
        if (ch.out_at != null) bits.push("starts " + Number(ch.out_at).toFixed(1) + " s");
        if (ch.in_from != null) bits.push("enters at " + Number(ch.in_from).toFixed(1) + " s");
        if (ch.timing != null) bits.push("timing way " + ch.timing);
        return bits.join(" · ");
      };
      byId("list").innerHTML = !d.pairs.length ? '<div class="none">' + (d.status === "open" ? "No open reports. Every reported mix has been handled." : "None.") + "</div>" :
        d.pairs.map((p, i) => {
          const reasons = Object.keys(p.reasons).sort((a, b) => p.reasons[b] - p.reasons[a]);
          // Opens the two songs in the Windows build, a little before the mix.
          const open = "tonearm://mix/" + encodeURIComponent(p.from) + "/" + encodeURIComponent(p.to);
          return '<div class="rep">' +
            '<div class="rep-head"><div class="pairs">' + side(p.from, p.from_title, p.from_artist) + '<span class="arrow" aria-label="into">→</span>' + side(p.to, p.to_title, p.to_artist) + "</div>" +
            '<span class="count">' + plural(p.reports.length, "report", "reports") + " · last " + esc(ago(p.latest)) + "</span>" +
            '<div class="acts"><a class="btn primary" href="' + esc(open) + '">Open in Tonearm</a>' +
            (d.status === "open" ? '<button class="btn" data-settle="' + i + '" data-to="resolved">Fixed</button><button class="btn" data-settle="' + i + '" data-to="dismissed">Dismiss</button>' : "") +
            "</div></div>" +
            (reasons.length ? '<div class="chips">' + reasons.map((k) => '<span class="chip">' + esc(REASON[k] || k) + " <span>" + num(p.reasons[k]) + "</span></span>").join("") + "</div>" : "") +
            "<table><thead><tr><th>Reported by</th><th>What was off</th><th>Note</th><th>What Tonearm did</th><th>App</th><th>When</th></tr></thead><tbody>" +
            p.reports.map((x) => "<tr><td>" + (x.account_id ? userPill(x.account_id, x.picture_hash, who(x)) : '<span class="dim">deleted account</span>') + "</td>" +
              "<td>" + (x.reasons.length ? esc(x.reasons.map((k) => REASON[k] || k).join(", ")) : '<span class="dim">nothing picked</span>') + "</td>" +
              "<td>" + (x.note ? esc(x.note) : '<span class="dim">none</span>') + "</td>" +
              '<td class="what">' + esc(chose(x.choice) || "unknown") + "</td>" +
              '<td class="what">' + esc([x.platform && systemName(x.platform), x.version].filter(Boolean).join(" ")) + "</td>" +
              '<td class="what">' + esc(ago(x.updated)) + "</td></tr>").join("") +
            "</tbody></table></div>";
        }).join("");
      byId("list").querySelectorAll("[data-settle]").forEach((b) => (b.onclick = async () => {
        const p = d.pairs[Number(b.dataset.settle)];
        b.disabled = true;
        try {
          await post("/api/reports/settle", { from: p.from, to: p.to, status: b.dataset.to });
          b.closest(".rep").remove();
          cache.delete("/api/reports?status=open");
        } catch (e) { b.disabled = false; b.textContent = "Try again"; }
      }));
    },
  },

  verified: {
    title: "Verified mixes",
    paths: (c) => ["/api/verified?page=" + pageParam(c)],
    shell: () => '<div class="tiles" id="tiles"></div><div class="table-card" id="list"></div>',
    fill(c, [r]) {
      const d = r.data;
      byId("tiles").innerHTML = tile("Verified mixes", d && num(d.total), d && "play for everyone who hasn" + "'" + "t saved their own");
      if (r.error) { byId("list").innerHTML = failed("verified mixes", r.error); return; }
      if (!d) { byId("list").innerHTML = skRows(6); return; }
      const side = (id, title, artist) => '<div class="song">' + thumb(id) + "<span>" + '<a class="t" href="' + esc(ytm(id)) + '" target="_blank" rel="noopener">' + esc(title || id) + "</a>" +
        '<span class="a">' + esc(artist || "") + "</span></span></div>";
      const rows = d.mixes.map((x) =>
        '<tr class="tall"><td>' + side(x.from, x.from_title, x.from_artist) + "</td><td>" + side(x.to, x.to_title, x.to_artist) + "</td>" +
        "<td>" + (x.account_id ? userPill(x.account_id, x.picture_hash, who(x)) : '<span class="dim">deleted account</span>') + "</td>" +
        "<td>" + esc(ago(x.shared)) + '</td><td><a class="btn primary" href="' + esc("tonearm://mix/" + encodeURIComponent(x.from) + "/" + encodeURIComponent(x.to) +
          "?ft=" + encodeURIComponent(x.from_title || x.from) + "&fa=" + encodeURIComponent(x.from_artist || "") +
          "&tt=" + encodeURIComponent(x.to_title || x.to) + "&ta=" + encodeURIComponent(x.to_artist || "")) + '">Open in Tonearm</a></td></tr>');
      byId("list").innerHTML = !rows.length ? '<div class="none">No mixes verified yet. A developer turns on Share this fix when saving a mix.</div>' :
        '<table class="wide fold"><thead><tr><th>Out of</th><th>Into</th><th>Verified by</th><th>When</th><th></th></tr></thead><tbody>' + rows.join("") + "</tbody></table>" +
        pager(d.page, d.per, d.total, (p) => "/verified" + (p > 1 ? "?page=" + p : ""));
    },
  },

  parties: {
    title: "Parties",
    paths: () => ["/api/parties"],
    shell: () => '<div class="tiles" id="tiles"></div><div class="table-card" id="list"></div>',
    fill(c, [r]) {
      const d = r.data;
      byId("tiles").innerHTML = [
        tile("Parties now", d && num(d.parties.length), d && "being hosted"),
        tile("Listening", d && num(d.listeners), d && "hosts and guests"),
      ].join("");
      if (r.error) { byId("list").innerHTML = failed("Parties", r.error); return; }
      if (!d) { byId("list").innerHTML = skRows(6); return; }
      const rows = d.parties.map((x) => {
        const listening = x.members == null ? "not answering" : plural(x.members, "listening", "listening");
        return "<tr><td>" + esc(x.name || "Party") + '<div class="meta">' + esc(who(x) + " · " + listening + " · since " + ago(x.started)) + "</div></td>" + accountCell(x) +
          '<td class="num">' + (x.members == null ? '<span class="dim">not answering</span>' : num(x.members)) + "</td><td>" + esc(ago(x.started)) + "</td></tr>";
      });
      byId("list").innerHTML = !rows.length ? '<div class="none">No Parties right now.</div>' :
        '<table class="wide fold"><thead><tr><th>Party</th><th>Host</th><th class="num">Listening</th><th>Started</th></tr></thead><tbody>' + rows.join("") + "</tbody></table>";
    },
  },

  storage: {
    title: "Storage",
    paths: () => ["/api/storage"],
    shell: () => '<div class="tiles" id="tiles"></div><div class="pair"><section class="section">' + sectionHead("Files", "in R2") + '<div class="table-card" id="files"></div></section>' +
      '<section class="section">' + sectionHead("Database", "rows in each table") + '<div class="table-card" id="tables"></div></section></div>',
    fill(c, [r]) {
      const d = r.data;
      const f = d && d.files;
      const allFiles = f ? f.analyses.files + f.vocals.files + f.clips.files + f.other.files : 0;
      const allBytes = f ? f.analyses.bytes + f.vocals.bytes + f.clips.bytes + f.other.bytes : 0;
      byId("tiles").innerHTML = [
        tile("Database", d && (d.database_bytes ? bytes(d.database_bytes) : "–"), d && plural(d.tables.reduce((t, x) => t + (x.rows || 0), 0), "row", "rows")),
        tile("Files", d && num(allFiles), d && (d.files_complete ? "in R2" : "first 20,000 counted")),
        tile("File space", d && bytes(allBytes), d && "in R2"),
      ].join("");
      if (r.error) { byId("files").innerHTML = byId("tables").innerHTML = failed("storage", r.error); return; }
      if (!d) { byId("files").innerHTML = byId("tables").innerHTML = skRows(4, false); return; }
      byId("files").innerHTML = table([{ label: "Kind" }, { label: "Files", num: true }, { label: "Space", num: true }],
        [["Song analyses", f.analyses], ["Vocals maps", f.vocals], ["Transition MP3s", f.clips], ["Other", f.other]].filter((k) => k[0] !== "Other" || k[1].files)
          .map((k) => "<tr><td>" + k[0] + '</td><td class="num">' + num(k[1].files) + '</td><td class="num">' + bytes(k[1].bytes) + "</td></tr>"), "No files.");
      byId("tables").innerHTML = table([{ label: "Table" }, { label: "Rows", num: true }],
        d.tables.map((x) => "<tr><td><code>" + esc(x.name) + '</code><div class="dim small">' + esc(x.about) + '</div></td><td class="num">' + (x.rows == null ? '<span class="dim">–</span>' : num(x.rows)) + "</td></tr>"), "No tables.");
    },
  },

  lost: {
    title: "Not found",
    paths: () => [],
    shell: () => '<div class="lost"><h2>There' + "'" + 's no page here</h2><a class="btn" data-nav href="/">Go to the overview</a></div>',
    fill() {},
  },
};

// The accounts list's address, with the defaults left out.
function listParams(q) {
  const p = new URLSearchParams();
  if (q.q) p.set("q", q.q);
  if (q.sort && q.sort !== "last_seen") p.set("sort", q.sort);
  if (q.sort && q.sort !== "last_seen" ? q.dir !== (q.sort === "email" ? "asc" : "desc") : q.dir === "asc") p.set("dir", q.dir);
  if (q.page > 1) p.set("page", String(q.page));
  return p;
}

// ---- Moving between pages.
const expanded = new Set();
let current = null;
let lastList = "/accounts";
let seq = 0;

function context() {
  let path = location.pathname;
  while (path.length > 1 && path.endsWith("/")) path = path.slice(0, -1);
  const params = new URLSearchParams(location.search);
  let name = "lost", id = "";
  if (path === "/") name = "overview";
  else if (path === "/accounts") name = "accounts";
  else if (path.startsWith("/accounts/") && path.split("/").length === 3) {
    name = "account";
    try { id = decodeURIComponent(path.slice("/accounts/".length)); } catch (e) { name = "lost"; }
  } else if (path === "/features") {
    history.replaceState(null, "", "/");
    path = "/";
    name = "overview";
  } else if (["/devices", "/songs", "/transitions", "/dj", "/reports", "/verified", "/parties", "/health", "/storage"].includes(path)) name = path.slice(1);
  const view = VIEWS[name];
  let range = 30;
  if (view.ranges) {
    const kept = Number(sessionStorage.getItem("range:" + name));
    range = view.ranges.includes(kept) ? kept : view.ranges.includes(30) ? 30 : view.ranges[view.ranges.length - 1];
  }
  return { name: name, id: id, params: params, range: range, view: view, section: path === "/" ? "/" : "/" + path.split("/")[1] };
}

function show() {
  const c = context();
  const same = current && current.name === c.name && current.id === c.id;
  current = c;
  if (c.name === "accounts") lastList = location.pathname + location.search;
  seq++;
  tip.hidden = true;
  document.title = (c.name === "overview" ? "" : c.view.title + " · ") + "Tonearm Developer Dashboard";
  byId("title").textContent = c.view.title;
  document.querySelectorAll(".nav a").forEach((a) => {
    if (a.getAttribute("href") === c.section) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  });
  const range = byId("range");
  range.hidden = !c.view.ranges;
  range.innerHTML = (c.view.ranges || []).map((d) => '<button data-range="' + d + '" aria-pressed="' + (d === c.range) + '">' + d + " days</button>").join("");
  byId("updated").textContent = "";
  byId("updated").classList.remove("bad");
  // A different page starts at the top with a fresh shell; the same page
  // with a new sort, tab or page number keeps its search box and place.
  if (!same || !c.view.mount) {
    if (!same) { expanded.clear(); scrollTo(0, 0); }
    charts.clear();
    byId("view").innerHTML = c.view.shell(c);
    if (c.view.mount) c.view.mount(c);
  }
  const kept = c.view.paths(c).map((p) => ({ data: cache.get(p) }));
  if (!(same && c.view.mount) || kept.every((p) => p.data)) render(kept);
  load(false);
}

function render(parts) {
  charts.clear();
  current.view.fill(current, parts);
  drawCharts();
  nameWaiting();
}

async function load(manual) {
  const c = current, mine = seq;
  const paths = c.view.paths(c);
  if (!paths.length) return;
  const btn = byId("refresh");
  btn.classList.add("busy");
  const results = await Promise.allSettled(paths.map(get));
  if (mine !== seq) return;
  btn.classList.remove("busy");
  const parts = results.map((r, i) => r.status === "fulfilled" ? { data: r.value } : { data: r.reason && r.reason.status === 404 ? null : cache.get(paths[i]), error: r.reason });
  render(parts);
  const bad = results.some((r) => r.status === "rejected" && !(r.reason && r.reason.status === 404));
  const up = byId("updated");
  up.classList.toggle("bad", bad);
  up.textContent = bad ? "Some parts didn" + "'" + "t load" : "Updated " + new Date().toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  lastLoad = Date.now();
}
let lastLoad = 0;

function go(href, replace) {
  if (replace) history.replaceState(null, "", href);
  else history.pushState(null, "", href);
  show();
}

document.addEventListener("click", (e) => {
  const sort = e.target.closest("th button[data-sort]");
  if (sort) {
    const q = Object.assign(VIEWS.accounts.query(current), { sort: sort.dataset.sort, dir: sort.dataset.dir, page: 1 });
    const p = listParams(q).toString();
    go("/accounts" + (p ? "?" + p : ""));
    return;
  }
  const range = e.target.closest("button[data-range]");
  if (range) {
    sessionStorage.setItem("range:" + current.name, range.dataset.range);
    show();
    return;
  }
  const a = e.target.closest("a[data-nav]");
  if (a) {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    closeMenu();
    const href = a.getAttribute("href");
    if (href === location.pathname + location.search) { scrollTo({ top: 0, behavior: "smooth" }); return; }
    go(href);
    return;
  }
  const row = e.target.closest("tr[data-href]");
  if (row && !getSelection().toString()) { go(row.dataset.href); return; }
  const ev = e.target.closest("tr[data-event]");
  if (ev && !getSelection().toString()) toggleEvent(ev);
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") closeMenu();
  const ev = e.target.closest && e.target.closest("tr[data-event]");
  if (ev && (e.key === "Enter" || e.key === " ")) { e.preventDefault(); toggleEvent(ev); }
});
function toggleEvent(row) {
  const id = Number(row.dataset.event);
  const open = !expanded.has(id);
  if (open) expanded.add(id); else expanded.delete(id);
  row.setAttribute("aria-expanded", String(open));
  const detail = document.querySelector('tr[data-detail="' + id + '"]');
  if (detail) detail.hidden = !open;
}
addEventListener("popstate", show);
byId("refresh").addEventListener("click", () => load(true));

// The phone's menu.
const side = byId("side"), scrim = byId("scrim"), menu = byId("menu");
function closeMenu() {
  side.classList.remove("open");
  scrim.classList.remove("open");
  menu.setAttribute("aria-expanded", "false");
}
menu.addEventListener("click", () => {
  side.classList.add("open");
  scrim.classList.add("open");
  menu.setAttribute("aria-expanded", "true");
  const here = side.querySelector('[aria-current="page"]');
  if (here) here.focus();
});
scrim.addEventListener("click", closeMenu);

// The overview keeps itself fresh every 5 minutes while the tab is in front,
// and on coming back to it after that long away; other pages refresh by hand,
// as their lists read many rows and D1 bills each one.
const STALE = 300000;
const fresh = () => !document.hidden && current.view === VIEWS.overview && Date.now() - lastLoad > STALE;
setInterval(() => { if (fresh()) load(false); }, 60000);
document.addEventListener("visibilitychange", () => { if (fresh()) load(false); });

show();
</script>
</body></html>`;
