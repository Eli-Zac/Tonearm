// Tonearm Connect: one Durable Object per account (ConnectHub, named by the
// account id) that knows which of the account's devices are online and what
// each one is playing, and passes commands, moves and states between them.
// Devices play on their own, several at once if wanted: only a move stops
// one. It keeps only each online device's last state and any move under
// way. Plan: docs/tonearm-connect.md.

// The Workers runtime module; its types aren't installed in this folder.
// @ts-ignore
import { DurableObject } from "cloudflare:workers";
import { recordActivity } from "./friends";

/**
 * A song as the apps pass songs about (`party::song_json`), trimmed for
 * friends to see. The artists' and album's pages go along, so the song's menu
 * links them on the friend's device too.
 */
function friendSong(song: any): Record<string, unknown> {
  const text = (value: unknown, most: number) => (typeof value === "string" ? value.slice(0, most) : "");
  const names: unknown[] = Array.isArray(song?.artists) ? song.artists.slice(0, 10) : [];
  const ids: unknown[] = Array.isArray(song?.artist_ids) ? song.artist_ids : [];
  const album = { name: text(song?.album?.name, 200), id: text(song?.album?.id, 64) };
  return {
    video_id: text(song?.video_id, 32),
    title: text(song?.title, 200),
    artists: names.map((name) => text(name, 100)),
    artist_ids: names.map((_, i) => text(ids[i], 64)),
    album: album.name && album.id ? album : null,
    art: text(song?.art, 1000),
    duration: text(song?.duration, 16),
    explicit: song?.explicit === true,
  };
}

const MAX_MESSAGE = 64 * 1024;
const MESSAGES_PER_10S = 50;
const TRANSFER_MS = 10_000; // each step of a move gets this long
// Devices ping every 10 s. A phone put away can freeze or lose the network
// without closing its socket, which then looks open for a long time; a
// socket silent this long is taken as gone.
const SILENT_MS = 35_000;
// How often, while any device is connected, the hub looks for silent ones.
const SWEEP_MS = 30_000;
// A device this quiet (a ping missed, and more) isn't waited on to hand a
// move off: the move takes over from its last state at once.
const QUIET_MS = 20_000;

const COMMANDS = new Set(["play", "pause", "next", "previous", "seek", "volume", "shuffle", "repeat", "play_item", "add", "remove", "move", "switch_version", "end_preview"]);

// AI assistants through the cloud (docs/assistants-cloud.md). A device's
// answer to a call may be as long as the local server takes one.
const MAX_REPLY = 1024 * 1024;
// How long a call waits for the device, as the local server does.
const ASSISTANT_WAIT_MS = 120_000;
// How long a computer gets to say which Cast devices it sees.
const CASTS_WAIT_MS = 4_000;
// How long a command to the phone waits for its state to say it's done.
const PHONE_WAIT_MS = 3_000;
const MOST_QUEUED = 50;
/** The most songs waiting for Enhanced vocals at once. */
const MOST_WANTED = 20;
const SONG_ID = /^[A-Za-z0-9_-]{11}$/;
const NOT_OPEN = "Tonearm isn't open. Ask the user to open it, then try again.";
const NO_ANSWER = "Tonearm didn't answer.";
/** Who asked for a move an assistant started: no device, so told nothing. */
const ASSISTANT = "assistant";

/** A tool call through the cloud: what it answers with. */
interface AssistantAnswer {
  ok?: string;
  error?: string;
  card?: unknown;
}

const TIMEOUT = "the other device didn't start playing in time";
const OFFLINE = "the other device went offline";

/** What a socket says about its device, kept with the socket. */
interface Info {
  id: string;
  name: string;
  kind: string;
  model: string;
  version: string;
  can_play: boolean;
  /**
   * A computer's lossless library, for the account's other devices to play
   * from on the home network: its address there and the key it asks for.
   */
  library?: { url: string; key: string; count: number };
  /** When the hub last heard from the socket, other than a ping. */
  seen?: number;
  /**
   * The AI assistant calls it runs through the cloud: "full" (every tool,
   * the desktop) or "basic" (the basic controls as commands, the phone).
   */
  assistant?: string;
  /** A computer that makes Enhanced vocals (docs/tonearm-lab.md). */
  enhances?: boolean;
  /** Dropped by the hub for being silent; no longer counts as online. */
  dropped?: boolean;
}

/** A Cast device, and the computer that sees it. */
interface CastSpot {
  name: string;
  kind: string;
  by: Info;
}

interface Transfer {
  from: string;
  to: string;
  by: string;
  stage: "giving" | "taking";
  started: number;
  /** When the current stage gives up. */
  deadline: number;
}

/** A device's latest state and when the hub got it. */
interface Kept {
  state: unknown;
  at: number;
}

/** A song a device wants Enhanced vocals of, kept until a computer has made them. */
interface Wanted {
  id: string;
  song: any;
  /** The devices that asked. */
  by: string[];
  /** The computer it was handed to. */
  to?: string;
}

/** The account's seat in a Party, as the hub keeps it. */
interface Seat {
  code: string;
  name: string;
  member_id: string;
  token: string;
  host: boolean;
  /** The device that plays the Party (the host's), or the one that joined. */
  device: string;
}

