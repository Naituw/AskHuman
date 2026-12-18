// Minimal MQTT 3.1.1 wire codec, topic matcher, and namespace ACL for AskHuman.
//
// Supported packet types:
//   CONNECT, CONNACK, PUBLISH (QoS 0/1, retain), PUBACK,
//   SUBSCRIBE, SUBACK, UNSUBSCRIBE, UNSUBACK, PINGREQ, PINGRESP, DISCONNECT.
// Everything runs on standard Uint8Array / TextEncoder / TextDecoder with zero dependencies.

export const MAX_PACKET_BYTES = 2 * 1024 * 1024; // 2 MiB ceiling (AskHuman max envelope is 900 KB)

export const PacketType = {
  CONNECT: 1,
  CONNACK: 2,
  PUBLISH: 3,
  PUBACK: 4,
  SUBSCRIBE: 8,
  SUBACK: 9,
  UNSUBSCRIBE: 10,
  UNSUBACK: 11,
  PINGREQ: 12,
  PINGRESP: 13,
  DISCONNECT: 14,
} as const;

export const ConnAckCode = {
  ACCEPTED: 0,
  UNACCEPTABLE_PROTOCOL_VERSION: 1,
  IDENTIFIER_REJECTED: 2,
  SERVER_UNAVAILABLE: 3,
  BAD_USERNAME_OR_PASSWORD: 4,
  NOT_AUTHORIZED: 5,
} as const;

export interface WillMessage {
  topic: string;
  payload: Uint8Array;
  qos: number;
  retain: boolean;
}

export type IncomingPacket =
  | {
      type: "connect";
      protocolName: string;
      protocolLevel: number;
      cleanSession: boolean;
      keepalive: number;
      clientId: string;
      username: string | null;
      password: string | null;
      will: WillMessage | null;
    }
  | {
      type: "publish";
      dup: boolean;
      qos: number;
      retain: boolean;
      topic: string;
      packetId: number | null;
      payload: Uint8Array;
    }
  | {
      type: "puback";
      packetId: number;
    }
  | {
      type: "subscribe";
      packetId: number;
      subscriptions: Array<{ filter: string; qos: number }>;
    }
  | {
      type: "unsubscribe";
      packetId: number;
      filters: string[];
    }
  | { type: "pingreq" }
  | { type: "disconnect" };

export type DecodeResult =
  | { status: "incomplete" }
  | { status: "error"; reason: string }
  | { status: "ok"; packet: IncomingPacket; bytesConsumed: number };

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

export function encodeRemainingLength(length: number): Uint8Array {
  const bytes: number[] = [];
  let x = length;
  do {
    let encoded = x % 128;
    x = Math.floor(x / 128);
    if (x > 0) encoded |= 0x80;
    bytes.push(encoded);
  } while (x > 0);
  return new Uint8Array(bytes);
}

function readUtf8String(buf: Uint8Array, offset: number, end: number): { value: string; next: number } | null {
  if (offset + 2 > end) return null;
  const len = (buf[offset] << 8) | buf[offset + 1];
  const start = offset + 2;
  const next = start + len;
  if (next > end) return null;
  try {
    return { value: textDecoder.decode(buf.subarray(start, next)), next };
  } catch {
    return null;
  }
}

function readBinaryField(buf: Uint8Array, offset: number, end: number): { value: Uint8Array; next: number } | null {
  if (offset + 2 > end) return null;
  const len = (buf[offset] << 8) | buf[offset + 1];
  const start = offset + 2;
  const next = start + len;
  if (next > end) return null;
  // Copy out of the shared buffer so callers can safely retain the payload.
  return { value: buf.slice(start, next), next };
}

/**
 * Decodes one MQTT 3.1.1 control packet from the front of `buf`.
 * Returns `incomplete` when more bytes are needed, or `error` for malformed/oversized frames.
 */
