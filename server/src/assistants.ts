// AI assistants through the cloud (docs/assistants-cloud.md): Tonearm's MCP
// server for Claude and other assistants, at /mcp, with OAuth sign-in to a
// Tonearm account. It answers the protocol itself and hands each tool call
// to the account's Tonearm Connect hub, which passes it down a device's open
// socket. The tools, their order and the card page are the desktop's own
// (src/assistants.rs writes assistant-tools.json; a test keeps it current).

// @ts-ignore: bundled as text by wrangler.
import CARD_HTML from "../../src/assistant_card.html";
import DESCRIPTION from "./assistant-tools.json";
import { isDeveloper } from "./mix-reports";

export interface AssistantsEnv {
  DB: any;
  CONNECT: any;
  BASE_HOST: string;
  /** "1" once the cloud server is open to every account; developers only until then. */
  ASSISTANTS_OPEN?: string;
  ASSISTANT?: { limit(o: { key: string }): Promise<{ success: boolean }> };
}

/** The account sign-in this module borrows from index.ts. */
export interface SignIn {
  sendCode(email: string): Promise<void>;
  checkCode(email: string, code: string): Promise<string>;
  cleanEmail(value: unknown): string;
  sha256(text: string): Promise<string>;
  token(): string;
}

const ACCESS_MS = 24 * 3600_000;
const REFRESH_MS = 90 * 24 * 3600_000;
const CODE_MS = 5 * 60_000;
const USED_EVERY_MS = 3600_000;
const SCOPE = "tonearm";
const MAX_MCP_BODY = 1024 * 1024;
const DEVELOPERS_ONLY = "Connecting assistants through the cloud is only open to Tonearm's developers for now.";
const OFF =
  "AI assistants are turned off in Tonearm. The user can turn them on in Settings, Connections, AI assistants.";

const desc = DESCRIPTION as any;
/**
 * Tools only the cloud has, answered by the account's hub (connect.ts),
 * which alone sees every device: the desktop's own list can't hold them.
 */
const HUB_TOOLS = [
  {
    name: "list_devices",
    title: "List devices",
    description: "Lists the user's devices that have Tonearm open, and what each is playing.",
    inputSchema: { type: "object", properties: {} },
    annotations: { readOnlyHint: true },
  },
  {
    name: "play_on",
    title: "Play on another device",
    description:
      "Moves what's playing to another of the user's devices, picking up at the same point, as Tonearm Connect's device list does. Name it as list_devices does, or by kind, such as \"phone\".",
    inputSchema: {
      type: "object",
      properties: { device: { type: "string", description: "The device's name, or its kind." } },
      required: ["device"],
    },
    annotations: { readOnlyHint: false, destructiveHint: false },
  },
];
const TOOLS = [...desc.tools, ...HUB_TOOLS];
const TOOL_NAMES = new Set<string>(TOOLS.map((t: any) => t.name));

/** A token's account, as one call reads it. */
interface Caller {
  account: string;
  grant: string;
  client: string;
  lastUsed: number;
  on: boolean;
  developer: boolean;
}

const json = (body: unknown, status = 200, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store", ...headers },
  });

const origin = (env: AssistantsEnv) => `https://${env.BASE_HOST}`;

/** Answers the assistant routes, or null for any other path. */
export async function route(req: Request, env: AssistantsEnv, path: string, signIn: SignIn): Promise<Response | null> {
  const method = req.method;
  if (path === "/.well-known/oauth-protected-resource" || path === "/.well-known/oauth-protected-resource/mcp") {
    return json({
      resource: `${origin(env)}/mcp`,
      authorization_servers: [origin(env)],
      scopes_supported: [SCOPE],
      bearer_methods_supported: ["header"],
      resource_name: "Tonearm",
    });
  }
  if (path === "/.well-known/oauth-authorization-server") {
    return json({
      issuer: origin(env),
      authorization_endpoint: `${origin(env)}/oauth/authorize`,
      token_endpoint: `${origin(env)}/oauth/token`,
      registration_endpoint: `${origin(env)}/oauth/register`,
      response_types_supported: ["code"],
      grant_types_supported: ["authorization_code", "refresh_token"],
      code_challenge_methods_supported: ["S256"],
      token_endpoint_auth_methods_supported: ["none"],
      scopes_supported: [SCOPE],
      client_id_metadata_document_supported: true,
    });
  }
  if (path === "/oauth/register" && method === "POST") return register(req, env, signIn);
  if (path === "/oauth/authorize" && (method === "GET" || method === "POST")) return authorize(req, env, signIn);
  if (path === "/oauth/token" && method === "POST") return tokenRequest(req, env, signIn);
  if (path === "/mcp") {
    if (method === "POST") return mcp(req, env, signIn);
    // No stream: every answer comes back with its request.
    return new Response(null, { status: 405, headers: { allow: "POST" } });
  }
  return null;
}

