import { VideoFrameType } from "../proto.js";

const HIGH_PROFILES = new Set([100, 110, 122, 244]);

function hex2(n) {
  return (n & 0xff).toString(16).toUpperCase().padStart(2, "0");
}

function bytesToHex(bytes) {
  let out = "";
  for (let i = 0; i < bytes.length; i++) {
    out += hex2(bytes[i]);
  }
  return out;
}

/**
 * Splits an Annex-B H.264 byte stream (3-byte or 4-byte start codes) into raw NAL units.
 * @param {Uint8Array} bytes
 * @returns {Uint8Array[]}
 */
export function parseAnnexBNals(bytes) {
  if (!bytes || bytes.length < 4) return [];
  const nals = [];
  let nalStart = -1;

  for (let i = 0; i + 2 < bytes.length; i++) {
    let scLen = 0;
    if (
      i + 3 < bytes.length &&
      bytes[i] === 0 &&
      bytes[i + 1] === 0 &&
      bytes[i + 2] === 0 &&
      bytes[i + 3] === 1
    ) {
      scLen = 4;
    } else if (bytes[i] === 0 && bytes[i + 1] === 0 && bytes[i + 2] === 1) {
      scLen = 3;
    }

    if (scLen > 0) {
      if (nalStart >= 0 && i > nalStart) {
        nals.push(bytes.subarray(nalStart, i));
      }
      nalStart = i + scLen;
      i += scLen - 1;
    }
  }

  if (nalStart >= 0 && nalStart < bytes.length) {
    nals.push(bytes.subarray(nalStart));
  }
  return nals;
}

/**
 * Builds an RFC 6381 `avc1.XXYYZZ` codec string from a raw SPS NAL unit (without start code).
 * @param {Uint8Array} sps
 * @returns {string | null}
 */
export function codecStringFromSps(sps) {
  if (!sps || sps.length < 4 || (sps[0] & 0x1f) !== 7) {
    return null;
  }
  return `avc1.${hex2(sps[1])}${hex2(sps[2])}${hex2(sps[3])}`;
}

/**
 * Builds an ISO/IEC 14496-15 AVCDecoderConfigurationRecord (`avcC`) from SPS and PPS NAL units.
 * Required by Safari / VideoToolbox WebCodecs `VideoDecoder.configure({ description })`.
 * @param {Uint8Array[]} spsList
 * @param {Uint8Array[]} ppsList
 * @returns {Uint8Array | null}
 */
export function buildAvccDescription(spsList, ppsList) {
  if (!spsList?.length || !ppsList?.length) return null;
  const sps0 = spsList[0];
  if (!sps0 || sps0.length < 4) return null;

  const spsCount = Math.min(spsList.length, 31);
  const ppsCount = Math.min(ppsList.length, 255);
  const hasProfileExt = HIGH_PROFILES.has(sps0[1]);

  let totalLen = 6 + 1 + (hasProfileExt ? 4 : 0);
  for (let i = 0; i < spsCount; i++) totalLen += 2 + spsList[i].length;
  for (let i = 0; i < ppsCount; i++) totalLen += 2 + ppsList[i].length;

  const out = new Uint8Array(totalLen);
  let offset = 0;
  out[offset++] = 1; // configurationVersion
  out[offset++] = sps0[1]; // AVCProfileIndication
  out[offset++] = sps0[2]; // profile_compatibility
  out[offset++] = sps0[3]; // AVCLevelIndication
  out[offset++] = 0xff; // 6 reserved bits (1s) + lengthSizeMinusOne (3 -> 4-byte lengths)
  out[offset++] = 0xe0 | spsCount;

  for (let i = 0; i < spsCount; i++) {
    const sps = spsList[i];
    out[offset++] = (sps.length >> 8) & 0xff;
    out[offset++] = sps.length & 0xff;
    out.set(sps, offset);
    offset += sps.length;
  }

  out[offset++] = ppsCount;
  for (let i = 0; i < ppsCount; i++) {
    const pps = ppsList[i];
    out[offset++] = (pps.length >> 8) & 0xff;
    out[offset++] = pps.length & 0xff;
    out.set(pps, offset);
    offset += pps.length;
  }

  if (hasProfileExt) {
    out[offset++] = 0xfd; // chroma_format_idc = 1 (4:2:0)
    out[offset++] = 0xf8; // bit_depth_luma_minus8 = 0
    out[offset++] = 0xf8; // bit_depth_chroma_minus8 = 0
    out[offset++] = 0x00; // numOfSequenceParameterSetExt = 0
  }

  return out;
}

