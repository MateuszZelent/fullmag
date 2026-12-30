import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { useRecentIndex, type RecentIndexController } from "./useRecentIndex";

const host = vi.hoisted(() => ({
  readRecentIndex: vi.fn(), pinRecentProject: vi.fn(), rebuildRecentIndex: vi.fn(),
  forgetRecentProject: vi.fn(), blocked: false,
}));
vi.mock("./recentIndexHost", () => host);
vi.mock("@/kernel/runtime/useRuntimeContext", () => ({ useOptionalRuntimeContext: () => ({}) }));
vi.mock("@/kernel/runtime/runtimeContext", () => ({ canUseLocalDesktopFs: () => !host.blocked }));

it("ignores delayed rebuild delivery after a pin and a read from a previous desktop context", async () => {
  const dom = installSimulationPreparationTestDom();
  const root = createRoot(document.createElement("div"));
  let index!: RecentIndexController;
  function Probe() { index = useRecentIndex(); return null; }
  const old = { kind: "ready", index: { entries: [{ pinned: false }] } };
  const saved = { kind: "ready", index: { entries: [{ pinned: true }] } };
  const rebuild = Promise.withResolvers<unknown>();
  const pending = Promise.withResolvers<unknown>();
  host.readRecentIndex.mockResolvedValueOnce(old).mockReturnValueOnce(pending.promise);
  host.rebuildRecentIndex.mockReturnValueOnce(rebuild.promise);
  host.pinRecentProject.mockResolvedValueOnce(saved);
  try {
    await act(async () => root.render(<Probe />));
    await act(async () => { void index.rebuild(); });
    await act(async () => index.pin("x", true));
    await act(async () => rebuild.resolve(old));
    expect(index.state).toEqual(saved);
    expect(index.rebuilding).toBe(false);
    await act(async () => { void index.refresh(); });
    host.blocked = true;
    await act(async () => root.render(<Probe />));
    await act(async () => pending.resolve(old));
    expect(index.state.kind).toBe("unavailable");
    host.blocked = false;
    host.readRecentIndex.mockResolvedValueOnce(saved);
    await act(async () => root.render(<Probe />));
    expect(index.state).toEqual(saved);
    expect(index.rebuilding).toBe(false);
  } finally {
    await act(async () => root.unmount());
    dom.restore();
  }
});
