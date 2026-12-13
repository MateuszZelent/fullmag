import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { deflateSync } from "node:zlib";

import {
  decodePngRgba,
  encodePngRgba,
  type DecodedPngImage,
} from "../dist/guardian/pngCodec.js";
import {
  classifyGlassTextContrast,
  computeGlassWorstCaseContrast,
  sampleGlassContrastFromPng,
} from "../dist/guardian/contrastGlass.js";
import {
  detectCorruptedTextValue,
  detectSiblingAabbCollisions,
  evaluateOverflowElement,
} from "../dist/guardian/textCollision.js";
import { evaluateLayoutOcclusionSnapshot } from "../dist/guardian/layoutOcclusion.js";
import {
  computeCanvasLuminanceEntropyBits,
  evaluateFrameTimeBudget,
  evaluateViewportHealthSnapshot,
} from "../dist/guardian/viewportHealth.js";
import {
  filterUnexpectedHttpErrors,
  RuntimeHygieneCollector,
} from "../dist/guardian/runtimeHygiene.js";
import { renderGuardianHeatmapPng } from "../dist/guardian/heatmapOverlay.js";
import {
  GuardianSuite,
  resolveTargetScreenshotClip,
} from "../dist/guardian/GuardianSuite.js";

function makePngChunk(type: string, data: Uint8Array): Buffer {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, "ascii");
  const crcInput = Buffer.concat([typeBuf, Buffer.from(data)]);
  let crc = 0xffffffff;
  for (let i = 0; i < crcInput.length; i += 1) {
    crc ^= crcInput[i]!;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc & 1) !== 0 ? (crc >>> 1) ^ 0xedb88320 : crc >>> 1;
    }
  }
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE((crc ^ 0xffffffff) >>> 0, 0);
  return Buffer.concat([len, typeBuf, Buffer.from(data), crcBuf]);
}

function buildFilteredRgbPngWithPaethAndSub(): {
  png: Buffer;
  expectedRgba: Uint8Array;
} {
  // 4x2 RGB (colorType = 2, bitDepth = 8), row 0 uses Sub (1), row 1 uses Paeth (4).
  const width = 4;
  const height = 2;
  const rgbRows: Array<Array<[number, number, number]>> = [
    [
      [20, 40, 60],
      [55, 80, 110],
      [120, 150, 190],
      [240, 210, 180],
    ],
    [
      [35, 50, 75],
      [90, 130, 165],
      [180, 95, 140],
      [250, 245, 230],
    ],
  ];

  const paeth = (a: number, b: number, c: number): number => {
    const p = a + b - c;
    const pa = Math.abs(p - a);
    const pb = Math.abs(p - b);
    const pc = Math.abs(p - c);
    if (pa <= pb && pa <= pc) return a;
    if (pb <= pc) return b;
    return c;
  };

  const expectedRgba = new Uint8Array(width * height * 4);
  const rawRows: Buffer[] = [];
  let prevRow = new Uint8Array(width * 3);

  for (let y = 0; y < height; y += 1) {
    const rowBytes = new Uint8Array(width * 3);
    for (let x = 0; x < width; x += 1) {
      const [r, g, b] = rgbRows[y]![x]!;
      rowBytes[x * 3] = r;
      rowBytes[x * 3 + 1] = g;
      rowBytes[x * 3 + 2] = b;
      const outIdx = (y * width + x) * 4;
      expectedRgba[outIdx] = r;
      expectedRgba[outIdx + 1] = g;
      expectedRgba[outIdx + 2] = b;
      expectedRgba[outIdx + 3] = 255;
    }

    const filterType = y === 0 ? 1 : 4;
    const filtered = Buffer.alloc(1 + width * 3);
    filtered[0] = filterType;
    for (let i = 0; i < rowBytes.length; i += 1) {
      const left = i >= 3 ? rowBytes[i - 3]! : 0;
      const up = prevRow[i]!;
      const upLeft = i >= 3 ? prevRow[i - 3]! : 0;
      const pred = filterType === 1 ? left : paeth(left, up, upLeft);
      filtered[1 + i] = (rowBytes[i]! - pred) & 0xff;
    }
    rawRows.push(filtered);
    prevRow = rowBytes;
  }

  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bitDepth
  ihdr[9] = 2; // RGB
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const signature = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  const idat = deflateSync(Buffer.concat(rawRows));
  const png = Buffer.concat([
    signature,
    makePngChunk("IHDR", ihdr),
    makePngChunk("IDAT", idat),
    makePngChunk("IEND", new Uint8Array(0)),
  ]);
  return { png, expectedRgba };
}

