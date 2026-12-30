// @vitest-environment jsdom
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { KernelContext } from "@/kernel/KernelContext";
import { analysisContextStore } from "@/kernel/analysis";
import {
  ANALYZE_MODULE_REGISTRY,
  CORE_ANALYZE_MODULE_MANIFESTS,
} from "@/kernel/analysis/analyzeModuleRegistry";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { TopologicalPptxExportReceiptV2 } from "@/kernel/api/apiTypes";
import { liveTextureTracksStore } from "@/kernel/resources/textureResources";
import { buildTextureOverlayModel } from "@/shared/domain/analysis/textureOverlay";

import {
  exportTexturesDatasetToJson,
  exportTracksToCsv,
  magneticTexturesPlugin,
  magneticTexturesStore,
} from "./public";
import { computeBytesSha256Hex, sha256HexSync } from "./components/ReportDomainView";

let activeRoot: Root | null = null;
let activeContainer: HTMLDivElement | null = null;

function createCanvas2DMock() {
  return {
    canvas: { width: 480, height: 300 },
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
  if (typeof globalThis.MutationObserver === "undefined") {
    globalThis.MutationObserver = class MutationObserverMock {
      observe() {}
      disconnect() {}
    } as unknown as typeof MutationObserver;
  }
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(
    ((contextId: string) => (contextId === "2d" ? createCanvas2DMock() : null)) as never,
  );
  magneticTexturesStore.resetToDefault();
  analysisContextStore.reset();
  liveTextureTracksStore.toggleVisible(true);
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
  document.body.innerHTML = "";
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
  return { container };
}

describe("analysis.magnetic-textures Analyze Studio core plugin", () => {
  it("registers among the 7 non-monolithic core manifests at order 58 (after Stage 4 retirement of analysis.postprocess) and lazily loads with 4 right tool panels and 6 commands", async () => {
    expect(CORE_ANALYZE_MODULE_MANIFESTS).toHaveLength(7);
    expect(
      CORE_ANALYZE_MODULE_MANIFESTS.some((m) => m.id === "analysis.postprocess"),
    ).toBe(false);
    const manifest = CORE_ANALYZE_MODULE_MANIFESTS.find(
      (m) => m.id === "analysis.magnetic-textures",
    );
    expect(manifest).toBeDefined();
    expect(manifest?.core).toBe(true);
    expect(manifest?.order).toBe(58);
    expect(manifest?.label).toBe("Magnetic Textures");

    const loaded = await ANALYZE_MODULE_REGISTRY.loadPlugin("analysis.magnetic-textures");
    expect(loaded.id).toBe("analysis.magnetic-textures");
    expect(loaded.RightToolPanels.map((p) => p.id)).toEqual([
      "classifier",
      "dynamics",
      "spatial",
      "export",
    ]);
    expect(loaded.commands.map((c) => c.id)).toEqual([
      "magnetic-textures.toggle-live-tracks",
      "magnetic-textures.classify-modes",
      "magnetic-textures.compare-doublet",
      "magnetic-textures.fit-thiele",
      "magnetic-textures.compute-bicoherence",
      "magnetic-textures.export-pptx",
    ]);
  });

  it("renders LeftPanel invariants without 'unknown', loads portable FeGe .skyrmion.json with null-safe velocities, and toggles live tracks", () => {
    const { container } = mountDom(
      createElement(
        "div",
        null,
        createElement(magneticTexturesPlugin.LeftPanel, {
          moduleId: "analysis.magnetic-textures",
        }),
        createElement(magneticTexturesPlugin.CenterWorkspace, {
          moduleId: "analysis.magnetic-textures",
          viewSurface: "charts",
          splitMode: "split-2d",
        }),
      ),
    );

    const invariantsStrip = container.querySelector("[data-testid='magtex-invariants-strip']");
    expect(invariantsStrip).not.toBeNull();
    expect(invariantsStrip!.textContent?.toLowerCase()).not.toContain("unknown");
    expect(
      container.querySelector("[data-testid='magtex-q-trust-pill']")?.textContent,
    ).toBe("Qualified");

    // Modern Web Guidance semantic accessible scrollable table containers
    const regions = container.querySelectorAll(".fm-magtex-table-wrap[role='region'][tabindex='0']");
    expect(regions.length).toBeGreaterThanOrEqual(2);
    expect(container.querySelectorAll(".fm-magtex-region").length).toBeGreaterThanOrEqual(2);

    // Toggle live tracks
    expect(liveTextureTracksStore.getSnapshot().visible).toBe(true);
    const toggleBtn = container.querySelector(
      "[data-testid='magtex-toggle-live-tracks']",
    ) as HTMLButtonElement;
    act(() => {
      toggleBtn.click();
    });
    expect(liveTextureTracksStore.getSnapshot().visible).toBe(false);

    // Load FeGe fullmag.skyrmion.v1 151-sample report
    const fegeBtn = container.querySelector(
      "[data-testid='magtex-load-fege-sample']",
    ) as HTMLButtonElement;
    act(() => {
      fegeBtn.click();
    });

    const stateAfterFeGe = magneticTexturesStore.getSnapshot();
    expect(stateAfterFeGe.hasSavedFieldFrames).toBe(false);
    expect(stateAfterFeGe.tracks[0]?.points).toHaveLength(151);
    expect(stateAfterFeGe.tracks[0]?.points[0]?.vxMS).toBeNull();
    expect(((stateAfterFeGe.tracks[0]?.points[50]?.xM ?? 0) * 1e9)).toBeCloseTo(463.7005, 3);
    expect(((stateAfterFeGe.tracks[0]?.points[150]?.xM ?? 0) * 1e9)).toBeCloseTo(431.7653, 3);

    expect(
      container.querySelector("[data-testid='magtex-no-field-frames-notice']")?.textContent,
    ).toContain("Magnetization field frame unavailable");
    expect(invariantsStrip!.textContent?.toLowerCase()).not.toContain("unknown");

    // SI CSV & Provenance JSON exporters preserve null velocity as empty cell rather than 0
    const csv = exportTracksToCsv(stateAfterFeGe.tracks);
    expect(csv.split("\n")[0]).toContain("time_s,x_m,y_m");
    expect(csv.split("\n")[1]).toContain(",,");
    const json = JSON.parse(
      exportTexturesDatasetToJson({
        sourceLabel: stateAfterFeGe.sourceDatasetLabel,
        invariants: stateAfterFeGe.invariants,
        tracks: stateAfterFeGe.tracks,
        events: stateAfterFeGe.events,
        provenance: stateAfterFeGe.provenance,
      }),
    ) as { schema: string; tracks: Array<{ points: Array<{ vxMS: number | null }> }> };
    expect(json.schema).toBe("fullmag.magnetic_textures.v1");
    expect(json.tracks[0]!.points[0]!.vxMS).toBeNull();
  });

  it("navigates across Lattice, Waveguide, Modes (all 3 regimes + 1:1 doublet Mode A vs B), and Report (.pptx export dialog)", async () => {
    const exportedReceipts: TopologicalPptxExportReceiptV2[] = [];
    const mockApi = {
      analysis: {
        reports: {
          exportPptx: vi.fn(async (req) => {
            const receipt: TopologicalPptxExportReceiptV2 = {
              schema_version: "fullmag.topological_report_pptx.v1",
              report_id: "pptx-verified-1",
              output_path: `/opt/fullmag/script-output/${req.output_filename}`,
              size_bytes: 612_400,
              sha256: "a948904f2f0f479b8f8197694b30184b0d2ed1c1cd2a1ec0fb85d299a192a447",
              slide_count: req.include_sections.length + 1,
              notes_count: req.include_sections.length + 1,
              embedded_image_count: 6,
              theme: req.theme,
              verified_zip_integrity: true,
              plot_provenance_summary: {
                data_render_count: 6,
                ui_capture_count: 0,
              },
              warnings: [],
            };
            exportedReceipts.push(receipt);
            return receipt;
          }),
        },
        textures: {
          submitJob: vi.fn(async () => ({
            job_id: "tex-job-42",
            operation: "thiele_fit",
            status: "queued",
          })),
        },
      },
    } as unknown as ControlRoomApi;

    const fakeKernel = { api: mockApi } as never;

    const { container } = mountDom(
      createElement(
        KernelContext.Provider,
        { value: fakeKernel },
        createElement(magneticTexturesPlugin.CenterWorkspace, {
          moduleId: "analysis.magnetic-textures",
          viewSurface: "charts",
          splitMode: "split-2d",
        }),
      ),
    );

    // 1. Switch to Lattice domain
    act(() => {
      (container.querySelector("[data-testid='magtex-domain-tab-lattice']") as HTMLButtonElement).click();
    });
    expect(container.querySelector("[data-testid='magtex-lattice-voronoi-canvas']")).not.toBeNull();
    expect(container.textContent).toContain("|⟨ψ₆⟩|");
    expect(container.textContent).toContain("⟨|ψ₆|⟩");
    expect(container.textContent).toContain("Boundary cells excluded");

    // 2. Switch to Waveguide domain
    act(() => {
      (container.querySelector("[data-testid='magtex-domain-tab-waveguide']") as HTMLButtonElement).click();
    });
    expect(
      container.querySelector("[data-testid='magtex-waveguide-gls-pill']")?.textContent,
    ).toContain("Qualified θ_SkH");
    expect(container.querySelectorAll(".fm-magtex-choice-card").length).toBe(6);

    // 3. Switch to Modes domain + 1-click Doublet Mode A vs B comparison
    act(() => {
      (container.querySelector("[data-testid='magtex-domain-tab-modes']") as HTMLButtonElement).click();
    });
    expect(container.querySelector("[data-testid='magtex-polar-unwrapped-canvas']")).not.toBeNull();

    act(() => {
      (container.querySelector("[data-testid='magtex-modes-compare-doublet-btn']") as HTMLButtonElement).click();
    });
    const ctxSnap = analysisContextStore.getSnapshot();
    expect(ctxSnap.splitMode).toBe("compare-ab");
    expect(ctxSnap.viewSurface).toBe("analyze-2d");
    expect(ctxSnap.activeResultFieldRef?.modeId).toBe("mode-ccw-1");
    expect(ctxSnap.secondaryResultFieldRef?.modeId).toBe("mode-cw-1");
    expect(ctxSnap.spatialOverlay?.enforceIsotropicAspect).toBe(true);

    // Switch Modes regime sub-tabs: Driven & Nonlinear (Thiele + 3MS Bicoherence)
    act(() => {
      (container.querySelector("[data-testid='magtex-regime-tab-driven']") as HTMLButtonElement).click();
    });
    expect(container.textContent).toContain("h₋ (CCW)");

    act(() => {
      (container.querySelector("[data-testid='magtex-regime-tab-nonlinear']") as HTMLButtonElement).click();
    });
    expect(container.querySelector("[data-testid='magtex-bicoherence-canvas']")).not.toBeNull();

    // 4. Switch to Report domain + open PPTX dialog + execute export
    act(() => {
      (container.querySelector("[data-testid='magtex-domain-tab-report']") as HTMLButtonElement).click();
    });
    const pyPreview = container.querySelector("[data-testid='magtex-python-script-preview']")?.textContent ?? "";
    expect(pyPreview).toContain("study.monitors.add_textures");
    expect(pyPreview).toContain("TopologicalModeConfig");
    expect(pyPreview).toContain("export_topological_excitation_pptx");

    act(() => {
      (container.querySelector("[data-testid='magtex-open-pptx-dialog-btn']") as HTMLButtonElement).click();
    });
    const dialog = document.body.querySelector("[data-testid='magtex-pptx-export-dialog']");
    expect(dialog).not.toBeNull();

    const confirmExportBtn = document.body.querySelector(
      "[data-testid='magtex-confirm-export-pptx-btn']",
    ) as HTMLButtonElement;
    await act(async () => {
      confirmExportBtn.click();
    });

    expect(exportedReceipts).toHaveLength(1);
    expect(
      container.querySelector("[data-testid='magtex-pptx-receipt-banner']")?.textContent,
    ).toContain("PASS");

    // 5. Render all 4 RightToolPanels and execute all 6 commands
    for (const panel of magneticTexturesPlugin.RightToolPanels) {
      const { container: toolDom } = mountDom(
        createElement(panel.Component, { moduleId: "analysis.magnetic-textures" }),
      );
      expect(toolDom.textContent?.length).toBeGreaterThan(10);
    }

    for (const cmd of magneticTexturesPlugin.commands) {
      let outcome: unknown = null;
      await act(async () => {
        outcome = await cmd.run({
          source: "test",
          analysisContext: analysisContextStore,
          api: mockApi,
        });
      });
      expect(outcome).toMatchObject({ status: "completed" });
    }

    // 6. Revision-mismatch guard rejects stale overlay specs against newer field revisions
    const guardedOverlay = buildTextureOverlayModel(
      {
        ...analysisContextStore.getSnapshot().spatialOverlay!,
        expectedRevision: "rev-10",
      },
      { activeRevision: "rev-11" },
    );
    expect(guardedOverlay).toBeNull();

    // 7. SHA-256 UI capture digest matches official NIST vectors & real PNG bytes
    expect(sha256HexSync(new Uint8Array(0))).toBe(
      "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    );
    expect(sha256HexSync(new TextEncoder().encode("abc"))).toBe(
      "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    );
    const samplePngBytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4]);
    expect(await computeBytesSha256Hex(samplePngBytes)).toBe(sha256HexSync(samplePngBytes));
    expect((await computeBytesSha256Hex(samplePngBytes))).toMatch(/^[0-9a-f]{64}$/);
  });
});
