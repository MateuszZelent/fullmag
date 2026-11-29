import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  findElement,
  installSimulationPreparationTestDom,
  TestElement,
  TestEvent,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { planarToolStore } from "@/kernel/visualization/planarToolStore";

import { fieldMapDisplayStore } from "../model/fieldMapDisplayStore";
import { PLANAR_OCCUPANCY } from "../model/planarOccupancy";
import { planarModelRenderKey, resolvePlanarEvidenceStatus } from "../model/fieldMapEvidence";
import { buildFieldMapRenderModel } from "../model/fieldMapRenderModel";
import type {
  PlanarColorizeRequest,
  PlanarColorizeResponse,
} from "./planarRendererProtocol";
import { colorizePlanarRendererRequest } from "./planarRendererTask";
import { PlanarSurface } from "./PlanarSurface";
import { PlanarOverlaySurface } from "./PlanarOverlaySurface";

function makeRenderModel(
  values: readonly number[],
  bounds: readonly [number, number, number, number],
  mask?: Uint8Array,
  resolution: readonly [number, number] = [values.length, 1],
) {
  return buildFieldMapRenderModel({
    bounds,
    canonicalUnit: "m",
    component: "magnitude",
    frame: {
      normal: [0, 0, 1],
      origin: [0, 0, 0],
      uAxis: [1, 0, 0],
      vAxis: [0, 1, 0],
    },
    layers: { contours: true, mesh: false, raster: true, vectors: false },
    mask,
    range: { mode: "auto" },
    resolution,
    sampleIdentity: '"fm-planar-sha256:current"',
    scalar: new Float64Array(values),
  });
}

