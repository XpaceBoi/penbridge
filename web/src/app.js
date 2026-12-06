import { parseVideoFrame } from "./proto.js";
import { H264CanvasDecoder } from "./video/decoder.js";
import { PencilController } from "./input/pencil.js";
import { TouchGestureRecognizer, attachTouchGestures } from "./input/gestures.js";
import { ShortcutSidebar } from "./components/sidebar.js";

if ("serviceWorker" in navigator) {
  navigator.serviceWorker.register("/sw.js").catch(() => {});
}

const canvas = document.getElementById("video-canvas");
const tipCanvas = document.getElementById("tip-overlay");
const tipCtx = tipCanvas ? tipCanvas.getContext("2d") : null;
const statusDot = document.getElementById("status-dot");
const statusText = document.getElementById("status-text");
const telemetryEl = document.getElementById("telemetry");
const pressureFill = document.getElementById("pressure-fill");
const hostInfoEl = document.getElementById("host-info");

const TIP_TRAIL_KEY = "penbridge_tip_trail_v1";
let tipTrailEnabled = true;
try {
  const savedTrail = localStorage.getItem(TIP_TRAIL_KEY);
  if (savedTrail === "false") tipTrailEnabled = false;
} catch (_) {}

const tipSegments = [];
let lastTipPt = null;
let tipRaf = null;

function resizeTipOverlay() {
  if (!tipCanvas) return;
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const w = Math.max(1, Math.round(tipCanvas.clientWidth * dpr));
  const h = Math.max(1, Math.round(tipCanvas.clientHeight * dpr));
  if (tipCanvas.width !== w || tipCanvas.height !== h) {
    tipCanvas.width = w;
    tipCanvas.height = h;
  }
}

function renderTipOverlay() {
  tipRaf = null;
  if (!tipCtx || !tipCanvas) return;
  resizeTipOverlay();
  const now = performance.now();
  const ttlMs = 160;
  tipCtx.clearRect(0, 0, tipCanvas.width, tipCanvas.height);

  while (tipSegments.length > 0 && now - tipSegments[0].t > ttlMs) {
    tipSegments.shift();
  }
  if (!tipTrailEnabled || tipSegments.length === 0) return;

  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const rect = tipCanvas.getBoundingClientRect();
  tipCtx.lineCap = "round";
  for (const seg of tipSegments) {
    const alpha = Math.max(0, 1 - (now - seg.t) / ttlMs) * 0.55;
    tipCtx.strokeStyle = `rgba(79, 140, 255, ${alpha.toFixed(3)})`;
    tipCtx.lineWidth = (1.5 + seg.p * 2.0) * dpr;
    tipCtx.beginPath();
    tipCtx.moveTo((seg.x0 - rect.left) * dpr, (seg.y0 - rect.top) * dpr);
    tipCtx.lineTo((seg.x1 - rect.left) * dpr, (seg.y1 - rect.top) * dpr);
    tipCtx.stroke();
  }
  tipRaf = requestAnimationFrame(renderTipOverlay);
}

function handleTipStroke(ev) {
  if (!tipTrailEnabled || !tipCtx) return;
  if (ev.type === "end") {
    lastTipPt = null;
    return;
  }
  if (ev.breakStroke || !lastTipPt) {
    lastTipPt = { x: ev.x, y: ev.y };
    return;
  }
  tipSegments.push({
    x0: lastTipPt.x,
    y0: lastTipPt.y,
    x1: ev.x,
    y1: ev.y,
    p: ev.pressure || 0.3,
    t: performance.now(),
  });
  lastTipPt = { x: ev.x, y: ev.y };
  if (tipRaf === null) {
    tipRaf = requestAnimationFrame(renderTipOverlay);
  }
}

let ws = null;
let currentFps = 0;
let currentRttMs = 0;

function updateTelemetry() {
  telemetryEl.textContent = `${currentFps > 0 ? currentFps.toFixed(0) : "--"} fps · ${currentRttMs > 0 ? currentRttMs.toFixed(0) : "--"} ms`;
}

