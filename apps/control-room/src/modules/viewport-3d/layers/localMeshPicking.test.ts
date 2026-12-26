import { Group, Mesh, Vector3 } from "three";
import { describe, expect, it } from "vitest";
import type { Viewport3DPrimitiveObject } from "../viewport3dPrimitiveModel";
import type { LocalMeshRule } from "@/shared/domain/mesh/localRules";
import { bindLocalMeshEvents, crossingMarkerEdit, localGeometry, selectedSurface } from "./localMeshPicking";
import type { WoodpileCrossing } from "./woodpilePreview";

describe("Local mesh editing in an overlapping scene", () => {
  it("releases pointer and Escape handlers when tools are switched or unmounted", () => {
    const canvas = new EventTarget() as HTMLCanvasElement;
    const keys = new EventTarget() as Window;
    const events: string[] = [];
    const key = () => Object.assign(new Event("keydown"), { key: "Escape" });
    const attach = () => bindLocalMeshEvents(canvas, keys, () => events.push("down"),
      () => events.push("move"), event => events.push(event?.type ?? "cancel"));
    const stop = attach();
    canvas.dispatchEvent(new Event("pointerdown"));
    keys.dispatchEvent(key());
    stop();
    keys.dispatchEvent(key());
    canvas.dispatchEvent(new Event("pointermove"));
    expect(events).toEqual(["down", "cancel", "cancel"]);
    const stopAgain = attach();
    keys.dispatchEvent(key());
    canvas.dispatchEvent(new Event("pointerup"));
    stopAgain();
    expect(events.slice(3)).toEqual(["cancel", "pointerup", "cancel"]);
  });

  it("uses the same translated and rotated pose for the preview and rule markers", () => {
    const primitive = {
      kind: "composite", translation: [30e-9, -5e-9, 0],
      rawGeometry: { geometry_kind: "Woodpile" },
    } as Viewport3DPrimitiveObject;
    const mark = new Vector3(10e-9, 0, 0);
    expect(mark.clone().applyMatrix4(localGeometry(primitive).matrix).x * 1e9).toBeCloseTo(40);
    const rotated = localGeometry({ ...primitive, transform: {
      translation: [30e-9, -5e-9, 0], rotation: [0, 0, Math.PI / 2],
    } });
    const center = mark.applyMatrix4(rotated.matrix).multiplyScalar(1e9);
    expect(center.x).toBeCloseTo(30);
    expect(center.y).toBeCloseTo(5);
  });

  it("selects only the front or back hit on the edited object, skipping hidden ancestors", () => {
    const surface = (id: string, shown = true) => {
      const group = new Group();
      group.visible = shown;
      group.userData.meshRuleSurfaceOwner = id;
      const object = new Mesh();
      object.userData.viewportMeshPartSurface = true;
      group.add(object);
      return { object };
    };
    const air = { object: new Mesh() };
    air.object.userData.viewportAirboxMeshPartSurface = true;
    const gizmo = { object: new Mesh() };
    gizmo.object.userData = { objectId: "a", gizmo: "transform" };
    const preview = { object: new Mesh() };
    preview.object.userData.meshRuleSurfaceOwner = "a";
    const first = surface("a"), last = surface("a");
    const hits = [air, surface("b"), gizmo, surface("a",false), first, last, surface("b")];
    expect(selectedSurface(hits, "a", false)).toBe(first);
    expect(selectedSurface(hits, "a", true)).toBe(last);
    expect(selectedSurface(hits, "c", false)).toBeUndefined();
    expect(selectedSurface([preview], "a", false)).toBe(preview);
    expect(selectedSurface(hits, "a", false, true)).toBeUndefined();
  });
});

describe("Woodpile crossing marker actions", () => {
  const hit: WoodpileCrossing = {
    id: "L0:R1/L1:R1", layer: 0, state: "overlap", center: [0, 0, 0], width: 20e-9,
  };
  const group: LocalMeshRule = {
    id: "joints", name: "Joints", enabled: true, hmax: 2e-9, transition: 6e-9, frame: "object",
    target: { kind: "layers", layer: 0, state: "overlap" },
  };

  it("never turns Alt-click into a new refinement outside an active layer pair", () => {
    const invalid: (LocalMeshRule | null)[] = [
      null, { ...group, enabled: false }, { ...group, target: { kind: "crossing", hit_id: hit.id } },
      { ...group, target: { kind: "layers", layer: 1 } }, { ...group, target: { kind: "layers", state: "gap" } },
    ];
    for (const rule of invalid) expect(crossingMarkerEdit(rule, hit, "exclude")).toBeNull();
    expect(crossingMarkerEdit(null, hit, "one")?.target).toMatchObject({ kind: "crossing", hit_id: hit.id });
    expect(crossingMarkerEdit(null, hit, "all")?.target).toMatchObject({ kind: "layers", layer: 0 });
  });

  it("toggles the matching exception and preserves all other overrides and the original rule", () => {
    const other = "L0:R0/L1:R0";
    const overrides = { [hit.id]: 1e-9, [other]: 1.5e-9 };
    const excluded = crossingMarkerEdit({ ...group, overrides }, hit, "exclude");
    expect(excluded).toEqual({ ruleId: group.id, patch: { exclude: [hit.id], overrides: { [other]: 1.5e-9 } } });
    expect(overrides[hit.id]).toBe(1e-9);
    const allLayers: LocalMeshRule = { ...group, ...excluded?.patch, target: { kind: "layers" } };
    expect(crossingMarkerEdit(allLayers, hit, "exclude")?.patch?.exclude).toEqual([]);
  });
});
