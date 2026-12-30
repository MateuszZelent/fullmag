import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { findElement, installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { Viewport3DPrimitiveRenderModel } from "../viewport3dPrimitiveModel";
import type { Viewport3DTopologyRenderModel } from "../viewport3dRenderModel";
import { LocalMeshToolbar, useLocalMeshTool } from "./LocalMeshLayer";
import type { MeshSection } from "./localMeshSection";

class CutWorker {
  static latest: CutWorker;
  constructor() { CutWorker.latest = this; }
  postMessage = vi.fn();
  terminate = vi.fn();
  onmessage?: (message: { data: MeshSection }) => void;
  async reply(cells: number, probeError?: string) {
    await act(async () => { this.onmessage?.({ data: { cells, lines: new Float32Array(), probeError } }); });
  }
}

afterEach(() => { vi.unstubAllGlobals(); });

async function mount(shell: boolean) {
  const dom = installSimulationPreparationTestDom();
  const host = dom.document.createElement("div");
  const root = createRoot(host as unknown as Element);
  vi.stubGlobal("Worker", CutWorker);
  const bus = new EventBus<KernelEventMap>();
  const precision = Float64Array.of(1.00000000001, 0, 0);
  const geometry = { edges: Uint32Array.of(0, 1), pointsM: Float64Array.of(.5, 0, .2) };
  function Panel({ id, stale, fresh }: { id: string; stale: boolean; fresh: boolean }) {
    const model = { objects: [{ objectId: "ni", label: "Ni", bounds: { center: [0,0,0] },
      meshState: stale ? "mesh-stale" : "mesh-ready" }] } as unknown as Viewport3DPrimitiveRenderModel;
    const topology = { meshGenerationId:id, sectionCells:{ positions:precision, indices:new Uint32Array() },
      positions:Float32Array.from(precision), quadraticGeometry:geometry } as unknown as Viewport3DTopologyRenderModel;
    const tool = useLocalMeshTool(bus, model, "one", topology, fresh);
    return tool ? <LocalMeshToolbar tool={tool} /> : null;
  }
  async function render(id: string, stale = false, fresh = true) {
    await act(async () => root.render(<Panel id={id} stale={stale} fresh={fresh} />));
  }
  await render("old");
  await act(async () => bus.emit("mesh:local-rule-preview", { session:"one", objectId:"ni", rule:null,
    editing:!shell, shellZones:shell ? { label:"Cap sizing", boxes:[] } : undefined }));
  const button = (label: string) => findElement(host, e => e.tagName === "BUTTON" && e.textContent === label, label);
  const click = async (label: string) => act(async () => button(label).click());
  const close = async () => { await act(async () => root.unmount()); dom.restore(); };
  return { host, bus, precision, geometry, render, click, button, close };
}

it("offers the same precision and cut for shell regions without rule handles", async () => {
  const view = await mount(true);
  try {
    expect(view.host.textContent).toContain("Cap sizing");
    expect(view.host.textContent).not.toContain("Shift-click");
    await view.click("Pin section A");
    const worker = CutWorker.latest;
    expect(worker.postMessage).toHaveBeenCalledWith(expect.objectContaining({
      positions:view.precision, quadraticGeometry:view.geometry,
    }));
    await worker.reply(27);
    expect(view.host.textContent).toContain("27 cells · Q2");
    await act(async () => view.bus.emit("mesh:local-rule-preview", {
      session:"one", objectId:"ni", rule:null, shellZones:null,
    }));
    expect(view.host.textContent).toContain("27 cells · Q2");
    expect(view.host.textContent).not.toContain("Outside stack");
    expect(view.host.textContent).not.toContain("Shift-click");
  } finally { await view.close(); }
});

for (const shell of [true, false]) {
  it(`keeps the ${shell ? "shell" : "local"} selection and section mounted while the overlay is hidden`, async () => {
    const view = await mount(shell);
    try {
      await view.click("Pin section A");
      const worker = CutWorker.latest;
      await worker.reply(27);
      const replace = view.button("Replace A");
      await view.click("Hide controls");
      expect(view.button("Show controls").getAttribute("aria-expanded")).toBe("false");
      const body = findElement(view.host, e => e.hasAttribute("hidden") && e.textContent.includes("Replace A"), "hidden controls");
      expect(body.textContent).toContain("27 cells · Q2");
      await view.click("Show controls");
      expect(view.button("Hide controls").getAttribute("aria-expanded")).toBe("true");
      expect(body.hasAttribute("hidden")).toBe(false);
      expect(view.button("Replace A")).toBe(replace);
      expect(worker.postMessage).toHaveBeenCalledTimes(1);
    } finally { await view.close(); }
  });
}

it("retains both pinned cuts after a failed probe", async () => {
  const view = await mount(false);
  try {
    await view.click("Pin section A");
    await CutWorker.latest.reply(11);
    await view.render("new");
    await view.click("Compare B");
    await CutWorker.latest.reply(24);
    await view.click("Replace A");
    await CutWorker.latest.reply(25, "Ambiguous probe");
    expect(view.host.textContent).toContain("Ambiguous probe");
    expect(view.host.textContent).toContain("11 cells");
    expect(view.host.textContent).toContain("24 cells");
    expect(view.host.textContent).not.toContain("25 cells");
  } finally { await view.close(); }
});

it("fences an in-flight cut when the mesh becomes stale", async () => {
  const view = await mount(false);
  try {
    await view.click("Pin section A");
    const worker = CutWorker.latest;
    await view.render("old", true);
    expect(worker.terminate).toHaveBeenCalledOnce();
    await worker.reply(7);
    expect(view.host.textContent).not.toContain("7 cells");
    expect(view.button("Pin section A").hasAttribute("disabled")).toBe(true);
    await view.render("new", false, false);
    expect(view.button("Pin section A").hasAttribute("disabled")).toBe(true);
    await view.render("new");
    expect(view.button("Pin section A").hasAttribute("disabled")).toBe(false);
  } finally { await view.close(); }
});
