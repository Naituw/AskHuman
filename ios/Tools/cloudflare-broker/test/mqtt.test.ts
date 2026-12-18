import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  ConnAckCode,
  PacketType,
  concatBytes,
  constantTimeEqual,
  decodePacket,
  encodeConnAck,
  encodePingResp,
  encodePubAck,
  encodePublish,
  encodeRemainingLength,
  encodeSubAck,
  encodeUnsubAck,
  isTopicAllowedForUser,
  isValidPublishTopic,
  isValidTopicFilter,
  parseUsersSecret,
  resolveUsersFromSecrets,
  topicMatches,
  verifyCredentials,
} from "../src/mqtt.ts";

function utf8Field(text: string): Uint8Array {
  const bytes = new TextEncoder().encode(text);
  const out = new Uint8Array(2 + bytes.byteLength);
  out[0] = (bytes.byteLength >> 8) & 0xff;
  out[1] = bytes.byteLength & 0xff;
  out.set(bytes, 2);
  return out;
}

function buildPacket(typeAndFlags: number, body: Uint8Array): Uint8Array {
  const rem = encodeRemainingLength(body.byteLength);
  const out = new Uint8Array(1 + rem.byteLength + body.byteLength);
  out[0] = typeAndFlags;
  out.set(rem, 1);
  out.set(body, 1 + rem.byteLength);
  return out;
}

describe("MQTT 3.1.1 codec", () => {
  it("decodes CONNECT with credentials and retained QoS 1 will", () => {
    const body = concatBytes(
      concatBytes(
        concatBytes(utf8Field("MQTT"), new Uint8Array([4, 0xee, 0x00, 0x1e])),
        concatBytes(utf8Field("mac-1"), utf8Field("ah/alice/s/mac-1")),
      ),
      concatBytes(
        concatBytes(utf8Field("offline"), utf8Field("alice")),
        utf8Field("secret-pass"),
      ),
    );
    const frame = buildPacket(PacketType.CONNECT << 4, body);
    const decoded = decodePacket(frame);
    assert.equal(decoded.status, "ok");
    assert.equal(decoded.bytesConsumed, frame.byteLength);
    assert.equal(decoded.packet.type, "connect");
    assert.equal(decoded.packet.protocolName, "MQTT");
    assert.equal(decoded.packet.protocolLevel, 4);
    assert.equal(decoded.packet.cleanSession, true);
    assert.equal(decoded.packet.keepalive, 30);
    assert.equal(decoded.packet.clientId, "mac-1");
    assert.equal(decoded.packet.username, "alice");
    assert.equal(decoded.packet.password, "secret-pass");
    assert.ok(decoded.packet.will);
    assert.equal(decoded.packet.will.topic, "ah/alice/s/mac-1");
    assert.equal(decoded.packet.will.qos, 1);
    assert.equal(decoded.packet.will.retain, true);
    assert.equal(new TextDecoder().decode(decoded.packet.will.payload), "offline");
  });

  it("round-trips a 900,000-byte QoS 1 retained PUBLISH and handles fragmentation", () => {
    const payload = new Uint8Array(900_000);
    for (let i = 0; i < payload.length; i++) payload[i] = (i * 31) & 0xff;
    const encoded = encodePublish({
      topic: "ah/alice/d/phone-1",
      payload,
      qos: 1,
      retain: true,
      packetId: 42,
    });

    // Partial slice must report incomplete.
    assert.equal(decodePacket(encoded.subarray(0, 1000)).status, "incomplete");

    const decoded = decodePacket(encoded);
    assert.equal(decoded.status, "ok");
    assert.equal(decoded.bytesConsumed, encoded.byteLength);
    assert.equal(decoded.packet.type, "publish");
    assert.equal(decoded.packet.topic, "ah/alice/d/phone-1");
    assert.equal(decoded.packet.qos, 1);
    assert.equal(decoded.packet.retain, true);
    assert.equal(decoded.packet.packetId, 42);
    assert.deepEqual(decoded.packet.payload, payload);
  });

  it("encodes control replies accurately", () => {
    assert.deepEqual(encodeConnAck(ConnAckCode.ACCEPTED), new Uint8Array([0x20, 0x02, 0x00, 0x00]));
    assert.deepEqual(encodePubAck(0x1234), new Uint8Array([0x40, 0x02, 0x12, 0x34]));
    assert.deepEqual(encodeSubAck(7, [1, 0x80]), new Uint8Array([0x90, 0x04, 0x00, 0x07, 0x01, 0x80]));
    assert.deepEqual(encodeUnsubAck(9), new Uint8Array([0xb0, 0x02, 0x00, 0x09]));
    assert.deepEqual(encodePingResp(), new Uint8Array([0xd0, 0x00]));
  });
});

