import { afterEach, describe, expect, it, vi } from "vitest";

import {
  computeAnimationFramePhases,
  encodeRgbaFramesToGif,
  exportAnimatedModeSequence,
  formatAnimationPhaseDegrees,
  resolveAnimationFilename,
  resolveEvenAnimationDimensions,
} from "./animationExport";

function makeSyntheticRgbaFrame(width: number, height: number, phaseOffset: number): Uint8ClampedArray {
  const data = new Uint8ClampedArray(width * height * 4);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const idx = (y * width + x) * 4;
      const wave = 0.5 + 0.5 * Math.sin((x / width) * Math.PI * 2 + phaseOffset);
      data[idx] = Math.round(wave * 240);
      data[idx + 1] = Math.round((1 - wave) * 180);
      data[idx + 2] = Math.round((y / height) * 220);
      data[idx + 3] = 255;
    }
  }
  return data;
}

function makeFakeCanvas(width: number, height: number, fillValue: number): HTMLCanvasElement {
  const rgba = makeSyntheticRgbaFrame(width, height, fillValue);
  const ctx = {
    imageSmoothingEnabled: true,
    imageSmoothingQuality: "high",
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    font: "",
    textBaseline: "alphabetic",
    textAlign: "left",
    clearRect: vi.fn(),
    drawImage: vi.fn(),
    getImageData: vi.fn(() => ({ data: rgba, width, height })),
    measureText: vi.fn((text: string) => ({ width: text.length * 7 })),
    beginPath: vi.fn(),
    moveTo: vi.fn(),
    arcTo: vi.fn(),
    closePath: vi.fn(),
    fill: vi.fn(),
    stroke: vi.fn(),
    fillText: vi.fn(),
    save: vi.fn(),
    restore: vi.fn(),
  };

  const createdCanvas = {
    width,
    height,
    getContext: vi.fn(() => ctx),
  };

  return {
    width,
    height,
    ownerDocument: {
      createElement: vi.fn(() => createdCanvas),
    },
  } as unknown as HTMLCanvasElement;
}

