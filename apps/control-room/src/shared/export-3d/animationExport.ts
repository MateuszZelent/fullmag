import { applyPalette, GIFEncoder, quantize } from "gifenc";
import { ArrayBufferTarget, Muxer } from "mp4-muxer";

import { animationExportBadgeColors } from "@/design/styles/animationExportColors";

import { throwIfExportAborted } from "./export3dTypes";
import { sanitizeExportFilenameStem } from "./plot3dExportHelpers";

export type PlotAnimationFormat = "mp4" | "gif";
export type PlotAnimationFps = 15 | 24 | 30;
export type PlotAnimationDurationSeconds = 2 | 3 | 4;
export type PlotAnimationScale = 1 | 2;

export interface PlotAnimationProgress {
  readonly frameIndex: number;
  readonly totalFrames: number;
  readonly stage: "rendering" | "encoding";
}

export interface PlotAnimationExportOptions {
  readonly format: PlotAnimationFormat;
  readonly fps: PlotAnimationFps;
  readonly durationSeconds: PlotAnimationDurationSeconds;
  readonly scale: PlotAnimationScale;
  readonly includeAnnotations: boolean;
  readonly includePhaseIndicator: boolean;
  readonly filename: string;
  readonly signal?: AbortSignal;
  readonly onProgress?: (progress: PlotAnimationProgress) => void;
}

export interface PlotAnimationExportResult {
  readonly blob: Blob;
  readonly filename: string;
  readonly mimeType: string;
  readonly format: PlotAnimationFormat;
  readonly width: number;
  readonly height: number;
  readonly frameCount: number;
}

export const PLOT_ANIMATION_FORMAT_OPTIONS: readonly (readonly [
  PlotAnimationFormat,
  string,
])[] = [
  ["mp4", "MP4 video (.mp4 · H.264)"],
  ["gif", "Animated GIF (.gif)"],
];

export const PLOT_ANIMATION_MAX_EDGE_MP4 = 1920;
export const PLOT_ANIMATION_MAX_EDGE_GIF = 1280;

const H264_CODEC_CANDIDATES: readonly string[] = [
  "avc1.64002a", // High Profile Level 4.2 (up to 1080p60)
  "avc1.640028", // High Profile Level 4.0 (up to 1080p30)
  "avc1.4d0028", // Main Profile Level 4.0
  "avc1.420028", // Baseline Profile Level 4.0
  "avc1.42001f", // Baseline Profile Level 3.1 (up to 720p30)
  "avc1.42001e", // Baseline Profile Level 3.0
];

const MEDIARECORDER_MP4_MIME_CANDIDATES: readonly string[] = [
  "video/mp4;codecs=avc1.42E01E",
  "video/mp4;codecs=avc1",
  "video/mp4",
];

type AvcVideoEncoderConfig = VideoEncoderConfig & {
  avc?: { format: "annexb" | "avc" };
};

export function resolveAnimationFilename(
  requestedFilename: string | null | undefined,
  format: PlotAnimationFormat,
  fallbackStem = "fullmag-mode-animation",
): string {
  const stem = sanitizeExportFilenameStem(requestedFilename, fallbackStem);
  return `${stem}.${format}`;
}

/**
 * Waits for `count` rendered animation frames during interactive MP4/GIF
 * frame capture, aborting cleanly if the export is cancelled.
 */
export function waitForAnimationFrames(count: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(new DOMException("Export aborted", "AbortError"));
      return;
    }
    let remaining = Math.max(1, count);
    let rafId = 0;
    const onAbort = () => {
      cancelAnimationFrame(rafId);
      reject(new DOMException("Export aborted", "AbortError"));
    };
    signal?.addEventListener("abort", onAbort, { once: true });
    const step = () => {
      if (signal?.aborted) {
        onAbort();
        return;
      }
      remaining -= 1;
      if (remaining <= 0) {
        signal?.removeEventListener("abort", onAbort);
        resolve();
        return;
      }
      rafId = requestAnimationFrame(step);
    };
    rafId = requestAnimationFrame(step);
  });
}

/**
 * Generates `N = fps * durationSeconds` evenly spaced harmonic phase angles in
 * `[0, 2*pi)` so frame `N - 1` transitions seamlessly back to frame `0` on loop
 * without duplicating the `0° = 360°` seam frame.
 */