describe("topic matching and namespace ACL", () => {
  it("matches MQTT 3.1.1 + and # wildcards", () => {
    assert.equal(topicMatches("ah/alice/s/+", "ah/alice/s/mac1"), true);
    assert.equal(topicMatches("ah/alice/s/+", "ah/alice/s/mac1/extra"), false);
    assert.equal(topicMatches("ah/alice/#", "ah/alice/d/p1"), true);
    assert.equal(topicMatches("ah/alice/#", "ah/alice"), true);
    assert.equal(topicMatches("ah/alice/d/p/#", "ah/alice/d"), false);
    assert.equal(topicMatches("ah/alice/t/1", "ah/alice/t/2"), false);
    assert.equal(topicMatches("#", "$SYS/broker"), false);
  });

  it("validates topic filter and publish topic rules", () => {
    assert.equal(isValidTopicFilter("ah/alice/#"), true);
    assert.equal(isValidTopicFilter("ah/alice/s/+"), true);
    assert.equal(isValidTopicFilter("ah/#/s"), false);
    assert.equal(isValidTopicFilter("ah/a+b/s"), false);
    assert.equal(isValidPublishTopic("ah/alice/t/1"), true);
    assert.equal(isValidPublishTopic("ah/alice/+"), false);
    assert.equal(isValidPublishTopic("ah/alice/#"), false);
  });

  it("enforces strict ah/<username>/ isolation", () => {
    assert.equal(isTopicAllowedForUser("alice", "ah/alice/t/1"), true);
    assert.equal(isTopicAllowedForUser("alice", "ah/alice/#"), true);
    assert.equal(isTopicAllowedForUser("alice", "ah/alice/s/+"), true);
    assert.equal(isTopicAllowedForUser("alice", "ah/alicex/t/1"), false);
    assert.equal(isTopicAllowedForUser("alice", "ah/bob/t/1"), false);
    assert.equal(isTopicAllowedForUser("alice", "ah/+/t/1"), false);
    assert.equal(isTopicAllowedForUser("alice", "ah/#"), false);
    assert.equal(isTopicAllowedForUser("alice", "other/t/1"), false);
  });

  it("parses USERS JSON safely without prototype leakage", () => {
    const users = parseUsersSecret('{"alice":"pw-a","bob":"pw-b"}');
    assert.ok(users);
    assert.equal(verifyCredentials(users, "alice", "pw-a"), true);
    assert.equal(verifyCredentials(users, "alice", "wrong"), false);
    assert.equal(verifyCredentials(users, "__proto__", "pw-a"), false);
    assert.equal(verifyCredentials(users, "constructor", "pw-a"), false);
    assert.equal(constantTimeEqual("abc", "abc"), true);
    assert.equal(constantTimeEqual("abc", "abd"), false);
    assert.equal(constantTimeEqual("abc", "abcd"), false);
  });

  it("resolves single-user BROKER_USER/BROKER_PASS, multi-user USERS JSON, or both merged", () => {
    const single = resolveUsersFromSecrets({ BROKER_USER: "alice", BROKER_PASS: "pw-a" });
    assert.ok(single);
    assert.equal(verifyCredentials(single, "alice", "pw-a"), true);
    assert.equal(verifyCredentials(single, "bob", "pw-b"), false);

    const multi = resolveUsersFromSecrets({ USERS: '{"bob":"pw-b"}' });
    assert.ok(multi);
    assert.equal(verifyCredentials(multi, "bob", "pw-b"), true);

    const merged = resolveUsersFromSecrets({
      BROKER_USER: "alice",
      BROKER_PASS: "pw-a",
      USERS: '{"bob":"pw-b","alice":"pw-override"}',
    });
    assert.ok(merged);
    assert.equal(verifyCredentials(merged, "alice", "pw-override"), true);
    assert.equal(verifyCredentials(merged, "bob", "pw-b"), true);

    assert.equal(resolveUsersFromSecrets({}), null);
    assert.equal(resolveUsersFromSecrets({ BROKER_USER: "alice" }), null);
  });
});
