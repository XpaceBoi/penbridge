export const PEN_PACKET_LEN = 24;
export const VIDEO_HEADER_LEN = 16;

export const InputKind = Object.freeze({
  PenMove: 1,
  PenDown: 2,
  PenUp: 3,
  PenHover: 4,
  KeyChord: 5,
  GestureAction: 6,
});

export const PenTool = Object.freeze({
  Pen: 0,
  Eraser: 1,
});

export const GestureKind = Object.freeze({
  Zoom: 1,
  Pan: 2,
  Undo: 3,
  Redo: 4,
  Rotate: 5,
  GestureEnd: 6,
  TapClick: 7,
  DoubleClick: 8,
  RightClick: 9,
  CursorMove: 10,
});

export const VideoFrameType = Object.freeze({
  Idr: 1,
  Delta: 2,
  Config: 3,
});

/**
 * Encodes a 24-byte PenPacket matching Rust `penbridge_proto::PenPacket`.
 */
export function encodePenPacket({
  kind,
  tool = PenTool.Pen,
  buttons = 0,
  flags = 0,
  xNorm = 0,
  yNorm = 0,
  pressure = 0,
  tiltX = 0,
  tiltY = 0,
  seq = 0,
}) {
  const buf = new ArrayBuffer(PEN_PACKET_LEN);
  const view = new DataView(buf);
  view.setUint8(0, kind);
  view.setUint8(1, tool);
  view.setUint8(2, buttons);
  view.setUint8(3, flags);
  view.setFloat32(4, xNorm, true);
  view.setFloat32(8, yNorm, true);
  view.setFloat32(12, pressure, true);
  view.setInt16(16, Math.max(-32768, Math.min(32767, Math.round(tiltX))), true);
  view.setInt16(18, Math.max(-32768, Math.min(32767, Math.round(tiltY))), true);
  view.setUint32(20, seq >>> 0, true);
  return new Uint8Array(buf);
}

/**
 * Parses a server `PBV1` video frame packet.
 */
export function parseVideoFrame(arrayBuffer) {
  if (!arrayBuffer || arrayBuffer.byteLength < VIDEO_HEADER_LEN) return null;
  const bytes = new Uint8Array(arrayBuffer);
  if (bytes[0] !== 0x50 || bytes[1] !== 0x42 || bytes[2] !== 0x56 || bytes[3] !== 0x31) {
    return null;
  }
  const view = new DataView(arrayBuffer);
  return {
    frameType: view.getUint8(4),
    codec: view.getUint8(5),
    width: view.getUint16(6, true),
    height: view.getUint16(8, true),
    flags: view.getUint16(10, true),
    timestampMs: view.getUint32(12, true),
    payload: bytes.subarray(VIDEO_HEADER_LEN),
  };
}