function sendBinary(bytes) {
  if (ws && ws.readyState === WebSocket.OPEN) {
    ws.send(bytes);
  }
}

function sendControl(msg) {
  if (ws && ws.readyState === WebSocket.OPEN) {
    ws.send(JSON.stringify(msg));
  }
}

const decoder = new H264CanvasDecoder(
  canvas,
  (fps) => {
    currentFps = fps;
    updateTelemetry();
    if (ws && ws.readyState === WebSocket.OPEN && currentFps > 0) {
      statusText.textContent = "Connected";
    }
  },
  () => sendControl({ type: "request_keyframe" }),
  (msg) => {
    if (!msg || !ws || ws.readyState !== WebSocket.OPEN) return;
    if (msg.startsWith("Streaming ")) {
      statusText.textContent = "Connected";
    } else if (currentFps === 0 || /error|unavailable|failed|unsupported/i.test(msg)) {
      statusText.textContent = msg;
    }
  }
);

window.addEventListener("resize", () => {
  decoder.resize();
  resizeTipOverlay();
});

const pencil = new PencilController(
  canvas,
  decoder,
  sendBinary,
  (pressure) => {
    pressureFill.style.width = `${Math.round(pressure * 100)}%`;
  },
  handleTipStroke
);

let gestureClearTimer = null;
function showGestureFeedback(label) {
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  if (gestureClearTimer) {
    clearTimeout(gestureClearTimer);
    gestureClearTimer = null;
  }
  if (label) {
    statusText.textContent = `Gesture: ${label}`;
    gestureClearTimer = setTimeout(() => {
      if (ws && ws.readyState === WebSocket.OPEN) {
        statusText.textContent = currentFps > 0 ? "Connected" : decoder.lastStatus || "Connected";
      }
      gestureClearTimer = null;
    }, 900);
  } else {
    gestureClearTimer = setTimeout(() => {
      if (ws && ws.readyState === WebSocket.OPEN) {
        statusText.textContent = currentFps > 0 ? "Connected" : decoder.lastStatus || "Connected";
      }
      gestureClearTimer = null;
    }, 500);
  }
}

const gestures = new TouchGestureRecognizer(
  sendBinary,
  (now, touchCount = 1) =>
    pencil.allowTouchDraw || (touchCount >= 2 ? pencil.penActive : pencil.isPalmBlocked(now)),
  decoder,
  showGestureFeedback
);
attachTouchGestures(canvas, gestures);

new ShortcutSidebar((keys, action) => {
  sendControl({ type: "key_chord", keys, action });
});

function connect() {
  const proto = location.protocol === "https:" ? "wss:" : "ws:";
  const url = `${proto}//${location.host}/ws`;
  statusDot.className = "dot offline";
  statusText.textContent = "Connecting...";

  ws = new WebSocket(url);
  ws.binaryType = "arraybuffer";

  ws.onopen = () => {
    statusDot.className = "dot online";
    statusText.textContent = decoder.isSupported()
      ? currentFps > 0
        ? "Connected"
        : decoder.lastStatus || "Connected"
      : "No WebCodecs";
    sendControl({ type: "request_keyframe" });
  };

  ws.onmessage = (event) => {
    if (typeof event.data === "string") {
      try {
        const msg = JSON.parse(event.data);
        if (msg.type === "hello") {
          hostInfoEl.textContent = `Host: ${msg.host_name} · ${msg.display_name} (${msg.width}×${msg.height}) · ${msg.encoder}`;
        } else if (msg.type === "pong") {
          currentRttMs = Math.max(0, performance.now() - msg.t_ms);
          updateTelemetry();
        } else if (msg.type === "error" && msg.message) {
          if (currentFps === 0) {
            statusText.textContent = msg.message;
          }
          decoder.setStatus(msg.message, true);
        }
      } catch (_) {}
      return;
    }

    const frame = parseVideoFrame(event.data);
    if (frame) decoder.decode(frame);
  };

  ws.onclose = () => {
    currentFps = 0;
    updateTelemetry();
    statusDot.className = "dot offline";
    statusText.textContent = "Reconnecting...";
    decoder.reset();
    setTimeout(connect, 1500);
  };
}