// ------------------------------------------------------------------- OAuth

/** A client as the sign-in page needs it. */
interface Client {
  id: string;
  name: string;
  redirects: string[];
}

/** Where a client may be sent back to: https, or this computer for apps run here. */
function goodRedirect(uri: string): boolean {
  try {
    const url = new URL(uri);
    if (url.hash) return false;
    if (url.protocol === "https:") return true;
    return url.protocol === "http:" && ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname);
  } catch {
    return false;
  }
}

// POST /oauth/register (dynamic client registration)
async function register(req: Request, env: AssistantsEnv, signIn: SignIn): Promise<Response> {
  const ip = req.headers.get("cf-connecting-ip") ?? "";
  if (env.ASSISTANT && !(await env.ASSISTANT.limit({ key: `register:${ip}` })).success) {
    return json({ error: "slow_down" }, 429);
  }
  let input: any;
  try {
    input = await req.json();
  } catch {
    return json({ error: "invalid_client_metadata", error_description: "send JSON" }, 400);
  }
  const redirects: string[] = (Array.isArray(input?.redirect_uris) ? input.redirect_uris : []).map(String).slice(0, 10);
  if (!redirects.length || !redirects.every((u) => u.length <= 500 && goodRedirect(u))) {
    return json({ error: "invalid_redirect_uri" }, 400);
  }
  const name = String(input?.client_name ?? "").trim().slice(0, 60) || "AI assistant";
  const id = `tonearm-${signIn.token()}`;
  await env.DB.prepare("INSERT INTO assistant_clients (id, name, redirect_uris, created) VALUES (?, ?, ?, ?)")
    .bind(id, name, JSON.stringify(redirects), Date.now())
    .run();
  return json(
    {
      client_id: id,
      client_name: name,
      redirect_uris: redirects,
      token_endpoint_auth_method: "none",
      grant_types: ["authorization_code", "refresh_token"],
      response_types: ["code"],
    },
    201,
  );
}

/** A registered client, or one named by its metadata document's https address. */
async function findClient(env: AssistantsEnv, id: string): Promise<Client | null> {
  if (id.startsWith("https://")) {
    try {
      const res = await fetch(id, { headers: { accept: "application/json" }, signal: AbortSignal.timeout(5000) });
      if (!res.ok) return null;
      const text = await res.text();
      if (text.length > 20_000) return null;
      const doc = JSON.parse(text);
      if (doc?.client_id !== id) return null;
      const redirects = (Array.isArray(doc.redirect_uris) ? doc.redirect_uris : []).map(String).filter(goodRedirect);
      if (!redirects.length) return null;
      return { id, name: String(doc.client_name ?? new URL(id).hostname).slice(0, 60), redirects };
    } catch {
      return null;
    }
  }
  const row = await env.DB.prepare("SELECT id, name, redirect_uris FROM assistant_clients WHERE id = ?").bind(id).first();
  if (!row) return null;
  return { id: row.id, name: row.name, redirects: JSON.parse(row.redirect_uris) };
}

const escape = (text: string) =>
  text.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);

