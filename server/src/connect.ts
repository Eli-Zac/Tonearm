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

const COMMANDS = new Set(["play", "pause", "next", "previous", "seek", "volume", "shuffle", "repeat", "play_item", "add"]);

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
  /** Dropped by the hub for being silent; no longer counts as online. */
  dropped?: boolean;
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
      if (info) byId.set(info.id, info);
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

  private broadcastDevices(skip?: (ws: any) => boolean) {
    const message = { type: "devices", devices: this.devices(skip) };
    for (const ws of this.sockets()) if (!skip?.(ws)) this.send(ws, message);
  }

  /** A device is gone: forget what it played, and tell the others. */
  private async forget(id: string, skip?: (ws: any) => boolean) {
    await this.ctx.storage.delete(`state:${id}`);
    // It was making Tonearm DJ's mixes: the others stop waiting on it.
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
    const song = best
      ? {
          video_id: String(best.song.video_id).slice(0, 32),
          title: String(best.song.title ?? "").slice(0, 200),
          artists: (Array.isArray(best.song.artists) ? best.song.artists : []).slice(0, 10).map((a: unknown) => String(a).slice(0, 100)),
          art: String(best.song.art ?? "").slice(0, 1000),
          duration_ms: typeof best.duration_ms === "number" ? best.duration_ms : null,
        }
      : null;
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

  /** Gives up a move: the device that was giving up carries on, and whoever asked is told why. */
  private async failTransfer(reason: string) {
    const transfer: Transfer | undefined = await this.ctx.storage.get("transfer");
    if (!transfer) return;
    await this.ctx.storage.delete("transfer");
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

  async webSocketMessage(ws: any, raw: string | ArrayBuffer) {
    if (typeof raw !== "string" || raw.length > MAX_MESSAGE) {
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
        ws.serializeAttachment({
          ...me,
          version: String(message.version ?? "").slice(0, 40),
          can_play: message.can_play !== false,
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

      // How the device making Tonearm DJ's mixes is getting on (null: done),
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
        else await storage.put(`state:${me.id}`, { state, at: now } as Kept);
        this.broadcast({ type: "state", from: me.id, state, state_at: now }, ws);
        await this.activityChanged();
        // The device a move was waiting for has started: the move is done.
        const transfer: Transfer | undefined = await storage.get("transfer");
        if (transfer && transfer.stage === "taking" && me.id === transfer.to && state !== null) {
          await storage.delete("transfer");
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
        const from = String(message.from ?? "");
        const to = String(message.to ?? "");
        if (await storage.get("transfer")) {
          this.send(ws, { type: "error", error: "a move is already under way" });
          return;
        }
        if (!this.isOnline(from) || !(await storage.get(`state:${from}`))) {
          this.send(ws, { type: "error", error: "nothing is playing there" });
          return;
        }
        const target = this.devices().find((d) => d.id === to);
        if (!target || !target.can_play) {
          this.send(ws, { type: "error", error: "that device can't play" });
          return;
        }
        if (to === from) {
          this.send(ws, { type: "error", error: "it is already playing there" });
          return;
        }
        const transfer: Transfer = { from, to, by: me.id, stage: "giving", started: now, deadline: now + TRANSFER_MS };
        await storage.put("transfer", transfer);
        // Gone quiet, as a phone put away does: it can't hand off, so the
        // move takes over from what it last played.
        if (this.quietFor(from, now) > QUIET_MS && (await this.takeOverFromState(transfer, now))) {
          await this.dropSilent(from);
          await this.armAlarm();
          return;
        }
        await this.armAlarm();
        this.toDevice(from, { type: "give_up", to, to_name: target.name });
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
