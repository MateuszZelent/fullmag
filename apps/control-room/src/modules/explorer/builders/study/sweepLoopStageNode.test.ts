import { describe, expect, it } from "vitest";

import { readStudyStageSource } from "@/shared/domain/study/studyStageSource";
import {
  buildStudyPipelineStageMergePatch,
  buildStudyPipelineSweepMergePatch,
} from "@/modules/inspector/panels/StudyStageAuthoringModel";
import { createPipelineStudyStageDrafts } from "@/modules/inspector/panels/studyPipelineStageDrafts";

import { selectionRefFromNode } from "../../explorerSelection";
import type { ExplorerNode } from "../../explorerTypes";
import { modelTreeSnapshotFromScene } from "../sceneModelTreeAdapter";
import { buildStudyNodes } from "./studyExplorerNodes";
import { buildSweepLoopStageNode } from "./sweepLoopStageNode";

const MU0 = 4 * Math.PI * 1e-7;
const apm = (mT: number) => (mT * 1e-3) / MU0;

function makeLinspaceValues(start: number, stop: number, count: number): number[] {
  if (count <= 1) return [start];
  const out: number[] = [];
  for (let i = 0; i < count; i += 1) {
    out.push(
      i === 0
        ? start
        : i === count - 1
          ? stop
          : start + ((stop - start) * i) / (count - 1),
    );
  }
  return out;
}

function makeSymmetricLoopValues(peak: number, pointsPerBranch: number): number[] {
  const denom = pointsPerBranch - 1;
  const out: number[] = [];
  for (let i = 0; i < pointsPerBranch; i += 1) {
    out.push(
      i === 0
        ? peak
        : i === pointsPerBranch - 1
          ? -peak
          : peak * (1 - (2 * i) / denom),
    );
  }
  for (let i = 1; i < pointsPerBranch; i += 1) {
    out.push(
      i === pointsPerBranch - 1
        ? peak
        : peak * ((2 * i) / denom - 1),
    );
  }
  return out;
}

