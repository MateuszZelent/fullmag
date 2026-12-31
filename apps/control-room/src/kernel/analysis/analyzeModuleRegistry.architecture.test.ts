import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";

import { describe, expect, it, vi } from "vitest";

import {
  BUILTIN_ANALYZE_MODULE_DEFINITIONS,
  CORE_ANALYZE_MODULE_MANIFESTS,
  createAnalyzeModuleRegistry,
} from "./analyzeModuleRegistry";
import { buildLeftRailZones } from "../layout/WorkspaceSideRail.model";
import type {
  AnalyzeModuleManifest,
  AnalyzeModulePlugin,
} from "./analysisContextTypes";
import {
  ANALYZE_VIEWPORT_MODULE_ID,
  CURATED_SPLIT_PRESETS,
  canPairAsViewportCompanion,
  isWebGlViewportModule,
} from "../layout/ViewportTabHost.model";

const appSrcRoot = join(import.meta.dirname, "../..");
const modulesRoot = join(appSrcRoot, "modules");

const CORE_PLUGIN_DIRS = [
  "analysis-runs",
  "analysis-dispersion",
  "analysis-resonance",
  "analysis-eigensolve",
  "analysis-hysteresis",
  "analysis-time-tables",
  "analysis-magnetic-textures",
  "analysis-postprocess",
] as const;

const MODULAR_PLUGIN_DIRS = [
  "analysis-fft",
  "analysis-analytical-study",
  "analysis-comparison",
  "analysis-time-traces",
  "analysis-space-time-fft",
  "analysis-stft",
  "analysis-linewidth-damping",
  "analysis-sweep-map",
  "analysis-mode-overlap",
  "analysis-mfm-lift-scan",
  "analysis-core-tracking",
  "analysis-topological-charge",
  "analysis-texture-lattice",
  "analysis-waveguide-transport",
  "analysis-topological-modes",
  "analysis-report-export",
] as const;

const ALL_ANALYSIS_MODULE_DIRS = [
  "analysis-plots",
  "analysis-time-domain",
  ...CORE_PLUGIN_DIRS,
  ...MODULAR_PLUGIN_DIRS,
] as const;

function collectProductionSourceFiles(dir: string): string[] {
  if (!existsSync(dir)) return [];
  const results: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const fullPath = join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...collectProductionSourceFiles(fullPath));
      continue;
    }
    if (
      /\.(?:ts|tsx|mts|cts)$/.test(entry.name) &&
      !entry.name.includes(".test.") &&
      !entry.name.includes(".spec.")
    ) {
      results.push(fullPath);
    }
  }
  return results.sort();
}

function extractModuleSpecifiers(source: string): string[] {
  const specifiers: string[] = [];
  const staticImportOrExport =
    /\b(?:import|export)\s+(?:type\s+)?(?:[\s\S]*?\s+from\s+)?["']([^"']+)["']/g;
  const dynamicImport = /\bimport\s*\(\s*["']([^"']+)["']\s*\)/g;

  for (const regex of [staticImportOrExport, dynamicImport]) {
    let match: RegExpExecArray | null = regex.exec(source);
    while (match !== null) {
      if (match[1]) specifiers.push(match[1]);
      match = regex.exec(source);
    }
  }
  return specifiers;
}

