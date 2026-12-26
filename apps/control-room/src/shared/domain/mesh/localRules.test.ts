import { describe, expect, it } from "vitest";

import { DEFAULT_WOODPILE } from "../geometry/woodpile";
import { localRuleSummary, minimumSizeConflict } from "./localRulePreview";
import { materialPairRules } from "./materialPairRules";

import {
  editLocalMeshRule, migrateManualBoxes, readLocalMeshRules, validateLocalMeshFields,
  type LocalMeshRule,
} from "./localRules";

const rule: LocalMeshRule = {
  id: "one", name: "Rim", frame: "world", enabled: true, hmax: 1e-9, transition: 4e-9,
  target: { kind: "crossing", hit_id: "L0:R0/L1:R0", zone: "rim" },
  origin: { generation_id: "g1", element_index: 41, metric: "gamma" },
};
const authored = { kind: "LocalRule", params: rule, extra: "preserved" };
const other = { kind: "Distance", params: { Sampling: 20 } };

describe("local FEM mesh rules", () => {
  it("expands assigned material pairs without changing materials or dropping small grains", () => {
    const objects = ["a","a","b","b","c","b"].map((material_ref, i) => ({
      id: "obj" + i, role: i === 5 ? "antenna" : "magnet", material_ref,
    }));
    const params = { objects, objectId: "obj0", otherMaterial: "b", hmax: 2e-9, exclude: ["obj2"] };
    const rules = materialPairRules(params);
    expect(rules.map((r) => r.target)).toEqual(["obj0", "obj1"].map((first_id) => ({
      kind: "pair", first_id, other_id: "obj3", shared_only: true,
    })));
    const fields = rules.map((params) => ({ kind: "LocalRule", params }));
    expect(validateLocalMeshFields(fields, "obj0", objects)).toBeNull();
    expect(validateLocalMeshFields(fields, "obj0", objects.filter((o) => o.id !== "obj1"))).toContain("obj1");
    expect(materialPairRules({ ...params, exclude: [] })).toHaveLength(4);
    expect(() => materialPairRules({ ...params, exclude: ["lost"] })).toThrow(/exclusion/);
    expect(() => materialPairRules({ ...params, exclude: ["obj2","obj3"] })).toThrow(/each material/);
    expect(() => materialPairRules({ ...params, otherMaterial: "a" })).toThrow(/different/);
    expect(validateLocalMeshFields([{ kind: "LocalRule", params: {
      ...rules[0], target: { ...rules[0].target, center: [0,0,0], radius: 2e-9 },
    } }], "obj0", objects)).toContain("shared");
  });

  it("edits by ID, preserving provenance, order and foreign fields", () => {
    const fields = [authored, other, { ...authored, params: { ...rule, id: "two" } }];
    const result = editLocalMeshRule(fields, { ruleId: "two", patch: { enabled: false } });
    expect(result.fields).toEqual([
      authored, other, { ...authored, params: { ...rule, id: "two", enabled: false } },
    ]);
    const removed = editLocalMeshRule(result.fields, { ruleId: "one", remove: true });
    expect(readLocalMeshRules(removed.fields).map((item) => item.id)).toEqual(["two"]);
    expect(() => editLocalMeshRule(removed.fields, { ruleId: "one", patch: { hmax: 3e-9 } })).toThrow("no longer exists");
  });

  it("duplicates without sharing identity or losing origin", () => {
    const result = editLocalMeshRule([authored], { ruleId: "one", duplicate: true });
    const rules = readLocalMeshRules(result.fields);
    expect(rules[0]).toEqual(rule);
    expect(rules[1].id).not.toBe(rule.id);
    expect(rules[1].origin).toEqual(rule.origin);
    expect(result.activeId).toBe(rules[1].id);
  });

  it("migrates manual neutral boxes only, keeping duplicates and unrelated descriptors", () => {
    const box = { kind: "Box", source: "object_policy_manual_box", params: {
      VIn: 1e-9, VOut: 1e22, XMin: -2, XMax: 6, YMin: -1, YMax: 1, ZMin: 1, ZMax: 2,
    } };
    const finite = { ...box, params: { ...box.params, VOut: 2e-9 } };
    const result = migrateManualBoxes([box, other, box, finite]);
    const rules = readLocalMeshRules(result);
    expect(rules).toHaveLength(2);
    expect(rules[0].id).not.toBe(rules[1].id);
    expect(rules[0].target).toEqual({ kind: "box", center: [2,0,1.5], size: [8,2,1] });
    expect(result[1]).toEqual(other);
    expect(result[3]).toEqual(finite);
    expect(migrateManualBoxes(result)).toEqual(result);
  });

  it.each([
    { hmax: 0 }, { transition: -1 }, { name: "" }, { frame: "screen" },
    { target: { kind: "pair", other_id: "bars" } },
    { target: { kind: "edge", center: [0,0,0], end: [0,0,0], radius: 1 } },
    { target: { kind: "surface", center: [0,0,0], axis: [0,0,0], radius: 1 } },
    { target: { kind: "layers", layer: 0.4 } }, { target: { kind: "crossing", hit_id: "4" } },
    { target: { kind: "ball", radius: NaN, center: [0,0,0] } }, { overrides: { "L0:R0/L1:R0": 0 } },
  ])("rejects malformed or ambiguous target %j", (patch) => {
    expect(validateLocalMeshFields([{ kind: "LocalRule", params: { ...rule, ...patch } }], "bars")).toBeTruthy();
  });

  it("requires a live object or region reference, except for disabled rules", () => {
    const objects = [
      { id: "bars", regions: [{ region_id: "r1" }, { region_id: "off", enabled: false }] },
      { id: "tip" },
    ];
    const validate = (target: LocalMeshRule["target"], enabled = true) => validateLocalMeshFields([
      { kind: "LocalRule", params: { ...rule, target, enabled } },
    ], "bars", objects);
    expect(validate({ kind: "pair", other_id: "tip" })).toBeNull();
    expect(validate({ kind: "pair", other_id: "missing" })).toContain("missing");
    expect(validate({ kind: "pair", other_id: "missing" }, false)).toBeNull();
    expect(validate({ kind: "region", region_id: "r1" })).toBeNull();
    expect(validate({ kind: "region", region_id: "off" })).toContain("off");
    expect(validate({ kind: "region", region_id: "gone" })).toContain("gone");
  });

  it("detects contact changes, removed layers, crossing exceptions and missing shells", () => {
    const validate = (target: LocalMeshRule["target"], exclude: string[] = []) => validateLocalMeshFields([
      { kind: "LocalRule", params: { ...rule, target, exclude } },
    ], "bars", [{ id: "bars", geometry: { geometry_kind: "Woodpile", geometry_params: {} } }]);
    expect(validate({ kind: "layers", state: "overlap" })).toBeNull();
    expect(validate({ kind: "layers", state: "gap" })).toContain("overlap");
    expect(validate({ kind: "crossing", state: "overlap", hit_id: "L0:R0/L1:R3" })).toContain("L0:R0/L1:R3");
    expect(validate({ kind: "layers", layer: 1 })).toContain("layer");
    expect(validate({ kind: "layers" })).toContain("Rebind");
    expect(validate({ kind: "layers", state: "overlap" }, ["L0:R0/L1:R3"])).toContain("L0:R0/L1:R3");
    expect(validate({ kind: "wall" })).toContain("thickness");
    expect(validate({ kind: "wall", thickness: 2e-9 })).toBeNull();
  });

  it("rejects malformed provenance and nonadjacent crossings", () => {
    for (const patch of [
      { origin: { metric: "gamma" } },
      { target: { kind: "crossing", hit_id: "L0:R0/L2:R3" } },
      { target: { kind: "point", center: [0,0,0], radius: null } },
      { target: { kind: "layers" }, exclude: null },
    ]) {
      expect(validateLocalMeshFields([{ ...authored, params: { ...rule, ...patch } }])).toBeTruthy();
    }
  });

  it("reports selected overlaps by ID, excluding disabled rules and exception hits", () => {
    const one: LocalMeshRule = { ...rule, target: { kind: "crossing", hit_id: "L0:R0/L1:R0" } };
    const all: LocalMeshRule = { ...rule, id: "two", target: { kind: "layers" } };
    const others = [one, all, { ...all, id: "three", enabled: false }];
    expect(localRuleSummary(all, others, DEFAULT_WOODPILE)).toMatchObject({
      selected: 9, expected: 9, overlaps: [{ id: "one" }],
    });
    const filtered = { ...all, exclude: ["L0:R0/L1:R0"] };
    expect(localRuleSummary(filtered, [one, filtered], DEFAULT_WOODPILE)).toMatchObject({
      selected: 8, expected: 9, overlaps: [],
    });
    expect(minimumSizeConflict([one], 2e-9, DEFAULT_WOODPILE)).toContain(one.name);
    expect(minimumSizeConflict([{ ...one, enabled: false }], 2e-9, DEFAULT_WOODPILE)).toBeNull();
  });

  it("computes a volume proxy only in the selected coordinates", () => {
    const box: LocalMeshRule = { ...rule, target: { kind: "box", center: [0,0,0], size: [4e-9,4e-9,4e-9] } };
    const sphere: LocalMeshRule = { ...rule, id: "two", target: { kind: "ball", center: [2e-9,0,0], radius: 1e-9 } };
    const summary = localRuleSummary(box, [box, sphere, { ...sphere, id: "three", frame: "object" }], null);
    expect(summary.overlaps.map((r) => r.id)).toEqual(["two"]);
    expect(summary.volumeUnits).toBeCloseTo(64);
  });

  it("keeps all-layer selectors with exclusions and overrides", () => {
    const params = {
      ...rule, target: { kind: "layers" }, exclude: ["L0:R0/L1:R1"], overrides: { "L0:R0/L1:R0": 4e-9 },
    };
    expect(validateLocalMeshFields([{ kind: "LocalRule", params }])).toBeNull();
  });
});