/**
 * Converts parsed Annex-B NAL units into a 4-byte length-prefixed AVCC chunk payload.
 * @param {Uint8Array[]} nals
 * @param {{ includeParameterSets?: boolean }} [options]
 * @returns {Uint8Array | null}
 */
export function annexBToAvcc(nals, { includeParameterSets = false } = {}) {
  const kept = [];
  let totalLen = 0;
  for (let i = 0; i < nals.length; i++) {
    const nal = nals[i];
    if (!nal || nal.length === 0) continue;
    const nalType = nal[0] & 0x1f;
    if (nalType === 9) continue; // Drop AUD
    if (!includeParameterSets && (nalType === 7 || nalType === 8)) continue;
    kept.push(nal);
    totalLen += 4 + nal.length;
  }

  if (kept.length === 0) return null;

  const out = new Uint8Array(totalLen);
  let offset = 0;
  for (let i = 0; i < kept.length; i++) {
    const nal = kept[i];
    const len = nal.length;
    out[offset++] = (len >>> 24) & 0xff;
    out[offset++] = (len >>> 16) & 0xff;
    out[offset++] = (len >>> 8) & 0xff;
    out[offset++] = len & 0xff;
    out.set(nal, offset);
    offset += len;
  }
  return out;
}

/**
 * Parses an Annex-B frame/config payload and extracts SPS/PPS, codec string, and avcC description.
 * @param {Uint8Array} annexBBytes
 */
export function extractAvcStreamInfo(annexBBytes) {
  const nals = parseAnnexBNals(annexBBytes);
  const spsList = [];
  const ppsList = [];
  let hasIdr = false;

  for (let i = 0; i < nals.length; i++) {
    const nal = nals[i];
    const nalType = nal[0] & 0x1f;
    if (nalType === 7) spsList.push(nal);
    else if (nalType === 8) ppsList.push(nal);
    else if (nalType === 5) hasIdr = true;
  }

  const codec = spsList.length > 0 ? codecStringFromSps(spsList[0]) : null;
  const description = buildAvccDescription(spsList, ppsList);
  return { nals, spsList, ppsList, codec, description, hasIdr };
}

/**
 * Hardware-accelerated low-latency H.264 WebCodecs video decoder rendered to `<canvas>`.
 */
export class H264CanvasDecoder {
  constructor(canvas, onFpsSample, onRequestKeyframe, onStatus) {
    this.canvas = canvas;
    this.ctx = canvas?.getContext?.("2d", { alpha: false, desynchronized: true }) || null;
    this.onFpsSample = onFpsSample;
    this.onRequestKeyframe = onRequestKeyframe;
    this.onStatus = onStatus;

    this.decoder = null;
    this.hasKeyframe = false;
    this.hasRenderedFrame = false;
    this.decodedFrameCount = 0;
    this.droppedBeforeKeyframe = 0;
    this.lastTimestampUs = -1;

    this.videoWidth = 1920;
    this.videoHeight = 1200;
    this.videoRect = {
      x: 0,
      y: 0,
      width: canvas?.clientWidth || 1,
      height: canvas?.clientHeight || 1,
    };
    this.frameCount = 0;
    this.lastFpsAt = typeof performance !== "undefined" ? performance.now() : Date.now();
    this.pendingFrame = null;
    this.rafScheduled = false;
    this.isDrawing = false;

    this.streamMode = "avcc";
    this.triedAnnexBFallback = false;
    this.lastSps = null;
    this.lastPps = null;
    this.codec = null;
    this.configKey = null;
    this.lastStatus = "";
    this.lastOverlayAt = 0;

    this.resize();
    if (typeof window !== "undefined") {
      this._onViewportResize = () => this.resize();
      window.visualViewport?.addEventListener?.("resize", this._onViewportResize);
      if (typeof ResizeObserver !== "undefined" && this.canvas) {
        this._resizeObserver = new ResizeObserver(() => this.resize());
        this._resizeObserver.observe(this.canvas);
      }
    }
    if (!this.isSupported()) {
      this.setStatus("WebCodecs unavailable (open over HTTPS on iPadOS 16.4+)", true);
    } else {
      this.setStatus("Waiting for host video stream...", true);
    }
  }

  isSupported() {
    return typeof VideoDecoder !== "undefined" && typeof EncodedVideoChunk !== "undefined";
  }

  setStatus(message, drawOverlay = false) {
    if (message && message !== this.lastStatus) {
      this.lastStatus = message;
      this.onStatus?.(message);
    }
    if (drawOverlay && !this.hasRenderedFrame) {
      this.drawStatusOverlay(message);
    }
  }

