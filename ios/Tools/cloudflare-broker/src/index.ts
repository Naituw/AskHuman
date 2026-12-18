import { DurableObject } from "cloudflare:workers";
import {
  ConnAckCode,
  MAX_PACKET_BYTES,
  concatBytes,
  decodePacket,
  encodeConnAck,
  encodePingResp,
  encodePubAck,
  encodePublish,
  encodeSubAck,
  encodeUnsubAck,
  isTopicAllowedForUser,
  isValidPublishTopic,
  isValidTopicFilter,
  resolveUsersFromSecrets,
  topicMatches,
  verifyCredentials,
  type IncomingPacket,
  type WillMessage,
} from "./mqtt";

export interface Env {
  BROKER: DurableObjectNamespace<MqttBroker>;
  /** Single-user mode: broker username (letters and digits only). */
  BROKER_USER?: string;
  /** Single-user mode: broker password. */
  BROKER_PASS?: string;
  /** Optional multi-user JSON object mapping username -> password, e.g. `{"alice":"secret"}`. */
  USERS?: string;
}

interface StoredWillInline {
  topic: string;
  qos: number;
  retain: boolean;
  payloadB64: string;
}

interface SubscriptionEntry {
  filter: string;
  qos: number;
}

interface SessionAttachment {
  sessionId: string;
  authenticated: boolean;
  username: string;
  clientId: string;
  keepalive: number;
  lastSeenMs: number;
  cleanDisconnect: boolean;
  subs: SubscriptionEntry[];
  will: StoredWillInline | null;
  willInDb: boolean;
}

// Keep WebSocket attachments well under Cloudflare's 16 KiB limit; larger wills spill to SQLite.
const INLINE_WILL_MAX_BYTES = 4096;
const UNAUTH_TIMEOUT_MS = 15_000;

function selectSubprotocol(header: string | null): string | null {
  if (!header) return null;
  const offered = header
    .split(",")
    .map((entry) => entry.trim())
    .filter(Boolean);
  const mqtt = offered.find((entry) => entry.toLowerCase() === "mqtt");
  if (mqtt) return mqtt;
  const v31 = offered.find((entry) => entry.toLowerCase() === "mqttv3.1");
  return v31 ?? null;
}

function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunkSize = 0x8000;
  for (let i = 0; i < bytes.byteLength; i += chunkSize) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize));
  }
  return btoa(binary);
}

function base64ToBytes(b64: string): Uint8Array {
  const binary = atob(b64);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out;
}

function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  const copy = new ArrayBuffer(bytes.byteLength);
  new Uint8Array(copy).set(bytes);
  return copy;
}

function toUint8Array(value: unknown): Uint8Array {
  if (value instanceof Uint8Array) return value;
  if (value instanceof ArrayBuffer) return new Uint8Array(value);
  if (ArrayBuffer.isView(value)) {
    return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
  }
  return new Uint8Array(0);
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    const upgrade = request.headers.get("Upgrade")?.toLowerCase();

    if (url.pathname === "/mqtt") {
      if (upgrade !== "websocket") {
        return new Response("Expected WebSocket upgrade on /mqtt", { status: 426 });
      }
      const id = env.BROKER.idFromName("default");
      return env.BROKER.get(id).fetch(request);
    }

    if (url.pathname === "/" || url.pathname === "/health") {
      return new Response("AskHuman MQTT-over-WSS broker is running. Connect via wss://<host>/mqtt\n", {
        status: 200,
        headers: { "content-type": "text/plain; charset=utf-8" },
      });
    }

    return new Response("Not Found", { status: 404 });
  },
} satisfies ExportedHandler<Env>;

