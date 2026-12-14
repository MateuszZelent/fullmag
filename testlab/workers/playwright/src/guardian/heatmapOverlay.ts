import type { GuardianFinding } from "@testlab/contracts";

import { decodePngRgba, encodePngRgba, type DecodedPngImage } from "./pngCodec.js";

type RgbaColor = readonly [number, number, number, number];

const FAILED_BORDER_COLOR: RgbaColor = [239, 68, 68, 255]; // #ef4444
const FAILED_FILL_COLOR: RgbaColor = [239, 68, 68, 36];
const FAILED_BADGE_BG: RgbaColor = [185, 28, 28, 242]; // #b91c1c
const FAILED_BADGE_FG: RgbaColor = [255, 255, 255, 255];

const WARNING_BORDER_COLOR: RgbaColor = [245, 158, 11, 255]; // #f59e0b
const WARNING_FILL_COLOR: RgbaColor = [245, 158, 11, 28];
const WARNING_BADGE_BG: RgbaColor = [217, 119, 6, 242]; // #d97706
const WARNING_BADGE_FG: RgbaColor = [255, 255, 255, 255];

// Compact 5x7 ASCII bitmap glyphs (each row is a 5-bit mask from MSB bit 4 to LSB bit 0).
const GLYPHS_5X7: Readonly<Record<string, readonly [number, number, number, number, number, number, number]>> = {
  " ": [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
  "#": [0x0a, 0x1f, 0x0a, 0x0a, 0x1f, 0x0a, 0x00],
  ".": [0x00, 0x00, 0x00, 0x00, 0x00, 0x0c, 0x0c],
  ":": [0x00, 0x0c, 0x0c, 0x00, 0x0c, 0x0c, 0x00],
  "-": [0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00],
  "_": [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1f],
  "/": [0x01, 0x02, 0x04, 0x08, 0x10, 0x00, 0x00],
  "<": [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
  ">": [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
  "0": [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e],
  "1": [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e],
  "2": [0x0e, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1f],
  "3": [0x1f, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0e],
  "4": [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02],
  "5": [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e],
  "6": [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e],
  "7": [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
  "8": [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e],
  "9": [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c],
  A: [0x0e, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
  B: [0x1e, 0x11, 0x11, 0x1e, 0x11, 0x11, 0x1e],
  C: [0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e],
  D: [0x1c, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1c],
  E: [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x1f],
  F: [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x10],
  G: [0x0e, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0f],
  H: [0x11, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
  I: [0x0e, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0e],
  J: [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0c],
  K: [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
  L: [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1f],
  M: [0x11, 0x1b, 0x15, 0x15, 0x11, 0x11, 0x11],
  N: [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
  O: [0x0e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
  P: [0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10],
  Q: [0x0e, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0d],
  R: [0x1e, 0x11, 0x11, 0x1e, 0x14, 0x12, 0x11],
  S: [0x0f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1e],
  T: [0x1f, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
  U: [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
  V: [0x11, 0x11, 0x11, 0x11, 0x11, 0x0a, 0x04],
  W: [0x11, 0x11, 0x11, 0x15, 0x15, 0x1b, 0x11],
  X: [0x11, 0x11, 0x0a, 0x04, 0x0a, 0x11, 0x11],
  Y: [0x11, 0x11, 0x0a, 0x04, 0x04, 0x04, 0x04],
  Z: [0x1f, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1f],
};

function blendPixel(data: Uint8Array, width: number, height: number, x: number, y: number, color: RgbaColor): void {
  if (x < 0 || y < 0 || x >= width || y >= height) {
    return;
  }
  const idx = (y * width + x) * 4;
  const alpha = color[3] / 255;
  if (alpha >= 0.999) {
    data[idx] = color[0];
    data[idx + 1] = color[1];
    data[idx + 2] = color[2];
    data[idx + 3] = 255;
    return;
  }
  const inv = 1 - alpha;
  data[idx] = Math.round(color[0] * alpha + data[idx]! * inv);
  data[idx + 1] = Math.round(color[1] * alpha + data[idx + 1]! * inv);
  data[idx + 2] = Math.round(color[2] * alpha + data[idx + 2]! * inv);
  data[idx + 3] = Math.min(255, Math.round(color[3] + data[idx + 3]! * inv));
}

function fillRect(
  image: DecodedPngImage,
  x0: number,
  y0: number,
  w: number,
  h: number,
  color: RgbaColor,
): void {
  const startX = Math.max(0, Math.floor(x0));
  const startY = Math.max(0, Math.floor(y0));
  const endX = Math.min(image.width, Math.ceil(x0 + w));
  const endY = Math.min(image.height, Math.ceil(y0 + h));
  for (let y = startY; y < endY; y += 1) {
    for (let x = startX; x < endX; x += 1) {
      blendPixel(image.data, image.width, image.height, x, y, color);
    }
  }
}

function drawBoundingBox(
  image: DecodedPngImage,
  x0: number,
  y0: number,
  w: number,
  h: number,
  borderColor: RgbaColor,
  fillColor: RgbaColor,
  dashed: boolean,
): void {
  const left = Math.max(0, Math.min(image.width - 1, Math.round(x0)));
  const top = Math.max(0, Math.min(image.height - 1, Math.round(y0)));
  const right = Math.max(left, Math.min(image.width - 1, Math.round(x0 + Math.max(1, w) - 1)));
  const bottom = Math.max(top, Math.min(image.height - 1, Math.round(y0 + Math.max(1, h) - 1)));

  // Semi-transparent interior tint
  if (right - left > 4 && bottom - top > 4) {
    fillRect(image, left + 2, top + 2, right - left - 3, bottom - top - 3, fillColor);
  }

  // 2px border (solid for failed, 6-on / 4-off dashed starting ON at top-left for warning)
  const isDashOn = (offset: number): boolean => !dashed || offset % 10 < 6;

  for (let dx = 0; left + dx <= right; dx += 1) {
    if (!isDashOn(dx)) continue;
    const x = left + dx;
    blendPixel(image.data, image.width, image.height, x, top, borderColor);
    blendPixel(image.data, image.width, image.height, x, Math.min(image.height - 1, top + 1), borderColor);
    blendPixel(image.data, image.width, image.height, x, bottom, borderColor);
    blendPixel(image.data, image.width, image.height, x, Math.max(0, bottom - 1), borderColor);
  }

  for (let dy = 0; top + dy <= bottom; dy += 1) {
    if (!isDashOn(dy)) continue;
    const y = top + dy;
    blendPixel(image.data, image.width, image.height, left, y, borderColor);
    blendPixel(image.data, image.width, image.height, Math.min(image.width - 1, left + 1), y, borderColor);
    blendPixel(image.data, image.width, image.height, right, y, borderColor);
    blendPixel(image.data, image.width, image.height, Math.max(0, right - 1), y, borderColor);
  }
}

function drawBadgeLabel(
  image: DecodedPngImage,
  x0: number,
  y0: number,
  rawText: string,
  bgColor: RgbaColor,
  fgColor: RgbaColor,
): void {
  const normalized = rawText.toUpperCase().slice(0, 26);
  const badgeW = Math.min(image.width, normalized.length * 6 + 6);
  const badgeH = 11;
  if (image.width < 12 || image.height < badgeH) {
    return;
  }

  const startX = Math.max(0, Math.min(image.width - badgeW, Math.round(x0)));
  // Place badge above the bounding box so the top-left border pixel at (x0, y0) stays untouched;
  // if too close to the top of the image, place it inside at (x0 + 2, y0 + 2).
  const startY =
    Math.round(y0) >= badgeH + 1
      ? Math.round(y0) - badgeH - 1
      : Math.min(image.height - badgeH, Math.round(y0) + 2);

  fillRect(image, startX, startY, badgeW, badgeH, bgColor);

  for (let idx = 0; idx < normalized.length; idx += 1) {
    const ch = normalized[idx]!;
    const glyph = GLYPHS_5X7[ch] ?? GLYPHS_5X7["-"]!;
    const gx = startX + 3 + idx * 6;
    const gy = startY + 2;
    if (gx + 5 > image.width) break;

    for (let row = 0; row < 7; row += 1) {
      const mask = glyph[row]!;
      for (let col = 0; col < 5; col += 1) {
        if ((mask & (1 << (4 - col))) !== 0) {
          blendPixel(image.data, image.width, image.height, gx + col, gy + row, fgColor);
        }
      }
    }
  }
}

/**
 * Overlays red (`failed`) solid 2px boxes and amber (`warning`) dashed 2px boxes with numbered
 * badges onto a PNG screenshot buffer using the pure-Node PNG codec (`Ruling P3-R4`).
 */
export function renderGuardianHeatmapPng(
  screenshotPngBuffer: Uint8Array | Buffer,
  findings: readonly GuardianFinding[],
  options: { readonly coordinateOrigin?: { readonly x: number; readonly y: number } | null } = {},
): Buffer {
  const decoded = decodePngRgba(screenshotPngBuffer);
  const originX = options.coordinateOrigin?.x ?? 0;
  const originY = options.coordinateOrigin?.y ?? 0;
  const working: DecodedPngImage = {
    width: decoded.width,
    height: decoded.height,
    data: new Uint8Array(decoded.data),
  };

  // Draw warnings first so hard failures render on top when boxes overlap.
  const ordered = [
    ...findings.filter((f) => f.severity === "warning"),
    ...findings.filter((f) => f.severity === "failed"),
  ];

  let fallbackBannerIndex = 0;
  for (let i = 0; i < ordered.length; i += 1) {
    const finding = ordered[i]!;
    const isFailed = finding.severity === "failed";
    const annotationId = finding.screenshot_annotation_id ?? `#${i + 1}`;
    const shortCode = finding.code.replace(/_/g, "-").slice(0, 18);
    const label = `${annotationId} ${shortCode}`;

    const box = finding.bounding_box
      ? {
          x: finding.bounding_box.x - originX,
          y: finding.bounding_box.y - originY,
          width: finding.bounding_box.width,
          height: finding.bounding_box.height,
        }
      : {
          x: 4,
          y: 4 + fallbackBannerIndex * 16,
          width: Math.min(220, Math.max(24, working.width - 8)),
          height: 14,
        };
    if (!finding.bounding_box) {
      fallbackBannerIndex += 1;
    }

    drawBoundingBox(
      working,
      box.x,
      box.y,
      box.width,
      box.height,
      isFailed ? FAILED_BORDER_COLOR : WARNING_BORDER_COLOR,
      isFailed ? FAILED_FILL_COLOR : WARNING_FILL_COLOR,
      !isFailed,
    );
    drawBadgeLabel(
      working,
      box.x,
      box.y,
      label,
      isFailed ? FAILED_BADGE_BG : WARNING_BADGE_BG,
      isFailed ? FAILED_BADGE_FG : WARNING_BADGE_FG,
    );
  }

  return encodePngRgba(working);
}