  drawStatusOverlay(message) {
    if (!this.ctx || !this.canvas || typeof this.ctx.fillText !== "function") return;
    const now = typeof performance !== "undefined" ? performance.now() : Date.now();
    if (now - this.lastOverlayAt < 120) return;
    this.lastOverlayAt = now;

    const w = this.canvas.width || 1;
    const h = this.canvas.height || 1;
    const dpr = typeof window !== "undefined" ? Math.min(window.devicePixelRatio || 1, 2) : 1;

    this.ctx.save();
    this.ctx.fillStyle = "#0b0d12";
    this.ctx.fillRect(0, 0, w, h);

    this.ctx.fillStyle = "#cbd5e1";
    this.ctx.font = `${Math.round(14 * dpr)}px -apple-system, BlinkMacSystemFont, sans-serif`;
    this.ctx.textAlign = "center";
    this.ctx.textBaseline = "middle";
    this.ctx.fillText(message || "Waiting for video...", w / 2, h / 2);
    this.ctx.restore();
  }

  getViewportCssSize() {
    if (!this.canvas) return { width: 1, height: 1 };
    const rect =
      typeof this.canvas.getBoundingClientRect === "function"
        ? this.canvas.getBoundingClientRect()
        : null;
    let w = Math.round((this.canvas.clientWidth > 0 ? this.canvas.clientWidth : rect?.width) || 1);
    let h = Math.round((this.canvas.clientHeight > 0 ? this.canvas.clientHeight : rect?.height) || 1);
    if (typeof window !== "undefined" && window.visualViewport) {
      const vv = window.visualViewport;
      if (vv.width > 0 && vv.width + 2 < w) w = Math.round(vv.width);
      if (vv.height > 0 && vv.height + 2 < h) h = Math.round(vv.height);
    }
    return {
      width: Math.max(1, w),
      height: Math.max(1, h),
    };
  }

  resize() {
    if (!this.canvas) return;
    const dpr = typeof window !== "undefined" ? Math.min(window.devicePixelRatio || 1, 2) : 1;
    const { width: w, height: h } = this.getViewportCssSize();
    const targetW = Math.round(w * dpr);
    const targetH = Math.round(h * dpr);
    if (this.canvas.width !== targetW || this.canvas.height !== targetH) {
      this.canvas.width = targetW;
      this.canvas.height = targetH;
    }
    this.updateVideoRect(w, h);
    if (!this.hasRenderedFrame && this.lastStatus) {
      this.lastOverlayAt = 0;
      this.drawStatusOverlay(this.lastStatus);
    }
  }

  updateVideoRect(cssW, cssH) {
    const vw = this.videoWidth || cssW;
    const vh = this.videoHeight || cssH;
    const scale = Math.min(cssW / vw, cssH / vh);
    const drawW = vw * scale;
    const drawH = vh * scale;
    this.videoRect = {
      x: (cssW - drawW) / 2,
      y: (cssH - drawH) / 2,
      width: drawW,
      height: drawH,
    };
  }

  /**
   * Converts client CSS `(clientX, clientY)` into `[0..1, 0..1]` inside the streamed screen rect.
   */
  clientToVideoNorm(clientX, clientY) {
    const rect = this.canvas.getBoundingClientRect();
    const localX = clientX - rect.left;
    const localY = clientY - rect.top;
    const vr = this.videoRect;
    const xNorm = Math.max(0, Math.min(1, (localX - vr.x) / Math.max(1, vr.width)));
    const yNorm = Math.max(0, Math.min(1, (localY - vr.y) / Math.max(1, vr.height)));
    return [xNorm, yNorm];
  }