export function decodePacket(buf: Uint8Array): DecodeResult {
  if (buf.byteLength < 2) return { status: "incomplete" };

  const header = buf[0];
  const packetType = header >> 4;
  const flags = header & 0x0f;

  // Decode variable-byte Remaining Length (1 to 4 bytes).
  let multiplier = 1;
  let remainingLength = 0;
  let pos = 1;
  let digit = 0;
  do {
    if (pos >= buf.byteLength) return { status: "incomplete" };
    if (pos > 4) return { status: "error", reason: "malformed remaining length" };
    digit = buf[pos++];
    remainingLength += (digit & 0x7f) * multiplier;
    multiplier *= 128;
  } while ((digit & 0x80) !== 0);

  const totalLength = pos + remainingLength;
  if (totalLength > MAX_PACKET_BYTES) {
    return { status: "error", reason: `packet exceeds limit (${totalLength} > ${MAX_PACKET_BYTES})` };
  }
  if (buf.byteLength < totalLength) return { status: "incomplete" };

  const bodyStart = pos;
  const bodyEnd = totalLength;

  switch (packetType) {
    case PacketType.CONNECT: {
      if (flags !== 0) return { status: "error", reason: "invalid CONNECT flags" };
      const proto = readUtf8String(buf, bodyStart, bodyEnd);
      if (!proto) return { status: "error", reason: "malformed CONNECT protocol name" };
      let cursor = proto.next;
      if (cursor + 4 > bodyEnd) return { status: "error", reason: "truncated CONNECT header" };
      const protocolLevel = buf[cursor++];
      const connectFlags = buf[cursor++];
      if ((connectFlags & 0x01) !== 0) return { status: "error", reason: "reserved CONNECT flag set" };
      const cleanSession = (connectFlags & 0x02) !== 0;
      const willFlag = (connectFlags & 0x04) !== 0;
      const willQos = (connectFlags >> 3) & 0x03;
      const willRetain = (connectFlags & 0x20) !== 0;
      const passwordFlag = (connectFlags & 0x40) !== 0;
      const usernameFlag = (connectFlags & 0x80) !== 0;
      if (!willFlag && (willQos !== 0 || willRetain)) {
        return { status: "error", reason: "invalid will flags without willFlag" };
      }
      if (willQos === 3) return { status: "error", reason: "invalid will QoS 3" };
      if (passwordFlag && !usernameFlag) return { status: "error", reason: "password without username" };

      const keepalive = (buf[cursor] << 8) | buf[cursor + 1];
      cursor += 2;

      const clientIdField = readUtf8String(buf, cursor, bodyEnd);
      if (!clientIdField) return { status: "error", reason: "malformed CONNECT clientId" };
      cursor = clientIdField.next;

      let will: WillMessage | null = null;
      if (willFlag) {
        const willTopic = readUtf8String(buf, cursor, bodyEnd);
        if (!willTopic) return { status: "error", reason: "malformed will topic" };
        cursor = willTopic.next;
        const willPayload = readBinaryField(buf, cursor, bodyEnd);
        if (!willPayload) return { status: "error", reason: "malformed will payload" };
        cursor = willPayload.next;
        will = {
          topic: willTopic.value,
          payload: willPayload.value,
          qos: willQos,
          retain: willRetain,
        };
      }

      let username: string | null = null;
      if (usernameFlag) {
        const userField = readUtf8String(buf, cursor, bodyEnd);
        if (!userField) return { status: "error", reason: "malformed CONNECT username" };
        username = userField.value;
        cursor = userField.next;
      }

      let password: string | null = null;
      if (passwordFlag) {
        const passField = readUtf8String(buf, cursor, bodyEnd);
        if (!passField) return { status: "error", reason: "malformed CONNECT password" };
        password = passField.value;
        cursor = passField.next;
      }

      if (cursor !== bodyEnd) return { status: "error", reason: "trailing bytes in CONNECT" };
      return {
        status: "ok",
        bytesConsumed: totalLength,
        packet: {
          type: "connect",
          protocolName: proto.value,
          protocolLevel,
          cleanSession,
          keepalive,
          clientId: clientIdField.value,
          username,
          password,
          will,
        },
      };
    }

    case PacketType.PUBLISH: {
      const dup = (flags & 0x08) !== 0;
      const qos = (flags >> 1) & 0x03;
      const retain = (flags & 0x01) !== 0;
      if (qos === 3) return { status: "error", reason: "invalid PUBLISH QoS 3" };
      const topicField = readUtf8String(buf, bodyStart, bodyEnd);
      if (!topicField) return { status: "error", reason: "malformed PUBLISH topic" };
      let cursor = topicField.next;
      let packetId: number | null = null;
      if (qos > 0) {
        if (cursor + 2 > bodyEnd) return { status: "error", reason: "missing PUBLISH packetId" };
        packetId = (buf[cursor] << 8) | buf[cursor + 1];
        cursor += 2;
      }
      const payload = buf.slice(cursor, bodyEnd);
      return {
        status: "ok",
        bytesConsumed: totalLength,
        packet: {
          type: "publish",
          dup,
          qos,
          retain,
          topic: topicField.value,
          packetId,
          payload,
        },
      };
    }

    case PacketType.PUBACK: {
      if (flags !== 0 || remainingLength !== 2) return { status: "error", reason: "malformed PUBACK" };
      const packetId = (buf[bodyStart] << 8) | buf[bodyStart + 1];
      return { status: "ok", bytesConsumed: totalLength, packet: { type: "puback", packetId } };
    }

    case PacketType.SUBSCRIBE: {
      if (flags !== 0x02 || remainingLength < 2) return { status: "error", reason: "malformed SUBSCRIBE" };
      const packetId = (buf[bodyStart] << 8) | buf[bodyStart + 1];
      let cursor = bodyStart + 2;
      const subscriptions: Array<{ filter: string; qos: number }> = [];
      while (cursor < bodyEnd) {
        const filterField = readUtf8String(buf, cursor, bodyEnd);
        if (!filterField) return { status: "error", reason: "malformed SUBSCRIBE filter" };
        cursor = filterField.next;
        if (cursor >= bodyEnd) return { status: "error", reason: "missing SUBSCRIBE QoS" };
        const qos = buf[cursor++];
        if (qos > 2) return { status: "error", reason: `invalid SUBSCRIBE QoS ${qos}` };
        subscriptions.push({ filter: filterField.value, qos });
      }
      if (subscriptions.length === 0) return { status: "error", reason: "empty SUBSCRIBE" };
      return {
        status: "ok",
        bytesConsumed: totalLength,
        packet: { type: "subscribe", packetId, subscriptions },
      };
    }

    case PacketType.UNSUBSCRIBE: {
      if (flags !== 0x02 || remainingLength < 2) return { status: "error", reason: "malformed UNSUBSCRIBE" };
      const packetId = (buf[bodyStart] << 8) | buf[bodyStart + 1];
      let cursor = bodyStart + 2;
      const filters: string[] = [];
      while (cursor < bodyEnd) {
        const filterField = readUtf8String(buf, cursor, bodyEnd);
        if (!filterField) return { status: "error", reason: "malformed UNSUBSCRIBE filter" };
        cursor = filterField.next;
        filters.push(filterField.value);
      }
      if (filters.length === 0) return { status: "error", reason: "empty UNSUBSCRIBE" };
      return {
        status: "ok",
        bytesConsumed: totalLength,
        packet: { type: "unsubscribe", packetId, filters },
      };
    }

    case PacketType.PINGREQ: {
      if (flags !== 0 || remainingLength !== 0) return { status: "error", reason: "malformed PINGREQ" };
      return { status: "ok", bytesConsumed: totalLength, packet: { type: "pingreq" } };
    }

    case PacketType.DISCONNECT: {
      if (flags !== 0 || remainingLength !== 0) return { status: "error", reason: "malformed DISCONNECT" };
      return { status: "ok", bytesConsumed: totalLength, packet: { type: "disconnect" } };
    }

    default:
      return { status: "error", reason: `unsupported MQTT packet type ${packetType}` };
  }
}

