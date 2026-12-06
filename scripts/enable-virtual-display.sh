#!/usr/bin/env bash
set -euo pipefail

# Enables a virtual display via the Linux kernel `vkms` DRM module
# so COSMIC Wayland exposes a second monitor you can extend onto your iPad.

RES="${1:-2048x1536}"
RATE="${2:-60}"

if ! ls /sys/class/drm/card*-Virtual-* >/dev/null 2>&1; then
  echo "Loading vkms kernel module (requires sudo)..."
  sudo modprobe vkms
  sleep 1
fi

VIRTUAL_HEAD=$(cosmic-randr list | awk '/^Virtual-/{print $1; exit}')
if [ -z "${VIRTUAL_HEAD}" ]; then
  echo "No Virtual-* output reported by cosmic-randr yet. Try toggling displays in COSMIC Settings."
  cosmic-randr list
  exit 1
fi

PRIMARY_WIDTH=$(cosmic-randr list | awk '/^eDP-/{found=1} found && /Mode:/{split($2,a,"x"); print a[1]; exit}')
OFFSET_X="${PRIMARY_WIDTH:-1920}"

echo "Enabling ${VIRTUAL_HEAD} at ${RES}@${RATE} positioned at (${OFFSET_X}, 0)..."
cosmic-randr enable "${VIRTUAL_HEAD}" || true
cosmic-randr mode "${VIRTUAL_HEAD}" "${RES}" --refresh "${RATE}" || true
cosmic-randr position "${VIRTUAL_HEAD}" "${OFFSET_X}" 0 || true

echo "Done. Start PenBridge with: cargo run --release -- --output ${VIRTUAL_HEAD}"