  ensureConfigured(width, height) {
    if (width > 0 && height > 0 && (width !== this.videoWidth || height !== this.videoHeight)) {
      this.videoWidth = width;
      this.videoHeight = height;
      const { width: cssW, height: cssH } = this.getViewportCssSize();
      this.updateVideoRect(cssW, cssH);
    }
    if (!this.isSupported()) return false;

    const codec = (this.lastSps && codecStringFromSps(this.lastSps)) || this.codec || "avc1.42C032";
    this.codec = codec;

    const useAvcc = this.streamMode === "avcc" && this.lastSps && this.lastPps;
    const description = useAvcc ? buildAvccDescription([this.lastSps], [this.lastPps]) : null;
    const nextConfigKey = `${useAvcc && description ? "avcc" : "annexb"}:${codec}:${
      description ? bytesToHex(description) : "none"
    }`;

    if (
      this.decoder &&
      this.decoder.state === "configured" &&
      this.configKey === nextConfigKey
    ) {
      return true;
    }

    if (!this.decoder || this.decoder.state === "closed") {
      this.decoder = new VideoDecoder({
        output: (frame) => {
          if (this.pendingFrame) {
            try {
              this.pendingFrame.close();
            } catch (_) {}
            this.pendingFrame = null;
          }
          if (!this.isDrawing && !this.rafScheduled) {
            this.isDrawing = true;
            try {
              this.drawFrame(frame);
            } finally {
              this.isDrawing = false;
            }
            return;
          }
          this.pendingFrame = frame;
          if (!this.rafScheduled) {
            this.rafScheduled = true;
            const raf =
              typeof requestAnimationFrame === "function"
                ? requestAnimationFrame
                : (cb) => setTimeout(cb, 0);
            raf(() => this.drawPendingFrame());
          }
        },
        error: (err) => {
          console.warn("VideoDecoder error, resetting:", err);
          if (this.streamMode === "avcc" && this.decodedFrameCount === 0 && !this.triedAnnexBFallback) {
            this.triedAnnexBFallback = true;
            this.streamMode = "annexb";
            this.reset({ preserveParams: true, preserveStatus: true });
            this.setStatus(`Retrying H.264 stream (${codec}, Annex-B)...`, true);
          } else {
            this.reset({ preserveParams: true, preserveStatus: true });
            this.setStatus(`Decoder error (${err?.message || "resetting"})...`, true);
          }
          this.onRequestKeyframe?.();
        },
      });
    }

    const baseConfig = {
      codec,
      optimizeForLatency: true,
    };
    if (description) {
      baseConfig.description = description;
    }

    try {
      this.decoder.configure({
        ...baseConfig,
        hardwareAcceleration: "prefer-hardware",
      });
    } catch (_) {
      try {
        this.decoder.configure(baseConfig);
      } catch (err) {
        if (description && !this.triedAnnexBFallback) {
          this.triedAnnexBFallback = true;
          this.streamMode = "annexb";
          this.configKey = null;
          this.setStatus(`Retrying H.264 stream (${codec}, Annex-B)...`, true);
          this.decoder.configure({ codec, optimizeForLatency: true });
          this.configKey = `annexb:${codec}:none`;
          return true;
        }
        this.setStatus(`Decoder configure failed: ${err?.message || err}`, true);
        return false;
      }
    }

    this.configKey = nextConfigKey;
    if (!this.hasRenderedFrame) {
      this.setStatus(
        `Decoding ${codec} (${description ? "AVCC" : "Annex-B"})...`,
        true
      );
    }
    return true;
  }

  decode(frame) {
    if (!frame || !frame.payload || !this.isSupported()) return;

    const info = extractAvcStreamInfo(frame.payload);
    if (info.spsList.length > 0) {
      this.lastSps = new Uint8Array(info.spsList[info.spsList.length - 1]);
    }
    if (info.ppsList.length > 0) {
      this.lastPps = new Uint8Array(info.ppsList[info.ppsList.length - 1]);
    }

    if (frame.frameType === VideoFrameType.Config) {
      return;
    }

    const isKey = frame.frameType === VideoFrameType.Idr || info.hasIdr;
    if (!this.hasKeyframe) {
      if (!isKey) {
        this.droppedBeforeKeyframe += 1;
        if (this.droppedBeforeKeyframe === 1 || this.droppedBeforeKeyframe % 30 === 0) {
          this.setStatus("Waiting for keyframe (SPS/PPS/IDR)...", true);
          this.onRequestKeyframe?.();
        }
        return;
      }
      this.hasKeyframe = true;
      this.droppedBeforeKeyframe = 0;
    }

    if (!this.ensureConfigured(frame.width, frame.height)) {
      return;
    }
    if (!this.decoder || this.decoder.state !== "configured") return;

    // Keep latency tight: if decoder queue backs up, drop delta frames.
    if (!isKey && this.decoder.decodeQueueSize > 3) {
      return;
    }

    const useAvcc = this.streamMode === "avcc" && this.lastSps && this.lastPps;
    const chunkData = useAvcc
      ? annexBToAvcc(info.nals, { includeParameterSets: false })
      : frame.payload;
    if (!chunkData || chunkData.byteLength === 0) {
      return;
    }

    let tsUs = Math.max(0, Math.round((frame.timestampMs || 0) * 1000));
    if (tsUs <= this.lastTimestampUs) {
      tsUs = this.lastTimestampUs + 1;
    }
    this.lastTimestampUs = tsUs;

    try {
      this.decoder.decode(
        new EncodedVideoChunk({
          type: isKey ? "key" : "delta",
          timestamp: tsUs,
          data: chunkData,
        })
      );
    } catch (e) {
      console.warn("Decode chunk error:", e);
      this.reset({ preserveParams: true, preserveStatus: true });
      this.setStatus(`Decode error: ${e?.message || e}`, true);
      this.onRequestKeyframe?.();
    }
  }

