import { describe, expect, it } from "vitest";
import { diffMeshPolicies } from "@/shared/domain/mesh/meshPolicyDiff";

import {
  UNKNOWN_MESH_COMMAND_LANE_REASON,
} from "@/kernel/authoring/geometryLifecycleCommandContributions";
import {
  fdmGridExtentMismatch,
  fdmGridPreflightState,
  fdmPhysicsBlockReason,
  femMeshAirboxBlockReason,
  hasExplicitDomainMesh,
  sceneObjectMeshPolicies,
  meshBuildDialogUnavailableMessage,
  resolveFdmCellSpacingFromShape,
  resolveMeshBuildDialogLane,
  resolveMeshBuildSceneRevision,
  shouldLoadMeshBuildDialogFemResources,
  unionFdmMagneticObjectBounds,
} from "./MeshBuildDialog.model";
import {
  meshBuildDialogRuntimeStatusEquals,
  selectMeshBuildDialogRuntimeStatus,
} from "./MeshBuildDialogRuntimeStatus";
import { openMeshBuildDiagnostics } from "./meshBuildDiagnosticsNavigation";

describe("MeshBuildDialog", () => {
  it("includes each object policy once and identifies the exact operation edited before Build All", () => {
    const policy = (splits: number) => ({ operations: [
      { kind: "woodpile_shell", params: { cap_start: 720e-9 } },
      { kind: "refine_region", params: { splits } },
    ] });
    const previous = { objects: { ni: policy(5), passive: null, second: policy(8) } };
    const pending = sceneObjectMeshPolicies([
      { id: "ni", object_mesh: policy(25), mesh_override: policy(5) },
      { id: "second", mesh_override: policy(8) },
      { id: "passive" },
    ]);
    const changes = diffMeshPolicies({
      current: previous, draft: { objects: pending }, scope: "shared-domain",
    }).filter(row => row.state !== "unchanged");
    expect(changes).toEqual([expect.objectContaining({
      path: "objects.ni.operations[2].params.splits", currentValue: "5", draftValue: "25",
    })]);
  });

  it("only requests CAD sizing for generated domains, including when demag is enabled", () => {
    const supplied = { study: { demag_enabled: true, shared_domain_mesh_source: { kind: "explicit" } } };
    expect(hasExplicitDomainMesh(supplied)).toBe(true);
    expect(femMeshAirboxBlockReason(supplied, null)).toBeNull();
    expect(hasExplicitDomainMesh({ study: { shared_domain_mesh_source: { kind: "generated" } } })).toBe(false);
    expect(hasExplicitDomainMesh(null)).toBe(false);
  });

  it("waits for the saved FDM scene and its matching status before capturing the preflight", () => {
    expect(fdmGridPreflightState(3, 2, 2)).toBe("pending");
    expect(fdmGridPreflightState(3, 3, 2)).toBe("pending");
    expect(fdmGridPreflightState(3, 2, 3)).toBe("pending");
    expect(fdmGridPreflightState(3, 3, 3)).toBe("current");
  });

  it("requires the Scene resource and session status to report the same FEM revision", () => {
    expect(resolveMeshBuildSceneRevision(10, 10)).toBe(10);
    expect(resolveMeshBuildSceneRevision(9, 10)).toBeNull();
    expect(resolveMeshBuildSceneRevision(10, null)).toBeNull();
  });

  it("blocks FEM demag without a positive Auto padding or Manual Airbox box", () => {
    const scene = { study: { demag_enabled: true } };
    expect(femMeshAirboxBlockReason(scene, { config: { mode: "auto", padding: [0, 0, 0] } }))
      .toContain("positive Auto padding");
    expect(femMeshAirboxBlockReason(scene, { config: { mode: "auto", padding: [1e-9, 0, 0] } }))
      .toBeNull();
    expect(femMeshAirboxBlockReason(scene, { config: { mode: "manual", size: [10e-9, 10e-9, 10e-9] } }))
      .toBeNull();
    expect(
      femMeshAirboxBlockReason(
        { study: { automatic_mesh: { airbox: {} }, demag_enabled: true } },
        { config: { mode: "auto", padding: [0, 0, 0] } },
      ),
    ).toBeNull();
    expect(
      femMeshAirboxBlockReason(
        { study: { automatic_mesh: { airbox: {} }, demag_enabled: false } },
        { config: { mode: "auto", padding: [0, 0, 0] } },
      ),
    ).toContain("Demagnetization");
    expect(femMeshAirboxBlockReason({ study: { demag_enabled: false } }, null)).toBeNull();
  });

  it("blocks FDM grid preflight when neither interactions nor material anisotropy are configured", () => {
    const emptyPhysicsScene = {
      materials: [{ id: "py", properties: { Ms: 8e5, Aex: 1.3e-11 } }],
      objects: [{ id: "film", material_ref: "py", physics_stack: [], role: "magnet" }],
      study: { demag_enabled: false, exchange_enabled: false },
    };
    expect(fdmPhysicsBlockReason(emptyPhysicsScene)).toMatch(
      /interaction|anisotropy/i,
    );

    expect(
      fdmPhysicsBlockReason({
        ...emptyPhysicsScene,
        study: { demag_enabled: false, exchange_enabled: true },
      }),
    ).toBeNull();

    expect(
      fdmPhysicsBlockReason({
        ...emptyPhysicsScene,
        study: { demag_enabled: true, exchange_enabled: false },
      }),
    ).toBeNull();

    expect(
      fdmPhysicsBlockReason({
        ...emptyPhysicsScene,
        objects: [
          {
            id: "film",
            material_ref: "py",
            physics_stack: [{ enabled: true, kind: "interfacial_dmi" }],
            role: "magnet",
          },
        ],
      }),
    ).toBeNull();

    expect(
      fdmPhysicsBlockReason({
        ...emptyPhysicsScene,
        materials: [{ id: "py", properties: { Ku1: 5e4, Ms: 8e5 } }],
      }),
    ).toBeNull();

    expect(
      fdmPhysicsBlockReason({
        ...emptyPhysicsScene,
        materials: [
          {
            id: "fe",
            properties: {
              Ms: 1.7e6,
              cubic_anisotropy: { K1: 4.8e4, axis1: [1, 0, 0], axis2: [0, 1, 0] },
            },
          },
        ],
        objects: [{ id: "film", material_ref: "fe", physics_stack: [], role: "magnet" }],
      }),
    ).toBeNull();
  });

  it("unions magnetic object bounds for FDM sizing preflight", () => {
    expect(unionFdmMagneticObjectBounds([
      { min: [0, 0, 0], max: [600e-9, 320e-9, 12e-9] },
      { min: [100e-9, 100e-9, 0], max: [200e-9, 200e-9, 12e-9] },
      null,
    ])).toEqual({
      min: [0, 0, 0],
      max: [600e-9, 320e-9, 12e-9],
    });
  });

  it("preflights FDM cell spacing against the magnetic bounding extent", () => {
    const bounds = { min: [0, 0, 0], max: [600e-9, 320e-9, 12e-9] };
    const spacing = resolveFdmCellSpacingFromShape(bounds, [300, 160, 6]);
    spacing?.forEach((value) => expect(value).toBeCloseTo(2e-9, 22));
    expect(fdmGridExtentMismatch(bounds, [3e-9, 3e-9, 3e-9])).toMatchObject({
      axis: "Y",
      cellCount: 107,
      extentM: 320e-9,
      cellSizeM: 3e-9,
      realizedExtentM: 321e-9,
    });
    expect(fdmGridExtentMismatch(bounds, spacing)).toBeNull();
  });

  it("requires a new FDM confirmation when another edit supersedes the requested revision", () => {
    expect(fdmGridPreflightState(3, 4, 3)).toBe("stale");
    expect(fdmGridPreflightState(3, 3, 4)).toBe("stale");
  });

  it("checks the live generation while a quality confirmation is open even at the same revision", () => {
    const status = (generation_id: string) => selectMeshBuildDialogRuntimeStatus({
      data: {
        capabilities: { explicit_topology: true },
        domain: { discretization: "fem", generation_id },
        resources: { mesh_revision: 10, domain_generation_id: generation_id },
      } as never,
    });
    expect(meshBuildDialogRuntimeStatusEquals(status("g1"), status("g2"))).toBe(false);
  });

  it("re-renders when the resolved lane changes even if mesh revisions are stable", () => {
    const statusForLane = (lane: string) =>
      selectMeshBuildDialogRuntimeStatus({
        data: {
          capabilities: {
            active_lane: {
              resolved: { discretization: lane },
              operations: {
                grid_build: { reason: "shared gate", state: "available" },
              },
            },
            explicit_topology: true,
          },
          domain: { discretization: "fdm" },
          resources: { mesh_build_revision: 4, mesh_revision: 5 },
        } as never,
      });

    expect(
      meshBuildDialogRuntimeStatusEquals(statusForLane("fdm"), statusForLane("fem")),
    ).toBe(false);
  });

  it("requires an explicit FEM lane before loading FEM mesh resources", () => {
    // The caller projects session authoring intent before passing a lane here.
    expect(resolveMeshBuildDialogLane("fem")).toBe("fem");
    expect(resolveMeshBuildDialogLane("fdm")).toBe("fdm");
    expect(resolveMeshBuildDialogLane({ resolved: { discretization: "fem" } })).toBe("unknown");
    expect(resolveMeshBuildDialogLane("auto")).toBe("unknown");
    expect(resolveMeshBuildDialogLane(null)).toBe("unknown");

    expect(shouldLoadMeshBuildDialogFemResources(false, "fem")).toBe(false);
    expect(shouldLoadMeshBuildDialogFemResources(true, "fem")).toBe(true);
    expect(shouldLoadMeshBuildDialogFemResources(true, "fdm")).toBe(false);
    expect(shouldLoadMeshBuildDialogFemResources(true, "unknown")).toBe(false);
  });

  it("keeps FDM grid/mask refresh separate from FEM mesh controls", () => {
    expect(meshBuildDialogUnavailableMessage("fdm")).toBe(
      "FDM grid and membership masks are rebuilt by an atomic execution-plan replan. Use Mesh → Build Grid.",
    );
    expect(meshBuildDialogUnavailableMessage("unknown")).toBe(
      UNKNOWN_MESH_COMMAND_LANE_REASON,
    );
    expect(meshBuildDialogUnavailableMessage("fem")).toBeNull();
  });

  it("opens the shared Operations projection from mesh build context", () => {
    const calls: string[] = [];

    openMeshBuildDiagnostics({
      bus: {
        emit: (event, payload) => {
          calls.push(`${event}:${payload.tab}:${payload.reason}`);
        },
      },
      layout: {
        setFocusedSlot: (slotId) => {
          calls.push(`focus:${slotId}`);
        },
        setPanelVisible: (panel, visible) => {
          calls.push(`panel:${panel}:${visible}`);
        },
      },
    });

    expect(calls).toEqual([
      "panel:bottom:true",
      "focus:panel-bottom",
      "footer:tab-requested:operations:mesh-build",
    ]);
  });
});
