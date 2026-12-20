import { AxeBuilder } from "@axe-core/playwright";
import type { Frame, Page } from "@playwright/test";
import type {
  GuardianBoundingBox,
  GuardianFinding,
  GuardianTheme,
  VisualHygieneStatus,
} from "@testlab/contracts";

import { cropPngRgba, decodePngRgba, type DecodedPngImage } from "./pngCodec.js";

export interface GlassTextAuditTarget {
  readonly selector: string;
  readonly fgRgb: [number, number, number];
  readonly isLargeText: boolean;
  readonly isSolidBackground?: boolean;
  readonly rect: GuardianBoundingBox;
}

export interface SampledGlassContrastResult {
  readonly crWorst: number;
  readonly p10Lum: number;
  readonly p90Lum: number;
  readonly status: VisualHygieneStatus;
  readonly sampleCount: number;
}

export interface ContrastEngineContext {
  readonly stageId: string;
  readonly viewport: string;
  readonly theme: GuardianTheme;
  readonly reducedTransparency?: boolean;
  readonly iframeOffsetRect?: GuardianBoundingBox | null;
  readonly iframeSelector?: string | null;
  readonly skipAxeScan?: boolean;
  readonly preCapturedTargetImage?: DecodedPngImage | null;
  readonly expectedTargetViewport?: { readonly width: number; readonly height: number } | null;
}

export const GUARDIAN_WCAG_AXE_RULES: readonly string[] = [
  "color-contrast",
  "button-name",
  "label",
  "aria-valid-attr",
  "aria-required-children",
  "scrollable-region-focusable",
];

function srgbChannelToLinear(channel8Bit: number): number {
  const clamped = Math.max(0, Math.min(255, channel8Bit)) / 255;
  return clamped <= 0.04045 ? clamped / 12.92 : Math.pow((clamped + 0.055) / 1.055, 2.4);
}

/**
 * WCAG 2.2 / IEC 61966-2-1 relative luminance for 8-bit sRGB `[R, G, B]`.
 */