export function computeAnimationFramePhases(
  fps: number,
  durationSeconds: number,
): number[] {
  const safeFps = Math.max(1, Math.min(60, Math.round(fps)));
  const safeDuration = Math.max(0.5, Math.min(30, durationSeconds));
  const frameCount = Math.max(2, Math.round(safeFps * safeDuration));
  const phases: number[] = [];
  for (let i = 0; i < frameCount; i += 1) {
    phases.push((i / frameCount) * Math.PI * 2);
  }
  return phases;
}

/**
 * Normalizes captured canvas dimensions to bounded, strictly even pixel sizes
 * (`width % 2 === 0 && height % 2 === 0`, both `>= 2`), required by H.264 YUV 4:2:0
 * encoders and helpful for predictable GIF output sizes.
 */
export function resolveEvenAnimationDimensions(
  rawWidth: number,
  rawHeight: number,
  maxEdge: number,
): { readonly width: number; readonly height: number } {
  if (
    !Number.isFinite(rawWidth) ||
    !Number.isFinite(rawHeight) ||
    rawWidth <= 0 ||
    rawHeight <= 0
  ) {
    throw new Error("Animation export failed: captured frame has zero dimensions.");
  }
  const safeMaxEdge = Math.max(2, Math.floor(maxEdge / 2) * 2);
  const longest = Math.max(rawWidth, rawHeight);
  const scale = longest > safeMaxEdge ? safeMaxEdge / longest : 1;
  const scaledW = rawWidth * scale;
  const scaledH = rawHeight * scale;
  const width = Math.max(2, Math.min(safeMaxEdge, Math.floor(scaledW / 2) * 2));
  const height = Math.max(2, Math.min(safeMaxEdge, Math.floor(scaledH / 2) * 2));
  return { width, height };
}