/** The sign-in page: email, then the code with Allow and Deny. */
function page(fields: Record<string, string>, client: string, step: "email" | "code", note = ""): Response {
  const hidden = Object.entries(fields)
    .filter(([k]) => !["email", "code", "step"].includes(k))
    .map(([k, v]) => `<input type="hidden" name="${escape(k)}" value="${escape(v)}">`)
    .join("");
  const email = escape(fields.email ?? "");
  const nonce = crypto.randomUUID();
  const body =
    step === "email"
      ? `<p>${escape(client)} wants to control Tonearm on your devices: play music, change your queue, make playlists and mix songs. It can't delete songs or playlists.</p>
         <label>Your Tonearm account's email<input name="email" type="email" required autofocus value="${email}"></label>
         <button name="step" value="send">Send a code</button>`
      : `<p>We sent a code to ${email}. Enter it to let ${escape(client)} control Tonearm on your devices.</p>
         <input type="hidden" name="email" value="${email}">
         <label>Code<input name="code" inputmode="numeric" autocomplete="one-time-code" required autofocus></label>
         <div class="row"><button name="step" value="allow">Allow</button><button name="step" value="deny" class="quiet" formnovalidate>Deny</button></div>`;
  const html = `<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Connect ${escape(client)} to Tonearm</title>
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<style>
body{margin:0;min-height:100vh;display:grid;place-items:center;background:#0e0e10;color:#f2f2f2;font:16px/1.5 system-ui,sans-serif}
form{width:min(380px,90vw);display:grid;gap:16px}
h1{font-size:24px;margin:0}p{margin:0;color:#bbb}
label{display:grid;gap:6px;font-size:14px;color:#bbb}
input{font:inherit;padding:10px 12px;border-radius:10px;border:1px solid #333;background:#1a1a1d;color:#fff}
button{font:inherit;font-weight:600;padding:10px 16px;border-radius:999px;border:0;background:#fff;color:#000;cursor:pointer}
.quiet{background:#222;color:#fff}.row{display:flex;gap:10px}.note{color:#f88}
button{position:relative}form.busy button{pointer-events:none}form.busy button:not(.pressed){opacity:.5}
.pressed{color:transparent}
.pressed::after{content:"";position:absolute;inset:0;margin:auto;width:16px;height:16px;border-radius:50%;
border:2px solid #000;border-right-color:transparent;animation:spin .7s linear infinite}
.quiet.pressed::after{border-color:#fff;border-right-color:transparent}
@keyframes spin{to{transform:rotate(1turn)}}
</style></head><body><form method="post" action="/oauth/authorize">
<h1>Connect ${escape(client)} to Tonearm</h1>${note ? `<p class="note">${escape(note)}</p>` : ""}${hidden}${body}
</form><script nonce="${nonce}">
// The button pressed spins in its own place, and the form goes once.
const form = document.querySelector("form");
form.addEventListener("submit", (e) => {
  if (form.classList.contains("busy")) return e.preventDefault();
  form.classList.add("busy");
  e.submitter?.classList.add("pressed");
});
// Coming back to the page from the browser's history: ready again.
addEventListener("pageshow", () => {
  form.classList.remove("busy");
  form.querySelector(".pressed")?.classList.remove("pressed");
});
</script></body></html>`;
  return new Response(html, {
    headers: {
      "content-type": "text/html; charset=utf-8",
      "cache-control": "no-store",
      "x-frame-options": "DENY",
      // Allow and Deny redirect to the assistant, and browsers hold a form's
      // redirects to form-action too: its address, checked against the
      // client's own before any page shows, is let through.
      "content-security-policy": `default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-${nonce}'; img-src 'self'; form-action 'self' ${new URL(fields.redirect_uri).origin}; frame-ancestors 'none'`,
    },
  });
}

/** Sends the browser back to the client with `params`. */
function back(redirect: string, params: Record<string, string>): Response {
  const url = new URL(redirect);
  for (const [k, v] of Object.entries(params)) if (v) url.searchParams.set(k, v);
  return new Response(null, { status: 302, headers: { location: url.toString(), "cache-control": "no-store" } });
}