/** A seat from a device, its fields checked and cut to size. Null if it isn't one. */
function cleanSeat(v: any): Seat | null {
  if (!v || typeof v !== "object") return null;
  const text = (x: unknown, max: number) => (typeof x === "string" ? x.slice(0, max) : "");
  const seat: Seat = {
    code: text(v.code, 16),
    name: text(v.name, 100),
    member_id: text(v.member_id, 64),
    token: text(v.token, 200),
    host: v.host === true,
    device: text(v.device, 64),
  };
  return seat.code && seat.token ? seat : null;
}

const reply = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" },
  });

export class ConnectHub extends DurableObject {
  // Set by the runtime.
  declare ctx: any;
  declare env: any;
  /** Messages each socket sent lately, for the rate limit. Lost on hibernation, which is fine. */
  private sent = new Map<any, number[]>();
  /**
   * Assistant calls waiting on a device, by call id. An open call keeps the
   * hub awake, so these aren't lost to hibernation.
   */
  private calls = new Map<string, { device: string; done: (answer: AssistantAnswer) => void }>();
  /** Commands from an assistant waiting for the phone's next state, by device. */
  private stateWaits = new Map<string, Array<() => void>>();
  /** An assistant's move under way, waiting to hear how it ended (null: done). */
  private assistantMove: ((failed: string | null) => void) | null = null;