export function encodeConnAck(returnCode: number, sessionPresent = false): Uint8Array {
  return new Uint8Array([PacketType.CONNACK << 4, 2, sessionPresent ? 1 : 0, returnCode]);
}

export function encodePubAck(packetId: number): Uint8Array {
  return new Uint8Array([PacketType.PUBACK << 4, 2, (packetId >> 8) & 0xff, packetId & 0xff]);
}

export function encodeSubAck(packetId: number, returnCodes: number[]): Uint8Array {
  const remaining = 2 + returnCodes.length;
  const remBytes = encodeRemainingLength(remaining);
  const out = new Uint8Array(1 + remBytes.byteLength + remaining);
  let pos = 0;
  out[pos++] = PacketType.SUBACK << 4;
  out.set(remBytes, pos);
  pos += remBytes.byteLength;
  out[pos++] = (packetId >> 8) & 0xff;
  out[pos++] = packetId & 0xff;
  for (const code of returnCodes) out[pos++] = code;
  return out;
}

export function encodeUnsubAck(packetId: number): Uint8Array {
  return new Uint8Array([PacketType.UNSUBACK << 4, 2, (packetId >> 8) & 0xff, packetId & 0xff]);
}

export function encodePingResp(): Uint8Array {
  return new Uint8Array([PacketType.PINGRESP << 4, 0]);
}

export function encodePublish(options: {
  topic: string;
  payload: Uint8Array;
  qos: number;
  retain: boolean;
  packetId?: number;
}): Uint8Array {
  const topicBytes = textEncoder.encode(options.topic);
  const qos = options.qos === 1 ? 1 : 0;
  const hasPacketId = qos > 0;
  const remaining = 2 + topicBytes.byteLength + (hasPacketId ? 2 : 0) + options.payload.byteLength;
  const remBytes = encodeRemainingLength(remaining);
  const out = new Uint8Array(1 + remBytes.byteLength + remaining);

  let pos = 0;
  out[pos++] = (PacketType.PUBLISH << 4) | (qos << 1) | (options.retain ? 1 : 0);
  out.set(remBytes, pos);
  pos += remBytes.byteLength;
  out[pos++] = (topicBytes.byteLength >> 8) & 0xff;
  out[pos++] = topicBytes.byteLength & 0xff;
  out.set(topicBytes, pos);
  pos += topicBytes.byteLength;
  if (hasPacketId) {
    const id = options.packetId ?? 1;
    out[pos++] = (id >> 8) & 0xff;
    out[pos++] = id & 0xff;
  }
  out.set(options.payload, pos);
  return out;
}

