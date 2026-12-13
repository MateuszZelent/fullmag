import type { ScenarioMode, UiScope } from "@testlab/contracts";
import type { ScenarioCardSubTab } from "../components/ScenarioCard";
import type { StudyNodeFocus } from "./studyStudioModel";

type Section = ScenarioMode | "matrix" | "suites" | "schedules" | "environments" | "wizard";
export interface StudyRoute {
  view: "scenario";
  scenario: string;
  version?: string | null;
  campaign?: string | null;
  tab?: ScenarioCardSubTab | "criteria" | "oracle";
  focus?: StudyNodeFocus;
}

export type PortalRoute =
  | { view: Section }
  | { view: "queue"; run: string | null }
  | { view: "draft"; scope: UiScope }
  | StudyRoute;

const keys = ["view", "scenario", "version", "tab", "focus", "file", "node", "campaign", "run", "scope"];
const tabs: readonly NonNullable<StudyRoute["tab"]>[] = [
  "overview", "definition", "assertions", "variants", "results", "dag", "history", "yaml", "criteria", "oracle",
];

type CampaignId = { scenario_id: string; version_id: string; campaign_id: string };

export async function resolveCampaignList<T extends CampaignId>(
  page: readonly T[], scenario: string, version: string, requested: string | null, lookup: (id: string) => Promise<T>,
): Promise<readonly T[]> {
  const scoped = page.filter(item => item.scenario_id === scenario && item.version_id === version);
  if (!requested || scoped.some(item => item.campaign_id === requested)) return scoped;
  const item = await lookup(requested);
  if (item.campaign_id !== requested || item.scenario_id !== scenario || item.version_id !== version) {
    throw new Error("Wybrana kampania nie należy do tej wersji badania.");
  }
  return [item, ...scoped];
}

function readFocus(params: URLSearchParams): StudyNodeFocus | undefined {
  const name = params.get("focus");
  switch (name) {
    case "script_base": case "script_fdm": case "script_fem": case "source_mx3":
    case "criteria": case "oracle": return { kind: name };
    case "file": return { kind: "file", path: params.get("file") ?? "" };
    case "convergence": return { kind: "results", subView: "convergence" };
    default: {
      const nodeId = params.get("node");
      return nodeId ? { kind: "dag", nodeId } : undefined;
    }
  }
}

export function readRoute(search: string): PortalRoute {
  const params = new URLSearchParams(search);
  const view = params.get("view");
  const run = params.get("run");
  if (run || view === "queue" || view === "runs") return { view: "queue", run: run || null };
  switch (view) {
    case "ui": case "matrix": case "suites": case "schedules": case "environments": case "wizard":
    case "solver_headless": return { view };
    case "draft": return {
      view, scope: params.get("scope") === "interface_and_solver" ? "interface_and_solver" : "interface_only",
    };
  }
  const scenario = params.get("scenario");
  if (!scenario) return { view: "solver_headless" };
  return {
    view: "scenario", scenario, version: params.get("version"), campaign: params.get("campaign"),
    tab: tabs.find(tab => tab === params.get("tab")), focus: readFocus(params),
  };
}

export function routeSearch(route: PortalRoute, search = ""): string {
  const params = new URLSearchParams(search);
  for (const key of keys) params.delete(key);
  if (route.view === "scenario") {
    const { scenario, version, tab, campaign, focus } = route;
    params.set("scenario", scenario);
    if (version) params.set("version", version);
    if (tab) params.set("tab", tab);
    if (campaign) params.set("campaign", campaign);
    if (focus?.kind === "file") {
      params.set("focus", "file");
      params.set("file", focus.path);
    } else if (focus?.kind === "results" && focus.subView === "convergence") {
      params.set("focus", "convergence");
    } else if (focus?.kind === "dag" && focus.nodeId) {
      params.set("node", focus.nodeId);
    } else if (focus && tab === "definition") {
      params.set("focus", focus.kind);
    }
  } else if (route.view !== "solver_headless") {
    params.set("view", route.view);
    if (route.view === "queue" && route.run) params.set("run", route.run);
    if (route.view === "draft") params.set("scope", route.scope);
  }
  return params.size ? "?" + params.toString() : "";
}

// The OAuth callback returns to /. Retain a same-tab portal view, never an
// arbitrary return URL, OAuth parameters, draft contents or credentials.
type LoginRouteStore = Pick<Storage, "getItem" | "setItem" | "removeItem">;
const loginRouteKey = "testlab.login-view.v1";

export function rememberLoginRoute(query: string, storage?: LoginRouteStore, at = Date.now()) {
  try {
    const target = storage ?? window.sessionStorage;
    const search = routeSearch(readRoute(query));
    if (search) target.setItem(loginRouteKey, JSON.stringify({ at, search }));
    else target.removeItem(loginRouteKey);
  } catch {
    // Sign-in also works when session storage is disabled.
  }
}

export function takeLoginRoute(current: string, storage?: LoginRouteStore, now = Date.now()): string {
  try {
    const target = storage ?? window.sessionStorage;
    const raw = target.getItem(loginRouteKey);
    target.removeItem(loginRouteKey);
    if (!raw || current) return "";
    const saved = JSON.parse(raw);
    if (!Number.isSafeInteger(saved?.at) || saved.at > now || now - saved.at > 600_000 ||
        typeof saved.search !== "string" || !saved.search.startsWith("?")) return "";
    return routeSearch(readRoute(saved.search));
  } catch {
    return "";
  }
}

export function resolveStudyLocation(
  route: StudyRoute, physical: boolean, mx3: boolean, packageFiles: readonly string[],
): { tab: ScenarioCardSubTab; focus: StudyNodeFocus } {
  const { tab, focus } = route;
  if (tab === "yaml" || tab === "history") return { tab, focus: { kind: tab } };
  if (!physical) {
    if (tab === "assertions") return { tab, focus: { kind: tab } };
    if (tab !== "definition") return { tab: "overview", focus: { kind: "overview" } };
  }
  if (physical) {
    if (tab === "variants") return { tab, focus: { kind: tab } };
    if (tab === "dag") return { tab, focus: focus?.kind === "dag" ? focus : { kind: "dag", nodeId: null } };
    if (tab === "results") return { tab, focus: focus?.kind === "results" ? focus : { kind: "results", subView: "trajectories" } };
    if (tab === "criteria" || tab === "assertions") return { tab: "definition", focus: { kind: "criteria" } };
    if (tab === "oracle" && mx3) return { tab: "definition", focus: { kind: "oracle" } };
  }
  if (tab === "definition" && focus && (
    (focus.kind === "file" && packageFiles.includes(focus.path)) || focus.kind === "script_base" ||
    (physical && (focus.kind === "script_fdm" || focus.kind === "script_fem" || focus.kind === "criteria" ||
      (mx3 && (focus.kind === "source_mx3" || focus.kind === "oracle"))))
  )) return { tab, focus };
  return { tab: "definition", focus: { kind: physical && mx3 ? "source_mx3" : "script_base" } };
}
