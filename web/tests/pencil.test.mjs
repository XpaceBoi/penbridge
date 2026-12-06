import test from "node:test";
import assert from "node:assert/strict";
import { PencilController } from "../src/input/pencil.js";
import { InputKind } from "../src/proto.js";

class MockCanvas extends EventTarget {
  setPointerCapture() {}
}

function makePointerEvent(type, props = {}) {
  const ev = new Event(type);
  Object.assign(ev, {
    pointerId: 1,
    pointerType: "pen",
    clientX: 0,
    clientY: 0,
    pressure: 0,
    buttons: 0,
    tiltX: 0,
    tiltY: 0,
    preventDefault() {},
    ...props,
  });
  return ev;
}

function decodePacket(bytes) {
  const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  return {
    kind: v.getUint8(0),
    tool: v.getUint8(1),
    buttons: v.getUint8(2),
    flags: v.getUint8(3),
    xNorm: v.getFloat32(4, true),
    yNorm: v.getFloat32(8, true),
    pressure: v.getFloat32(12, true),
    tiltX: v.getInt16(16, true),
    tiltY: v.getInt16(18, true),
    seq: v.getUint32(20, true),
  };
}

const mockMapper = {
  clientToVideoNorm: (x, y) => [x / 1000, y / 500],
};

test("passive hardware Apple Pencil hover emits PenHover on pointerover, pointermove, and pointerrawupdate", () => {
  const canvas = new MockCanvas();
  const packets = [];

  new PencilController(canvas, mockMapper, (pkt) => packets.push(decodePacket(pkt)), () => {});

  canvas.dispatchEvent(makePointerEvent("pointerover", { clientX: 100, clientY: 100, pressure: 0, buttons: 0 }));
  canvas.dispatchEvent(makePointerEvent("pointermove", { clientX: 250, clientY: 200, pressure: 0, buttons: 0 }));
  canvas.dispatchEvent(makePointerEvent("pointerrawupdate", { clientX: 500, clientY: 250, pressure: 0, buttons: 0 }));

  assert.equal(packets.length, 3);
  for (const pkt of packets) {
    assert.equal(pkt.kind, InputKind.PenHover);
    assert.equal(pkt.buttons, 0);
    assert.equal(pkt.pressure, 0);
  }
  assert.ok(Math.abs(packets[2].xNorm - 0.5) < 1e-6);
  assert.ok(Math.abs(packets[2].yNorm - 0.5) < 1e-6);

  canvas.dispatchEvent(makePointerEvent("pointerleave", { clientX: 500, clientY: 250 }));
  assert.equal(packets.length, 4);
  assert.equal(packets[3].kind, InputKind.PenUp);
});

test("draw mode emits PenDown -> PenMove -> PenUp with pressure and tip trail events", () => {
  const canvas = new MockCanvas();
  const packets = [];
  const tipEvents = [];

  new PencilController(
    canvas,
    mockMapper,
    (pkt) => packets.push(decodePacket(pkt)),
    () => {},
    (ev) => tipEvents.push(ev)
  );

  canvas.dispatchEvent(makePointerEvent("pointermove", { clientX: 50, clientY: 50, pressure: 0, buttons: 0 }));
  assert.equal(tipEvents.length, 0);

  canvas.dispatchEvent(makePointerEvent("pointerdown", { clientX: 100, clientY: 100, pressure: 0.4, buttons: 1 }));
  canvas.dispatchEvent(makePointerEvent("pointermove", { clientX: 300, clientY: 150, pressure: 0.7, buttons: 1 }));
  canvas.dispatchEvent(makePointerEvent("pointerup", { clientX: 300, clientY: 150, pressure: 0, buttons: 0 }));

  assert.equal(packets.length, 4);
  assert.equal(packets[0].kind, InputKind.PenHover);
  assert.equal(packets[1].kind, InputKind.PenDown);
  assert.equal(packets[2].kind, InputKind.PenMove);
  assert.equal(packets[3].kind, InputKind.PenUp);
  assert.ok(packets[2].pressure > 0.69);

  assert.equal(tipEvents.length, 3);
  assert.equal(tipEvents[0].breakStroke, true);
  assert.equal(tipEvents[1].breakStroke, false);
  assert.equal(tipEvents[2].type, "end");
});

test("lostpointercapture and 1500ms stale guard clear penActive and default cooldown is 100ms", () => {
  const canvas = new MockCanvas();
  const packets = [];
  const pencil = new PencilController(canvas, mockMapper, (pkt) => packets.push(decodePacket(pkt)), () => {});

  assert.equal(pencil.palmCooldownMs, 100);
  canvas.dispatchEvent(makePointerEvent("pointerdown", { clientX: 100, clientY: 100, pressure: 0.5, buttons: 1 }));
  assert.equal(pencil.penActive, true);

  canvas.dispatchEvent(makePointerEvent("lostpointercapture", { clientX: 100, clientY: 100 }));
  assert.equal(pencil.penActive, false);
  assert.equal(packets[packets.length - 1].kind, InputKind.PenUp);

  pencil.penActive = true;
  pencil.lastPenSeenAt = 1000;
  assert.equal(pencil.isPalmBlocked(2600), false);
  assert.equal(pencil.penActive, false);
});
