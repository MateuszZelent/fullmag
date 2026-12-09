import {
  getScalarColorPaletteStops,
  normalizeScalarColorPalette,
} from "@/shared/visualization/scalarColorPalette";

import type { Export3DFormat, Export3DResult } from "./export3dTypes";

export type PlotExportMode = "png" | "animation" | "3d";
export type PlotPngBackground = "view" | "transparent";
export type PlotPngScale = 1 | 2 | 4;

export interface PlotPngExportOptions {
  readonly background: PlotPngBackground;
  readonly scale: PlotPngScale;
  readonly annotations: boolean;
  readonly orientationGizmo: boolean;
  readonly alignToAxis: boolean;
  readonly filename: string;
}

export const PLOT_PNG_MAX_EDGE = 8_192;
export const PLOT_PNG_MAX_PIXELS = 16_000_000;

export const PLOT_EXPORT_3D_FORMATS: Readonly<Record<Export3DFormat, string>> = {
  glb: "GLB (.glb)",
  gltf: "glTF (.gltf)",
  vtu: "VTK Unstructured Grid (.vtu)",
  vtu_zip: "ParaView archive (.vtu.zip)",
};

export const PLOT_EXPORT_3D_FORMAT_OPTIONS: readonly (readonly [Export3DFormat, string])[] = [
  ["glb", PLOT_EXPORT_3D_FORMATS.glb],
  ["gltf", PLOT_EXPORT_3D_FORMATS.gltf],
  ["vtu", PLOT_EXPORT_3D_FORMATS.vtu],
  ["vtu_zip", PLOT_EXPORT_3D_FORMATS.vtu_zip],
];

