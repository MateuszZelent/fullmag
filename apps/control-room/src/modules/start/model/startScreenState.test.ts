import { afterEach, describe, expect, it, vi } from "vitest";

import { homeView } from "@/kernel/layout/homeView";

import { startScreenStore, type StartScreenHost } from "./startScreenState";

function fakeHost(): StartScreenHost {
  return {
    createProblemDisabledReason: null,
    disabledReason: () => null,
    execute: async () => ({ status: "completed" }),
    isEnabled: () => true,
  };
}

afterEach(() => {
  homeView.resetForTests();
  startScreenStore.resetForTests();
});

describe("startScreenStore", () => {
  it("preserves the canonical /home/<section> route across StartScreen unmount/remount while clearing transient selections", () => {
    const detach = startScreenStore.attach(fakeHost());
    startScreenStore.setSection("learn");
    startScreenStore.setSelectedProject("p1");

    detach();

    expect(startScreenStore.getSnapshot()).toEqual({
      host: null,
      section: "learn",
      selectedProjectId: null,
      selectedScriptId: null,
      selectedResultId: null,
      openScriptNonce: 0,
      selectedTemplateId: null,
      selectedTemplateSolver: null,
      searchFocusNonce: 0,
      rebuildNonce: 0,
      focusListNonce: 0,
      docsRequest: null,
      selectionAction: null,
    });
    expect(homeView.getSection()).toBe("learn");
  });

  it("stays synchronized when homeView.setSection is updated by URL routing", () => {
    homeView.setSection("microlab");
    expect(startScreenStore.getSnapshot().section).toBe("microlab");

    homeView.setSection("templates");
    expect(startScreenStore.getSnapshot().section).toBe("templates");
  });

  it("does not let a stale detach undo a newer attach", () => {
    const first = fakeHost();
    const second = fakeHost();
    const detachFirst = startScreenStore.attach(first);
    startScreenStore.attach(second);

    detachFirst();

    expect(startScreenStore.getSnapshot().host).toBe(second);
  });

  it("notifies only on change and keeps the snapshot identity otherwise", () => {
    const listener = vi.fn();
    startScreenStore.subscribe(listener);
    const before = startScreenStore.getSnapshot();

    startScreenStore.setSection("home");
    expect(listener).not.toHaveBeenCalled();
    expect(startScreenStore.getSnapshot()).toBe(before);

    startScreenStore.setSection("import");
    expect(listener).toHaveBeenCalledOnce();
  });

  it("keeps one selected item: a project and a script exclude each other", () => {
    startScreenStore.setSelectedProject("p1");
    startScreenStore.setSelectedScript(7);
    expect(startScreenStore.getSnapshot()).toMatchObject({
      selectedProjectId: null,
      selectedScriptId: 7,
    });

    startScreenStore.setSelectedProject("p2");
    expect(startScreenStore.getSnapshot()).toMatchObject({
      selectedProjectId: "p2",
      selectedScriptId: null,
    });

    // Clearing one kind does not clear the other.
    startScreenStore.setSelectedScript(9);
    startScreenStore.setSelectedProject(null);
    expect(startScreenStore.getSnapshot().selectedScriptId).toBe(9);
  });

  it("lets a result folder join the one-selection rule, and a script id be a string", () => {
    startScreenStore.setSelectedScript("script-abc");
    expect(startScreenStore.getSnapshot().selectedScriptId).toBe("script-abc");

    startScreenStore.setSelectedResult("res-1");
    expect(startScreenStore.getSnapshot()).toMatchObject({
      selectedProjectId: null,
      selectedScriptId: null,
      selectedResultId: "res-1",
    });

    startScreenStore.setSelectedProject("p1");
    expect(startScreenStore.getSnapshot()).toMatchObject({
      selectedProjectId: "p1",
      selectedResultId: null,
    });

    startScreenStore.setSelectedResult("res-2");
    startScreenStore.setSelectedScript(3);
    expect(startScreenStore.getSnapshot()).toMatchObject({
      selectedScriptId: 3,
      selectedResultId: null,
    });

    // Clearing one kind does not clear the others.
    startScreenStore.setSelectedResult("res-3");
    startScreenStore.setSelectedProject(null);
    expect(startScreenStore.getSnapshot().selectedResultId).toBe("res-3");
  });

  it("makes every open-script request distinct", () => {
    startScreenStore.requestOpenScript();
    startScreenStore.requestOpenScript();
    expect(startScreenStore.getSnapshot().openScriptNonce).toBe(2);
  });

  it("opens the Docs section at the requested page when homeView.openDocs is called", () => {
    homeView.openDocs("physics/interactions/exchange/index.html");
    expect(homeView.isOpen()).toBe(true);
    expect(homeView.getDocPage()).toBe("physics/interactions/exchange/index.html");
    expect(startScreenStore.getSnapshot()).toMatchObject({
      section: "docs",
      docsRequest: {
        seq: 1,
        page: "physics/interactions/exchange/index.html",
      },
    });
  });

  it("renders Home on the server", () => {
    startScreenStore.attach(fakeHost());
    startScreenStore.setSection("about");

    expect(startScreenStore.getServerSnapshot()).toEqual({
      host: null,
      section: "home",
      selectedProjectId: null,
      selectedScriptId: null,
      selectedResultId: null,
      openScriptNonce: 0,
      selectedTemplateId: null,
      selectedTemplateSolver: null,
      searchFocusNonce: 0,
      rebuildNonce: 0,
      focusListNonce: 0,
      docsRequest: null,
      selectionAction: null,
    });
  });
});