describe("Analyze Studio modularity and shell architecture boundaries", () => {
  it("keeps modules/analysis-plots (AnalyzeStudioHost) free of imports from any of the 6 core analysis plugins", () => {
    const hostDir = join(modulesRoot, "analysis-plots");
    const files = collectProductionSourceFiles(hostDir);
    expect(files.length).toBeGreaterThan(0);

    const violations: string[] = [];
    for (const filePath of files) {
      const source = readFileSync(filePath, "utf8");
      for (const spec of extractModuleSpecifiers(source)) {
        for (const pluginDir of [...CORE_PLUGIN_DIRS, ...MODULAR_PLUGIN_DIRS]) {
          if (
            spec === `@/modules/${pluginDir}` ||
            spec.startsWith(`@/modules/${pluginDir}/`) ||
            spec.includes(`/${pluginDir}/`) ||
            spec.endsWith(`/${pluginDir}`)
          ) {
            violations.push(`${relative(appSrcRoot, filePath)} -> ${spec}`);
          }
        }
      }
    }

    expect(violations).toEqual([]);
  });

  it("forbids cross-plugin imports across ALL legacy and Stage 1D–3 modular analysis plugins and back-edges to modules/analysis-plots", () => {
    const violations: string[] = [];

    for (const pluginDir of [...CORE_PLUGIN_DIRS, ...MODULAR_PLUGIN_DIRS]) {
      const dirPath = join(modulesRoot, pluginDir);
      const files = collectProductionSourceFiles(dirPath);
      expect(files.length, `${pluginDir} should contain production files`).toBeGreaterThan(0);

      const forbiddenDirs = ALL_ANALYSIS_MODULE_DIRS.filter(
        (candidate) => candidate !== pluginDir,
      );

      for (const filePath of files) {
        const source = readFileSync(filePath, "utf8");
        for (const spec of extractModuleSpecifiers(source)) {
          for (const forbidden of forbiddenDirs) {
            if (
              spec === `@/modules/${forbidden}` ||
              spec.startsWith(`@/modules/${forbidden}/`) ||
              spec.includes(`/${forbidden}/`) ||
              spec.endsWith(`/${forbidden}`)
            ) {
              violations.push(`${relative(appSrcRoot, filePath)} -> ${spec}`);
            }
          }
        }
      }
    }

    expect(violations).toEqual([]);
  });

  it("keeps kernel/analysis/analyzeModuleRegistry.ts free of static plugin imports (lazy load() only)", () => {
    const registrySource = readFileSync(
      join(appSrcRoot, "kernel/analysis/analyzeModuleRegistry.ts"),
      "utf8",
    );
    const staticImportRe = /^\s*import\s+[\s\S]*?\s+from\s+["']([^"']+)["']/gm;
    const staticSpecifiers: string[] = [];
    let match: RegExpExecArray | null = staticImportRe.exec(registrySource);
    while (match !== null) {
      if (match[1]) staticSpecifiers.push(match[1]);
      match = staticImportRe.exec(registrySource);
    }

    const illegalStatic = staticSpecifiers.filter((spec) =>
      spec.includes("modules/analysis-"),
    );
    expect(illegalStatic).toEqual([]);
    expect(CORE_ANALYZE_MODULE_MANIFESTS.map((m) => m.id)).toEqual([
      "analysis.runs",
      "analysis.dispersion",
      "analysis.resonance",
      "analysis.eigensolve",
      "analysis.hysteresis",
      "analysis.time-tables",
      "analysis.magnetic-textures",
    ]);
    expect(CORE_ANALYZE_MODULE_MANIFESTS.map((m) => m.id)).not.toContain(
      "analysis.postprocess",
    );
  });

  it("keeps ViewportTabHost CURATED_SPLIT_PRESETS strictly Live-only and enforces the 1-WebGL-context budget", () => {
    const modelSource = readFileSync(
      join(appSrcRoot, "kernel/layout/ViewportTabHost.model.ts"),
      "utf8",
    );

    expect(CURATED_SPLIT_PRESETS.length).toBe(3);
    for (const preset of CURATED_SPLIT_PRESETS) {
      expect(preset.primaryId).not.toBe(ANALYZE_VIEWPORT_MODULE_ID);
      expect(preset.companionId).not.toBe(ANALYZE_VIEWPORT_MODULE_ID);
    }

    // Analyze owns its internal Master-Detail split exclusively (Call A).
    expect(canPairAsViewportCompanion("analysis-plots", "viewport-3d")).toBe(false);
    expect(canPairAsViewportCompanion("analysis-plots", "field-map")).toBe(false);
    expect(canPairAsViewportCompanion("viewport-3d", "analysis-plots")).toBe(false);
    expect(canPairAsViewportCompanion("field-map", "analysis-plots")).toBe(false);

    // Strictly 1 WebGL module (`viewport-3d` only).
    expect(isWebGlViewportModule("viewport-3d")).toBe(true);
    expect(isWebGlViewportModule("field-map")).toBe(false);
    expect(isWebGlViewportModule("live-charts")).toBe(false);
    expect(isWebGlViewportModule("analysis-plots")).toBe(false);
    expect(isWebGlViewportModule("analysis.dispersion")).toBe(false);
    expect(modelSource).not.toMatch(/id:\s*["']analysis-plots\+/);
  });

  it("supports registering, toggling, and lazily loading an optional plugin without editing shell code", async () => {
    const registry = createAnalyzeModuleRegistry();
    const MockIcon = (() => null) as unknown as AnalyzeModuleManifest["icon"];
    const MockLeftPanel = () => null;
    const MockCenterWorkspace = () => null;
    const MockRightTool = () => null;

    const mockPlugin: AnalyzeModulePlugin = {
      id: "analysis.mock-test",
      label: "Mock Optional",
      icon: MockIcon,
      order: 99,
      acceptsSources: ["saved-run"],
      acceptsDatasetKinds: ["fmr_spectrum"],
      supportsBatchFolder: false,
      LeftPanel: MockLeftPanel,
      CenterWorkspace: MockCenterWorkspace,
      RightToolPanels: [
        {
          id: "mock-tool-1",
          label: "Mock Tool",
          icon: MockIcon,
          Component: MockRightTool,
        },
      ],
      spatialCapabilities: {
        supports2D: true,
        supports3D: false,
        supportsCompareAB: false,
        supportsRoiBrushing: false,
        defaultSplitMode: "solo",
      },
      commands: [],
    };

    const loadSpy = vi.fn(async () => ({ default: mockPlugin }));

    const manifest: AnalyzeModuleManifest = {
      id: "analysis.mock-test",
      label: "Mock Optional",
      icon: MockIcon,
      order: 99,
      core: false,
      acceptsSources: ["saved-run"],
      acceptsDatasetKinds: ["fmr_spectrum"],
      supportsBatchFolder: false,
      spatialCapabilities: mockPlugin.spatialCapabilities,
      load: loadSpy,
    };

    const unregister = registry.registerManifest(manifest);

    // Appears in optional list, stays hidden from active manifests until enabled.
    expect(registry.listOptionalManifests().map((m) => m.id)).toContain(
      "analysis.mock-test",
    );
    expect(registry.listCoreManifests().map((m) => m.id)).not.toContain(
      "analysis.mock-test",
    );
    expect(registry.listManifests().map((m) => m.id)).not.toContain(
      "analysis.mock-test",
    );
    expect(loadSpy).not.toHaveBeenCalled();

    // Toggling enables it in active rail manifests.
    expect(registry.toggleOptionalModule("analysis.mock-test", true)).toBe(true);
    expect(registry.listManifests().map((m) => m.id)).toContain(
      "analysis.mock-test",
    );

    // Lazy load resolves LeftPanel, CenterWorkspace, RightToolPanels[], and caches.
    const loaded = await registry.loadPlugin("analysis.mock-test");
    expect(loaded.LeftPanel).toBe(MockLeftPanel);
    expect(loaded.CenterWorkspace).toBe(MockCenterWorkspace);
    expect(loaded.RightToolPanels).toHaveLength(1);
    expect(loaded.RightToolPanels[0]?.Component).toBe(MockRightTool);
    expect(loadSpy).toHaveBeenCalledTimes(1);

    const loadedAgain = await registry.loadPlugin("analysis.mock-test");
    expect(loadedAgain).toBe(loaded);
    expect(loadSpy).toHaveBeenCalledTimes(1);

    unregister();
    expect(registry.getManifest("analysis.mock-test")).toBeUndefined();
  });

  it("registers all Stage 1D–3 modular AnalyzeModuleDefinitions with unique orders and NEVER expands the fixed 2-icon Analyze left rail", () => {
    const ids = BUILTIN_ANALYZE_MODULE_DEFINITIONS.map((d) => d.id);
    const orders = BUILTIN_ANALYZE_MODULE_DEFINITIONS.map((d) => d.order);
    expect(new Set(ids).size).toBe(ids.length);
    expect(new Set(orders).size).toBe(orders.length);

    // Stage 4 cutover: monolithic analysis.postprocess & transitional bridges are retired.
    expect(ids).not.toContain("analysis.postprocess");
    expect(BUILTIN_ANALYZE_MODULE_DEFINITIONS.some((d) => d.isLegacyBridge)).toBe(false);

    for (const expectedId of [
      "analysis.fft-spectrum",
      "analysis.analytical-study",
      "analysis.comparison",
      "analysis.time-traces",
      "analysis.space-time-fft",
      "analysis.stft",
      "analysis.linewidth-damping",
      "analysis.sweep-map",
      "analysis.mode-overlap",
      "analysis.mfm-lift-scan",
      "analysis.core-tracking",
      "analysis.topological-charge",
      "analysis.texture-lattice",
      "analysis.waveguide-transport",
      "analysis.topological-modes",
      "analysis.report-export",
    ] as const) {
      expect(ids).toContain(expectedId);
    }

    // Left rail Zone 2 in Analyze has strictly 2 fixed Mauve icons regardless of catalog size
    const zones = buildLeftRailZones({
      isAnalyze: true,
      sessionMode: "live-session",
      explorerTabs: [
        { id: "model", label: "Model" },
        { id: "jobs", label: "Jobs" },
        { id: "diagnostics", label: "Diagnostics" },
        { id: "errors", label: "Errors" },
      ],
      activeExplorerTab: "model",
      leftDrawerView: "analyze-tree",
      sessionErrorCount: 0,
    });
    expect(zones.zone2.map((item) => item.id)).toEqual(["analyze-tree", "analyze-catalog"]);
    expect(zones.zone2.every((item) => item.tone === "mauve")).toBe(true);
    expect(zones.showAnalyzeAddPopover).toBe(false);

    // Regression: getManifest(id) must return a referentially stable cached object for
    // every built-in AnalyzeModuleDefinition so useSyncExternalStore never loops.
    const defaultRegistry = createAnalyzeModuleRegistry();
    for (const def of BUILTIN_ANALYZE_MODULE_DEFINITIONS) {
      const first = defaultRegistry.getManifest(def.id);
      const second = defaultRegistry.getManifest(def.id);
      expect(first, `manifest missing for ${def.id}`).toBeDefined();
      expect(Object.is(first, second), `getManifest(${def.id}) must be referentially stable`).toBe(
        true,
      );
    }
  });
});
