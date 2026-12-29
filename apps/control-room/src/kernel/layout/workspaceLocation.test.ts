import { describe, expect, it } from "vitest";

import { DEFAULT_LAYOUT } from "./layoutTypes";
import { parseTabRoute, resolveTabRoute, tabRouteChangePushes, tabRouteHref } from "./tabRoutes";
import { readWorkspaceLocation, workspaceHref } from "./workspaceLocation";
import { workspaceNavigation } from "./workspaceNavigation";

describe("Control Room addresses", () => {
  it("round trips a material inspector, independent rail tabs and a live split without losing the API pin", () => {
    const path = "/session/Run_A~disk/3dview/objects/disk/material";
    const query = "?fullmag_api_instance=abc&context=materials&left=resources&tab=magnetic&section=ms&closed=extra&dock=logs&split=2dview&placement=below&focus=companion";
    const route = parseTabRoute(path, query);
    expect(route).toMatchObject({ kind: "session", sessionId: "Run_A" });
    const location = readWorkspaceLocation(path, query);
    expect(location).toMatchObject({
      nodeId: "model:object:disk:material",
      inspector: { tab: "magnetic", sections: ["ms"], closed: ["extra"] },
      explorer: { left: "resources", tree: "model" },
      layout: { activeBottomPanelTab: "logs", activeModuleTab: "materials", focusedCenterPane: "companion",
        viewportCompanion: { moduleId: "field-map", placement: "below" } },
    });
    const url = new URL(workspaceHref("/session/Run_A~disk?fullmag_api_instance=abc", location), "https://example.test");
    expect(url.searchParams.get("fullmag_api_instance")).toBe("abc");
    expect(url.pathname).toBe(path);
    expect(readWorkspaceLocation(url.pathname, url.search)).toEqual(location);
  });

  it("never resolves an expired canonical session to its namesake", () => {
    const route = parseTabRoute("/session/A~disk/2dview", "");
    const context = { currentSessionName: "Disk", instances: [], localSessions: [{ name: "Disk", session_id: "B" }] };
    expect(resolveTabRoute(route, context)).toEqual({ kind: "home" });
    expect(resolveTabRoute(route, { ...context, localSessions: [{ name: "New", session_id: "A" }] }))
      .toEqual({ kind: "session", sessionId: "A" });
  });

  it("keeps the active settings page in Back/Forward and removes stale workspace parameters", () => {
    const first = parseTabRoute("/home/settings/resources", "");
    const next = parseTabRoute("/home/settings/compute/", "");
    expect(next.kind).toBe("home");
    if (next.kind !== "home") throw new Error("Missing Home route");
    expect(tabRouteHref(next, "?tab=x&section=y&dock=logs&debug=1")).toBe("/home/settings/compute?debug=1");
    expect(tabRouteChangePushes(first, next, [])).toBe(true);
  });

  it("discards malformed targets and chooses valid defaults", () => {
    const bad = readWorkspaceLocation("/session/A~disk/3dview/nodes/%FE", "?dock=bad&context=bad&split=3dview");
    expect(bad.nodeId).toBeNull();
    expect(bad.layout).toMatchObject({ activeBottomPanelTab: DEFAULT_LAYOUT.activeBottomPanelTab,
      activeModuleTab: DEFAULT_LAYOUT.activeModuleTab, viewportCompanion: null });
    expect(readWorkspaceLocation("/session/A~disk/absent/objects/disk", "").nodeId).toBeNull();
  });

  it("does not apply an obsolete Explorer response after navigation", () => {
    const nav = workspaceNavigation({});
    const first = readWorkspaceLocation("/session/one/3dview/objects/old", "?tab=details");
    const next = readWorkspaceLocation("/session/two/2dview/airbox/mesh", "?section=quality");
    nav.restore("one", first);
    const old = nav.getSnapshot().restore!;
    nav.restore("two", next);
    nav.finishExplorer(old.id, old);
    expect(nav.getSnapshot().restore?.nodeId).toBe("model:airbox:mesh");
    expect(nav.getSnapshot().inspector.sections).toEqual(["quality"]);
  });
});
