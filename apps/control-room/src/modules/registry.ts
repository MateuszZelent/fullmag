import type { ModuleManifest } from "@/kernel/types";
import {
  type BrowserFullmagConfig,
  viewport3DEnabledFromBrowserConfig,
} from "@/kernel/browserFullmagConfig";

import { analysisPlotsManifest } from "./analysis-plots/manifest";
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

/**
 * Registered Control Room shell modules.
 * Legacy results-navigator and monolithic postprocess rail popovers have been
 * retired; all Modular Analyze Studio plugins live declaratively in
 * `ANALYZE_MODULE_REGISTRY` (`＋ Add Analysis` catalog, Spec 36 §2 & §4).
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
