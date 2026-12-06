# PenBridge

Turn your **iPad + Apple Pencil** into a pressure- and tilt-sensitive graphics tablet and second display for your **Linux (Pop!_OS COSMIC Wayland)** laptop.

## Features
- **Apple Pencil Pressure, Tilt & Physical Hover**: Virtual Wacom-compatible kernel stylus (`/dev/uinput`) with `ABS_PRESSURE`, `ABS_DISTANCE`, `ABS_TILT_X`, `ABS_TILT_Y`, and configurable pressure curve/deadzone for Krita, GIMP, Blender, and Inkscape (plus optional low-latency local tip trail).
- **Universal Laptop-Wide Finger Gestures + Palm Rejection**:
  - **1-finger**: Tap to left-click, double-tap to double-click, long-press (`450ms`) to right-click, and drag to move the desktop pointer anywhere.
  - **2-finger**: Smooth 2D scroll / Krita canvas pan, pinch zoom, twist canvas rotation, and 2-finger tap Undo (`Ctrl+Z`).
  - **3-finger**: Tap Redo (`Ctrl+Shift+Z`).
  - Switchable between **Desktop / All Apps**, **Tablet Canvas (Krita `Space+Drag`)**, and **Shortcut Keys** in Settings.
- **Togglable Express Keys Sidebar**: Left/right dockable floating shortcut bar with tap & hold/latch modifiers (`Ctrl`, `Shift`, `Alt`, `Space`) and customizable keybinds.
- **Mirror & Extended Display Modes**:
  - **Mirror**: Stream your laptop monitor or a single window via `xdg-desktop-portal` (`ScreenCast`) + PipeWire + hardware H.264 (`vah264enc` with GPU `vapostproc` / `vaapih264enc` / `openh264enc`).
  - **Extended Virtual Display**: Enable a `vkms` virtual monitor (`scripts/enable-virtual-display.sh`) and map tablet input cleanly to that output via `cosmic-randr`.
- **Wi-Fi & USB**:
  - **Phase 1 (Immediate, No Mac needed)**: Safari PWA using WebCodecs hardware H.264 decoding over Wi-Fi or iPad USB Hotspot/USB-Ethernet (`ipheth`).
  - **Phase 2 (Zero-Wi-Fi USB Cable)**: Native SwiftUI/UIKit iPadOS client (`ios/PenBridge`) built via GitHub Actions `.ipa` + sideloaded via SideStore/AltServer-Linux, tunneling over `usbmuxd`.

## Quick Start (Linux — Phase 1 PWA)

1. Install GStreamer PipeWire source (needed for live ScreenCast capture):
   ```bash
   sudo apt install gstreamer1.0-pipewire
   ```
2. Check system readiness:
   ```bash
   cargo run --release -- --doctor
   ```
3. Run PenBridge (Mirror mode):
   ```bash
   cargo run --release
   ```
   *(Or test without ScreenCast using `--demo`, use `--ip <ADDR>` to select an interface, or enable Extended Display first with `./scripts/enable-virtual-display.sh`.)*
4. On your iPad:
   - First time only: open `http://<laptop-ip>:8080/cert` to install & trust the local HTTPS Root CA (`Settings → General → VPN & Device Management` and `Certificate Trust Settings`).
   - Scan the terminal QR code (or open `https://<laptop-ip>:8443` / `https://<hostname>.local:8443`) in Safari, and optionally tap **Share → Add to Home Screen** for fullscreen PWA mode.

## Phase 2: Native iPadOS App over USB Cable (`usbmuxd`)

For minimum latency without relying on Wi-Fi:

1. **Build the unsigned `.ipa` via GitHub Actions (no Mac required)**:
   - Push this repo to GitHub (`git push`).
   - Open your repository's **Actions** tab → **Build iPadOS IPA (Phase 2)** (`.github/workflows/build-ipa.yml`).
   - Download the `PenBridge-unsigned-ipa` artifact and extract `PenBridge-unsigned.ipa`.
2. **Sideload onto your iPad**:
   - Install `PenBridge-unsigned.ipa` using **SideStore** (on-device) or **AltServer-Linux** (from Linux).
3. **Start `usbmuxd` and PenBridge on Linux**:
   ```bash
   sudo apt install usbmuxd
   sudo systemctl start usbmuxd
   cargo run --release
   ```
4. **Connect via USB cable**:
   - Plug your iPad into your laptop via USB-C / Lightning (tap **Trust** on iPad if prompted) and open the **PenBridge** app.
   - `penbridge-daemon` automatically detects the attached iPad through `/var/run/usbmuxd` and tunnels H.264 video + 240Hz Apple Pencil & gesture packets over TCP port `9473` (`TCP_NODELAY`).
