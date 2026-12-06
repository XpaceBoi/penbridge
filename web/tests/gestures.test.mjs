import test from "node:test";
import assert from "node:assert/strict";
import { TouchGestureRecognizer, attachTouchGestures } from "../src/input/gestures.js";
import { GestureKind, InputKind } from "../src/proto.js";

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

test("two-finger tap emits Undo and three-finger tap emits Redo", () => {
  const emitted = [];
  const rec = new TouchGestureRecognizer((pkt) => emitted.push(pkt), () => false);

  rec.onPointerDown(1, 100, 100, 10);
  rec.onPointerDown(2, 160, 100, 20);
  rec.onPointerUp(1, 90);
  rec.onPointerUp(2, 100);

  assert.equal(emitted.length, 1);
  assert.equal(emitted[0][0], InputKind.GestureAction);
  assert.equal(emitted[0][3], GestureKind.Undo);

  rec.onPointerDown(1, 100, 100, 200);
  rec.onPointerDown(2, 160, 100, 210);
  rec.onPointerDown(3, 220, 100, 220);
  rec.onPointerUp(1, 290);
  rec.onPointerUp(2, 295);
  rec.onPointerUp(3, 300);

  assert.equal(emitted.length, 2);
  assert.equal(emitted[1][3], GestureKind.Redo);
});

test("palm rejection blocks touch gestures while pen is active", () => {
  const emitted = [];
  const rec = new TouchGestureRecognizer((pkt) => emitted.push(pkt), () => true, mockMapper);

  rec.onPointerDown(1, 100, 100, 10);
  rec.onPointerMove(1, 200, 150, 20);
  rec.onPointerDown(2, 160, 100, 25);
  rec.onPointerUp(1, 80);
  rec.onPointerUp(2, 90);

  assert.equal(emitted.length, 0);
});

test("universal mode handles 1-finger tap, double-tap, long-press right-click, and cursor drag", () => {
  const emitted = [];
  const rec = new TouchGestureRecognizer((pkt) => emitted.push(decodePacket(pkt)), () => false, mockMapper);
  assert.equal(rec.profile, "universal");

  // 1. Single tap -> TapClick
  rec.onPointerDown(1, 200, 100, 10);
  rec.onPointerUp(1, 60);
  assert.equal(emitted.length, 1);
  assert.equal(emitted[0].flags, GestureKind.TapClick);
  assert.equal(emitted[0].buttons, 0);
  assert.ok(Math.abs(emitted[0].xNorm - 0.2) < 1e-6);
  assert.ok(Math.abs(emitted[0].yNorm - 0.2) < 1e-6);

  // 2. Second tap within 300ms & 24px -> DoubleClick
  rec.onPointerDown(2, 204, 102, 180);
  rec.onPointerUp(2, 220);
  assert.equal(emitted.length, 2);
  assert.equal(emitted[1].flags, GestureKind.DoubleClick);

  // 3. Long-press (>=450ms) -> RightClick (without TapClick on lift)
  emitted.length = 0;
  rec.onPointerDown(3, 500, 250, 400);
  rec.triggerLongPress();
  rec.onPointerUp(3, 900);
  assert.equal(emitted.length, 1);
  assert.equal(emitted[0].flags, GestureKind.RightClick);
  assert.ok(Math.abs(emitted[0].xNorm - 0.5) < 1e-6);
  assert.ok(Math.abs(emitted[0].yNorm - 0.5) < 1e-6);

  // 4. 1-finger drag -> CursorMove without clicking
  emitted.length = 0;
  rec.onPointerDown(4, 100, 100, 1000);
  rec.onPointerMove(4, 400, 200, 1070);
  rec.onPointerUp(4, 1120);
  assert.equal(emitted.length, 1);
  assert.equal(emitted[0].flags, GestureKind.CursorMove);
  assert.ok(Math.abs(emitted[0].xNorm - 0.4) < 1e-6);
  assert.ok(Math.abs(emitted[0].yNorm - 0.4) < 1e-6);
});

test("tablet profile ignores 1-finger drag and tap while keeping 2-finger gestures", () => {
  const emitted = [];
  const rec = new TouchGestureRecognizer((pkt) => emitted.push(decodePacket(pkt)), () => false, mockMapper);
  rec.setProfile("tablet");

  rec.onPointerDown(1, 100, 100, 10);
  rec.onPointerMove(1, 300, 250, 30);
  rec.onPointerUp(1, 60);

  rec.onPointerDown(2, 400, 250, 100);
  rec.onPointerUp(2, 130);

  assert.equal(emitted.length, 0);
});