export class MqttBroker extends DurableObject<Env> {
  // Partial MQTT frames split across consecutive WebSocket binary messages (never spans hibernation).
  private readonly pendingBuffers = new Map<WebSocket, Uint8Array>();
  // Outgoing QoS 1 packet ID counters per live isolate connection.
  private readonly packetIds = new Map<WebSocket, number>();
  // Cached next alarm timestamp to avoid redundant SQLite alarm writes on every PINGREQ.
  private scheduledAlarmMs: number | null = null;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.ctx.blockConcurrencyWhile(async () => {
      this.ctx.storage.sql.exec(`
        CREATE TABLE IF NOT EXISTS retained (
          username TEXT NOT NULL,
          topic TEXT NOT NULL,
          payload BLOB NOT NULL,
          updated_at INTEGER NOT NULL,
          PRIMARY KEY (username, topic)
        );
        CREATE TABLE IF NOT EXISTS wills (
          session_id TEXT PRIMARY KEY,
          topic TEXT NOT NULL,
          qos INTEGER NOT NULL,
          retain INTEGER NOT NULL,
          payload BLOB NOT NULL
        );
      `);
    });
  }

  override async fetch(request: Request): Promise<Response> {
    if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return new Response("Expected WebSocket upgrade", { status: 426 });
    }

    const pair = new WebSocketPair();
    const [client, server] = Object.values(pair);

    this.ctx.acceptWebSocket(server);
    const now = Date.now();
    const initialState: SessionAttachment = {
      sessionId: crypto.randomUUID(),
      authenticated: false,
      username: "",
      clientId: "",
      keepalive: 30,
      lastSeenMs: now,
      cleanDisconnect: false,
      subs: [],
      will: null,
      willInDb: false,
    };
    server.serializeAttachment(initialState);
    await this.ensureAlarmBy(now + UNAUTH_TIMEOUT_MS);

    const headers = new Headers();
    const subprotocol = selectSubprotocol(request.headers.get("Sec-WebSocket-Protocol"));
    if (subprotocol) headers.set("Sec-WebSocket-Protocol", subprotocol);

    return new Response(null, { status: 101, webSocket: client, headers });
  }

  override async webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): Promise<void> {
    if (typeof message === "string") {
      this.dropConnection(ws, 1003, "MQTT requires binary WebSocket frames");
      return;
    }

    const state = this.readState(ws);
    if (!state || state.cleanDisconnect) return;

    const incoming = new Uint8Array(message);
    const existing = this.pendingBuffers.get(ws);
    let buffer = existing ? concatBytes(existing, incoming) : incoming;
    if (buffer.byteLength > MAX_PACKET_BYTES) {
      this.pendingBuffers.delete(ws);
      this.dropConnection(ws, 1009, "MQTT packet too large");
      return;
    }

    let stateDirty = false;
    while (buffer.byteLength > 0) {
      const decoded = decodePacket(buffer);
      if (decoded.status === "incomplete") break;
      if (decoded.status === "error") {
        this.pendingBuffers.delete(ws);
        this.dropConnection(ws, 1002, decoded.reason);
        return;
      }

      buffer = buffer.subarray(decoded.bytesConsumed);
      state.lastSeenMs = Date.now();
      stateDirty = true;

      const keepOpen = await this.handlePacket(ws, state, decoded.packet);
      if (!keepOpen) {
        this.pendingBuffers.delete(ws);
        return;
      }
    }

    if (buffer.byteLength > 0) {
      // Copy remaining bytes so we do not pin a large completed message buffer in memory.
      this.pendingBuffers.set(ws, buffer.slice());
    } else {
      this.pendingBuffers.delete(ws);
    }

    if (stateDirty && !state.cleanDisconnect) {
      ws.serializeAttachment(state);
    }
  }

  override async webSocketClose(ws: WebSocket, code: number): Promise<void> {
    this.handleAbnormalDisconnect(ws);
    this.safeClose(ws, code === 1005 || code === 1006 ? 1000 : code, "closed");
  }

  override async webSocketError(ws: WebSocket): Promise<void> {
    this.handleAbnormalDisconnect(ws);
    this.safeClose(ws, 1011, "transport error");
  }

  override async alarm(): Promise<void> {
    this.scheduledAlarmMs = null;
    const now = Date.now();
    let nextDeadline = Infinity;

    for (const ws of this.ctx.getWebSockets()) {
      const state = this.readState(ws);
      if (!state || state.cleanDisconnect) continue;

      if (!state.authenticated) {
        const deadline = state.lastSeenMs + UNAUTH_TIMEOUT_MS;
        if (now >= deadline) {
          this.dropConnection(ws, 1008, "connect timeout");
        } else {
          nextDeadline = Math.min(nextDeadline, deadline);
        }
        continue;
      }

      if (state.keepalive > 0) {
        // MQTT 3.1.1 §3.1.2.10: disconnect after 1.5x keepalive without client activity.
        const deadline = state.lastSeenMs + Math.ceil(state.keepalive * 1500);
        if (now >= deadline) {
          this.handleAbnormalDisconnect(ws);
          this.safeClose(ws, 1001, "keepalive timeout");
        } else {
          nextDeadline = Math.min(nextDeadline, deadline);
        }
      }
    }

    if (Number.isFinite(nextDeadline)) {
      await this.ctx.storage.setAlarm(nextDeadline);
      this.scheduledAlarmMs = nextDeadline;
    }
  }

  private async handlePacket(
    ws: WebSocket,
    state: SessionAttachment,
    packet: IncomingPacket,
  ): Promise<boolean> {
    if (packet.type === "connect") {
      if (state.authenticated) {
        this.dropConnection(ws, 1002, "duplicate CONNECT");
        return false;
      }
      if (packet.protocolName !== "MQTT" || packet.protocolLevel !== 4) {
        this.safeSend(ws, encodeConnAck(ConnAckCode.UNACCEPTABLE_PROTOCOL_VERSION));
        this.closeWithoutWill(ws, state, "unsupported protocol");
        return false;
      }

      const users = resolveUsersFromSecrets(this.env);
      if (!users) {
        this.safeSend(ws, encodeConnAck(ConnAckCode.SERVER_UNAVAILABLE));
        this.closeWithoutWill(ws, state, "credentials not configured");
        return false;
      }
      if (!verifyCredentials(users, packet.username, packet.password) || !packet.username) {
        this.safeSend(ws, encodeConnAck(ConnAckCode.BAD_USERNAME_OR_PASSWORD));
        this.closeWithoutWill(ws, state, "bad credentials");
        return false;
      }

      const username = packet.username;
      if (packet.will) {
        if (!isValidPublishTopic(packet.will.topic) || !isTopicAllowedForUser(username, packet.will.topic)) {
          this.safeSend(ws, encodeConnAck(ConnAckCode.NOT_AUTHORIZED));
          this.closeWithoutWill(ws, state, "will topic outside namespace");
          return false;
        }
      }

      // Disconnect any existing session of the same user sharing a non-empty clientId.
      if (packet.clientId) {
        for (const other of this.ctx.getWebSockets()) {
          if (other === ws) continue;
          const otherState = this.readState(other);
          if (
            otherState &&
            otherState.authenticated &&
            otherState.username === username &&
            otherState.clientId === packet.clientId
          ) {
            this.handleAbnormalDisconnect(other);
            this.safeClose(other, 1000, "clientId taken over");
          }
        }
      }

      state.authenticated = true;
      state.username = username;
      state.clientId = packet.clientId;
      state.keepalive = packet.keepalive;
      state.lastSeenMs = Date.now();
      this.storeWill(state, packet.will);
      ws.serializeAttachment(state);

      this.safeSend(ws, encodeConnAck(ConnAckCode.ACCEPTED));
      if (state.keepalive > 0) {
        await this.ensureAlarmBy(state.lastSeenMs + Math.ceil(state.keepalive * 1500));
      }
      return true;
    }

    if (!state.authenticated) {
      this.closeWithoutWill(ws, state, "packet before CONNECT");
      return false;
    }

    switch (packet.type) {
      case "pingreq": {
        this.safeSend(ws, encodePingResp());
        if (state.keepalive > 0) {
          await this.ensureAlarmBy(state.lastSeenMs + Math.ceil(state.keepalive * 1500));
        }
        return true;
      }

      case "disconnect": {
        this.closeWithoutWill(ws, state, "mqtt disconnect");
        return false;
      }

      case "puback": {
        return true;
      }

      case "subscribe": {
        const returnCodes: number[] = [];
        const grantedEntries: SubscriptionEntry[] = [];

        for (const sub of packet.subscriptions) {
          if (!isValidTopicFilter(sub.filter) || !isTopicAllowedForUser(state.username, sub.filter)) {
            returnCodes.push(0x80);
            continue;
          }
          const grantedQos = Math.min(sub.qos, 1);
          returnCodes.push(grantedQos);
          const existing = state.subs.find((entry) => entry.filter === sub.filter);
          if (existing) {
            existing.qos = grantedQos;
          } else {
            state.subs.push({ filter: sub.filter, qos: grantedQos });
          }
          grantedEntries.push({ filter: sub.filter, qos: grantedQos });
        }

        ws.serializeAttachment(state);
        this.safeSend(ws, encodeSubAck(packet.packetId, returnCodes));

        if (grantedEntries.length > 0) {
          this.deliverRetained(ws, state.username, grantedEntries);
        }
        return true;
      }

      case "unsubscribe": {
        const toRemove = new Set(packet.filters);
        state.subs = state.subs.filter((entry) => !toRemove.has(entry.filter));
        ws.serializeAttachment(state);
        this.safeSend(ws, encodeUnsubAck(packet.packetId));
        return true;
      }

      case "publish": {
        if (!isValidPublishTopic(packet.topic)) {
          this.dropConnection(ws, 1002, "invalid PUBLISH topic");
          return false;
        }
        if (isTopicAllowedForUser(state.username, packet.topic)) {
          this.publishInternal(state.username, packet.topic, packet.payload, packet.retain, null);
        }
        if (packet.qos === 1 && packet.packetId !== null) {
          this.safeSend(ws, encodePubAck(packet.packetId));
        }
        return true;
      }
    }
  }

  private publishInternal(
    username: string,
    topic: string,
    payload: Uint8Array,
    retain: boolean,
    excludeWs: WebSocket | null,
  ): void {
    if (!isTopicAllowedForUser(username, topic)) return;

    if (retain) {
      if (payload.byteLength === 0) {
        this.ctx.storage.sql.exec(
          "DELETE FROM retained WHERE username = ? AND topic = ?",
          username,
          topic,
        );
      } else {
        this.ctx.storage.sql.exec(
          "INSERT OR REPLACE INTO retained (username, topic, payload, updated_at) VALUES (?, ?, ?, ?)",
          username,
          topic,
          toArrayBuffer(payload),
          Date.now(),
        );
      }
    }

    // Live deliveries never carry the retain flag (MQTT 3.1.1 §3.3.1.3).
    for (const target of this.ctx.getWebSockets()) {
      if (target === excludeWs) continue;
      const targetState = this.readState(target);
      if (!targetState || !targetState.authenticated || targetState.cleanDisconnect) continue;
      if (targetState.username !== username) continue;

      let matchedQos = -1;
      for (const sub of targetState.subs) {
        if (topicMatches(sub.filter, topic)) {
          matchedQos = Math.max(matchedQos, sub.qos);
        }
      }
      if (matchedQos < 0) continue;

      const frame = encodePublish({
        topic,
        payload,
        qos: matchedQos,
        retain: false,
        packetId: matchedQos > 0 ? this.nextPacketId(target) : undefined,
      });
      this.safeSend(target, frame);
    }
  }

  private deliverRetained(
    ws: WebSocket,
    username: string,
    entries: SubscriptionEntry[],
  ): void {
    const cursor = this.ctx.storage.sql.exec<{ topic: string; payload: ArrayBuffer }>(
      "SELECT topic, payload FROM retained WHERE username = ?",
      username,
    );
    for (const row of cursor) {
      if (!isTopicAllowedForUser(username, row.topic)) continue;
      let matchedQos = -1;
      for (const entry of entries) {
        if (topicMatches(entry.filter, row.topic)) {
          matchedQos = Math.max(matchedQos, entry.qos);
        }
      }
      if (matchedQos < 0) continue;

      const payload = toUint8Array(row.payload);
      const frame = encodePublish({
        topic: row.topic,
        payload,
        qos: matchedQos,
        retain: true,
        packetId: matchedQos > 0 ? this.nextPacketId(ws) : undefined,
      });
      this.safeSend(ws, frame);
    }
  }

  private storeWill(state: SessionAttachment, will: WillMessage | null): void {
    if (!will) {
      state.will = null;
      state.willInDb = false;
      return;
    }
    if (will.payload.byteLength <= INLINE_WILL_MAX_BYTES) {
      state.will = {
        topic: will.topic,
        qos: will.qos,
        retain: will.retain,
        payloadB64: bytesToBase64(will.payload),
      };
      state.willInDb = false;
    } else {
      state.will = null;
      state.willInDb = true;
      this.ctx.storage.sql.exec(
        "INSERT OR REPLACE INTO wills (session_id, topic, qos, retain, payload) VALUES (?, ?, ?, ?, ?)",
        state.sessionId,
        will.topic,
        will.qos,
        will.retain ? 1 : 0,
        toArrayBuffer(will.payload),
      );
    }
  }

  private takeWill(state: SessionAttachment): WillMessage | null {
    if (state.will) {
      const w = state.will;
      state.will = null;
      return {
        topic: w.topic,
        qos: w.qos,
        retain: w.retain,
        payload: base64ToBytes(w.payloadB64),
      };
    }
    if (state.willInDb) {
      state.willInDb = false;
      const rows = this.ctx.storage.sql
        .exec<{ topic: string; qos: number; retain: number; payload: ArrayBuffer }>(
          "SELECT topic, qos, retain, payload FROM wills WHERE session_id = ?",
          state.sessionId,
        )
        .toArray();
      this.ctx.storage.sql.exec("DELETE FROM wills WHERE session_id = ?", state.sessionId);
      const row = rows[0];
      if (!row) return null;
      return {
        topic: row.topic,
        qos: row.qos,
        retain: row.retain !== 0,
        payload: toUint8Array(row.payload),
      };
    }
    return null;
  }

  private clearWill(state: SessionAttachment): void {
    state.will = null;
    if (state.willInDb) {
      state.willInDb = false;
      this.ctx.storage.sql.exec("DELETE FROM wills WHERE session_id = ?", state.sessionId);
    }
  }

  private closeWithoutWill(ws: WebSocket, state: SessionAttachment, reason: string): void {
    state.cleanDisconnect = true;
    this.clearWill(state);
    ws.serializeAttachment(state);
    this.pendingBuffers.delete(ws);
    this.packetIds.delete(ws);
    this.safeClose(ws, 1000, reason);
  }

  private handleAbnormalDisconnect(ws: WebSocket): void {
    this.pendingBuffers.delete(ws);
    this.packetIds.delete(ws);
    const state = this.readState(ws);
    if (!state || state.cleanDisconnect) return;

    const will = this.takeWill(state);
    state.cleanDisconnect = true;
    ws.serializeAttachment(state);

    if (state.authenticated && will) {
      this.publishInternal(state.username, will.topic, will.payload, will.retain, ws);
    }
  }

  private dropConnection(ws: WebSocket, code: number, reason: string): void {
    this.handleAbnormalDisconnect(ws);
    this.safeClose(ws, code, reason);
  }

  private readState(ws: WebSocket): SessionAttachment | null {
    try {
      const value = ws.deserializeAttachment() as SessionAttachment | null;
      return value && typeof value === "object" ? value : null;
    } catch {
      return null;
    }
  }

  private nextPacketId(ws: WebSocket): number {
    const next = ((this.packetIds.get(ws) ?? 0) % 65535) + 1;
    this.packetIds.set(ws, next);
    return next;
  }

  private safeSend(ws: WebSocket, data: Uint8Array): void {
    try {
      ws.send(data);
    } catch {
      // Closed or broken sockets are cleaned up by webSocketClose/webSocketError.
    }
  }

  private safeClose(ws: WebSocket, code: number, reason: string): void {
    try {
      ws.close(code, reason);
    } catch {
      // Already closed.
    }
  }

  private async ensureAlarmBy(deadlineMs: number): Promise<void> {
    if (this.scheduledAlarmMs === null) {
      this.scheduledAlarmMs = await this.ctx.storage.getAlarm();
    }
    if (this.scheduledAlarmMs === null || deadlineMs < this.scheduledAlarmMs) {
      await this.ctx.storage.setAlarm(deadlineMs);
      this.scheduledAlarmMs = deadlineMs;
    }
  }
}