export function sanitizeExportFilenameStem(
  raw: string | null | undefined,
  fallback = "fullmag-plot",
): string {
  const cleaned = (raw ?? "")
    .trim()
    .replace(/\.(?:png|mp4|gif|webm|vtu\.zip|glb|gltf|vtu)$/i, "")
    .replace(/[\\/:*?"<>|]+/g, "-")
    .replace(/\s+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^[-_]+|[-_]+$/g, "");
  return cleaned.length > 0 ? cleaned : fallback;
}

export function resolvePlotPngFilename(
  requestedFilename: string | null | undefined,
  fallbackStem = "fullmag-plot",
): string {
  return `${sanitizeExportFilenameStem(requestedFilename, fallbackStem)}.png`;
}

export function resolvePlotPngDimensions(
  cssWidth: number,
  cssHeight: number,
  scale: PlotPngScale,
): { readonly width: number; readonly height: number } {
  if (scale !== 1 && scale !== 2 && scale !== 4) {
    throw new Error("PNG export scale must be 1, 2, or 4.");
  }
  if (
    !Number.isFinite(cssWidth) ||
    !Number.isFinite(cssHeight) ||
    cssWidth <= 0 ||
    cssHeight <= 0
  ) {
    throw new Error("PNG export failed: the plot area has zero dimensions.");
  }
  const width = Math.max(1, Math.round(cssWidth * scale));
  const height = Math.max(1, Math.round(cssHeight * scale));
  if (width > PLOT_PNG_MAX_EDGE || height > PLOT_PNG_MAX_EDGE) {
    throw new Error(
      `PNG export failed: requested ${width} × ${height}px exceeds the ${PLOT_PNG_MAX_EDGE}px edge limit. Choose a lower scale.`,
    );
  }
  if (width * height > PLOT_PNG_MAX_PIXELS) {
    throw new Error(
      `PNG export failed: requested ${width} × ${height}px (${((width * height) / 1_000_000).toFixed(1)}M px) exceeds the 16M pixel limit. Choose a lower scale.`,
    );
  }
  return { width, height };
}

export function canvasToPngBlob(canvas: HTMLCanvasElement): Promise<Blob> {
  return new Promise((resolve, reject) => {
    try {
      if (typeof canvas.toBlob === "function") {
        canvas.toBlob((blob) => {
          if (blob) {
            resolve(blob);
          } else {
            reject(new Error("PNG export failed: the browser could not encode the canvas as PNG."));
          }
        }, "image/png");
        return;
      }
      if (typeof canvas.toDataURL === "function") {
        const dataUrl = canvas.toDataURL("image/png");
        const base64 = dataUrl.split(",")[1] ?? "";
        const binary = atob(base64);
        const bytes = new Uint8Array(binary.length);
        for (let i = 0; i < binary.length; i += 1) {
          bytes[i] = binary.charCodeAt(i);
        }
        resolve(new Blob([bytes], { type: "image/png" }));
        return;
      }
      reject(new Error("PNG export failed: canvas encoding is unavailable in this environment."));
    } catch (error) {
      reject(
        error instanceof Error
          ? error
          : new Error("PNG export failed: the browser could not read the canvas."),
      );
    }
  });
}

export function downloadBlob(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  try {
    document.body.append(link);
    link.click();
  } finally {
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
}

export function downloadExport3DResult(result: Export3DResult): void {
  const blob = new Blob([new Uint8Array(result.bytes)], { type: result.mimeType });
  downloadBlob(blob, result.filename);
}

function isTransparentCssColor(value: string | null | undefined): boolean {
  if (!value) return true;
  return value === "transparent" || /rgba\([^)]*,\s*0(?:\.0+)?\s*\)$/.test(value);
}

function isVisibleElement(el: Element, boundary: ParentNode): boolean {
  const view = el.ownerDocument.defaultView;
  let current: Element | null = el;
  while (current && current !== boundary) {
    if (current.hasAttribute("hidden")) return false;
    const style = view?.getComputedStyle(current);
    if (
      style?.display === "none" ||
      style?.visibility === "hidden" ||
      Number.parseFloat(style?.opacity ?? "1") === 0
    ) {
      return false;
    }
    current = current.parentElement;
  }
  const rect = el.getBoundingClientRect();
  return rect.width > 0 && rect.height > 0;
}

function drawRoundedRect(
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

/**
 * Composites visible canvases (and optional planar axes/legends/labels) inside a
 * 2D plot host synchronously into a bounded `HTMLCanvasElement`.
 */
export function captureElementCanvasesToCanvas(
  root: HTMLElement,
  options: {
    readonly background: PlotPngBackground;
    readonly scale: PlotPngScale;
    readonly annotations: boolean;
  },
): HTMLCanvasElement {
  const rootRect = root.getBoundingClientRect();
  const { width, height } = resolvePlotPngDimensions(
    rootRect.width,
    rootRect.height,
    options.scale,
  );
  const output = root.ownerDocument.createElement("canvas");
  output.width = width;
  output.height = height;
  const ctx = output.getContext("2d");
  if (!ctx) {
    throw new Error("PNG export failed: could not allocate 2D compositor context.");
  }
  const view = root.ownerDocument.defaultView;
  const scaleX = width / rootRect.width;
  const scaleY = height / rootRect.height;
  ctx.setTransform(scaleX, 0, 0, scaleY, 0, 0);
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = "high";

  if (options.background === "view") {
    const bgStyle = view?.getComputedStyle(root);
    let fill = bgStyle?.backgroundColor;
    if (isTransparentCssColor(fill)) {
      const ancestor = root.closest<HTMLElement>(".fm-spatial-viewer, .fm-analysis-plots__panel");
      fill = ancestor ? view?.getComputedStyle(ancestor).backgroundColor : undefined;
    }
    ctx.fillStyle = !isTransparentCssColor(fill) ? fill! : "white";
    ctx.fillRect(0, 0, rootRect.width, rootRect.height);
  }

  const canvases = Array.from(root.querySelectorAll<HTMLCanvasElement>("canvas")).filter(
    (c) => c.width > 0 && c.height > 0 && isVisibleElement(c, root),
  );
  if (canvases.length === 0) {
    throw new Error("PNG export failed: no visible plot canvas is ready.");
  }

  for (const source of canvases) {
    const rect = source.getBoundingClientRect();
    const x = rect.left - rootRect.left;
    const y = rect.top - rootRect.top;
    const style = view?.getComputedStyle(source);
    ctx.save();
    const opacity = Number.parseFloat(style?.opacity ?? "1");
    ctx.globalAlpha = Number.isFinite(opacity) ? Math.min(1, Math.max(0, opacity)) : 1;
    ctx.drawImage(source, x, y, rect.width, rect.height);
    ctx.restore();
  }

  if (options.annotations && view) {
    // Draw planar colorbar legends and compare-cell labels if present inside root
    const legends = Array.from(
      root.querySelectorAll<HTMLElement>(".fm-field-map__colorbar, .fm-spatial-viewer__compare-label"),
    ).filter((el) => isVisibleElement(el, root));
    for (const legend of legends) {
      const rect = legend.getBoundingClientRect();
      const x = rect.left - rootRect.left;
      const y = rect.top - rootRect.top;
      const style = view.getComputedStyle(legend);
      ctx.save();
      if (!isTransparentCssColor(style.backgroundColor)) {
        ctx.fillStyle = style.backgroundColor;
        drawRoundedRect(ctx, x, y, rect.width, rect.height, Number.parseFloat(style.borderRadius) || 0);
        ctx.fill();
      }
      const borderW = Number.parseFloat(style.borderTopWidth || "0");
      if (borderW > 0 && style.borderTopStyle !== "none") {
        ctx.strokeStyle = style.borderTopColor || "transparent";
        ctx.lineWidth = borderW;
        drawRoundedRect(ctx, x, y, rect.width, rect.height, Number.parseFloat(style.borderRadius) || 0);
        ctx.stroke();
      }
      ctx.restore();

      for (const ramp of legend.querySelectorAll<HTMLElement>(".fm-field-map__colorbar-ramp")) {
        if (!isVisibleElement(ramp, legend)) continue;
        const r = ramp.getBoundingClientRect();
        const rx = r.left - rootRect.left;
        const ry = r.top - rootRect.top;
        const stops = getScalarColorPaletteStops(normalizeScalarColorPalette(ramp.dataset.colormap));
        const grad = ctx.createLinearGradient(rx, ry, rx + r.width, ry);
        stops.forEach((stop, idx) => {
          grad.addColorStop(
            idx / Math.max(1, stops.length - 1),
            `rgb(${Math.round(stop[0] * 255)}, ${Math.round(stop[1] * 255)}, ${Math.round(stop[2] * 255)})`,
          );
        });
        ctx.fillStyle = grad;
        ctx.fillRect(rx, ry, r.width, r.height);
      }

      for (const leaf of legend.querySelectorAll<HTMLElement>("span, p")) {
        if (leaf.children.length > 0 || !isVisibleElement(leaf, legend)) continue;
        const text = leaf.textContent?.replace(/\s+/g, " ").trim();
        if (!text) continue;
        const lr = leaf.getBoundingClientRect();
        const ls = view.getComputedStyle(leaf);
        ctx.save();
        ctx.fillStyle = ls.color || "black";
        ctx.font =
          ls.font ||
          [ls.fontStyle, ls.fontWeight, ls.fontSize, ls.fontFamily].filter(Boolean).join(" ") ||
          "11px sans-serif";
        ctx.textBaseline = "middle";
        ctx.textAlign = ls.textAlign === "right" ? "right" : ls.textAlign === "center" ? "center" : "left";
        const tx =
          ctx.textAlign === "right"
            ? lr.right - rootRect.left
            : ctx.textAlign === "center"
              ? lr.left - rootRect.left + lr.width * 0.5
              : lr.left - rootRect.left;
        ctx.fillText(text, tx, lr.top - rootRect.top + lr.height * 0.5, lr.width);
        ctx.restore();
      }
    }

    // Draw planar axis tracks, ticks, and text if present
    for (const axes of root.querySelectorAll<HTMLElement>(".fm-field-map__axes")) {
      for (const track of axes.querySelectorAll<HTMLElement>(".fm-field-map__axis-track")) {
        if (!isVisibleElement(track, axes)) continue;
        const tr = track.getBoundingClientRect();
        const ts = view.getComputedStyle(track);
        ctx.save();
        ctx.strokeStyle = ts.borderTopColor || ts.borderRightColor || "currentColor";
        ctx.lineWidth = Math.max(0.5, Number.parseFloat(ts.borderTopWidth || "1"));
        ctx.beginPath();
        if (track.closest(".fm-field-map__axis--horizontal")) {
          const ty = tr.top - rootRect.top;
          ctx.moveTo(tr.left - rootRect.left, ty);
          ctx.lineTo(tr.right - rootRect.left, ty);
        } else {
          const tx = tr.right - rootRect.left;
          ctx.moveTo(tx, tr.top - rootRect.top);
          ctx.lineTo(tx, tr.bottom - rootRect.top);
        }
        ctx.stroke();
        ctx.restore();
      }
      for (const leaf of axes.querySelectorAll<HTMLElement>("span")) {
        if (leaf.children.length > 0 || !isVisibleElement(leaf, axes)) continue;
        const text = leaf.textContent?.replace(/\s+/g, " ").trim();
        if (!text) continue;
        const lr = leaf.getBoundingClientRect();
        const ls = view.getComputedStyle(leaf);
        ctx.save();
        ctx.fillStyle = ls.color || "black";
        ctx.font =
          ls.font ||
          [ls.fontStyle, ls.fontWeight, ls.fontSize, ls.fontFamily].filter(Boolean).join(" ") ||
          "11px sans-serif";
        ctx.textBaseline = "middle";
        const isVert =
          leaf.classList.contains("fm-field-map__axis-title") &&
          leaf.closest(".fm-field-map__axis--vertical") !== null;
        if (isVert) {
          ctx.translate(lr.left - rootRect.left + lr.width * 0.5, lr.top - rootRect.top + lr.height * 0.5);
          ctx.rotate(-Math.PI / 2);
          ctx.textAlign = "center";
          ctx.fillText(text, 0, 0, lr.height);
        } else {
          ctx.textAlign = "left";
          ctx.fillText(text, lr.left - rootRect.left, lr.top - rootRect.top + lr.height * 0.5, lr.width);
        }
        ctx.restore();
      }
    }
  }

  return output;
}

/**
 * Composites visible canvases (and optional planar axes/legends/labels) inside a
 * 2D plot host into a single high-DPI PNG Blob with optional transparent background.
 */
export async function captureElementCanvasesPng(
  root: HTMLElement,
  options: {
    readonly background: PlotPngBackground;
    readonly scale: PlotPngScale;
    readonly annotations: boolean;
  },
): Promise<Blob> {
  return canvasToPngBlob(captureElementCanvasesToCanvas(root, options));
}
