import { PLATFORM_COMPUTE_PROFILES_PATH } from "../api/apiPaths";
import type { ResourceInvalidationController } from "./ResourceInvalidationController";

type Backend = { getBaseUrl(): string };
type Topic = "items" | "roots" | "drafts" | "telemetry";
const channels = new WeakMap<Backend, BroadcastChannel>();
let sequence = 0;

// Revisions belong to the receiving runtime. Never compare counters across tabs.
export const nextWorkspaceRevision = () => ++sequence;
export const WORKSPACE_ITEMS_PREFIX = "workspace:item";
export const WORKSPACE_ROOTS_RESOURCE_KEY = "workspace:roots";
export const WORKSPACE_DRAFTS_RESOURCE_KEY = "workspace:drafts";
export const WORKSPACE_ARCHIVED_RESULTS_RESOURCE_KEY = "workspace:archived-results";
export const settingResourceKey = (key: string) => "workspace-setting:" + key;

export function notifyWorkspacePeers(api: Backend, topic: Topic) {
  try {
    channels.get(api)?.postMessage(topic);
  } catch {
    // A closing document must not turn a committed write into an apparent failure.
  }
}

/** One channel per kernel. Never transfer user data or replay a peer event as a write. */
export function connectWorkspaceSync(api: Backend, resources: ResourceInvalidationController) {
  if (typeof window === "undefined") return () => undefined;
  let channel: BroadcastChannel | undefined;
  if (window.BroadcastChannel && typeof api.getBaseUrl === "function") {
    try {
      channel = new window.BroadcastChannel("fullmag:workspace:v1:" + api.getBaseUrl());
      channels.set(api, channel);
    } catch {
      // Focus and visibility revalidation remain available in restricted contexts.
    }
  }
  const pending = new Set<Topic | "return">();
  let lastReturn = Date.now();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const flush = () => {
    timer = undefined;
    if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
    const revision = nextWorkspaceRevision();
    if (pending.has("return")) {
      lastReturn = Date.now();
      pending.add("items").add("drafts").add("roots").add("telemetry");
      resources.invalidate(WORKSPACE_ARCHIVED_RESULTS_RESOURCE_KEY, revision);
      // The desktop host may have published while the browser was inactive.
      resources.invalidate(PLATFORM_COMPUTE_PROFILES_PATH, "return:" + revision);
    }
    if (pending.has("items")) resources.invalidatePrefix(WORKSPACE_ITEMS_PREFIX, revision);
    if (pending.has("roots")) resources.invalidate(WORKSPACE_ROOTS_RESOURCE_KEY, revision);
    if (pending.has("drafts")) resources.invalidate(WORKSPACE_DRAFTS_RESOURCE_KEY, revision);
    if (pending.has("telemetry")) resources.invalidate(settingResourceKey("telemetry.enabled"), revision);
    pending.clear();
  };
  if (channel) channel.onmessage = ({ data }) => {
    if (data !== "items" && data !== "drafts" && data !== "roots" && data !== "telemetry") return;
    pending.add(data);
    timer ??= setTimeout(flush, 100);
  };
  const schedule = () => {
    if (document.visibilityState === "hidden") return;
    pending.add("return");
    // Coalesce focus + visibility, including returns inside the cooldown.
    timer ??= setTimeout(flush, Math.max(50, Math.min(750, lastReturn + 750 - Date.now())));
  };
  const resume = (event: PageTransitionEvent) => { if (event.persisted) schedule(); };
  window.addEventListener("focus", schedule);
  window.addEventListener("online", schedule);
  window.addEventListener("pageshow", resume);
  document.addEventListener("visibilitychange", schedule);
  return () => {
    window.removeEventListener("focus", schedule);
    window.removeEventListener("online", schedule);
    window.removeEventListener("pageshow", resume);
    document.removeEventListener("visibilitychange", schedule);
    clearTimeout(timer);
    channels.delete(api);
    channel?.close();
  };
}
