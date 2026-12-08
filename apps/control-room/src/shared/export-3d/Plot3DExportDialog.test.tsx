// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { Plot3DExportDialog } from "./Plot3DExportDialog";
import {
  resolvePlotPngDimensions,
  resolvePlotPngFilename,
  sanitizeExportFilenameStem,
} from "./plot3dExportHelpers";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let mountNode: HTMLDivElement | null = null;
let activeRoot: Root | null = null;

async function renderDialog(element: ReactElement): Promise<void> {
  mountNode = document.createElement("div");
  document.body.appendChild(mountNode);
  activeRoot = createRoot(mountNode);
  await act(async () => {
    activeRoot!.render(element);
  });
}

function findByLabelText<T extends HTMLElement = HTMLElement>(labelText: string): T {
  const labels = Array.from(document.body.querySelectorAll("label"));
  for (const label of labels) {
    if (label.textContent?.trim() !== labelText) continue;
    const htmlFor = label.getAttribute("for");
    if (htmlFor) {
      const target = document.getElementById(htmlFor);
      if (target) return target as T;
    }
    const nested = label.querySelector("input, select, textarea");
    if (nested) return nested as T;
  }
  throw new Error(`Could not find form control labeled "${labelText}"`);
}

function findButtonByText(text: string): HTMLButtonElement {
  const buttons = Array.from(document.body.querySelectorAll("button"));
  const found = buttons.find((btn) => btn.textContent?.trim() === text);
  if (!found) {
    throw new Error(`Could not find button with text "${text}"`);
  }
  return found;
}

function setNativeControlValue(
  element: HTMLInputElement | HTMLSelectElement,
  value: string,
): void {
  const proto =
    element instanceof HTMLSelectElement
      ? HTMLSelectElement.prototype
      : HTMLInputElement.prototype;
  const descriptor = Object.getOwnPropertyDescriptor(proto, "value");
  descriptor?.set?.call(element, value);
  element.dispatchEvent(new Event("input", { bubbles: true }));
  element.dispatchEvent(new Event("change", { bubbles: true }));
}

beforeEach(() => {
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe(): void {}
      unobserve(): void {}
      disconnect(): void {}
    };
  }
});

afterEach(async () => {
  if (activeRoot) {
    await act(async () => {
      activeRoot!.unmount();
    });
    activeRoot = null;
  }
  if (mountNode?.parentNode) {
    mountNode.parentNode.removeChild(mountNode);
  }
  mountNode = null;
  document.body.innerHTML = "";
});

describe("plot3dExportHelpers", () => {
  it("sanitizes filenames and appends .png without doubling extensions", () => {
    expect(sanitizeExportFilenameStem(" my plot / 3D .glb ")).toBe("my-plot-3D");
    expect(resolvePlotPngFilename("dispersion_f0.png", "fallback")).toBe("dispersion_f0.png");
    expect(resolvePlotPngFilename("  ", "fullmag-dispersion-3d")).toBe("fullmag-dispersion-3d.png");
  });

  it("validates bounded PNG capture dimensions at 1x, 2x, and 4x", () => {
    expect(resolvePlotPngDimensions(640, 400, 1)).toEqual({ width: 640, height: 400 });
    expect(resolvePlotPngDimensions(640, 400, 2)).toEqual({ width: 1280, height: 800 });
    expect(resolvePlotPngDimensions(640, 400, 4)).toEqual({ width: 2560, height: 1600 });
    expect(() => resolvePlotPngDimensions(0, 400, 1)).toThrow(/zero dimensions/i);
    expect(() => resolvePlotPngDimensions(3000, 2000, 4)).toThrow(/edge limit|pixel limit/i);
  });
});

