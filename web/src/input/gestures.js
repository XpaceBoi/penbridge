import { GestureKind, InputKind, encodePenPacket } from "../proto.js";

function wrapAngle(rad) {
  let a = rad;
  while (a > Math.PI) a -= 2 * Math.PI;
  while (a < -Math.PI) a += 2 * Math.PI;
  return a;
}

/**
 * Multi-touch & universal pointer gesture recognizer with per-gesture mode locking & rAF coalescing:
 * - Universal mode (default):
 *   - 1-finger tap: Left click (TapClick)
 *   - 1-finger double-tap: Double click (DoubleClick)
 *   - 1-finger long-press (>=450ms): Right click (RightClick)
 *   - 1-finger drag: Move desktop cursor (CursorMove)
 *   - 2-finger drag: Smooth 2D scroll (Pan)
 *   - 2-finger pinch: Zoom (Ctrl + Wheel)
 *   - 2-finger twist: Rotate canvas
 * - Tablet / Keys modes: dedicated drawing-app canvas navigation without 1-finger clicks
 * - Always: 2-finger tap = Undo, 3-finger tap = Redo
 */
export class TouchGestureRecognizer {
  constructor(onGesturePacket, isPalmBlocked = () => false, mapper = null, onGestureFeedback = null) {
    this.onGesturePacket = onGesturePacket;
    this.isPalmBlocked = isPalmBlocked;
    this.mapper = mapper;
    this.onGestureFeedback = onGestureFeedback;
    this.profile = "universal"; // "universal" (0), "tablet" (1), "keys" (2)
    this.sensitivity = 1.0;
    this.longPressMs = 450;
    this.touches = new Map();
    this.gestureStartAt = 0;
    this.maxTouches = 0;
    this.moved = false;
    this.singleFingerDragging = false;
    this.longPressTimer = null;
    this.longPressFired = false;
    this.lastTapAt = 0;
    this.lastTapX = 0;
    this.lastTapY = 0;
    this.activeGesture = false;
    this.lockedMode = null; // null | "pan" | "zoom" | "rotate"
    this.anchorMid = null;
    this.anchorDist = null;
    this.anchorAngle = null;
    this.prevMid = null;
    this.prevDist = null;
    this.prevAngle = null;
    this.pendingDx = 0;
    this.pendingDy = 0;
    this.pendingZoom = 0;
    this.pendingAngle = 0;
    this.pendingMidX = 0.5;
    this.pendingMidY = 0.5;
    this.pendingCursorX = null;
    this.pendingCursorY = null;
    this.rafId = null;
    this.seq = 1;
  }

  setProfile(profile) {
    if (profile === "tablet" || profile === "keys") {
      this.profile = profile;
    } else {
      this.profile = "universal";
    }
  }

  setSensitivity(value) {
    const n = Number(value);
    if (Number.isFinite(n)) {
      this.sensitivity = Math.max(0.2, Math.min(3.0, n));
    }
  }

  profileCode() {
    if (this.profile === "tablet") return 1;
    if (this.profile === "keys") return 2;
    return 0;
  }

  mapCoords(x, y) {
    if (this.mapper && typeof this.mapper.clientToVideoNorm === "function") {
      return this.mapper.clientToVideoNorm(x, y);
    }
    return [0.5, 0.5];
  }

  cancelLongPress() {
    if (this.longPressTimer !== null) {
      clearTimeout(this.longPressTimer);
      this.longPressTimer = null;
    }
  }

  triggerLongPress() {
    this.longPressTimer = null;
    if (
      this.profile !== "universal" ||
      this.touches.size !== 1 ||
      this.maxTouches !== 1 ||
      this.moved ||
      this.longPressFired
    ) {
      return;
    }
    const [entry] = this.touches.values();
    if (!entry) return;
    this.longPressFired = true;
    this.moved = true;
    const [mx, my] = this.mapCoords(entry.x, entry.y);
    this.emitGesture(GestureKind.RightClick, 0, 0, mx, my);
    this.onGestureFeedback?.("Right Click");
  }

