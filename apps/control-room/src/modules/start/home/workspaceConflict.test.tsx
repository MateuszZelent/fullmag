// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { IndexedLocations } from "../sections/IndexedLocations";
import type { WorkspaceItemsController } from "../model/useWorkspaceItems";
import { UnsavedDrafts } from "./UnsavedDrafts";

const hooks = vi.hoisted(() => ({ roots: vi.fn(), drafts: vi.fn() }));
vi.mock("../model/useWorkspaceRoots", () => ({ useWorkspaceRoots: hooks.roots }));
vi.mock("../model/useWorkspaceDrafts", () => ({ useWorkspaceDrafts: hooks.drafts }));

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
});
afterEach(() => vi.unstubAllGlobals());

function button(label: string) {
  const match = Array.from(document.querySelectorAll("button")).find(el =>
    el.textContent.trim() === label || el.getAttribute("aria-label") === label);
  if (!match) throw new Error("Missing " + label);
  return match;
}

it("preserves local folder edits and requires review before saving against the newer revision", async () => {
  const folder = (path: string) => ({ path, enabled: true, recursive: true, kinds: ["project"] });
  const save = vi.fn(async () => null);
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  const render = (revision: string, paths: string[]) => act(async () => {
    hooks.roots.mockReturnValue({ state: { kind: "ready", roots: paths.map(folder), revision }, save });
    root.render(<IndexedLocations workspace={{ scanning: false } as WorkspaceItemsController} />);
  });
  try {
    await render("one", ["/x"]);
    const control = Array.from(document.querySelectorAll("label")).find(el => el.textContent.includes("Subfolders"));
    await act(async () => control?.click());
    expect(button("Save locations").disabled).toBe(false);
    await render("two", ["/x", "/y"]);
    expect(button("Save locations").disabled).toBe(true);
    expect(container.textContent).toContain("Added /y");
    await act(async () => button("Combine changes").click());
    expect(save).not.toHaveBeenCalled();
    await act(async () => button("Save locations").click());
    expect(save).toHaveBeenCalledWith([{ ...folder("/x"), recursive: false }, folder("/y")], "two");
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});

it("blocks a pending discard when another tab removes the last draft", async () => {
  const discard = vi.fn();
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  const render = (drafts: unknown[]) => act(async () => {
    hooks.drafts.mockReturnValue({ drafts, error: null, discard });
    root.render(<UnsavedDrafts sessionsKey="same" onRestored={vi.fn()} />);
  });
  try {
    await render([{ id: "one", name: "Example", object_count: 1, updated_at: "2026-01-01T00:00:00Z" }]);
    await act(async () => button("Discard Example").click());
    await render([]);
    expect(document.body.textContent).toContain("opened or discarded elsewhere");
    expect(button("Discard changes").disabled).toBe(true);
    await act(async () => button("Discard changes").click());
    expect(discard).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});