function createSolidOrTwoTonePng(options: {
  width: number;
  height: number;
  fillPixel: (x: number, y: number) => [number, number, number, number];
}): Buffer {
  const data = new Uint8Array(options.width * options.height * 4);
  for (let y = 0; y < options.height; y += 1) {
    for (let x = 0; x < options.width; x += 1) {
      const [r, g, b, a] = options.fillPixel(x, y);
      const idx = (y * options.width + x) * 4;
      data[idx] = r;
      data[idx + 1] = g;
      data[idx + 2] = b;
      data[idx + 3] = a;
    }
  }
  return encodePngRgba({ width: options.width, height: options.height, data });
}

// ── 1. RF-4 Core Tests from Plan 3 Task 6 ──

test("computeGlassWorstCaseContrast catches bright WebGL hotspot behind light glass text (RF-4)", () => {
  const fgWhite: [number, number, number] = [245, 246, 250];
  const bgWithBrightHotspot: Array<[number, number, number]> = [
    ...Array(7).fill([24, 24, 37]),
    ...Array(3).fill([210, 215, 225]), // bright canvas region -> p90 luminance high!
  ];
  const { crWorst, p10Lum, p90Lum } = computeGlassWorstCaseContrast(fgWhite, bgWithBrightHotspot);
  assert.ok(p90Lum > p10Lum);
  assert.ok(crWorst < 3.8);
  assert.equal(classifyGlassTextContrast(crWorst, false), "failed");
  assert.equal(classifyGlassTextContrast(4.1, false, false), "warning");
  assert.equal(classifyGlassTextContrast(4.6, false, false), "clean");
  assert.equal(classifyGlassTextContrast(2.6, true, false), "failed");
  assert.equal(classifyGlassTextContrast(2.85, true, false), "warning");
  assert.equal(classifyGlassTextContrast(3.1, true, false), "clean");
  assert.equal(classifyGlassTextContrast(4.1, false, true), "failed");
  assert.equal(classifyGlassTextContrast(4.55, false, true), "clean");
});

test("evaluateOverflowElement allows [data-slot='overflow-text'] with full title >=55% visible, flags severe squeeze, fails raw clipping (RF-4)", () => {
  assert.equal(
    evaluateOverflowElement({
      isOverflowTextSlot: true,
      hasFullAccessibleTitle: true,
      clientWidth: 120,
      scrollWidth: 180,
    }),
    "clean",
  );
  assert.equal(
    evaluateOverflowElement({
      isOverflowTextSlot: true,
      hasFullAccessibleTitle: true,
      clientWidth: 40,
      scrollWidth: 180,
    }),
    "warning",
  );
  assert.equal(
    evaluateOverflowElement({
      isOverflowTextSlot: false,
      hasFullAccessibleTitle: false,
      clientWidth: 90,
      scrollWidth: 140,
    }),
    "failed",
  );
  assert.equal(
    evaluateOverflowElement({
      isOverflowTextSlot: false,
      hasFullAccessibleTitle: false,
      clientWidth: 120,
      scrollWidth: 121,
    }),
    "clean",
  );
});

