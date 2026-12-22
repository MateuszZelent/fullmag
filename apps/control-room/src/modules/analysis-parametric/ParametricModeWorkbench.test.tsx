import { readFileSync } from "node:fs";
import path from "node:path";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

const { chartInstances } = vi.hoisted(() => ({
  chartInstances: [] as Array<{
    dispose: ReturnType<typeof vi.fn>;
    off: ReturnType<typeof vi.fn>;
    on: ReturnType<typeof vi.fn>;
    resize: ReturnType<typeof vi.fn>;
    setOption: ReturnType<typeof vi.fn>;
    handlers: Map<string, (event: unknown) => void>;
    lastOption: unknown;
  }>,
}));

vi.mock("echarts", () => ({
  init: vi.fn(() => {
    const handlers = new Map<string, (event: unknown) => void>();
    const instance = {
      dispose: vi.fn(),
      off: vi.fn((event: string) => {
        handlers.delete(event);
      }),
      on: vi.fn((event: string, cb: (payload: unknown) => void) => {
        handlers.set(event, cb);
      }),
      resize: vi.fn(),
      setOption: vi.fn((opt: unknown) => {
        instance.lastOption = opt;
      }),
      handlers,
      lastOption: null as unknown,
    };
    chartInstances.push(instance);
    return instance;
  }),
}));