  onPointerDown(id, x, y, now = performance.now()) {
    const nextCount = this.touches.size + 1;
    if (this.isPalmBlocked(now, nextCount)) return;
    if (this.touches.size === 0) {
      this.gestureStartAt = now;
      this.maxTouches = 0;
      this.moved = false;
      this.singleFingerDragging = false;
      this.longPressFired = false;
      this.activeGesture = false;
      this.lockedMode = null;
      this.clearPending();
    }
    this.touches.set(id, { x, y, startX: x, startY: y });
    this.maxTouches = Math.max(this.maxTouches, this.touches.size);

    if (this.touches.size === 1 && this.profile === "universal") {
      this.cancelLongPress();
      this.longPressTimer = setTimeout(() => this.triggerLongPress(), this.longPressMs);
    } else {
      this.cancelLongPress();
      this.singleFingerDragging = false;
    }

    this.recomputeTwoFingerAnchor();
  }

  onPointerMove(id, x, y, now = performance.now()) {
    if (this.isPalmBlocked(now, this.touches.size)) {
      this.cancelLongPress();
      this.flush();
      this.endActiveGesture();
      this.reset();
      return;
    }
    const entry = this.touches.get(id);
    if (!entry) return;
    entry.x = x;
    entry.y = y;

    const distFromStart = Math.hypot(x - entry.startX, y - entry.startY);

    if (this.touches.size === 1 && this.maxTouches === 1) {
      if (this.profile === "universal") {
        const hoverThreshold = now - this.gestureStartAt < 60 ? 18 : 8;
        if (distFromStart > hoverThreshold && !this.longPressFired) {
          this.cancelLongPress();
          this.moved = true;
          this.singleFingerDragging = true;
        }
        if (this.singleFingerDragging) {
          this.pendingCursorX = x;
          this.pendingCursorY = y;
          this.scheduleFlush();
        }
      } else if (distFromStart > 14) {
        this.moved = true;
      }
      return;
    }

    if (this.touches.size === 2) {
      this.cancelLongPress();
      const pts = Array.from(this.touches.values());
      const mid = { x: (pts[0].x + pts[1].x) / 2, y: (pts[0].y + pts[1].y) / 2 };
      const dxVec = pts[1].x - pts[0].x;
      const dyVec = pts[1].y - pts[0].y;
      const dist = Math.hypot(dxVec, dyVec);
      const angle = Math.atan2(dyVec, dxVec);

      if (this.prevMid && this.prevDist !== null && this.prevAngle !== null) {
        const dx = mid.x - this.prevMid.x;
        const dy = mid.y - this.prevMid.y;
        const dDist = dist - this.prevDist;
        const dAngle = wrapAngle(angle - this.prevAngle);

        this.pendingDx += dx;
        this.pendingDy += dy;
        this.pendingZoom += dDist;
        this.pendingAngle += dAngle;
        const [mx, my] = this.mapCoords(mid.x, mid.y);
        this.pendingMidX = mx;
        this.pendingMidY = my;

        if (!this.lockedMode && this.anchorMid && this.anchorDist !== null && this.anchorAngle !== null) {
          const cumPan = Math.hypot(mid.x - this.anchorMid.x, mid.y - this.anchorMid.y);
          const cumZoom = Math.abs(dist - this.anchorDist);
          const cumRotArc = Math.abs(wrapAngle(angle - this.anchorAngle)) * (Math.max(dist, 40) * 0.5);

          if (cumRotArc > 12 && cumRotArc >= cumZoom * 1.1 && cumRotArc >= cumPan * 1.1) {
            this.lockedMode = "rotate";
            this.pendingDx = 0;
            this.pendingDy = 0;
            this.pendingZoom = 0;
          } else if (cumZoom > 12 && cumZoom >= cumPan * 1.05 && cumZoom >= cumRotArc * 1.05) {
            this.lockedMode = "zoom";
            this.pendingDx = 0;
            this.pendingDy = 0;
            this.pendingAngle = 0;
          } else if (cumPan > 24 || (cumPan > 12 && cumPan >= cumRotArc * 1.2 && cumPan >= cumZoom * 1.1)) {
            this.lockedMode = "pan";
            this.pendingZoom = 0;
            this.pendingAngle = 0;
          }
        }

        if (this.lockedMode) {
          this.moved = true;
          this.activeGesture = true;
          this.scheduleFlush();
        }
      } else {
        this.anchorMid = mid;
        this.anchorDist = dist;
        this.anchorAngle = angle;
      }

      this.prevMid = mid;
      this.prevDist = dist;
      this.prevAngle = angle;
      return;
    }

    if (distFromStart > 14) {
      this.moved = true;
    }
  }