describe("PlanarSurface lifecycle", () => {
  afterEach(() => {
    planarToolStore.reset();
    fieldMapDisplayStore.reset();
  });

  it("acknowledges unchanged overlay pixels to a reused buffer without recreating canvases", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    const context = {
      beginPath: vi.fn(), clearRect: vi.fn(), drawImage: vi.fn(),
      lineTo: vi.fn(), moveTo: vi.fn(), restore: vi.fn(), save: vi.fn(),
      scale: vi.fn(), stroke: vi.fn(), translate: vi.fn(),
    } as unknown as CanvasRenderingContext2D;
    const createElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tag: string) => {
      const element = createElement(tag);
      if (tag === "canvas") Object.assign(element, { getContext: () => context, width: 0, height: 0 });
      return element;
    }) as typeof dom.document.createElement;
    const previousObserver = Object.getOwnPropertyDescriptor(globalThis, "ResizeObserver");
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class {
      constructor(private readonly callback: ResizeObserverCallback) {}
      observe(target: Element) {
        this.callback([{ target, contentRect: { width: 100, height: 100 } } as ResizeObserverEntry], this as unknown as ResizeObserver);
      }
      disconnect() {}
      unobserve() {}
    } });
    const model = buildFieldMapRenderModel({
      bounds: [0, 1, 0, 1], canonicalUnit: "A/m", component: "magnitude",
      frame: { normal: [0, 0, 1], origin: [0, 0, 0], uAxis: [1, 0, 0], vAxis: [0, 1, 0] },
      layers: { raster: false, vectors: false, contours: false, mesh: false },
      range: { mode: "auto" }, resolution: [1, 1], scalar: new Float64Array([1]), sampleIdentity: "unchanged",
    });
    const first = vi.fn();
    const reused = vi.fn();
    try {
      await act(async () => { root.render(<PlanarOverlaySurface id="magnet" quantityId="m" model={model} onRenderEvidence={first} />); });
      expect(first).toHaveBeenCalled();
      const canvas = findElement(container, (element) => element.tagName === "CANVAS", "overlay canvas");
      const draws = (context.clearRect as ReturnType<typeof vi.fn>).mock.calls.length;
      await act(async () => { root.render(<PlanarOverlaySurface id="magnet" quantityId="m" model={model} onRenderEvidence={reused} />); });
      expect(reused).toHaveBeenCalledWith(expect.objectContaining({ renderKey: planarModelRenderKey(model) }));
      expect(findElement(container, (element) => element.tagName === "CANVAS", "reused canvas")).toBe(canvas);
      expect((context.clearRect as ReturnType<typeof vi.fn>).mock.calls).toHaveLength(draws);
    } finally {
      await act(async () => root.unmount());
      if (previousObserver) Object.defineProperty(globalThis, "ResizeObserver", previousObserver);
      else Reflect.deleteProperty(globalThis, "ResizeObserver");
      dom.restore();
    }
  });
  it("places the probe readout overlay inside the canvas stack", () => {
    const html = renderToStaticMarkup(
      <PlanarSurface
        model={makeRenderModel([1, 2], [0, 2, 0, 1])}
        probeOverlay={<table className="fm-planar-node-readout__table"><tbody /></table>}
      />,
    );
    expect(html).toMatch(
      /<div class="fm-field-map__canvas-stack"[^>]*>[\s\S]*<table class="fm-planar-node-readout__table">[\s\S]*<\/table>[\s\S]*<\/div>/,
    );
    expect(html).not.toContain("fm-field-map__field-overlays");
    expect(html.match(/<canvas\b/g)).toHaveLength(2);
  });

  it("preserves an empty occupancy pixel through worker colorization and hover, then releases owned rendering resources", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    const putImageData = vi.fn();
    const drawImage = vi.fn();
    const clearRect = vi.fn();
    const canvasContext = {
      beginPath: vi.fn(),
      clearRect,
      drawImage,
      imageSmoothingEnabled: true,
      lineTo: vi.fn(),
      lineWidth: 0,
      moveTo: vi.fn(),
      putImageData,
      restore: vi.fn(),
      save: vi.fn(),
      scale: vi.fn(),
      setLineDash: vi.fn(),
      stroke: vi.fn(),
      strokeStyle: "",
      translate: vi.fn(),
    } as unknown as CanvasRenderingContext2D;
    const originalCreateElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tagName: string) => {
      const element = originalCreateElement(tagName);
      if (tagName.toLowerCase() === "canvas") {
        Object.assign(element, {
          getContext: vi.fn(() => canvasContext),
          height: 0,
          width: 0,
        });
      }
      return element;
    }) as typeof dom.document.createElement;

    const observers: Array<{
      callback: ResizeObserverCallback;
      disconnect: ReturnType<typeof vi.fn>;
    }> = [];
    class TestResizeObserver {
      readonly disconnect = vi.fn();

      constructor(
        readonly callback: ResizeObserverCallback,
      ) {
        observers.push(this);
      }

      observe(target: Element): void {
        this.callback(
          [{ contentRect: { height: 100, width: 200 } } as ResizeObserverEntry],
          this as unknown as ResizeObserver,
        );
        Object.assign(target, { clientHeight: 100, clientWidth: 200 });
      }

      unobserve(): void {}
    }

    const workers: TestWorker[] = [];
    const workerTransfers: Array<{
      after: readonly number[];
      before: readonly number[];
    }> = [];
    class TestWorker {
      onmessage: ((event: MessageEvent<PlanarColorizeResponse>) => void) | null = null;
      readonly terminate = vi.fn();

      constructor() {
        workers.push(this);
      }

      postMessage(
        request: PlanarColorizeRequest,
        transfer: Transferable[],
      ): void {
        const before = transfer.map((item) => (item as ArrayBuffer).byteLength);
        const workerRequest = structuredClone(request, { transfer });
        workerTransfers.push({
          after: transfer.map((item) => (item as ArrayBuffer).byteLength),
          before,
        });
        queueMicrotask(() => {
          this.onmessage?.({
            data: colorizePlanarRendererRequest(workerRequest),
          } as MessageEvent<PlanarColorizeResponse>);
        });
      }
    }

    const previousImageData = Object.getOwnPropertyDescriptor(globalThis, "ImageData");
    const previousWorker = Object.getOwnPropertyDescriptor(globalThis, "Worker");
    Object.defineProperty(globalThis, "ImageData", {
      configurable: true,
      value: class TestImageData {
        constructor(
          readonly data: Uint8ClampedArray,
          readonly width: number,
          readonly height: number,
        ) {}
      },
    });
    Object.defineProperty(globalThis, "ResizeObserver", {
      configurable: true,
      value: TestResizeObserver,
    });
    Object.defineProperty(globalThis, "Worker", {
      configurable: true,
      value: TestWorker,
    });

    const mask = new Uint8Array([
      PLANAR_OCCUPANCY.empty,
      PLANAR_OCCUPANCY.occupied,
    ]).buffer;
    const onPin = vi.fn();
    const onRenderEvidence = vi.fn();
    const initialModel = makeRenderModel(
      [10, 20],
      [2, 6, -4, 4],
      new Uint8Array(mask),
    );
    let scalarCanvas: TestElement | null = null;
    try {
      await act(async () => {
        root.render(
          <PlanarSurface
            model={initialModel}
            onPin={onPin}
            onRenderEvidence={onRenderEvidence}
          />,
        );
      });

      scalarCanvas = findElement(
        container,
        (element) => element.getAttribute("aria-label") === "Planar scalar field",
        "planar scalar canvas",
      );
      Object.assign(scalarCanvas, { clientHeight: 100, clientWidth: 200 });
      const horizontalAxis = findElement(
        container,
        (element) => element.getAttribute("aria-label") === "Horizontal x axis",
        "horizontal Cartesian axis",
      );
      const axes = findElement(
        container,
        (element) => element.getAttribute("data-planar-axis-preset") === "xy",
        "resolved planar axes",
      );
      expect(horizontalAxis.textContent).toContain("x (m)");
      expect(axes?.getAttribute("data-planar-axis-preset")).toBe("xy");
      expect(axes?.getAttribute("data-planar-plot-width")).toBe("200");
      expect(axes?.getAttribute("data-planar-plot-height")).toBe("100");
      expect(container.textContent).toContain("y (m)");
      expect(container.textContent).not.toContain("u (m)");
      expect(container.textContent).not.toContain("v (m)");
      const drawCountAfterFirstSize = clearRect.mock.calls.length;
      await act(async () => {
        for (let repeat = 0; repeat < 3; repeat += 1) {
          observers[0]!.callback(
            [{ contentRect: { height: 100, width: 200 } } as ResizeObserverEntry],
            observers[0] as unknown as ResizeObserver,
          );
        }
      });
      expect(clearRect).toHaveBeenCalledTimes(drawCountAfterFirstSize);
      expect(axes?.getAttribute("data-planar-plot-width")).toBe("200");
      expect(axes?.getAttribute("data-planar-plot-height")).toBe("100");

      const raster = putImageData.mock.calls[0]?.[0] as { data: Uint8ClampedArray };
      expect(workerTransfers).toEqual([{
        after: [0, 0],
        before: [16, 2],
      }]);
      expect(initialModel.scalar.byteLength).toBe(16);
      expect(Array.from(initialModel.scalar)).toEqual([10, 20]);
      expect(mask.byteLength).toBe(2);
      expect(Array.from(raster.data.slice(0, 4))).toEqual([0, 0, 0, 0]);
      expect(raster.data[7]).toBe(255);
      expect(onRenderEvidence).toHaveBeenLastCalledWith({
        renderKey: planarModelRenderKey(initialModel),
        glyphCount: 0,
        overlayCounts: { boundsSegments: 0, contours: 0, meshSegments: 0, pointMarkers: 0 },
        raster: {
          // Independent golden for transparent + viridis-midpoint RGBA pixels.
          checksum: "fnv1a32:66c65e3b",
          max: 20,
          min: 20,
          sampleCount: 2,
        },
        sampleIdentity: "\"fm-planar-sha256:current\"",
      });
      const renderedEvidence = onRenderEvidence.mock.lastCall?.[0];
      expect(
        resolvePlanarEvidenceStatus({
          metaIdentity: '"fm-planar-sha256:new"',
          metaStatus: "ready",
          renderEvidence: renderedEvidence,
          scalarIdentity: '"fm-planar-sha256:current"',
          scalarStatus: "loading",
        }),
      ).toBe("loading");
      expect(
        resolvePlanarEvidenceStatus({
          metaIdentity: '"fm-planar-sha256:current"',
          metaStatus: "ready",
          renderEvidence: renderedEvidence,
          scalarIdentity: '"fm-planar-sha256:stale"',
          scalarStatus: "ready",
        }),
      ).toBe("loading");

      const occupiedPointerMove = new TestEvent("pointermove", { bubbles: true });
      Object.assign(occupiedPointerMove, { clientX: 150, clientY: 50 });
      await act(async () => {
        scalarCanvas?.dispatchEvent(occupiedPointerMove);
      });
      // The cursor goes to the tool store (status bar); no badge on the canvas.
      expect(planarToolStore.getSnapshot().cursorUv).toEqual({ u_m: 5, v_m: 0 });
      expect(container.textContent).not.toContain("No sample");
      expect(canvasContext.setLineDash).toHaveBeenCalledWith([6, 4]);

      const emptyPointerMove = new TestEvent("pointermove", { bubbles: true });
      Object.assign(emptyPointerMove, { clientX: 25, clientY: 50 });
      await act(async () => {
        scalarCanvas?.dispatchEvent(emptyPointerMove);
      });
      expect(planarToolStore.getSnapshot().cursorUv).toEqual({ u_m: 2.5, v_m: 0 });
      expect(container.textContent).not.toContain("No sample");

      const pin = new TestEvent("keydown", { bubbles: true, key: "Enter" });
      await act(async () => {
        scalarCanvas?.dispatchEvent(pin);
      });
      expect(onPin).toHaveBeenCalledWith(4, 0);

      await act(async () => {
        root.render(<PlanarSurface model={{
          ...initialModel,
          interaction: { panU: 0, panV: 0, zoom: 2 },
          viewport: [3, 5, -2, 2],
        }} onPin={onPin} onRenderEvidence={onRenderEvidence} />);
      });
      expect(workers).toHaveLength(1);
      expect(workers[0]?.terminate).not.toHaveBeenCalled();
      expect(workerTransfers).toHaveLength(1);
      expect(observers).toHaveLength(1);
      expect(observers[0]?.disconnect).not.toHaveBeenCalled();

      await act(async () => root.unmount());
      expect(workers).toHaveLength(1);
      expect(workers[0]?.terminate).toHaveBeenCalledTimes(1);
      expect(observers).toHaveLength(1);
      expect(observers[0]?.disconnect).toHaveBeenCalledTimes(1);
      expect((scalarCanvas as unknown as { width: number }).width).toBe(0);
    } finally {
      await act(async () => root.unmount());
      if (previousImageData) {
        Object.defineProperty(globalThis, "ImageData", previousImageData);
      } else {
        Reflect.deleteProperty(globalThis, "ImageData");
      }
      if (previousWorker) {
        Object.defineProperty(globalThis, "Worker", previousWorker);
      } else {
        Reflect.deleteProperty(globalThis, "Worker");
      }
      dom.restore();
    }
  });

  it("publishes the hover position and zooms without mutating the canonical sample", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    const context = {
      beginPath: vi.fn(), clearRect: vi.fn(), drawImage: vi.fn(), imageSmoothingEnabled: true,
      lineTo: vi.fn(), lineWidth: 0, moveTo: vi.fn(), putImageData: vi.fn(), restore: vi.fn(), save: vi.fn(), scale: vi.fn(), setLineDash: vi.fn(), stroke: vi.fn(), strokeStyle: "", translate: vi.fn(),
    } as unknown as CanvasRenderingContext2D;
    const originalCreateElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tagName: string) => {
      const element = originalCreateElement(tagName);
      if (tagName.toLowerCase() === "canvas") Object.assign(element, { getContext: vi.fn(() => context), height: 0, width: 0 });
      return element;
    }) as typeof dom.document.createElement;
    class TestResizeObserver { constructor(private readonly callback: ResizeObserverCallback) {} observe(target: Element): void { this.callback([{ contentRect: { height: 100, width: 100 } } as ResizeObserverEntry], this as unknown as ResizeObserver); Object.assign(target, { clientHeight: 100, clientWidth: 100 }); } disconnect(): void {} unobserve(): void {} }
    class TestWorker { onmessage: ((event: MessageEvent<PlanarColorizeResponse>) => void) | null = null; postMessage(request: PlanarColorizeRequest): void { queueMicrotask(() => this.onmessage?.({ data: colorizePlanarRendererRequest(request) } as MessageEvent<PlanarColorizeResponse>)); } terminate(): void {} }
    const previousWorker = Object.getOwnPropertyDescriptor(globalThis, "Worker");
    const previousImageData = Object.getOwnPropertyDescriptor(globalThis, "ImageData");
    Object.defineProperty(globalThis, "Worker", { configurable: true, value: TestWorker });
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: TestResizeObserver });
    Object.defineProperty(globalThis, "ImageData", { configurable: true, value: class { constructor(readonly data: Uint8ClampedArray, readonly width: number, readonly height: number) {} } });
    const model = buildFieldMapRenderModel({
      bounds: [0, 1, 0, 1], canonicalUnit: "A/m", component: "normal", displayUnit: "kA/m",
      frame: { normal: [0, 0, 1], origin: [0, 0, 0], uAxis: [1, 0, 0], vAxis: [0, 1, 0] },
      layers: { contours: false, mesh: false, raster: true, vectors: false }, range: { mode: "auto" },
      resolution: [1, 1], sampleIdentity: '"fm-planar-sha256:unit"', scalar: new Float64Array([1_000]),
    });
    const onInteraction = vi.fn();
    try {
      await act(async () => { root.render(<PlanarSurface model={model} onInteraction={onInteraction} />); await Promise.resolve(); });
      const canvas = findElement(container, (element) => element.getAttribute("aria-label") === "Planar scalar field", "unit canvas");
      Object.assign(canvas, {
        clientHeight: 100,
        clientWidth: 100,
        hasPointerCapture: vi.fn(() => true),
        releasePointerCapture: vi.fn(),
        setPointerCapture: vi.fn(),
      });
      const move = new TestEvent("pointermove", { bubbles: true });
      Object.assign(move, { clientX: 50, clientY: 50 });
      await act(async () => { canvas.dispatchEvent(move); });
      expect(planarToolStore.getSnapshot().cursorUv).toEqual({ u_m: 0.5, v_m: 0.5 });
      await act(async () => { canvas.dispatchEvent(new TestEvent("keydown", { bubbles: true, key: "+" })); });
      expect(onInteraction).toHaveBeenLastCalledWith({ panU: 0, panV: 0, zoom: 1.25 });

      const firstTouch = new TestEvent("pointerdown", { bubbles: true });
      Object.assign(firstTouch, { clientX: 25, clientY: 50, pointerId: 1, pointerType: "touch" });
      const secondTouch = new TestEvent("pointerdown", { bubbles: true });
      Object.assign(secondTouch, { clientX: 75, clientY: 50, pointerId: 2, pointerType: "touch" });
      const pinchOut = new TestEvent("pointermove", { bubbles: true });
      Object.assign(pinchOut, { clientX: 100, clientY: 50, pointerId: 2, pointerType: "touch" });
      await act(async () => {
        canvas.dispatchEvent(firstTouch);
        canvas.dispatchEvent(secondTouch);
        canvas.dispatchEvent(pinchOut);
      });
      expect(onInteraction).toHaveBeenLastCalledWith({ panU: 0, panV: 0, zoom: 1.875 });
      expect(model.scalar[0]).toBe(1_000);
    } finally {
      await act(async () => root.unmount());
      if (previousWorker) Object.defineProperty(globalThis, "Worker", previousWorker); else Reflect.deleteProperty(globalThis, "Worker");
      if (previousImageData) Object.defineProperty(globalThis, "ImageData", previousImageData); else Reflect.deleteProperty(globalThis, "ImageData");
      dom.restore();
    }
  });

  it("does no colorizer work and disables pinning when scalar layers and probes are off", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    const context = {
      beginPath: vi.fn(), clearRect: vi.fn(), drawImage: vi.fn(), imageSmoothingEnabled: true,
      lineTo: vi.fn(), lineWidth: 0, moveTo: vi.fn(), restore: vi.fn(), save: vi.fn(), scale: vi.fn(), stroke: vi.fn(), strokeStyle: "", translate: vi.fn(),
    } as unknown as CanvasRenderingContext2D;
    const originalCreateElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tagName: string) => {
      const element = originalCreateElement(tagName);
      if (tagName.toLowerCase() === "canvas") Object.assign(element, { getContext: vi.fn(() => context), height: 0, width: 0 });
      return element;
    }) as typeof dom.document.createElement;
    const previousWorker = Object.getOwnPropertyDescriptor(globalThis, "Worker");
    Object.defineProperty(globalThis, "Worker", { configurable: true, value: class { constructor() { throw new Error("worker must not start"); } } });
    const onPin = vi.fn();
    const onRenderEvidence = vi.fn();
    const model = buildFieldMapRenderModel({
      bounds: [0, 1, 0, 1], canonicalUnit: "A/m", component: "normal",
      frame: { normal: [0, 0, 1], origin: [0, 0, 0], uAxis: [1, 0, 0], vAxis: [0, 1, 0] },
      layers: { boundaries: false, contours: false, mesh: false, probes: false, raster: false, vectors: false },
      range: { mode: "auto" }, resolution: [1, 1], sampleIdentity: "no-scalar-layers", scalar: new Float64Array([1]),
    });
    try {
      await act(async () => { root.render(<PlanarSurface model={model} onPin={onPin} onRenderEvidence={onRenderEvidence} />); });
      const canvas = findElement(container, (element) => element.getAttribute("aria-label") === "Planar scalar field", "disabled probe canvas");
      const move = new TestEvent("pointermove", { bubbles: true });
      Object.assign(move, { clientX: 50, clientY: 50 });
      await act(async () => { canvas.dispatchEvent(move); canvas.dispatchEvent(new TestEvent("click", { bubbles: true })); });
      expect(onPin).not.toHaveBeenCalled();
      expect(onRenderEvidence).not.toHaveBeenCalled();
      expect(canvas.getAttribute("data-probes-enabled")).toBe("false");
      // Keyboard pan, zoom and fit stay reachable without probes.
      expect(canvas.getAttribute("tabindex")).toBe("0");
    } finally {
      await act(async () => root.unmount());
      if (previousWorker) Object.defineProperty(globalThis, "Worker", previousWorker); else Reflect.deleteProperty(globalThis, "Worker");
      dom.restore();
    }
  });

  it("emits positive FMFG mesh evidence without starting a raster worker", async () => {
    const dom = installSimulationPreparationTestDom();
    const previousObserver = Object.getOwnPropertyDescriptor(globalThis, "ResizeObserver");
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: class {
      constructor(private readonly callback: ResizeObserverCallback) {}
      observe(target: Element) {
        this.callback([{ target, contentRect: { width: 100, height: 100 } } as ResizeObserverEntry], this as unknown as ResizeObserver);
      }
      disconnect() {}
      unobserve() {}
    } });
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    const context = {
      beginPath: vi.fn(), clearRect: vi.fn(), drawImage: vi.fn(), imageSmoothingEnabled: true,
      lineTo: vi.fn(), lineWidth: 0, moveTo: vi.fn(), restore: vi.fn(), save: vi.fn(), scale: vi.fn(), stroke: vi.fn(), strokeStyle: "", translate: vi.fn(),
    } as unknown as CanvasRenderingContext2D;
    const originalCreateElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tagName: string) => {
      const element = originalCreateElement(tagName);
      if (tagName.toLowerCase() === "canvas") Object.assign(element, { getContext: vi.fn(() => context), height: 0, width: 0 });
      return element;
    }) as typeof dom.document.createElement;
    const previousWorker = Object.getOwnPropertyDescriptor(globalThis, "Worker");
    Object.defineProperty(globalThis, "Worker", { configurable: true, value: class { constructor() { throw new Error("worker must not start"); } } });
    const onRenderEvidence = vi.fn();
    const overlay = new ArrayBuffer(176);
    const view = new DataView(overlay);
    [..."FMFG"].forEach((value, index) => view.setUint8(index, value.charCodeAt(0)));
    view.setUint32(4, 1, true); view.setUint32(8, 1, true);
    [0, 1, 0, 1].forEach((value, index) => view.setFloat64(32 + index * 8, value, true));
    [0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1].forEach((value, index) => view.setFloat64(64 + index * 8, value, true));
    [0, 0, 1, 0].forEach((value, index) => view.setFloat32(160 + index * 4, value, true));
    const model = buildFieldMapRenderModel({
      bounds: [0, 1, 0, 1], canonicalUnit: "A/m", component: "normal",
      frame: { normal: [0, 0, 1], origin: [0, 0, 0], uAxis: [1, 0, 0], vAxis: [0, 1, 0] },
      layers: { boundaries: false, contours: false, mesh: true, probes: false, raster: false, vectors: false },
      meshOverlay: overlay,
      meshOverlayDescriptor: { available: true, boundaryClassification: "unavailable", codec: "fmfg.v1", geometrySource: "fdm_structured_grid" },
      range: { mode: "auto" }, resolution: [1, 1], sampleIdentity: "fmfg-only", scalar: new Float64Array([1]),
    });
    try {
      await act(async () => { root.render(<PlanarSurface model={model} onRenderEvidence={onRenderEvidence} />); });
      expect(onRenderEvidence).toHaveBeenLastCalledWith(expect.objectContaining({
        overlayCounts: expect.objectContaining({ meshSegments: 1 }),
        raster: null,
        sampleIdentity: "fmfg-only",
      }));
    } finally {
      await act(async () => root.unmount());
      if (previousWorker) Object.defineProperty(globalThis, "Worker", previousWorker); else Reflect.deleteProperty(globalThis, "Worker");
      if (previousObserver) Object.defineProperty(globalThis, "ResizeObserver", previousObserver); else Reflect.deleteProperty(globalThis, "ResizeObserver");
      dom.restore();
    }
  });

  it("clears released raster state, coalesces the cursor per frame, and lazily recreates a contour-only worker", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    const context = {
      beginPath: vi.fn(), clearRect: vi.fn(), drawImage: vi.fn(), imageSmoothingEnabled: true,
      lineTo: vi.fn(), lineWidth: 0, moveTo: vi.fn(), putImageData: vi.fn(), restore: vi.fn(), save: vi.fn(), scale: vi.fn(), setLineDash: vi.fn(), stroke: vi.fn(), strokeStyle: "", translate: vi.fn(),
    } as unknown as CanvasRenderingContext2D;
    const originalCreateElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tagName: string) => {
      const element = originalCreateElement(tagName);
      if (tagName.toLowerCase() === "canvas") Object.assign(element, { getContext: vi.fn(() => context), height: 0, width: 0 });
      return element;
    }) as typeof dom.document.createElement;
    class TestResizeObserver {
      constructor(private readonly callback: ResizeObserverCallback) {}
      observe(target: Element): void {
        this.callback([{ contentRect: { height: 100, width: 100 } } as ResizeObserverEntry], this as unknown as ResizeObserver);
        Object.assign(target, { clientHeight: 100, clientWidth: 100 });
      }
      disconnect(): void {}
      unobserve(): void {}
    }
    const workers: TestWorker[] = [];
    const requests: PlanarColorizeRequest[] = [];
    class TestWorker {
      onmessage: ((event: MessageEvent<PlanarColorizeResponse>) => void) | null = null;
      readonly terminate = vi.fn();

      constructor() {
        workers.push(this);
      }

      postMessage(request: PlanarColorizeRequest): void {
        requests.push(request);
        queueMicrotask(() => this.onmessage?.({ data: colorizePlanarRendererRequest(request) } as MessageEvent<PlanarColorizeResponse>));
      }
    }
    const frames: FrameRequestCallback[] = [];
    const requestAnimationFrame = vi.fn((callback: FrameRequestCallback) => {
      frames.push(callback);
      return frames.length;
    });
    const cancelAnimationFrame = vi.fn();
    const previousImageData = Object.getOwnPropertyDescriptor(globalThis, "ImageData");
    const previousWorker = Object.getOwnPropertyDescriptor(globalThis, "Worker");
    const previousRequestAnimationFrame = Object.getOwnPropertyDescriptor(globalThis, "requestAnimationFrame");
    const previousCancelAnimationFrame = Object.getOwnPropertyDescriptor(globalThis, "cancelAnimationFrame");
    Object.defineProperty(globalThis, "ImageData", { configurable: true, value: class { constructor(readonly data: Uint8ClampedArray, readonly width: number, readonly height: number) {} } });
    Object.defineProperty(globalThis, "ResizeObserver", { configurable: true, value: TestResizeObserver });
    Object.defineProperty(globalThis, "Worker", { configurable: true, value: TestWorker });
    Object.defineProperty(globalThis, "requestAnimationFrame", { configurable: true, value: requestAnimationFrame });
    Object.defineProperty(globalThis, "cancelAnimationFrame", { configurable: true, value: cancelAnimationFrame });
    const onRenderEvidence = vi.fn();
    const initialModel = makeRenderModel([1, 2, 1, 2], [0, 1, 0, 1], undefined, [2, 2]);
    try {
      await act(async () => {
        root.render(<PlanarSurface model={initialModel} onRenderEvidence={onRenderEvidence} />);
        await Promise.resolve();
      });
      const canvas = findElement(container, (element) => element.getAttribute("aria-label") === "Planar scalar field", "transition canvas");
      Object.assign(canvas, { clientHeight: 100, clientWidth: 100 });
      const pointerMove = new TestEvent("pointermove", { bubbles: true });
      Object.assign(pointerMove, { clientX: 75, clientY: 50 });
      await act(async () => { canvas.dispatchEvent(pointerMove); frames[0]?.(0); });
      expect(planarToolStore.getSnapshot().cursorUv).toEqual({ u_m: 0.75, v_m: 0.5 });
      // Two moves in one frame publish one cursor position.
      const nextMove = new TestEvent("pointermove", { bubbles: true });
      Object.assign(nextMove, { clientX: 25, clientY: 50 });
      await act(async () => { canvas.dispatchEvent(pointerMove); canvas.dispatchEvent(nextMove); });
      expect(frames).toHaveLength(2);
      expect(planarToolStore.getSnapshot().cursorUv).toEqual({ u_m: 0.75, v_m: 0.5 });
      const drawsBeforeRelease = (context.drawImage as ReturnType<typeof vi.fn>).mock.calls.length;
      const evidenceBeforeRelease = onRenderEvidence.mock.calls.length;

      await act(async () => {
        root.render(<PlanarSurface model={{
          ...initialModel,
          layers: { ...initialModel.layers, contours: false, probes: false, raster: false },
        }} onRenderEvidence={onRenderEvidence} />);
      });

      await act(async () => { frames[1]?.(0); });
      expect(planarToolStore.getSnapshot().cursorUv).toEqual({ u_m: 0.25, v_m: 0.5 });
      expect(workers).toHaveLength(1);
      expect(workers[0]?.terminate).toHaveBeenCalledTimes(1);
      expect((context.drawImage as ReturnType<typeof vi.fn>).mock.calls.length).toBe(drawsBeforeRelease);
      expect(onRenderEvidence.mock.calls.length).toBeGreaterThan(evidenceBeforeRelease);
      expect(onRenderEvidence).toHaveBeenLastCalledWith(expect.objectContaining({ raster: null }));

      await act(async () => {
        root.render(<PlanarSurface model={{
          ...initialModel,
          layers: { ...initialModel.layers, contours: true, probes: true, raster: false },
        }} onRenderEvidence={onRenderEvidence} />);
        await Promise.resolve();
      });

      expect(container.textContent).not.toContain("No sample");
      expect(workers).toHaveLength(2);
      expect(workers[1]?.terminate).not.toHaveBeenCalled();
      expect(requests).toHaveLength(2);
      expect(requests[1]?.contours).toMatchObject({ enabled: true });
      expect((context.drawImage as ReturnType<typeof vi.fn>).mock.calls.length).toBe(drawsBeforeRelease);
      expect(onRenderEvidence.mock.calls.length).toBeGreaterThan(evidenceBeforeRelease);
      expect(onRenderEvidence).toHaveBeenLastCalledWith(expect.objectContaining({ raster: null }));

      expect(onRenderEvidence).toHaveBeenLastCalledWith(expect.objectContaining({
        overlayCounts: expect.objectContaining({ contours: 7 }),
      }));
      await act(async () => {
        root.render(<PlanarSurface model={{
          ...initialModel,
          viewport: [0.1, 1.1, 0, 1],
          layers: { ...initialModel.layers, contours: true, probes: true, raster: false },
        }} onRenderEvidence={onRenderEvidence} />);
      });
      expect(requests).toHaveLength(2);
      expect(onRenderEvidence).toHaveBeenLastCalledWith(expect.objectContaining({
        raster: null,
        overlayCounts: expect.objectContaining({ contours: 7 }),
      }));

      await act(async () => root.unmount());
      expect(workers[1]?.terminate).toHaveBeenCalledTimes(1);
      expect(planarToolStore.getSnapshot().cursorUv).toBeNull();
    } finally {
      await act(async () => root.unmount());
      if (previousImageData) Object.defineProperty(globalThis, "ImageData", previousImageData); else Reflect.deleteProperty(globalThis, "ImageData");
      if (previousWorker) Object.defineProperty(globalThis, "Worker", previousWorker); else Reflect.deleteProperty(globalThis, "Worker");
      if (previousRequestAnimationFrame) Object.defineProperty(globalThis, "requestAnimationFrame", previousRequestAnimationFrame); else Reflect.deleteProperty(globalThis, "requestAnimationFrame");
      if (previousCancelAnimationFrame) Object.defineProperty(globalThis, "cancelAnimationFrame", previousCancelAnimationFrame); else Reflect.deleteProperty(globalThis, "cancelAnimationFrame");
      dom.restore();
    }
  });
});


describe("PlanarSurface explicit axis exaggeration", () => {
  it("keeps thin-domain bounds and probe units while expanding only the displayed aspect", () => {
    const model = makeRenderModel([1, 2], [-2e-6, 2e-6, -22.4e-9, -5e-9]);
    const html = renderToStaticMarkup(<PlanarSurface model={model} verticalExaggeration={100} />);
    const aspect = Number(html.match(/--fm-planar-aspect:([^";]+)/)?.[1]);
    expect(aspect).toBeCloseTo(4e-6 / 17.4e-9 / 100);
    expect(html).toContain("Vertical axis ×100; display only");
    expect(model.bounds).toEqual([-2e-6, 2e-6, -22.4e-9, -5e-9]);
    expect(model.scalar).toEqual(new Float64Array([1, 2]));
  });

  it("preserves equal physical scales by default", () => {
    const model = makeRenderModel([1, 2], [0, 4, 0, 1]);
    const html = renderToStaticMarkup(<PlanarSurface model={model} />);
    expect(html).toContain("--fm-planar-aspect:4");
    expect(html).toContain("Equal physical axis scales");
  });
});