setInterval(() => {
  if (ws && ws.readyState === WebSocket.OPEN) {
    sendControl({ type: "ping", t_ms: Math.round(performance.now()) });
  }
}, 2000);

// Settings drawer wiring
const settingsDrawer = document.getElementById("settings-drawer");
document.getElementById("btn-settings")?.addEventListener("click", () => {
  settingsDrawer.classList.remove("hidden");
});
document.getElementById("btn-close-settings")?.addEventListener("click", () => {
  settingsDrawer.classList.add("hidden");
});

const gammaInput = document.getElementById("opt-gamma");
const deadzoneInput = document.getElementById("opt-deadzone");
const gammaVal = document.getElementById("val-gamma");
const deadzoneVal = document.getElementById("val-deadzone");

const syncPressureCurve = () => {
  const gamma = parseFloat(gammaInput.value);
  const deadzone = parseFloat(deadzoneInput.value);
  gammaVal.textContent = gamma.toFixed(2);
  deadzoneVal.textContent = deadzone.toFixed(2);
  sendControl({ type: "set_pressure_curve", gamma, deadzone });
};
gammaInput?.addEventListener("input", syncPressureCurve);
deadzoneInput?.addEventListener("input", syncPressureCurve);

const tipTrailInput = document.getElementById("opt-tip-trail");
if (tipTrailInput) {
  tipTrailInput.checked = tipTrailEnabled;
  tipTrailInput.addEventListener("change", (e) => {
    tipTrailEnabled = Boolean(e.target.checked);
    try {
      localStorage.setItem(TIP_TRAIL_KEY, String(tipTrailEnabled));
    } catch (_) {}
    if (!tipTrailEnabled && tipCtx && tipCanvas) {
      tipSegments.length = 0;
      tipCtx.clearRect(0, 0, tipCanvas.width, tipCanvas.height);
    }
  });
}

document.getElementById("opt-touch-draw")?.addEventListener("change", (e) => {
  pencil.allowTouchDraw = Boolean(e.target.checked);
});

const gestureProfileSelect = document.getElementById("opt-gesture-profile");
if (gestureProfileSelect) {
  gestureProfileSelect.value = gestures.profile;
  gestureProfileSelect.addEventListener("change", (e) => gestures.setProfile(e.target.value));
}
const GESTURE_SPEED_KEY = "penbridge_gesture_speed_v1";
const gestureSpeedInput = document.getElementById("opt-gesture-speed");
const gestureSpeedVal = document.getElementById("val-gesture-speed");
try {
  const savedSpeed = parseFloat(localStorage.getItem(GESTURE_SPEED_KEY) || "1.0");
  if (Number.isFinite(savedSpeed)) {
    gestures.setSensitivity(savedSpeed);
  }
} catch (_) {}
if (gestureSpeedInput) {
  gestureSpeedInput.value = String(gestures.sensitivity);
  if (gestureSpeedVal) gestureSpeedVal.textContent = `${gestures.sensitivity.toFixed(2)}×`;
  gestureSpeedInput.addEventListener("input", () => {
    const val = parseFloat(gestureSpeedInput.value);
    gestures.setSensitivity(val);
    if (gestureSpeedVal) gestureSpeedVal.textContent = `${gestures.sensitivity.toFixed(2)}×`;
    try {
      localStorage.setItem(GESTURE_SPEED_KEY, String(gestures.sensitivity));
    } catch (_) {}
  });
}

const palmMsInput = document.getElementById("opt-palm-ms");
if (palmMsInput) {
  palmMsInput.value = String(pencil.palmCooldownMs);
  palmMsInput.addEventListener("change", (e) => {
    pencil.palmCooldownMs = Math.max(0, Number(e.target.value) || 0);
  });
}

document.getElementById("btn-fullscreen")?.addEventListener("click", () => {
  if (!document.fullscreenElement) {
    document.documentElement.requestFullscreen?.().catch(() => {});
  } else {
    document.exitFullscreen?.().catch(() => {});
  }
});

connect();