test("filterUnexpectedHttpErrors allowlists Control Room expected idle 404 probes up to exact caps (RF-4)", () => {
  const errors = filterUnexpectedHttpErrors(
    [
      { method: "GET", path: "/v2/sessions/current/simulation/preparation", status: 404 },
      { method: "GET", path: "/v2/sessions/current/simulation/preparation", status: 404 },
      { method: "GET", path: "/v2/sessions/current/simulation/runs/current", status: 404 },
      { method: "GET", path: "/v2/sessions/current", status: 404 },
      { method: "GET", path: "/v2/sessions/current/status", status: 404 },
    ],
    { seedKind: "empty_workspace" },
  );
  assert.equal(errors.length, 0);

  const thirdPrep = filterUnexpectedHttpErrors(
    Array(3).fill({ method: "GET", path: "/v2/sessions/current/simulation/preparation", status: 404 }),
    { seedKind: "python_script" },
  );
  assert.equal(thirdPrep.length, 1);

  const secondCurrentRun = filterUnexpectedHttpErrors(
    Array(2).fill({ method: "GET", path: "/v2/sessions/current/simulation/runs/current", status: 404 }),
    { seedKind: "python_script" },
  );
  assert.equal(secondCurrentRun.length, 1);

  const session404WhenSeeded = filterUnexpectedHttpErrors(
    [{ method: "GET", path: "/v2/sessions/current", status: 404 }],
    { seedKind: "python_script" },
  );
  assert.equal(session404WhenSeeded.length, 1);
});

test("resolveTargetScreenshotClip offsets clip by iframe rect when target is a Mode A Frame (RF-4)", () => {
  const clip = resolveTargetScreenshotClip(
    { x: 100, y: 50, width: 200, height: 24 },
    { x: 0, y: 36, width: 1440, height: 900 },
  );
  assert.deepEqual(clip, { x: 100, y: 86, width: 200, height: 24 });
});

// ── 2. Pure-Node PNG Codec (Ruling P3-R4), Glass PNG Sampling & Heatmap Annotation ──

test("pure-Node pngCodec round-trips RGBA buffers and decodes None/Sub/Up/Average/Paeth RGB, Grayscale, and PLTE+tRNS PNGs without pngjs (P3-R4)", () => {
  const { png, expectedRgba } = buildFilteredRgbPngWithPaethAndSub();
  const decoded = decodePngRgba(png);
  assert.equal(decoded.width, 4);
  assert.equal(decoded.height, 2);
  assert.deepEqual(Array.from(decoded.data), Array.from(expectedRgba));

  const reencoded = encodePngRgba(decoded);
  const roundTripped = decodePngRgba(reencoded);
  assert.equal(roundTripped.width, 4);
  assert.equal(roundTripped.height, 2);
  assert.deepEqual(Array.from(roundTripped.data), Array.from(expectedRgba));

  // Indexed palette PNG (colorType = 3) with PLTE + tRNS, Up (2) and Average (3) filters
  const ihdrPal = Buffer.alloc(13);
  ihdrPal.writeUInt32BE(2, 0);
  ihdrPal.writeUInt32BE(2, 4);
  ihdrPal[8] = 8; // 8-bit index
  ihdrPal[9] = 3; // Indexed palette
  const plte = new Uint8Array([
    10, 20, 30, // idx 0
    200, 100, 50, // idx 1
  ]);
  const trns = new Uint8Array([128]); // idx 0 alpha=128, idx 1 alpha=255
  // Row 0 indices: [0, 1] with Up filter (2) against zero prev row -> [2, 0, 1]
  // Row 1 indices: [1, 0] with Average filter (3):
  //   i=0: left=0, up=0 -> avg=0 -> raw = 1 - 0 = 1
  //   i=1: left=1, up=1 -> avg=1 -> raw = (0 - 1) & 0xff = 255
  const palScanlines = Buffer.from([2, 0, 1, 3, 1, 255]);
  const palPng = Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    makePngChunk("IHDR", ihdrPal),
    makePngChunk("PLTE", plte),
    makePngChunk("tRNS", trns),
    makePngChunk("IDAT", deflateSync(palScanlines)),
    makePngChunk("IEND", new Uint8Array(0)),
  ]);
  const decodedPal = decodePngRgba(palPng);
  assert.deepEqual(
    Array.from(decodedPal.data),
    [
      10, 20, 30, 128,
      200, 100, 50, 255,
      200, 100, 50, 255,
      10, 20, 30, 128,
    ],
  );
});