/** Standard MQTT 3.1.1 topic filter matching (`+` single-level, `#` multi-level). */
export function topicMatches(filter: string, topic: string): boolean {
  if (!filter || !topic) return false;
  // Wildcard subscriptions do not match topics beginning with '$' unless the filter explicitly starts with '$'.
  if (topic.startsWith("$") && !filter.startsWith("$")) return false;

  const filterLevels = filter.split("/");
  const topicLevels = topic.split("/");

  for (let i = 0; i < filterLevels.length; i++) {
    const f = filterLevels[i];
    if (f === "#") {
      // '#' is only valid as the final level of a filter.
      return i === filterLevels.length - 1;
    }
    if (i >= topicLevels.length) return false;
    if (f !== "+" && f !== topicLevels[i]) return false;
  }
  return filterLevels.length === topicLevels.length;
}

/** Validates MQTT 3.1.1 topic filter syntax. */
export function isValidTopicFilter(filter: string): boolean {
  if (!filter) return false;
  const levels = filter.split("/");
  for (let i = 0; i < levels.length; i++) {
    const level = levels[i];
    if (level.includes("#") && (level !== "#" || i !== levels.length - 1)) return false;
    if (level.includes("+") && level !== "+") return false;
  }
  return true;
}

/** Validates MQTT 3.1.1 publish topic name (wildcards forbidden). */
export function isValidPublishTopic(topic: string): boolean {
  return topic.length > 0 && !topic.includes("+") && !topic.includes("#");
}

/** Strict AskHuman namespace ACL: each account may only read/write inside `ah/<username>/`. */
export function isTopicAllowedForUser(username: string, topicOrFilter: string): boolean {
  if (!username) return false;
  return topicOrFilter.startsWith(`ah/${username}/`);
}

/** Constant-time UTF-8 string comparison for credential checks. */
export function constantTimeEqual(a: string, b: string): boolean {
  const aBytes = textEncoder.encode(a);
  const bBytes = textEncoder.encode(b);
  const maxLen = Math.max(aBytes.byteLength, bBytes.byteLength);
  let diff = aBytes.byteLength ^ bBytes.byteLength;
  for (let i = 0; i < maxLen; i++) {
    diff |= (aBytes[i] ?? 0) ^ (bBytes[i] ?? 0);
  }
  return diff === 0;
}

/**
 * Builds the credential map from Worker secrets.
 * Supports single-user `BROKER_USER` + `BROKER_PASS` (easiest for one-click deploy),
 * multi-user `USERS` JSON (`{"alice":"pass1","bob":"pass2"}`), or both combined.
 */
export function resolveUsersFromSecrets(secrets: {
  BROKER_USER?: string;
  BROKER_PASS?: string;
  USERS?: string;
}): Map<string, string> | null {
  const map = new Map<string, string>();
  const singleUser = secrets.BROKER_USER?.trim() ?? "";
  const singlePass = secrets.BROKER_PASS ?? "";
  if (singleUser.length > 0 && singlePass.length > 0) {
    map.set(singleUser, singlePass);
  }
  if (secrets.USERS && secrets.USERS.trim().length > 0) {
    const parsed = parseUsersSecret(secrets.USERS);
    if (!parsed) return map.size > 0 ? map : null;
    for (const [k, v] of parsed) map.set(k, v);
  }
  return map.size > 0 ? map : null;
}

/** Parses `USERS` JSON secret (`{"alice":"pass1","bob":"pass2"}`) into a prototype-free map. */
export function parseUsersSecret(raw: string | undefined): Map<string, string> | null {
  if (!raw) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
  const map = new Map<string, string>();
  for (const [key, value] of Object.entries(parsed)) {
    if (key.length > 0 && typeof value === "string" && value.length > 0) {
      map.set(key, value);
    }
  }
  return map.size > 0 ? map : null;
}

export function verifyCredentials(
  users: Map<string, string>,
  username: string | null,
  password: string | null,
): boolean {
  if (!username || password === null) return false;
  const expected = users.get(username);
  if (expected === undefined) return false;
  return constantTimeEqual(expected, password);
}

export function concatBytes(a: Uint8Array, b: Uint8Array): Uint8Array {
  if (a.byteLength === 0) return b;
  if (b.byteLength === 0) return a;
  const out = new Uint8Array(a.byteLength + b.byteLength);
  out.set(a, 0);
  out.set(b, a.byteLength);
  return out;
}