describe("Plot3DExportDialog", () => {
  it("renders dual PNG (2D) + 3D model tabs and forwards chosen PNG options", async () => {
    const onExportPng = vi.fn().mockResolvedValue(undefined);
    const onExport3D = vi.fn().mockResolvedValue(undefined);
    const onOpenChange = vi.fn();

    await renderDialog(
      <Plot3DExportDialog
        description="3D Dispersion f(k_z, k_y)"
        initialMode="png"
        model3DConfig={{
          summaryBadges: [{ label: "ANALYTIC MODEL" }],
          summaryMeta: "41×41 grid · 1,681 vertices",
          toggles: [
            {
              id: "animate",
              label: "Animate mode phase",
              defaultChecked: false,
              hideForFormats: ["vtu"],
            },
            {
              id: "wireframe",
              label: "Include mesh edges",
              defaultChecked: false,
            },
          ],
          onExport3D,
        }}
        onOpenChange={onOpenChange}
        open
        pngConfig={{
          orientationGizmoLabel: "Include H₀ slab gizmo",
          showAlignToAxis: true,
          onExportPng,
        }}
        suggestedFilenameStem="fullmag-dispersion-3d"
        title="Export 3D Dispersion"
      />,
    );

    const tabs = Array.from(document.body.querySelectorAll('[role="tab"]')).map((el) =>
      el.textContent?.trim(),
    );
    expect(tabs).toEqual(["PNG (2D)", "3D model"]);

    const bgSelect = findByLabelText<HTMLSelectElement>("PNG background");
    const scaleSelect = findByLabelText<HTMLSelectElement>("PNG resolution");
    const fileInput = findByLabelText<HTMLInputElement>("File name");
    const alignCheckbox = findByLabelText<HTMLInputElement>("Center and align to axis");

    await act(async () => {
      setNativeControlValue(bgSelect, "transparent");
      setNativeControlValue(scaleSelect, "4");
      setNativeControlValue(fileInput, "custom-fig");
      alignCheckbox.click();
    });

    await act(async () => {
      findButtonByText("Export PNG").click();
    });

    expect(onExportPng).toHaveBeenCalledTimes(1);
    expect(onExportPng).toHaveBeenCalledWith({
      background: "transparent",
      scale: 4,
      annotations: true,
      orientationGizmo: true,
      alignToAxis: true,
      filename: "custom-fig.png",
    });
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("hides VTU-incompatible toggles, updates VTK labels/coordinates, and forwards 3D options", async () => {
    const onExport3D = vi.fn().mockResolvedValue(undefined);

    await renderDialog(
      <Plot3DExportDialog
        description="Spatial 3D mode"
        initialMode="3d"
        model3DConfig={{
          coordinateModeOptions: [
            { value: "normalized", label: "Display proportions" },
            { value: "physical", label: "Physical units" },
          ],
          defaultCoordinateMode: (fmt) => (fmt === "vtu" || fmt === "vtu_zip" ? "physical" : "normalized"),
          toggles: [
            {
              id: "vectors",
              label: "Include vector arrows",
              labelForVtk: "Include vector field data",
              defaultChecked: true,
            },
            {
              id: "animate",
              label: "Animate mode phase",
              defaultChecked: false,
              hideForFormats: ["vtu"],
            },
          ],
          onExport3D,
        }}
        onOpenChange={() => {}}
        open
        pngConfig={{ onExportPng: vi.fn().mockResolvedValue(undefined) }}
        suggestedFilenameStem="fullmag-mode-1"
        title="Export 3D Spatial View"
      />,
    );

    expect(document.body.textContent).toContain("Include vector arrows");
    expect(document.body.textContent).toContain("Animate mode phase");

    const formatSelect = findByLabelText<HTMLSelectElement>("Format");
    await act(async () => {
      setNativeControlValue(formatSelect, "vtu");
    });

    expect(document.body.textContent).toContain("Include vector field data");
    expect(document.body.textContent).not.toContain("Animate mode phase");
    expect(findByLabelText<HTMLSelectElement>("Coordinates").value).toBe("physical");

    await act(async () => {
      findButtonByText("Export 3D").click();
    });

    expect(onExport3D).toHaveBeenCalledTimes(1);
    const call = onExport3D.mock.calls[0]![0];
    expect(call.format).toBe("vtu");
    expect(call.filename).toBe("fullmag-mode-1");
    expect(call.coordinateMode).toBe("physical");
    expect(call.toggles.vectors).toBe(true);
    expect(call.signal).toBeInstanceOf(AbortSignal);
  });

  it("renders PNG-only dialog without 3D tab and reports errors via role=alert", async () => {
    const onExportPng = vi.fn().mockRejectedValue(new Error("Canvas allocation failed"));

    await renderDialog(
      <Plot3DExportDialog
        description="2D IFC"
        onOpenChange={() => {}}
        open
        pngConfig={{ onExportPng }}
        suggestedFilenameStem="fullmag-ifc-2d"
        title="Export 2D IFC PNG"
      />,
    );

    expect(document.body.querySelectorAll('[role="tab"]').length).toBe(0);

    await act(async () => {
      findButtonByText("Export PNG").click();
    });

    const alert = document.body.querySelector('[role="alert"]');
    expect(alert?.textContent).toContain("Canvas allocation failed");
  });

  it("renders Animation tab (MP4/GIF), forwards animation options and progress, and supports cancel", async () => {
    const onExportAnimation = vi.fn().mockResolvedValue(undefined);
    const onOpenChange = vi.fn();

    await renderDialog(
      <Plot3DExportDialog
        animationConfig={{
          summaryMeta: "3D WebGL view · Mode 0 · 0.26 GHz",
          supportsAnimatedGlbHint: true,
          onExportAnimation,
        }}
        description="Mode 0 · 0.26 GHz · FEM surface"
        initialMode="animation"
        model3DConfig={{
          onExport3D: vi.fn().mockResolvedValue(undefined),
        }}
        onOpenChange={onOpenChange}
        open
        pngConfig={{ onExportPng: vi.fn().mockResolvedValue(undefined) }}
        suggestedFilenameStem="fullmag-analyze-3d-mode-0"
        title="Export 3D Spatial Mode"
      />,
    );

    const tabs = Array.from(document.body.querySelectorAll('[role="tab"]')).map((el) =>
      el.textContent?.trim(),
    );
    expect(tabs).toEqual(["PNG (2D)", "Animation", "3D model"]);

    const formatSelect = findByLabelText<HTMLSelectElement>("Animation format");
    const fpsSelect = findByLabelText<HTMLSelectElement>("Frame rate");
    const durationSelect = findByLabelText<HTMLSelectElement>("Cycle duration (0°→360°)");
    const scaleSelect = findByLabelText<HTMLSelectElement>("Animation resolution");

    await act(async () => {
      setNativeControlValue(formatSelect, "gif");
    });
    // Switching to GIF defaults FPS to 15 automatically unless manually overridden
    expect(fpsSelect.value).toBe("15");

    await act(async () => {
      setNativeControlValue(fpsSelect, "24");
      setNativeControlValue(durationSelect, "2");
      setNativeControlValue(scaleSelect, "2");
    });

    await act(async () => {
      findButtonByText("Export GIF").click();
    });

    expect(onExportAnimation).toHaveBeenCalledTimes(1);
    const call = onExportAnimation.mock.calls[0]![0];
    expect(call.format).toBe("gif");
    expect(call.fps).toBe(24);
    expect(call.durationSeconds).toBe(2);
    expect(call.scale).toBe(2);
    expect(call.includeAnnotations).toBe(true);
    expect(call.includePhaseIndicator).toBe(true);
    expect(call.filename).toBe("fullmag-analyze-3d-mode-0.gif");
    expect(call.signal).toBeInstanceOf(AbortSignal);
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });
});