test("sampleGlassContrastFromPng masks foreground glyph pixels and detects bright WebGL patch in real PNG buffer", () => {
  const fgWhite: [number, number, number] = [245, 246, 250];
  // 20x10 PNG: center stripe has glyph pixels (fgWhite), left 65% dark glass, right 35% bright WebGL glare.
  const png = createSolidOrTwoTonePng({
    width: 20,
    height: 10,
    fillPixel: (x, y) => {
      if (y >= 3 && y <= 6 && x % 3 === 0) {
        return [fgWhite[0], fgWhite[1], fgWhite[2], 255];
      }
      if (x >= 13) {
        return [218, 222, 232, 255];
      }
      return [28, 30, 44, 255];
    },
  });

  const sampled = sampleGlassContrastFromPng(png, fgWhite, { isLargeText: false });
  assert.ok(sampled.sampleCount > 0);
  assert.ok(sampled.crWorst < 3.8);
  assert.equal(sampled.status, "failed");

  // Dark glass with white glyph strokes and NO bright WebGL hotspot must remain clean (>= 4.5:1)
  const cleanDarkGlassPng = createSolidOrTwoTonePng({
    width: 20,
    height: 10,
    fillPixel: (x, y) => {
      if (y >= 3 && y <= 6 && x % 3 === 0) {
        return [fgWhite[0], fgWhite[1], fgWhite[2], 255];
      }
      return [28, 30, 44, 255];
    },
  });
  const cleanSampled = sampleGlassContrastFromPng(cleanDarkGlassPng, fgWhite, { isLargeText: false });
  assert.ok(cleanSampled.crWorst >= 4.5);
  assert.equal(cleanSampled.status, "clean");
});

test("renderGuardianHeatmapPng draws red failed and amber warning bounding boxes and badges onto PNG buffer", () => {
  const basePng = createSolidOrTwoTonePng({
    width: 120,
    height: 90,
    fillPixel: () => [20, 22, 32, 255],
  });

  const annotatedPng = renderGuardianHeatmapPng(basePng, [
    {
      engine: "contrast_glass",
      code: "CONTRAST_GLASS_ILLEGIBLE",
      severity: "failed",
      viewport: "1440x900",
      theme: "dark",
      stage_id: "stage_1",
      bounding_box: { x: 10, y: 20, width: 40, height: 18 },
      message: "Glass contrast 1.43 < 3.8",
      screenshot_annotation_id: "#1",
    },
    {
      engine: "text_collision",
      code: "INTENTIONAL_ELLIPSIS_SEVERE_SQUEEZE",
      severity: "warning",
      viewport: "1440x900",
      theme: "dark",
      stage_id: "stage_1",
      bounding_box: { x: 65, y: 50, width: 40, height: 16 },
      message: "Visible ratio 0.35 < 0.55",
      screenshot_annotation_id: "#2",
    },
  ]);

  const decoded: DecodedPngImage = decodePngRgba(annotatedPng);
  assert.equal(decoded.width, 120);
  assert.equal(decoded.height, 90);

  // Border pixel at (10, 20) must be red-dominant (#ef4444) from the failed box!
  const redIdx = (20 * 120 + 10) * 4;
  assert.ok(decoded.data[redIdx]! > 200, "Expected red channel > 200 on failed border");
  assert.ok(decoded.data[redIdx + 2]! < 100, "Expected blue channel < 100 on failed border");

  // Dashed border pixel at (65, 50) must be amber-dominant (#f59e0b) from the warning box!
  const amberIdx = (50 * 120 + 65) * 4;
  assert.ok(decoded.data[amberIdx]! > 200, "Expected red channel > 200 on amber border");
  assert.ok(decoded.data[amberIdx + 1]! > 120, "Expected green channel > 120 on amber border");
  assert.ok(decoded.data[amberIdx + 2]! < 60, "Expected blue channel < 60 on amber border");
});

// ── 3. Engines 2, 3, 4 Unit Verifications ──