describe("animationExport (MP4 & GIF deterministic mode animation)", () => {
  const origVideoEncoder = globalThis.VideoEncoder;
  const origVideoFrame = globalThis.VideoFrame;
  const origEncodedVideoChunk = globalThis.EncodedVideoChunk;

  afterEach(() => {
    (globalThis as Record<string, unknown>).VideoEncoder = origVideoEncoder;
    (globalThis as Record<string, unknown>).VideoFrame = origVideoFrame;
    (globalThis as Record<string, unknown>).EncodedVideoChunk = origEncodedVideoChunk;
  });

  it("resolves clean .mp4 and .gif filenames without doubled extensions", () => {
    expect(resolveAnimationFilename(" mode 0 / CoFeB .glb ", "mp4")).toBe("mode-0-CoFeB.mp4");
    expect(resolveAnimationFilename("mode-0.mp4", "gif")).toBe("mode-0.gif");
    expect(resolveAnimationFilename("mode-0.gif", "mp4")).toBe("mode-0.mp4");
    expect(resolveAnimationFilename("   ", "gif", "fallback-stem")).toBe("fallback-stem.gif");
  });

  it("computes evenly spaced loop phases in [0, 2pi) without duplicating 360deg", () => {
    const phases = computeAnimationFramePhases(24, 2);
    expect(phases).toHaveLength(48);
    expect(phases[0]).toBe(0);
    expect(phases[24]).toBeCloseTo(Math.PI, 8);
    expect(phases[47]).toBeCloseTo((47 / 48) * Math.PI * 2, 8);
    expect(phases[47]!).toBeLessThan(Math.PI * 2);
    expect(formatAnimationPhaseDegrees(Math.PI / 2).trim()).toBe("90°");
    expect(formatAnimationPhaseDegrees(Math.PI * 2).trim()).toBe("0°");
  });

  it("normalizes dimensions to bounded even integers required by H.264 YUV420", () => {
    expect(resolveEvenAnimationDimensions(753, 511, 1920)).toEqual({ width: 752, height: 510 });
    expect(resolveEvenAnimationDimensions(2560, 1440, 1920)).toEqual({ width: 1920, height: 1080 });
    expect(resolveEvenAnimationDimensions(1921, 1081, 1280)).toEqual({ width: 1280, height: 720 });
    expect(() => resolveEvenAnimationDimensions(0, 400, 1920)).toThrow(/zero dimensions/i);
  });

  it("encodes multi-frame RGBA data into a valid looping GIF89a binary blob", async () => {
    const frames = [0, 1, 2, 3].map((k) => makeSyntheticRgbaFrame(32, 24, (k * Math.PI) / 2));
    const progressCalls: number[] = [];
    const blob = encodeRgbaFramesToGif({
      width: 32,
      height: 24,
      fps: 15,
      frames,
      onFrameEncoded: (idx) => progressCalls.push(idx),
    });

    expect(blob.type).toBe("image/gif");
    const bytes = new Uint8Array(await blob.arrayBuffer());
    // GIF89a header + GIF trailer 0x3B
    expect(String.fromCharCode(...bytes.slice(0, 6))).toBe("GIF89a");
    expect(bytes[bytes.length - 1]).toBe(0x3b);
    // NETSCAPE2.0 infinite loop application extension
    const ascii = String.fromCharCode(...bytes);
    expect(ascii).toContain("NETSCAPE2.0");
    expect(progressCalls).toEqual([1, 2, 3, 4]);
  });

  it("streams canvas frames through WebCodecs VideoEncoder into a valid ISO-BMFF MP4 container", async () => {
    const closedFrames: number[] = [];
    const keyFrameFlags: boolean[] = [];

    class FakeVideoFrame {
      readonly timestamp: number;
      readonly duration: number;
      constructor(_source: unknown, init: { timestamp: number; duration: number }) {
        this.timestamp = init.timestamp;
        this.duration = init.duration;
      }
      close(): void {
        closedFrames.push(this.timestamp);
      }
    }

    class FakeEncodedVideoChunk {
      readonly type: EncodedVideoChunkType;
      readonly timestamp: number;
      readonly duration: number;
      readonly byteLength: number;
      private readonly data: Uint8Array;
      constructor(init: {
        type: EncodedVideoChunkType;
        timestamp: number;
        duration: number;
        data: Uint8Array;
      }) {
        this.type = init.type;
        this.timestamp = init.timestamp;
        this.duration = init.duration;
        this.data = init.data;
        this.byteLength = init.data.byteLength;
      }
      copyTo(dest: ArrayBuffer | ArrayBufferView): void {
        const view = ArrayBuffer.isView(dest)
          ? new Uint8Array(dest.buffer, dest.byteOffset, dest.byteLength)
          : new Uint8Array(dest);
        view.set(this.data);
      }
    }

    class FakeVideoEncoder {
      static async isConfigSupported(config: VideoEncoderConfig) {
        return { supported: true, config };
      }
      state: CodecState = "unconfigured";
      encodeQueueSize = 0;
      private readonly onOutput: VideoEncoderOutputCallback;

      constructor(init: VideoEncoderInit) {
        this.onOutput = init.output;
      }
      configure(): void {
        this.state = "configured";
      }
      encode(frame: FakeVideoFrame, options?: VideoEncoderEncodeOptions): void {
        keyFrameFlags.push(Boolean(options?.keyFrame));
        const fakeNalu = new Uint8Array([0, 0, 0, 4, 0x65, 0x88, 0x84, 0x21]);
        const chunk = new FakeEncodedVideoChunk({
          type: options?.keyFrame ? "key" : "delta",
          timestamp: frame.timestamp,
          duration: frame.duration,
          data: fakeNalu,
        }) as unknown as EncodedVideoChunk;

        // Provide minimal valid avcC description on first chunk for mp4-muxer
        const avcC = new Uint8Array([
          0x01, 0x42, 0x00, 0x1e, 0xff, 0xe1, 0x00, 0x04, 0x67, 0x42, 0x00, 0x1e,
          0x01, 0x00, 0x02, 0x68, 0xce,
        ]);
        this.onOutput(chunk, {
          decoderConfig: {
            codec: "avc1.42001e",
            codedWidth: 64,
            codedHeight: 48,
            description: avcC,
          },
        });
      }
      async flush(): Promise<void> {}
      close(): void {
        this.state = "closed";
      }
    }

    (globalThis as Record<string, unknown>).EncodedVideoChunk = FakeEncodedVideoChunk;
    (globalThis as Record<string, unknown>).VideoEncoder = FakeVideoEncoder;
    (globalThis as Record<string, unknown>).VideoFrame = FakeVideoFrame;

    const renderedPhases: number[] = [];
    const result = await exportAnimatedModeSequence({
      format: "mp4",
      fps: 15,
      durationSeconds: 2,
      includePhaseIndicator: true,
      titleOverlay: "Mode 0 · 0.26 GHz",
      filename: "cofeb-mode-0",
      renderPhaseFrame: async (phaseRad) => {
        renderedPhases.push(phaseRad);
        return makeFakeCanvas(65, 49, phaseRad);
      },
    });

    expect(result.format).toBe("mp4");
    expect(result.mimeType).toBe("video/mp4");
    expect(result.filename).toBe("cofeb-mode-0.mp4");
    // Odd 65x49 input normalized to even 64x48 for H.264
    expect(result.width).toBe(64);
    expect(result.height).toBe(48);
    expect(result.frameCount).toBe(30);
    expect(renderedPhases).toHaveLength(30);
    expect(closedFrames).toHaveLength(30);
    expect(keyFrameFlags[0]).toBe(true);

    const bytes = new Uint8Array(await result.blob.arrayBuffer());
    // ISO-BMFF MP4 box header has "ftyp" at offset 4..7
    expect(String.fromCharCode(...bytes.slice(4, 8))).toBe("ftyp");
  });

  it("aborts cleanly when signal is triggered mid-sequence", async () => {
    const controller = new AbortController();
    await expect(
      exportAnimatedModeSequence({
        format: "gif",
        fps: 15,
        durationSeconds: 2,
        includePhaseIndicator: false,
        signal: controller.signal,
        renderPhaseFrame: async (phaseRad, frameIndex) => {
          if (frameIndex === 2) controller.abort();
          return makeFakeCanvas(32, 24, phaseRad);
        },
      }),
    ).rejects.toMatchObject({ name: "AbortError" });
  });
});
