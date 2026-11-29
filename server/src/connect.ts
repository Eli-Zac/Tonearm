// Tonearm Connect: one Durable Object per account (ConnectHub, named by the
// account id) that knows which of the account's devices are online and what
// each one is playing, and passes commands, moves and states between them.
// Devices play on their own, several at once if wanted: only a move stops
// one. It keeps only each online device's last state and any move under
// way. Plan: docs/tonearm-connect.md.

// The Workers runtime module; its types aren't installed in this folder.
// @ts-ignore
import { DurableObject } from "cloudflare:workers";

const MAX_MESSAGE = 64 * 1024;
const MESSAGES_PER_10S = 50;
const TRANSFER_MS = 10_000; // each step of a move gets this long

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

const reply = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" },
  });

export class ConnectHub extends DurableObject {
  // Set by the runtime.
  declare ctx: any;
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

  private broadcast(message: unknown, except?: any) {
    for (const ws of this.ctx.getWebSockets()) if (ws !== except) this.send(ws, message);
  }

  private toDevice(id: string, message: unknown) {
    for (const ws of this.ctx.getWebSockets(id)) this.send(ws, message);
  }

  /** The online devices, once each (the newest socket of a device wins), by name. `skip` leaves sockets out. */
  private devices(skip?: (ws: any) => boolean): Info[] {
    const byId = new Map<string, Info>();
    for (const ws of this.ctx.getWebSockets()) {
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
    for (const ws of this.ctx.getWebSockets()) if (!skip?.(ws)) this.send(ws, message);
  }

  /** A device is gone: forget what it played, and tell the others. */
  private async forget(id: string, skip?: (ws: any) => boolean) {
    await this.ctx.storage.delete(`state:${id}`);
    const message = { type: "state", from: id, state: null, state_at: Date.now() };
    for (const ws of this.ctx.getWebSockets()) if (!skip?.(ws)) this.send(ws, message);
  }

  /** Gives up a move: the device that was giving up carries on, and whoever asked is told why. */
  private async failTransfer(reason: string) {
    const transfer: Transfer | undefined = await this.ctx.storage.get("transfer");
    if (!transfer) return;
    await this.ctx.storage.delete("transfer");
    await this.ctx.storage.deleteAlarm();
    this.toDevice(transfer.from, { type: "carry_on" });
    this.toDevice(transfer.by, { type: "error", error: reason });
    if (transfer.stage === "taking") this.toDevice(transfer.to, { type: "take_over_cancelled" });
  }

  async fetch(req: Request): Promise<Response> {
    const url = new URL(req.url);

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
      server.serializeAttachment(info);
      this.send(server, { type: "welcome", you: id, devices: this.devices(), states: await this.states() });
      this.broadcastDevices();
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

      // What this device plays now (null: nothing). Other devices playing
      // carry on: only a move stops one.
      case "state": {
        const state = message.state ?? null;
        if (state === null) await storage.delete(`state:${me.id}`);
        else await storage.put(`state:${me.id}`, { state, at: now } as Kept);
        this.broadcast({ type: "state", from: me.id, state, state_at: now }, ws);
        // The device a move was waiting for has started: the move is done.
        const transfer: Transfer | undefined = await storage.get("transfer");
        if (transfer && transfer.stage === "taking" && me.id === transfer.to && state !== null) {
          await storage.delete("transfer");
          await storage.deleteAlarm();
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
        await storage.setAlarm(transfer.deadline);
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
        await storage.setAlarm(transfer.deadline);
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
    if (!info) return;
    const left = (s: any) => s === ws;
    // A device with another socket open is still online.
    if (!this.isOnline(info.id, left)) {
      const transfer: Transfer | undefined = await this.ctx.storage.get("transfer");
      if (transfer && (transfer.from === info.id || transfer.to === info.id)) await this.failTransfer(OFFLINE);
      await this.forget(info.id, left);
    }
    this.broadcastDevices(left);
  }

  async webSocketError(ws: any) {
    await this.webSocketClose(ws);
  }

  async alarm() {
    const transfer: Transfer | undefined = await this.ctx.storage.get("transfer");
    if (!transfer) return;
    if (Date.now() >= transfer.deadline) await this.failTransfer(TIMEOUT);
    else await this.ctx.storage.setAlarm(transfer.deadline);
  }
}