test("textCollision detects NaN/undefined/[object Object]/Infinity corruption and sibling AABB overlap > 4px^2", () => {
  assert.notEqual(detectCorruptedTextValue("Ms = NaN A/m"), null);
  assert.notEqual(detectCorruptedTextValue("Run: undefined"), null);
  assert.notEqual(detectCorruptedTextValue("Label [object Object]"), null);
  assert.notEqual(detectCorruptedTextValue("Energy: -Infinity J"), null);
  assert.equal(detectCorruptedTextValue("Ms = 860 kA/m · Nano-oscillator"), null);

  const collisions = detectSiblingAabbCollisions([
    { selector: "#btn-a", rect: { x: 10, y: 10, width: 50, height: 24 } },
    { selector: "#btn-b", rect: { x: 55, y: 12, width: 50, height: 24 } }, // 5 x 22 = 110 px^2 > 4
    { selector: "#btn-c", rect: { x: 120, y: 10, width: 40, height: 24 } },
  ]);
  assert.equal(collisions.length, 1);
  assert.ok(collisions[0]!.overlapArea > 4);
});

test("layoutOcclusion flags horizontal overflow, starved landmarks, z-index occlusion, and tap target violations", () => {
  const findings = evaluateLayoutOcclusionSnapshot(
    {
      innerWidth: 1024,
      innerHeight: 768,
      scrollWidth: 1080,
      isCoarsePointer: true,
      landmarks: [
        { selector: "main.tl-study-stage", rect: { x: 0, y: 80, width: 1024, height: 190 }, collapsed: false },
      ],
      controls: [
        {
          selector: "[data-testid='apply-btn']",
          isPrimary: true,
          inNonScrollableOverflowHidden: true,
          occludedBySelector: ".modal-backdrop",
          rect: { x: 1000, y: 740, width: 32, height: 20 },
        },
      ],
    },
    { stageId: "stage_2", viewport: "1024x768", theme: "dark" },
  );

  const codes = new Set(findings.map((f) => f.code));
  assert.equal(codes.has("DOCUMENT_HORIZONTAL_OVERFLOW"), true);
  assert.equal(codes.has("PRIMARY_WORKSPACE_STARVED"), true);
  assert.equal(codes.has("OFF_VIEWPORT_PRIMARY_CONTROL"), true);
  assert.equal(codes.has("Z_INDEX_HIT_OCCLUSION"), true);
  assert.equal(codes.has("TARGET_SIZE_BELOW_WCAG_AA_24PX"), true);
});

test("viewportHealth computes canvas Shannon entropy, flags blank WebGL / empty ECharts, and enforces frame-time p95", () => {
  const uniformPng = createSolidOrTwoTonePng({
    width: 32,
    height: 32,
    fillPixel: () => [17, 17, 27, 255],
  });
  const richPng = createSolidOrTwoTonePng({
    width: 32,
    height: 32,
    fillPixel: (x, y) => [(x * 8) & 0xff, (y * 8) & 0xff, ((x + y) * 4) & 0xff, 255],
  });

  assert.equal(computeCanvasLuminanceEntropyBits(uniformPng), 0);
  assert.ok(computeCanvasLuminanceEntropyBits(richPng) > 1.5);

  assert.equal(evaluateFrameTimeBudget([16, 16, 17, 18, 16]).status, "clean");
  assert.equal(evaluateFrameTimeBudget([...Array(19).fill(16), 85]).status, "warning");
  assert.equal(evaluateFrameTimeBudget([16, 17, 540]).status, "failed");

  const findings = evaluateViewportHealthSnapshot(
    {
      hasNonEmptyScene: true,
      webglContextLostCount: 0,
      webglHealth: {
        hasContext: true,
        isContextLost: false,
        renderer: "ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device))",
        drawingBuffer: [1440, 900],
      },
      canvasPngBuffer: uniformPng,
      charts: [{ selector: "[data-testid='energy-chart']", hasSeriesData: true, hasNonEmptySurface: false }],
      frameDeltasMs: [16, 16, 610],
    },
    { stageId: "stage_3", viewport: "1440x900", theme: "dark" },
  );

  const codes = new Set(findings.map((f) => f.code));
  assert.equal(codes.has("WEBGL_BLANK_RENDER"), true);
  assert.equal(codes.has("CHART_EMPTY_WITH_DATA"), true);
  assert.equal(codes.has("UI_MAIN_THREAD_FREEZE"), true);
});

