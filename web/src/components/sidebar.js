const STORAGE_KEY = "penbridge_express_keys_v1";

export const DEFAULT_KEYS = [
  { label: "Undo", keys: ["Ctrl", "Z"], mode: "tap" },
  { label: "Redo", keys: ["Ctrl", "Shift", "Z"], mode: "tap" },
  { label: "Brush", keys: ["B"], mode: "tap" },
  { label: "Eraser", keys: ["E"], mode: "tap" },
  { label: "Size -", keys: ["["], mode: "tap" },
  { label: "Size +", keys: ["]"], mode: "tap" },
  { label: "Alt", keys: ["Alt"], mode: "hold" },
  { label: "Shift", keys: ["Shift"], mode: "hold" },
  { label: "Ctrl", keys: ["Ctrl"], mode: "hold" },
  { label: "Pan", keys: ["Space"], mode: "hold" },
];

export class ShortcutSidebar {
  constructor(sendChord) {
    this.sendChord = sendChord;
    this.sidebarEl = document.getElementById("shortcut-sidebar");
    this.listEl = document.getElementById("sidebar-keys");
    this.modalEl = document.getElementById("key-editor-modal");
    this.textEl = document.getElementById("key-editor-text");
    this.latched = new Set();
    this.keys = this.loadKeys();

    this.bindChrome();
    this.render();
  }

  loadKeys() {
    try {
      const raw = localStorage.getItem(STORAGE_KEY);
      if (raw) {
        const parsed = JSON.parse(raw);
        if (Array.isArray(parsed) && parsed.length > 0) return parsed;
      }
    } catch (_) {}
    return DEFAULT_KEYS;
  }

  saveKeys(keys) {
    this.keys = keys;
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(keys));
    } catch (_) {}
    this.render();
  }

  toggleVisibility() {
    this.sidebarEl.classList.toggle("collapsed");
  }

  flipSide() {
    if (this.sidebarEl.classList.contains("left")) {
      this.sidebarEl.classList.remove("left");
      this.sidebarEl.classList.add("right");
    } else {
      this.sidebarEl.classList.remove("right");
      this.sidebarEl.classList.add("left");
    }
  }

  bindChrome() {
    document.getElementById("btn-toggle-sidebar")?.addEventListener("click", () => this.toggleVisibility());
    document.getElementById("btn-flip-side")?.addEventListener("click", () => this.flipSide());

    document.getElementById("btn-edit-keys")?.addEventListener("click", () => {
      this.textEl.value = this.keys
        .map((k) => `${k.label} | ${k.keys.join("+")} | ${k.mode}`)
        .join("\n");
      this.modalEl.classList.remove("hidden");
    });

    document.getElementById("btn-close-key-editor")?.addEventListener("click", () => {
      this.modalEl.classList.add("hidden");
    });

    document.getElementById("btn-reset-keys")?.addEventListener("click", () => {
      this.textEl.value = DEFAULT_KEYS
        .map((k) => `${k.label} | ${k.keys.join("+")} | ${k.mode}`)
        .join("\n");
    });

    document.getElementById("btn-save-keys")?.addEventListener("click", () => {
      const parsed = this.textEl.value
        .split("\n")
        .map((l) => l.trim())
        .filter(Boolean)
        .map((line) => {
          const [label, combo, mode] = line.split("|").map((s) => (s || "").trim());
          const keys = (combo || "")
            .split("+")
            .map((k) => k.trim())
            .filter(Boolean);
          return {
            label: label || keys.join("+") || "Key",
            keys: keys.length ? keys : ["Space"],
            mode: mode === "hold" ? "hold" : "tap",
          };
        });
      if (parsed.length > 0) this.saveKeys(parsed);
      this.modalEl.classList.add("hidden");
    });
  }

  render() {
    this.listEl.innerHTML = "";
    this.keys.forEach((item, idx) => {
      const btn = document.createElement("button");
      btn.className = "key-btn";
      if (this.latched.has(idx)) btn.classList.add("active");
      btn.innerHTML = `<span>${escapeHtml(item.label)}</span><span class="sub">${escapeHtml(item.keys.join("+"))}</span>`;

      if (item.mode === "hold") {
        // Supports both press-and-hold and quick tap-to-latch modifier!
        let downAt = 0;
        btn.addEventListener("pointerdown", (e) => {
          e.preventDefault();
          downAt = performance.now();
          if (!this.latched.has(idx)) {
            this.sendChord(item.keys, "down");
            btn.classList.add("active");
          }
        });
        const release = (e) => {
          e.preventDefault();
          const heldMs = performance.now() - downAt;
          if (heldMs < 220) {
            if (this.latched.has(idx)) {
              this.latched.delete(idx);
              this.sendChord(item.keys, "up");
              btn.classList.remove("active");
            } else {
              this.latched.add(idx);
              btn.classList.add("active");
            }
          } else {
            this.latched.delete(idx);
            this.sendChord(item.keys, "up");
            btn.classList.remove("active");
          }
        };
        btn.addEventListener("pointerup", release);
        btn.addEventListener("pointercancel", release);
      } else {
        btn.addEventListener("pointerdown", (e) => {
          e.preventDefault();
          btn.classList.add("active");
          this.sendChord(item.keys, "tap");
        });
        const clear = () => btn.classList.remove("active");
        btn.addEventListener("pointerup", clear);
        btn.addEventListener("pointercancel", clear);
      }

      this.listEl.appendChild(btn);
    });
  }
}

function escapeHtml(str) {
  return str.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}