  scheduleFlush() {
    if (typeof requestAnimationFrame === "function") {
      if (this.rafId === null) {
        this.rafId = requestAnimationFrame(() => {
          this.rafId = null;
          this.flush();
        });
      }
    } else {
      this.flush();
    }
  }

  flush() {
    if (this.rafId !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(this.rafId);
      this.rafId = null;
    }

    if (this.singleFingerDragging && this.pendingCursorX !== null && this.pendingCursorY !== null) {
      const [mx, my] = this.mapCoords(this.pendingCursorX, this.pendingCursorY);
      this.pendingCursorX = null;
      this.pendingCursorY = null;
      this.emitGesture(GestureKind.CursorMove, 0, 0, mx, my);
      return;
    }

    if (!this.lockedMode) return;

    const s = this.sensitivity;
    if (this.lockedMode === "rotate") {
      const mrad = Math.round(this.pendingAngle * 1000 * s);
      if (mrad !== 0) {
        this.pendingAngle = 0;
        this.emitGesture(GestureKind.Rotate, mrad, 0, this.pendingMidX, this.pendingMidY);
        this.onGestureFeedback?.("Rotate");
      }
    } else if (this.lockedMode === "zoom") {
      const dz = Math.round(this.pendingZoom * s);
      if (dz !== 0) {
        this.pendingZoom = 0;
        this.emitGesture(GestureKind.Zoom, 0, dz, this.pendingMidX, this.pendingMidY);
        this.onGestureFeedback?.(dz >= 0 ? "Zoom +" : "Zoom -");
      }
    } else if (this.lockedMode === "pan") {
      const px = Math.round(this.pendingDx * s);
      const py = Math.round(this.pendingDy * s);
      if (px !== 0 || py !== 0) {
        this.pendingDx = 0;
        this.pendingDy = 0;
        this.emitGesture(GestureKind.Pan, px, py, this.pendingMidX, this.pendingMidY);
        this.onGestureFeedback?.(this.profile === "universal" ? "Scroll" : "Pan");
      }
    }
  }

  onPointerUp(id, now = performance.now()) {
    const entry = this.touches.get(id);
    if (!entry) return;
    this.cancelLongPress();
    if (this.touches.size === 2 || this.singleFingerDragging) {
      this.flush();
    }
    this.touches.delete(id);

    if (this.touches.size < 2) {
      this.endActiveGesture();
    }

    if (this.touches.size === 0) {
      const elapsed = now - this.gestureStartAt;
      if (!this.moved && !this.longPressFired && elapsed < 300) {
        if (this.maxTouches === 1 && this.profile === "universal") {
          const [mx, my] = this.mapCoords(entry.x, entry.y);
          const isDouble =
            now - this.lastTapAt < 300 &&
            Math.hypot(entry.x - this.lastTapX, entry.y - this.lastTapY) < 24;
          if (isDouble) {
            this.lastTapAt = 0;
            this.emitGesture(GestureKind.DoubleClick, 0, 0, mx, my);
            this.onGestureFeedback?.("Double Click");
          } else {
            this.lastTapAt = now;
            this.lastTapX = entry.x;
            this.lastTapY = entry.y;
            this.emitGesture(GestureKind.TapClick, 0, 0, mx, my);
            this.onGestureFeedback?.("Click");
          }
        } else if (this.maxTouches === 2) {
          this.emitGesture(GestureKind.Undo, 0, 0);
          this.onGestureFeedback?.("Undo");
        } else if (this.maxTouches === 3) {
          this.emitGesture(GestureKind.Redo, 0, 0);
          this.onGestureFeedback?.("Redo");
        }
      }
      this.reset();
    } else {
      this.recomputeTwoFingerAnchor();
    }
  }