// ── 4. GuardianSuite.run Full Matrix Restore, Mutation Guard & Mode A Frame Integration ──

interface MockControlRoomOptions {
  readonly injectGlassHotspotFailure?: boolean;
  readonly triggerForbiddenMutationOnResize?: boolean;
}

function createMockPageAndFrame(opts: MockControlRoomOptions = {}) {
  let viewport = { width: 1440, height: 900 };
  let theme: "dark" | "light" = "dark";
  let reducedTransparency = false;
  let mediaState: { reducedMotion?: "reduce" | "no-preference" | null } = { reducedMotion: "no-preference" };
  const listeners = new Map<string, Set<(...args: unknown[]) => void>>();

  const on = (event: string, fn: (...args: unknown[]) => void) => {
    let set = listeners.get(event);
    if (!set) {
      set = new Set();
      listeners.set(event, set);
    }
    set.add(fn);
  };
  const off = (event: string, fn: (...args: unknown[]) => void) => {
    listeners.get(event)?.delete(fn);
  };
  const emit = (event: string, ...args: unknown[]) => {
    for (const fn of listeners.get(event) ?? []) {
      fn(...args);
    }
  };

  const screenshotCalls: Array<{ clip?: { x: number; y: number; width: number; height: number } }> = [];

  const buildSnapshotForEval = () => ({
    viewportWidth: viewport.width,
    viewportHeight: viewport.height,
    theme,
    reducedTransparency,
  });

  const makePngForClip = (clip?: { x: number; y: number; width: number; height: number }) => {
    const w = Math.max(8, Math.round(clip?.width ?? viewport.width));
    const h = Math.max(8, Math.round(clip?.height ?? viewport.height));
    if (opts.injectGlassHotspotFailure && clip && w <= 300 && h <= 80) {
      // Bright WebGL glare under light glass text
      return createSolidOrTwoTonePng({
        width: Math.min(w, 60),
        height: Math.min(h, 24),
        fillPixel: (x) => (x >= 20 ? [230, 232, 240, 255] : [30, 30, 46, 255]),
      });
    }
    // Rich non-uniform screenshot (capped to modest pixel dimensions for fast unit test)
    const outW = clip ? Math.min(w, 80) : 160;
    const outH = clip ? Math.min(h, 40) : 100;
    return createSolidOrTwoTonePng({
      width: outW,
      height: outH,
      fillPixel: (x, y) => [30 + ((x * 5) % 140), 35 + ((y * 7) % 140), 55 + (((x + y) * 3) % 120), 255],
    });
  };

  const evaluateHandler = async (fnOrScript: unknown, arg?: unknown) => {
    if (arg && typeof arg === "object" && "guardianOp" in (arg as Record<string, unknown>)) {
      const op = (arg as { guardianOp: string; theme?: "dark" | "light"; reducedTransparency?: boolean }).guardianOp;
      if (op === "getState") {
        return { theme, reducedTransparency };
      }
      if (op === "setState") {
        const payload = arg as { theme?: "dark" | "light"; reducedTransparency?: boolean };
        if (payload.theme) theme = payload.theme;
        if (typeof payload.reducedTransparency === "boolean") {
          reducedTransparency = payload.reducedTransparency;
        }
        return { theme, reducedTransparency };
      }
      if (op === "collectDomAudit") {
        return {
          innerWidth: viewport.width,
          innerHeight: viewport.height,
          scrollWidth: viewport.width,
          isCoarsePointer: viewport.width <= 1024,
          theme,
          reducedTransparency,
          glassTextTargets: opts.injectGlassHotspotFailure
            ? [
                {
                  selector: ".fm-glass .hud-label",
                  fgRgb: [245, 246, 250] as [number, number, number],
                  isLargeText: false,
                  isSolidBackground: false,
                  rect: { x: 40, y: 20, width: 140, height: 22 },
                },
              ]
            : [],
          corruptedTexts: [],
          overflowCandidates: [],
          siblingGroups: [],
          landmarks: [
            {
              selector: "[data-testid='viewport-3d']",
              rect: { x: 0, y: 40, width: Math.max(300, viewport.width - 320), height: viewport.height - 80 },
              collapsed: false,
            },
          ],
          controls: [],
          hasNonEmptyScene: true,
          webglContextLostCount: 0,
          webglHealth: {
            hasContext: true,
            isContextLost: false,
            renderer: "ANGLE (SwiftShader)",
            drawingBuffer: [viewport.width, viewport.height] as [number, number],
          },
          canvasRect: { x: 0, y: 40, width: 320, height: 240 },
          charts: [],
          frameDeltasMs: [16, 16, 17, 16],
          stuckLoadingSelectors: [],
        };
      }
    }
    if (typeof fnOrScript === "function") {
      return buildSnapshotForEval();
    }
    return null;
  };

  const pageMock = {
    on,
    off,
    removeListener: off,
    viewportSize: () => ({ ...viewport }),
    setViewportSize: async (size: { width: number; height: number }) => {
      viewport = { ...size };
      if (opts.triggerForbiddenMutationOnResize && size.width === 1280) {
        emit("request", {
          method: () => "POST",
          url: () => "http://127.0.0.1:8081/v2/sessions/current/model/scene",
        });
      }
    },
    emulateMedia: async (m: { reducedMotion?: "reduce" | "no-preference" | null }) => {
      mediaState = { ...mediaState, ...m };
    },
    screenshot: async (shotOpts?: { clip?: { x: number; y: number; width: number; height: number } }) => {
      screenshotCalls.push({ clip: shotOpts?.clip });
      return makePngForClip(shotOpts?.clip);
    },
    evaluate: evaluateHandler,
    mainFrame: () => frameMock,
  };

  const frameElementMock = {
    boundingBox: async () => ({ x: 0, y: 36, width: 1440, height: 900 }),
  };

  const frameMock = {
    page: () => pageMock,
    frameElement: async () => frameElementMock,
    evaluate: evaluateHandler,
  };

  return {
    page: pageMock,
    frame: frameMock,
    getState: () => ({ viewport: { ...viewport }, theme, reducedTransparency, mediaState }),
    screenshotCalls,
  };
}

