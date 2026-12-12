import { test } from "node:test";
import assert from "node:assert/strict";
import { rememberLoginRoute, takeLoginRoute, readRoute, routeSearch, resolveCampaignList, resolveStudyLocation } from "../src/model/portalRoutes.ts";

test("all primary sections, old run links and draft modes survive reload", () => {
  for (const view of ["solver_headless", "ui", "suites", "schedules", "environments", "matrix", "wizard"] as const) {
    assert.deepEqual(readRoute(routeSearch({ view })), { view });
  }
  assert.deepEqual(readRoute("?view=runs"), { view: "queue", run: null });
  assert.deepEqual(readRoute("?run=a%2Bb%2Fc&scenario=stale&version=v1"), { view: "queue", run: "a+b/c" });
  assert.deepEqual(readRoute("?view=draft&scope=interface_and_solver"), { view: "draft", scope: "interface_and_solver" });
  assert.deepEqual(readRoute("?view=invalid"), { view: "solver_headless" });
  assert.equal(routeSearch({ view: "queue", run: null }, "?scenario=stale&version=one&campaign=two&keep=test"), "?keep=test&view=queue");
});

test("studio URLs retain the exact version, campaign, node, comparison and file name", () => {
  for (const focus of [
    { kind: "file", path: "variants/β + 2.py" }, { kind: "dag", nodeId: "n?1" },
    { kind: "results", subView: "convergence" }, { kind: "criteria" }, { kind: "oracle" },
    { kind: "script_fdm" }, { kind: "script_fem" },
  ] as const) {
    const tab = focus.kind === "dag" || focus.kind === "results" ? focus.kind : "definition";
    const scenario = "example", version = "example@v2", campaign = "cmp-1";
    const route = readRoute(routeSearch({ view: "scenario", scenario, version, campaign, tab, focus }));
    assert.equal(route.view, "scenario");
    if (route.view !== "scenario") throw new Error();
    assert.equal(route.scenario, scenario);
    assert.equal(route.version, version);
    assert.equal(route.campaign, campaign);
    assert.deepEqual(resolveStudyLocation(route, true, true, ["variants/β + 2.py"]), { tab, focus });
  }
});

test("an older shared campaign is resolved by ID without substituting a newer or foreign campaign", async () => {
  const page = [{ campaign_id: "new", scenario_id: "s", version_id: "v" }];
  const item = { ...page[0]!, campaign_id: "old" };
  const lookup = async (id: string) => {
    assert.equal(id, "old");
    return item;
  };
  assert.deepEqual(await resolveCampaignList(page, "s", "v", "old", lookup), [item, ...page]);
  assert.deepEqual(await resolveCampaignList(page, "s", "v", "new", lookup), page);
  await assert.rejects(resolveCampaignList(page, "s", "other", "old", lookup));
  await assert.rejects(resolveCampaignList(page, "wrong", "v", "old", lookup));
  await assert.rejects(resolveCampaignList(page, "s", "v", "old", async () => page[0]!));
  assert.deepEqual(page.map(c => c.campaign_id), ["new"]);
});

test("foreign tabs and missing files use a valid view for the selected mode", () => {
  const resolve = (query: string, physical = false) => {
    const route = readRoute("?scenario=case&" + query);
    if (route.view !== "scenario") throw new Error();
    return resolveStudyLocation(route, physical, physical, ["scenario.py"]);
  };
  assert.deepEqual(resolve("tab=variants"), { tab: "overview", focus: { kind: "overview" } });
  assert.deepEqual(resolve("tab=oracle"), { tab: "overview", focus: { kind: "overview" } });
  assert.deepEqual(resolve("tab=definition&focus=oracle"), { tab: "definition", focus: { kind: "script_base" } });
  assert.deepEqual(resolve("tab=history&focus=oracle", true), { tab: "history", focus: { kind: "history" } });
  assert.deepEqual(resolve("tab=definition&file=../bad&focus=file", true), { tab: "definition", focus: { kind: "source_mx3" } });
  assert.deepEqual(resolve("tab=criteria", true), { tab: "definition", focus: { kind: "criteria" } });
});

test("sign-in retains only portal parameters, consumes them once and respects an explicit destination", () => {
  const values = new Map<string, string>();
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value); },
    removeItem: (key: string) => { values.delete(key); },
  };
  const expected = "?scenario=case&version=case%40v2&tab=criteria";
  const query = expected + "&code=secret&redirect=https://external.invalid";
  rememberLoginRoute(query, storage, 100);
  assert.equal(values.size, 1);
  assert.ok(!JSON.stringify([...values]).includes("secret"));
  assert.equal(takeLoginRoute("", storage, 200), expected);
  assert.equal(takeLoginRoute("", storage, 201), "");
  for (const [current, time] of [["?view=ui", 200], ["", 0], ["", 600_101]] as const) {
    rememberLoginRoute(query, storage, 100);
    assert.equal(takeLoginRoute(current, storage, time), "");
    assert.equal(values.size, 0);
  }
  for (const raw of ["invalid", "null", JSON.stringify({ at: 100, search: "//external.invalid" })]) {
    rememberLoginRoute(query, storage, 100);
    values.set([...values.keys()][0]!, raw);
    assert.equal(takeLoginRoute("", storage, 200), "");
    assert.equal(values.size, 0);
  }
  rememberLoginRoute("?view=matrix", storage);
  rememberLoginRoute("", storage);
  assert.equal(values.size, 0);
});