  constructor(ctx: any, env: any) {
    super(ctx, env);
    // Keep-alive pings are answered without waking the hub.
    this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  private send(ws: any, message: unknown) {
    try {
      ws.send(JSON.stringify({ ...(message as object), now: Date.now() }));
    } catch {}
  }

  /** The account's sockets (or one device's), leaving out those dropped for silence. */
  private sockets(id?: string): any[] {
    const all: any[] = id === undefined ? this.ctx.getWebSockets() : this.ctx.getWebSockets(id);
    return all.filter((ws) => !(ws.deserializeAttachment() as Info | null)?.dropped);
  }

  private broadcast(message: unknown, except?: any) {
    for (const ws of this.sockets()) if (ws !== except) this.send(ws, message);
  }

  private toDevice(id: string, message: unknown) {
    for (const ws of this.sockets(id)) this.send(ws, message);
  }

  /** When the hub last heard anything from a socket: a message, or a ping it answered for itself. */
  private lastHeard(ws: any): number {
    const info: Info | null = ws.deserializeAttachment();
    let pinged = 0;
    try {
      pinged = this.ctx.getWebSocketAutoResponseTimestamp(ws)?.getTime() ?? 0;
    } catch {}
    return Math.max(pinged, info?.seen ?? 0);
  }

  /** How long since the hub last heard from device `id`, by its liveliest socket. */
  private quietFor(id: string, now: number): number {
    const heard = this.sockets(id).map((ws) => this.lastHeard(ws));
    return heard.length ? now - Math.max(...heard) : Infinity;
  }

  /** Sets the alarm for the next move deadline or sweep, whichever is sooner, unless one is already due by then. */
  private async armAlarm() {
    const storage = this.ctx.storage;
    const transfer: Transfer | undefined = await storage.get("transfer");
    const times: number[] = [];
    if (transfer) times.push(transfer.deadline);
    if (this.sockets().length) times.push(Date.now() + SWEEP_MS);
    if (!times.length) return;
    const next = Math.min(...times);
    const set: number | null = await storage.getAlarm();
    if (set === null || set > next || set <= Date.now()) await storage.setAlarm(next);
  }

  /** The online devices, once each (the newest socket of a device wins), by name. `skip` leaves sockets out. */
  private devices(skip?: (ws: any) => boolean): Info[] {
    const byId = new Map<string, Info>();
    for (const ws of this.sockets()) {
      if (skip?.(ws)) continue;
      const info: Info | null = ws.deserializeAttachment();
      // Its newest connection speaks for it, not one that died without closing.
      if (info && (info.seen ?? 0) >= (byId.get(info.id)?.seen ?? 0)) byId.set(info.id, info);
    }
    return [...byId.values()].sort((a, b) => a.name.localeCompare(b.name));
  }

  private isOnline(id: string, skip?: (ws: any) => boolean): boolean {
    return this.devices(skip).some((d) => d.id === id);
  }

  /** Every online device's latest state, by device id. */
  private async states(): Promise<Record<string, Kept>> {
    const map: Map<string, Kept> = await this.ctx.storage.list({ prefix: "state:" });
    const out: Record<string, Kept> = {};
    for (const [key, kept] of map) out[key.slice("state:".length)] = kept;
    return out;
  }

  /** Whether a paused device says again what is kept of it, as each does every 15 s: not written again. */
  private async repeated(id: string, state: any): Promise<boolean> {
    if (state.playing === true) return false;
    const kept: Kept | undefined = await this.ctx.storage.get(`state:${id}`);
    const timeless = (s: any) => JSON.stringify({ ...s, at: 0, at_srv: 0 });
    return !!kept && timeless(kept.state) === timeless(state);
  }

  private broadcastDevices(skip?: (ws: any) => boolean) {
    const message = { type: "devices", devices: this.devices(skip) };
    for (const ws of this.sockets()) if (!skip?.(ws)) this.send(ws, message);
  }

  /** Hands each song waiting for Enhanced vocals to one computer online that makes them. */
  private async handWanted(skip?: (ws: any) => boolean) {
    const wanted = (await this.ctx.storage.get<Wanted[]>("wanted")) ?? [];
    const able = this.devices(skip).filter((d) => d.enhances);
    if (!able.length) return;
    let handed = false;
    for (const song of wanted) {
      if (able.some((d) => d.id === song.to)) continue;
      const busy = (d: Info) => wanted.filter((other) => other.to === d.id).length;
      const to = able.reduce((least, d) => (busy(d) < busy(least) ? d : least)).id;
      song.to = to;
      this.toDevice(to, { type: "enhance", song: song.song });
      handed = true;
    }
    if (handed) await this.ctx.storage.put("wanted", wanted);
  }

  /** A device is gone: forget what it played, and tell the others. */
  private async forget(id: string, skip?: (ws: any) => boolean) {
    await this.ctx.storage.delete(`state:${id}`);
    // It was making Tonearm Mixes: the others stop waiting on it.
    const dj = await this.ctx.storage.get<{ from: string }>("dj");
    if (dj?.from === id) {
      await this.ctx.storage.delete("dj");
      for (const ws of this.sockets()) if (!skip?.(ws)) this.send(ws, { type: "dj", making: null });
    }
    // The account's last device went: stealth mode ends with it.
    if (this.devices(skip).length === 0) await this.ctx.storage.delete("stealth");
    const message = { type: "state", from: id, state: null, state_at: Date.now() };
    for (const ws of this.sockets()) if (!skip?.(ws)) this.send(ws, message);
    await this.activityChanged();
    await this.handWanted(skip);
  }

  /**
   * What the account plays, for its friends (docs/friends.md): the song of
   * the device that started playing last, as `connect::active` picks it.
   * Written and passed on only when the song or play/pause changes.
   */
  private async activityChanged() {
    const storage = this.ctx.storage;
    const account: string | undefined = await storage.get("account");
    if (!account) return;
    let best: any = null;
    for (const kept of Object.values(await this.states())) {
      const state: any = kept.state;
      if (!state?.song?.video_id) continue;
      if (!best || (state.since ?? 0) >= (best.since ?? 0)) best = state;
    }
    const playing = best?.playing === true;
    const key = best ? `${best.song.video_id}|${playing}` : "";
    if (key === ((await storage.get("activity")) ?? "")) return;
    await storage.put("activity", key);
    const song = best ? { ...friendSong(best.song), duration_ms: typeof best.duration_ms === "number" ? best.duration_ms : null } : null;
    const work = recordActivity(this.env, account, song ? { song, playing } : null).catch((e) =>
      console.error("recording activity failed:", e),
    );
    this.ctx.waitUntil?.(work);
  }

  /**
   * A move from a device that has gone quiet: the device moved to takes over
   * from what the quiet one last said it played (the song, the songs after
   * it and the place), as it can't hand off its queue itself. False when it
   * left no state to go on.
   */
  private async takeOverFromState(transfer: Transfer, now: number): Promise<boolean> {
    const storage = this.ctx.storage;
    const kept: Kept | undefined = await storage.get(`state:${transfer.from}`);
    const state: any = kept?.state;
    if (!state || typeof state !== "object" || !state.song) return false;
    if (!this.isOnline(transfer.to)) return false;
    transfer.stage = "taking";
    transfer.deadline = now + TRANSFER_MS;
    await storage.put("transfer", transfer);
    const fromName = this.devices().find((d) => d.id === transfer.from)?.name ?? "";
    this.toDevice(transfer.to, {
      type: "take_over",
      from: transfer.from,
      from_name: fromName,
      session: null,
      state,
      playing: state.playing === true,
      position_ms: typeof state.position_ms === "number" ? state.position_ms : 0,
      at_srv: typeof state.at_srv === "number" ? state.at_srv : null,
    });
    return true;
  }

  /** Drops a device the hub can no longer hear: closes its sockets, forgets what it played, and tells the others. */
  private async dropSilent(id: string) {
    for (const call of [...this.calls.values()]) if (call.device === id) call.done({ error: NO_ANSWER });
    for (const ws of this.sockets(id)) {
      const info: Info | null = ws.deserializeAttachment();
      if (info) ws.serializeAttachment({ ...info, dropped: true });
      try {
        ws.close(4002, "silent");
      } catch {}
    }
    await this.forget(id);
    this.broadcastDevices();
  }

  /**
   * Starts moving what plays on `from` to `to`, for `by` (a device, or
   * ASSISTANT): the reason it can't, or null once it has begun.
   */
  private async startTransfer(from: string, to: string, by: string): Promise<string | null> {
    const storage = this.ctx.storage;
    const now = Date.now();
    if (await storage.get("transfer")) return "a move is already under way";
    const kept: Kept | undefined = await storage.get(`state:${from}`);
    if (!this.isOnline(from) || !kept) return "nothing is playing there";
    const target = this.devices().find((d) => d.id === to);
    if (!target || !target.can_play) return "that device can't play";
    if (to === from) return "it is already playing there";
    const transfer: Transfer = { from, to, by, stage: "giving", started: now, deadline: now + TRANSFER_MS };
    await storage.put("transfer", transfer);
    // The new device gets the song while the old one hands off.
    const song: unknown = (kept.state as any)?.song?.video_id;
    if (typeof song === "string" && SONG_ID.test(song)) this.toDevice(to, { type: "get_ready", video_id: song });
    // Gone quiet, as a phone put away does: it can't hand off, so the
    // move takes over from what it last played.
    if (this.quietFor(from, now) > QUIET_MS && (await this.takeOverFromState(transfer, now))) {
      await this.dropSilent(from);
      await this.armAlarm();
      return null;
    }
    await this.armAlarm();
    this.toDevice(from, { type: "give_up", to, to_name: target.name });
    return null;
  }

  /** Gives up a move: the device that was giving up carries on, and whoever asked is told why. */
  private async failTransfer(reason: string) {
    const transfer: Transfer | undefined = await this.ctx.storage.get("transfer");
    if (!transfer) return;
    await this.ctx.storage.delete("transfer");
    this.endAssistantMove(reason);
    this.toDevice(transfer.from, { type: "carry_on" });
    this.toDevice(transfer.by, { type: "error", error: reason });
    if (transfer.stage === "taking") this.toDevice(transfer.to, { type: "take_over_cancelled" });
  }

  async fetch(req: Request): Promise<Response> {
    const url = new URL(req.url);

    // From the admin dashboard: how many of the account's devices are connected.
    if (url.pathname === "/online" && req.method === "GET") {
      const ids = new Set(this.sockets().map((ws) => this.ctx.getTags(ws)[0]));
      return reply({ devices: ids.size });
    }

    // From assistants.ts: an AI assistant's tool call, for a device to run.
    if (url.pathname === "/assistant" && req.method === "POST") {
      const input: any = await req.json();
      const tool = String(input?.tool ?? "");
      const args = input?.arguments && typeof input.arguments === "object" ? input.arguments : {};
      const client = String(input?.client ?? "").slice(0, 60) || "AI assistant";
      return reply(await this.assistantCall(tool, args, client));
    }

    // From friends.ts: a message for every device of this account.
    if (url.pathname === "/push" && req.method === "POST") {
      const message: any = await req.json();
      if (message && typeof message === "object") this.broadcast(message);
      return reply({ ok: true });
    }

    // A device was removed or signed out: close its sockets.
    if (url.pathname === "/drop" && req.method === "POST") {
      const input: any = await req.json();
      const id = String(input?.device_id ?? "");
      if (!id) return reply({ error: "no device" }, 400);
      const gone = (ws: any) => this.ctx.getTags(ws).includes(id);
      for (const ws of this.ctx.getWebSockets(id)) {
        this.send(ws, { type: "removed" });
        try {
          ws.close(4001, "removed");
        } catch {}
      }
      const transfer: Transfer | undefined = await this.ctx.storage.get("transfer");
      if (transfer && (transfer.from === id || transfer.to === id)) await this.failTransfer(OFFLINE);
      await this.forget(id, gone);
      this.broadcastDevices(gone);
      return reply({ ok: true });
    }

    if (url.pathname === "/live") {
      if (req.headers.get("upgrade")?.toLowerCase() !== "websocket") return reply({ error: "WebSocket only" }, 426);
      // Set by the Worker from the account's own device row, never by the client.
      const id = req.headers.get("x-device-id") ?? "";
      if (!id) return reply({ error: "not signed in" }, 401);
      // The hub is named by its account; it keeps the id to tell friends what it plays.
      const account = req.headers.get("x-account-id");
      if (account && !(await this.ctx.storage.get("account"))) await this.ctx.storage.put("account", account);
      const text = (name: string) => {
        try {
          return decodeURIComponent(req.headers.get(name) ?? "");
        } catch {
          return "";
        }
      };
      const info: Info = {
        id,
        name: text("x-device-name") || "Device",
        kind: text("x-device-kind") || "computer",
        model: text("x-device-model"),
        version: "",
        can_play: true,
      };
      const pair = new WebSocketPair();
      const [client, server] = Object.values(pair) as any[];
      this.ctx.acceptWebSocket(server, [id]);
      server.serializeAttachment({ ...info, seen: Date.now() });
      const party = (await this.ctx.storage.get("party")) ?? null;
      const stealth = (await this.ctx.storage.get("stealth")) === true;
      const dj = await this.ctx.storage.get<{ part: number; done: number; of: number }>("dj");
      const making = dj ? { part: dj.part, done: dj.done, of: dj.of } : null;
      this.send(server, { type: "welcome", you: id, devices: this.devices(), states: await this.states(), party, stealth, dj: making });
      this.broadcastDevices();
      await this.armAlarm();
      return new Response(null, { status: 101, webSocket: client } as any);
    }

    return reply({ error: "not found" }, 404);
  }

  /**
   * The online device of `kind` an assistant's call goes to: the one playing,
   * else the one heard from last. Null for none.
   */
  private async assistantDevice(kind: string): Promise<Info | null> {
    const now = Date.now();
    const able = this.devices().filter((d) => d.assistant === kind);
    if (!able.length) return null;
    const states = await this.states();
    const playing = able.find((d) => (states[d.id]?.state as any)?.playing === true);
    if (playing) return playing;
    return able.sort((a, b) => this.quietFor(a.id, now) - this.quietFor(b.id, now))[0];
  }

  /** Carries out an assistant's tool call on the best device for it. */
  private async assistantCall(tool: string, args: any, client: string): Promise<AssistantAnswer> {
    // The hub's own tools: the account's devices, which only it sees.
    if (tool === "list_devices") return this.listDevices();
    if (tool === "play_on") return this.playOn(String(args.device ?? ""));
    const computer = await this.assistantDevice("full");
    if (computer) return this.callDevice(computer.id, tool, args);
    const phone = await this.assistantDevice("basic");
    if (phone) return this.phoneCall(phone, tool, args, client);
    return { error: NOT_OPEN };
  }

  /** The device whose music an assistant means: the one playing, else the one paused last. */
  private async playingDevice(): Promise<Info | null> {
    const states = await this.states();
    const withSong = this.devices().filter((d) => (states[d.id]?.state as any)?.song);
    const playing = withSong.find((d) => (states[d.id].state as any).playing === true);
    return playing ?? withSong.sort((a, b) => states[b.id].at - states[a.id].at)[0] ?? null;
  }

  /**
   * The Cast devices each computer online sees, `first`'s before the others',
   * and what each computer casts to now. A Tonearm too old to say has none.
   */
  private async casts(first?: string): Promise<{ spots: CastSpot[]; casting: Map<string, string> }> {
    const computers = this.devices().filter((d) => d.assistant === "full");
    computers.sort((a, b) => Number(b.id === first) - Number(a.id === first));
    const answers = await Promise.all(computers.map((d) => this.callDevice(d.id, "cast_devices", {}, CASTS_WAIT_MS)));
    const spots: CastSpot[] = [];
    const casting = new Map<string, string>();
    answers.forEach((answer, i) => {
      let said: any = null;
      try {
        said = JSON.parse(answer.ok ?? "null");
      } catch {}
      if (typeof said?.casting === "string") casting.set(computers[i].id, said.casting);
      for (const spot of Array.isArray(said?.devices) ? said.devices : []) {
        const name = String(spot?.name ?? "");
        if (name && !spots.some((s) => s.name === name)) spots.push({ name, kind: String(spot?.kind ?? ""), by: computers[i] });
      }
    });
    return { spots, casting };
  }

  /** list_devices: the account's devices online and what each plays, then the Cast devices. */
  private async listDevices(): Promise<AssistantAnswer> {
    const devices = this.devices();
    if (!devices.length) return { error: NOT_OPEN };
    const [states, { spots, casting }] = await Promise.all([this.states(), this.casts()]);
    const lines = devices.map((d) => {
      const state: any = states[d.id]?.state;
      const song = state?.song;
      const what = !song
        ? d.can_play ? "nothing playing" : "can't play"
        : `${state.playing === true ? "playing" : "paused on"} ${song.title}${song.subtitle ? ` by ${song.subtitle}` : ""}`;
      return `- ${d.name} (${d.kind || "device"}): ${what}${casting.has(d.id) ? `, on ${casting.get(d.id)}` : ""}`;
    });
    const used = new Set(casting.values());
    for (const spot of spots) lines.push(`- ${spot.name} (Cast ${spot.kind}): ${used.has(spot.name) ? "in use by Tonearm" : "ready"}`);
    return { ok: `Devices online:\n${lines.join("\n")}` };
  }

  /** The device that can play, or Cast device, whose name best matches `asked`, or why none does. */
  private deviceNamed(asked: string, spots: CastSpot[]): Info | CastSpot | string {
    const able: Array<Info | CastSpot> = [...this.devices().filter((d) => d.can_play), ...spots];
    const names = able.map((d) => d.name).join(", ");
    const fold = (s: string) => s.toLowerCase().replace(/[’']/g, "").trim();
    const want = fold(asked);
    if (!want) return `Name a device: ${names}.`;
    const exact = able.filter((d) => fold(d.name) === want);
    const close = exact.length ? exact : able.filter((d) => fold(d.name).includes(want) || want.includes(fold(d.name)));
    // "Eli's phone": the only phone, when no name matches. A Cast device's
    // kind has to be all that was said: "kitchen speaker" never picks another
    // room's speaker because the kitchen's is off.
    const short = want.replace(/^(the|my) /, "");
    const found = close.length ? close : able.filter((d) => ("by" in d ? short === fold(d.kind) : d.kind && want.includes(d.kind)));
    if (found.length === 1) return found[0];
    if (!found.length) {
      const reach = this.devices().some((d) => d.assistant === "full") ? "" : " Cast speakers and TVs need Tonearm open on a computer on their network.";
      return `${asked} is offline, or not on the computer's network. Online: ${names || "none"}.${reach}`;
    }
    return `More than one device matches ${asked}: ${found.map((d) => d.name).join(", ")}.`;
  }

  /**
   * play_on: moves what's playing to another device, as the Devices panel
   * does. To a Cast device it goes by the computer that sees it.
   */
  private async playOn(asked: string): Promise<AssistantAnswer> {
    const from = await this.playingDevice();
    const { spots, casting } = await this.casts(from?.id);
    const target = this.deviceNamed(asked, spots);
    if (typeof target === "string") return { error: target };
    if (!from) return { error: "Nothing is playing to move." };
    const castTo = (computer: string, device: string | null) => this.callDevice(computer, "cast_to", { device });
    const to = "by" in target ? target.by : target;
    if (from.id === to.id) {
      if ("by" in target) return castTo(to.id, target.name);
      return casting.has(to.id) ? castTo(to.id, null) : { ok: `Already playing on ${to.name}.` };
    }
    // Its own cast, idle meanwhile, would take the music.
    if (casting.has(to.id)) await castTo(to.id, null);
    const failed = await this.moveFor(from.id, to.id);
    if (failed) return { error: `${failed.charAt(0).toUpperCase()}${failed.slice(1)}.` };
    if (casting.has(from.id)) await castTo(from.id, null);
    if ("by" in target) return castTo(to.id, target.name);
    return { ok: `Moved from ${from.name} to ${to.name}.` };
  }

  /** Moves what `from` plays to `to` for an assistant. Why it failed, or null. */
  private async moveFor(from: string, to: string): Promise<string | null> {
    if (this.assistantMove) return "a move is already under way";
    const ended = new Promise<string | null>((resolve) => {
      // The move gives up on its own after its two steps.
      const timer = setTimeout(() => this.endAssistantMove(TIMEOUT), 2 * TRANSFER_MS + 2_000);
      this.assistantMove = (failed) => {
        clearTimeout(timer);
        resolve(failed);
      };
    });
    const refused = await this.startTransfer(from, to, ASSISTANT);
    if (refused) this.endAssistantMove(refused);
    return ended;
  }

  /** Tells an assistant's move, if one waits, how it ended. */
  private endAssistantMove(failed: string | null) {
    const done = this.assistantMove;
    this.assistantMove = null;
    done?.(failed);
  }

  /** Sends a call down a device's socket and waits for its answer. */
  private callDevice(device: string, tool: string, args: any, wait = ASSISTANT_WAIT_MS): Promise<AssistantAnswer> {
    const id = crypto.randomUUID();
    return new Promise((resolve) => {
      const timer = setTimeout(() => finish({ error: NO_ANSWER }), wait);
      const finish = (answer: AssistantAnswer) => {
        clearTimeout(timer);
        this.calls.delete(id);
        resolve(answer);
      };
      this.calls.set(id, { device, done: finish });
      this.toDevice(device, { type: "assistant_call", id, tool, arguments: args });
    });
  }

  /** Waits up to PHONE_WAIT_MS for device `id` to send its state; true if it did. */
  private nextState(id: string): Promise<boolean> {
    return new Promise((resolve) => {
      const timer = setTimeout(() => resolve(false), PHONE_WAIT_MS);
      const list = this.stateWaits.get(id) ?? [];
      list.push(() => {
        clearTimeout(timer);
        resolve(true);
      });
      this.stateWaits.set(id, list);
    });
  }

  /** A command from an assistant, as another device would send it. */
  private assistantCommand(to: string, client: string, command: string, args: unknown) {
    this.toDevice(to, { type: "command", from: "assistant", from_name: client, command, args });
  }

  /**
   * The basic controls an assistant may use with only a phone online, sent
   * as the commands the phone takes from other devices
   * (docs/assistants-cloud.md, "Phone fallback").
   */
  private async phoneCall(phone: Info, tool: string, args: any, client: string): Promise<AssistantAnswer> {
    const kept: Kept | undefined = await this.ctx.storage.get(`state:${phone.id}`);
    const state: any = kept?.state ?? null;
    const sent = async (done: string): Promise<AssistantAnswer> =>
      (await this.nextState(phone.id)) ? { ok: done } : { ok: `Sent to ${phone.name}.` };

    if (tool === "control") {
      const action = String(args.action ?? "");
      if (!["play", "pause", "next", "previous"].includes(action)) return { error: "The action is play, pause, next or previous." };
      if (!state?.song) return { error: "Nothing is in the queue." };
      if (action === "play" && state.playing === true) return { ok: "Already playing." };
      if (action === "pause" && state.playing !== true) return { ok: "Already paused." };
      const waiting = sent("Done.");
      this.assistantCommand(phone.id, client, action, {});
      return waiting;
    }

    if (tool === "set_volume") {
      const percent = Number(args.percent);
      if (!Number.isFinite(percent)) return { error: "No percent given." };
      // A phone keeps its volume to itself, so its state has none.
      if (typeof state?.volume !== "number") return { error: "The device playing keeps its volume to itself." };
      const level = Math.min(Math.max(percent, 0), 100);
      const waiting = sent(`Volume at ${Math.round(level)}%.`);
      this.assistantCommand(phone.id, client, "volume", { level: level / 100 });
      return waiting;
    }

    if (tool === "add_to_queue") {
      const ids: string[] = (Array.isArray(args.ids) ? args.ids : []).map((id: unknown) => String(id).trim()).filter(Boolean);
      if (!ids.length) return { error: "No ids given." };
      if (ids.length > MOST_QUEUED) return { error: "At most 50 songs at a time." };
      if (args.mix === true) return { error: "Mixing in needs Tonearm on a Windows computer." };
      const wrong = ids.find((id) => !SONG_ID.test(id));
      if (wrong) return { error: `${wrong} isn't a song's id. Search for the song first.` };
      const next = args.next === true;
      // Each goes right after the song playing, so the last goes in first.
      const order = next ? [...ids].reverse() : ids;
      const waiting = sent(`Added ${ids.length} to the queue.`);
      for (const id of order) this.assistantCommand(phone.id, client, "add", { item: { video_id: id }, next });
      return waiting;
    }

    return {
      error: `This needs Tonearm open on a Windows computer. With only ${phone.name} online, Tonearm can play, pause, skip, change the volume and queue songs.`,
    };
  }

  async webSocketMessage(ws: any, raw: string | ArrayBuffer) {
    // An answer to an assistant's call may be as long as the local server
    // takes, and a queue handed over is long too. Neither is stored.
    const long = typeof raw === "string" && raw.length <= MAX_REPLY && /"type":"(assistant_reply|hand_off)"/.test(raw);
    if (typeof raw !== "string" || (raw.length > MAX_MESSAGE && !long)) {
      this.send(ws, { type: "error", error: "message too large" });
      return;
    }
    const now = Date.now();
    const times = (this.sent.get(ws) ?? []).filter((t) => now - t < 10_000);
    if (times.length >= MESSAGES_PER_10S) {
      this.send(ws, { type: "error", error: "slow down" });
      return;
    }
    times.push(now);
    this.sent.set(ws, times);
    // Heard from: noted now and then, as pings already show it's there.
    const heard: Info | null = ws.deserializeAttachment();
    if (heard?.dropped) return;
    if (heard && now - (heard.seen ?? 0) > 5_000) ws.serializeAttachment({ ...heard, seen: now });

    let message: any;
    try {
      message = JSON.parse(raw);
    } catch {
      this.send(ws, { type: "error", error: "send JSON" });
      return;
    }
    // A device finding its offset from this clock: the answer carries `now`
    // (see `send`) and echoes `t0`, so it can tell how long the trip took.
    if (message?.type === "time") {
      this.send(ws, { type: "time", t0: message.t0 });
      return;
    }
    const me: Info | null = ws.deserializeAttachment();
    if (!me) return;
    const type = String(message?.type ?? "");
    const storage = this.ctx.storage;

    switch (type) {
      case "hello": {
        const assistant = ["full", "basic"].includes(message.assistant) ? message.assistant : undefined;
        ws.serializeAttachment({
          ...me,
          version: String(message.version ?? "").slice(0, 40),
          can_play: message.can_play !== false,
          assistant,
        });
        this.broadcastDevices();
        return;
      }

      // A computer's lossless library on the home network (null: none),
      // passed on with the device list.
      case "library": {
        const lib = message.library;
        const url = String(lib?.url ?? "");
        const library =
          lib && /^http:\/\/[0-9a-f.:\[\]]+:\d{1,5}$/i.test(url)
            ? { url, key: String(lib.key ?? "").slice(0, 80), count: Math.max(0, Math.floor(Number(lib.count) || 0)) }
            : undefined;
        ws.serializeAttachment({ ...me, library });
        this.broadcastDevices();
        return;
      }

      // Whether this computer makes Enhanced vocals. Sent each time it
      // connects, so it hears again of the songs it still has to make.
      case "enhances": {
        ws.serializeAttachment({ ...me, enhances: message.on === true });
        this.broadcastDevices();
        if (message.on !== true) return;
        const wanted = (await storage.get<Wanted[]>("wanted")) ?? [];
        for (const song of wanted) if (song.to === me.id) this.send(ws, { type: "enhance", song: song.song });
        await this.handWanted();
        return;
      }

      // A song wanted with Enhanced vocals: kept until a computer that makes
      // them is online.
      case "enhance": {
        const id = String(message.song?.video_id ?? "");
        if (!SONG_ID.test(id)) {
          this.send(ws, { type: "error", error: "say which song" });
          return;
        }
        const wanted = (await storage.get<Wanted[]>("wanted")) ?? [];
        const asked = wanted.find((song) => song.id === id);
        if (asked) {
          asked.by = [...new Set([asked.by, me.id].flat())];
          await storage.put("wanted", wanted);
          return;
        }
        if (wanted.length >= MOST_WANTED) {
          this.send(ws, { type: "error", error: "too many songs are waiting for Enhanced vocals" });
          return;
        }
        await storage.put("wanted", [...wanted, { id, song: message.song, by: [me.id] }]);
        await this.handWanted();
        return;
      }

      // A computer is done with one: made, or why it can't be.
      case "enhanced": {
        const wanted = (await storage.get<Wanted[]>("wanted")) ?? [];
        const song = wanted.find((song) => song.id === message.id);
        if (!song) return;
        await storage.put("wanted", wanted.filter((other) => other !== song));
        const problem = String(message.problem ?? "").slice(0, 200);
        // One device's id alone in a list kept from before.
        for (const by of [song.by].flat()) this.toDevice(by, { type: "enhanced", id: song.id, title: String(song.song.title ?? ""), problem });
        return;
      }

      // The Party the account is in (null: none), so all its devices are in
      // it together: which one, the account's ticket for it, and the device
      // that plays it. Kept until a device changes it, for devices that
      // come online later.
      case "party": {
        const party = cleanSeat(message.party);
        if (message.party != null && !party) {
          this.send(ws, { type: "error", error: "that isn't a Party" });
          return;
        }
        if (party) await storage.put("party", party);
        else await storage.delete("party");
        this.broadcast({ type: "party", party }, ws);
        return;
      }

      // Stealth mode, for every device of the account at once: on or off.
      // Kept while any device is online (see `forget`), so it is always
      // off when the account's first device opens.
      case "stealth": {
        if (typeof message.on !== "boolean") {
          this.send(ws, { type: "error", error: "say on or off" });
          return;
        }
        if (message.on) await storage.put("stealth", true);
        else await storage.delete("stealth");
        this.broadcast({ type: "stealth", on: message.on }, ws);
        return;
      }

      // How the device making Tonearm Mixes is getting on (null: done),
      // so the account's other devices show the same card meanwhile.
      case "dj": {
        const m = message.making;
        const n = (v: unknown) => typeof v === "number" && Number.isFinite(v) && v >= 0 && v < 1e6;
        if (m === null || m === undefined) {
          await storage.delete("dj");
          this.broadcast({ type: "dj", making: null }, ws);
          return;
        }
        if (typeof m !== "object" || !n(m.part) || !n(m.done) || !n(m.of)) {
          this.send(ws, { type: "error", error: "say part, done and of" });
          return;
        }
        const making = { part: m.part, done: m.done, of: m.of };
        await storage.put("dj", { ...making, from: heard?.id ?? "" });
        this.broadcast({ type: "dj", making }, ws);
        return;
      }

      // What this device plays now (null: nothing). Other devices playing
      // carry on: only a move stops one.
      case "state": {
        const state = message.state ?? null;
        if (state === null) await storage.delete(`state:${me.id}`);
        else if (!(await this.repeated(me.id, state))) await storage.put(`state:${me.id}`, { state, at: now } as Kept);
        this.broadcast({ type: "state", from: me.id, state, state_at: now }, ws);
        // Commands from an assistant waiting to hear they were done.
        const waits = this.stateWaits.get(me.id);
        if (waits) {
          this.stateWaits.delete(me.id);
          for (const wake of waits) wake();
        }
        await this.activityChanged();
        // The device a move was waiting for has started: the move is done.
        const transfer: Transfer | undefined = await storage.get("transfer");
        if (transfer && transfer.stage === "taking" && me.id === transfer.to && state !== null) {
          await storage.delete("transfer");
          this.endAssistantMove(null);
          this.toDevice(transfer.from, { type: "released", to: me.id });
        }
        return;
      }

      case "command": {
        const target = String(message.to ?? "");
        if (!target) {
          this.send(ws, { type: "error", error: "say which device" });
          return;
        }
        if (!this.isOnline(target)) {
          this.send(ws, { type: "error", error: "that device is offline" });
          return;
        }
        if (target === me.id) {
          this.send(ws, { type: "error", error: "that is this device" });
          return;
        }
        const command = String(message.command ?? "");
        if (!COMMANDS.has(command)) {
          this.send(ws, { type: "error", error: `unknown command ${command}` });
          return;
        }
        this.toDevice(target, {
          type: "command",
          from: me.id,
          from_name: me.name,
          command,
          args: message.args ?? {},
        });
        return;
      }

      // Moves what `from` plays to `to`; `from` stops once `to` plays.
      case "transfer": {
        const refused = await this.startTransfer(String(message.from ?? ""), String(message.to ?? ""), me.id);
        if (refused) this.send(ws, { type: "error", error: refused });
        return;
      }

      // A device's answer to an assistant's call (see callDevice).
      case "assistant_reply": {
        const call = this.calls.get(String(message.id ?? ""));
        if (!call || call.device !== me.id) return;
        if (typeof message.ok === "string") call.done({ ok: message.ok, card: message.card ?? null });
        else call.done({ error: typeof message.error === "string" ? message.error : NO_ANSWER });
        return;
      }

      case "hand_off": {
        const transfer: Transfer | undefined = await storage.get("transfer");
        if (!transfer || transfer.stage !== "giving" || me.id !== transfer.from) {
          this.send(ws, { type: "error", error: "no move is waiting for this" });
          return;
        }
        transfer.stage = "taking";
        transfer.deadline = now + TRANSFER_MS;
        await storage.put("transfer", transfer);
        await this.armAlarm();
        this.toDevice(transfer.to, {
          type: "take_over",
          from: transfer.from,
          from_name: me.name,
          session: message.session,
          playing: message.playing,
          position_ms: message.position_ms,
          at_srv: message.at_srv,
        });
        return;
      }
    }
    this.send(ws, { type: "error", error: `unknown message ${type}` });
  }

  async webSocketClose(ws: any) {
    this.sent.delete(ws);
    const info: Info | null = ws.deserializeAttachment();
    // Calls waiting on a device that left end now, not after the wait.
    if (info && !this.isOnline(info.id, (s: any) => s === ws)) {
      for (const call of [...this.calls.values()]) if (call.device === info.id) call.done({ error: NO_ANSWER });
    }
    // Already dropped for silence, and forgotten then.
    if (!info || info.dropped) return;
    const left = (s: any) => s === ws;
    // A device with another socket open is still online.
    if (!this.isOnline(info.id, left)) {
      const transfer: Transfer | undefined = await this.ctx.storage.get("transfer");
      // Left while a move from it waited for its hand-off: the move takes
      // over from what it last played.
      const taken =
        transfer?.from === info.id && transfer.stage === "giving" && (await this.takeOverFromState(transfer, Date.now()));
      if (!taken && transfer && (transfer.from === info.id || transfer.to === info.id)) await this.failTransfer(OFFLINE);
      await this.forget(info.id, left);
    }
    this.broadcastDevices(left);
  }

  async webSocketError(ws: any) {
    await this.webSocketClose(ws);
  }

  async alarm() {
    const now = Date.now();
    const transfer: Transfer | undefined = await this.ctx.storage.get("transfer");
    if (transfer && now >= transfer.deadline) {
      // The device moved from never handed off: take over from what it
      // last played, and drop it, as it isn't answering.
      if (transfer.stage === "giving" && (await this.takeOverFromState(transfer, now))) await this.dropSilent(transfer.from);
      else await this.failTransfer(TIMEOUT);
    }
    // Devices whose every socket went silent without closing.
    const silent = new Set<string>();
    for (const ws of this.sockets()) {
      const info: Info | null = ws.deserializeAttachment();
      if (info && this.quietFor(info.id, now) > SILENT_MS) silent.add(info.id);
    }
    for (const id of silent) {
      const moving: Transfer | undefined = await this.ctx.storage.get("transfer");
      if (moving && (moving.from === id || moving.to === id)) await this.failTransfer(OFFLINE);
      await this.dropSilent(id);
    }
    await this.armAlarm();
  }
}