// GET /oauth/authorize shows the page; POST /oauth/authorize is its form.
async function authorize(req: Request, env: AssistantsEnv, signIn: SignIn): Promise<Response> {
  const fields: Record<string, string> = {};
  if (req.method === "GET") {
    for (const [k, v] of new URL(req.url).searchParams) fields[k] = v.slice(0, 2000);
  } else {
    for (const [k, v] of await req.formData()) if (typeof v === "string") fields[k] = v.slice(0, 2000);
  }
  const plain = (message: string, status = 400) =>
    new Response(message, { status, headers: { "content-type": "text/plain; charset=utf-8" } });
  const client = await findClient(env, fields.client_id ?? "");
  // A wrong client or address can't be sent back to: say so here.
  if (!client) return plain("This assistant isn't known to Tonearm. Remove the connector and add it again.");
  const redirect = fields.redirect_uri ?? "";
  if (!client.redirects.includes(redirect)) return plain("This assistant asked to be sent somewhere it didn't register.");
  const state = fields.state ?? "";
  if (fields.response_type !== "code") return back(redirect, { error: "unsupported_response_type", state });
  if (fields.code_challenge_method !== "S256" || !/^[A-Za-z0-9_-]{43,128}$/.test(fields.code_challenge ?? "")) {
    return back(redirect, { error: "invalid_request", error_description: "PKCE S256 is required", state });
  }

  const step = req.method === "GET" ? "" : fields.step;
  if (step === "deny") return back(redirect, { error: "access_denied", state });
  if (step === "send") {
    let email: string;
    try {
      email = signIn.cleanEmail(fields.email);
      await signIn.sendCode(email);
    } catch (e: any) {
      return page(fields, client.name, "email", sentence(e?.message ?? "That didn't work. Try again."));
    }
    return page({ ...fields, email }, client.name, "code");
  }
  if (step === "allow") {
    let account: string;
    try {
      account = await signIn.checkCode(signIn.cleanEmail(fields.email), fields.code ?? "");
    } catch (e: any) {
      return page(fields, client.name, "code", sentence(e?.message ?? "That code isn't right."));
    }
    if (env.ASSISTANTS_OPEN !== "1" && !(await isDeveloper(env, account))) {
      return page(fields, client.name, "email", DEVELOPERS_ONLY);
    }
    const code = signIn.token();
    await env.DB.prepare(
      `INSERT INTO assistant_codes (code_hash, account_id, client_id, client_name, redirect_uri, challenge, expires)
       VALUES (?, ?, ?, ?, ?, ?, ?)`,
    )
      .bind(await signIn.sha256(code), account, client.id, client.name, redirect, fields.code_challenge, Date.now() + CODE_MS)
      .run();
    return back(redirect, { code, state, iss: origin(env) });
  }
  return page(fields, client.name, "email");
}

/** An error message from index.ts as a sentence for the page. */
function sentence(text: string): string {
  const s = text.charAt(0).toUpperCase() + text.slice(1);
  return /[.!?]$/.test(s) ? s : `${s}.`;
}

/** PKCE: whether `verifier` hashes to `challenge`. */
async function pkceMatches(verifier: string, challenge: string): Promise<boolean> {
  if (!/^[A-Za-z0-9._~-]{43,128}$/.test(verifier)) return false;
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier)));
  const encoded = btoa(String.fromCharCode(...hash)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  return encoded === challenge;
}

/** A fresh access and refresh token for a grant, saved by their hashes. */
async function issue(env: AssistantsEnv, signIn: SignIn, grant: string): Promise<Response> {
  const now = Date.now();
  const access = signIn.token();
  const refresh = signIn.token();
  const insert = "INSERT INTO assistant_tokens (token_hash, grant_id, kind, expires) VALUES (?, ?, ?, ?)";
  await env.DB.batch([
    env.DB.prepare(insert).bind(await signIn.sha256(access), grant, "access", now + ACCESS_MS),
    env.DB.prepare(insert).bind(await signIn.sha256(refresh), grant, "refresh", now + REFRESH_MS),
  ]);
  return json({ access_token: access, token_type: "Bearer", expires_in: ACCESS_MS / 1000, refresh_token: refresh, scope: SCOPE });
}