export function computeRelativeLuminance(rgb: readonly [number, number, number]): number {
  const r = srgbChannelToLinear(rgb[0]);
  const g = srgbChannelToLinear(rgb[1]);
  const b = srgbChannelToLinear(rgb[2]);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

export function computeContrastRatio(lumA: number, lumB: number): number {
  const lighter = Math.max(lumA, lumB);
  const darker = Math.min(lumA, lumB);
  return (lighter + 0.05) / (darker + 0.05);
}

function interpolateSortedPercentile(sorted: readonly number[], quantile: number): number {
  if (sorted.length === 0) return 0;
  if (sorted.length === 1) return sorted[0]!;
  const clampedQ = Math.max(0, Math.min(1, quantile));
  const pos = (sorted.length - 1) * clampedQ;
  const lower = Math.floor(pos);
  const upper = Math.min(sorted.length - 1, Math.ceil(pos));
  if (lower === upper) {
    return sorted[lower]!;
  }
  const weight = pos - lower;
  return sorted[lower]! * (1 - weight) + sorted[upper]! * weight;
}

/**
 * Computes WCAG 2.2 relative luminance for `fgRgb` and `bgSamplesRgb`, extracts the 10th (`p10Lum`)
 * and 90th (`p90Lum`) background luminance percentiles, and returns worst-case local contrast `crWorst`.
 */
export function computeGlassWorstCaseContrast(
  fgRgb: [number, number, number],
  bgSamplesRgb: Array<[number, number, number]>,
): { crWorst: number; p10Lum: number; p90Lum: number } {
  const fgLum = computeRelativeLuminance(fgRgb);
  if (bgSamplesRgb.length === 0) {
    return { crWorst: 1, p10Lum: fgLum, p90Lum: fgLum };
  }

  const bgLuminances = bgSamplesRgb.map((rgb) => computeRelativeLuminance(rgb));
  bgLuminances.sort((a, b) => a - b);

  const p10Lum = interpolateSortedPercentile(bgLuminances, 0.1);
  const p90Lum = interpolateSortedPercentile(bgLuminances, 0.9);
  const crP10 = computeContrastRatio(fgLum, p10Lum);
  const crP90 = computeContrastRatio(fgLum, p90Lum);
  const crWorst = Math.min(crP10, crP90);

  return { crWorst, p10Lum, p90Lum };
}

/**
 * Classifies text contrast ratio against FullMagValid v4 glass vs solid thresholds:
 * - Glass (`!isSolidBackground`):
 *   - Normal text: `< 3.8` -> `"failed"`, `3.8..4.5` -> `"warning"`, `>= 4.5` -> `"clean"`
 *   - Large text:  `< 2.7` -> `"failed"`, `2.7..3.0` -> `"warning"`, `>= 3.0` -> `"clean"`
 * - Solid (`isSolidBackground === true`):
 *   - Normal text: `< 4.5` -> `"failed"`, else `"clean"`
 *   - Large text:  `< 3.0` -> `"failed"`, else `"clean"`
 */
export function classifyGlassTextContrast(
  crWorst: number,
  isLargeText: boolean,
  isSolidBackground = false,
): VisualHygieneStatus {
  if (isSolidBackground) {
    const minSolid = isLargeText ? 3.0 : 4.5;
    return crWorst < minSolid ? "failed" : "clean";
  }

  if (isLargeText) {
    if (crWorst < 2.7) return "failed";
    if (crWorst < 3.0) return "warning";
    return "clean";
  }

  if (crWorst < 3.8) return "failed";
  if (crWorst < 4.5) return "warning";
  return "clean";
}

function rgbDistanceSquared(
  a: readonly [number, number, number],
  r: number,
  g: number,
  b: number,
): number {
  const dr = a[0] - r;
  const dg = a[1] - g;
  const db = a[2] - b;
  return dr * dr + dg * dg + db * db;
}

export function sampleGlassContrastFromDecodedImage(
  decoded: DecodedPngImage,
  fgRgb: [number, number, number],
  options: {
    readonly isLargeText?: boolean;
    readonly isSolidBackground?: boolean;
    readonly fgMaskDistanceThreshold?: number;
  } = {},
): SampledGlassContrastResult {
  const { width, height, data } = decoded;
  const isLargeText = options.isLargeText === true;
  const isSolidBackground = options.isSolidBackground === true;
  const threshold = options.fgMaskDistanceThreshold ?? 18;
  const thresholdSq = threshold * threshold;

  const totalPixels = width * height;

  // Estimate dominant backdrop color from the clip's pixels furthest from fgRgb (robust against
  // both tight text boxes and 1px pill borders) so thin 1px subpixel/antialiased glyph strokes
  // (blended between fgRgb and backdrop) can be masked without ever masking contiguous >= 3x3
  // bright/dark WebGL glare patches.
  let bgRef: [number, number, number] | null = null;
  let vx = 0;
  let vy = 0;
  let vz = 0;
  let vLenSq = 0;
  if (width >= 4 && height >= 4) {
    const sampleStep = totalPixels > 2048 ? Math.ceil(totalPixels / 1024) : 1;
    const scored: Array<{ distSq: number; r: number; g: number; b: number }> = [];
    for (let p = 0; p < totalPixels; p += sampleStep) {
      const idx = p * 4;
      if (data[idx + 3]! === 0) continue;
      const r = data[idx]!;
      const g = data[idx + 1]!;
      const b = data[idx + 2]!;
      scored.push({ distSq: rgbDistanceSquared(fgRgb, r, g, b), r, g, b });
    }
    if (scored.length >= 8) {
      scored.sort((a, b) => b.distSq - a.distSq);
      const topCount = Math.max(4, Math.floor(scored.length * 0.35));
      const topR = new Array<number>(topCount);
      const topG = new Array<number>(topCount);
      const topB = new Array<number>(topCount);
      for (let i = 0; i < topCount; i += 1) {
        const s = scored[i]!;
        topR[i] = s.r;
        topG[i] = s.g;
        topB[i] = s.b;
      }
      topR.sort((a, b) => a - b);
      topG.sort((a, b) => a - b);
      topB.sort((a, b) => a - b);
      const mid = topCount >> 1;
      bgRef = [topR[mid]!, topG[mid]!, topB[mid]!];
      vx = fgRgb[0] - bgRef[0];
      vy = fgRgb[1] - bgRef[1];
      vz = fgRgb[2] - bgRef[2];
      vLenSq = vx * vx + vy * vy + vz * vz;
    }
  }

  const nearFgStrict = new Uint8Array(totalPixels);
  const nearFgAny = new Uint8Array(totalPixels);
  for (let p = 0; p < totalPixels; p += 1) {
    const idx = p * 4;
    if (data[idx + 3]! === 0) continue;
    const r = data[idx]!;
    const g = data[idx + 1]!;
    const b = data[idx + 2]!;
    if (rgbDistanceSquared(fgRgb, r, g, b) < thresholdSq) {
      nearFgStrict[p] = 1;
      nearFgAny[p] = 1;
      continue;
    }
    if (bgRef && vLenSq > 40 * 40) {
      const dx = r - bgRef[0];
      const dy = g - bgRef[1];
      const dz = b - bgRef[2];
      const t = (dx * vx + dy * vy + dz * vz) / vLenSq;
      if (t >= 0.18 && t <= 1.08) {
        const px = dx - t * vx;
        const py = dy - t * vy;
        const pz = dz - t * vz;
        if (px * px + py * py + pz * pz <= 24 * 24) {
          nearFgAny[p] = 1;
        }
      }
    }
  }

  // Mark contiguous >= 3x3 glare patches as background rather than glyph strokes:
  // - Any >= 3x3 patch of strict fgRgb-matching pixels (`nearFgStrict`), OR
  // - Any >= 3x3 patch of blended pixels (`nearFgAny`) whose RGB spread across the 3x3 patch is
  //   uniform/smooth (max - min <= 24 per channel), preserving solid low-contrast glare bands
  //   while masking 1px antialiased glyph strokes flanked by lower-opacity AA fringes.
  const inContiguousPatch = new Uint8Array(totalPixels);
  for (let y = 1; y < height - 1; y += 1) {
    for (let x = 1; x < width - 1; x += 1) {
      let allStrict = true;
      let allAny = true;
      let minR = 255;
      let maxR = 0;
      let minG = 255;
      let maxG = 0;
      let minB = 255;
      let maxB = 0;
      for (let dy = -1; dy <= 1 && allAny; dy += 1) {
        const rowOff = (y + dy) * width;
        for (let dx = -1; dx <= 1; dx += 1) {
          const np = rowOff + (x + dx);
          if (nearFgAny[np] === 0) {
            allAny = false;
            allStrict = false;
            break;
          }
          if (nearFgStrict[np] === 0) {
            allStrict = false;
          }
          const o = np * 4;
          const r = data[o]!;
          const g = data[o + 1]!;
          const b = data[o + 2]!;
          if (r < minR) minR = r;
          if (r > maxR) maxR = r;
          if (g < minG) minG = g;
          if (g > maxG) maxG = g;
          if (b < minB) minB = b;
          if (b > maxB) maxB = b;
        }
      }
      const isUniformGlarePatch =
        allAny && maxR - minR <= 24 && maxG - minG <= 24 && maxB - minB <= 24;
      if (allStrict || isUniformGlarePatch) {
        for (let dy = -1; dy <= 1; dy += 1) {
          const rowOff = (y + dy) * width;
          for (let dx = -1; dx <= 1; dx += 1) {
            inContiguousPatch[rowOff + (x + dx)] = 1;
          }
        }
      }
    }
  }

  const isGlyphCore = new Uint8Array(totalPixels);
  for (let p = 0; p < totalPixels; p += 1) {
    if (nearFgAny[p] === 1 && inContiguousPatch[p] === 0) {
      isGlyphCore[p] = 1;
    }
  }

  // Dilate non-patch glyph core pixels by 1 px (8-connected) so anti-aliased glyph fringes
  // do not skew p10Lum/p90Lum on tight single-word glass labels.
  const isMaskedGlyphOrFringe = new Uint8Array(totalPixels);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const p = y * width + x;
      if (inContiguousPatch[p] === 1) continue;
      if (isGlyphCore[p] === 1) {
        isMaskedGlyphOrFringe[p] = 1;
        continue;
      }
      let touchesGlyphCore = false;
      const y0 = Math.max(0, y - 1);
      const y1 = Math.min(height - 1, y + 1);
      const x0 = Math.max(0, x - 1);
      const x1 = Math.min(width - 1, x + 1);
      for (let ny = y0; ny <= y1 && !touchesGlyphCore; ny += 1) {
        const rowOff = ny * width;
        for (let nx = x0; nx <= x1; nx += 1) {
          if (isGlyphCore[rowOff + nx] === 1) {
            touchesGlyphCore = true;
            break;
          }
        }
      }
      if (touchesGlyphCore) {
        isMaskedGlyphOrFringe[p] = 1;
      }
    }
  }

  const dilatedBgSamples: Array<[number, number, number]> = [];
  const coreOnlyBgSamples: Array<[number, number, number]> = [];
  const allOpaqueSamples: Array<[number, number, number]> = [];
  // Subsample stride on very large clips to stay well within <180 ms quick-pass budget.
  const stride = totalPixels > 8192 ? Math.ceil(totalPixels / 4096) : 1;

  for (let p = 0; p < totalPixels; p += stride) {
    const idx = p * 4;
    const a = data[idx + 3]!;
    if (a === 0) continue;
    const r = data[idx]!;
    const g = data[idx + 1]!;
    const b = data[idx + 2]!;
    const sample: [number, number, number] = [r, g, b];
    allOpaqueSamples.push(sample);
    if (isGlyphCore[p] === 0) {
      coreOnlyBgSamples.push(sample);
    }
    if (isMaskedGlyphOrFringe[p] === 0) {
      dilatedBgSamples.push(sample);
    }
  }

  if (isSolidBackground) {
    // On reduced-transparency / opaque solid surfaces there is no translucent 3D glare behind
    // text: evaluate WCAG AA against the median surface luminance so decorative 6x6 ::before dots
    // or 1px AA fringes do not masquerade as low-contrast backgrounds while genuine low-contrast
    // solid tokens (including bordered badges) still fail < 4.5:1.
    const fgLum = computeRelativeLuminance(fgRgb);
    const solidSamples =
      dilatedBgSamples.length >= 4
        ? dilatedBgSamples
        : coreOnlyBgSamples.length >= 4
          ? coreOnlyBgSamples
          : allOpaqueSamples;
    const solidLuminances = solidSamples
      .map((rgb) => computeRelativeLuminance(rgb))
      .sort((a, b) => a - b);
    const medianLum =
      solidLuminances.length > 0 ? interpolateSortedPercentile(solidLuminances, 0.5) : fgLum;
    const crSolid = solidLuminances.length > 0 ? computeContrastRatio(fgLum, medianLum) : 1;
    const status = classifyGlassTextContrast(crSolid, isLargeText, true);
    return {
      crWorst: crSolid,
      p10Lum: medianLum,
      p90Lum: medianLum,
      status,
      sampleCount: solidSamples.length,
    };
  }

  const effectiveSamples =
    dilatedBgSamples.length >= 4
      ? dilatedBgSamples
      : coreOnlyBgSamples.length >= 4
        ? coreOnlyBgSamples
        : allOpaqueSamples;
  const { crWorst, p10Lum, p90Lum } = computeGlassWorstCaseContrast(fgRgb, effectiveSamples);
  const status = classifyGlassTextContrast(crWorst, isLargeText, isSolidBackground);

  return {
    crWorst,
    p10Lum,
    p90Lum,
    status,
    sampleCount: effectiveSamples.length,
  };
}

