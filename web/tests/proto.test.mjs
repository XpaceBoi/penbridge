import test from "node:test";
import assert from "node:assert/strict";
import { encodePenPacket, parseVideoFrame, InputKind, PenTool, VideoFrameType, PEN_PACKET_LEN } from "../src/proto.js";

test("encodePenPacket writes 24-byte little-endian layout matching Rust", () => {
  const bytes = encodePenPacket({
    kind: InputKind.PenMove,
    tool: PenTool.Pen,
    buttons: 0b011,
    flags: 0,
    xNorm: 0.5,
    yNorm: 0.25,
    pressure: 0.75,
    tiltX: -22,
    tiltY: 41,
    seq: 98765,
  });

  assert.equal(bytes.byteLength, PEN_PACKET_LEN);
  const v = new DataView(bytes.buffer);
  assert.equal(v.getUint8(0), InputKind.PenMove);
  assert.equal(v.getUint8(1), PenTool.Pen);
  assert.equal(v.getUint8(2), 0b011);
  assert.equal(v.getFloat32(4, true), 0.5);
  assert.equal(v.getFloat32(8, true), 0.25);
  assert.equal(v.getFloat32(12, true), 0.75);
  assert.equal(v.getInt16(16, true), -22);
  assert.equal(v.getInt16(18, true), 41);
  assert.equal(v.getUint32(20, true), 98765);
});

test("parseVideoFrame validates PBV1 header and payload", () => {
  const buf = new ArrayBuffer(20);
  const view = new DataView(buf);
  const u8 = new Uint8Array(buf);
  u8.set([0x50, 0x42, 0x56, 0x31], 0);
  view.setUint8(4, VideoFrameType.Idr);
  view.setUint8(5, 1);
  view.setUint16(6, 2048, true);
  view.setUint16(8, 1536, true);
  view.setUint32(12, 333, true);
  u8.set([0, 0, 0, 1], 16);

  const parsed = parseVideoFrame(buf);
  assert.ok(parsed);
  assert.equal(parsed.frameType, VideoFrameType.Idr);
  assert.equal(parsed.width, 2048);
  assert.equal(parsed.height, 1536);
  assert.equal(parsed.timestampMs, 333);
  assert.deepEqual(Array.from(parsed.payload), [0, 0, 0, 1]);
});
