// @vitest-environment jsdom
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildTextureOverlayModel,
  hitTestTextureMarker2D,
  screenPxToSectionUv,
  sectionUvToScreenPx,
  type TextureOverlaySpec,
} from "@/shared/domain/analysis/textureOverlay";
import { PlanarTextureOverlay } from "../components/PlanarTextureOverlay";
import { buildFieldMapRenderModel } from "../model/fieldMapRenderModel";
import { PlanarSurface } from "./PlanarSurface";

let activeRoot: Root | null = null;
let activeContainer: HTMLDivElement | null = null;

function createCanvas2DMock() {
  return {
    canvas: { width: 500, height: 500 },
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    font: "",
    textAlign: "left",
    textBaseline: "alphabetic",
    globalAlpha: 1,
    imageSmoothingEnabled: false,
    clearRect: vi.fn(),
    fillRect: vi.fn(),
    strokeRect: vi.fn(),
    beginPath: vi.fn(),
    closePath: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    arc: vi.fn(),
    ellipse: vi.fn(),
    rect: vi.fn(),
    clip: vi.fn(),
    stroke: vi.fn(),
    fill: vi.fn(),
    save: vi.fn(),
    restore: vi.fn(),
    scale: vi.fn(),
    translate: vi.fn(),
    setTransform: vi.fn(),
    setLineDash: vi.fn(),
    drawImage: vi.fn(),
    putImageData: vi.fn(),
    createImageData: (w: number, h: number) => ({
      width: Math.max(1, w),
      height: Math.max(1, h),
      data: new Uint8ClampedArray(Math.max(1, w) * Math.max(1, h) * 4),
    }),
    fillText: vi.fn(),
    measureText: (t: string) => ({ width: t.length * 6 }),
  } as unknown as CanvasRenderingContext2D;
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class ResizeObserverMock {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
  if (typeof globalThis.Worker === "undefined") {
    globalThis.Worker = class WorkerMock {
      onmessage: ((event: MessageEvent) => void) | null = null;
      onerror: ((event: ErrorEvent) => void) | null = null;
      postMessage() {}
      terminate() {}
      addEventListener() {}
      removeEventListener() {}
    } as unknown as typeof Worker;
  }
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(
    ((contextId: string) => (contextId === "2d" ? createCanvas2DMock() : null)) as never,
  );
});

afterEach(() => {
  if (activeRoot) {
    act(() => {
      activeRoot?.unmount();
    });
    activeRoot = null;
  }
  if (activeContainer) {
    activeContainer.remove();
    activeContainer = null;
  }
});

function mountDom(element: ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(element);
  });
  activeContainer = container;
  activeRoot = root;
  return {
    container,
    rerender: (next: ReactElement) => {
      act(() => {
        root.render(next);
      });
    },
  };
}

function createMinimalPlanarModel(
  bounds: readonly [number, number, number, number] = [0, 100e-9, 0, 100e-9],
) {
  const scalar = new Float64Array(16);
  const mask = new Uint8Array(16).fill(1);
  return buildFieldMapRenderModel({
    bounds,
    canonicalUnit: "1",
    colormap: "rdbu",
    component: "z",
    frame: {
      origin: [0, 0, 0],
      uAxis: [1, 0, 0],
      vAxis: [0, 1, 0],
      normal: [0, 0, 1],
    },
    interaction: { panU: 0, panV: 0, zoom: 1 },
    layers: {
      contours: false,
      mesh: false,
      probes: true,
      raster: true,
      streamlines: false,
      vectors: false,
    },
    mask,
    range: { mode: "auto" },
    rasterOpacity: 1,
    resolution: [4, 4],
    sampleIdentity: "sample-rev-1",
    scalar,
    vectorBudget: 64,
    vectorScale: 1,
    vectorStyle: {
      color: "var(--fm-text-primary)",
      colorMode: "monochrome",
      lengthMode: "uniform",
      opacity: 1,
      thickness: 1,
    },
    vectors: null,
    worldVectors: null,
  })!;
}