/**
 * Decodes a PNG screenshot clip of a glass text bounding box, masks out thin foreground glyph pixels
 * plus their 1 px anti-aliased fringe (while preserving contiguous `>= 3x3` bright background blocks
 * even if they match `fgRgb`), and evaluates `p10/p90` worst-case contrast across the composited backdrop.
 */
export function sampleGlassContrastFromPng(
  pngBuffer: Uint8Array | Buffer,
  fgRgb: [number, number, number],
  options: {
    readonly isLargeText?: boolean;
    readonly isSolidBackground?: boolean;
    readonly fgMaskDistanceThreshold?: number;
  } = {},
): SampledGlassContrastResult {
  return sampleGlassContrastFromDecodedImage(decodePngRgba(pngBuffer), fgRgb, options);
}

export function offsetClipByIframeRect(
  elementRect: GuardianBoundingBox,
  iframeOffsetRect?: GuardianBoundingBox | null,
): GuardianBoundingBox {
  const dx = iframeOffsetRect ? iframeOffsetRect.x : 0;
  const dy = iframeOffsetRect ? iframeOffsetRect.y : 0;
  return {
    x: elementRect.x + dx,
    y: elementRect.y + dy,
    width: elementRect.width,
    height: elementRect.height,
  };
}

function clampScreenshotClipToViewport(
  clip: GuardianBoundingBox,
  viewportSize: { readonly width: number; readonly height: number } | null,
): GuardianBoundingBox | null {
  const maxW = viewportSize?.width ?? 4096;
  const maxH = viewportSize?.height ?? 4096;
  const x = Math.max(0, Math.round(clip.x));
  const y = Math.max(0, Math.round(clip.y));
  if (x >= maxW || y >= maxH) {
    return null;
  }
  const width = Math.min(maxW - x, Math.max(0, Math.round(clip.width)));
  const height = Math.min(maxH - y, Math.max(0, Math.round(clip.height)));
  if (width < 2 || height < 2) {
    return null;
  }
  return { x, y, width, height };
}

