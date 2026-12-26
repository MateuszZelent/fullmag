import { describe, expect, it, vi } from "vitest";
import { defaultCadTarget } from "@/shared/domain/mesh/cadSelection";
import { EventBus } from "./EventBus";
import { observeCadPreview, publishCadPreview } from "./cadPreview";
import type { CadPreview, KernelEventMap } from "./eventTypes";

describe("session-scoped CAD preview", () => {
  const preview: CadPreview = {
    objectId: "magnet", ruleId: "rim", action: "exclude", ramp: 3e-9,
    catalog: { revision: 3, entities: [], positions: new Float64Array() },
    target: defaultCadTarget(2e-9), selected: new Set(["E1"]),
  };

  it("restores the latest selection on 3D remount and stops answering when the Inspector closes", () => {
    const bus = new EventBus<KernelEventMap>();
    const first = vi.fn();
    const leave = observeCadPreview(bus, "A", first);
    const end = publishCadPreview(bus, "A", preview);
    expect(first).toHaveBeenLastCalledWith({ session: "A", preview });
    leave();
    first.mockClear();
    end();
    const latest = { ...preview, selected: new Set(["E2"]) };
    const close = publishCadPreview(bus, "A", latest);
    const restored = vi.fn();
    const leaveAgain = observeCadPreview(bus, "A", restored);
    expect(restored).toHaveBeenLastCalledWith({ session: "A", preview: latest });
    expect(restored.mock.calls.at(-1)?.[0].preview.catalog).toBe(preview.catalog);
    expect(first).not.toHaveBeenCalled();
    close();
    expect(restored).toHaveBeenLastCalledWith({ session: "A", preview: null });
    leaveAgain();
    const empty = vi.fn();
    const finish = observeCadPreview(bus, "A", empty);
    expect(empty).toHaveBeenCalledExactlyOnceWith({ session: "A", preview: null });
    finish();
  });

  it("ignores another session's requests, updates and cleanup even when revisions match", () => {
    const bus = new EventBus<KernelEventMap>();
    const render = vi.fn();
    const close = publishCadPreview(bus, "A", preview);
    const finish = observeCadPreview(bus, "B", render);
    expect(render).toHaveBeenCalledExactlyOnceWith({ session: "B", preview: null });
    render.mockClear();
    bus.emit("mesh:cad-preview-requested", { session: "A" });
    close();
    expect(render).not.toHaveBeenCalled();
    finish();
  });
});