describe("study_pipeline.v3 sweep loop Explorer tree and merge patches", () => {
  it("recursively builds Loop (B_x, 31 pts) -> [Set Field, Relax 1, Eigenmodes 1] with loopRailDepth=1", () => {
    const startSi = apm(300);
    const stopSi = apm(-300);
    const scene = {
      study: {
        study_pipeline: {
          version: "study_pipeline.v3",
          nodes: [
            {
              node_kind: "sweep",
              id: "sweep_bx",
              label: "Loop (B_x, 31 pts)",
              enabled: true,
              axes: [
                {
                  name: "B_x",
                  target_path: "interactions.zeeman.field_a_per_m[0]",
                  generator: {
                    kind: "linspace",
                    start_si: startSi,
                    stop_si: stopSi,
                    count: 31,
                  },
                  si_unit: "A/m",
                  display_unit: "mT",
                  values_si: makeLinspaceValues(startSi, stopSi, 31),
                },
              ],
              combinator: "product",
              state_policy: {
                kind: "pipelined_continuation",
                carry_ports: [
                  {
                    from_stage_id: "relax_1",
                    from_port: "final_state",
                    to_stage_id: "relax_1",
                    to_port: "initial_state",
                  },
                ],
                sequential_prefix_until_stage_id: "relax_1",
              },
              invalidation_scope: "equilibrium_fixed_mesh",
              field_retention: {
                policy: "top_modes",
                top_k: 6,
                store_equilibrium_m: true,
              },
              children: [
                {
                  node_kind: "primitive",
                  id: "set_field_1",
                  label: "Set Field",
                  enabled: true,
                  stage_kind: "set_field",
                  payload: {
                    h_ext_a_per_m_expr: ["$sw.B_x", 0, 0],
                  },
                },
                {
                  node_kind: "primitive",
                  id: "relax_1",
                  label: "Relax 1",
                  enabled: true,
                  stage_kind: "relax",
                  payload: { torque_tolerance_apm: 1e-4 },
                },
                {
                  node_kind: "primitive",
                  id: "eigen_1",
                  label: "Eigenmodes 1",
                  enabled: true,
                  stage_kind: "eigenmodes",
                  payload: { count: 12 },
                },
              ],
            },
          ],
        },
      },
    };

    const snapshot = modelTreeSnapshotFromScene(scene);
    const studyRoot = buildStudyNodes(snapshot.study);
    const stagesNode = studyRoot.children?.find((c) => c.kind === "study.stages");
    expect(stagesNode).toBeDefined();
    expect(stagesNode?.children).toHaveLength(1);

    const loopNode = stagesNode!.children![0]!;
    expect(loopNode.kind).toBe("study.stage.sweep_loop");
    expect(loopNode.label).toBe("Loop (B_x, 31 pts)");
    expect(loopNode.badge).toBe("Pipelined · 31");
    expect(loopNode.sweepLoopId).toBe("sweep_bx");
    expect(loopNode.sweepCaseCount).toBe(31);
    expect(loopNode.loopRailDepth).toBe(1);

    const children = loopNode.children ?? [];
    expect(children.map((c) => c.label)).toEqual([
      "Set Field",
      "Relax 1",
      "Eigenmodes 1",
    ]);
    expect(children.map((c) => c.kind)).toEqual([
      "study.stage.set_field",
      "study.stage.relax",
      "study.stage.eigenmodes",
    ]);
    for (const child of children) {
      expect(child.parentId).toBe(loopNode.id);
      expect(child.loopRailDepth).toBe(1);
    }

    const selectionRef = selectionRefFromNode(loopNode);
    expect(selectionRef).toMatchObject({
      type: "study-stage",
      kind: "study.stage.sweep_loop",
      stageId: "sweep_bx",
      nodeId: loopNode.id,
    });

    const setFieldRef = selectionRefFromNode(children[0]!);
    expect(setFieldRef).toMatchObject({
      type: "study-stage",
      kind: "study.stage.set_field",
      stageId: "set_field_1",
    });
  });

  it("builds nested Outer Angle Loop -> Inner Field Loop -> [Set Field, Relax, Eigenmodes] with loopRailDepth 1 and 2", () => {
    const thetaVals = makeLinspaceValues(0, Math.PI / 2, 5);
    const fieldVals = makeLinspaceValues(apm(10), apm(300), 11);
    const scene = {
      study: {
        study_pipeline: {
          version: "study_pipeline.v3",
          nodes: [
            {
              node_kind: "sweep",
              id: "outer_angle",
              label: "Outer Angle Loop",
              enabled: true,
              axes: [
                {
                  name: "theta",
                  target_path: "interactions.zeeman.theta_rad",
                  generator: {
                    kind: "linspace",
                    start_si: 0,
                    stop_si: Math.PI / 2,
                    count: 5,
                  },
                  si_unit: "rad",
                  display_unit: "deg",
                  values_si: thetaVals,
                },
              ],
              combinator: "product",
              state_policy: {
                kind: "independent",
                seed: { kind: "authored_initial_state" },
              },
              field_retention: { policy: "all", store_equilibrium_m: true },
              children: [
                {
                  node_kind: "sweep",
                  id: "inner_field",
                  label: "Inner Field Loop",
                  enabled: true,
                  axes: [
                    {
                      name: "B_mag",
                      target_path: "interactions.zeeman.field_a_per_m[0]",
                      generator: {
                        kind: "linspace",
                        start_si: apm(10),
                        stop_si: apm(300),
                        count: 11,
                      },
                      si_unit: "A/m",
                      display_unit: "mT",
                      values_si: fieldVals,
                    },
                  ],
                  combinator: "product",
                  state_policy: {
                    kind: "continuation",
                    carry_ports: [],
                  },
                  field_retention: {
                    policy: "spectrum_only",
                    store_equilibrium_m: true,
                  },
                  children: [
                    {
                      node_kind: "primitive",
                      id: "inner_set_field",
                      label: "Set Field",
                      enabled: true,
                      stage_kind: "set_field",
                      payload: {
                        h_ext_spherical_si_expr: {
                          magnitude_a_per_m: "$sw.B_mag",
                          theta_rad: "$sw.theta",
                          phi_rad: 0,
                        },
                      },
                    },
                    {
                      node_kind: "primitive",
                      id: "inner_relax",
                      label: "Relax",
                      enabled: true,
                      stage_kind: "relax",
                      payload: { torque_tolerance_apm: 1e-4 },
                    },
                    {
                      node_kind: "primitive",
                      id: "inner_eigen",
                      label: "Eigenmodes",
                      enabled: true,
                      stage_kind: "eigenmodes",
                      payload: { count: 8 },
                    },
                  ],
                },
              ],
            },
          ],
        },
      },
    };

    const snapshot = modelTreeSnapshotFromScene(scene);
    const studyRoot = buildStudyNodes(snapshot.study);
    const stagesNode = studyRoot.children?.find((c) => c.kind === "study.stages");
    const outerLoop = stagesNode!.children![0]!;

    expect(outerLoop.kind).toBe("study.stage.sweep_loop");
    expect(outerLoop.label).toBe("Outer Angle Loop");
    expect(outerLoop.loopRailDepth).toBe(1);
    expect(outerLoop.sweepCaseCount).toBe(55);
    expect(outerLoop.badge).toBe("Parallel · 55");

    const innerLoop = outerLoop.children![0]!;
    expect(innerLoop.kind).toBe("study.stage.sweep_loop");
    expect(innerLoop.label).toBe("Inner Field Loop");
    expect(innerLoop.parentId).toBe(outerLoop.id);
    expect(innerLoop.loopRailDepth).toBe(2);
    expect(innerLoop.sweepCaseCount).toBe(11);
    expect(innerLoop.badge).toBe("Continuation · 11");

    expect(innerLoop.children?.map((c) => c.label)).toEqual([
      "Set Field",
      "Relax",
      "Eigenmodes",
    ]);
    for (const leaf of innerLoop.children ?? []) {
      expect(leaf.parentId).toBe(innerLoop.id);
      expect(leaf.loopRailDepth).toBe(2);
    }
  });

  it("computes Parallel/Continuation/Pipelined badges, zip vs product counts, symmetric_loop length, and disabled suffix", () => {
    const symValues = makeSymmetricLoopValues(apm(200), 11); // 2 * 11 - 1 = 21 pts
    const source = readStudyStageSource({
      study_pipeline: {
        version: "study_pipeline.v3",
        nodes: [
          {
            node_kind: "sweep",
            id: "zip_sweep",
            label: "",
            enabled: false,
            axes: [
              {
                name: "B_x",
                target_path: "interactions.zeeman.field_a_per_m[0]",
                generator: {
                  kind: "symmetric_loop",
                  peak_si: apm(200),
                  points_per_branch: 11,
                },
                si_unit: "A/m",
                display_unit: "mT",
                values_si: symValues,
              },
              {
                name: "B_y",
                target_path: "interactions.zeeman.field_a_per_m[1]",
                generator: {
                  kind: "explicit_list",
                  values_si: symValues.map(() => 0),
                },
                si_unit: "A/m",
                display_unit: "mT",
                values_si: symValues.map(() => 0),
              },
            ],
            combinator: "zip",
            state_policy: { kind: "continuation", carry_ports: [] },
            field_retention: { policy: "all", store_equilibrium_m: true },
            children: [],
          },
          {
            node_kind: "sweep",
            id: "product_sweep",
            label: "2D Product Grid",
            enabled: true,
            axes: [
              {
                name: "B_x",
                target_path: "interactions.zeeman.field_a_per_m[0]",
                generator: { kind: "linspace", start_si: 0, stop_si: 1000, count: 4 },
                si_unit: "A/m",
                display_unit: "mT",
                values_si: makeLinspaceValues(0, 1000, 4),
              },
              {
                name: "phi",
                target_path: "interactions.zeeman.phi_rad",
                generator: { kind: "linspace", start_si: 0, stop_si: 1, count: 3 },
                si_unit: "rad",
                display_unit: "deg",
                values_si: makeLinspaceValues(0, 1, 3),
              },
            ],
            combinator: "product",
            state_policy: {
              kind: "independent",
              seed: { kind: "authored_initial_state" },
            },
            field_retention: { policy: "all", store_equilibrium_m: true },
            children: [],
          },
        ],
      },
    });

    expect(source.kind).toBe("pipeline");
    expect(source.treeNodes).toHaveLength(2);
    const zipTreeNode = source.treeNodes![0]!;
    const productTreeNode = source.treeNodes![1]!;
    expect(zipTreeNode.nodeKind).toBe("sweep");
    expect(productTreeNode.nodeKind).toBe("sweep");
    if (zipTreeNode.nodeKind !== "sweep" || productTreeNode.nodeKind !== "sweep") {
      throw new Error("Expected sweep tree nodes");
    }

    const dummyBuildChild = (): ExplorerNode => ({
      id: "unused",
      kind: "study.stage.action",
      label: "Unused",
      parentId: null,
    });

    const zipNode = buildSweepLoopStageNode(zipTreeNode.sweep, dummyBuildChild);
    expect(zipNode.sweepCaseCount).toBe(21);
    expect(zipNode.badge).toBe("Continuation · 21 · disabled");
    expect(zipNode.label).toBe("Loop (B_x, 21 pts)");

    const productNode = buildSweepLoopStageNode(
      productTreeNode.sweep,
      dummyBuildChild,
    );
    expect(productNode.sweepCaseCount).toBe(12);
    expect(productNode.badge).toBe("Parallel · 12");
  });

  it("preserves flat study_pipeline.v2 behavior in modelTreeSnapshotFromScene + buildStudyNodes without regressions", () => {
    const scene = {
      study: {
        study_pipeline: {
          version: "study_pipeline.v2",
          nodes: [
            {
              node_kind: "primitive",
              id: "relax-v2",
              label: "Relax Equilibrium",
              enabled: true,
              stage_kind: "relax",
              payload: { max_steps: 200 },
            },
            {
              node_kind: "primitive",
              id: "run-v2",
              label: "Run Dynamics",
              enabled: true,
              stage_kind: "run",
              payload: { until_seconds: 1e-9 },
            },
          ],
        },
      },
    };

    const snapshot = modelTreeSnapshotFromScene(scene);
    const studyRoot = buildStudyNodes(snapshot.study);
    const stagesNode = studyRoot.children?.find((c) => c.kind === "study.stages");
    expect(stagesNode?.badge).toBe("2");
    expect(stagesNode?.children?.map((c) => c.kind)).toEqual([
      "study.stage.relax",
      "study.stage.run",
    ]);
    expect(stagesNode?.children?.every((c) => c.loopRailDepth === undefined)).toBe(true);
  });

  it("patches child stages inside sweep loops without downgrading study_pipeline.v3 to v2, and patches SweepLoopNode directly", () => {
    const startSi = apm(10);
    const stopSi = apm(100);
    const relaxNode = {
      node_kind: "primitive",
      id: "relax_in_sweep",
      label: "Relax",
      enabled: true,
      stage_kind: "relax",
      payload: { max_steps: 500 },
    };
    const sweepNode = {
      node_kind: "sweep",
      id: "sweep_1",
      label: "Field Sweep",
      enabled: true,
      axes: [
        {
          name: "B_x",
          target_path: "interactions.zeeman.field_a_per_m[0]",
          generator: { kind: "linspace", start_si: startSi, stop_si: stopSi, count: 5 },
          si_unit: "A/m",
          display_unit: "mT",
          values_si: makeLinspaceValues(startSi, stopSi, 5),
        },
      ],
      combinator: "product",
      state_policy: {
        kind: "independent",
        seed: { kind: "authored_initial_state" },
      },
      field_retention: { policy: "all", store_equilibrium_m: true },
      children: [relaxNode],
    };
    const scene = {
      study: {
        study_pipeline: {
          version: "study_pipeline.v3",
          nodes: [sweepNode],
        },
      },
    };

    const source = readStudyStageSource(scene.study);
    const [relaxDraft] = createPipelineStudyStageDrafts(source.entries);
    expect(relaxDraft).toBeDefined();

    const childPatch = buildStudyPipelineStageMergePatch(
      {
        ...relaxDraft!,
        maxSteps: "900",
        stageMagnetizationAssignments: [{ target: "obj_1", magnetization_ref: "mag_1" }],
      },
      14,
      scene,
    );
    const patchedPipeline = (
      childPatch.merge_patch as { study: { study_pipeline: { version: string; nodes: unknown[] } } }
    ).study.study_pipeline;
    expect(patchedPipeline.version).toBe("study_pipeline.v3");
    const patchedSweep = patchedPipeline.nodes[0] as {
      children: Array<{ payload: { max_steps: string | number } }>;
    };
    expect(String(patchedSweep.children[0]!.payload.max_steps)).toBe("900");

    const sweepPatch = buildStudyPipelineSweepMergePatch(
      {
        id: "sweep_1",
        label: "Updated Field Sweep",
        enabled: true,
        combinator: "product",
        state_policy: { kind: "continuation", carry_ports: [] },
      },
      15,
      scene,
    );
    const updatedPipeline = (
      sweepPatch.merge_patch as { study: { study_pipeline: { version: string; nodes: unknown[] } } }
    ).study.study_pipeline;
    expect(updatedPipeline.version).toBe("study_pipeline.v3");
    expect((updatedPipeline.nodes[0] as { label: string }).label).toBe("Updated Field Sweep");
    expect(
      (updatedPipeline.nodes[0] as { state_policy: { kind: string } }).state_policy.kind,
    ).toBe("continuation");
  });
});
