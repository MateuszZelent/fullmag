import {
  mountWave5TestDom,
  type MountedWave5TestDom,
} from "./wave5TestDomSetup.test-support";

import { act, createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  findElement,
  findElements,
  TestElement,
  TestEvent,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { readWorkspaceLocation } from "@/kernel/layout/workspaceLocation";
import { workspaceNavigation } from "@/kernel/layout/workspaceNavigation";
import { buildFdmMeshPolicyNode } from "@/modules/explorer/builders/meshExplorerNodes";
import { InspectorEditSessionProvider } from "@/modules/inspector/InspectorEditSession";
import { normalizeMeshQualityStatistics } from "@/shared/domain/mesh/qualityStatistics";
import { MeshQualityStatisticsSpecView } from "./MeshQualityAndHistorySpecViews";
import { resetPersistedInspectorModeTabs } from "../../template";
import { InspectorHostProvider } from "../../template/InspectorHostContext";
import { evaluateFemMeshReadinessGuide } from "../mesh-guide/femMeshReadinessGuide";

const mocks = vi.hoisted(() => ({
  sessionId: "session-mesh-test",
  objectPolicy: vi.fn(),
  currentObjectPolicy: null as { config: Record<string, unknown> | null; revision: number; object_id: string } | null,
  replaceObjectPolicy: vi.fn().mockResolvedValue({
    config: null,
    effective_config: { maximum_element_size: 5e-9, minimum_element_size: 2e-9 },
    object_id: "wg-1",
    revision: 4,
  }),
  patchStudy: vi.fn().mockResolvedValue({}),
  replaceUniversePolicy: vi.fn().mockResolvedValue({
    config: { mode: "auto" },
    effective_config: { mode: "auto" },
    revision: 2,
  }),
  replaceSharedDomainPolicy: vi.fn().mockResolvedValue({
    config: { hmax: 5e-9, hmin: 2e-9 },
    revision: 3,
  }),
  commitTransaction: vi.fn().mockResolvedValue({
    committed_scene: {
      objects: [],
      revision: 4,
      scene_revision: 4,
    },
  }),
  invalidate: vi.fn(),
  executeCommand: vi.fn().mockResolvedValue({ status: "completed" }),
  selectSet: vi.fn(),
  patchTarget: vi.fn(),
  clearTarget: vi.fn(),
  discretization: "fdm" as "fdm" | "fem",
  rankedGeneration: null as string | null,
  previousSuccessGeneration: null as string | null,
  automaticReport: null as unknown,
  requestAutomaticReport: vi.fn(),
  sizeFieldReport: null as Record<string, unknown> | null,
  objectFieldReport: null as Record<string, unknown> | null,
  previousMeasurements: [] as unknown[],
  events: new Map<string, Set<(payload: unknown) => void>>(),
  automaticBodyIds: [] as string[],
  explicitDomain: false,
  cadIds: ["E1", "E2"],
  cadRevision: 3,
  useWoodpile: false,
  useShell: false,
  activeShellBuild: false,
  shellManifest: null as Record<string, unknown> | null,
  shellRole: "magnet",
  useStl: false,
  addGrains: false,
  sharedPolicyHmax: 5e-9 as number | string | null,
  meshSummaryHmax: null as number | null,
}));

vi.mock("@/shared/charts/ScientificEChart", () => ({
  ScientificEChart: ({ ariaLabel }: { ariaLabel: string }) =>
    createElement("div", {
      "aria-label": ariaLabel,
      "data-slot": "scientific-echart",
    }),
  minMaxFinite: (values: ArrayLike<number>) => {
    let min = Infinity;
    let max = -Infinity;
    for (let i = 0; i < values.length; i += 1) {
      const v = values[i]!;
      if (Number.isFinite(v)) {
        if (v < min) min = v;
        if (v > max) max = v;
      }
    }
    return min <= max ? { min, max } : null;
  },
}));

vi.mock("@/kernel/KernelContext", async () => {
  const { createContext } = await import("react");
  const kernelValue = {
    api: {
      meshing: {
        objectPolicy: mocks.objectPolicy,
        replaceObjectPolicy: mocks.replaceObjectPolicy,
        replaceUniversePolicy: mocks.replaceUniversePolicy,
        sharedDomain: {
          replacePolicy: mocks.replaceSharedDomainPolicy,
        },
      },
      model: {
        patchStudy: mocks.patchStudy,
        commitTransaction: mocks.commitTransaction,
      },
    },
    bus: {
      emit: (name: string, payload: unknown) => {
        for (const listener of mocks.events.get(name) ?? []) listener(payload);
      },
      on: (name: string, listener: (payload: unknown) => void) => {
        const listeners = mocks.events.get(name) ?? new Set<(payload: unknown) => void>();
        listeners.add(listener);
        mocks.events.set(name, listeners);
        return () => { listeners.delete(listener); };
      },
    },
    commands: { execute: mocks.executeCommand },
    diagnosticRecorder: { record: vi.fn() },
    layout: { setActiveTab: vi.fn(), setPanelVisible: vi.fn() },
    resources: {
      get: () => null,
      getRevision: () => 1,
      invalidate: mocks.invalidate,
      subscribe: () => () => undefined,
    },
    selection: {
      clear: vi.fn(),
      get: () => ({
        kind: "mesh.root",
        label: "Mesh",
        moduleSource: "explorer" as const,
        nodeId: "model:mesh",
        objectId: null,
        ref: null,
      }),
      set: mocks.selectSet,
      subscribe: () => () => undefined,
    },
    visualization: {
      clearTarget: mocks.clearTarget,
      getSettings: () => ({
        boundsVisible: false,
        renderMode: "surface",
        surfaceOpacityPercent: 80,
        visible: true,
        wireframeVisible: true,
      }),
      patchTarget: mocks.patchTarget,
    },
  };
  return {
    KernelContext: createContext<unknown>(kernelValue),
    useKernel: () => kernelValue,
  };
});

vi.mock("@/kernel/resources/useSessionStatus", () => ({
  SESSION_STATUS_RESOURCE_KEY: "/session/status",
  useSessionResourceIdentity: () => ({
    requestScopeEpoch: "1",
    sessionEpoch: "1",
    sessionId: mocks.sessionId,
  }),
  useSessionStatusSelector: (selector: (value: never) => unknown) =>
    selector({
      data: {
        domain: { discretization: mocks.discretization },
        resources: {
          domain_generation_id: mocks.objectFieldReport ? "g1" : undefined,
          mesh_build_revision: 2,
          mesh_revision: 2,
          scene_revision: 3,
        },
      },
    } as never),
}));

vi.mock(
  "@/kernel/resources/geometryLifecycleResources",
  async (importOriginal) => {
    const actual =
      await importOriginal<
        typeof import("@/kernel/resources/geometryLifecycleResources")
      >();
    const ready = <T,>(data: T) => ({
      data,
      error: null,
      refetch: vi.fn(),
      revision: 1,
      status: "ready" as const,
    });
    return {
      ...actual,
      MESH_BUILD_CURRENT_RESOURCE_KEY: "/meshing/builds/current",
    MESH_BUILD_LATEST_SUCCESSFUL_RESOURCE_KEY: "/meshing/builds/latest-successful",
    MESH_SEMANTICS_RESOURCE_KEY: "/meshing/semantics",
    MESH_SHARED_DOMAIN_POLICY_RESOURCE_KEY: "/meshing/policies/shared-domain",
    MESH_SUMMARY_RESOURCE_KEY: "/meshing/summary",
    MESH_UNIVERSE_POLICY_RESOURCE_KEY: "/meshing/policies/universe",
    SCENE_RESOURCE_KEY: "/model/scene",
    publishCommittedSceneResource: vi.fn(),
    resolveObjectMeshPolicyResourceKey: (id: string) => `/meshing/policies/objects/${id}`,
    resolveObjectMeshQualityResourceKey: (id: string) => `/meshing/quality/objects/${id}`,
    resolveObjectMeshReportResourceKey: (id: string) => `/meshing/reports/objects/${id}`,
    useDomainMetaResource: () =>
      ready({
        bounds: { max: [8e-7, 4e-7, 1e-9], min: [-8e-7, -4e-7, -1e-9] },
        generation_id: "gen-fdm-1",
        grid: {
          origin: [-8e-7, -4e-7, -1e-9],
          shape: [256, 128, 1],
          spacing: [6.25e-9, 6.25e-9, 2e-9],
        },
      }),
    useFdmMultilayerLayoutResource: () => ready({ available: false, layers: [] }),
    useGeometryValidationResource: () => ready({ errors: [], valid: true }),
    useMeshBuildCurrent: () =>
      ready({
        active_build: mocks.activeShellBuild ? { status: "running" } : null,
        last_build_error: mocks.previousSuccessGeneration ? "candidate rejected" : null,
        shared_domain_build_report: {
          operation_statuses: [
            { kind: "Fragment", reason: "Conformal union", status: "succeeded" },
          ],
          thin_film_diagnostics: [
            {
              actual_method: "swept_prism",
              geometry_name: "Waveguide",
              lateral_size: 8e-7,
              thickness: 2e-9,
              warnings: [],
            },
          ],
        },
      }),
    useMeshBuildHistoryResource: () =>
      ready({
        history: [
          ...mocks.previousMeasurements,
          {
            build_id: "build-1",
            canonical_policy_snapshot: {
              objects: { "wg-1": { maximum_element_size: 6e-9 } },
              universe: { airbox_hmax: 4e-8, mode: "auto" },
            },
            element_count: 14000,
            id: "entry-1",
            mesh_name: "mesh-v1",
            mesh_target: "object:wg-1",
            node_count: 3100,
            restorable: true,
          },
          {
            build_id: "build-2",
            canonical_policy_snapshot: {
              objects: { "wg-1": { maximum_element_size: 4e-9 } },
              universe: { airbox_hmax: 3e-8, mode: "auto" },
            },
            element_count: 18400,
            id: "entry-2",
            mesh_name: "mesh-v2",
            mesh_reason: mocks.explicitDomain ? "explicit_mesh_import" : "geometry_only_build",
            mesh_target: "study_domain",
            node_count: 4200,
            restorable: true,
          },
        ],
      }),
    useMeshBuildLatestSuccessful: () => ready({
      last_success: mocks.previousSuccessGeneration
        ? { mesh_generation_id: mocks.previousSuccessGeneration, build_id: "mesh:good" } : null,
    }),
    useMeshCapabilitiesResource: () =>
      ready({
        generators: ["gmsh"],
        mesh_capabilities: {
          "mesh.exact_layer_count": {
            status: "validated",
            supported_layer_counts: [1, 2, 3],
          },
          "mesh.swept.prism": { status: "validated" },
          "mesh.topology.mixed_p1": { status: "validated" },
          "mesh.transition.pyramid_tet": { status: "validated" },
        },
      }),
    useMeshSemanticsResource: () =>
      ready({
        mesh_build_diagnostics: {
          mesh_statistics: {
            generation_id: mocks.rankedGeneration,
            geometry_diagnostics: {
              schema_version: "mesh_geometry_diagnostics.v1", resolved_order: 2, attempt_count: 2,
              min_det_j_m3: 1.2e-29, min_relative_det_j: 0.41, resolution_m: 1e-14,
              relative_det_j_by_marker: {
                "0": { element_count: 19, min: 0.61, p05: 0.73, median: 0.97 },
                "7": { element_count: 81, min: 0.41, p05: 0.62, median: 0.89 },
              },
              surface: { samples: 40, maximum_m: 1.1e-10, upper_estimate_m: 1.1001e-10 },
            },
            scopes: [
              { marker: 0, element_count: 19 },
              { marker: 7, element_count: 81, volume: {
                unit: "m^3", definition: "quadratic_tet10_jacobian_integral", total: 4.804338e-18,
              } },
            ],
            global: {
              edge_length: { max: 8e-9, mean: 3.42e-9, min: 1.5e-9, std: 1.1e-9 },
              element_count: 100,
              gamma: {
                below_threshold_count: 2,
                below_threshold_fraction: 0.02,
                histogram: [
                  { count: 2, hi: 0.2, lo: 0 },
                  { count: 98, hi: 1.0, lo: 0.2 },
                ],
                max: 0.96,
                mean: 0.74,
                min: 0.05,
                p05: 0.31,
                threshold: 0.2,
              },
            },
            worst_elements: [
              {
                centroid: [0, 0, 0],
                element_index: 42,
                gamma: 0.05,
                scope_label: "wg-1",
                sicn: 0.15,
                volume: 1.2e-27,
              },
            ],
          },
        },
        object_configs: [
          {
            config: { maximum_element_size: 4e-9, minimum_element_size: 2e-9 },
            effective_config: { maximum_element_size: 4e-9, minimum_element_size: 2e-9 },
            object_id: "wg-1",
          },
        ],
        revision: 2,
      }),
    useMeshSharedDomainManifestResource: () =>
      ready(mocks.shellManifest ?? {
        domain_mesh_mode: "shared_domain",
        generation_id: "gen-fem-2",
        geometry_realization_revision: 3,
        mesh_id: "mesh-fem-2",
        mesh_name: "shared-domain-v2",
        mesh_parts: [
          {
            element_count: 12000,
            id: "part-wg-1",
            label: "Waveguide Part",
            object_id: "wg-1",
            role: "magnetic",
          },
          {
            element_count: 5980,
            id: "part-air",
            label: "External air",
            role: "air",
          },
          { id: "outer", role: "outer_boundary", label: "Outer shell", boundary_face_count: 17 },
          {
            id: "contact", role: "interface", label: "Contact", object_id: "wg-1",
            element_count: 0, boundary_face_indices: [0, 3, 5],
          },
          {
            element_count: 420,
            id: "orphan-cad-1",
            label: "Imported Bracket",
            owner_object_id: null,
            role: null,
          },
        ],
        object_segments: [{ id: "seg-1" }],
        regions: [{ element_count: 12000, id: "reg-1", owner_object_id: "wg-1" }],
        source_scene_revision: 3,
        topology_counts: { boundary_face_count: 960, element_count: 18400, node_count: 4200 },
      }),
    useMeshSharedDomainPolicyResource: () =>
      ready({
        config: { hmax: mocks.sharedPolicyHmax, hmin: 2e-9 },
        effective_config: {
          curvature_factor: 0.25,
          growth_rate: 1.2,
          hmax: 3.5e-9,
          hmin: 1.5e-9,
          narrow_regions: 2,
          narrow_region_resolution: 0.5,
          optimize: "Netgen",
        },
        revision: 2,
      }),
    useMeshSharedDomainQualityGatesResource: () =>
      ready({
        gates: {
          checks: [{ id: "min_sicn", status: "failed", value: "-0.014" }],
        },
        mixed_certificate: {
          certificate_fingerprint: "sha256:cert1",
          certificate_schema_version: "mixed_layer_topology_certificate.v1",
          certificate_status: "rejected",
          family_gates: [
            {
              family: "pyramid5",
              metric: "sicn",
              minimum_jacobian_m3: -1.4e-29,
              p05: 0.182,
              passed: false,
              positive_jacobian: false,
              threshold: 0.25,
            },
          ],
          mesh_revision: 2,
          reason: "pyramid5 failed Jacobian positivity",
          status: "rejected",
          topology_fingerprint: "sha256:cert1",
          valid: false,
        },
        statistics: {
          element_count: 100,
          histograms: {
            sicn: {
              bins: [
                { count: 3, max: 0.2, min: -0.1 },
                { count: 97, max: 1.0, min: 0.2 },
              ],
              threshold: 0.25,
            },
          },
          mean_edge_length_m: 3.42e-9,
          min_quality: -0.014,
          p05_quality: 0.182,
        },
      }),
    useMeshSharedDomainRealizedSizeFieldsResource: () =>
      ready(mocks.sizeFieldReport ?? {
        revision: 2,
        realized_size_fields: {
          fields: [
            {
              kind: "Box",
              params: { hmax: 4e-9, hmin: 2e-9 },
              source: "object:wg-1",
              status: "applied",
            },
          ],
        },
      }),
    useMeshSharedDomainQualityResource: () => ready(null),
    useMeshSharedDomainReportResource: (options?: { enabled?: boolean }) => {
      if (options?.enabled !== false) mocks.requestAutomaticReport();
      return ready(options?.enabled === false ? null : mocks.automaticReport);
    },
    useMeshSummaryResource: () =>
      ready({
        mesh_summary:
          mocks.meshSummaryHmax !== null ? { hmax: mocks.meshSummaryHmax } : undefined,
        revision: 2,
      }),
    useObjectMeshPolicyResource: () =>
      ready(mocks.currentObjectPolicy ?? {
        config: { maximum_element_size: 4e-9, minimum_element_size: 2e-9 },
        effective_config: { maximum_element_size: 4e-9, minimum_element_size: 2e-9 },
        object_id: "wg-1",
        revision: 3,
      }),
    useObjectMeshQualityResource: () => ready(null),
    useObjectMeshReportResource: () => ready(null),
    useObjectMeshSizeFieldResource: () => ready(mocks.objectFieldReport),
    useObjectTopologyResource: () => ready(null),
    useCadEntityCatalog: (revision: number) => ({ session: "cad-test", ...ready(revision !== mocks.cadRevision ? null : {
      revision: mocks.cadRevision, positions: new Float64Array(12), entities: mocks.cadIds.map((id, i) => ({
        id, object_ids: ["wg-1"], offset: i * 2, count: 2, level: "edge", angle_deg: 90,
        seam: false, intersection: false, material: false, ambiguous: false,
      })),
    }) }),
    useSceneResource: () =>
      ready({
        materials: [
          {
            id: "permalloy",
            name: "Permalloy",
            properties: {
              aex: 13e-12,
              ms: 860e3,
            },
          },
        ],
        objects: [
          {
            geometry: mocks.useShell ? { geometry_name: "Ni", geometry_kind: "Difference", geometry_params: {
              base: { geometry_kind: "Woodpile", geometry_params: {
                length: 4.31e-6, layers: 1, rods_per_layer: 1, radius: 155e-9, half_height: 380e-9,
              } },
              tool: { geometry_kind: "Woodpile", geometry_params: {
                length: 4.25e-6, layers: 1, rods_per_layer: 1, radius: 125e-9, half_height: 350e-9,
              } },
            } } : mocks.useStl
              ? { geometry_kind: "ImportedGeometry", geometry_params: { format: "stl", scale: 1e-9 } }
              : mocks.useWoodpile ? { geometry_kind: "Woodpile", geometry_params: {} } :
              { geometry_kind: "Box", geometry_params: { lx: 1.6e-6, ly: 8e-7, lz: 2e-9 } },
            id: "wg-1",
            material_ref: "permalloy",
            name: "Waveguide",
            role: mocks.shellRole,
          },
          ...(mocks.addGrains ? [
            { id: "py2", role: "magnet", name: "Grain 2", material_ref: "permalloy" },
            { id: "fe", role: "magnet", name: "Iron grain", material_ref: "iron" },
          ] : []),
        ],
        study: mocks.explicitDomain
          ? { shared_domain_mesh_source: { kind: "explicit" } }
          : { automatic_mesh: { body_object_ids: mocks.automaticBodyIds } },
        revision: mocks.cadRevision,
        scene_revision: mocks.cadRevision,
      }),
      useUniverseMeshPolicyResource: () =>
        ready({
          config: null,
          effective_config: { mode: "auto", padding: [8e-8, 8e-8, 1.2e-7] },
          revision: 1,
        }),
    };
  },
);

import {
  MeshBuildsInspectorSpecPanel,
  MeshQualityInspectorSpecPanel,
  MeshRegionsInspectorSpecPanel,
  MeshRootInspectorSpecPanel,
  MeshSharedDomainInspectorSpecPanel,
  MeshSizeFieldsInspectorSpecPanel,
  MeshUnassignedInspectorSpecPanel,
  MeshUnassignedPartInspectorSpecPanel,
  ObjectMeshInspectorSpecPanel,
} from "../../inspectors/mesh";

describe("Task 18 MeshDomainSpecs, l_ex guard, FemMeshReadinessGuide and FDM tree", () => {
  let harness: MountedWave5TestDom;

  function expectDomainVolumes() {
    const row = (label: string) => findElement(harness.container,
      (el) => el.tagName === "DT" && el.textContent === label,
    )?.parentElement?.textContent;
    expect(row("Air")).toContain("19 cells");
    expect(row("Air")).toContain("0.6100 / 0.7300 / 0.9700");
    expect(row("Domain 7")).toContain("0.4100 / 0.6200 / 0.8900");
    expect(row("Air")).toContain("Volume unavailable");
    expect(row("Domain 7")).toContain("81 cells");
    expect(row("Domain 7")).toContain("4.804338 µm³");
  }

  beforeEach(() => {
    resetPersistedInspectorModeTabs();
    harness = mountWave5TestDom();
    mocks.sessionId = "session-mesh-test";
    mocks.replaceObjectPolicy.mockClear();
    mocks.currentObjectPolicy = null;
    mocks.objectPolicy.mockReset();
    mocks.replaceSharedDomainPolicy.mockClear();
    mocks.replaceUniversePolicy.mockClear();
    mocks.commitTransaction.mockClear();
    mocks.executeCommand.mockClear();
    mocks.patchTarget.mockClear();
    mocks.clearTarget.mockClear();
    mocks.discretization = "fdm";
    mocks.events.clear();
    mocks.cadIds = ["E1", "E2"];
    mocks.cadRevision = 3;
    mocks.useWoodpile = false;
    mocks.useShell = false;
    mocks.activeShellBuild = false;
    mocks.shellManifest = null;
    mocks.shellRole = "magnet";
    mocks.useStl = false;
    mocks.addGrains = false;
    mocks.rankedGeneration = "gen-fem-2";
    mocks.previousSuccessGeneration = null;
    mocks.sizeFieldReport = null;
    mocks.objectFieldReport = null;
    mocks.previousMeasurements = [];
    mocks.explicitDomain = false;
    mocks.automaticReport = null;
    mocks.requestAutomaticReport.mockClear();
    mocks.automaticBodyIds = [];
  });

  afterEach(() => {
    harness.unmount();
  });

  it("emits kind 'object.root' from FemMeshReadinessGuide instead of broken 'object'", () => {
    const guide = evaluateFemMeshReadinessGuide({
      geometryValidation: { valid: true },
      scene: {
        objects: [
          {
            geometry: { kind: "box" },
            id: "wg-1",
            material_ref: "unassigned",
            name: "Waveguide",
          },
        ],
        revision: 2,
      },
    });

    const materialsStep = guide.steps.find((step) => step.id === "materials");
    expect(materialsStep?.actionTarget.kind).toBe("select-node");
    if (materialsStep?.actionTarget.kind === "select-node") {
      expect(materialsStep.actionTarget.selection.kind).toBe("object.root");
    }
  });

  it("builds zero selectable:false nodes under Model > Mesh in FDM mode and exposes live mesh.grid and unlocked mesh.builds", () => {
    const tree = buildFdmMeshPolicyNode(null, {
      generation_id: "gen-1",
      grid: {
        origin: [0, 0, 0],
        shape: [256, 128, 1],
        spacing: [5e-9, 5e-9, 2e-9],
      },
    } as never);

    const walk = (node: typeof tree): (typeof tree)[] => [
      node,
      ...(node.children ?? []).flatMap(walk),
    ];
    const allNodes = walk(tree);
    expect(allNodes.filter((n) => n.selectable === false)).toHaveLength(0);
    expect(allNodes.some((n) => n.kind === "mesh.grid")).toBe(true);
    const buildsNode = allNodes.find((n) => n.kind === "mesh.builds");
    expect(buildsNode).toBeDefined();
    expect(buildsNode?.selectable).not.toBe(false);
    expect(allNodes.some((n) => n.kind === "mesh.quality")).toBe(false);
    expect(allNodes.some((n) => n.kind === "mesh.size-fields")).toBe(false);
  });

  it("renders exchange-length l_ex warning and quick-fix button in mesh.root when delta_x = 6.25 nm > l_ex = 5.29 nm (Permalloy)", async () => {
    mocks.discretization = "fdm";
    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(MeshRootInspectorSpecPanel, {
            selection: {
              kind: "mesh.root",
              label: "Mesh",
              moduleSource: "explorer",
              nodeId: "model:mesh",
              objectId: null,
              ref: null,
            },
          }),
        ),
      );
    });

    const notice = findElement(
      harness.container,
      (el) => el.getAttribute("data-slot") === "inspector-notice",
    );
    expect(notice).not.toBeNull();
    expect(notice?.textContent).toContain("5.29");
    expect(notice?.textContent).toContain("Permalloy");

    const quickFixBtn = findElement(
      harness.container,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Set Δ")),
    );
    expect(quickFixBtn).not.toBeNull();
  });

  it.each([
    ["session-mesh-test", "mesh.root", 240],
    ["session-mesh-test", "mesh.builds", 0],
    ["other-session", "mesh.root", 0],
  ] as const)("restores Mesh scroll after reload only for the same session and selection (%s, %s)", async (sessionId, kind, expected) => {
    mocks.discretization = "fem";
    const values = new Map<string, string>();
    const sessionStorage = {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => values.set(key, value),
      removeItem: (key: string) => values.delete(key),
    };

    const open = async (id: string, target: "mesh.root" | "mesh.builds") => {
      mocks.sessionId = id;
      const isRoot = target === "mesh.root";
      const Panel = isRoot ? MeshRootInspectorSpecPanel : MeshBuildsInspectorSpecPanel;
      const nodeId = isRoot ? "model:mesh" : "model:mesh:builds";
      const title = isRoot ? "Mesh" : "Build History";
      const location = new URL(`/session/${id}~mesh/3dview/nodes/${encodeURIComponent(nodeId)}`, window.location.href);
      Object.assign(window, { location, sessionStorage });
      const navigation = workspaceNavigation({});
      const route = readWorkspaceLocation(location.pathname, location.search);
      navigation.restore(id, route);
      await act(async () => {
        harness.root.render(
          <InspectorEditSessionProvider>
            <InspectorHostProvider value={{
              descriptor: {
                breadcrumbs: [], domain: "mesh", icon: "mesh", metadata: [], ownerId: target,
                status: null, tabs: [], title, typeLabel: "Mesh",
              },
              scrollScopeKey: id, navigation, focusDisabled: false, onFocus: vi.fn(), onSelectBreadcrumb: vi.fn(), onToggleVisibility: vi.fn(),
            }}>
              <Panel selection={{ kind: target, nodeId, label: title, moduleSource: "explorer", objectId: null, ref: null }} />
            </InspectorHostProvider>
          </InspectorEditSessionProvider>,
        );
      });
      const scroll = findElement(harness.container, el => el.dataset.slot === "inspector-scroll", "Inspector scroll area");
      Object.assign(scroll, { clientHeight: 320, scrollHeight: 1200 });
      await act(async () => navigation.finishExplorer(navigation.getSnapshot().restore!.id, route.explorer));
      return scroll;
    };

    const before = await open("session-mesh-test", "mesh.root");
    act(() => {
      before.scrollTop = 240;
      before.dispatchEvent(new TestEvent("scroll"));
    });
    harness.unmount();
    harness = mountWave5TestDom();
    const after = await open(sessionId, kind);
    expect(after).not.toBe(before);
    expect(after.scrollTop).toBe(expected);
  });

  it("restores Load Effective Defaults in FEM mesh.root and persists canonical ScriptBuilderMeshState keys", async () => {
    mocks.discretization = "fem";
    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(MeshRootInspectorSpecPanel, {
            selection: {
              kind: "mesh.root",
              label: "Mesh",
              moduleSource: "explorer",
              nodeId: "model:mesh",
              objectId: null,
              ref: null,
            },
          }),
        ),
      );
    });

    const loadDefaultsBtn = findElement(
      harness.container,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Load Effective Defaults")),
    );
    expect(loadDefaultsBtn).not.toBeNull();
    await act(async () => {
      loadDefaultsBtn!.click();
    });

    const applyBtn = findElement(
      harness.container,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Apply")) &&
        !el.disabled,
    );
    expect(applyBtn).not.toBeNull();
    await act(async () => {
      applyBtn!.click();
    });

    expect(mocks.replaceSharedDomainPolicy).toHaveBeenCalledTimes(1);
    const sentPayload = mocks.replaceSharedDomainPolicy.mock.calls[0]?.[0];
    expect(sentPayload).not.toHaveProperty("base_revision");
    expect(sentPayload.config).toMatchObject({
      curvature_factor: "0.25",
      growth_rate: "1.2",
      hmax: "3.5e-9",
      hmin: "1.5e-9",
      narrow_regions: 2,
      narrow_region_resolution: "0.5",
      optimize: "Netgen",
    });
    expect(sentPayload.config).not.toHaveProperty("anisotropy_limit");
    expect(sentPayload.config).not.toHaveProperty("elements_across_thickness");
  });

  it("sends PUT .../meshing/policies/objects/{id} with config: null when returning object.mesh to Inherit (zero DELETE)", async () => {
    mocks.discretization = "fem";
    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(ObjectMeshInspectorSpecPanel, {
            selection: {
              kind: "object.mesh",
              label: "Mesh",
              moduleSource: "explorer",
              nodeId: "model:object:wg-1:mesh",
              objectId: "wg-1",
              ref: null,
            },
          }),
        ),
      );
    });

    expect(harness.container.textContent).toContain("Connectivity order");
    expect(harness.container.textContent).toContain("Study → Execution");
    const inheritBtn = findElement(
      harness.container,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Inherit shared domain")),
    );
    expect(inheritBtn).not.toBeNull();
    await act(async () => {
      inheritBtn!.click();
    });

    const applyBtn = findElement(
      harness.container,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Apply")) &&
        !el.disabled,
    );
    expect(applyBtn).not.toBeNull();
    await act(async () => {
      applyBtn!.click();
    });

    expect(mocks.replaceObjectPolicy).toHaveBeenCalledTimes(1);
    expect(mocks.replaceObjectPolicy.mock.calls[0]?.[0]).toBe("wg-1");
    expect(mocks.replaceObjectPolicy.mock.calls[0]?.[1]).toMatchObject({
      config: null,
    });
    expect(mocks.replaceObjectPolicy.mock.calls[0]?.[1]).not.toHaveProperty(
      "base_revision",
    );
  });

  it("stages all material pairs in one undoable policy edit", async () => {
    mocks.addGrains = true;
    await showRulePanel();
    await clickRuleAction("Add 2 interface rules");
    expect(mocks.replaceObjectPolicy).not.toHaveBeenCalled();
    expect(harness.container.textContent).toContain("Grain 2 / Iron grain");
    await clickRuleAction("Undo rule edit");
    expect(harness.container.textContent).not.toContain("Grain 2 / Iron grain");
    await clickRuleAction("Redo rule edit");
    await clickRuleAction("Apply");
    expect(mocks.replaceObjectPolicy).toHaveBeenCalledTimes(1);
    const saved = mocks.replaceObjectPolicy.mock.calls[0]?.[1]?.config?.size_fields;
    expect(saved).toHaveLength(2);
    expect(saved[1].params.target).toEqual({ kind: "pair", first_id: "py2", other_id: "fe", shared_only: true });
  });

  it("shows only fresh STL shells for this object and stages a manual box without CAD history", async () => {
    mocks.discretization = "fem";
    mocks.useStl = true;
    const render = async (revision: number) => {
      mocks.automaticReport = { report: {
        last_build_summary: { source_scene_revision: revision },
        operation_statuses: ["other", "wg-1"].map((scope) => ({
          kind: "stl_shells", scope, status: "applied",
          details: {
            scale_m: [1e-9, 1e-9, 1e-9], extent_m: [2e-9, 4e-9, 6e-9],
            shell_count: scope === "wg-1" ? 2 : 90, cavity_count: 1,
            triangle_count: 24, enclosed_material_volume_m3: 42e-27,
          },
        })),
      } };
      await act(async () => {
        harness.root.render(
          createElement(InspectorEditSessionProvider, null, createElement(ObjectMeshInspectorSpecPanel, {
            selection: {
              kind: "object.mesh", label: "Mesh", moduleSource: "explorer",
              nodeId: "model:object:wg-1:mesh", objectId: "wg-1", ref: null,
            },
          })),
        );
      });
    };
    await render(3);
    const preview = vi.fn();
    mocks.events.set("mesh:local-rule-preview", new Set([preview]));
    const target = { kind: "box", center: [0, 0, 0], size: [1e-9, 2e-9, 3e-9] };
    await act(async () => {
      for (const dispatch of mocks.events.get("mesh:local-rule-edit") ?? []) {
        dispatch({ objectId: "wg-1", target });
      }
    });
    expect(preview).toHaveBeenCalledWith(expect.objectContaining({
      editing: true, objectId: "wg-1", rule: expect.objectContaining({ target }),
    }));
    expect(harness.container.textContent).toContain("STL has no CAD history");
    expect(harness.container.textContent).toContain("1 nm per source unit");
    expect(harness.container.textContent).toContain("2 × 4 × 6 nm");
    expect(harness.container.textContent).toContain("2 closed shells");
    expect(harness.container.textContent).not.toContain("90 closed shells");
    expect(harness.container.textContent).toContain("1 cavity");
    await render(2);
    expect(harness.container.textContent).not.toContain("2 closed shells");
    expect(harness.container.textContent).toContain("Build to check shell closure");
    expect(mocks.replaceObjectPolicy).not.toHaveBeenCalled();
  });

  it("renders Build Domain from Selection, Build Shared-Domain Mesh, Refinement, Quality, and History tabs in object.mesh", async () => {
    mocks.discretization = "fem";
    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(ObjectMeshInspectorSpecPanel, {
            selection: {
              kind: "object.mesh",
              label: "Mesh",
              moduleSource: "explorer",
              nodeId: "model:object:wg-1:mesh",
              objectId: "wg-1",
              ref: null,
            },
          }),
        ),
      );
    });

    const buildObjectBtn = findElement(
      harness.container,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Build Domain from Selection")),
    );
    expect(buildObjectBtn).not.toBeNull();

    const buildSharedBtn = findElement(
      harness.container,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Build Shared-Domain Mesh")),
    );
    expect(buildSharedBtn).not.toBeNull();

    expect(harness.container.textContent).toContain("Refinement & Fields");
    expect(harness.container.textContent).toContain("Quality");
    expect(harness.container.textContent).toContain("History");
  });

  type CompatInput = TestElement & {
    _valueTracker?: { setValue: (v: string) => void };
    _onPropertyChange?: (e: { propertyName: string; target: TestElement; srcElement: TestElement }) => void;
    attachEvent?: (
      name: string,
      fn: (e: { propertyName: string; target: TestElement; srcElement: TestElement }) => void,
    ) => void;
    detachEvent?: (
      name: string,
      fn: (e: { propertyName: string; target: TestElement; srcElement: TestElement }) => void,
    ) => void;
  };
  const ensureCompat = (input: TestElement): CompatInput => {
    const compat = input as CompatInput;
    compat.attachEvent ??= (_name, fn) => {
      compat._onPropertyChange = fn;
    };
    compat.detachEvent ??= () => {
      compat._onPropertyChange = undefined;
    };
    return compat;
  };
  const setInput = (input: TestElement, next: string) => {
    const compat = ensureCompat(input);
    const prev = input.value;
    input.value = next;
    compat._valueTracker?.setValue(prev);
    if (compat._onPropertyChange) {
      compat._onPropertyChange({ propertyName: "value", target: input, srcElement: input });
    } else {
      input.dispatchEvent(new TestEvent("input", { bubbles: true }));
    }
  };

  async function showRulePanel(cadRequest?: string) {
    mocks.discretization = "fem";
    await act(async () => {
      harness.root.render(createElement(InspectorEditSessionProvider, null, createElement(ObjectMeshInspectorSpecPanel, {
        selection: {
          kind: "object.mesh", label: "Mesh", moduleSource: "explorer",
          nodeId: "model:object:wg-1:mesh", objectId: "wg-1",
          ref: { type: "scene-object", objectId: "wg-1", initialMeshTab: "refinement", cadRequest,
            nodeId: "model:object:wg-1:mesh", kind: "object.mesh", visualizationTargetId: "object:wg-1" },
        },
      })));
    });
  }

  it.each([
    [null, "Report unavailable"],
    [{ status: "unavailable" }, "Report unavailable"],
    [{ status: "current", reported: 9, hits: 9, applied: 8, skipped: 1 }, "Report unavailable"],
    [{ status: "current", mesh_generation_id: "g1", reported: 0, hits: 0, applied: 0, skipped: 0 }, "0 reported · 0 hits · 0 applied"],
    [{ status: "current", mesh_generation_id: "g1", reported: 1, hits: 0, applied: 0, skipped: 1 }, "1 reported · 0 hits · 0 applied · 1 skipped"],
    [{ status: "current", mesh_generation_id: "g1", reported: 9, hits: 9, applied: 8, skipped: 1 }, "9 reported · 9 hits · 8 applied · 1 skipped"],
    [{ status: "stale", mesh_generation_id: "g1", reported: 9, hits: 9, applied: 8, skipped: 1 }, "Out of date"],
    [{ status: "current", mesh_generation_id: "old", reported: 9, hits: 9, applied: 8, skipped: 1 }, "Out of date"],
  ] as const)("separates saved rules from the object's build report (%j)", async (summary, expected) => {
    const layers = Boolean(summary && "hits" in summary && summary.hits === 9);
    mocks.useWoodpile = layers;
    const saved = [{ kind: "LocalRule", params: layers ? {
      id: "crossings", name: "Layer crossings", enabled: true, frame: "object",
      target: { kind: "layers", layer: 0, zone: "core", state: "overlap" },
      exclude: ["L0:R0/L1:R0"], hmax: 2e-9, transition: 0,
    } : {
      id: "inactive", name: "Disabled zone", enabled: false, frame: "object",
      target: { kind: "point", center: [0,0,0] }, hmax: 2e-9, transition: 0,
    } }];
    mocks.currentObjectPolicy = { object_id: "wg-1", revision: 3, config: { mode: "custom", size_fields: saved } };
    mocks.objectFieldReport = { object_id: "wg-1", revision: 2, size_field: {
      size_fields: saved, realization_summary: summary,
    } };
    await showRulePanel();
    const text = harness.container.textContent;
    expect(text).toContain(`Saved size fields · 1 · ${layers ? 0 : 1} disabled`);
    expect(text).toContain(expected);
    expect(text).not.toContain("Realized object size fields");
    if (expected === "Out of date" || expected === "Report unavailable") expect(text).not.toContain("8 applied");
  });

  it("reopens a saved CAD selector, ignores old viewport picks and stops after the geometry loses an ID", async () => {
    const preview = vi.fn();
    mocks.events.set("mesh:cad-preview", new Set([preview]));
    const target = { kind: "cad", level: "edge", mode: "manual", include: ["E1"], exclude: [],
      angle_deg: 45, hmin: 1e-9, thickness: 4e-9, growth: 1.3, scope: "both" };
    const saved = { id: "cad-edge", name: "Rim", target, hmax: 2e-9,
      transition: 3e-9, frame: "world", enabled: true };
    mocks.currentObjectPolicy = { object_id: "wg-1", revision: 3, config: {
      mode: "custom", size_fields: [{ kind: "LocalRule", params: saved }],
    } };
    mocks.objectFieldReport = { object_id: "wg-1", revision: 2, size_field: {
      realization_summary: { status: "current", mesh_generation_id: "g1", reported: 1, applied: 1, skipped: 0, hits: 1 },
    } };
    mocks.sizeFieldReport = { revision: 2, mesh_generation_id: "g1", realized_size_fields: { fields: [
      { status: "applied", kind: "LocalZone", rule_id: "cad-edge", owner_object_id: "wg-1", hit_id: "E1",
        expected_hits: 1, excluded_hits: 0, resolved_target: { effective_transition: 6e-9 },
        measurement: { status: "measured", p95_m: 2.4e-9 } },
      { status: "skipped", kind: "LocalZone", rule_id: "cad-edge", owner_object_id: "elsewhere" },
    ] } };
    await showRulePanel("reopen");
    expect(harness.container.textContent).toContain("1 selected · 2 available");
    expect(harness.container.textContent).toContain("Build · 1 applied · 0 skipped · 0 rejected · 1 measured");
    expect(harness.container.textContent).toContain("Transition 6 nm");
    expect(harness.container.textContent).toContain("P95 2.4 nm");
    const initial = preview.mock.calls.at(-1)?.[0];
    expect(initial?.preview).toMatchObject({ ruleId: "cad-edge", target });
    preview.mockClear();
    for (const listener of mocks.events.get("mesh:cad-preview-requested") ?? []) {
      listener({ session: initial.session });
    }
    expect(preview).toHaveBeenCalledExactlyOnceWith(initial);
    async function pick(revision: number) {
      await act(async () => {
        for (const listener of mocks.events.get("mesh:cad-pick") ?? []) {
          listener({ objectId: "wg-1", ruleId: "cad-edge", revision, entityId: "E2", action: "add" });
        }
      });
    }
    await pick(2);
    expect(harness.container.textContent).toContain("1 selected · 2 available");
    await pick(3);
    expect(harness.container.textContent).toContain("2 selected · 2 available");
    expect(harness.container.textContent).not.toContain("Transition 6 nm");
    mocks.cadIds = ["E2"];
    mocks.cadRevision = 4;
    await showRulePanel("reopen");
    expect(harness.container.textContent).toContain("Missing CAD entity E1");
    await clickRuleAction("Apply");
    expect(mocks.replaceObjectPolicy).not.toHaveBeenCalled();
    await clickRuleAction("Remove missing IDs");
    await clickRuleAction("Apply");
    expect(mocks.replaceObjectPolicy.mock.calls[0]?.[1].config.size_fields).toHaveLength(1);
    expect(mocks.replaceObjectPolicy.mock.calls[0]?.[1].expected_scene_revision).toBe(4);
  });

  it("opens the Edge selection empty, adds multiple CAD edges, excludes one and pins the scene on Apply", async () => {
    await showRulePanel("open-edge");
    expect(harness.container.textContent).toContain("0 selected · 2 available");
    await clickRuleAction("Add E1");
    await clickRuleAction("Add E2");
    expect(harness.container.textContent).toContain("2 selected · 2 available");
    await clickRuleAction("Exclude from selection");
    await clickRuleAction("Exclude E1");
    expect(harness.container.textContent).toContain("1 selected · 2 available");
    await clickRuleAction("Apply");
    expect(mocks.replaceObjectPolicy.mock.calls[0]?.[1]).toMatchObject({
      expected_scene_revision: 3, config: { size_fields: [
        { kind: "LocalRule", params: { target: { kind: "cad", level: "edge", mode: "manual", include: ["E2"], exclude: ["E1"] } } },
      ] },
    });
  });

  it("saves a disabled empty CAD selection and blocks Apply when re-enabled without a pick", async () => {
    await showRulePanel("empty-edge");
    await clickRuleAction("Enable local rule");
    expect(harness.container.textContent).not.toContain("Select at least one CAD entity.");
    await clickRuleAction("Enable local rule");
    const apply = findElement(harness.container, (el) =>
      el.tagName === "BUTTON" && Boolean(el.textContent?.trim().startsWith("Apply")), "Apply");
    expect(apply.disabled).toBe(true);
    expect(mocks.replaceObjectPolicy).not.toHaveBeenCalled();
    expect(harness.container.textContent).toContain("Select at least one CAD entity.");
    await clickRuleAction("Enable local rule");
    await clickRuleAction("Apply");
    expect(mocks.replaceObjectPolicy).toHaveBeenCalledTimes(1);
    expect(mocks.replaceObjectPolicy.mock.calls[0]?.[1].config.size_fields[0].params).toMatchObject({
      enabled: false, target: { kind: "cad", mode: "manual", include: [] },
    });
  });

  async function clickRuleAction(label: string) {
    const button = findElement(harness.container, (el) =>
      el.tagName === "BUTTON" && !el.disabled &&
        (el.getAttribute("aria-label") === label || Boolean(el.textContent?.trim().startsWith(label))), label);
    await act(async () => { button!.click(); });
  }

  it.each([
    [8, 207148, "99.9961%"],
    [1, 200000000, ">99.9999%"],
    [0, 207148, "100%"],
  ] as const)("distinguishes a small SICN tail from a complete pass (%i of %i)", async (below, count, label) => {
    const statistics = normalizeMeshQualityStatistics({ global: {
      element_count: count, sicn: { min: 0.12, threshold: 0.2, below_threshold_count: below },
    } });
    await act(async () => { harness.root.render(createElement(MeshQualityStatisticsSpecView, { statistics })); });
    const pass = findElement(harness.container, el => el.getAttribute("data-status") === "ready", "Meets target");
    expect(pass.textContent).toContain(label);
    expect(pass.textContent).toContain((count - below).toLocaleString("en-US"));
  });

  it("labels threshold counts inferred from a split histogram bin as estimates", async () => {
    const statistics = normalizeMeshQualityStatistics({ global: {
      element_count: 100, sicn: { min: 0.1, threshold: 0.2, histogram: [{ lo: 0.1, hi: 0.3, count: 100 }] },
    } });
    await act(async () => { harness.root.render(createElement(MeshQualityStatisticsSpecView, { statistics })); });
    expect(harness.container.textContent).toContain("Estimated from histogram");
  });

  const shell = {
    kind: "woodpile_shell",
    params: {
      cap_start: 1.9e-6, cap_maximum_element_size: 78e-9, transition_distance: 160e-9,
      grading_half_size: [2155e-9, 2155e-9, 1616e-9], interface_tolerance: 4e-9,
    },
  };
  const caps = { kind: "refine_region", params: {
    outside_xy: 1.9e-6, priority_ramp: [1.975e-6, 2.125e-6], splits: 14500,
  } };
  const band = { kind: "refine_region", params: {
    bounds: [[-1e-6, -1e-6, -30e-9], [1e-6, 1e-6, 30e-9]], splits: 480,
  } };
  function shellPolicy(operations: unknown[]) {
    mocks.useShell = true;
    mocks.cadRevision = 4;
    mocks.currentObjectPolicy = { object_id: "wg-1", revision: 3, config: {
      mode: "custom", minimum_element_size: "2.5e-8", maximum_element_size: "1e-7",
      operations, build_requested: true,
    } };
  }

  it("edits a shell in the existing object draft, preserves SI, order and the scene revision", async () => {
    shellPolicy([shell, caps, band]);
    await showRulePanel();
    const input = findElement(harness.container, el => el.getAttribute("aria-label") === "Cap start (nm)", "Cap start");
    expect(input.value).toBe("1900");
    input.focus();
    await showRulePanel();
    expect(input.ownerDocument.activeElement).toBe(input);
    const preview = vi.fn();
    mocks.events.set("mesh:local-rule-preview", new Set([preview]));
    await clickRuleAction("Preview region 2");
    expect(preview).toHaveBeenLastCalledWith(expect.objectContaining({
      objectId: "wg-1", shellZones: { label: "Region 2", boxes: [
        { center: [0, 0, 0], size: [2e-6, 2e-6, 60e-9] },
      ] },
    }));
    await clickRuleAction("Preview region 1");
    expect(preview.mock.lastCall?.[0].shellZones.boxes.length).toBe(2);
    const current = preview.mock.lastCall?.[0];
    expect(current.session).toBeTruthy();
    preview.mockClear();
    for (const listener of mocks.events.get("mesh:local-rule-preview-requested") ?? []) {
      listener({ session: "unrelated" });
      listener({ session: current.session });
    }
    expect(preview).toHaveBeenCalledExactlyOnceWith(current);
    await clickRuleAction("Move region 2 up");
    await clickRuleAction("Add cap region");
    await clickRuleAction("Remove region 3");
    expect(mocks.replaceObjectPolicy).not.toHaveBeenCalled();
    await clickRuleAction("Apply");
    expect(mocks.replaceObjectPolicy.mock.calls[0]?.[1]).toMatchObject({
      expected_revision: 3, expected_scene_revision: 4,
      config: { mode: "custom", build_requested: true, operations: [shell, band, caps] },
    });
    expect(harness.container.textContent).toContain("Sync Script from Scene");
  });

  it("clears every staged change when the saved split count is typed back", async () => {
    shellPolicy([shell, caps]);
    await showRulePanel();
    await clickRuleAction("Preview region 1");
    const input = ensureCompat(findElement(harness.container, el => el.getAttribute("aria-label") === "Edge splits", "Edge splits"));
    const edit = async (value: string) => {
      await act(async () => {
        input.dispatchEvent(new TestEvent("focusin", { bubbles: true }));
        setInput(input, value);
        input.dispatchEvent(new TestEvent("focusout", { bubbles: true }));
      });
    };
    await edit("25");
    expect(harness.container.textContent).toContain("Apply and rebuild");
    expect(findElements(harness.container, el => el.tagName === "BUTTON" && !el.disabled &&
      el.textContent?.trim().startsWith("Apply")).length).toBeGreaterThan(0);
    await edit("14500");
    expect(harness.container.textContent).not.toContain("Apply and rebuild");
    const apply = findElements(harness.container, el => el.tagName === "BUTTON" && el.textContent?.trim().startsWith("Apply"));
    expect(apply.some(button => !button.disabled)).toBe(false);
    expect(mocks.replaceObjectPolicy).not.toHaveBeenCalled();
  });

  it("consumes an Edge command on a malformed shell instead of leaving it pending", async () => {
    shellPolicy([caps, shell]);
    await showRulePanel("open-edge");
    expect(harness.container.textContent).toContain("Expected woodpile_shell");
    expect(harness.container.textContent).toContain("ordered refinement regions");
  });

  it("binds a Compute report by the published mesh part, never by a matching name alone", async () => {
    shellPolicy([shell, caps]);
    mocks.objectFieldReport = { object_id: "wg-1", revision: 2 };
    mocks.automaticReport = { revision: 2, report: {
      mesh_generation_id: "g1",
      operation_statuses: [
        { kind: "woodpile_shell", scope: "Ni", status: "applied", details: { cells_after: 35835 } },
        { kind: "refine_region", scope: "Ni", status: "applied",
          details: { cells_after: 35853, splits: 14500, rejected: 0 } },
      ],
    } };
    const part = { object_id: "wg-1", geometry_id: "Ni", role: "magnetic_object" };
    const boundary = { object_id: "wg-1", geometry_id: "wg-1", role: "interface" };
    const manifest = { generation_id: "g1", revision: 2, source_scene_revision: 4, mesh_parts: [part, boundary] };
    for (const invalid of [
      { generation_id: "previous" }, { revision: 1 }, { source_scene_revision: 3 }, { source_scene_revision: null },
      { mesh_parts: [] }, { mesh_parts: [boundary] }, { mesh_parts: [{ ...part, role: "interface" }] },
      { mesh_parts: [part, { ...part, geometry_id: "duplicate" }] },
      { mesh_parts: [{ ...part, object_id: "wg-2" }] },
      { mesh_parts: [{ ...part, geometry_id: "other" }] },
      { mesh_parts: [part, { ...part, object_id: "wg-2" }] },
    ]) {
      mocks.shellManifest = { ...manifest, ...invalid };
      await showRulePanel();
      expect(harness.container.textContent).not.toContain("35,835");
    }
    mocks.shellManifest = manifest;
    await showRulePanel();
    expect(harness.container.textContent).toContain("35,835");
    await clickRuleAction("Preview region 1");
    expect(harness.container.textContent).toContain("35,853");
    mocks.shellManifest = { ...manifest, validated_for_scene_revision: 3 };
    await showRulePanel();
    expect(harness.container.textContent).not.toContain("35,853");
    mocks.shellManifest = { ...manifest, source_scene_revision: 3, validated_for_scene_revision: 4 };
    await showRulePanel();
    expect(harness.container.textContent).toContain("35,853");
    mocks.objectFieldReport = { object_id: "wg-1", revision: 2, size_field: {
      realization_summary: { status: "stale", mesh_generation_id: "g1" },
    } };
    await showRulePanel();
    expect(harness.container.textContent).not.toContain("35,853");
    expect(harness.container.textContent).toContain("Mesh inputs changed");
  });

  it("shows shell results only for the published generation, owner and saved draft", async () => {
    shellPolicy([shell, caps]);
    mocks.objectFieldReport = { object_id: "wg-1", revision: 2 };
    const report = (generation: string) => ({
      revision: 2,
      report: { mesh_generation_id: generation, last_build_summary: { source_scene_revision: 4 },
        operation_statuses: [
          { kind: "woodpile_shell", scope: "other", status: "applied", details: { cells_after: 9999 } },
          { kind: "woodpile_shell", scope: "wg-1", status: "applied", details: { cells_after: 573162 } },
          { kind: "refine_region", scope: "wg-1", status: "applied",
            details: { splits: 14500, rejected: 127, cells_after: 647761, min_relative_det_j: 0.104371 } },
        ],
      },
    });
    mocks.automaticReport = report("old");
    await showRulePanel();
    expect(harness.container.textContent).not.toContain("573,162");
    mocks.automaticReport = report("g1");
    mocks.activeShellBuild = true;
    await showRulePanel();
    expect(harness.container.textContent).toContain("Mesh build in progress");
    expect(harness.container.textContent).not.toContain("573,162");
    mocks.activeShellBuild = false;
    mocks.objectFieldReport = { object_id: "wg-1", revision: 2, size_field: {
      realization_summary: { status: "stale", mesh_generation_id: "g1" },
    } };
    await showRulePanel();
    expect(harness.container.textContent).not.toContain("573,162");
    mocks.objectFieldReport = { object_id: "wg-1", revision: 2 };
    await showRulePanel();
    expect(harness.container.textContent).toContain("573,162");
    expect(harness.container.textContent).not.toContain("9,999");
    mocks.cadRevision = 5;
    await showRulePanel();
    expect(harness.container.textContent).not.toContain("573,162");
    mocks.objectFieldReport = { object_id: "wg-1", revision: 2, size_field: {
      realization_summary: { status: "current", mesh_generation_id: "g1", reported: 0, applied: 0, skipped: 0, hits: 0 },
    } };
    await showRulePanel();
    expect(harness.container.textContent).toContain("573,162");
    await clickRuleAction("Preview region 1");
    expect(harness.container.textContent).toContain("127 rejected");
    expect(harness.container.textContent).toContain("647,761");
    await clickRuleAction("Add box region");
    expect(harness.container.textContent).not.toContain("647,761");
    expect(harness.container.textContent).toContain("Apply and rebuild");
  });

  it("opens a shell from an inherited magnetic policy and leaves other owners untouched", async () => {
    shellPolicy([]);
    mocks.currentObjectPolicy!.config = null;
    mocks.shellRole = "carrier";
    await showRulePanel();
    expect(harness.container.textContent).not.toContain("Add woodpile shell");
    mocks.shellRole = "magnet";
    await showRulePanel();
    await clickRuleAction("Add woodpile shell");
    await clickRuleAction("Apply");
    const config = mocks.replaceObjectPolicy.mock.calls[0]?.[1].config;
    expect(config?.operations?.[0]?.kind).toBe("woodpile_shell");
    expect(config).not.toHaveProperty("algorithm_2d");
  });

  it("consumes a CAD request that conflicts with the shell without queuing an extra field", async () => {
    shellPolicy([shell, caps]);
    await showRulePanel("open-edge");
    expect(harness.container.textContent).toContain("ordered refinement regions");
    await clickRuleAction("Remove shell and regions");
    expect(harness.container.textContent).not.toContain("Select at least one CAD entity.");
    expect(harness.container.textContent).not.toContain("Add E1");
    expect(mocks.replaceObjectPolicy).not.toHaveBeenCalled();
  });

  it("creates a P2 shell and ordered regions from a compatible Difference without raw JSON", async () => {
    shellPolicy([]);
    await showRulePanel();
    await clickRuleAction("Add woodpile shell");
    await clickRuleAction("Add cap region");
    await clickRuleAction("Add box region");
    await clickRuleAction("Apply");
    expect(mocks.replaceObjectPolicy.mock.calls[0]?.[1].config.operations).toMatchObject([
      { kind: "woodpile_shell", params: { cap_start: expect.any(Number) } },
      { kind: "refine_region", params: { outside_xy: expect.any(Number) } },
      { kind: "refine_region", params: { bounds: [expect.any(Array), expect.any(Array)] } },
    ]);
  });

  it("keeps ordinary objects on the existing rule editor and reverts a removed shell", async () => {
    await showRulePanel();
    expect(harness.container.textContent).not.toContain("Add woodpile shell");
    shellPolicy([shell, caps]);
    await showRulePanel();
    await clickRuleAction("Remove shell and regions");
    await clickRuleAction("Revert");
    expect(harness.container.textContent).toContain("14,500");
    expect(mocks.replaceObjectPolicy).not.toHaveBeenCalled();
  });

  function ruleNameField() {
    return findElements(harness.container, (el) => el.getAttribute("aria-label") === "Rule name")[0] ?? null;
  }

  it("preserves focus, scroll and selection across background refresh and loads the latest policy on Revert", async () => {
    await showRulePanel();
    await clickRuleAction("Add rule");
    await clickRuleAction("Duplicate rule");
    const input = ruleNameField()!;
    const editor = findElement(harness.container, (el) => el.getAttribute("data-slot") === "local-mesh-rules", "Local mesh rules");
    editor.scrollTop = 73;
    input.focus();
    expect(input.value).toContain("copy");
    mocks.currentObjectPolicy = { object_id: "wg-1", revision: 5, config: { hmax: "8e-9" } };
    await showRulePanel();
    expect(ruleNameField() === input, "the input must stay mounted").toBe(true);
    expect(input.ownerDocument.activeElement).toBe(input);
    expect(editor.scrollTop).toBe(73);
    expect(harness.container.textContent).toContain("draft started at revision 3");
    await clickRuleAction("Revert");
    expect(ruleNameField()).toBeNull();
    expect(harness.container.textContent).not.toContain("draft started at revision 3");
    expect(mocks.replaceObjectPolicy).not.toHaveBeenCalled();
  });

  it("keeps the original draft and mounted controls through a revision conflict until explicitly rebased", async () => {
    await showRulePanel();
    await clickRuleAction("Add rule");
    const editor = findElement(harness.container, (el) => el.getAttribute("data-slot") === "local-mesh-rules", "Local mesh rules");
    editor.scrollTop = 42;
    const input = ruleNameField()!;
    input.focus();
    mocks.replaceObjectPolicy.mockRejectedValueOnce(Object.assign(new Error("Revision conflict"), { status: 409 }));
    await clickRuleAction("Apply");
    expect(mocks.replaceObjectPolicy.mock.calls[0]?.[1]?.expected_revision).toBe(3);
    expect(harness.container.textContent).toContain("Revision conflict");
    mocks.currentObjectPolicy = { object_id: "wg-1", revision: 6, config: { hmax: "8e-9" } };
    await showRulePanel();
    expect(ruleNameField() === input, "the input must stay mounted").toBe(true);
    expect(editor.scrollTop).toBe(42);
    expect(harness.container.textContent).toContain("draft started at revision 3");
    expect(mocks.replaceObjectPolicy).toHaveBeenCalledTimes(1);
    expect(mocks.executeCommand).not.toHaveBeenCalled();
    await clickRuleAction("Keep draft");
    await clickRuleAction("Apply");
    expect(mocks.replaceObjectPolicy.mock.calls[1]?.[1]).toEqual({
      ...mocks.replaceObjectPolicy.mock.calls[0]?.[1], expected_revision: 6,
    });
  });

  it("checks a lost Apply acknowledgement by scoped read-back and reopens the same saved rule without a second PUT", async () => {
    await showRulePanel();
    await clickRuleAction("Add rule");
    mocks.replaceObjectPolicy.mockRejectedValueOnce(Object.assign(new Error("Lost ACK"), { status: 0 }));
    mocks.objectPolicy.mockImplementationOnce(async () => {
      const sent = mocks.replaceObjectPolicy.mock.calls[0]?.[1].config;
      mocks.currentObjectPolicy = {
        revision: 4, object_id: "wg-1",
        config: { hmax: "", hmin: "", growth_rate: "", build_requested: false, ...sent },
      };
      return mocks.currentObjectPolicy;
    });
    await clickRuleAction("Apply");
    expect(mocks.objectPolicy).toHaveBeenCalledWith("wg-1", mocks.replaceObjectPolicy.mock.calls[0]?.[2]);
    expect(mocks.replaceObjectPolicy).toHaveBeenCalledTimes(1);
    expect(harness.container.textContent).not.toContain("unconfirmed");
    await act(async () => { harness.root.render(null); });
    const preview = vi.fn();
    mocks.events.set("mesh:local-rule-preview", new Set([preview]));
    await showRulePanel();
    const saved = mocks.replaceObjectPolicy.mock.calls[0]?.[1].config.size_fields[0].params;
    expect(preview).toHaveBeenCalledWith(expect.objectContaining({ objectId: "wg-1", rule: saved }));
    expect(ruleNameField()).not.toBeNull();
  });

  it.each([
    [0, "unconfirmed", 1],
    [400, "Rejected local field", 0],
  ] as const)("preserves the mounted draft on failed Apply (%s) and never starts a build", async (status, message, reads) => {
    await showRulePanel();
    await clickRuleAction("Add rule");
    const input = ruleNameField();
    mocks.replaceObjectPolicy.mockRejectedValueOnce(Object.assign(new Error("Rejected local field"), { status }));
    mocks.objectPolicy.mockResolvedValueOnce({ revision: 4, object_id: "wg-1", config: { mode: "custom" } });
    await clickRuleAction("Apply");
    expect(harness.container.textContent).toContain(message);
    expect(ruleNameField() === input, "the input must stay mounted").toBe(true);
    expect(mocks.objectPolicy).toHaveBeenCalledTimes(reads);
    expect(mocks.replaceObjectPolicy).toHaveBeenCalledTimes(1);
    expect(mocks.executeCommand).not.toHaveBeenCalled();
  });

  it("blocks Apply and Build after policy rejection and keeps the failed build visible", async () => {
    await showRulePanel();
    await clickRuleAction("Add rule");
    await clickRuleAction("Policy & Strategy");
    mocks.replaceObjectPolicy.mockRejectedValueOnce(Object.assign(new Error("Rejected local field"), { status: 400 }));
    await clickRuleAction("Apply & Build Domain from Selection");
    expect(harness.container.textContent).toContain("Rejected local field");
    expect(mocks.executeCommand).not.toHaveBeenCalled();
    await clickRuleAction("Revert");
    mocks.executeCommand.mockResolvedValueOnce({ status: "failed", message: "Invalid tetrahedra in the new mesh" });
    await clickRuleAction("Build Domain from Selection");
    expect(harness.container.textContent).toContain("Invalid tetrahedra in the new mesh");
    expect(mocks.replaceObjectPolicy).toHaveBeenCalledTimes(1);
    expect(mocks.executeCommand).toHaveBeenCalledTimes(1);
  });

  it("stages a viewport crossing, duplicates and undoes it before a single Apply", async () => {
    mocks.discretization = "fem";
    mocks.useWoodpile = true;
    await act(async () => {
      harness.root.render(
        createElement(InspectorEditSessionProvider, null, createElement(ObjectMeshInspectorSpecPanel, {
          selection: {
            kind: "object.mesh", label: "Mesh", moduleSource: "explorer",
            nodeId: "model:object:wg-1:mesh", objectId: "wg-1", ref: null,
          },
        })),
      );
    });
    const preview = vi.fn();
    mocks.events.set("mesh:local-rule-preview", new Set([preview]));
    await act(async () => {
      for (const dispatch of mocks.events.get("mesh:local-rule-edit") ?? []) {
        dispatch({ objectId: "wg-1", target: { kind: "crossing", hit_id: "L0:R0/L1:R1" } });
      }
    });
    const click = async (label: string) => {
      const button = findElement(harness.container, (el) =>
        el.tagName === "BUTTON" && !el.disabled &&
          (el.getAttribute("aria-label") === label || Boolean(el.textContent?.trim().startsWith(label))));
      expect(button, label).not.toBeNull();
      await act(async () => { button!.click(); });
    };
    expect(preview).toHaveBeenCalledWith(expect.objectContaining({
      editing: true, objectId: "wg-1", rule: expect.objectContaining({
        target: { kind: "crossing", hit_id: "L0:R0/L1:R1", state: "overlap" },
      }),
    }));
    await click("Duplicate rule");
    await click("Undo rule edit");
    await click("Redo rule edit");
    expect(mocks.replaceObjectPolicy).not.toHaveBeenCalled();
    await click("Apply");
    expect(mocks.replaceObjectPolicy).toHaveBeenCalledTimes(1);
    const fields = mocks.replaceObjectPolicy.mock.calls[0]?.[1]?.config?.size_fields;
    expect(fields).toHaveLength(2);
    expect(fields[0].params.id).not.toBe(fields[1].params.id);
    expect(fields[0].params.target).toEqual({ kind: "crossing", hit_id: "L0:R0/L1:R1", state: "overlap" });
  });

  it("renders SolverMeshIdentity, Counts & Extents, and Capabilities on mesh.shared-domain without fabricated keys", async () => {
    mocks.discretization = "fem";
    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(MeshSharedDomainInspectorSpecPanel, {
            selection: {
              kind: "mesh.shared-domain",
              label: "Shared Domain",
              moduleSource: "explorer",
              nodeId: "model:mesh:shared-domain",
              objectId: null,
              ref: null,
            },
          }),
        ),
      );
    });

    expect(harness.container.textContent).toContain("shared-domain-v2");
    expect(harness.container.textContent).toContain("Geometry order 2");
    expect(harness.container.textContent).toContain("Domain 7");
    expectDomainVolumes();
    expect(harness.container.textContent).toContain("18,400");
    expect(harness.container.textContent).toContain("960");
  });

  it("displays realized Auto h_max from nested summary.mesh_summary.hmax on mesh.shared-domain", async () => {
    mocks.discretization = "fem";
    mocks.automaticBodyIds = ["wg-1"];
    mocks.sharedPolicyHmax = "auto";
    mocks.meshSummaryHmax = 5.6858e-9;
    try {
      await act(async () => {
        harness.root.render(
          createElement(
            InspectorEditSessionProvider,
            null,
            createElement(MeshSharedDomainInspectorSpecPanel, {
              selection: {
                kind: "mesh.shared-domain",
                label: "Shared Domain",
                moduleSource: "explorer",
                nodeId: "model:mesh:shared-domain",
                objectId: null,
                ref: null,
              },
            }),
          ),
        );
      });

      expect(harness.container.textContent).toContain("Auto (5.69 nm)");
    } finally {
      mocks.automaticBodyIds = [];
      mocks.sharedPolicyHmax = 5e-9;
      mocks.meshSummaryHmax = null;
    }
  });

  async function renderSizeFields() {
    mocks.discretization = "fem";
    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(MeshSizeFieldsInspectorSpecPanel, {
            selection: {
              kind: "mesh.size-fields",
              label: "Size Fields",
              moduleSource: "explorer",
              nodeId: "model:mesh:size-fields",
              objectId: null,
              ref: null,
            },
          }),
        ),
      );
    });
  }

  it("reports connected component counts and their geometric basis for a material pair", async () => {
    mocks.sizeFieldReport = { revision: 2, mesh_generation_id: "g1", realized_size_fields: {
      fields: [{ kind: "LocalZone", status: "applied", owner_object_id: "g1", rule_id: "ab",
        hit_id: "grain2", pair_components: 2, pair_component_basis: "shared_triangles" }],
    } };
    await renderSizeFields();
    expect(harness.container.textContent).toContain("2 connected patches · shared triangles");
  });

  it("compares measurements for the same hit across generations and labels incomplete coverage", async () => {
    const field = {
      kind: "LocalZone", source: "local_rule", owner_object_id: "bars", status: "applied",
      rule_name: "Center joint", rule_id: "r1", hit_id: "L0:R1/L1:R1",
      resolved_target: { kind: "ball", radius: 5e-9, center: [0,0,0] },
    measurement: { status: "measured", metric: "tet4_longest_edge", basis: "centroid", count: 15, p95_m: 2e-9, median_m: 1.5e-9 },
      coverage: { expected: 9, found: 9, applied: 9, measured: 8, unmeasured: 1, excluded: 0, complete: false },
    };
    mocks.sizeFieldReport = { revision: 2, mesh_generation_id: "gen-current",
      realized_size_fields: { source: "shared_domain_build_report", fields: [field] } };
    mocks.previousMeasurements = [{
      status: "completed", mesh_generation_id: "gen-before",
      mesh_provenance: { shared_domain_build_report: { size_fields_realized: [{
        ...field, measurement: { ...field.measurement, p95_m: 5e-9 },
      }] } },
    }];
    await renderSizeFields();
    for (const label of ["Center joint", "L0:R1/L1:R1", "gen-current", "gen-before",
      "8 measured", "1 unmeasured", "Incomplete coverage", "-3 nm", "Export measurements"]) {
      expect(harness.container.textContent).toContain(label);
    }
  });

  it("withholds measurement comparison when the generation is unknown", async () => {
    mocks.sizeFieldReport = { revision: 2, realized_size_fields: {
      fields: [{ kind: "LocalZone", rule_id: "r1", status: "applied" }],
    } };
    await renderSizeFields();
    expect(harness.container.textContent).toContain("Mesh generation unavailable");
    expect(harness.container.textContent).not.toContain("Export measurements");
  });

  it("distinguishes requested, applied, ignored and rejected mesh fields", async () => {
    mocks.sizeFieldReport = {
      revision: 2,
      realized_size_fields: {
        source: "shared_domain_build_report",
        fields: [
          { kind: "Box", status: "requested" },
          { kind: "Box", status: "applied" },
          { kind: "Box", status: "ignored", params: { VIn: 4e-9 }, reason: "No matching faces" },
          { kind: "Box", status: "rejected", reason: "Invalid owner" },
          { kind: "Ball" },
        ],
      },
    };
    await renderSizeFields();
    const text = harness.container.textContent;
    for (const label of ["1 of 5 applied", "Requested", "Skipped", "Rejected", "No matching faces", "Invalid owner"]) {
      expect(text).toContain(label);
    }
    expect(text).not.toContain("5 active");
  });

  it.each([
    [{ source: "unavailable", reason: "Report was not recorded" }, "Report was not recorded"],
    [{ source: "shared_domain_build_report" }, "No size fields in this build"],
    [{ fields: [] }, "No size fields in this build"],
    [{ source: "legacy" }, "Size field report unavailable"],
    [{}, "Size field report unavailable"],
  ] as const)("distinguishes empty size field reports from missing data (%s)", async (payload, message) => {
    mocks.sizeFieldReport = { revision: 2, realized_size_fields: payload };
    await renderSizeFields();
    expect(harness.container.textContent).toContain(message);
  });

  it("keeps legacy field lists readable without treating a missing status as applied", async () => {
    mocks.sizeFieldReport = {
      revision: 2,
      size_fields: [{ kind: "LegacyBox" }, { kind: "LegacyBall", applied: true }],
    };
    await renderSizeFields();
    expect(harness.container.textContent).toContain("LegacyBox");
    expect(harness.container.textContent).toContain("Not reported");
    expect(harness.container.textContent).toContain("1 of 2 applied");
  });

  it("does not claim applied status from an earlier mesh revision", async () => {
    mocks.sizeFieldReport = {
      revision: 1,
      realized_size_fields: { fields: [{ kind: "OldBox", status: "applied" }] },
    };
    await renderSizeFields();
    expect(harness.container.textContent).toContain("Size field report is out of date");
    expect(harness.container.textContent).not.toContain("OldBox");
  });

  it("unwraps realized_size_fields.fields and renders Thin-film diagnostics on mesh.size-fields", async () => {
    await renderSizeFields();
    expect(harness.container.textContent).toContain("Box · object:wg-1");
    expect(harness.container.textContent).toContain("Waveguide");
    expect(harness.container.textContent).toContain("swept_prism");
  });

  it("renders ScientificEChart, failed family gate rows, Show heatmap, Refine worst region, and Worst elements in mesh.quality", async () => {
    mocks.discretization = "fem";
    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(MeshQualityInspectorSpecPanel, {
            selection: {
              kind: "mesh.quality",
              label: "Quality Gates",
              moduleSource: "explorer",
              nodeId: "model:mesh:quality",
              objectId: null,
              ref: null,
            },
          }),
        ),
      );
    });

    const chart = findElement(
      harness.container,
      (el) => el.getAttribute("data-slot") === "scientific-echart",
    );
    expect(chart).not.toBeNull();
    expect(harness.container.textContent).toContain("Geometry order 2");
    expect(harness.container.textContent).toContain("2 OCC attempts");
    expect(harness.container.textContent).toContain("1.200e-29 m³");
    expect(harness.container.textContent).toContain("40 surface samples");
    expect(harness.container.textContent).toContain("1.1001e-10 m");
    expect(harness.container.textContent).toContain("Shell thickness remains unverified");
    expect(harness.container.textContent).toContain("Air");
    expect(harness.container.textContent).toContain("Domain 7");
    expectDomainVolumes();

    const failedGates = findElements(
      harness.container,
      (el) => el.getAttribute("data-status") === "failed",
    );
    expect(failedGates.length).toBeGreaterThan(0);
    expect(failedGates.some((el) => el.textContent?.includes("pyramid5"))).toBe(true);
    expect(harness.container.textContent).toContain("Show heatmap");
    expect(harness.container.textContent).toContain("Refine worst region");
    expect(harness.container.textContent).toContain("Element 42");
    const refine = findElement(harness.container, (el) =>
      el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Refine worst region")));
    await act(async () => { refine!.click(); });
    expect(mocks.executeCommand).toHaveBeenCalledWith(
      "mesh.refine-worst-quality-element", expect.anything(),
      expect.objectContaining({ meshOptions: expect.objectContaining({
        quality_refinement: expect.objectContaining({ generation_id: "gen-fem-2", element_index: 42 }),
      }) }),
    );
  });

  it.each([null, "previous-generation"])("keeps the ranking visible without offering refinement for generation %s", async (generation) => {
    mocks.discretization = "fem";
    mocks.rankedGeneration = generation;
    await act(async () => {
      harness.root.render(
        <InspectorEditSessionProvider>
          <MeshQualityInspectorSpecPanel selection={{
            kind: "mesh.quality", label: "Quality Gates", moduleSource: "explorer",
            nodeId: "model:mesh:quality", objectId: null, ref: null,
          }} />
        </InspectorEditSessionProvider>,
      );
    });
    expect(harness.container.textContent).toContain("Element 42");
    expect(harness.container.textContent).not.toContain("Refine worst region");
    expect(harness.container.textContent).not.toContain("Geometry order 2");
    expect(harness.container.textContent).toMatch(/generation/i);
  });

  it.each(["gen-fem-2", "different"])("reports a retained published mesh only with consistent build evidence (%s)", async (generation) => {
    mocks.discretization = "fem";
    mocks.previousSuccessGeneration = generation;
    await act(async () => {
      harness.root.render(
        <InspectorEditSessionProvider>
          <MeshBuildsInspectorSpecPanel selection={{
            kind: "mesh.builds", label: "Build History", moduleSource: "explorer",
            nodeId: "model:mesh:builds", objectId: null, ref: null,
          }} />
        </InspectorEditSessionProvider>,
      );
    });
    const text = harness.container.textContent;
    expect(text).toContain("candidate rejected");
    if (generation === "gen-fem-2") {
      expect(text).toContain("Retained published mesh after failed build");
      expect(text).toContain("gen-fem-2");
    } else {
      expect(text).not.toContain("Workspace retains");
      expect(text).toContain("Retention unconfirmed");
    }
  });

  it("reports the file source without CAD sizing controls for an explicit domain", async () => {
    mocks.discretization = "fem";
    mocks.explicitDomain = true;
    for (const [Panel, kind, nodeId] of [
      [MeshRootInspectorSpecPanel, "mesh.root", "model:mesh"],
      [MeshSharedDomainInspectorSpecPanel, "mesh.shared-domain", "model:mesh:shared-domain"],
      [MeshBuildsInspectorSpecPanel, "mesh.builds", "model:mesh:builds"],
    ] as const) {
      await act(async () => {
        harness.root.render(
          <InspectorEditSessionProvider>
            <Panel selection={{ kind, nodeId, label: "Mesh", moduleSource: "explorer", objectId: null, ref: null }} />
          </InspectorEditSessionProvider>,
        );
      });
      const text = harness.container.textContent;
      expect(text).toContain("Mesh file");
      expect(text).not.toContain("Gmsh OCC");
      expect(text).not.toContain("Global max element size");
      expect(text).not.toContain("Load Effective Defaults");
      expect(text).not.toContain("quality metrics pending");
    }
  });

  it("renders real build comparison diff and Restore buttons on mesh.builds without fake FDM timings", async () => {
    mocks.discretization = "fem";
    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(MeshBuildsInspectorSpecPanel, {
            selection: {
              kind: "mesh.builds",
              label: "Build History",
              moduleSource: "explorer",
              nodeId: "model:mesh:builds",
              objectId: null,
              ref: null,
            },
          }),
        ),
      );
    });

    expect(harness.container.textContent).toContain("Build #1 vs Build #2");
    expect(harness.container.textContent).toContain("+4,400");
    expect(harness.container.textContent).toContain("Restore object policy to draft");
    expect(harness.container.textContent).toContain("Restore Airbox policy to draft");
  });

  it("renders hierarchy on mesh.regions and commits canonical merge_patch on mesh.unassigned.part", async () => {
    mocks.discretization = "fem";
    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(MeshRegionsInspectorSpecPanel, {
            selection: {
              kind: "mesh.regions",
              label: "Regions",
              moduleSource: "explorer",
              nodeId: "model:mesh:regions",
              objectId: null,
              ref: null,
            },
          }),
        ),
      );
    });
    expect(harness.container.textContent).toContain("Waveguide");
    expect(harness.container.textContent).toContain("Waveguide Part");
    expect(harness.container.textContent).toContain("12,000");
    expect(harness.container.textContent).toContain("External air");
    expect(harness.container.textContent).toContain("17 faces");
    expect(harness.container.textContent).toContain("3 faces");
    expect(harness.container.textContent?.match(/Unassigned part/g)).toHaveLength(1);

    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(MeshUnassignedInspectorSpecPanel, {
            selection: {
              kind: "mesh.unassigned",
              label: "Unassigned",
              moduleSource: "explorer",
              nodeId: "model:mesh:unassigned",
              objectId: null,
              ref: null,
            },
          }),
        ),
      );
    });
    expect(harness.container.textContent).toContain("Imported Bracket");
    expect(harness.container.textContent).not.toContain("Waveguide Part");
    expect(harness.container.textContent).not.toContain("External air");
    expect(harness.container.textContent).not.toContain("Outer shell");

    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(MeshUnassignedPartInspectorSpecPanel, {
            selection: {
              kind: "mesh.unassigned.part",
              label: "Imported Bracket",
              moduleSource: "explorer",
              nodeId: "model:mesh:unassigned:orphan-cad-1",
              objectId: null,
              ref: {
                carrierPartId: "orphan-cad-1",
                kind: "mesh-part",
                nodeId: "model:mesh:unassigned:orphan-cad-1",
                objectId: null,
                type: "mesh-part",
                visualizationTargetId: "mesh-part:orphan-cad-1",
              },
            },
          }),
        ),
      );
    });

    const ownershipTab = findElement(
      harness.container,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Ownership")),
    );
    expect(ownershipTab).not.toBeNull();
    await act(async () => {
      ownershipTab!.click();
    });

    const excludeBtn = findElement(
      harness.container,
      (el) => el.tagName === "BUTTON" && Boolean(el.textContent?.includes("Exclude part")),
    );
    expect(excludeBtn).not.toBeNull();
    await act(async () => {
      excludeBtn!.click();
    });

    const applyBtn = findElement(
      harness.container,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Apply")) &&
        !el.disabled,
    );
    expect(applyBtn).not.toBeNull();
    await act(async () => {
      applyBtn!.click();
    });

    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);
    const tx = mocks.commitTransaction.mock.calls[0]?.[0];
    expect(tx.kind).toBe("merge_patch");
    expect(tx).not.toHaveProperty("patch");
    expect(tx.merge_patch.editor.mesh_part_assignments["orphan-cad-1"]).toEqual({
      action: "ignore_nonphysical",
    });
  });

  it("locks mesh.root discretization strictly to the session mode (read-only FDM vs FEM, no editable lane switcher, no patchStudy mutation)", async () => {
    mocks.discretization = "fdm";
    mocks.patchStudy.mockClear();
    mocks.commitTransaction.mockClear();

    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(MeshRootInspectorSpecPanel, {
            selection: {
              kind: "mesh.root",
              label: "Mesh",
              moduleSource: "explorer",
              nodeId: "model:mesh",
              objectId: null,
              ref: null,
            },
          }),
        ),
      );
    });

    // FDM session: read-only Session method, no editable FDM Grid / FEM Mesh toggle, ONLY FDM controls
    expect(harness.container.textContent).toContain("Session method");
    expect(harness.container.textContent).toContain("FDM (Structured Grid)");
    expect(harness.container.textContent).toContain(
      "Assigned by the session simulation mode",
    );
    expect(harness.container.textContent).toContain("Global FDM grid sizing");
    expect(harness.container.textContent).toContain("Z-stack mode");
    expect(harness.container.textContent).not.toContain(
      "Global FEM sizing & narrow-region resolution",
    );
    expect(harness.container.textContent).not.toContain("Load Effective Defaults");
    expect(
      findElements(
        harness.container,
        (el) =>
          el.tagName === "BUTTON" &&
          Boolean(
            el.textContent?.includes("FDM Grid") ||
              el.textContent?.includes("FEM Mesh"),
          ),
      ),
    ).toHaveLength(0);

    // Editing FDM Z-stack mode commits study.fdm without mutating requested_backend via patchStudy
    const multilayerBtn = findElement(
      harness.container,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Multilayer Z-slices")),
    );
    expect(multilayerBtn).not.toBeNull();
    await act(async () => {
      multilayerBtn!.click();
    });

    const applyBtn = findElement(
      harness.container,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Apply")) &&
        !el.disabled,
    );
    expect(applyBtn).not.toBeNull();
    await act(async () => {
      applyBtn!.click();
    });

    expect(mocks.patchStudy).not.toHaveBeenCalled();
    expect(mocks.commitTransaction).toHaveBeenCalledTimes(1);

    // FEM session: read-only Session method, no editable FDM Grid / FEM Mesh toggle, ONLY FEM controls
    mocks.discretization = "fem";
    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(MeshRootInspectorSpecPanel, {
            selection: {
              kind: "mesh.root",
              label: "Mesh",
              moduleSource: "explorer",
              nodeId: "model:mesh:fem",
              objectId: null,
              ref: null,
            },
          }),
        ),
      );
    });

    expect(harness.container.textContent).toContain("Session method");
    expect(harness.container.textContent).toContain("FEM (Unstructured Mesh)");
    expect(harness.container.textContent).toContain(
      "Global FEM sizing & narrow-region resolution",
    );
    expect(harness.container.textContent).toContain("Load Effective Defaults");
    expect(harness.container.textContent).not.toContain("Global FDM grid sizing");
    expect(harness.container.textContent).not.toContain("Z-stack mode");
    expect(
      findElements(
        harness.container,
        (el) =>
          el.tagName === "BUTTON" &&
          Boolean(
            el.textContent?.includes("FDM Grid") ||
              el.textContent?.includes("FEM Mesh"),
          ),
      ),
    ).toHaveLength(0);
  });

  it("displays and edits object.mesh FEM lengths in nm with unit selector and persists SI meters (allowEmpty clears optional overrides)", async () => {
    mocks.discretization = "fem";
    mocks.replaceObjectPolicy.mockClear();

    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(ObjectMeshInspectorSpecPanel, {
            selection: {
              kind: "object.mesh",
              label: "Mesh",
              moduleSource: "explorer",
              nodeId: "model:object:wg-1:mesh",
              objectId: "wg-1",
              ref: { objectId: "wg-1" },
            },
          }),
        ),
      );
    });

    // No raw "(m)" labels on length fields — should use unit-aware nm quantity controls.
    expect(harness.container.textContent).not.toContain("Maximum element size (m)");
    expect(harness.container.textContent).not.toContain("Minimum element size (m)");

    const hmaxInput = findElement(
      harness.container,
      (el) =>
        el.tagName === "INPUT" &&
        el.getAttribute("id") === "object.mesh-maximumElementSize",
    );
    const hminInput = findElement(
      harness.container,
      (el) =>
        el.tagName === "INPUT" &&
        el.getAttribute("id") === "object.mesh-minimumElementSize",
    );
    expect(hmaxInput).not.toBeNull();
    expect(hminInput).not.toBeNull();

    // Seeded policy is 4e-9 m and 2e-9 m -> displayed in nm as "4" and "2".
    expect(hmaxInput!.value).toBe("4");
    expect(hminInput!.value).toBe("2");

    // Unit trigger button for Maximum element size defaults to "nm".
    const hmaxUnitBtn = findElement(
      harness.container,
      (el) => el.getAttribute("aria-label") === "Maximum element size unit",
    );
    expect(hmaxUnitBtn).not.toBeNull();
    expect(hmaxUnitBtn!.textContent).toContain("nm");

    // Edit hmax to 5 nm and clear hmin to empty (inherit).
    await act(async () => {
      ensureCompat(hmaxInput!);
      hmaxInput!.focus();
      hmaxInput!.dispatchEvent(new TestEvent("focusin", { bubbles: true }));
      setInput(hmaxInput!, "5");
      hmaxInput!.dispatchEvent(new TestEvent("focusout", { bubbles: true }));
    });
    await act(async () => {
      ensureCompat(hminInput!);
      hminInput!.focus();
      hminInput!.dispatchEvent(new TestEvent("focusin", { bubbles: true }));
      setInput(hminInput!, "");
      hminInput!.dispatchEvent(new TestEvent("focusout", { bubbles: true }));
    });

    const applyBtn = findElement(
      harness.container,
      (el) =>
        el.tagName === "BUTTON" &&
        Boolean(el.textContent?.includes("Apply")) &&
        !el.disabled,
    );
    expect(applyBtn).not.toBeNull();
    await act(async () => {
      applyBtn!.click();
    });

    expect(mocks.replaceObjectPolicy).toHaveBeenCalledTimes(1);
    const [calledObjectId, sentReq] = mocks.replaceObjectPolicy.mock.calls[0] ?? [];
    expect(calledObjectId).toBe("wg-1");
    expect(sentReq.config.maximum_element_size).toBeCloseTo(5e-9, 15);
    expect(sentReq.config).not.toHaveProperty("minimum_element_size");
  });

  it("does not fetch an automatic report for a manual body until that body opts in", async () => {
    mocks.discretization = "fem";
    const render = async (ids: string[]) => {
      mocks.automaticBodyIds = ids;
      await act(async () => {
        harness.root.render(
          createElement(InspectorEditSessionProvider, null, createElement(ObjectMeshInspectorSpecPanel, {
            selection: {
              kind: "object.mesh", label: "Mesh", moduleSource: "explorer",
              nodeId: "model:object:wg-1:mesh", objectId: "wg-1", ref: null,
            },
          })),
        );
      });
    };
    await render([]);
    expect(harness.container.textContent).toContain("Automatic body sizing");
    await render(["other"]);
    expect(mocks.requestAutomaticReport).not.toHaveBeenCalled();
    await render(["wg-1"]);
    expect(mocks.requestAutomaticReport).toHaveBeenCalled();
  });

  it("shows revision-matched automatic body settings and clears stale manual values while waiting", async () => {
    mocks.discretization = "fem";
    mocks.automaticBodyIds = ["wg-1"];
    mocks.automaticReport = {
      report: {
        source_scene_revision: 3,
        status: "complete",
        automatic_mesh: {
          status: "measured",
          bounds_m: [[-18e-9, -12e-9, -12e-9], [18e-9, 12e-9, 12e-9]],
          effective_settings: {
            bodies: {
              "wg-1": {
                geometry_name: "Waveguide",
                maximum_element_size: 4.5e-9,
                minimum_element_size: 0.9e-9,
                maximum_element_growth_rate: 1.6,
                layer_cells: 3,
                refinement_count: 7,
                minimum_local_size_m: 0.8e-9,
                maximum_transition_distance_m: 12e-9,
                refinements_by_source: { ferromagnet: 7 },
              },
            },
            algorithm_3d: 2,
            optimize: "Netgen",
            optimize_iterations: 1,
          },
        },
      },
    };

    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(ObjectMeshInspectorSpecPanel, {
            selection: {
              kind: "object.mesh",
              label: "Mesh",
              moduleSource: "explorer",
              nodeId: "model:object:wg-1:mesh",
              objectId: "wg-1",
              ref: { objectId: "wg-1" },
            },
          }),
        ),
      );
    });

    const hmaxInput = findElement(
      harness.container,
      (el) => el.tagName === "INPUT" && el.getAttribute("id") === "object.mesh-maximumElementSize",
    );
    const hminInput = findElement(
      harness.container,
      (el) => el.tagName === "INPUT" && el.getAttribute("id") === "object.mesh-minimumElementSize",
    );
    const growthInput = findElement(
      harness.container,
      (el) => el.tagName === "INPUT" && el.getAttribute("id") === "object.mesh-maximumElementGrowthRate",
    );
    expect(hmaxInput?.value).toBe("4.5");
    expect(hminInput?.value).toBe("0.9");
    expect(growthInput?.value).toBe("1.6");
    expect(hmaxInput?.disabled).toBe(true);
    expect(harness.container.textContent).toContain("Prepared Gmsh 3D algorithm");
    expect(harness.container.textContent).toContain("target of 3 cells through the layer");
    expect(harness.container.textContent).toContain("minimum local target 0.8 nm");
    expect(harness.container.textContent).not.toContain("4 node planes");
    expect(harness.container.textContent).toContain("Preparation targets met.");

    mocks.automaticReport = null;
    await act(async () => {
      harness.root.render(
        createElement(
          InspectorEditSessionProvider,
          null,
          createElement(ObjectMeshInspectorSpecPanel, {
            selection: {
              kind: "object.mesh",
              label: "Mesh",
              moduleSource: "explorer",
              nodeId: "model:object:wg-1:mesh",
              objectId: "wg-1",
              ref: { objectId: "wg-1" },
            },
          }),
        ),
      );
    });
    expect(hmaxInput?.value).toBe("");
    expect(growthInput?.value).toBe("");
    expect(harness.container.textContent).toContain("Waiting for FEM preparation");
  });
});
