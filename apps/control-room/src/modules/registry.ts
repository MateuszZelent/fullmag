import { ANALYZE_MODULE_REGISTRY } from "@/kernel/analysis";
import type { ModuleManifest } from "@/kernel/types";
import {
  type BrowserFullmagConfig,
  viewport3DEnabledFromBrowserConfig,
} from "@/kernel/browserFullmagConfig";

import { analysisPlotsManifest } from "./analysis-plots/manifest";
import { OPTIONAL_ANALYZE_MANIFESTS } from "./analysis-postprocess/optionalPluginsCatalog";
import { appMenuManifest } from "./app-menu/manifest";
import { explorerManifest } from "./explorer/manifest";
import { fieldMapManifest } from "./field-map/public";
import { footerManifest } from "./footer/manifest";
import { inspectorManifest } from "./inspector/manifest";
import { liveChartsManifest } from "./live-charts/manifest";
import { overlayManifest } from "./overlay/manifest";
import { ribbonManifest } from "./ribbon/manifest";
import { scriptEditorManifest } from "./script-editor/public";
import { startScreenManifest } from "./start/manifest";
import { statusBarManifest } from "./status-bar/manifest";
import { viewport3dManifest } from "./viewport-3d/manifest";

// Seed optional Analyze Studio module manifests (lazy metadata only) into the
// canonical registry so the `+` popover on the Mauve Left Rail is always populated.
for (const optionalManifest of OPTIONAL_ANALYZE_MANIFESTS) {
  if (!ANALYZE_MODULE_REGISTRY.getManifest(optionalManifest.id)) {
    ANALYZE_MODULE_REGISTRY.registerManifest(optionalManifest, {
      enabled: false,
    });
  }
}

/**
 * Registered Control Room shell modules.
 * Legacy results-navigator has been retired and absorbed into the lazy Mauve
 * `analysis-runs` plugin (Call B).
 */
const REGISTERED_MODULES: ModuleManifest[] = [
  appMenuManifest,
  ribbonManifest,
  explorerManifest,
  viewport3dManifest,
  fieldMapManifest,
  liveChartsManifest,
  analysisPlotsManifest,
  scriptEditorManifest,
  inspectorManifest,
  footerManifest,
  overlayManifest,
  statusBarManifest,
  startScreenManifest,
];

export function resolveControlRoomModules(
  config: BrowserFullmagConfig | undefined = undefined,
): ModuleManifest[] {
  if (viewport3DEnabledFromBrowserConfig(config)) {
    return REGISTERED_MODULES;
  }

  return REGISTERED_MODULES.filter((module) => module.id !== "viewport-3d");
}

export const ALL_MODULES: ModuleManifest[] = REGISTERED_MODULES;