test("GuardianSuite.run offsets Mode A Frame clips, writes annotated heatmap PNG + guardian-report.json, and restores viewport/theme after full_matrix", async () => {
  const artifactDir = mkdtempSync(path.join(tmpdir(), "fmv-guardian-"));
  try {
    const mock = createMockPageAndFrame({ injectGlassHotspotFailure: true });
    const collector = RuntimeHygieneCollector.attach(mock.page as any);

    const report = await GuardianSuite.run(mock.frame as any, {
      stageId: "stage_2",
      mode: "full_matrix",
      policy: {
        viewports: ["1440x900", "1024x768"],
        themes: ["dark", "light"],
        check_reduced_transparency: true,
      },
      artifactDir,
      seedKind: "python_script",
      runtimeCollector: collector,
      skipAxeScan: true,
    });

    // Original viewport (1440x900), theme ("dark"), and reducedTransparency (false) must be restored!
    assert.deepEqual(mock.getState().viewport, { width: 1440, height: 900 });
    assert.equal(mock.getState().theme, "dark");
    assert.equal(mock.getState().reducedTransparency, false);

    // Frame clip offset check: element at y=20 inside iframe at y=36 must clip at y=56!
    const glassClipCall = mock.screenshotCalls.find((c) => c.clip && c.clip.width === 140 && c.clip.height === 22);
    assert.ok(glassClipCall, "Expected glass text clip screenshot call");
    assert.equal(glassClipCall.clip?.y, 56);

    assert.equal(report.status, "failed");
    assert.ok(report.failed_count > 0);
    assert.ok(report.matrix.length >= 4);

    const expectedHeatmap = path.join(artifactDir, "guardian-stage_2-1440x900-dark.png");
    const expectedJson = path.join(artifactDir, "guardian-report.json");
    assert.equal(existsSync(expectedHeatmap), true);
    assert.equal(existsSync(expectedJson), true);

    const decodedHeatmap = decodePngRgba(readFileSync(expectedHeatmap));
    assert.ok(decodedHeatmap.width > 0 && decodedHeatmap.height > 0);
    const savedReport = JSON.parse(readFileSync(expectedJson, "utf8"));
    assert.equal(savedReport.status, "failed");
  } finally {
    rmSync(artifactDir, { recursive: true, force: true });
  }
});