  drawPendingFrame() {
    this.rafScheduled = false;
    const frame = this.pendingFrame;
    this.pendingFrame = null;
    if (!frame) return;
    this.drawFrame(frame);
  }

  drawFrame(frame) {
    if (!frame) return;

    let drew = false;
    try {
      const frameW = frame.displayWidth || frame.visibleRect?.width || frame.codedWidth || 0;
      const frameH = frame.displayHeight || frame.visibleRect?.height || frame.codedHeight || 0;
      let needsResize = false;
      if (frameW > 0 && frameH > 0 && (frameW !== this.videoWidth || frameH !== this.videoHeight)) {
        this.videoWidth = frameW;
        this.videoHeight = frameH;
        needsResize = true;
      }

      if (!this.ctx || !this.canvas) {
        return;
      }

      const dpr = typeof window !== "undefined" ? Math.min(window.devicePixelRatio || 1, 2) : 1;
      const { width: cssW, height: cssH } = this.getViewportCssSize();
      const targetW = Math.round(cssW * dpr);
      const targetH = Math.round(cssH * dpr);
      if (
        needsResize ||
        this.canvas.width === 0 ||
        this.canvas.height === 0 ||
        Math.abs(this.canvas.width - targetW) > 1 ||
        Math.abs(this.canvas.height - targetH) > 1
      ) {
        this.resize();
      }

      const vr = this.videoRect;
      this.ctx.fillStyle = "#0b0d12";
      this.ctx.fillRect(0, 0, this.canvas.width, this.canvas.height);

      const sr = frame.visibleRect;
      if (sr && (sr.x !== 0 || sr.y !== 0) && sr.width > 0 && sr.height > 0) {
        try {
          this.ctx.drawImage(
            frame,
            sr.x,
            sr.y,
            sr.width,
            sr.height,
            vr.x * dpr,
            vr.y * dpr,
            vr.width * dpr,
            vr.height * dpr
          );
        } catch (_) {
          this.ctx.drawImage(
            frame,
            vr.x * dpr,
            vr.y * dpr,
            vr.width * dpr,
            vr.height * dpr
          );
        }
      } else {
        this.ctx.drawImage(
          frame,
          vr.x * dpr,
          vr.y * dpr,
          vr.width * dpr,
          vr.height * dpr
        );
      }
      drew = true;
    } catch (err) {
      console.warn("drawPendingFrame error:", err);
      this.setStatus(`Render error: ${err?.message || err}`, false);
    } finally {
      try {
        frame.close();
      } catch (_) {}
    }

    if (!drew) return;

    const wasFirstFrame = !this.hasRenderedFrame;
    this.hasRenderedFrame = true;
    this.decodedFrameCount += 1;
    if (wasFirstFrame) {
      this.setStatus(
        `Streaming ${this.videoWidth}×${this.videoHeight} (${this.codec || "H.264"})`,
        false
      );
    }

    this.frameCount += 1;
    const now = typeof performance !== "undefined" ? performance.now() : Date.now();
    if (now - this.lastFpsAt >= 1000) {
      const fps = (this.frameCount * 1000) / (now - this.lastFpsAt);
      this.onFpsSample?.(fps);
      this.frameCount = 0;
      this.lastFpsAt = now;
    }
  }

  reset({ preserveParams = false, preserveStatus = false } = {}) {
    this.hasKeyframe = false;
    this.hasRenderedFrame = false;
    this.decodedFrameCount = 0;
    this.droppedBeforeKeyframe = 0;
    this.lastTimestampUs = -1;
    this.configKey = null;
    if (!preserveParams) {
      this.lastSps = null;
      this.lastPps = null;
      this.codec = null;
    }
    if (this.pendingFrame) {
      this.pendingFrame.close();
      this.pendingFrame = null;
    }
    if (this.decoder) {
      try {
        this.decoder.close();
      } catch (_) {}
      this.decoder = null;
    }
    if (!preserveStatus && this.isSupported()) {
      this.setStatus("Waiting for host video stream...", true);
    }
  }
}