// POST /oauth/token
async function tokenRequest(req: Request, env: AssistantsEnv, signIn: SignIn): Promise<Response> {
  const fields: Record<string, string> = {};
  const type = req.headers.get("content-type") ?? "";
  try {
    if (type.includes("application/json")) {
      for (const [k, v] of Object.entries((await req.json()) as any)) fields[k] = String(v);
    } else {
      for (const [k, v] of await req.formData()) if (typeof v === "string") fields[k] = v;
    }
  } catch {
    return json({ error: "invalid_request" }, 400);
  }
  const refused = (error: string, description?: string) => json({ error, error_description: description }, 400);
  const now = Date.now();

  if (fields.grant_type === "authorization_code") {
    const hash = await signIn.sha256(fields.code ?? "");
    const row = await env.DB.prepare("SELECT * FROM assistant_codes WHERE code_hash = ?").bind(hash).first();
    // Used once, right or wrong.
    if (row) await env.DB.prepare("DELETE FROM assistant_codes WHERE code_hash = ?").bind(hash).run();
    if (!row || row.expires < now) return refused("invalid_grant", "the code has expired");
    if (row.client_id !== fields.client_id || row.redirect_uri !== fields.redirect_uri) return refused("invalid_grant");
    if (!(await pkceMatches(fields.code_verifier ?? "", row.challenge))) return refused("invalid_grant", "PKCE check failed");
    const grant = crypto.randomUUID();
    await env.DB.prepare(
      "INSERT INTO assistant_grants (id, account_id, client_id, client_name, created, last_used) VALUES (?, ?, ?, ?, ?, ?)",
    )
      .bind(grant, row.account_id, row.client_id, row.client_name, now, now)
      .run();
    return issue(env, signIn, grant);
  }

  if (fields.grant_type === "refresh_token") {
    const hash = await signIn.sha256(fields.refresh_token ?? "");
    const row = await env.DB.prepare(
      `SELECT t.grant_id, t.expires, g.client_id FROM assistant_tokens t JOIN assistant_grants g ON g.id = t.grant_id
        WHERE t.token_hash = ? AND t.kind = 'refresh'`,
    )
      .bind(hash)
      .first();
    if (!row || row.expires < now) return refused("invalid_grant");
    if (fields.client_id && fields.client_id !== row.client_id) return refused("invalid_grant");
    // Rotated: the old pair goes.
    await env.DB.prepare("DELETE FROM assistant_tokens WHERE grant_id = ?").bind(row.grant_id).run();
    return issue(env, signIn, row.grant_id);
  }
  return refused("unsupported_grant_type");
}

// --------------------------------------------------------------------- MCP

/** The account and switch behind a call's token; null if it isn't one. */
async function caller(req: Request, env: AssistantsEnv, signIn: SignIn): Promise<Caller | null> {
  const header = req.headers.get("authorization") ?? "";
  const given = header.startsWith("Bearer ") ? header.slice(7).trim() : "";
  if (!given) return null;
  // One query: the token, its grant, the account's switch and whether it's a developer's.
  const row = await env.DB.prepare(
    `SELECT g.id AS grant_id, g.account_id, g.client_name, g.last_used, s.value AS on_value, d.account_id AS developer
       FROM assistant_tokens t
       JOIN assistant_grants g ON g.id = t.grant_id
       LEFT JOIN settings s ON s.account_id = g.account_id AND s.key = 'assistants'
       LEFT JOIN developers d ON d.account_id = g.account_id
      WHERE t.token_hash = ? AND t.kind = 'access' AND t.expires > ?`,
  )
    .bind(await signIn.sha256(given), Date.now())
    .first();
  if (!row) return null;
  return {
    account: row.account_id,
    grant: row.grant_id,
    client: row.client_name,
    lastUsed: row.last_used,
    on: row.on_value === "1",
    developer: !!row.developer,
  };
}

function unauthorized(env: AssistantsEnv): Response {
  return json({ error: "invalid_token" }, 401, {
    "www-authenticate": `Bearer resource_metadata="${origin(env)}/.well-known/oauth-protected-resource", scope="${SCOPE}"`,
  });
}

// POST /mcp
async function mcp(req: Request, env: AssistantsEnv, signIn: SignIn): Promise<Response> {
  const who = await caller(req, env, signIn);
  if (!who) return unauthorized(env);
  if (Number(req.headers.get("content-length") ?? 0) > MAX_MCP_BODY) return json({ error: "too large" }, 413);
  let message: any;
  try {
    message = await req.json();
  } catch {
    return json({ jsonrpc: "2.0", id: null, error: { code: -32700, message: "Not JSON" } });
  }
  if (!message || typeof message !== "object" || Array.isArray(message)) {
    return json({ jsonrpc: "2.0", id: null, error: { code: -32600, message: "Send one message" } });
  }
  // A notification, or an answer to something we asked (we ask nothing).
  if (message.id === undefined || message.id === null || typeof message.method !== "string") {
    return new Response(null, { status: 202 });
  }
  if (Date.now() - who.lastUsed > USED_EVERY_MS) {
    await env.DB.prepare("UPDATE assistant_grants SET last_used = ? WHERE id = ?").bind(Date.now(), who.grant).run();
  }
  const answer = await answerMessage(message, env, who);
  return json({ jsonrpc: "2.0", id: message.id, ...answer });
}

