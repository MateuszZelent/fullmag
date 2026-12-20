import type {
  GuardianBoundingBox,
  GuardianFinding,
  GuardianTheme,
  VisualHygieneStatus,
} from "@testlab/contracts";

import { decodePngRgba, type DecodedPngImage } from "./pngCodec.js";

export interface WebGlHealthProbeSnapshot {
  readonly hasContext: boolean;
  readonly isContextLost: boolean;
  readonly renderer: string;
  readonly drawingBuffer: readonly [number, number];
}

export interface ScientificChartHealthEntry {
  readonly selector: string;
  readonly hasSeriesData: boolean;
  readonly hasNonEmptySurface: boolean;
  readonly rect?: GuardianBoundingBox | null;
}

export interface ViewportHealthAuditSnapshot {
  readonly hasNonEmptyScene: boolean;
  readonly webglContextLostCount: number;
  readonly webglHealth: WebGlHealthProbeSnapshot | null;
  readonly canvasRect?: GuardianBoundingBox | null;
  readonly canvasPngBuffer?: Uint8Array | Buffer | null;
  readonly canvasDecodedImage?: DecodedPngImage | null;
  readonly charts: readonly ScientificChartHealthEntry[];
  readonly frameDeltasMs: readonly number[];
}

export interface ViewportHealthEngineContext {
  readonly stageId: string;
  readonly viewport: string;
  readonly theme: GuardianTheme;
  readonly reducedTransparency?: boolean;
  readonly iframeOffsetRect?: GuardianBoundingBox | null;
  readonly isSoftwareWebGl?: boolean;
}

export interface FrameTimeBudgetEvaluation {
  readonly status: VisualHygieneStatus;
  readonly p95Ms: number;
  readonly maxDeltaMs: number;
  readonly code: string | null;
}

export function computeCanvasLuminanceEntropyFromImage(decoded: DecodedPngImage): number {
  const totalPixels = decoded.width * decoded.height;
  if (totalPixels === 0) return 0;

  const histogram = new Uint32Array(256);
  let opaqueCount = 0;
  let uniform = true;
  const r0 = decoded.data[0]!;
  const g0 = decoded.data[1]!;
  const b0 = decoded.data[2]!;
  const a0 = decoded.data[3]!;

  for (let p = 0; p < totalPixels; p += 1) {
    const idx = p * 4;
    const r = decoded.data[idx]!;
    const g = decoded.data[idx + 1]!;
    const b = decoded.data[idx + 2]!;
    const a = decoded.data[idx + 3]!;
    if (uniform && (r !== r0 || g !== g0 || b !== b0 || a !== a0)) {
      uniform = false;
    }
    if (a === 0) continue;
    const lumBin = Math.max(
      0,
      Math.min(255, Math.round(0.2126 * r + 0.7152 * g + 0.0722 * b)),
    );
    histogram[lumBin]! += 1;
    opaqueCount += 1;
  }

  if (opaqueCount === 0 || uniform) {
    return 0;
  }

  let entropy = 0;
  for (let bin = 0; bin < 256; bin += 1) {
    const count = histogram[bin]!;
    if (count === 0) continue;
    const prob = count / opaqueCount;
    entropy -= prob * Math.log2(prob);
  }

  return entropy <= 1e-12 ? 0 : entropy;
}

/**
 * Computes the 8-bit perceptual luminance Shannon entropy (in bits, `[0, 8]`) of a PNG buffer.
 * Returns `0` when 100% of pixels are uniform or transparent (`alpha === 0`).
 */
export function computeCanvasLuminanceEntropyBits(pngBuffer: Uint8Array | Buffer): number {
  return computeCanvasLuminanceEntropyFromImage(decodePngRgba(pngBuffer));
}

/**
 * Evaluates main-thread `requestAnimationFrame` delta intervals:
 * - Single stall `> 500 ms` -> `"failed"` (`UI_MAIN_THREAD_FREEZE`)
 * - `p95 > 120 ms`          -> `"failed"` (`FRAME_TIME_P95_EXCEEDED`)
 * - `50 ms < p95 <= 120 ms` -> `"warning"` (`FRAME_TIME_P95_ELEVATED`)
 * - `p95 <= 50 ms`          -> `"clean"`
 */
export function evaluateFrameTimeBudget(
  frameDeltasMs: readonly number[],
  options?: { readonly failP95Ms?: number; readonly failMaxBlockMs?: number },
): FrameTimeBudgetEvaluation {
  const finite = frameDeltasMs.filter((d) => Number.isFinite(d) && d >= 0);
  if (finite.length === 0) {
    return { status: "clean", p95Ms: 0, maxDeltaMs: 0, code: null };
  }
  const sorted = [...finite].sort((a, b) => a - b);
  const maxDeltaMs = sorted[sorted.length - 1]!;
  const p95Index = Math.min(sorted.length - 1, Math.floor(0.95 * sorted.length));
  const p95Ms = sorted[p95Index]!;
  const failP95Ms = options?.failP95Ms ?? 120;
  const failMaxBlockMs = options?.failMaxBlockMs ?? 500;

  if (maxDeltaMs > failMaxBlockMs) {
    return { status: "failed", p95Ms, maxDeltaMs, code: "UI_MAIN_THREAD_FREEZE" };
  }
  if (p95Ms > failP95Ms) {
    return { status: "failed", p95Ms, maxDeltaMs, code: "FRAME_TIME_P95_EXCEEDED" };
  }
  if (p95Ms > 50) {
    return { status: "warning", p95Ms, maxDeltaMs, code: "FRAME_TIME_P95_ELEVATED" };
  }
  return { status: "clean", p95Ms, maxDeltaMs, code: null };
}

