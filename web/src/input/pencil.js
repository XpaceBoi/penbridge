import { InputKind, PenTool, encodePenPacket } from "../proto.js";

/**
 * Captures Apple Pencil `PointerEvent`s with coalesced high-frequency samples and palm rejection.
 */
export class PencilController {
  constructor(canvas, mapper, sendPacket, onPressurePreview, onTipStroke = null) {
    this.canvas = canvas;
    this.mapper = mapper;
    this.sendPacket = sendPacket;
    this.onPressurePreview = onPressurePreview;
    this.onTipStroke = onTipStroke;

    this.allowTouchDraw = false;
    this.palmCooldownMs = 100;
    this.penActive = false;
    this.penHovering = false;
    this.lastPenSeenAt = 0;
    this.lastRawUpdateAt = -Infinity;
    this.lastRawX = NaN;
    this.lastRawY = NaN;
    this.seq = 1;

    this.bind();
  }

  isPalmBlocked(now = performance.now()) {
    if (this.penActive && now - this.lastPenSeenAt > 1500) {
      this.penActive = false;
    }
    return this.penActive || now - this.lastPenSeenAt < this.palmCooldownMs;
  }

  bind() {
    const onOver = (e) => {
      if (e.pointerType !== "pen") return;
      this.lastPenSeenAt = performance.now();
      const isDown = e.buttons > 0 || e.pressure > 0;
      const kind = isDown ? InputKind.PenMove : InputKind.PenHover;
      if (isDown) {
        this.penActive = true;
      } else {
        this.penHovering = true;
      }
      this.emitPointerSamples(kind, e);
    };

    const onDown = (e) => {
      if (!this.shouldHandleAsPen(e)) return;
      e.preventDefault?.();
      try {
        this.canvas.setPointerCapture?.(e.pointerId);
      } catch (_) {}
      this.penActive = true;
      this.penHovering = false;
      this.lastPenSeenAt = performance.now();
      this.emitPointerSamples(InputKind.PenDown, e);
    };

    const handleMoveEvent = (e) => {
      if (!this.shouldHandleAsPen(e)) return;
      e.preventDefault?.();
      this.lastPenSeenAt = performance.now();
      const isDown = e.buttons > 0 || e.pressure > 0;
      const kind = isDown ? InputKind.PenMove : InputKind.PenHover;
      if (isDown) {
        this.penActive = true;
        this.penHovering = false;
      } else {
        this.penHovering = true;
      }
      this.emitPointerSamples(kind, e);
    };

    const onRawUpdate = (e) => {
      if (e.pointerType !== "pen" && !this.shouldHandleAsPen(e)) return;
      this.lastRawUpdateAt = performance.now();
      this.lastRawX = e.clientX;
      this.lastRawY = e.clientY;
      handleMoveEvent(e);
    };

    const onMove = (e) => {
      const now = performance.now();
      if (
        now - this.lastRawUpdateAt < 8 &&
        e.clientX === this.lastRawX &&
        e.clientY === this.lastRawY
      ) {
        return;
      }
      handleMoveEvent(e);
    };

    const onUp = (e) => {
      if (!this.shouldHandleAsPen(e)) return;
      e.preventDefault?.();
      this.penActive = false;
      this.penHovering = false;
      this.lastPenSeenAt = performance.now();
      this.onPressurePreview?.(0);
      this.onTipStroke?.({ type: "end" });
      const [xNorm, yNorm] = this.mapper.clientToVideoNorm(e.clientX, e.clientY);
      this.sendPacket(
        encodePenPacket({
          kind: InputKind.PenUp,
          tool: PenTool.Pen,
          buttons: 0,
          xNorm,
          yNorm,
          pressure: 0,
          tiltX: e.tiltX || 0,
          tiltY: e.tiltY || 0,
          seq: this.seq++,
        })
      );
    };

    const onLeave = (e) => {
      if (e.pointerType !== "pen" || this.penActive) return;
      if (this.penHovering) {
        this.penHovering = false;
        this.onPressurePreview?.(0);
        const [xNorm, yNorm] = this.mapper.clientToVideoNorm(e.clientX, e.clientY);
        this.sendPacket(
          encodePenPacket({
            kind: InputKind.PenUp,
            tool: PenTool.Pen,
            buttons: 0,
            xNorm,
            yNorm,
            pressure: 0,
            tiltX: e.tiltX || 0,
            tiltY: e.tiltY || 0,
            seq: this.seq++,
          })
        );
      }
    };

    const onLostCapture = (e) => {
      if (this.penActive) {
        onUp(e);
      }
    };

    this.canvas.addEventListener("pointerover", onOver, { passive: false });
    this.canvas.addEventListener("pointerdown", onDown, { passive: false });
    this.canvas.addEventListener("pointerrawupdate", onRawUpdate, { passive: false });
    this.canvas.addEventListener("pointermove", onMove, { passive: false });
    this.canvas.addEventListener("pointerup", onUp, { passive: false });
    this.canvas.addEventListener("pointercancel", onUp, { passive: false });
    this.canvas.addEventListener("lostpointercapture", onLostCapture, { passive: false });
    this.canvas.addEventListener("pointerleave", onLeave, { passive: false });
  }

  shouldHandleAsPen(e) {
    if (e.pointerType === "pen") return true;
    if (this.allowTouchDraw && e.pointerType === "touch" && !this.isPalmBlocked()) {
      return true;
    }
    return false;
  }

  emitPointerSamples(kind, e) {
    const samples = typeof e.getCoalescedEvents === "function" ? e.getCoalescedEvents() : [e];
    const list = samples.length > 0 ? samples : [e];
    const isHover = kind === InputKind.PenHover;

    for (let i = 0; i < list.length; i++) {
      const s = list[i];
      const [xNorm, yNorm] = this.mapper.clientToVideoNorm(s.clientX, s.clientY);
      const sampleKind = isHover
        ? InputKind.PenHover
        : i === 0
          ? kind
          : kind === InputKind.PenDown
            ? InputKind.PenMove
            : kind;
      const buttons = isHover ? 0 : s.buttons & 0x07;
      const pressure = isHover
        ? 0
        : s.pointerType === "pen"
          ? s.pressure
          : buttons > 0 || sampleKind === InputKind.PenDown
            ? 0.5
            : 0;

      if (i === list.length - 1) {
        this.onPressurePreview?.(pressure);
      }
      if (!isHover && (sampleKind === InputKind.PenDown || sampleKind === InputKind.PenMove)) {
        this.onTipStroke?.({
          type: "point",
          x: s.clientX,
          y: s.clientY,
          pressure,
          breakStroke: sampleKind === InputKind.PenDown,
        });
      }

      this.sendPacket(
        encodePenPacket({
          kind: sampleKind,
          tool: PenTool.Pen,
          buttons,
          xNorm,
          yNorm,
          pressure,
          tiltX: s.tiltX || 0,
          tiltY: s.tiltY || 0,
          seq: this.seq++,
        })
      );
    }
  }
}