/** One message's `result` or `error`, as the desktop's `answer` gives them. */
async function answerMessage(message: any, env: AssistantsEnv, who: Caller): Promise<Record<string, unknown>> {
  const failed = (code: number, text: string) => ({ error: { code, message: text } });
  const params = message.params ?? {};
  switch (message.method) {
    case "initialize": {
      const asked = String(params.protocolVersion ?? "");
      return {
        result: {
          protocolVersion: desc.versions.includes(asked) ? asked : desc.versions[0],
          capabilities: { tools: {}, resources: {} },
          serverInfo: { name: "tonearm", title: "Tonearm", version: "cloud" },
          instructions: `${desc.instructions} To play on another of the user's devices, such as their phone, use list_devices then play_on.`,
        },
      };
    }
    case "ping":
      return { result: {} };
    case "tools/list":
      return { result: { tools: TOOLS } };
    case "resources/list":
      return { result: { resources: [{ uri: desc.card_page, name: "Tonearm card", mimeType: desc.card_type }] } };
    case "resources/templates/list":
      return { result: { resourceTemplates: [] } };
    case "resources/read":
      if (params.uri !== desc.card_page) return failed(-32002, "No such resource");
      return {
        result: {
          contents: [
            {
              uri: desc.card_page,
              mimeType: desc.card_type,
              text: CARD_HTML,
              _meta: { ui: { csp: { resourceDomains: desc.cover_hosts }, prefersBorder: false } },
            },
          ],
        },
      };
    case "tools/call": {
      const name = String(params.name ?? "");
      if (!TOOL_NAMES.has(name)) return failed(-32602, "No such tool");
      const text = await callTool(env, who, name, params.arguments ?? {});
      const result: Record<string, unknown> = { content: [{ type: "text", text: text.text }], isError: text.wrong };
      // The player card polls, so the cloud never sends one.
      if (text.card && (text.card as any).kind !== "player") result._meta = { [desc.card_key]: text.card };
      return { result };
    }
    default:
      return failed(-32601, "Method not found");
  }
}

/** Carries out a tool through the account's hub. */
async function callTool(env: AssistantsEnv, who: Caller, tool: string, args: unknown): Promise<{ text: string; wrong: boolean; card?: unknown }> {
  if (!who.on) return { text: OFF, wrong: true };
  if (env.ASSISTANTS_OPEN !== "1" && !who.developer) {
    return { text: DEVELOPERS_ONLY, wrong: true };
  }
  if (env.ASSISTANT && !(await env.ASSISTANT.limit({ key: who.account })).success) {
    return { text: "Too many calls. Wait a minute, then try again.", wrong: true };
  }
  const hub = env.CONNECT.get(env.CONNECT.idFromName(who.account));
  const res = await hub.fetch(
    new Request("https://connect/assistant", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ tool, arguments: args && typeof args === "object" ? args : {}, client: who.client }),
    }),
  );
  const answer: any = await res.json().catch(() => ({}));
  if (typeof answer.ok === "string") return { text: answer.ok, wrong: false, card: answer.card ?? null };
  return { text: String(answer.error ?? "Tonearm didn't answer."), wrong: true };
}

// ------------------------------------------------- the apps' own list

// GET /v1/assistants (signed in): the account's connected assistants.
export async function list(env: AssistantsEnv, account: string): Promise<Response> {
  const { results } = await env.DB.prepare(
    "SELECT id, client_name AS name, created, last_used FROM assistant_grants WHERE account_id = ? ORDER BY created",
  )
    .bind(account)
    .all();
  return json({ assistants: results });
}

// DELETE /v1/assistants/<id> (signed in): Disconnect. Its tokens go with it.
export async function disconnect(env: AssistantsEnv, account: string, id: string): Promise<Response> {
  await env.DB.batch([
    env.DB.prepare("DELETE FROM assistant_tokens WHERE grant_id IN (SELECT id FROM assistant_grants WHERE id = ? AND account_id = ?)").bind(id, account),
    env.DB.prepare("DELETE FROM assistant_grants WHERE id = ? AND account_id = ?").bind(id, account),
  ]);
  return json({ ok: true });
}