/**
 * Runs Engine 1 (`LegibilityAndContrastEngine`):
 * 1. `@axe-core/playwright` WCAG 2.2 AA rules on `Page` or Mode A `Frame`.
 * 2. Screenshot pixel sampling (`p10/p90` luminance) under `.fm-glass` / `backdrop-filter` text targets.
 */
export async function runContrastAndGlassEngine(
  page: Page,
  target: Page | Frame,
  glassTargets: readonly GlassTextAuditTarget[],
  ctx: ContrastEngineContext,
): Promise<GuardianFinding[]> {
  const findings: GuardianFinding[] = [];

  const hasPlaywrightFramesApi =
    typeof (page as unknown as { frames?: unknown }).frames === "function";

  if (!ctx.skipAxeScan && hasPlaywrightFramesApi) {
    try {
      let builder = new AxeBuilder({ page })
        .setLegacyMode(true)
        .withRules([...GUARDIAN_WCAG_AXE_RULES]);
      if (target !== page && ctx.iframeOffsetRect && ctx.iframeSelector) {
        builder = builder.include([ctx.iframeSelector, "html"]);
      }
      const axeResults = await builder.analyze();
      for (const violation of axeResults.violations) {
        for (const node of violation.nodes) {
          const rawTarget = node.target?.[0];
          const selector =
            typeof rawTarget === "string"
              ? rawTarget
              : Array.isArray(rawTarget)
                ? rawTarget.join(" >> ")
                : violation.id;
          findings.push({
            engine: "contrast_glass",
            code: "WCAG_AXE_VIOLATION",
            severity: "failed",
            viewport: ctx.viewport,
            theme: ctx.theme,
            ...(ctx.reducedTransparency !== undefined
              ? { reduced_transparency: ctx.reducedTransparency }
              : {}),
            stage_id: ctx.stageId,
            selector,
            bounding_box: null,
            measured_value: violation.id,
            threshold_value: "WCAG 2.2 AA",
            message: `[axe:${violation.id}] ${violation.help}${node.failureSummary ? ` — ${node.failureSummary}` : ""}`,
          });
        }
      }
    } catch {
      // If a frame navigated mid-scan or mocked context lacked window.axe, continue pixel contrast sampling.
    }
  }

  const viewportSize = page.viewportSize();
  const preCaptured = ctx.preCapturedTargetImage ?? null;
  const expectedTargetVp = ctx.expectedTargetViewport ?? null;
  const canSliceFromPreCaptured =
    preCaptured !== null &&
    expectedTargetVp !== null &&
    expectedTargetVp.width > 0 &&
    expectedTargetVp.height > 0 &&
    preCaptured.width >= expectedTargetVp.width &&
    preCaptured.height >= expectedTargetVp.height;

  const scaleX =
    canSliceFromPreCaptured && preCaptured && expectedTargetVp
      ? preCaptured.width / expectedTargetVp.width
      : 1;
  const scaleY =
    canSliceFromPreCaptured && preCaptured && expectedTargetVp
      ? preCaptured.height / expectedTargetVp.height
      : 1;

  const cappedTargets = canSliceFromPreCaptured ? glassTargets : glassTargets.slice(0, 24);

  for (const item of cappedTargets) {
    const rawClip = offsetClipByIframeRect(item.rect, ctx.iframeOffsetRect);
    const safeClip = clampScreenshotClipToViewport(rawClip, viewportSize);
    if (!safeClip) continue;

    const isSolid = item.isSolidBackground === true || ctx.reducedTransparency === true;
    let sampled: SampledGlassContrastResult | null = null;

    if (canSliceFromPreCaptured && preCaptured && expectedTargetVp) {
      const localX = Math.max(0, Math.round(item.rect.x * scaleX));
      const localY = Math.max(0, Math.round(item.rect.y * scaleY));
      const localW = Math.min(preCaptured.width - localX, Math.round(item.rect.width * scaleX));
      const localH = Math.min(preCaptured.height - localY, Math.round(item.rect.height * scaleY));
      if (localW >= 2 && localH >= 2) {
        const cropped = cropPngRgba(preCaptured, {
          x: localX,
          y: localY,
          width: localW,
          height: localH,
        });
        sampled = sampleGlassContrastFromDecodedImage(cropped, item.fgRgb, {
          isLargeText: item.isLargeText,
          isSolidBackground: isSolid,
        });
      }
    }

    if (!sampled) {
      let clipPng: Buffer;
      try {
        clipPng = await page.screenshot({ clip: safeClip });
      } catch {
        continue;
      }
      sampled = sampleGlassContrastFromPng(clipPng, item.fgRgb, {
        isLargeText: item.isLargeText,
        isSolidBackground: isSolid,
      });
    }

    if (sampled.status === "failed" || sampled.status === "warning") {
      const roundedCr = Number(sampled.crWorst.toFixed(2));
      const threshold = isSolid
        ? item.isLargeText
          ? 3.0
          : 4.5
        : item.isLargeText
          ? sampled.status === "failed"
            ? 2.7
            : 3.0
          : sampled.status === "failed"
            ? 3.8
            : 4.5;
      const code = isSolid
        ? "CONTRAST_SOLID_BELOW_AA"
        : sampled.status === "failed"
          ? "CONTRAST_GLASS_ILLEGIBLE"
          : "CONTRAST_GLASS_MARGINAL";

      findings.push({
        engine: "contrast_glass",
        code,
        severity: sampled.status,
        viewport: ctx.viewport,
        theme: ctx.theme,
        ...(ctx.reducedTransparency !== undefined
          ? { reduced_transparency: ctx.reducedTransparency }
          : {}),
        stage_id: ctx.stageId,
        selector: item.selector,
        bounding_box: safeClip,
        measured_value: roundedCr,
        threshold_value: threshold,
        message: `Contrast ratio ${roundedCr}:1 < ${threshold}:1 on ${isSolid ? "solid surface" : "translucent glass"} (${item.selector})`,
      });
    }
  }

  return findings;
}