function offsetBox(
  box: GuardianBoundingBox | null | undefined,
  offset: GuardianBoundingBox | null | undefined,
): GuardianBoundingBox | null {
  if (!box) return null;
  if (!offset) return box;
  return {
    x: box.x + offset.x,
    y: box.y + offset.y,
    width: box.width,
    height: box.height,
  };
}

/**
 * Evaluates Engine 4 (`ScientificViewportHealthEngine`) snapshot findings.
 */
export function evaluateViewportHealthSnapshot(
  snapshot: ViewportHealthAuditSnapshot,
  ctx: ViewportHealthEngineContext,
): GuardianFinding[] {
  const findings: GuardianFinding[] = [];
  const canvasBox = offsetBox(snapshot.canvasRect, ctx.iframeOffsetRect);

  if (snapshot.webglContextLostCount > 0 || snapshot.webglHealth?.isContextLost === true) {
    findings.push({
      engine: "viewport_health",
      code: "WEBGL_CONTEXT_LOST",
      severity: "failed",
      viewport: ctx.viewport,
      theme: ctx.theme,
      ...(ctx.reducedTransparency !== undefined
        ? { reduced_transparency: ctx.reducedTransparency }
        : {}),
      stage_id: ctx.stageId,
      selector: "[data-testid='viewport-3d'] canvas",
      bounding_box: canvasBox,
      measured_value: snapshot.webglContextLostCount || "isContextLost=true",
      threshold_value: 0,
      message: "WebGL2 context was lost on the 3D scientific viewport canvas",
    });
  } else if (snapshot.webglHealth !== null) {
    const [bufW, bufH] = snapshot.webglHealth.drawingBuffer;
    if (!snapshot.webglHealth.hasContext || bufW <= 0 || bufH <= 0) {
      findings.push({
        engine: "viewport_health",
        code: "WEBGL_ZERO_DRAWING_BUFFER",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: "[data-testid='viewport-3d'] canvas",
        bounding_box: canvasBox,
        measured_value: `${bufW}x${bufH}`,
        threshold_value: ">0x>0",
        message: `WebGL2 drawingBuffer is empty or missing (${bufW}×${bufH})`,
      });
    }
  }

  if (snapshot.hasNonEmptyScene && (snapshot.canvasDecodedImage || snapshot.canvasPngBuffer)) {
    const entropyBits = snapshot.canvasDecodedImage
      ? computeCanvasLuminanceEntropyFromImage(snapshot.canvasDecodedImage)
      : computeCanvasLuminanceEntropyBits(snapshot.canvasPngBuffer!);
    const roundedEntropy = Number(entropyBits.toFixed(4));
    if (entropyBits === 0) {
      findings.push({
        engine: "viewport_health",
        code: "WEBGL_BLANK_RENDER",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: "[data-testid='viewport-3d'] canvas",
        bounding_box: canvasBox,
        measured_value: 0,
        threshold_value: 0.15,
        message: "3D viewport canvas rendered 100% uniform/blank pixels despite a non-empty scene",
      });
    } else if (entropyBits < 0.15) {
      findings.push({
        engine: "viewport_health",
        code: "WEBGL_LOW_ENTROPY_SUSPECT",
        severity: "warning",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: "[data-testid='viewport-3d'] canvas",
        bounding_box: canvasBox,
        measured_value: roundedEntropy,
        threshold_value: 0.15,
        message: `3D viewport canvas luminance Shannon entropy (${roundedEntropy} bits) is below 0.15 bits`,
      });
    }
  }

  for (const chart of snapshot.charts) {
    if (chart.hasSeriesData && !chart.hasNonEmptySurface) {
      findings.push({
        engine: "viewport_health",
        code: "CHART_EMPTY_WITH_DATA",
        severity: "failed",
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: chart.selector,
        bounding_box: offsetBox(chart.rect, ctx.iframeOffsetRect),
        measured_value: "empty surface",
        threshold_value: "rendered ECharts canvas/svg series",
        message: `Visible 2D scientific chart ${chart.selector} has series data but an empty SVG/Canvas surface`,
      });
    }
  }

  const isSoftwareRenderer =
    ctx.isSoftwareWebGl === true ||
    /swiftshader|llvmpipe|software/i.test(snapshot.webglHealth?.renderer ?? "");
  const failP95BudgetMs = isSoftwareRenderer ? 300 : 120;
  const frameEval = evaluateFrameTimeBudget(snapshot.frameDeltasMs, {
    failP95Ms: failP95BudgetMs,
  });
  if ((frameEval.status === "failed" || frameEval.status === "warning") && frameEval.code) {
    const isFreeze = frameEval.code === "UI_MAIN_THREAD_FREEZE";
    const measured = Number((isFreeze ? frameEval.maxDeltaMs : frameEval.p95Ms).toFixed(1));
    const threshold = isFreeze ? 500 : frameEval.status === "failed" ? failP95BudgetMs : 50;
    findings.push({
      engine: "viewport_health",
      code: frameEval.code,
      severity: frameEval.status,
      viewport: ctx.viewport,
      theme: ctx.theme,
      ...(ctx.reducedTransparency !== undefined
        ? { reduced_transparency: ctx.reducedTransparency }
        : {}),
      stage_id: ctx.stageId,
      selector: "window.requestAnimationFrame",
      bounding_box: null,
      measured_value: measured,
      threshold_value: threshold,
      message: isFreeze
        ? `Main thread froze for ${measured} ms (> ${threshold} ms budget)`
        : `Frame-time p95 is ${measured} ms (> ${threshold} ms budget)`,
    });
  }

  return findings;
}