describe("PlanarSurface + PlanarTextureOverlay 2D texture track rendering and 1px hit-testing", () => {
  it("renders PBC-broken polylines, culled dense labels, and non-color polarity glyphs (+ / ×) inside fieldOverlayContent without hijacking pan/zoom", () => {
    const viewportBounds: readonly [number, number, number, number] = [0, 100e-9, 0, 100e-9];
    const renderModel = createMinimalPlanarModel(viewportBounds);

    const spec: TextureOverlaySpec = {
      overlayId: "planar-ov-1",
      sourceId: "live:mon-1",
      support: {
        plane: "xy",
        originM: [0, 0, 0],
        periodicAxes: ["u"],
        periodicBoundsUvM: viewportBounds,
      },
      tracks: [
        {
          trackId: "sk-1",
          label: "#1",
          samples: [
            { trackId: "sk-1", timeS: 0, wrappedUvM: [90e-9, 50e-9], imageShift: [0, 0], polarity: -1 },
            { trackId: "sk-1", timeS: 1e-9, wrappedUvM: [97e-9, 50e-9], imageShift: [0, 0], polarity: -1 },
            // PBC seam jump across u = 100 nm -> splits into 2 polylines
            { trackId: "sk-1", timeS: 2e-9, wrappedUvM: [5e-9, 50e-9], imageShift: [1, 0], polarity: -1 },
            {
              trackId: "sk-1",
              timeS: 3e-9,
              wrappedUvM: [25e-9, 50e-9],
              imageShift: [1, 0],
              polarity: -1,
              velocityUvMS: [10, 0],
              radiusM: 6e-9,
            },
          ],
        },
        {
          trackId: "sk-2",
          label: "#2",
          samples: [
            {
              trackId: "sk-2",
              timeS: 3e-9,
              wrappedUvM: [75e-9, 40e-9],
              polarity: 1,
              velocityUvMS: [-10, 0],
              radiusM: 6e-9,
            },
          ],
        },
      ],
      selectedTrackIds: ["sk-1"],
      referenceRings: [{ kind: "core_radius", centerUvM: [25e-9, 50e-9], radiusM: 12e-9 }],
    };

    const overlayModel = buildTextureOverlayModel(spec)!;
    const onInteraction = vi.fn();
    let selectedTrackFromClick: string | null = null;

    const { container, rerender } = mountDom(
      createElement(PlanarSurface, {
        model: renderModel,
        onInteraction,
        onPin: (u, v) => {
          const hit = hitTestTextureMarker2D(
            [u, v],
            renderModel.viewport,
            { width: 500, height: 500 },
            overlayModel.markers,
          );
          if (hit) selectedTrackFromClick = hit.trackId;
        },
        fieldOverlayContent: createElement(PlanarTextureOverlay, {
          model: overlayModel,
          viewportBoundsUvM: renderModel.viewport,
        }),
      }),
    );

    const overlayRoot = container.querySelector(".fm-planar-texture-overlay") as HTMLElement | null;
    expect(overlayRoot).not.toBeNull();
    // Overlay container must be pointer-events: none so canvas pan/zoom/crop gestures pass straight through
    expect(overlayRoot!.style.pointerEvents).toBe("none");
    expect(overlayRoot!.getAttribute("data-has-pbc-breaks")).toBe("true");
    expect(container.querySelectorAll("polyline[data-track-id='sk-1']")).toHaveLength(2);

    // Non-color polarity glyphs & legend for colorblind accessibility
    const marker1 = container.querySelector("[data-texture-marker='sk-1']");
    const marker2 = container.querySelector("[data-texture-marker='sk-2']");
    expect(marker1?.textContent).toContain("×");
    expect(marker2?.textContent).toContain("+");
    expect(container.querySelector("[data-texture-overlay-legend]")?.textContent).toContain("P=+1");

    // Keyboard pan/zoom on the underlying PlanarSurface canvas continues to work unimpeded
    const mainCanvas = container.querySelector("canvas.fm-field-map__canvas") as HTMLCanvasElement;
    expect(mainCanvas).not.toBeNull();
    act(() => {
      mainCanvas.dispatchEvent(new KeyboardEvent("keydown", { key: "+", bubbles: true }));
    });
    expect(onInteraction).toHaveBeenCalledTimes(1);

    // 1px CSS projection correspondence & click hit-test
    vi.spyOn(mainCanvas, "getBoundingClientRect").mockReturnValue({
      x: 0,
      y: 0,
      left: 0,
      top: 0,
      right: 500,
      bottom: 500,
      width: 500,
      height: 500,
      toJSON: () => ({}),
    });
    const marker1Px = sectionUvToScreenPx(25e-9, 50e-9, renderModel.viewport, {
      width: 500,
      height: 500,
    });
    expect(marker1Px.xPx).toBeCloseTo(125, 6);
    expect(marker1Px.yPx).toBeCloseTo(250, 6);

    // Sub-pixel offset (0.6 px) still hits `sk-1` cleanly
    const subPixelUv = screenPxToSectionUv(125.6, 249.5, renderModel.viewport, {
      width: 500,
      height: 500,
    });
    const subHit = hitTestTextureMarker2D(
      subPixelUv,
      renderModel.viewport,
      { width: 500, height: 500 },
      overlayModel.markers,
    );
    expect(subHit?.trackId).toBe("sk-1");
    expect(subHit!.distancePx).toBeLessThan(1);

    act(() => {
      mainCanvas.dispatchEvent(
        new MouseEvent("click", { clientX: 125.4, clientY: 250.3, bubbles: true }),
      );
    });
    expect(selectedTrackFromClick).toBe("sk-1");

    // Switching plane / layer (`xz`) hides the `xy`-scoped overlay cleanly
    const mismatched = buildTextureOverlayModel(spec, { activeSourceId: "different-layer" });
    rerender(
      createElement(PlanarSurface, {
        model: renderModel,
        fieldOverlayContent: mismatched
          ? createElement(PlanarTextureOverlay, {
              model: mismatched,
              viewportBoundsUvM: renderModel.viewport,
            })
          : null,
      }),
    );
    expect(container.querySelector(".fm-planar-texture-overlay")).toBeNull();
  });
});
