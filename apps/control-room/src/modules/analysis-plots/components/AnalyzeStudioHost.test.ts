import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it, vi } from "vitest";

import { createAnalysisContextStore } from "@/kernel/analysis/analysisContextStore";
import {
  createAnalyzeModuleRegistry,
  type AnalyzeModuleManifest,
  type AnalyzeModulePlugin,
} from "@/kernel/analysis";

import {
  ANALYZE_PROVENANCE_METADATA,
  ANALYZE_STATE_METADATA,
  formatAnalyzeStateNotice,
  type AnalyzeStateKind,
} from "./analyzeStateModel";
import {
  extractErrorMessage,
  loadAnalyzePluginState,
  resolveAnalyzeStudioLayout,
} from "./analyzeStudioHostModel";
import {
  ANALYZE_SPLIT_MODE_ITEMS,
  ANALYZE_VIEW_SURFACE_ITEMS,
  formatAnalyzeModuleFallbackLabel,
  resolveAnalyzeTopBarState,
} from "./analyzeTopBarModel";

function makeFakeManifest(
  id: `analysis.${string}`,
  label: string,
  options: {
    readonly shouldFailLoad?: boolean;
    readonly supports3D?: boolean;
    readonly supportsCompareAB?: boolean;
  } = {},
): AnalyzeModuleManifest {
  const dummyIcon = (() => null) as unknown as AnalyzeModuleManifest["icon"];
  const dummyComponent = (() => null) as unknown as AnalyzeModulePlugin["CenterWorkspace"];
  const spatialCapabilities = {
    supports2D: true,
    supports3D: options.supports3D ?? true,
    supportsCompareAB: options.supportsCompareAB ?? true,
    supportsRoiBrushing: true,
    defaultSplitMode: "solo" as const,
  };

  return {
    id,
    label,
    icon: dummyIcon,
    order: 10,
    core: true,
    acceptsSources: ["active-study", "saved-run"],
    acceptsDatasetKinds: ["dispersion_1d"],
    supportsBatchFolder: false,
    spatialCapabilities,
    load: async () => {
      if (options.shouldFailLoad) {
        throw new Error(`Simulated plugin load failure for ${id}`);
      }
      return {
        default: {
          id,
          label,
          icon: dummyIcon,
          order: 10,
          acceptsSources: ["active-study", "saved-run"],
          acceptsDatasetKinds: ["dispersion_1d"],
          supportsBatchFolder: false,
          LeftPanel: dummyComponent as unknown as AnalyzeModulePlugin["LeftPanel"],
          CenterWorkspace: dummyComponent,
          RightToolPanels: [],
          spatialCapabilities,
          commands: [],
        },
      };
    },
  };
}