function drawRoundedPill(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  radius: number,
): void {
  const r = Math.min(Math.max(0, radius), w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.arcTo(x + w, y, x + w, y + h, r);
  ctx.arcTo(x + w, y + h, x, y + h, r);
  ctx.arcTo(x, y + h, x, y, r);
  ctx.arcTo(x, y, x + w, y, r);
  ctx.closePath();
}

export function formatAnimationPhaseDegrees(phaseRad: number): string {
  const normalized = ((phaseRad * 180) / Math.PI) % 360;
  const deg = Math.round(normalized < 0 ? normalized + 360 : normalized) % 360;
  return `${String(deg).padStart(3, " ")}°`;
}

/**
 * Draws a crisp, high-contrast scientific HUD badge in the top-left corner showing
 * the optional mode title and instantaneous harmonic phase angle `φ`.
 */
export function drawAnimationOverlayBadge(
  ctx: CanvasRenderingContext2D,
  width: number,
  height: number,
  options: {
    readonly phaseRad: number;
    readonly title?: string | null;
    readonly includePhaseIndicator: boolean;
  },
): void {
  if (!options.includePhaseIndicator && !options.title) return;
  const parts: string[] = [];
  if (options.title && options.title.trim().length > 0) {
    parts.push(options.title.trim());
  }
  if (options.includePhaseIndicator) {
    parts.push(`φ = ${formatAnimationPhaseDegrees(options.phaseRad).trim()}`);
  }
  if (parts.length === 0) return;

  const text = parts.join("  ·  ");
  const fontSize = Math.max(11, Math.min(20, Math.round(Math.min(width, height) * 0.022)));
  const padX = Math.round(fontSize * 0.72);
  const padY = Math.round(fontSize * 0.42);
  const margin = Math.max(10, Math.round(fontSize * 0.85));

  ctx.save();
  ctx.font = `600 ${fontSize}px ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace`;
  const measured = ctx.measureText(text).width;
  const boxW = Math.min(width - margin * 2, Math.ceil(measured) + padX * 2);
  const boxH = fontSize + padY * 2;

  drawRoundedPill(ctx, margin, margin, boxW, boxH, Math.round(fontSize * 0.45));
  ctx.fillStyle = animationExportBadgeColors.background;
  ctx.fill();
  ctx.strokeStyle = animationExportBadgeColors.border;
  ctx.lineWidth = Math.max(1, Math.round(fontSize / 12));
  ctx.stroke();

  ctx.fillStyle = animationExportBadgeColors.text;
  ctx.textBaseline = "middle";
  ctx.textAlign = "left";
  ctx.fillText(text, margin + padX, margin + boxH * 0.5, boxW - padX * 2);
  ctx.restore();
}

/**
 * Encodes an ordered sequence of equal-sized RGBA buffers into a seamlessly looping
 * GIF89a `Blob` using adaptive 256-color quantization (`gifenc`).
 */
export function encodeRgbaFramesToGif({
  width,
  height,
  fps,
  frames,
  signal,
  onFrameEncoded,
}: {
  readonly width: number;
  readonly height: number;
  readonly fps: number;
  readonly frames: readonly (Uint8Array | Uint8ClampedArray)[];
  readonly signal?: AbortSignal;
  readonly onFrameEncoded?: (frameIndex: number, totalFrames: number) => void;
}): Blob {
  if (frames.length === 0) {
    throw new Error("GIF export failed: no frames were captured.");
  }
  const gif = GIFEncoder();
  const delayMs = Math.max(20, Math.round(1000 / Math.max(1, fps)));
  for (let i = 0; i < frames.length; i += 1) {
    throwIfExportAborted(signal);
    const rgba = frames[i]!;
    const palette = quantize(rgba, 256, { format: "rgb565" });
    const indexed = applyPalette(rgba, palette, "rgb565");
    gif.writeFrame(indexed, width, height, {
      palette,
      delay: delayMs,
      repeat: 0,
    });
    onFrameEncoded?.(i + 1, frames.length);
  }
  gif.finish();
  return new Blob([new Uint8Array(gif.bytes())], { type: "image/gif" });
}

async function resolveSupportedH264Config(
  width: number,
  height: number,
  fps: number,
): Promise<AvcVideoEncoderConfig | null> {
  if (typeof VideoEncoder === "undefined" || typeof VideoFrame === "undefined") {
    return null;
  }
  // Target crisp scientific visualization bitrate (~0.18 bits/pixel/frame, bounded 2.5–16 Mbps)
  const bitrate = Math.max(
    2_500_000,
    Math.min(16_000_000, Math.round(width * height * fps * 0.18)),
  );
  for (const codec of H264_CODEC_CANDIDATES) {
    const candidate: AvcVideoEncoderConfig = {
      codec,
      width,
      height,
      bitrate,
      framerate: fps,
      avc: { format: "avc" },
    };
    try {
      const support = await VideoEncoder.isConfigSupported(candidate);
      if (support.supported) {
        return (support.config as AvcVideoEncoderConfig | undefined) ?? candidate;
      }
    } catch {
      // Try next H.264 profile/level
    }
  }
  return null;
}

function resolveSupportedMediaRecorderMp4Mime(): string | null {
  if (typeof MediaRecorder === "undefined" || typeof MediaRecorder.isTypeSupported !== "function") {
    return null;
  }
  for (const mime of MEDIARECORDER_MP4_MIME_CANDIDATES) {
    try {
      if (MediaRecorder.isTypeSupported(mime)) return mime;
    } catch {
      // Try next MIME type
    }
  }
  return null;
}

function sleep(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(new DOMException("Export aborted", "AbortError"));
      return;
    }
    const timer = globalThis.setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    const onAbort = () => {
      globalThis.clearTimeout(timer);
      reject(new DOMException("Export aborted", "AbortError"));
    };
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

async function exportWithMediaRecorderMp4({
  canvas,
  ctx,
  width,
  height,
  fps,
  phases,
  includePhaseIndicator,
  titleOverlay,
  renderPhaseFrame,
  signal,
  onProgress,
  mimeType,
}: {
  readonly canvas: HTMLCanvasElement;
  readonly ctx: CanvasRenderingContext2D;
  readonly width: number;
  readonly height: number;
  readonly fps: number;
  readonly phases: readonly number[];
  readonly includePhaseIndicator: boolean;
  readonly titleOverlay?: string | null;
  readonly renderPhaseFrame: (
    phaseRad: number,
    frameIndex: number,
    totalFrames: number,
  ) => Promise<HTMLCanvasElement>;
  readonly signal?: AbortSignal;
  readonly onProgress?: (progress: PlotAnimationProgress) => void;
  readonly mimeType: string;
}): Promise<Blob> {
  if (typeof canvas.captureStream !== "function") {
    throw new Error(
      "MP4 export is unavailable in this browser (WebCodecs VideoEncoder and canvas.captureStream are unsupported). Try Animated GIF instead.",
    );
  }
  const stream = canvas.captureStream(fps);
  const chunks: Blob[] = [];
  const recorder = new MediaRecorder(stream, {
    mimeType,
    videoBitsPerSecond: Math.max(2_500_000, Math.min(14_000_000, Math.round(width * height * fps * 0.16))),
  });

  const stopped = new Promise<Blob>((resolve, reject) => {
    recorder.ondataavailable = (event) => {
      if (event.data && event.data.size > 0) chunks.push(event.data);
    };
    recorder.onerror = () => {
      reject(new Error("MP4 export failed while recording canvas frames."));
    };
    recorder.onstop = () => {
      resolve(new Blob(chunks, { type: "video/mp4" }));
    };
  });

  const frameDelayMs = Math.max(16, Math.round(1000 / fps));
  try {
    recorder.start();
    for (let i = 0; i < phases.length; i += 1) {
      throwIfExportAborted(signal);
      const phaseRad = phases[i]!;
      onProgress?.({ frameIndex: i + 1, totalFrames: phases.length, stage: "rendering" });
      const source = await renderPhaseFrame(phaseRad, i, phases.length);
      throwIfExportAborted(signal);
      ctx.clearRect(0, 0, width, height);
      ctx.drawImage(source, 0, 0, width, height);
      drawAnimationOverlayBadge(ctx, width, height, {
        phaseRad,
        title: titleOverlay,
        includePhaseIndicator,
      });
      await sleep(frameDelayMs, signal);
    }
    onProgress?.({ frameIndex: phases.length, totalFrames: phases.length, stage: "encoding" });
    recorder.stop();
    return await stopped;
  } catch (error) {
    if (recorder.state !== "inactive") {
      try {
        recorder.stop();
      } catch {
        // ignore cleanup stop errors
      }
    }
    throw error;
  } finally {
    for (const track of stream.getTracks()) {
      track.stop();
    }
  }
}

/**
 * Deterministically steps through one full `[0, 2*pi)` harmonic phase cycle,
 * captures each frame via `renderPhaseFrame`, composites optional phase/title
 * overlays at even pixel dimensions, and streams frames directly into either
 * H.264 MP4 (`WebCodecs VideoEncoder` + `mp4-muxer`, with `MediaRecorder`
 * fallback) or looping GIF89a (`gifenc`) in bounded `O(1)` memory.
 */
export async function exportAnimatedModeSequence({
  format,
  fps,
  durationSeconds,
  includePhaseIndicator,
  titleOverlay,
  filename,
  fallbackStem = "fullmag-mode-animation",
  renderPhaseFrame,
  signal,
  onProgress,
}: {
  readonly format: PlotAnimationFormat;
  readonly fps: PlotAnimationFps;
  readonly durationSeconds: PlotAnimationDurationSeconds;
  readonly includePhaseIndicator: boolean;
  readonly titleOverlay?: string | null;
  readonly filename?: string | null;
  readonly fallbackStem?: string;
  readonly renderPhaseFrame: (
    phaseRad: number,
    frameIndex: number,
    totalFrames: number,
  ) => Promise<HTMLCanvasElement>;
  readonly signal?: AbortSignal;
  readonly onProgress?: (progress: PlotAnimationProgress) => void;
}): Promise<PlotAnimationExportResult> {
  throwIfExportAborted(signal);
  const phases = computeAnimationFramePhases(fps, durationSeconds);
  const totalFrames = phases.length;
  const resolvedFilename = resolveAnimationFilename(filename, format, fallbackStem);
  const maxEdge = format === "gif" ? PLOT_ANIMATION_MAX_EDGE_GIF : PLOT_ANIMATION_MAX_EDGE_MP4;

  // Render first frame to lock normalized even output dimensions.
  onProgress?.({ frameIndex: 1, totalFrames, stage: "rendering" });
  const firstSource = await renderPhaseFrame(phases[0]!, 0, totalFrames);
  throwIfExportAborted(signal);

  const { width, height } = resolveEvenAnimationDimensions(
    firstSource.width,
    firstSource.height,
    maxEdge,
  );
  const ownerDoc = firstSource.ownerDocument ?? document;
  const outputCanvas = ownerDoc.createElement("canvas");
  outputCanvas.width = width;
  outputCanvas.height = height;
  const ctx = outputCanvas.getContext("2d", { willReadFrequently: format === "gif" });
  if (!ctx) {
    throw new Error("Animation export failed: could not allocate 2D compositor context.");
  }
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = "high";

  const compositeFrame = (source: HTMLCanvasElement, phaseRad: number) => {
    ctx.clearRect(0, 0, width, height);
    ctx.drawImage(source, 0, 0, width, height);
    drawAnimationOverlayBadge(ctx, width, height, {
      phaseRad,
      title: titleOverlay,
      includePhaseIndicator,
    });
  };

  if (format === "gif") {
    const gif = GIFEncoder();
    const delayMs = Math.max(20, Math.round(1000 / fps));
    for (let i = 0; i < totalFrames; i += 1) {
      throwIfExportAborted(signal);
      const phaseRad = phases[i]!;
      const source =
        i === 0
          ? firstSource
          : (onProgress?.({ frameIndex: i + 1, totalFrames, stage: "rendering" }),
            await renderPhaseFrame(phaseRad, i, totalFrames));
      throwIfExportAborted(signal);
      compositeFrame(source, phaseRad);
      const imageData = ctx.getImageData(0, 0, width, height);
      const palette = quantize(imageData.data, 256, { format: "rgb565" });
      const indexed = applyPalette(imageData.data, palette, "rgb565");
      gif.writeFrame(indexed, width, height, {
        palette,
        delay: delayMs,
        repeat: 0,
      });
    }
    onProgress?.({ frameIndex: totalFrames, totalFrames, stage: "encoding" });
    gif.finish();
    const blob = new Blob([new Uint8Array(gif.bytes())], { type: "image/gif" });
    return {
      blob,
      filename: resolvedFilename,
      mimeType: "image/gif",
      format,
      width,
      height,
      frameCount: totalFrames,
    };
  }

  // MP4 path: prefer deterministic WebCodecs VideoEncoder + mp4-muxer
  const h264Config = await resolveSupportedH264Config(width, height, fps);
  if (h264Config) {
    const target = new ArrayBufferTarget();
    const muxer = new Muxer({
      target,
      video: {
        codec: "avc",
        width,
        height,
      },
      fastStart: "in-memory",
      firstTimestampBehavior: "offset",
    });

    let encoderError: Error | null = null;
    const encoder = new VideoEncoder({
      output: (chunk, meta) => {
        muxer.addVideoChunk(chunk, meta);
      },
      error: (err) => {
        encoderError = err instanceof Error ? err : new Error(String(err));
      },
    });

    const frameDurationUs = Math.round(1_000_000 / fps);
    try {
      encoder.configure(h264Config);
      for (let i = 0; i < totalFrames; i += 1) {
        throwIfExportAborted(signal);
        if (encoderError) throw encoderError;
        const phaseRad = phases[i]!;
        const source =
          i === 0
            ? firstSource
            : (onProgress?.({ frameIndex: i + 1, totalFrames, stage: "rendering" }),
              await renderPhaseFrame(phaseRad, i, totalFrames));
        throwIfExportAborted(signal);
        compositeFrame(source, phaseRad);

        const timestampUs = Math.round((i * 1_000_000) / fps);
        const videoFrame = new VideoFrame(outputCanvas, {
          timestamp: timestampUs,
          duration: frameDurationUs,
        });
        try {
          encoder.encode(videoFrame, { keyFrame: i === 0 || i % fps === 0 });
        } finally {
          videoFrame.close();
        }
        // Yield briefly under encoder backpressure so UI progress stays responsive.
        while (encoder.encodeQueueSize > 6) {
          throwIfExportAborted(signal);
          if (encoderError) throw encoderError;
          await sleep(4, signal);
        }
      }
      onProgress?.({ frameIndex: totalFrames, totalFrames, stage: "encoding" });
      await encoder.flush();
      if (encoderError) throw encoderError;
      muxer.finalize();
      const blob = new Blob([new Uint8Array(target.buffer)], { type: "video/mp4" });
      return {
        blob,
        filename: resolvedFilename,
        mimeType: "video/mp4",
        format,
        width,
        height,
        frameCount: totalFrames,
      };
    } finally {
      try {
        if (encoder.state !== "closed") encoder.close();
      } catch {
        // ignore close errors during abort/failure cleanup
      }
    }
  }

  // Fallback path: MediaRecorder native video/mp4 (e.g. Safari/Chromium without WebCodecs H.264)
  const fallbackMime = resolveSupportedMediaRecorderMp4Mime();
  if (fallbackMime) {
    const blob = await exportWithMediaRecorderMp4({
      canvas: outputCanvas,
      ctx,
      width,
      height,
      fps,
      phases,
      includePhaseIndicator,
      titleOverlay,
      renderPhaseFrame: async (phaseRad, index, total) =>
        index === 0 ? firstSource : renderPhaseFrame(phaseRad, index, total),
      signal,
      onProgress,
      mimeType: fallbackMime,
    });
    return {
      blob,
      filename: resolvedFilename,
      mimeType: "video/mp4",
      format,
      width,
      height,
      frameCount: totalFrames,
    };
  }

  throw new Error(
    "MP4 (H.264) encoding is not supported in this browser (no WebCodecs H.264 or MediaRecorder MP4 support). Switch format to Animated GIF (.gif) or use Chrome/Edge/Safari.",
  );
}
