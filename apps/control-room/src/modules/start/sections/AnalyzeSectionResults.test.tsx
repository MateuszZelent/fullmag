// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import { KernelContext } from "@/kernel/KernelContext";
import type { KernelApi } from "@/kernel/types";

import { apiItem } from "../model/__fixtures__/workspaceApi";
import { useWorkspaceItems, type WorkspaceItemsController } from "../model/useWorkspaceItems";
import type { ApiWorkspaceItem } from "../model/workspaceApiTypes";
import { AnalyzeResults } from "./AnalyzeSectionResults";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("../model/useWorkspaceItems", () => ({ useWorkspaceItems: vi.fn() }));
vi.mock("./AnalyzeSection.usePreview", () => ({
  useAnalyzePreview: () => ({ status: "ready", data: { table: null } }),
}));

function list(items: readonly ApiWorkspaceItem[]) {
  return {
    state: { kind: "ready", list: { items, outcome: { state: "ready" }, skipped: 0 } },
    thumbnailUrl: vi.fn(),
    refresh: vi.fn(),
  } as unknown as WorkspaceItemsController;
}

async function mount() {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  const onOpen = vi.fn();
  await act(async () => root.render(
    <KernelContext value={{} as KernelApi}>
      <AnalyzeResults onOpen={onOpen} onPickSource={vi.fn()} />
    </KernelContext>,
  ));
  return { host, onOpen, unmount: async () => { await act(async () => root.unmount()); host.remove(); } };
}

describe("Analyze Studio result index", () => {
  afterEach(() => { vi.clearAllMocks(); });

  it("requests only results so newer scripts and projects cannot crowd the result out of the list", async () => {
    const saved = apiItem({ id: "run", kind: "result", name: "Run after 500 scripts" });
    vi.mocked(useWorkspaceItems).mockImplementation((query) => list(query?.kind === "result" ? [saved] : []));
    const { host, unmount } = await mount();
    try {
      expect(useWorkspaceItems).toHaveBeenCalledWith(expect.objectContaining({ kind: "result", sort: "last_used", limit: 500 }));
      expect(host.querySelector('[data-result-id="run"]')).toBeTruthy();
      expect(host.textContent).toContain("1 indexed result");
    } finally {
      await unmount();
    }
  });

  it("labels the capped result window and lets the user open a matching result outside it", async () => {
    const window = Array.from({ length: 500 }, (_, index) => apiItem({ id: "r-" + index, kind: "result" }));
    const saved = apiItem({ id: "outside", kind: "result", name: "Older sweep" });
    vi.mocked(useWorkspaceItems).mockImplementation((query) => list(query?.search === "Older" ? [saved] : window));
    const { host, unmount, onOpen } = await mount();
    try {
      expect(host.textContent).toContain("first 500");
      await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="Find result"]')!.click());
      const search = document.querySelector<HTMLInputElement>('[aria-label="Search indexed results"]')!;
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(search, "Older");
        search.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => search.form!.requestSubmit());
      expect(useWorkspaceItems).toHaveBeenCalledWith(expect.objectContaining({ kind: "result", search: "Older" }));
      await act(async () => document.querySelector<HTMLButtonElement>('[role="dialog"] [data-result-id="outside"]')!.click());
      await act(async () => host.querySelector<HTMLButtonElement>('[data-action="open-indexed-result"]')!.click());
      expect(onOpen).toHaveBeenCalledWith(saved, undefined);
    } finally {
      await unmount();
    }
  });
});