describe("AnalyzeStudioHost, AnalyzeTopBarControls & AnalyzeStateNotice contracts", () => {
  it("keeps the active plugin mounted across split orientation changes and mounts its sync controller outside the split", () => {
    const hostSrc = readFileSync(
      path.join(process.cwd(), "src/modules/analysis-plots/components/AnalyzeStudioHost.tsx"),
      "utf8",
    );
    const syncControllerIndex = hostSrc.indexOf("<SyncController />");
    const splitGroupIndex = hostSrc.indexOf("<ResizablePanelGroup");

    expect(hostSrc).not.toContain("key={splitDirection}");
    expect(syncControllerIndex).toBeGreaterThan(-1);
    expect(splitGroupIndex).toBeGreaterThan(syncControllerIndex);
    expect(hostSrc).toContain("key={`analyze-sync-controller:${activeModuleId}`}");
    expect(hostSrc).toContain('data-analyze-sync-controller={activeModuleId} hidden');
  });

  it("keeps the Analyze geometry viewport inside a bounded stage and scroll region", () => {
    const css = readFileSync(
      path.join(process.cwd(), "src/design/styles/analysis-plots.css"),
      "utf8",
    );

    expect(css).toMatch(/\.fm-analyze-studio__stage\s*\{[^}]*min-block-size:\s*0[^}]*overflow:\s*clip/s);
    expect(css).toMatch(/\.fm-spatial-viewer__body\s*\{[^}]*min-block-size:\s*0[^}]*overflow-y:\s*auto/s);
    expect(css).toMatch(/\.fm-spatial-viewer__stage\s*\{[^}]*flex:\s*1\s+1\s+0%[^}]*min-block-size:\s*220px[^}]*overflow:\s*clip/s);
  });

  it("keeps AnalyzeStudioHost and AnalysisPlotsView 100% physics-free with zero static imports from sibling analysis-* modules", () => {
    const filesToAudit = [
      "src/modules/analysis-plots/components/AnalyzeStudioHost.tsx",
      "src/modules/analysis-plots/components/analyzeStudioHostModel.ts",
      "src/modules/analysis-plots/components/AnalyzeTopBarControls.tsx",
      "src/modules/analysis-plots/components/analyzeTopBarModel.ts",
      "src/modules/analysis-plots/components/AnalyzeStateNotice.tsx",
      "src/modules/analysis-plots/AnalysisPlotsView.tsx",
      "src/modules/analysis-plots/AnalysisPlotsModule.tsx",
      "src/modules/analysis-plots/public.ts",
    ];

    const forbiddenPluginImport =
      /modules\/analysis-(?:runs|dispersion|resonance|eigensolve|hysteresis|postprocess)/;

    for (const rel of filesToAudit) {
      const src = readFileSync(path.join(process.cwd(), rel), "utf8");
      expect(src, `${rel} must not import sibling analysis-* plugins`).not.toMatch(
        forbiddenPluginImport,
      );
      expect(src, `${rel} must not use [data-state="active"]`).not.toContain(
        'data-state="active"',
      );
      expect(src, `${rel} must not use shadowBlur`).not.toContain("shadowBlur");
      expect(src, `${rel} must not use shadowColor`).not.toContain("shadowColor");
    }

    const viewSrc = readFileSync(
      path.join(process.cwd(), "src/modules/analysis-plots/AnalysisPlotsView.tsx"),
      "utf8",
    );
    expect(viewSrc).toContain("AnalyzeStudioHost");
    expect(viewSrc).not.toContain("AnalysisSurfaceHeader");
    expect(viewSrc).not.toContain("AnalysisResultProjectionSurface");
  });

  it("loads plugins lazily via ANALYZE_MODULE_REGISTRY and isolates load failures without affecting other modules", async () => {
    const okManifest = makeFakeManifest("analysis.dispersion", "Dispersion");
    const badManifest = makeFakeManifest("analysis.broken", "Broken Module", {
      shouldFailLoad: true,
    });
    const loadSpy = vi.spyOn(okManifest, "load");
    const registry = createAnalyzeModuleRegistry([okManifest, badManifest]);

    expect(registry.getLoadedPlugin("analysis.dispersion")).toBeUndefined();
    const ready = await loadAnalyzePluginState(registry, "analysis.dispersion");
    expect(ready.status).toBe("ready");
    expect(ready.plugin?.id).toBe("analysis.dispersion");
    expect(loadSpy).toHaveBeenCalledTimes(1);

    // Second load hits cached plugin without re-invoking lazy import
    const cached = await loadAnalyzePluginState(registry, "analysis.dispersion");
    expect(cached.status).toBe("ready");
    expect(loadSpy).toHaveBeenCalledTimes(1);

    // Broken module returns structured error state without rejecting or polluting other modules
    const failed = await loadAnalyzePluginState(registry, "analysis.broken");
    expect(failed.status).toBe("error");
    expect(failed.error).toContain("Simulated plugin load failure for analysis.broken");
    expect(registry.getLoadedPlugin("analysis.dispersion")?.id).toBe("analysis.dispersion");

    expect(extractErrorMessage(new Error("boom"))).toBe("boom");
    expect(extractErrorMessage("")).toContain("unexpected error");
  });

  it("resolves Master-Detail layout plans for all viewSurface x splitMode combinations internally", () => {
    expect(resolveAnalyzeStudioLayout("charts", "solo")).toMatchObject({
      kind: "charts-solo",
      showMaster: true,
      showSpatial: false,
      spatialMode: null,
    });
    expect(resolveAnalyzeStudioLayout("charts", "split-2d")).toMatchObject({
      kind: "master-detail",
      showMaster: true,
      showSpatial: true,
      spatialMode: "2d",
    });
    expect(resolveAnalyzeStudioLayout("charts", "split-3d")).toMatchObject({
      kind: "master-detail",
      showMaster: true,
      showSpatial: true,
      spatialMode: "3d",
    });
    expect(resolveAnalyzeStudioLayout("charts", "compare-ab")).toMatchObject({
      kind: "master-detail",
      showMaster: true,
      showSpatial: true,
      spatialMode: "compare-ab",
    });
    expect(resolveAnalyzeStudioLayout("analyze-2d", "solo")).toMatchObject({
      kind: "spatial-solo",
      showMaster: false,
      showSpatial: true,
      spatialMode: "2d",
    });
    expect(resolveAnalyzeStudioLayout("analyze-3d", "split-2d")).toMatchObject({
      kind: "spatial-solo",
      showMaster: false,
      showSpatial: true,
      spatialMode: "3d",
    });

    // Respects plugin spatialCapabilities when a capability is disabled
    expect(
      resolveAnalyzeStudioLayout("charts", "split-3d", {
        supports2D: true,
        supports3D: false,
        supportsCompareAB: false,
        supportsRoiBrushing: false,
        defaultSplitMode: "solo",
      }).kind,
    ).toBe("charts-solo");
  });

  it("resolves AnalyzeTopBarControls single-row pill, surface buttons, split buttons, and capability gating", () => {
    expect(ANALYZE_VIEW_SURFACE_ITEMS.map((i) => i.id)).toEqual([
      "charts",
      "analyze-2d",
      "analyze-3d",
    ]);
    expect(ANALYZE_SPLIT_MODE_ITEMS.map((i) => i.id)).toEqual([
      "solo",
      "split-2d",
      "split-3d",
      "compare-ab",
    ]);

    const store = createAnalysisContextStore({
      activeModuleId: "analysis.eigensolve",
      viewSurface: "charts",
      splitMode: "compare-ab",
    });
    const manifest = makeFakeManifest("analysis.eigensolve", "Eigensolve", {
      supports3D: false,
      supportsCompareAB: true,
    });

    const topbar = resolveAnalyzeTopBarState(store.get(), manifest);
    expect(topbar.activeModuleLabel).toBe("Eigensolve");
    expect(topbar.surfaceButtons.find((b) => b.id === "charts")?.pressed).toBe(true);
    expect(topbar.surfaceButtons.find((b) => b.id === "analyze-3d")?.disabled).toBe(true);
    expect(topbar.splitButtons.find((b) => b.id === "compare-ab")?.pressed).toBe(true);
    expect(topbar.splitButtons.find((b) => b.id === "split-3d")?.disabled).toBe(true);

    // Fallback formatting never emits "unknown"
    expect(formatAnalyzeModuleFallbackLabel("analysis.magnon-optics")).toBe("Magnon Optics");
    expect(formatAnalyzeModuleFallbackLabel("analysis.runs").toLowerCase()).not.toContain(
      "unknown",
    );
  });

  it("provides the full Spec 32 §7 status dictionary and Decision 2B provenance badges in AnalyzeStateNotice", () => {
    const requiredStates: readonly AnalyzeStateKind[] = [
      "loading",
      "partial",
      "stale",
      "missing",
      "incompatible",
      "unsupported",
      "error",
    ];
    for (const kind of requiredStates) {
      expect(ANALYZE_STATE_METADATA[kind].statusTag).toBe(kind);
    }
    expect(ANALYZE_STATE_METADATA.error.ariaRole).toBe("alert");
    expect(ANALYZE_STATE_METADATA.missing.ariaRole).toBe("status");

    expect(ANALYZE_PROVENANCE_METADATA["analytic-model"].label).toBe("ANALYTIC MODEL");
    expect(ANALYZE_PROVENANCE_METADATA["approximate-client"].label).toBe(
      "APPROXIMATE (Client)",
    );

    const formatted = formatAnalyzeStateNotice({
      state: "missing",
      message: "No simulated spatial eigenmode for this point — showing analytic model",
      provenance: "analytic-model",
    });
    expect(formatted.provenanceLabel).toBe("ANALYTIC MODEL");
    expect(formatted.ariaRole).toBe("status");
  });

  it("delegates live-session analysis.runs to LiveSessionAnalysisWorkbench without static sibling plugin imports", () => {
    const hostSrc = readFileSync(
      path.join(process.cwd(), "src/modules/analysis-plots/components/AnalyzeStudioHost.tsx"),
      "utf8",
    );
    const workbenchSrc = readFileSync(
      path.join(
        process.cwd(),
        "src/modules/analysis-plots/components/LiveSessionAnalysisWorkbench.tsx",
      ),
      "utf8",
    );
    expect(hostSrc).toContain("LiveSessionAnalysisWorkbench");
    expect(workbenchSrc).not.toMatch(
      /modules\/analysis-(?:runs|dispersion|resonance|eigensolve|hysteresis|postprocess)/,
    );
  });
});