import {
  createAnalysisContextStore,
  createDerivedDatasetRegistry,
  type ActiveResultFieldRef,
} from "@/kernel/analysis";
import { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { SESSIONS_PATH } from "@/kernel/api/apiPaths";
import type { ParametricCubeManifestResource } from "@/kernel/api/apiTypes";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { KernelContext } from "@/kernel/KernelContext";
import {
  findElement,
  installSimulationPreparationTestDom,
  TestEvent,
} from "@/kernel/layout/simulationPreparationTestDom.test-support";
import { DiagnosticRecorderController } from "@/kernel/performance/diagnostic-recorder/DiagnosticRecorderController";
import { resourceRuntimeKeyForClientScope } from "@/kernel/resources/resourceClientScope";
import { ResourceInvalidationController } from "@/kernel/resources/ResourceInvalidationController";
import {
  resetSharedResourceRuntimeStoreForTests,
  sharedResourceRuntimeStore,
} from "@/kernel/resources/ResourceRuntimeStore";
import {
  ParametricModeFieldLruCache,
  sharedParametricCubeTensorStore,
} from "@/kernel/resources/studyRuntimeResources";
import { SESSION_STATUS_RESOURCE_KEY } from "@/kernel/resources/useSessionStatus";
import type { KernelApi } from "@/kernel/types";
import type { DecodedTopology } from "@/kernel/api/codecs/types";
import { eigensolveAnalysisPlugin } from "@/modules/analysis-eigensolve/public";
import { dispersionAnalysisPlugin } from "@/modules/analysis-dispersion/public";
import {
  flatEdgeAxis0Index,
  type DecodedParametricCube,
} from "@/shared/codecs/parametricCubeCodec";
import { computeModeScalarField } from "@/shared/domain/analysis/modeDiagnostics";
import { resolveSpatialFieldDataFromPayload } from "@/modules/analysis-plots/components/spatialModeViewerModel";
import {
  buildParametricModeFieldRef,
  extract1DTrackedBranchSeries,
  extract2DParametricMap,
  extractCoupledHysteresisStrip,
  isModeFieldRetained,
  resolveAxisLabelPrecision,
  resolvePointFieldSyncOutcome,
  stepAlongTrackedBranch,
  type ParametricPointSelection,
} from "./parametricWorkbenchModel";
import { ParametricModeWorkbench } from "./ParametricModeWorkbench";

const MU_0 = 4 * Math.PI * 1e-7;

function mTToAPerM(mT: number): number {
  return (mT * 1e-3) / MU_0;
}

/**
 * Builds a rich synthetic 2D `(B, k)` descending-field hysteresis cube:
 * - Axis 0 (`B_ext_x`): descending `[+300, +150, 0, -150, -300]` mT (5 cases)
 * - SwitchingBoundary between case 1 (`+150 mT`) and case 2 (`0 mT`) with `max_delta_m = 1.62`, `antiparallel_triggered = true`
 * - k-axis: 3 wavevectors `[0, 5, 10]` rad/μm (`k_count = 3`)
 * - 2 eigenmodes per `(case, k)` (`mode_count = 2`):
 *   - At case 0,1: mode 0 -> branch 0, mode 1 -> branch 1 (except at case 1 mode indices swap to verify branch_id tracking!)
 *   - At case 2,3,4 (after switching): branch 0 & branch 1 continue on switched equilibrium; case 4, k=2, mode 1 is `NaN` when `partial=true`
 * - PlaquetteHolonomyWarning at `(axis0_index: 2, k_index: 1)`
 */
function makeDescendingHysteresisCube(options: {
  readonly policy?: "all" | "top_modes" | "stride" | "spectrum_only";
  readonly topK?: number | null;
  readonly stride?: number | null;
  readonly storeEquilibriumM?: boolean;
  readonly partial?: boolean;
  readonly kCount?: number;
} = {}): DecodedParametricCube {
  const caseCount = 5;
  const kCount = options.kCount ?? 3;
  const modeCount = 2;
  const policy = options.policy ?? "top_modes";
  const topK = options.topK ?? 1;
  const stride = options.stride ?? null;
  const storeEquilibriumM = options.storeEquilibriumM ?? true;
  const partial = options.partial ?? false;

  const bFieldsMt = [300, 150, 0, -150, -300];
  const bValuesSi = new Float64Array(bFieldsMt.map(mTToAPerM));

  const kPathS = new Float64Array(kCount);
  const kVec = new Float64Array(kCount * 3);
  for (let ik = 0; ik < kCount; ik += 1) {
    const kRadPerM = ik * 5e6;
    kPathS[ik] = kRadPerM;
    kVec[ik * 3] = kRadPerM;
    kVec[ik * 3 + 1] = 0;
    kVec[ik * 3 + 2] = 0;
  }

  // Hysteresis equilibrium magnetization jumps across switching boundary (case 1 -> 2)
  const mAvg = new Float64Array([
    0.98, 0.02, 0.01,
    0.89, 0.12, 0.02,
    -0.82, 0.14, -0.01,
    -0.94, 0.06, -0.01,
    -0.99, 0.01, 0.0,
  ]);
  const eTotalJ = new Float64Array([-4.2e-18, -2.6e-18, -1.1e-18, -2.8e-18, -4.3e-18]);
  const maxTorqueAPerM = new Float64Array([1e-5, 2e-5, 4e-5, 1.5e-5, 1e-5]);

  const totalCells = caseCount * kCount * modeCount;
  const freqHz = new Float64Array(totalCells);
  const linewidthHz = new Float64Array(totalCells);
  const etaFmr = new Float32Array(totalCells);
  const blsIntensity = new Float32Array(totalCells);
  const ipr = new Float32Array(totalCells);
  const vGroupMPerS = new Float32Array(totalCells);
  const ellipticity = new Float32Array(totalCells);
  const branchId = new Int32Array(totalCells);
  const fieldRetainedMask = new Uint8Array(totalCells);

  for (let ic = 0; ic < caseCount; ic += 1) {
    const absB = Math.abs(bFieldsMt[ic]!);
    for (let ik = 0; ik < kCount; ik += 1) {
      const kShiftGHz = ik * 1.25;
      for (let im = 0; im < modeCount; im += 1) {
        const idx = (ic * kCount + ik) * modeCount + im;
        // Deliberately swap raw mode indices at case 1 to prove tracked branch_id follows physical branch!
        const physicalBranch = ic === 1 ? (im === 0 ? 1 : 0) : im;
        const baseFreqGHz =
          (physicalBranch === 0 ? 8.0 + absB * 0.02 : 12.0 + absB * 0.018) + kShiftGHz;

        const isMissingSlot = partial && ic === 4 && ik === kCount - 1 && im === 1;
        freqHz[idx] = isMissingSlot ? Number.NaN : baseFreqGHz * 1e9;
        linewidthHz[idx] = isMissingSlot ? Number.NaN : 0.12e9;
        etaFmr[idx] = isMissingSlot ? Number.NaN : physicalBranch === 0 ? 0.92 - ik * 0.15 : 0.28 + ik * 0.05;
        blsIntensity[idx] = isMissingSlot ? Number.NaN : 0.4 + 0.2 * ik + 0.15 * physicalBranch;
        ipr[idx] = isMissingSlot ? Number.NaN : 1.2 + physicalBranch * 2.1;
        vGroupMPerS[idx] = isMissingSlot ? Number.NaN : 1200 + ik * 350;
        ellipticity[idx] = isMissingSlot ? Number.NaN : 0.72;
        branchId[idx] = isMissingSlot ? -1 : physicalBranch;

        let retained = false;
        if (policy === "all") {
          retained = !isMissingSlot;
        } else if (policy === "top_modes") {
          retained = !isMissingSlot && im < (topK ?? 1);
        } else if (policy === "stride") {
          retained = !isMissingSlot && ic % Math.max(1, stride ?? 2) === 0;
        } else {
          retained = false;
        }
        fieldRetainedMask[idx] = retained ? 1 : 0;
      }
    }
  }

  const overlapPrevAxis0 = new Float32Array((caseCount - 1) * kCount * modeCount);
  overlapPrevAxis0.fill(0.94);
  // Low overlap across switching boundary edge (case 1 -> 2, edge index 1)
  for (let ik = 0; ik < kCount; ik += 1) {
    for (let im = 0; im < modeCount; im += 1) {
      overlapPrevAxis0[(1 * kCount + ik) * modeCount + im] = 0.12;
    }
  }

  const overlapPrevK = new Float32Array(caseCount * Math.max(0, kCount - 1) * modeCount);
  overlapPrevK.fill(0.91);

  return {
    header: {
      version: 1,
      flags: (kCount > 1 ? 1 : 0) | 2 | 4 | 8 | (partial ? 16 : 0),
      hasKAxis: kCount > 1,
      hasTracking: true,
      hasSwitchingBoundaries: true,
      hasPlaquetteHolonomy: kCount > 1,
      isPartial: partial,
      axisCount: 1,
      columnCount: 17,
      caseCount,
      kCount,
      modeCount,
      axis0Len: caseCount,
      metadataJsonLen: 128,
      metadataPaddedLen: 128,
      columnTableOffset: 192,
      dataOffset: 736,
      totalPayloadBytes: 2048,
    },
    datasetId: "ds_hyst_fmr_01",
    revision: 4,
    status: partial ? "partial" : "complete",
    topologyFingerprint: "sha256:nominal-mesh-fp-0001",
    invalidationScope: "equilibrium_fixed_mesh",
    fieldRetention: {
      policy,
      top_k: topK,
      stride,
      store_equilibrium_m: storeEquilibriumM,
    },
    axes: [
      {
        index: 0,
        name: "B_ext_x",
        siUnit: "A/m",
        displayUnit: "mT",
        shape: [caseCount],
        componentsPerEntry: 1,
        values: bValuesSi,
      },
    ],
    switchingBoundaries: [
      {
        axis_index: 0,
        between_samples: [1, 2],
        max_delta_m: 1.62,
        antiparallel_triggered: true,
      },
    ],
    plaquetteHolonomy:
      kCount > 1
        ? [
            {
              axis0_index: 2,
              k_index: 1,
              kind: "nontrivial_permutation_holonomy",
              detail: "swap(0,1)",
            },
          ]
        : [],
    columns: [],
    kVec,
    kPathS,
    mAvg,
    eTotalJ,
    maxTorqueAPerM,
    freqHz,
    linewidthHz,
    etaFmr,
    blsIntensity,
    ipr,
    vGroupMPerS,
    ellipticity,
    branchId,
    overlapPrevAxis0,
    overlapPrevK,
    fieldRetainedMask,
  };
}

function makeManifestForCube(cube: DecodedParametricCube): ParametricCubeManifestResource {
  return {
    schema: "fullmag.parametric_cube.v1",
    dataset_id: cube.datasetId,
    sweep_node_id: "sweep_bias_field",
    revision: cube.revision,
    status: cube.status,
    etag: `"parametric-cube:${cube.datasetId}:r${cube.revision}"`,
    state_policy: "pipelined_continuation",
    invalidation_scope: cube.invalidationScope,
    field_retention: {
      policy: cube.fieldRetention.policy as "all" | "top_modes" | "stride" | "spectrum_only",
      top_k: cube.fieldRetention.top_k ?? null,
      stride: cube.fieldRetention.stride ?? null,
      store_equilibrium_m: cube.fieldRetention.store_equilibrium_m ?? true,
    },
    has_tracking: cube.header.hasTracking,
    case_count: cube.header.caseCount,
    completed_cases: cube.header.caseCount,
    failed_cases: 0,
    pending_cases: 0,
    failed_case_indices: [],
    k_count: cube.header.kCount,
    mode_count: cube.header.modeCount,
    retained_mode_field_chunks: 6,
    topology_fingerprint: cube.topologyFingerprint,
    nominal_mesh: {
      discretization: "fdm",
      node_count: 8,
      cell_count: 8,
      grid_shape: [2, 2, 2],
      topology_fingerprint: cube.topologyFingerprint ?? "sha256:nominal-mesh-fp-0001",
    },
    axes: cube.axes.map((ax) => ({
      index: ax.index,
      name: ax.name,
      si_unit: ax.siUnit,
      display_unit: ax.displayUnit,
      shape: [...ax.shape],
      components_per_entry: ax.componentsPerEntry,
      ordering: "declared",
    })),
    cases: Array.from({ length: cube.header.caseCount }, (_, i) => ({
      case_index: i,
      case_id: `case_${String(i).padStart(4, "0")}`,
      status: "completed",
      retained_mode_chunks: cube.fieldRetention.policy === "spectrum_only" ? 0 : 1,
      equilibrium_m_retained: cube.fieldRetention.store_equilibrium_m ?? true,
    })),
    switching_boundaries: cube.switchingBoundaries.map((b) => ({
      axis_index: b.axis_index,
      between_samples: [b.between_samples[0], b.between_samples[1]] as [number, number],
      max_delta_m: b.max_delta_m,
      antiparallel_triggered: b.antiparallel_triggered,
    })),
    plaquette_holonomy: cube.plaquetteHolonomy.map((h) => ({ ...h })),
    tensor_url: `/v2/sessions/current/analysis/parametric-cubes/${cube.datasetId}/tensor.bin`,
    mode_field_url: `/v2/sessions/current/analysis/parametric-cubes/${cube.datasetId}/mode-field`,
  };
}

function makeFmvpV2Bytes(
  quantityId: string,
  grid: [number, number, number],
  customValues?: Float32Array,
): ArrayBuffer {
  const pointCount = grid[0] * grid[1] * grid[2];
  const valueCount = pointCount * 3;
  const buf = new ArrayBuffer(48 + valueCount * 4);
  const bytes = new Uint8Array(buf);
  const view = new DataView(buf);
  bytes.set(new TextEncoder().encode("FMVP"), 0);
  view.setUint8(4, 2); // v2
  view.setUint8(5, 2); // float32
  view.setUint8(6, 3); // 3 components
  view.setUint32(8, 0, true);
  view.setUint32(12, valueCount, true);
  view.setUint32(16, grid[0], true);
  view.setUint32(20, grid[1], true);
  view.setUint32(24, grid[2], true);
  bytes.set(new TextEncoder().encode(quantityId.slice(0, 20)), 28);
  for (let i = 0; i < valueCount; i += 1) {
    const val = customValues ? (customValues[i] ?? 0) : (i + 1) * 0.1;
    view.setFloat32(48 + i * 4, val, true);
  }
  return buf;
}

function makeTestKernel(options: {
  readonly api: ControlRoomApi;
  readonly analysisContext?: ReturnType<typeof createAnalysisContextStore>;
  readonly derivedDatasets?: ReturnType<typeof createDerivedDatasetRegistry>;
  readonly seedSession?: boolean;
}): KernelApi {
  const bus = new EventBus<KernelEventMap>();
  const resources = new ResourceInvalidationController(bus);
  const diagnosticRecorder = new DiagnosticRecorderController({ config: { enabled: false } });
  const scope = options.api.resourceCacheScope;

  if (options.seedSession !== false) {
    sharedResourceRuntimeStore.updateData(
      resourceRuntimeKeyForClientScope(SESSION_STATUS_RESOURCE_KEY, scope),
      {
        session: {
          session_id: "sess-param-1",
          session_epoch: "sess-param-1@1",
          request_scope_epoch: "inst-1:1",
        },
        domain: { discretization: "fdm" },
        capabilities: { binary_fields: true, explicit_topology: false },
        resources: {},
        run: null,
      },
      1,
    );
    sharedResourceRuntimeStore.updateData(
      resourceRuntimeKeyForClientScope(SESSIONS_PATH, scope),
      {
        schema_version: "2.0.0",
        sessions: [
          {
            current: true,
            name: "parametric-test",
            session_id: "sess-param-1",
            status: "running",
          },
        ],
      },
      1,
    );
  }

  return {
    api: options.api,
    bus,
    diagnosticRecorder,
    resources,
    analysisContext: options.analysisContext ?? createAnalysisContextStore(),
    derivedDatasets: options.derivedDatasets ?? createDerivedDatasetRegistry(),
  } as unknown as KernelApi;
}

function respondSessionStatusIfRequested(url: string): Response | null {
  if (url.endsWith("/v2/sessions")) {
    return new Response(
      JSON.stringify({
        schema_version: "2.0.0",
        sessions: [
          {
            current: true,
            name: "parametric-test",
            session_id: "sess-param-1",
            status: "running",
          },
        ],
      }),
      {
        status: 200,
        headers: {
          "content-type": "application/json",
          "x-api-contract-version": "1.0.0",
        },
      },
    );
  }
  if (url.endsWith("/v2/sessions/current/status")) {
    return new Response(
      JSON.stringify({
        session: {
          session_id: "sess-param-1",
          session_epoch: "sess-param-1@1",
          request_scope_epoch: "inst-1:1",
        },
        domain: { discretization: "fdm" },
        capabilities: { binary_fields: true, explicit_topology: false },
        resources: {},
        run: null,
      }),
      {
        status: 200,
        headers: {
          "content-type": "application/json",
          "x-api-contract-version": "1.0.0",
        },
      },
    );
  }
  return null;
}

function makeInitialLiveFieldRef(): ActiveResultFieldRef {
  return {
    id: "live-viewport-existing-mode",
    sourceId: "active-study:sess-param-1:run-1",
    sourceKind: "eigen-mode",
    discretization: "fdm",
    label: "Pre-existing Live 3D Mode (10.50 GHz)",
    datasetId: "ds_hyst_fmr_01",
    modeIndex: 0,
    frequencyHz: 10.5e9,
    representation: "phasor",
    showNodes: true,
    showArrows: false,
    plane: "xy",
    sliceFraction: 0.5,
  };
}

afterEach(() => {
  chartInstances.length = 0;
  sharedParametricCubeTensorStore.resetForTests();
  resetSharedResourceRuntimeStoreForTests();
  vi.restoreAllMocks();
});

describe("parametricWorkbenchModel pure slicing, hysteresis order, and retention/stale-mesh sync", () => {
  it("preserves descending hysteresis field scan order (+300 -> -300 mT) verbatim and breaks branches at SwitchingBoundary and NaN slots", () => {
    const cube = makeDescendingHysteresisCube({ partial: true });
    const extracted = extract1DTrackedBranchSeries(cube, {
      xAxis: { kind: "sweep_axis", axisIndex: 0 },
      fixedCaseIndex: 0,
      fixedKIndex: 2, // k=2 has a NaN slot at case 4, mode 1
      colorEncoding: "branch_id",
      useTrackedBranches: true,
    });

    // Descending scan order MUST be preserved verbatim (NEVER sorted ascending!)
    expect(extracted.xCoordsDisplay.map((v) => Math.round(v))).toEqual([
      300, 150, 0, -150, -300,
    ]);
    expect(extracted.isDescendingOrNonMonotonic).toBe(true);
    expect(extracted.xAxisDisplayUnit).toBe("mT");

    // SwitchingBoundary marker sits between case 1 (+150 mT) and case 2 (0 mT)
    expect(extracted.switchingBoundaryMarkers).toHaveLength(1);
    expect(extracted.switchingBoundaryMarkers[0]).toMatchObject({
      fromCaseIndex: 1,
      toCaseIndex: 2,
      maxDeltaM: 1.62,
      antiparallelTriggered: true,
    });
    expect(extracted.switchingBoundaryMarkers[0]!.xMidDisplay).toBeCloseTo(75, 4);

    // Branch 0 must split cleanly into 2 continuous segments across SwitchingBoundary [1, 2]:
    // Segment 0: cases [0, 1] (following swapped raw modeIndex=1 at case 1!)
    // Segment 1: cases [2, 3, 4]
    const branch0 = extracted.series.find((s) => s.branchId === 0)!;
    expect(branch0).toBeDefined();
    expect(branch0.segments).toHaveLength(2);
    expect(branch0.segments[0]!.map((p) => p.caseIndex)).toEqual([0, 1]);
    expect(branch0.segments[0]!.map((p) => p.modeIndex)).toEqual([0, 1]);
    expect(branch0.segments[1]!.map((p) => p.caseIndex)).toEqual([2, 3, 4]);
    // Null gap sentinel inserted between segments for ECharts connectNulls:false
    expect(branch0.points).toContain(null);

    // Branch 1 has a SwitchingBoundary break between 1 & 2 AND omits the NaN slot at case 4
    const branch1 = extracted.series.find((s) => s.branchId === 1)!;
    expect(branch1.segments).toHaveLength(2);
    expect(branch1.segments[0]!.map((p) => p.caseIndex)).toEqual([0, 1]);
    expect(branch1.segments[1]!.map((p) => p.caseIndex)).toEqual([2, 3]);
  });

  it("steps along tracked branch_id via ArrowLeft/ArrowRight and STOPS cleanly at SwitchingBoundary without jumping discontinuities", () => {
    const cube = makeDescendingHysteresisCube();
    const xAxis = { kind: "sweep_axis" as const, axisIndex: 0 };

    const start: ParametricPointSelection = {
      caseIndex: 0,
      kIndex: 0,
      modeIndex: 0,
      branchId: 0,
      freqHz: cube.freqHz![0]!,
      fieldRetained: true,
    };

    // Step right from case 0 -> case 1: follows branch 0 even though raw modeIndex swapped to 1!
    const step1 = stepAlongTrackedBranch(cube, start, 1, xAxis);
    expect(step1.moved).toBe(true);
    expect(step1.blockedBy).toBeNull();
    expect(step1.selection.caseIndex).toBe(1);
    expect(step1.selection.branchId).toBe(0);
    expect(step1.selection.modeIndex).toBe(1);

    // Step right from case 1 -> case 2 crosses SwitchingBoundary [1, 2]: MUST STOP!
    const stepBlocked = stepAlongTrackedBranch(cube, step1.selection, 1, xAxis);
    expect(stepBlocked.moved).toBe(false);
    expect(stepBlocked.blockedBy).toBe("switching_boundary");
    expect(stepBlocked.boundary?.between_samples).toEqual([1, 2]);
    expect(stepBlocked.selection.caseIndex).toBe(1);

    // Step left from case 2 -> case 1 also STOPS at SwitchingBoundary [1, 2]!
    const atCase2: ParametricPointSelection = {
      caseIndex: 2,
      kIndex: 0,
      modeIndex: 0,
      branchId: 0,
      freqHz: cube.freqHz![2 * 3 * 2]!,
      fieldRetained: true,
    };
    const stepLeftBlocked = stepAlongTrackedBranch(cube, atCase2, -1, xAxis);
    expect(stepLeftBlocked.moved).toBe(false);
    expect(stepLeftBlocked.blockedBy).toBe("switching_boundary");
    expect(stepLeftBlocked.selection.caseIndex).toBe(2);

    // Step right from case 2 -> case 3 succeeds cleanly
    const stepAfter = stepAlongTrackedBranch(cube, atCase2, 1, xAxis);
    expect(stepAfter.moved).toBe(true);
    expect(stepAfter.selection.caseIndex).toBe(3);
  });

  it("extracts 2D (B, k) map with NaN handling and coupled hysteresis strip aligned on descending B", () => {
    const cube = makeDescendingHysteresisCube({ partial: true });

    const map2d = extract2DParametricMap(cube, {
      modeOrBranchIndex: 1,
      useTrackedBranches: true,
      metric: "freq_ghz",
    });
    expect(map2d.xCoordsDisplay.map((v) => Math.round(v))).toEqual([300, 150, 0, -150, -300]);
    expect(map2d.yCoordsDisplay).toEqual([0, 5, 10]);
    expect(map2d.cells).toHaveLength(5 * 3);
    const missingCell = map2d.cells.find((c) => c.caseIndex === 4 && c.kIndex === 2);
    expect(missingCell?.value).toBeNull();
    expect(map2d.valueRange).not.toBeNull();
    expect(map2d.holonomyMarkers).toHaveLength(1);

    const strip = extractCoupledHysteresisStrip(cube, { observable: "mx" });
    expect(strip.xCoordsDisplay.map((v) => Math.round(v))).toEqual([300, 150, 0, -150, -300]);
    expect(strip.values[0]).toBeCloseTo(0.98, 4);
    expect(strip.values[2]).toBeCloseTo(-0.82, 4);
    expect(strip.switchingBoundaryMarkers).toHaveLength(1);
  });

  it("resolves Review Focus #3 retention omission and 409 stale_eigen_mode_mesh without clearing active viewport field", () => {
    const spectrumOnlyCube = makeDescendingHysteresisCube({
      policy: "spectrum_only",
      topK: null,
      storeEquilibriumM: true,
    });
    const omittedPoint: ParametricPointSelection = {
      caseIndex: 2,
      kIndex: 0,
      modeIndex: 1,
      branchId: 1,
      freqHz: 12e9,
      fieldRetained: false,
    };

    const retentionRes = resolvePointFieldSyncOutcome(spectrumOnlyCube, omittedPoint, {
      status: "idle",
    });
    expect(retentionRes.status).toBe("omitted_by_retention");
    expect(retentionRes.preserveExistingViewportField).toBe(true);
    expect(retentionRes.canFallbackEquilibriumM).toBe(true);
    expect(retentionRes.showMaterializeSingleModeCue).toBe(true);
    expect(retentionRes.retentionPolicySummary).toContain("spectrum_only");

    const staleRes = resolvePointFieldSyncOutcome(spectrumOnlyCube, { ...omittedPoint, fieldRetained: true }, {
      status: "conflict",
      conflict: {
        kind: "stale_eigen_mode_mesh",
        payload: {
          error_code: "stale_eigen_mode_mesh",
          dataset_id: "ds_hyst_fmr_01",
          expected_topology_fingerprint: "sha256:nominal-mesh-fp-0001",
          active_viewport_topology_fingerprint: "sha256:different-mesh-9999",
          message: "stale_eigen_mode_mesh: mesh mismatch",
        },
      },
    });
    expect(staleRes.status).toBe("stale_mesh");
    expect(staleRes.blockStaleMeshRender).toBe(true);
    expect(staleRes.preserveExistingViewportField).toBe(true);
    expect(staleRes.noticeMessage).toContain("stale_eigen_mode_mesh");
  });

  it("Blocker #3: reads multi-axis overlapPrevAxis0 using canonical flatEdgeAxis0Index (outerEdge * innerLen + innerPos) without transposition", () => {
    // 2-axis Cartesian cube: axis0Len = 3 (B), axis1Len = 2 (theta) -> caseCount = 6, kCount = 1, modeCount = 1
    const base = makeDescendingHysteresisCube({ policy: "all", kCount: 1 });
    const axis0Len = 3;
    const innerLen = 2;
    const caseCount = axis0Len * innerLen;
    const kCount = 1;
    const modeCount = 1;
    const bVals = new Float64Array([
      mTToAPerM(100), mTToAPerM(100),
      mTToAPerM(200), mTToAPerM(200),
      mTToAPerM(300), mTToAPerM(300),
    ]);
    const thetaVals = new Float64Array([0, 0.5, 0, 0.5, 0, 0.5]);
    const freqHz = new Float64Array([10e9, 10.5e9, 11e9, 11.5e9, 12e9, 12.5e9]);
    const branchId = new Int32Array([0, 0, 0, 0, 0, 0]);
    const overlapPrevAxis0 = new Float32Array((axis0Len - 1) * innerLen * kCount * modeCount);
    const multiCube: DecodedParametricCube = {
      ...base,
      header: {
        ...base.header,
        axisCount: 2,
        caseCount,
        kCount,
        modeCount,
        axis0Len,
        hasKAxis: false,
      },
      axes: [
        {
          index: 0,
          name: "B_ext_x",
          siUnit: "A/m",
          displayUnit: "mT",
          shape: [axis0Len],
          componentsPerEntry: 1,
          values: bVals,
        },
        {
          index: 1,
          name: "theta",
          siUnit: "rad",
          displayUnit: "deg",
          shape: [innerLen],
          componentsPerEntry: 1,
          values: thetaVals,
        },
      ],
      switchingBoundaries: [],
      plaquetteHolonomy: [],
      freqHz,
      linewidthHz: null,
      etaFmr: null,
      blsIntensity: null,
      ipr: null,
      vGroupMPerS: null,
      ellipticity: null,
      branchId,
      overlapPrevAxis0,
      overlapPrevK: null,
      fieldRetainedMask: null,
    };

    // Populate unique canonical overlap values via flatEdgeAxis0Index(cube, outerEdge, innerPos, k=0, m=0):
    // outerEdge=0, innerPos=0 -> 0.91; outerEdge=0, innerPos=1 -> 0.42
    // outerEdge=1, innerPos=0 -> 0.83; outerEdge=1, innerPos=1 -> 0.27
    overlapPrevAxis0[flatEdgeAxis0Index(multiCube, 0, 0, 0, 0)] = 0.91;
    overlapPrevAxis0[flatEdgeAxis0Index(multiCube, 0, 1, 0, 0)] = 0.42;
    overlapPrevAxis0[flatEdgeAxis0Index(multiCube, 1, 0, 0, 0)] = 0.83;
    overlapPrevAxis0[flatEdgeAxis0Index(multiCube, 1, 1, 0, 0)] = 0.27;

    // Extract slice along axis 0 for innerPos=0 (cases 0, 2, 4)
    const sliceInner0 = extract1DTrackedBranchSeries(multiCube, {
      xAxis: { kind: "sweep_axis", axisIndex: 0 },
      fixedCaseIndex: 0,
      fixedKIndex: 0,
      colorEncoding: "overlap_confidence",
      useTrackedBranches: true,
    });
    const pts0 = sliceInner0.series[0]!.segments[0]!;
    expect(pts0.map((p) => p.caseIndex)).toEqual([0, 2, 4]);
    expect(pts0[0]!.overlapConfidence).toBeCloseTo(1.0, 5);
    expect(pts0[1]!.overlapConfidence).toBeCloseTo(0.91, 5);
    expect(pts0[2]!.overlapConfidence).toBeCloseTo(0.83, 5);

    // Extract slice along axis 0 for innerPos=1 (cases 1, 3, 5)
    const sliceInner1 = extract1DTrackedBranchSeries(multiCube, {
      xAxis: { kind: "sweep_axis", axisIndex: 0 },
      fixedCaseIndex: 1,
      fixedKIndex: 0,
      colorEncoding: "overlap_confidence",
      useTrackedBranches: true,
    });
    const pts1 = sliceInner1.series[0]!.segments[0]!;
    expect(pts1.map((p) => p.caseIndex)).toEqual([1, 3, 5]);
    expect(pts1[0]!.overlapConfidence).toBeCloseTo(1.0, 5);
    expect(pts1[1]!.overlapConfidence).toBeCloseTo(0.42, 5);
    expect(pts1[2]!.overlapConfidence).toBeCloseTo(0.27, 5);
  });

  it("Blocker #6: aligns stride fallback retention with Rust should_retain_mode_field (outer axis0 stride + both endpoints + inner slices)", () => {
    const base = makeDescendingHysteresisCube({ policy: "stride", stride: 3, kCount: 1 });
    // Multi-axis: axis0Len = 5, innerLen = 2 -> caseCount = 10, fieldRetainedMask = null
    const strideCube: DecodedParametricCube = {
      ...base,
      header: {
        ...base.header,
        axisCount: 2,
        caseCount: 10,
        axis0Len: 5,
        kCount: 1,
        modeCount: 2,
      },
      fieldRetention: {
        policy: "stride",
        stride: 3,
        top_k: null,
        store_equilibrium_m: true,
      },
      fieldRetainedMask: null,
    };

    const retainedByCase = Array.from({ length: 10 }, (_, ci) =>
      isModeFieldRetained(strideCube, ci, 0, 0),
    );
    // outerIdx 0 (cases 0,1) -> true (0 % 3 == 0)
    // outerIdx 1 (cases 2,3) -> false
    // outerIdx 2 (cases 4,5) -> false
    // outerIdx 3 (cases 6,7) -> true (3 % 3 == 0)
    // outerIdx 4 (cases 8,9) -> true (final outer endpoint outerIdx + 1 === outerLen!)
    expect(retainedByCase).toEqual([
      true, true,
      false, false,
      false, false,
      true, true,
      true, true,
    ]);
  });

  it("Polish: untracked branch_id=-1 never collides with tracked branch_id=0, adaptive axis precision avoids label collapse, and buildParametricModeFieldRef reads the A/m axis", () => {
    const base = makeDescendingHysteresisCube({ policy: "all", kCount: 1 });
    // At case 0: mode 0 has branch_id = -1 (untracked), mode 1 has branch_id = 0 (tracked!).
    const branchId = new Int32Array(base.branchId!);
    const freqHz = new Float64Array(base.freqHz!);
    branchId[0] = -1;
    freqHz[0] = 5.0e9;
    branchId[1] = 0;
    freqHz[1] = 14.5e9;

    // Also test small-step Tesla axis [0.01, 0.04, 0.07, 0.10, 0.13] T on axis 1 (with temperature on axis 0)
    const smallTeslaValues = new Float64Array([0.01, 0.04, 0.07, 0.10, 0.13].map((t) => t / MU_0));
    const cube: DecodedParametricCube = {
      ...base,
      branchId,
      freqHz,
      axes: [
        {
          index: 0,
          name: "B_ext_x",
          siUnit: "A/m",
          displayUnit: "T",
          shape: [5],
          componentsPerEntry: 1,
          values: smallTeslaValues,
        },
      ],
    };

    const extracted = extract1DTrackedBranchSeries(cube, {
      xAxis: { kind: "sweep_axis", axisIndex: 0 },
      fixedCaseIndex: 0,
      fixedKIndex: 0,
      colorEncoding: "branch_id",
      useTrackedBranches: true,
    });
    const branch0 = extracted.series.find((s) => s.branchId === 0)!;
    // Case 0 MUST match mode 1 (14.5 GHz, branch_id=0), NOT mode 0 (5.0 GHz, branch_id=-1)!
    const case0Pt = branch0.segments[0]!.find((p) => p.caseIndex === 0)!;
    expect(case0Pt.modeIndex).toBe(1);
    expect(case0Pt.freqGHz).toBeCloseTo(14.5, 4);

    // Adaptive tick labels do NOT collapse 0.01 T and 0.04 T to "0.0"
    expect(resolveAxisLabelPrecision([0.01, 0.04, 0.07], 1)).toBe(2);
    expect(extracted.xLabels.slice(0, 3)).toEqual(["0.01", "0.04", "0.07"]);

    // buildParametricModeFieldRef reads fieldValueT from the A/m axis even when axis 0 is temperature
    const multiAxisCube: DecodedParametricCube = {
      ...cube,
      axes: [
        {
          index: 0,
          name: "T",
          siUnit: "K",
          displayUnit: "K",
          shape: [5],
          componentsPerEntry: 1,
          values: new Float64Array([100, 150, 200, 250, 300]),
        },
        {
          index: 1,
          name: "B_ext_z",
          siUnit: "A/m",
          displayUnit: "T",
          shape: [5],
          componentsPerEntry: 1,
          values: smallTeslaValues,
        },
      ],
    };
    const fieldRef = buildParametricModeFieldRef({
      cube: multiAxisCube,
      selection: {
        caseIndex: 1,
        kIndex: 0,
        modeIndex: 0,
        branchId: 0,
        freqHz: 11e9,
        fieldRetained: true,
      },
      fieldKind: "eigenmode_dm",
      view: "real",
      phaseRad: 0,
      sourceId: "active-study:s:r",
      payloadLeaseId: "lease-1",
    });
    expect(fieldRef.fieldValueT).toBeCloseTo(0.04, 5);
  });
});

describe("ParametricModeWorkbench UI, 60 FPS local pivoting, and live 3D WebGL sync", () => {
  it("renders PivotBar, 1D BranchChart, 2D Heatmap, and CoupledHysteresisStrip (1 ScientificEChart per card) with ZERO HTTP calls while scrubbing sliders", async () => {
    const dom = installSimulationPreparationTestDom();
    const cube = makeDescendingHysteresisCube({ policy: "top_modes", topK: 1 });
    const manifest = makeManifestForCube(cube);
    const fetchSpy = vi.fn(async () => new Response(null, { status: 404 }));
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      fetchImpl: fetchSpy,
      binaryDecodeScheduler: async ({ buffer, decodeInline }) => decodeInline(buffer),
    });
    const analysisContext = createAnalysisContextStore();
    const derivedDatasets = createDerivedDatasetRegistry();
    const kernel = makeTestKernel({ api, analysisContext, derivedDatasets });

    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ParametricModeWorkbench
              cube={cube}
              manifest={manifest}
              analysisContext={analysisContext}
              derivedRegistry={derivedDatasets}
            />
          </KernelContext.Provider>,
        );
      });

      // All 4 major sections present
      expect(container.querySelector('[data-slot="parametric-pivot-bar"]')).not.toBeNull();
      expect(container.querySelector('[data-slot="parametric-branch-chart-card"]')).not.toBeNull();
      expect(container.querySelector('[data-slot="parametric-2d-heatmap-card"]')).not.toBeNull();
      expect(container.querySelector('[data-slot="parametric-hysteresis-strip-card"]')).not.toBeNull();

      // Strictly 1 ScientificEChart per chart card (3 total: 1D branch + 2D heatmap + hysteresis strip)
      const chartHosts = container.querySelectorAll('[data-slot="scientific-echart"]');
      expect(chartHosts.length).toBe(3);

      // Plaquette holonomy badge rendered
      expect(container.querySelector('[data-slot="holonomy-badge"]')).not.toBeNull();

      // Scrub the k-index slider locally -> ZERO HTTP calls!
      const kSlider = findElement(
        container,
        (el) => el.getAttribute("data-slot") === "parametric-slider-k",
        "k dimension slider",
      ) as unknown as HTMLInputElement;
      await act(async () => {
        kSlider.value = "2";
        kSlider.dispatchEvent(new TestEvent("input", { bubbles: true }));
        kSlider.dispatchEvent(new TestEvent("change", { bubbles: true }));
      });
      expect(kSlider.value).toBe("2");

      // Change color encoding locally -> ZERO HTTP calls!
      const colorSelect = findElement(
        container,
        (el) => el.getAttribute("data-slot") === "parametric-color-encoding",
        "color encoding select",
      ) as unknown as HTMLSelectElement;
      await act(async () => {
        colorSelect.value = "eta_fmr";
        colorSelect.dispatchEvent(new TestEvent("change", { bubbles: true }));
      });

      // Switch X-Axis to k_axis -> scrub B slider locally -> ZERO HTTP calls!
      const xAxisKButton = findElement(
        container,
        (el) => el.getAttribute("data-slot") === "parametric-xaxis-k",
        "k x-axis button",
      );
      await act(async () => {
        xAxisKButton.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      expect(xAxisKButton.getAttribute("aria-pressed")).toBe("true");
      const bSlider = findElement(
        container,
        (el) => el.getAttribute("data-slot") === "parametric-slider-axis-0",
        "B dimension slider",
      ) as unknown as HTMLInputElement;
      await act(async () => {
        bSlider.value = "3";
        bSlider.dispatchEvent(new TestEvent("input", { bubbles: true }));
        bSlider.dispatchEvent(new TestEvent("change", { bubbles: true }));
      });
      expect(bSlider.value).toBe("3");

      expect(fetchSpy).not.toHaveBeenCalled();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("loads FMVP slice on retained point click and updates analysisContextStore.setActiveResultFieldRef with a payload resolvable by SpatialModeViewerPane", async () => {
    const dom = installSimulationPreparationTestDom();
    const cube = makeDescendingHysteresisCube({ policy: "top_modes", topK: 1 });
    const manifest = makeManifestForCube(cube);
    const modeFieldUrls: string[] = [];
    const modeFieldCache = new ParametricModeFieldLruCache(8);

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      binaryDecodeScheduler: async ({ buffer, decodeInline }) => decodeInline(buffer),
      fetchImpl: async (input) => {
        const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
        const sessionResp = respondSessionStatusIfRequested(url);
        if (sessionResp) return sessionResp;
        modeFieldUrls.push(url);
        return new Response(makeFmvpV2Bytes("eigenmode_dm", [2, 2, 2]), {
          status: 200,
          headers: {
            "content-type": "application/octet-stream",
            etag: '"fmvp-c0-k0-m0"',
            "x-fullmag-mesh-topology-hash": "sha256:nominal-mesh-fp-0001",
          },
        });
      },
    });
    const analysisContext = createAnalysisContextStore();
    const derivedDatasets = createDerivedDatasetRegistry();
    const kernel = makeTestKernel({ api, analysisContext, derivedDatasets });

    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ParametricModeWorkbench
              cube={cube}
              manifest={manifest}
              analysisContext={analysisContext}
              derivedRegistry={derivedDatasets}
              modeFieldCache={modeFieldCache}
            />
          </KernelContext.Provider>,
        );
      });

      // Wait for ECharts dynamic import & click binding on the 1D Branch Chart (first chart instance)
      await vi.waitFor(() => {
        expect(chartInstances.length).toBeGreaterThanOrEqual(1);
        expect(chartInstances[0]!.handlers.has("click")).toBe(true);
      });

      // Simulate clicking point (caseIndex=0, kIndex=0, modeIndex=0 -> fieldRetained=true)
      await act(async () => {
        chartInstances[0]!.handlers.get("click")!({
          seriesIndex: 0,
          dataIndex: 0,
          value: [300, 14.0],
          seriesId: "branch-0",
          seriesName: "Branch 0",
        });
      });

      await vi.waitFor(() => {
        expect(analysisContext.get().activeResultFieldRef).not.toBeNull();
      });

      expect(modeFieldUrls).toHaveLength(1);
      expect(modeFieldUrls[0]).toContain("/mode-field?");
      expect(modeFieldUrls[0]).toContain("case_index=0");
      expect(modeFieldUrls[0]).toContain("mode_index=0");

      const ref = analysisContext.get().activeResultFieldRef!;
      expect(ref.sourceKind).toBe("eigen-mode");
      expect(ref.datasetId).toBe("ds_hyst_fmr_01");
      expect(ref.modeIndex).toBe(0);
      expect(ref.pointId).toBe(0);
      expect(ref.payloadLeaseId).toBeTruthy();

      // Verify leased payload resolves directly into SpatialModeFieldData for the live 3D WebGL viewport!
      const leased = derivedDatasets.getPayload(ref.payloadLeaseId!);
      const spatialData = resolveSpatialFieldDataFromPayload(leased, ref);
      expect(spatialData).not.toBeNull();
      expect(spatialData?.kind).toBe("fdm-grid");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("Review Focus #3: clicking an omitted (fieldRetained=false) point NEVER clears activeResultFieldRef, shows retention notice, and allows Show equilibrium m₀(B) fallback", async () => {
    const dom = installSimulationPreparationTestDom();
    const cube = makeDescendingHysteresisCube({
      policy: "top_modes",
      topK: 1,
      storeEquilibriumM: true,
    });
    const manifest = makeManifestForCube(cube);
    const modeFieldCache = new ParametricModeFieldLruCache(8);
    const requestedUrls: string[] = [];

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      binaryDecodeScheduler: async ({ buffer, decodeInline }) => decodeInline(buffer),
      fetchImpl: async (input) => {
        const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
        const sessionResp = respondSessionStatusIfRequested(url);
        if (sessionResp) return sessionResp;
        requestedUrls.push(url);
        if (url.includes("field_kind=equilibrium_m")) {
          return new Response(makeFmvpV2Bytes("m", [2, 2, 2]), {
            status: 200,
            headers: {
              "content-type": "application/octet-stream",
              etag: '"fmvp-eq-c0"',
              "x-fullmag-mesh-topology-hash": "sha256:nominal-mesh-fp-0001",
            },
          });
        }
        return new Response(null, { status: 404 });
      },
    });

    const initialLiveRef = makeInitialLiveFieldRef();
    const analysisContext = createAnalysisContextStore({
      activeResultFieldRef: initialLiveRef,
    });
    const setFieldRefSpy = vi.spyOn(analysisContext, "setActiveResultFieldRef");
    const derivedDatasets = createDerivedDatasetRegistry();
    const kernel = makeTestKernel({ api, analysisContext, derivedDatasets });
    const onMaterializeSingleMode = vi.fn();

    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ParametricModeWorkbench
              cube={cube}
              manifest={manifest}
              analysisContext={analysisContext}
              derivedRegistry={derivedDatasets}
              modeFieldCache={modeFieldCache}
              onMaterializeSingleMode={onMaterializeSingleMode}
            />
          </KernelContext.Provider>,
        );
      });

      await vi.waitFor(() => {
        expect(chartInstances.length).toBeGreaterThanOrEqual(1);
        expect(chartInstances[0]!.handlers.has("click")).toBe(true);
      });

      // Click Branch 1 at caseIndex=0, modeIndex=1 -> fieldRetained === false under top_modes (top_k=1)
      await act(async () => {
        chartInstances[0]!.handlers.get("click")!({
          seriesIndex: 1,
          dataIndex: 0,
          value: [300, 17.4],
          seriesId: "branch-1",
          seriesName: "Branch 1",
        });
      });

      // CRITICAL: MUST NEVER call setActiveResultFieldRef(null); existing live 3D WebGL ref stays intact!
      expect(setFieldRefSpy).not.toHaveBeenCalledWith(null);
      expect(analysisContext.get().activeResultFieldRef).toBe(initialLiveRef);
      // Zero unnecessary eigenmode_dm network request when mask already knows it is omitted!
      expect(requestedUrls).toHaveLength(0);

      // Retention banner with policy notice + Materialize cue + Show equilibrium m₀(B) button
      const banner = findElement(
        container,
        (el) => el.getAttribute("data-slot") === "parametric-retention-banner",
        "retention notice banner",
      );
      expect(banner.textContent).toContain("top_modes");

      const materializeBtn = findElement(
        container,
        (el) => el.getAttribute("data-slot") === "parametric-materialize-mode-btn",
        "materialize single mode button",
      );
      await act(async () => {
        materializeBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      expect(onMaterializeSingleMode).toHaveBeenCalledWith(
        expect.objectContaining({ caseIndex: 0, modeIndex: 1, fieldRetained: false }),
      );

      // Clicking "Show equilibrium m₀(B)" fetches equilibrium_m and updates activeResultFieldRef!
      const eqBtn = findElement(
        container,
        (el) => el.getAttribute("data-slot") === "parametric-show-equilibrium-btn",
        "show equilibrium m0 button",
      );
      await act(async () => {
        eqBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });

      await vi.waitFor(() => {
        expect(analysisContext.get().activeResultFieldRef?.sourceKind).toBe("hysteresis-step");
      });
      expect(requestedUrls.some((u) => u.includes("field_kind=equilibrium_m"))).toBe(true);
      expect(analysisContext.get().activeResultFieldRef?.quantityId).toBe("m");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("handles 409 stale_eigen_mode_mesh by blocking stale slice render, preserving charts and existing live ref, and rendering an actionable alert banner", async () => {
    const dom = installSimulationPreparationTestDom();
    const cube = makeDescendingHysteresisCube({ policy: "all", topK: null });
    const manifest = makeManifestForCube(cube);
    const modeFieldCache = new ParametricModeFieldLruCache(8);

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      binaryDecodeScheduler: async ({ buffer, decodeInline }) => decodeInline(buffer),
      fetchImpl: async (input) => {
        const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
        const sessionResp = respondSessionStatusIfRequested(url);
        if (sessionResp) return sessionResp;
        return new Response(
          JSON.stringify({
            error_code: "stale_eigen_mode_mesh",
            dataset_id: "ds_hyst_fmr_01",
            expected_topology_fingerprint: "sha256:nominal-mesh-fp-0001",
            active_viewport_topology_fingerprint: "sha256:mutated-viewport-9999",
            message:
              "stale_eigen_mode_mesh: persisted parametric cube mesh identity does not match the active session viewport mesh.",
          }),
          {
            status: 409,
            headers: { "content-type": "application/json" },
          },
        );
      },
    });

    const initialLiveRef = makeInitialLiveFieldRef();
    const analysisContext = createAnalysisContextStore({
      activeResultFieldRef: initialLiveRef,
    });
    const derivedDatasets = createDerivedDatasetRegistry();
    const kernel = makeTestKernel({ api, analysisContext, derivedDatasets });
    const onReselectMesh = vi.fn();

    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ParametricModeWorkbench
              cube={cube}
              manifest={manifest}
              analysisContext={analysisContext}
              derivedRegistry={derivedDatasets}
              modeFieldCache={modeFieldCache}
              onReselectMesh={onReselectMesh}
            />
          </KernelContext.Provider>,
        );
      });

      await vi.waitFor(() => {
        expect(chartInstances.length).toBeGreaterThanOrEqual(1);
        expect(chartInstances[0]!.handlers.has("click")).toBe(true);
      });

      await act(async () => {
        chartInstances[0]!.handlers.get("click")!({
          seriesIndex: 0,
          dataIndex: 0,
          value: [300, 14.0],
          seriesId: "branch-0",
          seriesName: "Branch 0",
        });
      });

      await vi.waitFor(() => {
        expect(
          container.querySelector('[data-slot="parametric-stale-mesh-banner"]'),
        ).not.toBeNull();
      });

      const alertBanner = container.querySelector('[data-slot="parametric-stale-mesh-banner"]')!;
      expect(alertBanner.getAttribute("role")).toBe("alert");
      expect(alertBanner.textContent).toContain("stale_eigen_mode_mesh");
      // Existing live ref NOT replaced by stale slice
      expect(analysisContext.get().activeResultFieldRef).toBe(initialLiveRef);
      // Charts stay intact!
      expect(container.querySelectorAll('[data-slot="scientific-echart"]').length).toBe(3);

      const reselectBtn = findElement(
        container,
        (el) => el.getAttribute("data-slot") === "parametric-reselect-mesh-btn",
        "reselect mesh button",
      );
      await act(async () => {
        reselectBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      expect(onReselectMesh).toHaveBeenCalledTimes(1);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("handles server-returned 409 mode_field_omitted_by_retention without wiping existing live activeResultFieldRef and supports keyboard ArrowRight stopping at SwitchingBoundary", async () => {
    const dom = installSimulationPreparationTestDom();
    const cube = makeDescendingHysteresisCube({ policy: "all", topK: null });
    const manifest = makeManifestForCube(cube);
    const modeFieldCache = new ParametricModeFieldLruCache(8);

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      binaryDecodeScheduler: async ({ buffer, decodeInline }) => decodeInline(buffer),
      fetchImpl: async (input) => {
        const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
        const sessionResp = respondSessionStatusIfRequested(url);
        if (sessionResp) return sessionResp;
        if (url.includes("case_index=1")) {
          return new Response(
            JSON.stringify({
              error_code: "mode_field_omitted_by_retention",
              dataset_id: "ds_hyst_fmr_01",
              case_index: 1,
              k_index: 0,
              mode_index: 1,
              retention_policy: { policy: "stride", stride: 2, store_equilibrium_m: true },
              message: "3D eigenmode field omitted by stride=2 retention policy.",
            }),
            { status: 409, headers: { "content-type": "application/json" } },
          );
        }
        return new Response(makeFmvpV2Bytes("eigenmode_dm", [2, 2, 2]), {
          status: 200,
          headers: {
            "content-type": "application/octet-stream",
            etag: '"fmvp-c0-k0-m0"',
          },
        });
      },
    });

    const analysisContext = createAnalysisContextStore();
    const setFieldRefSpy = vi.spyOn(analysisContext, "setActiveResultFieldRef");
    const derivedDatasets = createDerivedDatasetRegistry();
    const kernel = makeTestKernel({ api, analysisContext, derivedDatasets });

    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ParametricModeWorkbench
              cube={cube}
              manifest={manifest}
              analysisContext={analysisContext}
              derivedRegistry={derivedDatasets}
              modeFieldCache={modeFieldCache}
            />
          </KernelContext.Provider>,
        );
      });

      await vi.waitFor(() => {
        expect(chartInstances.length).toBeGreaterThanOrEqual(1);
        expect(chartInstances[0]!.handlers.has("click")).toBe(true);
      });

      // Click case 0 -> loads real FMVP slice into activeResultFieldRef
      await act(async () => {
        chartInstances[0]!.handlers.get("click")!({
          seriesIndex: 0,
          dataIndex: 0,
          value: [300, 14.0],
          seriesId: "branch-0",
          seriesName: "Branch 0",
        });
      });

      await vi.waitFor(() => {
        expect(analysisContext.get().activeResultFieldRef?.pointId).toBe(0);
      });
      const liveRefAtCase0 = analysisContext.get().activeResultFieldRef!;

      // Press ArrowRight on chart card -> steps along branch 0 to case 1 (where server returns 409 stride omission!)
      const chartCard = findElement(
        container,
        (el) => el.getAttribute("data-slot") === "parametric-branch-chart-card",
        "branch chart card",
      );
      await act(async () => {
        const keyEvt = new TestEvent("keydown", { bubbles: true, cancelable: true }) as unknown as {
          key: string;
        };
        keyEvt.key = "ArrowRight";
        chartCard.dispatchEvent(keyEvt as unknown as Event);
      });

      await vi.waitFor(() => {
        expect(container.querySelector('[data-slot="parametric-retention-banner"]')).not.toBeNull();
      });
      // Review Focus #3: live 3D buffer at case 0 MUST NOT be wiped by server 409 omission!
      expect(setFieldRefSpy).not.toHaveBeenCalledWith(null);
      expect(analysisContext.get().activeResultFieldRef).toBe(liveRefAtCase0);
      expect(container.querySelector('[data-slot="parametric-retention-banner"]')?.textContent).toContain("stride");

      // Press ArrowRight again at case 1 -> MUST STOP at SwitchingBoundary [1, 2]!
      await act(async () => {
        const keyEvt = new TestEvent("keydown", { bubbles: true, cancelable: true }) as unknown as {
          key: string;
        };
        keyEvt.key = "ArrowRight";
        chartCard.dispatchEvent(keyEvt as unknown as Event);
      });

      const stepNotice = findElement(
        container,
        (el) => el.getAttribute("data-slot") === "parametric-step-notice",
        "switching boundary step notice",
      );
      expect(stepNotice.textContent).toContain("SwitchingBoundary");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("integrates into analysis-eigensolve and analysis-dispersion plugins when parametricCubeDatasetId is active (including live FMPC01 resource loading)", async () => {
    expect(eigensolveAnalysisPlugin.acceptsDatasetKinds).toContain("parametric_cube");
    expect(dispersionAnalysisPlugin.acceptsDatasetKinds).toContain("parametric_cube");

    // Cross-language Rust-emitted FMPC01 payload (ds_xlang_01, 2 cases x 2 k x 2 modes).
    const rustFmpc01Base64 =
      "Rk1QQzAxAQAPAAEAEQAAAAIAAAACAAAAAgAAAKUGAACoBgAA6AYAAAgJAAAAAAAAEAsAAAAAAAAAAAAAAAAAAHsiZGF0YXNldF9pZCI6ImRzX3hsYW5nXzAxIiwicmV2aXNpb24iOjMsInN0YXR1cyI6ImNvbXBsZXRlIiwidG9wb2xvZ3lfZmluZ2VycHJpbnQiOiJzaGEyNTY6YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OSIsImludmFsaWRhdGlvbl9zY29wZSI6ImVxdWlsaWJyaXVtX2ZpeGVkX21lc2giLCJmaWVsZF9yZXRlbnRpb24iOnsicG9saWN5IjoidG9wX21vZGVzIiwidG9wX2siOjEsInN0b3JlX2VxdWlsaWJyaXVtX20iOnRydWV9LCJheGVzIjpbeyJuYW1lIjoiQl9leHRfeCIsInNpX3VuaXQiOiJBL20iLCJkaXNwbGF5X3VuaXQiOiJUIiwic2hhcGUiOlsyXX1dLCJjb2x1bW5zIjpbeyJpbmRleCI6MCwibmFtZSI6IkJfZXh0X3giLCJzZW1hbnRpY19pZCI6MSwic2lfdW5pdCI6IkEvbSJ9LHsiaW5kZXgiOjEsIm5hbWUiOiJrX3ZlYyIsInNlbWFudGljX2lkIjoyLCJzaV91bml0IjoicmFkL20ifSx7ImluZGV4IjoyLCJuYW1lIjoia19wYXRoX3MiLCJzZW1hbnRpY19pZCI6Mywic2lfdW5pdCI6InJhZC9tIn0seyJpbmRleCI6MywibmFtZSI6Im1fYXZnIiwic2VtYW50aWNfaWQiOjEwLCJzaV91bml0IjoiMSJ9LHsiaW5kZXgiOjQsIm5hbWUiOiJlX3RvdGFsX2oiLCJzZW1hbnRpY19pZCI6MTEsInNpX3VuaXQiOiJKIn0seyJpbmRleCI6NSwibmFtZSI6Im1heF90b3JxdWVfYV9wZXJfbSIsInNlbWFudGljX2lkIjoxMiwic2lfdW5pdCI6IkEvbSJ9LHsiaW5kZXgiOjYsIm5hbWUiOiJmcmVxX2h6Iiwic2VtYW50aWNfaWQiOjIwLCJzaV91bml0IjoiSHoifSx7ImluZGV4Ijo3LCJuYW1lIjoibGluZXdpZHRoX2h6Iiwic2VtYW50aWNfaWQiOjIxLCJzaV91bml0IjoiSHoifSx7ImluZGV4Ijo4LCJuYW1lIjoiZXRhX2ZtciIsInNlbWFudGljX2lkIjoyMiwic2lfdW5pdCI6IjEifSx7ImluZGV4Ijo5LCJuYW1lIjoiYmxzX2ludGVuc2l0eSIsInNlbWFudGljX2lkIjoyMywic2lfdW5pdCI6IjEifSx7ImluZGV4IjoxMCwibmFtZSI6ImlwciIsInNlbWFudGljX2lkIjoyNCwic2lfdW5pdCI6IjEifSx7ImluZGV4IjoxMSwibmFtZSI6InZfZ3JvdXBfbV9wZXJfcyIsInNlbWFudGljX2lkIjoyNSwic2lfdW5pdCI6Im0vcyJ9LHsiaW5kZXgiOjEyLCJuYW1lIjoiZWxsaXB0aWNpdHkiLCJzZW1hbnRpY19pZCI6MjYsInNpX3VuaXQiOiIxIn0seyJpbmRleCI6MTMsIm5hbWUiOiJicmFuY2hfaWQiLCJzZW1hbnRpY19pZCI6MzAsInNpX3VuaXQiOiIxIn0seyJpbmRleCI6MTQsIm5hbWUiOiJvdmVybGFwX3ByZXZfYXhpczAiLCJzZW1hbnRpY19pZCI6MzEsInNpX3VuaXQiOiIxIn0seyJpbmRleCI6MTUsIm5hbWUiOiJvdmVybGFwX3ByZXZfayIsInNlbWFudGljX2lkIjozMiwic2lfdW5pdCI6IjEifSx7ImluZGV4IjoxNiwibmFtZSI6ImZpZWxkX3JldGFpbmVkX21hc2siLCJzZW1hbnRpY19pZCI6MzMsInNpX3VuaXQiOiIxIn1dLCJzd2l0Y2hpbmdfYm91bmRhcmllcyI6W3siYXhpc19pbmRleCI6MCwiYmV0d2Vlbl9zYW1wbGVzIjpbMCwxXSwibWF4X2RlbHRhX20iOjAuNzUsImFudGlwYXJhbGxlbF90cmlnZ2VyZWQiOmZhbHNlfV0sInBsYXF1ZXR0ZV9ob2xvbm9teSI6W3siYXhpczBfaW5kZXgiOjAsImtfaW5kZXgiOjAsImtpbmQiOiJub250cml2aWFsX3Blcm11dGF0aW9uX2hvbG9ub215IiwiZGV0YWlsIjoic3dhcCgwLDEpIn1dfQAAAAEAAQABAAAAAAAAAAAAAAAQAAAAAAAAAAIAAAAAAAAAAgABBgMAAAAQAAAAAAAAADAAAAAAAAAAAgAAAAAAAAADAAEGAQAAAEAAAAAAAAAAEAAAAAAAAAACAAAAAAAAAAoAAQEDAAAAUAAAAAAAAAAwAAAAAAAAAAIAAAAAAAAACwABAQEAAACAAAAAAAAAABAAAAAAAAAAAgAAAAAAAAAMAAEBAQAAAJAAAAAAAAAAEAAAAAAAAAACAAAAAAAAABQAAQMBAAAAoAAAAAAAAABAAAAAAAAAAAgAAAAAAAAAFQABAwEAAADgAAAAAAAAAEAAAAAAAAAACAAAAAAAAAAWAAIDAQAAACABAAAAAAAAIAAAAAAAAAAIAAAAAAAAABcAAgMBAAAAQAEAAAAAAAAgAAAAAAAAAAgAAAAAAAAAGAACAwEAAABgAQAAAAAAACAAAAAAAAAACAAAAAAAAAAZAAIDAQAAAIABAAAAAAAAIAAAAAAAAAAIAAAAAAAAABoAAgMBAAAAoAEAAAAAAAAgAAAAAAAAAAgAAAAAAAAAHgADAwEAAADAAQAAAAAAACAAAAAAAAAACAAAAAAAAAAfAAIEAQAAAOABAAAAAAAAEAAAAAAAAAAEAAAAAAAAACAAAgUBAAAA8AEAAAAAAAAQAAAAAAAAAAQAAAAAAAAAIQAFAwEAAAAAAgAAAAAAAAgAAAAAAAAACAAAAAAAAAAAAAAAAECPQAAAAAAAQJ9AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADicbEEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAOJxsQWZmZmZmZu4/AAAAAAAAAAAAAAAAAAAAADMzMzMzM+s/mpmZmZmZqT8AAAAAAAAAAH/3r2fAyqG8f/evZ8DKsbwtQxzr4jbqPi1DHOviNvo+rvkBIF+g8kGu+QG0lBfzQa75Aeh2SPdBrvkBfKy/90FrfgA8U0wQQmt+AKEgahBCa34ALll2EUJrfgCTJpQRQjzdmh84nGxBPN2aHwzNbEE83ZofgIRuQTzdmh9UtW5Bnm7ND4TXd0Gebs0P7u93QZ5uzQ+oy3hBnm7NDxLkeEGamVk/zcxMP5qZWT/NzEw/mplZP83MTD+amVk/zcxMPz0K1z49Ctc+ZmbmPmZm5j49Ctc+PQrXPmZm5j5mZuY+AAAAPnE9Cj4AAAA+cT0KPgAAAD5xPQo+AAAAPnE9Cj4AEJZEABCWRAA4mUQAOJlEABCWRAAQlkQAOJlEADiZRDMzsz6kcL0+MzOzPqRwvT4zM7M+pHC9PjMzsz6kcL0+CgAAAAsAAAAKAAAACwAAAAoAAAALAAAACgAAAAsAAABI4Xo/w/VoP4/CdT8K12M/MzNzP2ZmZj/Xo3A/rkdhPwEAAQABAAEA";
    const buf = Buffer.from(rustFmpc01Base64, "base64");
    const fmpcBytes = buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength);

    const dom = installSimulationPreparationTestDom();
    const prevHtmlInput = (globalThis.window as unknown as Record<string, unknown>).HTMLInputElement;
    (globalThis.window as unknown as Record<string, unknown>).HTMLInputElement = (
      globalThis as unknown as Record<string, unknown>
    ).HTMLElement;
    const originalCreateElement = dom.document.createElement.bind(dom.document);
    dom.document.createElement = ((tagName: string) => {
      const el = originalCreateElement(tagName);
      if (tagName.toLowerCase() === "canvas") {
        (el as unknown as { getContext?: () => null }).getContext = () => null;
      }
      return el;
    }) as typeof dom.document.createElement;

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      binaryDecodeScheduler: async ({ buffer, decodeInline }) => decodeInline(buffer),
      fetchImpl: async (input) => {
        const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
        const sessionResp = respondSessionStatusIfRequested(url);
        if (sessionResp) return sessionResp;
        if (url.endsWith("/parametric-cubes/ds_xlang_01")) {
          const sampleManifest = makeManifestForCube(makeDescendingHysteresisCube({ kCount: 2 }));
          return new Response(
            JSON.stringify({
              ...sampleManifest,
              dataset_id: "ds_xlang_01",
              revision: 3,
              case_count: 2,
              completed_cases: 2,
              k_count: 2,
              mode_count: 2,
            }),
            {
              status: 200,
              headers: {
                "content-type": "application/json",
                "x-api-contract-version": "1.0.0",
              },
            },
          );
        }
        if (url.endsWith("/parametric-cubes/ds_xlang_01/tensor.bin")) {
          return new Response(fmpcBytes, {
            status: 200,
            headers: {
              "content-type": "application/octet-stream",
              "x-api-contract-version": "1.0.0",
              etag: '"ds_xlang_01:r3"',
            },
          });
        }
        return new Response(null, { status: 404 });
      },
    });

    const analysisContext = createAnalysisContextStore({
      parametricCubeDatasetId: "ds_xlang_01",
    });
    const derivedDatasets = createDerivedDatasetRegistry();
    const kernel = makeTestKernel({ api, analysisContext, derivedDatasets });
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      // 1. Eigensolve plugin mounts ParametricModeWorkbench with sweep_axis default
      const EigensolveCenter = eigensolveAnalysisPlugin.CenterWorkspace;
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <EigensolveCenter
              moduleId="analysis.eigensolve"
              splitMode="split-2d"
              viewSurface="charts"
            />
          </KernelContext.Provider>,
        );
      });
      await vi.waitFor(() => {
        expect(container.querySelector('[data-slot="parametric-mode-workbench"]')).not.toBeNull();
      });
      expect(
        container.querySelector('[data-slot="parametric-xaxis-axis-0"]')?.getAttribute("aria-pressed"),
      ).toBe("true");

      // 2. Dispersion plugin mounts ParametricModeWorkbench with k_axis default & B slider
      const DispersionCenter = dispersionAnalysisPlugin.CenterWorkspace;
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <DispersionCenter
              moduleId="analysis.dispersion"
              splitMode="solo"
              viewSurface="charts"
            />
          </KernelContext.Provider>,
        );
      });
      await vi.waitFor(() => {
        expect(
          container.querySelector('[data-slot="parametric-xaxis-k"]')?.getAttribute("aria-pressed"),
        ).toBe("true");
      });
      expect(container.querySelector('[data-slot="parametric-slider-axis-0"]')).not.toBeNull();
    } finally {
      await act(async () => root.unmount());
      if (prevHtmlInput === undefined) {
        Reflect.deleteProperty(globalThis.window as unknown as Record<string, unknown>, "HTMLInputElement");
      } else {
        (globalThis.window as unknown as Record<string, unknown>).HTMLInputElement = prevHtmlInput;
      }
      dom.restore();
    }
  });

  it("Blocker #1 & #2: 3D View='Phase' fetches paired (real, imag) FMVP slices, preserves continuous phase angles (pi/4, -3pi/4) in 3D WebGL payload, and keeps all TypedArrays out of React useState", async () => {
    // Source hygiene invariant (Blocker #2): ParametricModeWorkbench.tsx must NEVER store
    // ParametricModeFieldResourceResult or DecodedFieldVector/TypedArray in React useState.
    const workbenchSrc = readFileSync(
      path.join(
        process.cwd(),
        "src/modules/analysis-parametric/ParametricModeWorkbench.tsx",
      ),
      "utf8",
    );
    expect(workbenchSrc).not.toContain("ParametricModeFieldResourceResult");
    expect(workbenchSrc).not.toMatch(/useState<[^>]*DecodedFieldVector/);
    expect(workbenchSrc).not.toMatch(/useState<[^>]*ParametricModeFieldSlice/);

    const dom = installSimulationPreparationTestDom();
    const cube = makeDescendingHysteresisCube({ policy: "all", topK: null });
    const manifest = makeManifestForCube(cube);
    const modeFieldCache = new ParametricModeFieldLruCache(16);
    const requestedUrls: string[] = [];

    // 8 voxels (2x2x2) carrying continuous phase angles including pi/4 and -3pi/4
    const targetAngles = [
      Math.PI / 4,
      (-3 * Math.PI) / 4,
      -Math.PI / 2,
      (2 * Math.PI) / 3,
      Math.PI / 6,
      (-5 * Math.PI) / 6,
      0.35,
      -1.1,
    ];
    const reFloats = new Float32Array(8 * 3);
    const imFloats = new Float32Array(8 * 3);
    for (let i = 0; i < 8; i += 1) {
      reFloats[i * 3] = Math.cos(targetAngles[i]!);
      imFloats[i * 3] = Math.sin(targetAngles[i]!);
    }

    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      binaryDecodeScheduler: async ({ buffer, decodeInline }) => decodeInline(buffer),
      fetchImpl: async (input) => {
        const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
        const sessionResp = respondSessionStatusIfRequested(url);
        if (sessionResp) return sessionResp;
        requestedUrls.push(url);
        const isImag = url.includes("view=imag");
        return new Response(
          makeFmvpV2Bytes("eigenmode_dm", [2, 2, 2], isImag ? imFloats : reFloats),
          {
            status: 200,
            headers: {
              "content-type": "application/octet-stream",
              etag: isImag ? '"fmvp-c0-k0-m0-imag"' : '"fmvp-c0-k0-m0-real"',
              "x-fullmag-mesh-topology-hash": "sha256:nominal-mesh-fp-0001",
            },
          },
        );
      },
    });
    const analysisContext = createAnalysisContextStore();
    const derivedDatasets = createDerivedDatasetRegistry();
    const kernel = makeTestKernel({ api, analysisContext, derivedDatasets });

    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ParametricModeWorkbench
              cube={cube}
              manifest={manifest}
              analysisContext={analysisContext}
              derivedRegistry={derivedDatasets}
              modeFieldCache={modeFieldCache}
            />
          </KernelContext.Provider>,
        );
      });

      await vi.waitFor(() => {
        expect(chartInstances.length).toBeGreaterThanOrEqual(1);
        expect(chartInstances[0]!.handlers.has("click")).toBe(true);
      });

      // Switch 3D View segmented control to "Phase"
      const phaseBtn = findElement(
        container,
        (el) => el.tagName === "BUTTON" && el.textContent?.trim() === "Phase",
        "3D View Phase button",
      );
      await act(async () => {
        phaseBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });

      // Select point (caseIndex=0, kIndex=0, modeIndex=0)
      await act(async () => {
        chartInstances[0]!.handlers.get("click")!({
          seriesIndex: 0,
          dataIndex: 0,
          value: [300, 14.0],
          seriesId: "branch-0",
          seriesName: "Branch 0",
        });
      });

      await vi.waitFor(() => {
        expect(analysisContext.get().activeResultFieldRef?.representation).toBe("phase");
      });

      expect(requestedUrls.some((u) => u.includes("view=real"))).toBe(true);
      expect(requestedUrls.some((u) => u.includes("view=imag"))).toBe(true);

      const ref = analysisContext.get().activeResultFieldRef!;
      const leased = derivedDatasets.getPayload(ref.payloadLeaseId!);
      const spatialData = resolveSpatialFieldDataFromPayload(leased, ref);
      expect(spatialData).not.toBeNull();

      // Verify downstream computeModeScalarField(..., "phase") preserves exact continuous angles!
      const scalar = computeModeScalarField(spatialData!.vector, "phase", 0, [0, 0, 1]);
      expect(scalar.values[0]).toBeCloseTo(Math.PI / 4, 5);
      expect(scalar.values[1]).toBeCloseTo((-3 * Math.PI) / 4, 5);
      expect(scalar.values[2]).toBeCloseTo(-Math.PI / 2, 5);
      expect(scalar.values[3]).toBeCloseTo((2 * Math.PI) / 3, 5);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("Blocker #4 & Polish: disables Materialize single mode & Re-select mesh honestly when handlers are absent, suppresses zip sliders, and ignores Ctrl+ArrowRight", async () => {
    const dom = installSimulationPreparationTestDom();
    const base = makeDescendingHysteresisCube({ policy: "top_modes", topK: 1, kCount: 1 });
    // Build a 2-axis zipped cube (lengths [5, 5] vs caseCount = 5 -> !isCartesianProduct)
    const zippedCube: DecodedParametricCube = {
      ...base,
      header: { ...base.header, axisCount: 2 },
      axes: [
        base.axes[0]!,
        {
          index: 1,
          name: "alpha",
          siUnit: "1",
          displayUnit: "1",
          shape: [5],
          componentsPerEntry: 1,
          values: new Float64Array([0.01, 0.02, 0.03, 0.04, 0.05]),
        },
      ],
    };
    const manifest = makeManifestForCube(zippedCube);
    const analysisContext = createAnalysisContextStore({
      activeResultFieldRef: makeInitialLiveFieldRef(),
    });
    const derivedDatasets = createDerivedDatasetRegistry();

    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <ParametricModeWorkbench
            cube={zippedCube}
            manifest={manifest}
            analysisContext={analysisContext}
            derivedRegistry={derivedDatasets}
          />,
        );
      });

      await vi.waitFor(() => {
        expect(chartInstances.length).toBeGreaterThanOrEqual(1);
        expect(chartInstances[0]!.handlers.has("click")).toBe(true);
      });

      // Zipped cube on sweep_axis MUST NOT render a dead secondary slider for axis 1!
      expect(container.querySelector('[data-slot="parametric-slider-axis-1"]')).toBeNull();

      // Click omitted point (Branch 1, case 0, mode 1 -> fieldRetained = false)
      await act(async () => {
        chartInstances[0]!.handlers.get("click")!({
          seriesIndex: 1,
          dataIndex: 0,
          value: [300, 17.4],
          seriesId: "branch-1",
          seriesName: "Branch 1",
        });
      });

      const materializeBtn = findElement(
        container,
        (el) => el.getAttribute("data-slot") === "parametric-materialize-mode-btn",
        "disabled materialize button",
      ) as unknown as HTMLButtonElement;
      expect(materializeBtn.disabled).toBe(true);
      await act(async () => {
        materializeBtn.dispatchEvent(new TestEvent("click", { bubbles: true }));
      });
      // Must NEVER claim "Queued single-mode materialization request..." when no handler is wired!
      expect(container.textContent).not.toContain("Queued single-mode materialization request");

      // Ctrl+ArrowRight MUST NOT step the selected branch point
      const chartCard = findElement(
        container,
        (el) => el.getAttribute("data-slot") === "parametric-branch-chart-card",
        "branch chart card",
      );
      await act(async () => {
        const keyEvt = new TestEvent("keydown", { bubbles: true, cancelable: true }) as unknown as {
          key: string;
          ctrlKey: boolean;
        };
        keyEvt.key = "ArrowRight";
        keyEvt.ctrlKey = true;
        chartCard.dispatchEvent(keyEvt as unknown as Event);
      });
      expect(container.textContent).toContain("case 0 · k 0 · m 1");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("Blocker #5: FEM mode sync blocks bogus 1D FDM fallback and preserves live ActiveResultFieldRef when FEM topology is missing or nodeCount mismatches", async () => {
    const dom = installSimulationPreparationTestDom();
    const cube = makeDescendingHysteresisCube({ policy: "all", topK: null, kCount: 1 });
    const baseManifest = makeManifestForCube(cube);
    const femManifest: ParametricCubeManifestResource = {
      ...baseManifest,
      nominal_mesh: {
        discretization: "fem",
        node_count: 8,
        cell_count: 6,
        grid_shape: null,
        topology_fingerprint: "sha256:nominal-mesh-fp-0001",
      },
    };

    const runFemScenario = async (topologyResult: { status: "ready"; data: DecodedTopology } | { status: "not-modified" } | null) => {
      const modeFieldCache = new ParametricModeFieldLruCache(8);
      const api = new ControlRoomApi({
        baseUrl: "http://127.0.0.1:8765",
        binaryDecodeScheduler: async ({ buffer, decodeInline }) => decodeInline(buffer),
        fetchImpl: async (input) => {
          const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
          const sessionResp = respondSessionStatusIfRequested(url);
          if (sessionResp) return sessionResp;
          return new Response(makeFmvpV2Bytes("eigenmode_dm", [8, 1, 1]), {
            status: 200,
            headers: {
              "content-type": "application/octet-stream",
              etag: '"fmvp-fem-c0"',
              "x-fullmag-mesh-topology-hash": "sha256:nominal-mesh-fp-0001",
            },
          });
        },
      });
      // Stub domain & shared topology endpoints to simulate missing / mismatched FEM topology
      vi.spyOn(api.data.domain, "topology").mockImplementation(async () => {
        if (!topologyResult) {
          throw new Error("topology unavailable");
        }
        return topologyResult as Awaited<ReturnType<typeof api.data.domain.topology>>;
      });
      vi.spyOn(api.meshing, "sharedDomainTopology").mockImplementation(async () => {
        if (!topologyResult) {
          throw new Error("shared topology unavailable");
        }
        return topologyResult as Awaited<ReturnType<typeof api.meshing.sharedDomainTopology>>;
      });

      const initialLiveRef = makeInitialLiveFieldRef();
      const analysisContext = createAnalysisContextStore({
        activeResultFieldRef: initialLiveRef,
      });
      const setFieldRefSpy = vi.spyOn(analysisContext, "setActiveResultFieldRef");
      const derivedDatasets = createDerivedDatasetRegistry();
      const kernel = makeTestKernel({ api, analysisContext, derivedDatasets });

      const container = dom.document.createElement("div");
      dom.document.body.appendChild(container);
      const root = createRoot(container as unknown as Element);

      try {
        chartInstances.length = 0;
        await act(async () => {
          root.render(
            <KernelContext.Provider value={kernel}>
              <ParametricModeWorkbench
                cube={cube}
                manifest={femManifest}
                analysisContext={analysisContext}
                derivedRegistry={derivedDatasets}
                modeFieldCache={modeFieldCache}
              />
            </KernelContext.Provider>,
          );
        });

        await vi.waitFor(() => {
          expect(chartInstances.length).toBeGreaterThanOrEqual(1);
          expect(chartInstances[0]!.handlers.has("click")).toBe(true);
        });

        await act(async () => {
          chartInstances[0]!.handlers.get("click")!({
            seriesIndex: 0,
            dataIndex: 0,
            value: [300, 14.0],
            seriesId: "branch-0",
            seriesName: "Branch 0",
          });
        });

        await vi.waitFor(() => {
          expect(
            container.querySelector('[data-slot="parametric-stale-mesh-banner"]'),
          ).not.toBeNull();
        });

        // CRITICAL: existing live 3D WebGL ref MUST stay intact (never overwritten with bogus 1D grid!)
        expect(setFieldRefSpy).not.toHaveBeenCalled();
        expect(analysisContext.get().activeResultFieldRef).toBe(initialLiveRef);
        // Without onReselectMesh handler, Re-select mesh button must be honestly disabled
        const reselectBtn = findElement(
          container,
          (el) => el.getAttribute("data-slot") === "parametric-reselect-mesh-btn",
          "reselect mesh button",
        ) as unknown as HTMLButtonElement;
        expect(reselectBtn.disabled).toBe(true);
        return container.querySelector('[data-slot="parametric-stale-mesh-banner"]')?.textContent ?? "";
      } finally {
        await act(async () => root.unmount());
        dom.document.body.removeChild(container);
      }
    };

    try {
      // Scenario A: Missing FEM topology
      const missingText = await runFemScenario(null);
      expect(missingText).toContain("stale_eigen_mode_mesh");
      expect(missingText).toContain("unavailable");

      // Scenario B: Mismatched FEM topology nodeCount (12 !== 8)
      const mismatchedTopology: DecodedTopology = {
        formatVersion: 2,
        nodeCount: 12,
        positions: new Float64Array(12 * 3),
        boundaryFaceCount: 0,
        boundaryFaces: new Uint32Array(0),
        boundaryMarkers: new Uint32Array(0),
        elementCount: 0,
        elementMarkers: new Uint32Array(0),
        indices: new Uint32Array(0),
        topologyFingerprint: "sha256:nominal-mesh-fp-0001",
      };
      const mismatchText = await runFemScenario({ status: "ready", data: mismatchedTopology });
      expect(mismatchText).toContain("nodeCount (12)");
      expect(mismatchText).toContain("pointCount (8)");
    } finally {
      dom.restore();
    }
  });

  it("Polish: re-derives selectedPoint (fieldRetained, freqHz) and enables tracking when cube.revision advances", async () => {
    const dom = installSimulationPreparationTestDom();
    const base = makeDescendingHysteresisCube({ policy: "spectrum_only", topK: null, kCount: 1 });
    const rev1Cube: DecodedParametricCube = {
      ...base,
      revision: 1,
      status: "partial",
      header: { ...base.header, hasTracking: false, isPartial: true },
    };
    const rev2Cube: DecodedParametricCube = {
      ...makeDescendingHysteresisCube({ policy: "all", topK: null, kCount: 1 }),
      revision: 2,
      status: "complete",
    };

    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <ParametricModeWorkbench
            cube={rev1Cube}
            manifest={makeManifestForCube(rev1Cube)}
            analysisContext={createAnalysisContextStore()}
            derivedRegistry={createDerivedDatasetRegistry()}
          />,
        );
      });

      await vi.waitFor(() => {
        expect(chartInstances.length).toBeGreaterThanOrEqual(1);
        expect(chartInstances[0]!.handlers.has("click")).toBe(true);
      });

      // Select point at rev 1 (spectrum_only -> fieldRetained === false)
      await act(async () => {
        chartInstances[0]!.handlers.get("click")!({
          seriesIndex: 0,
          dataIndex: 0,
          value: [300, 14.0],
          seriesId: "mode-0",
          seriesName: "Mode 0",
        });
      });
      expect(container.textContent).toContain("spectrum only");

      // Advance cube to rev 2 (policy="all", hasTracking=true) -> selectedPoint re-derives fieldRetained=true!
      await act(async () => {
        root.render(
          <ParametricModeWorkbench
            cube={rev2Cube}
            manifest={makeManifestForCube(rev2Cube)}
            analysisContext={createAnalysisContextStore()}
            derivedRegistry={createDerivedDatasetRegistry()}
          />,
        );
      });
      expect(container.textContent).toContain("3D retained");
      expect(container.textContent).toContain("complete · r2");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("loads saved-run parametric cubes sessionlessly via /v2/analysis/runs/{run_id}/parametric-cubes/* without an active live session", async () => {
    const rustFmpc01Base64 =
      "Rk1QQzAxAQAPAAEAEQAAAAIAAAACAAAAAgAAAKUGAACoBgAA6AYAAAgJAAAAAAAAEAsAAAAAAAAAAAAAAAAAAHsiZGF0YXNldF9pZCI6ImRzX3hsYW5nXzAxIiwicmV2aXNpb24iOjMsInN0YXR1cyI6ImNvbXBsZXRlIiwidG9wb2xvZ3lfZmluZ2VycHJpbnQiOiJzaGEyNTY6YWJjZGVmMDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2Nzg5YWJjZGVmMDEyMzQ1Njc4OSIsImludmFsaWRhdGlvbl9zY29wZSI6ImVxdWlsaWJyaXVtX2ZpeGVkX21lc2giLCJmaWVsZF9yZXRlbnRpb24iOnsicG9saWN5IjoidG9wX21vZGVzIiwidG9wX2siOjEsInN0b3JlX2VxdWlsaWJyaXVtX20iOnRydWV9LCJheGVzIjpbeyJuYW1lIjoiQl9leHRfeCIsInNpX3VuaXQiOiJBL20iLCJkaXNwbGF5X3VuaXQiOiJUIiwic2hhcGUiOlsyXX1dLCJjb2x1bW5zIjpbeyJpbmRleCI6MCwibmFtZSI6IkJfZXh0X3giLCJzZW1hbnRpY19pZCI6MSwic2lfdW5pdCI6IkEvbSJ9LHsiaW5kZXgiOjEsIm5hbWUiOiJrX3ZlYyIsInNlbWFudGljX2lkIjoyLCJzaV91bml0IjoicmFkL20ifSx7ImluZGV4IjoyLCJuYW1lIjoia19wYXRoX3MiLCJzZW1hbnRpY19pZCI6Mywic2lfdW5pdCI6InJhZC9tIn0seyJpbmRleCI6MywibmFtZSI6Im1fYXZnIiwic2VtYW50aWNfaWQiOjEwLCJzaV91bml0IjoiMSJ9LHsiaW5kZXgiOjQsIm5hbWUiOiJlX3RvdGFsX2oiLCJzZW1hbnRpY19pZCI6MTEsInNpX3VuaXQiOiJKIn0seyJpbmRleCI6NSwibmFtZSI6Im1heF90b3JxdWVfYV9wZXJfbSIsInNlbWFudGljX2lkIjoxMiwic2lfdW5pdCI6IkEvbSJ9LHsiaW5kZXgiOjYsIm5hbWUiOiJmcmVxX2h6Iiwic2VtYW50aWNfaWQiOjIwLCJzaV91bml0IjoiSHoifSx7ImluZGV4Ijo3LCJuYW1lIjoibGluZXdpZHRoX2h6Iiwic2VtYW50aWNfaWQiOjIxLCJzaV91bml0IjoiSHoifSx7ImluZGV4Ijo4LCJuYW1lIjoiZXRhX2ZtciIsInNlbWFudGljX2lkIjoyMiwic2lfdW5pdCI6IjEifSx7ImluZGV4Ijo5LCJuYW1lIjoiYmxzX2ludGVuc2l0eSIsInNlbWFudGljX2lkIjoyMywic2lfdW5pdCI6IjEifSx7ImluZGV4IjoxMCwibmFtZSI6ImlwciIsInNlbWFudGljX2lkIjoyNCwic2lfdW5pdCI6IjEifSx7ImluZGV4IjoxMSwibmFtZSI6InZfZ3JvdXBfbV9wZXJfcyIsInNlbWFudGljX2lkIjoyNSwic2lfdW5pdCI6Im0vcyJ9LHsiaW5kZXgiOjEyLCJuYW1lIjoiZWxsaXB0aWNpdHkiLCJzZW1hbnRpY19pZCI6MjYsInNpX3VuaXQiOiIxIn0seyJpbmRleCI6MTMsIm5hbWUiOiJicmFuY2hfaWQiLCJzZW1hbnRpY19pZCI6MzAsInNpX3VuaXQiOiIxIn0seyJpbmRleCI6MTQsIm5hbWUiOiJvdmVybGFwX3ByZXZfYXhpczAiLCJzZW1hbnRpY19pZCI6MzEsInNpX3VuaXQiOiIxIn0seyJpbmRleCI6MTUsIm5hbWUiOiJvdmVybGFwX3ByZXZfayIsInNlbWFudGljX2lkIjozMiwic2lfdW5pdCI6IjEifSx7ImluZGV4IjoxNiwibmFtZSI6ImZpZWxkX3JldGFpbmVkX21hc2siLCJzZW1hbnRpY19pZCI6MzMsInNpX3VuaXQiOiIxIn1dLCJzd2l0Y2hpbmdfYm91bmRhcmllcyI6W3siYXhpc19pbmRleCI6MCwiYmV0d2Vlbl9zYW1wbGVzIjpbMCwxXSwibWF4X2RlbHRhX20iOjAuNzUsImFudGlwYXJhbGxlbF90cmlnZ2VyZWQiOmZhbHNlfV0sInBsYXF1ZXR0ZV9ob2xvbm9teSI6W3siYXhpczBfaW5kZXgiOjAsImtfaW5kZXgiOjAsImtpbmQiOiJub250cml2aWFsX3Blcm11dGF0aW9uX2hvbG9ub215IiwiZGV0YWlsIjoic3dhcCgwLDEpIn1dfQAAAAEAAQABAAAAAAAAAAAAAAAQAAAAAAAAAAIAAAAAAAAAAgABBgMAAAAQAAAAAAAAADAAAAAAAAAAAgAAAAAAAAADAAEGAQAAAEAAAAAAAAAAEAAAAAAAAAACAAAAAAAAAAoAAQEDAAAAUAAAAAAAAAAwAAAAAAAAAAIAAAAAAAAACwABAQEAAACAAAAAAAAAABAAAAAAAAAAAgAAAAAAAAAMAAEBAQAAAJAAAAAAAAAAEAAAAAAAAAACAAAAAAAAABQAAQMBAAAAoAAAAAAAAABAAAAAAAAAAAgAAAAAAAAAFQABAwEAAADgAAAAAAAAAEAAAAAAAAAACAAAAAAAAAAWAAIDAQAAACABAAAAAAAAIAAAAAAAAAAIAAAAAAAAABcAAgMBAAAAQAEAAAAAAAAgAAAAAAAAAAgAAAAAAAAAGAACAwEAAABgAQAAAAAAACAAAAAAAAAACAAAAAAAAAAZAAIDAQAAAIABAAAAAAAAIAAAAAAAAAAIAAAAAAAAABoAAgMBAAAAoAEAAAAAAAAgAAAAAAAAAAgAAAAAAAAAHgADAwEAAADAAQAAAAAAACAAAAAAAAAACAAAAAAAAAAfAAIEAQAAAOABAAAAAAAAEAAAAAAAAAAEAAAAAAAAACAAAgUBAAAA8AEAAAAAAAAQAAAAAAAAAAQAAAAAAAAAIQAFAwEAAAAAAgAAAAAAAAgAAAAAAAAACAAAAAAAAAAAAAAAAECPQAAAAAAAQJ9AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADicbEEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAOJxsQWZmZmZmZu4/AAAAAAAAAAAAAAAAAAAAADMzMzMzM+s/mpmZmZmZqT8AAAAAAAAAAH/3r2fAyqG8f/evZ8DKsbwtQxzr4jbqPi1DHOviNvo+rvkBIF+g8kGu+QG0lBfzQa75Aeh2SPdBrvkBfKy/90FrfgA8U0wQQmt+AKEgahBCa34ALll2EUJrfgCTJpQRQjzdmh84nGxBPN2aHwzNbEE83ZofgIRuQTzdmh9UtW5Bnm7ND4TXd0Gebs0P7u93QZ5uzQ+oy3hBnm7NDxLkeEGamVk/zcxMP5qZWT/NzEw/mplZP83MTD+amVk/zcxMPz0K1z49Ctc+ZmbmPmZm5j49Ctc+PQrXPmZm5j5mZuY+AAAAPnE9Cj4AAAA+cT0KPgAAAD5xPQo+AAAAPnE9Cj4AEJZEABCWRAA4mUQAOJlEABCWRAAQlkQAOJlEADiZRDMzsz6kcL0+MzOzPqRwvT4zM7M+pHC9PjMzsz6kcL0+CgAAAAsAAAAKAAAACwAAAAoAAAALAAAACgAAAAsAAABI4Xo/w/VoP4/CdT8K12M/MzNzP2ZmZj/Xo3A/rkdhPwEAAQABAAEA";
    const buf = Buffer.from(rustFmpc01Base64, "base64");
    const fmpcBytes = buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength);
    const requestedUrls: string[] = [];

    const dom = installSimulationPreparationTestDom();
    const api = new ControlRoomApi({
      baseUrl: "http://127.0.0.1:8765",
      binaryDecodeScheduler: async ({ buffer, decodeInline }) => decodeInline(buffer),
      fetchImpl: async (input) => {
        const url = typeof input === "string" ? input : input instanceof Request ? input.url : String(input);
        requestedUrls.push(url);
        if (url.includes("/v2/analysis/runs/run-saved-42/parametric-cubes/ds_xlang_01/tensor.bin")) {
          return new Response(fmpcBytes, {
            status: 200,
            headers: {
              "content-type": "application/octet-stream",
              "x-api-contract-version": "1.0.0",
              etag: '"ds_xlang_01:r3"',
            },
          });
        }
        if (url.includes("/v2/analysis/runs/run-saved-42/parametric-cubes/ds_xlang_01")) {
          const sampleManifest = makeManifestForCube(makeDescendingHysteresisCube({ kCount: 2 }));
          return new Response(
            JSON.stringify({
              ...sampleManifest,
              dataset_id: "ds_xlang_01",
              revision: 3,
              case_count: 2,
              completed_cases: 2,
              k_count: 2,
              mode_count: 2,
            }),
            {
              status: 200,
              headers: {
                "content-type": "application/json",
                "x-api-contract-version": "1.0.0",
              },
            },
          );
        }
        if (url.endsWith("/v2/sessions")) {
          return new Response(
            JSON.stringify({ schema_version: "2.0.0", sessions: [] }),
            {
              status: 200,
              headers: {
                "content-type": "application/json",
                "x-api-contract-version": "1.0.0",
              },
            },
          );
        }
        return new Response(null, {
          status: 404,
          headers: { "x-api-contract-version": "1.0.0" },
        });
      },
    });

    resetSharedResourceRuntimeStoreForTests();
    const analysisContext = createAnalysisContextStore({
      activeSource: {
        kind: "saved-run",
        id: "saved:run-saved-42",
        runId: "run-saved-42",
        projectId: "proj-1",
        label: "Saved Sweep Run",
      },
      parametricCubeDatasetId: "ds_xlang_01",
    });
    const derivedDatasets = createDerivedDatasetRegistry();
    // Explicitly omit seeded live session so sessionIdentity === null
    const kernel = makeTestKernel({
      api,
      analysisContext,
      derivedDatasets,
      seedSession: false,
    });

    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <ParametricModeWorkbench
              datasetId="ds_xlang_01"
              runScope={{ runId: "run-saved-42", projectId: "proj-1" }}
              analysisContext={analysisContext}
              derivedRegistry={derivedDatasets}
            />
          </KernelContext.Provider>,
        );
      });

      await vi.waitFor(() => {
        expect(container.querySelector('[data-slot="parametric-mode-workbench"]')).not.toBeNull();
      });
      expect(requestedUrls.some((u) => u.includes("/v2/analysis/runs/run-saved-42/parametric-cubes/ds_xlang_01?project_id=proj-1"))).toBe(true);
      expect(requestedUrls.some((u) => u.includes("/v2/analysis/runs/run-saved-42/parametric-cubes/ds_xlang_01/tensor.bin?project_id=proj-1"))).toBe(true);
      expect(requestedUrls.some((u) => u.includes("/v2/sessions/current/analysis/parametric-cubes/"))).toBe(false);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