  onPointerCancel(id) {
    if (!this.touches.has(id)) return;
    this.cancelLongPress();
    this.touches.delete(id);
    if (this.touches.size < 2) {
      this.endActiveGesture();
    }
    if (this.touches.size === 0) {
      this.reset();
    } else {
      this.recomputeTwoFingerAnchor();
    }
  }

  endActiveGesture() {
    this.lockedMode = null;
    this.clearPending();
    if (this.activeGesture) {
      this.activeGesture = false;
      this.emitGesture(GestureKind.GestureEnd, 0, 0);
      this.onGestureFeedback?.(null);
    }
  }

  clearPending() {
    if (this.rafId !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(this.rafId);
    }
    this.rafId = null;
    this.pendingDx = 0;
    this.pendingDy = 0;
    this.pendingZoom = 0;
    this.pendingAngle = 0;
    this.pendingCursorX = null;
    this.pendingCursorY = null;
  }

  reset() {
    this.cancelLongPress();
    this.touches.clear();
    this.anchorMid = null;
    this.anchorDist = null;
    this.anchorAngle = null;
    this.prevMid = null;
    this.prevDist = null;
    this.prevAngle = null;
    this.maxTouches = 0;
    this.moved = false;
    this.singleFingerDragging = false;
    this.longPressFired = false;
    this.activeGesture = false;
    this.lockedMode = null;
    this.clearPending();
  }

  recomputeTwoFingerAnchor() {
    if (this.touches.size === 2) {
      const pts = Array.from(this.touches.values());
      const dx = pts[1].x - pts[0].x;
      const dy = pts[1].y - pts[0].y;
      const mid = { x: (pts[0].x + pts[1].x) / 2, y: (pts[0].y + pts[1].y) / 2 };
      const dist = Math.hypot(dx, dy);
      const angle = Math.atan2(dy, dx);
      this.anchorMid = mid;
      this.anchorDist = dist;
      this.anchorAngle = angle;
      this.prevMid = mid;
      this.prevDist = dist;
      this.prevAngle = angle;
    } else {
      this.anchorMid = null;
      this.anchorDist = null;
      this.anchorAngle = null;
      this.prevMid = null;
      this.prevDist = null;
      this.prevAngle = null;
    }
  }

  emitGesture(gestureKind, dx, dy, xNorm = 0.5, yNorm = 0.5) {
    this.onGesturePacket(
      encodePenPacket({
        kind: InputKind.GestureAction,
        buttons: this.profileCode(),
        flags: gestureKind,
        xNorm,
        yNorm,
        tiltX: dx,
        tiltY: dy,
        seq: this.seq++,
      })
    );
  }
}

export function attachTouchGestures(canvas, recognizer) {
  const onlyTouch = (fn) => (e) => {
    if (e.pointerType !== "touch") return;
    if (!recognizer.isPalmBlocked()) {
      e.preventDefault?.();
    }
    fn(e);
  };
  const preventMultiTouch = (e) => {
    if (!e.touches || e.touches.length >= 2 || !recognizer.isPalmBlocked()) {
      e.preventDefault?.();
    }
  };
  const preventSafariGesture = (e) => e.preventDefault?.();

  canvas.addEventListener("pointerdown", onlyTouch((e) => recognizer.onPointerDown(e.pointerId, e.clientX, e.clientY)), { passive: false });
  canvas.addEventListener("pointermove", onlyTouch((e) => recognizer.onPointerMove(e.pointerId, e.clientX, e.clientY)), { passive: false });
  canvas.addEventListener("pointerup", onlyTouch((e) => recognizer.onPointerUp(e.pointerId)), { passive: false });
  canvas.addEventListener("pointercancel", onlyTouch((e) => recognizer.onPointerCancel(e.pointerId)), { passive: false });

  // Prevent iPadOS Safari from intercepting 2-finger pinch/rotate gestures
  canvas.addEventListener("touchstart", preventMultiTouch, { passive: false });
  canvas.addEventListener("touchmove", preventMultiTouch, { passive: false });
  canvas.addEventListener("gesturestart", preventSafariGesture, { passive: false });
  canvas.addEventListener("gesturechange", preventSafariGesture, { passive: false });
  canvas.addEventListener("gestureend", preventSafariGesture, { passive: false });
}