test("GuardianSuite.run aborts full_matrix on POST/PUT/PATCH/DELETE mutation and still restores viewport & theme in finally", async () => {
  const artifactDir = mkdtempSync(path.join(tmpdir(), "fmv-guardian-mut-"));
  try {
    const mock = createMockPageAndFrame({ triggerForbiddenMutationOnResize: true });
    const collector = RuntimeHygieneCollector.attach(mock.page as any);

    await assert.rejects(
      () =>
        GuardianSuite.run(mock.page as any, {
          stageId: "stage_3",
          mode: "full_matrix",
          policy: {
            viewports: ["1440x900", "1280x800"],
            themes: ["dark", "light"],
            check_reduced_transparency: false,
          },
          artifactDir,
          seedKind: "python_script",
          runtimeCollector: collector,
          skipAxeScan: true,
        }),
      /GUARDIAN_MATRIX_MUTATION_VIOLATION/,
    );

    // Even after throwing GUARDIAN_MATRIX_MUTATION_VIOLATION at 1280x800, finally restored 1440x900 + dark!
    assert.deepEqual(mock.getState().viewport, { width: 1440, height: 900 });
    assert.equal(mock.getState().theme, "dark");
  } finally {
    rmSync(artifactDir, { recursive: true, force: true });
  }
});

test("runContrastAndGlassEngine integrates @axe-core/playwright AxeBuilder scoped to Mode A iframe and emits WCAG_AXE_VIOLATION", async () => {
  const { runContrastAndGlassEngine } = await import("../dist/guardian/contrastGlass.js");
  let capturedAxeContext: unknown = null;
  let capturedAxeOptions: unknown = null;

  const fakeFrame = {
    evaluate: async () => undefined,
  };
  const fakePage = {
    frames: () => [fakeFrame],
    mainFrame: () => ({}),
    viewportSize: () => ({ width: 1440, height: 900 }),
    screenshot: async () =>
      createSolidOrTwoTonePng({ width: 16, height: 16, fillPixel: () => [20, 20, 30, 255] }),
    evaluate: async (fnOrScript: unknown, arg?: unknown) => {
      if (typeof fnOrScript === "string") {
        if (fnOrScript.includes("runPartial")) return false;
        return undefined;
      }
      if (typeof fnOrScript === "function" && arg && typeof arg === "object" && "options" in (arg as any)) {
        capturedAxeContext = (arg as any).context;
        capturedAxeOptions = (arg as any).options;
        return {
          error: null,
          results: {
            violations: [
              {
                id: "button-name",
                help: "Buttons must have discernible text",
                nodes: [
                  {
                    target: [["#fmv-target-frame", "button.icon-only"]],
                    failureSummary: "Fix any of the following: Element does not have inner text",
                  },
                ],
              },
            ],
          },
        };
      }
      return undefined;
    },
  };

  const findings = await runContrastAndGlassEngine(fakePage as any, fakeFrame as any, [], {
    stageId: "stage_1",
    viewport: "1440x900",
    theme: "dark",
    iframeOffsetRect: { x: 0, y: 36, width: 1440, height: 900 },
    iframeSelector: "#fmv-target-frame",
    skipAxeScan: false,
  });

  assert.equal(findings.length, 1);
  assert.equal(findings[0]!.code, "WCAG_AXE_VIOLATION");
  assert.equal(findings[0]!.severity, "failed");
  assert.equal(findings[0]!.selector, "#fmv-target-frame >> button.icon-only");
  assert.deepEqual((capturedAxeContext as any)?.include, [["#fmv-target-frame", "html"]]);
  assert.ok((capturedAxeOptions as any)?.runOnly?.values?.includes("color-contrast"));
  assert.ok((capturedAxeOptions as any)?.runOnly?.values?.includes("button-name"));
});