test("per-gesture mode locks to Pan without thrashing into Zoom or Rotate", () => {
  const emitted = [];
  const rec = new TouchGestureRecognizer((pkt) => emitted.push(decodePacket(pkt)), () => false, mockMapper);

  rec.onPointerDown(1, 200, 200, 10);
  rec.onPointerDown(2, 300, 200, 12);
  rec.onPointerMove(1, 200, 224, 25);
  rec.onPointerMove(2, 300, 224, 26);
  rec.onPointerMove(1, 185, 240, 40);
  rec.onPointerMove(2, 330, 245, 41);
  rec.onPointerUp(1, 60);
  rec.onPointerUp(2, 65);

  const actions = emitted.filter((p) => p.flags !== GestureKind.GestureEnd);
  assert.ok(actions.length >= 2);
  assert.ok(actions.every((p) => p.flags === GestureKind.Pan));
  assert.equal(emitted[emitted.length - 1].flags, GestureKind.GestureEnd);
});

test("two-finger pinch locks to Zoom with 1:1 sensitivity scaling", () => {
  const emitted = [];
  const rec = new TouchGestureRecognizer((pkt) => emitted.push(decodePacket(pkt)), () => false, mockMapper);
  rec.setSensitivity(0.5);

  rec.onPointerDown(1, 200, 200, 10);
  rec.onPointerDown(2, 300, 200, 12);
  rec.onPointerMove(1, 180, 200, 25);
  rec.onPointerMove(2, 320, 200, 26);
  rec.onPointerUp(1, 40);
  rec.onPointerUp(2, 42);

  const zooms = emitted.filter((p) => p.flags === GestureKind.Zoom);
  assert.ok(zooms.length >= 1);
  const totalZoom = zooms.reduce((sum, p) => sum + p.tiltY, 0);
  assert.equal(totalZoom, 20);
  assert.equal(emitted[emitted.length - 1].flags, GestureKind.GestureEnd);
});

test("two-finger twist locks to Rotate in milliradians with midpoint coords and feedback", () => {
  const emitted = [];
  const feedback = [];
  const rec = new TouchGestureRecognizer(
    (pkt) => emitted.push(decodePacket(pkt)),
    () => false,
    mockMapper,
    (label) => feedback.push(label)
  );

  rec.onPointerDown(1, 200, 200, 10);
  rec.onPointerDown(2, 400, 200, 15);
  rec.onPointerMove(1, 209, 158, 30);
  rec.onPointerMove(2, 391, 242, 32);
  rec.onPointerUp(1, 50);
  rec.onPointerUp(2, 55);

  const rotates = emitted.filter((p) => p.kind === InputKind.GestureAction && p.flags === GestureKind.Rotate);
  assert.ok(rotates.length >= 1);
  const totalMrad = rotates.reduce((sum, p) => sum + p.tiltX, 0);
  assert.ok(totalMrad > 350 && totalMrad < 520, `expected ~436 mrad, got ${totalMrad}`);
  assert.ok(Math.abs(rotates[0].xNorm - 0.3) < 0.05);
  assert.ok(Math.abs(rotates[0].yNorm - 0.4) < 0.05);
  assert.equal(emitted[emitted.length - 1].flags, GestureKind.GestureEnd);
  assert.ok(feedback.includes("Rotate"));
  assert.equal(feedback[feedback.length - 1], null);
});

test("gesture profile sets packet buttons for tablet and keys modes", () => {
  const emitted = [];
  const rec = new TouchGestureRecognizer((pkt) => emitted.push(decodePacket(pkt)), () => false, mockMapper);
  rec.setProfile("keys");
  rec.onPointerDown(1, 200, 200, 10);
  rec.onPointerDown(2, 300, 200, 12);
  rec.onPointerMove(1, 180, 200, 20);
  rec.onPointerUp(1, 30);
  rec.onPointerUp(2, 32);

  assert.equal(emitted[0].flags, GestureKind.Zoom);
  assert.equal(emitted[0].buttons, 2);

  emitted.length = 0;
  rec.setProfile("tablet");
  rec.onPointerDown(1, 200, 200, 40);
  rec.onPointerDown(2, 300, 200, 42);
  rec.onPointerMove(1, 180, 200, 50);
  rec.onPointerUp(1, 60);
  rec.onPointerUp(2, 62);
  assert.equal(emitted[0].buttons, 1);
});

test("attachTouchGestures prevents Safari gesturestart/gesturechange and multi-touch touchmove", () => {
  const canvas = new EventTarget();
  const rec = new TouchGestureRecognizer(() => {}, () => false, mockMapper);
  attachTouchGestures(canvas, rec);

  for (const type of ["gesturestart", "gesturechange", "gestureend"]) {
    let prevented = false;
    const ev = new Event(type);
    ev.preventDefault = () => {
      prevented = true;
    };
    canvas.dispatchEvent(ev);
    assert.equal(prevented, true, `${type} should call preventDefault`);
  }

  let touchPrevented = false;
  const touchEv = new Event("touchmove");
  touchEv.touches = [{}, {}];
  touchEv.preventDefault = () => {
    touchPrevented = true;
  };
  canvas.dispatchEvent(touchEv);
  assert.equal(touchPrevented, true);
});
