import { extractActiveStudySourceIdentity, MAX_PINNED_COMPARE_SOURCES } from "../analysis/analysisContextStore";
import type { AnalysisSource } from "../analysis/analysisContextTypes";
import { normalizeControlRoomApiBase } from "../api/apiRuntimeTarget";
import { isValidPersistedTab, type AnalyzeSessionTab } from "./analyzeSessionTabs";

const ADDRESS = /^analyze-[0-9a-f]{32}$/;
const TIMEOUT_MS = 1500;
const MAX_CHARS = 256 * 1024;

export interface AnalyzeLinkScope {
  readonly base: string;
  readonly pin: string | null;
  readonly instance: string | null;
}

function openChannel(id: string, scope: AnalyzeLinkScope): BroadcastChannel | null {
  // Ordinal v1 IDs remain usable in their original sessionStorage only.
  if (!ADDRESS.test(id)) return null;
  try {
    const url = new URL(scope.base, globalThis.location?.origin);
    if (url.username || url.password || url.search || url.hash) return null;
    return new BroadcastChannel(`fullmag.analyze.v1:${url.href}:${scope.pin ?? ""}:${id}`);
  } catch {
    // Includes disabled browser storage/partitioning or no BroadcastChannel.
    return null;
  }
}

function sameBackend(source: AnalysisSource, base: string): boolean {
  if (!source || typeof source.id !== "string" || typeof source.label !== "string") return false;
  switch (source.kind) {
    case "active-study":
      return typeof source.sessionId === "string" && typeof source.runId === "string" &&
        extractActiveStudySourceIdentity(source).apiBaseUrl === normalizeControlRoomApiBase(base);
    case "saved-run":
      return typeof source.runId === "string" &&
        [source.folderPath, source.projectId, source.workspaceItemId, source.stageResultId, source.sessionId, source.apiBaseUrl]
          .every((value) => value === undefined || typeof value === "string") &&
        (!source.apiBaseUrl || normalizeControlRoomApiBase(source.apiBaseUrl) === normalizeControlRoomApiBase(base));
    case "standalone-file":
      return typeof source.path === "string" && ["zarr_v2", "zarr_v3", "zarr_zip", "hdf5"].includes(source.format);
    case "folder-batch":
      return typeof source.rootPath === "string" && Array.isArray(source.memberPaths) &&
        source.memberPaths.every((path) => typeof path === "string");
    default:
      return false;
  }
}

const VALID_TRANSFER_DRAWER_VIEWS: ReadonlySet<string> = new Set([
  "explorer",
  "analyze-tree",
  "analyze-catalog",
  "analyze-module",
]);

function transferable(tab: unknown, id: string, scope: AnalyzeLinkScope, peer: unknown): tab is AnalyzeSessionTab {
  if (!isValidPersistedTab(tab) || tab.id !== id ||
      typeof tab.customTitle !== "boolean" || typeof tab.rightAnalyzeToolActive !== "boolean" ||
      typeof tab.leftDrawerView !== "string" || !VALID_TRANSFER_DRAWER_VIEWS.has(tab.leftDrawerView)) return false;
  const state = tab.analysisState;
  if (!Array.isArray(state.pinnedCompareSources) || state.pinnedCompareSources.length > MAX_PINNED_COMPARE_SOURCES) return false;
  // Empty Studio needs no API. Data references must belong to this exact process.
  const instance = scope.pin ?? scope.instance;
  if ((state.activeSource || state.pinnedCompareSources.length) && (!instance || peer !== instance)) return false;
  return typeof state.activeModuleId === "string" && state.activeModuleId.startsWith("analysis.") &&
    ["solo", "split-2d", "split-3d", "compare-ab"].includes(state.splitMode) &&
    ["charts", "analyze-2d", "analyze-3d"].includes(state.viewSurface) &&
    (state.activeSource === null || sameBackend(state.activeSource, scope.base)) &&
    state.pinnedCompareSources.every((source) => sameBackend(source, scope.base));
}

/** Only an open owner can answer a request for this exact tab, on this origin and API. */
export function offerAnalyzeTab(id: string, scope: AnalyzeLinkScope, read: () => AnalyzeSessionTab | null) {
  const channel = openChannel(id, scope);
  if (!channel) return () => {};
  channel.onmessage = ({ data }) => {
    if (typeof data?.request !== "string" || !/^[0-9a-f]{32}$/.test(data.request)) return;
    try {
      const tab = read();
      if (!transferable(tab, id, scope, data.instance)) return;
      const payload = JSON.stringify(tab);
      if (payload.length <= MAX_CHARS) channel.postMessage({ reply: data.request, payload, instance: scope.pin ?? scope.instance });
    } catch {
      // A closing owner or an unserializable view is unavailable to other tabs.
    }
  };
  return () => channel.close();
}

export function requestAnalyzeTab(
  id: string, scope: AnalyzeLinkScope, signal: AbortSignal,
): Promise<AnalyzeSessionTab | null> {
  const channel = signal.aborted ? null : openChannel(id, scope);
  if (!channel) return Promise.resolve(null);
  return new Promise((resolve) => {
    let candidate: string | null = null;
    let settle: ReturnType<typeof setTimeout> | null = null;
    const finish = (tab: AnalyzeSessionTab | null) => {
      clearTimeout(timer);
      if (settle) clearTimeout(settle);
      signal.removeEventListener("abort", cancel);
      channel.close();
      resolve(tab);
    };
    const cancel = () => finish(null);
    const timer = setTimeout(cancel, TIMEOUT_MS);
    signal.addEventListener("abort", cancel, { once: true });
    const request = Array.from(crypto.getRandomValues(new Uint8Array(16)),
      (byte) => byte.toString(16).padStart(2, "0")).join("");
    channel.onmessage = ({ data }) => {
      if (data?.reply !== request || typeof data.payload !== "string" || data.payload.length > MAX_CHARS) return;
      try {
        const tab: unknown = JSON.parse(data.payload);
        if (!transferable(tab, id, scope, data.instance)) return;
        // Browser Duplicate Tab can clone sessionStorage. Conflicting owners
        // of a copied ID must not arbitrarily select the fastest responder.
        if (candidate !== null) {
          if (candidate !== data.payload) cancel();
          return;
        }
        candidate = data.payload;
        settle = setTimeout(() => finish(tab), 100);
      } catch {
        // Ignore bad responses until the bounded deadline.
      }
    };
    try {
      channel.postMessage({ request, instance: scope.pin ?? scope.instance });
    } catch {
      cancel();
    }
  });
}
