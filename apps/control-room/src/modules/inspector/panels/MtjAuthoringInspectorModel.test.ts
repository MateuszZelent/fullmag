import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

import { getMtjAuthoringCapability } from "@/shared/domain/physics/mtjAuthoringCapabilities";
import {
  isKnownExchangeBiasInterface,
  isKnownExternalCircuit,
  isKnownInterfacialAnisotropy,
  isKnownTunnelBarrier,
  isUnsupportedMtjRecord,
  mtjRecordLabel,
} from "@/shared/domain/physics/mtjRecognition";
import { buildPhysicsGraphTree } from "@/modules/explorer/builders/physicsGraphTree";
import { selectionForPhysicsGraphModule, selectionFromExplorerNode } from "@/modules/explorer/explorerSelection";

import {
  buildExchangeBias,
  buildExternalCircuit,
  buildInterfacialAnisotropy,
  buildTunnelBarrier,
  buildVoronoiFieldFromDraft,
  exchangeBiasDraft,
  externalCircuitDraft,
  interfacialAnisotropyDraft,
  MTJ_PARITY_UI_FIELDS_BY_FAMILY,
  resolveMtjAccessibleFieldError,
  tunnelBarrierDraft,
  validateExternalCircuitDraft,
  validateTunnelBarrierDraft,
} from "./mtj/MtjAuthoringInspectorModel";

type ParityManifest = {
  families: string[];
  parameters: Array<{
    family: string;
    ui_field: string;
    status: string;
    round_trip: string;
  }>;
  unsupported_cases: Array<{
    id: string;
    request: string;
    error_class: string;
    fallback_forbidden: boolean;
  }>;
};

function loadParityManifest(): ParityManifest {
  return JSON.parse(
    readFileSync(
      new URL(
        "../../../../../../docs/specs/mtj-authoring-parameter-parity-v1.json",
        import.meta.url,
      ),
      "utf8",
    ),
  ) as ParityManifest;
}

describe("MTJ authoring inspector model parity and accessibility", () => {
  it("covers 100% of ui_field parameters across all 7 families in mtj-authoring-parameter-parity-v1.json", () => {
    const manifest = loadParityManifest();
    expect(manifest.families.length).toBe(7);

    for (const param of manifest.parameters) {
      const familyKey = param.family as keyof typeof MTJ_PARITY_UI_FIELDS_BY_FAMILY;
      const registered = MTJ_PARITY_UI_FIELDS_BY_FAMILY[familyKey] as readonly string[] | undefined;
      expect(registered, `missing family inventory for ${param.family}`).toBeDefined();
      expect(
        registered,
        `missing ui_field '${param.ui_field}' for family '${param.family}'`,
      ).toContain(param.ui_field);
    }

    const tbDraftKeys = Object.keys(tunnelBarrierDraft(null));
    for (const key of MTJ_PARITY_UI_FIELDS_BY_FAMILY.tunnel_barrier) {
      expect(tbDraftKeys).toContain(key);
    }
    const ebDraftKeys = Object.keys(exchangeBiasDraft(null));
    for (const key of MTJ_PARITY_UI_FIELDS_BY_FAMILY.exchange_bias) {
      expect(ebDraftKeys).toContain(key);
    }
    const ipmaDraftKeys = Object.keys(interfacialAnisotropyDraft(null));
    for (const key of MTJ_PARITY_UI_FIELDS_BY_FAMILY.interfacial_anisotropy) {
      expect(ipmaDraftKeys).toContain(key);
    }
    const ecDraftKeys = Object.keys(externalCircuitDraft(null));
    for (const key of MTJ_PARITY_UI_FIELDS_BY_FAMILY.external_circuit) {
      expect(ecDraftKeys).toContain(key);
    }
  });

  it("round-trips typed tunnel barrier, exchange bias, iPMA, external circuit, and Voronoi drafts losslessly", () => {
    const tbDefault = tunnelBarrierDraft({
      id: "tb_main",
      enabled: true,
      surface_selector: {
        kind: "multilayer_face_pair",
        axis: "z",
        lower_object_id: "pinned",
        upper_object_id: "free",
      },
      ra_p: 2.5e-11,
      tmr_0: 1.8,
      v_half: 0.45,
      v_breakdown: 1.4,
      refresh_mode: "per_rk_stage",
      barrier_formulation: "broken_h1_robin",
      reaction_on_reference: true,
      breakdown_policy: "abort_stage",
    });
    const tbBuilt = buildTunnelBarrier(tbDefault);
    expect(tbBuilt.id).toBe("tb_main");
    expect(tbBuilt.ra_p).toBe(2.5e-11);
    expect(tbBuilt.tmr_0).toBe(1.8);
    expect(tbBuilt.v_half).toBe(0.45);
    expect(tbBuilt.v_breakdown).toBe(1.4);
    expect(tbBuilt.reaction_on_reference).toBe(true);
    expect(isKnownTunnelBarrier(tbBuilt)).toBe(true);

    const ebBuilt = buildExchangeBias(
      exchangeBiasDraft({
        id: "eb_main",
        enabled: true,
        surface_selector: {
          kind: "multilayer_face_pair",
          axis: "z",
          lower_object_id: "afm",
          upper_object_id: "pinned",
        },
        J_eb: 1.2e-4,
        K_rot: 2.5e-5,
        direction: [1, 0, 0],
        af_model: "static_unidirectional",
      }),
    );
    expect(ebBuilt.J_eb).toBe(1.2e-4);
    expect(ebBuilt.K_rot).toBe(2.5e-5);
    expect(isKnownExchangeBiasInterface(ebBuilt)).toBe(true);

    const ipmaBuilt = buildInterfacialAnisotropy(
      interfacialAnisotropyDraft({
        id: "ipma_main",
        enabled: true,
        surface_selector: {
          kind: "multilayer_face_pair",
          axis: "z",
          lower_object_id: "barrier",
          upper_object_id: "free",
        },
        K_s: 1.4e-3,
        vcma_xi: 6e-14,
        normal: [0, 0, 1],
      }),
    );
    expect(ipmaBuilt.K_s).toBe(1.4e-3);
    expect(ipmaBuilt.vcma_xi).toBe(6e-14);
    expect(isKnownInterfacialAnisotropy(ipmaBuilt)).toBe(true);

    const ecBuilt = buildExternalCircuit(
      externalCircuitDraft({
        id: "ec_main",
        enabled: true,
        topology: "two_terminal_with_field_line",
        tunnel_barrier_id: "tb_main",
        z0: 50,
        r_series: 15,
        rf_power_dbm: -12,
      }),
    );
    expect(ecBuilt.topology).toBe("two_terminal_with_field_line");
    expect(ecBuilt.z0).toBe(50);
    expect(ecBuilt.r_series).toBe(15);
    expect(ecBuilt.rf_power_dbm).toBe(-12);
    expect(isKnownExternalCircuit(ecBuilt)).toBe(true);

    const voronoi = buildVoronoiFieldFromDraft({
      grainSize: "12e-9",
      gbExchangeScale: "0.25",
      objectId: "free",
      seed: "7",
      msStd: "0.03",
      ku1Mean: "1e5",
      ku1Std: "0.1",
      axisDistribution: "cone_around_axis",
    });
    expect(voronoi.grain_size).toBe(12e-9);
    expect(voronoi.gb_exchange_scale).toBe(0.25);
  });

  it("serializes new MTJ resources with the solver schema and constitutive formula for each model", () => {
    expect(buildTunnelBarrier(tunnelBarrierDraft(null))).toMatchObject({
      schema_version: "mtj_tunnel_barrier.v1",
      formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1",
    });
    expect(buildInterfacialAnisotropy(interfacialAnisotropyDraft(null))).toMatchObject({
      schema_version: "mtj_interfacial_anisotropy.v1",
      formula_version: "interfacial_pma_vcma.fullmag.v1",
    });
    expect(buildExternalCircuit(externalCircuitDraft(null)).schema_version).toBe("mtj_external_circuit.v1");
    const bias = exchangeBiasDraft(null);
    expect(buildExchangeBias(bias)).toMatchObject({
      schema_version: "mtj_exchange_bias.v1",
      formula_version: "exchange_bias_unidirectional.fullmag.v1",
    });
    for (const afModel of ["mauri_domain_wall", "granular_thermal_af"] as const) {
      expect(buildExchangeBias({ ...bias, afModel }).formula_version).toBe("exchange_bias_rotatable_af.fullmag.v1");
    }
  });

  it("locks UnsupportedAuthoringRecord as read-only and never claims validated capability", () => {
    const unsupported = { kind: "unsupported", raw: { future_field: 42 } };
    expect(isUnsupportedMtjRecord(unsupported)).toBe(true);
    expect(isKnownTunnelBarrier(unsupported)).toBe(false);
    expect(mtjRecordLabel("tunnel_barrier", unsupported, 0)).toContain("read-only");

    const evaluated = getMtjAuthoringCapability("tunnel_barrier", {
      contract_version: "1.0.0",
      validation_state: "validated", // forced down to unvalidated intentionally
      tunnel_barrier: { authoring_allowed: true, status: "semantic_only", reason: "OK" },
      exchange_bias: { authoring_allowed: true, status: "semantic_only", reason: "OK" },
      interfacial_anisotropy: { authoring_allowed: true, status: "semantic_only", reason: "OK" },
      external_circuit: { authoring_allowed: true, status: "semantic_only", reason: "OK" },
      interlayer_exchange: { authoring_allowed: true, status: "semantic_only", reason: "OK" },
      voronoi_granular: { authoring_allowed: true, status: "semantic_only", reason: "OK" },
      mtj_sweeps: { authoring_allowed: true, status: "semantic_only", reason: "OK" },
      fdm_multilayer_cpu: { authoring_allowed: true, status: "semantic_only", reason: "OK" },
      fdm_multilayer_gpu: { authoring_allowed: false, status: "unsupported", reason: "No CUDA" },
      fem_swept_prism_cpu: { authoring_allowed: true, status: "semantic_only", reason: "OK" },
      fem_swept_prism_gpu: { authoring_allowed: false, status: "unsupported", reason: "No CUDA" },
      thermal_sllg: { authoring_allowed: true, status: "semantic_only", reason: "OK" },
      valet_fert_3d: { authoring_allowed: true, status: "semantic_only", reason: "OK" },
    });
    expect(evaluated.validation_state).toBe("unvalidated");
    expect(evaluated.status).toBe("semantic_only");
    expect(JSON.stringify(evaluated)).not.toContain('"validated"');
  });

  it("enforces Modern Web Guidance accessible error presentation without premature aria-invalid", () => {
    const invalidDraft = tunnelBarrierDraft(null);
    invalidDraft.vBreakdown = "-1";
    const fieldErrors = validateTunnelBarrierDraft(invalidDraft);
    expect(fieldErrors.vBreakdown).toBeTruthy();

    const untouched = resolveMtjAccessibleFieldError({
      error: fieldErrors.vBreakdown,
      errorId: "vbd-err",
      touched: false,
      submitted: false,
    });
    expect(untouched.showError).toBe(false);
    expect(untouched.ariaInvalid).toBeUndefined();
    expect(untouched.ariaDescribedBy).toBeUndefined();
    expect(untouched.errorMessage).toBeNull();

    const blurred = resolveMtjAccessibleFieldError({
      error: fieldErrors.vBreakdown,
      errorId: "vbd-err",
      touched: true,
      submitted: false,
    });
    expect(blurred.showError).toBe(true);
    expect(blurred.ariaInvalid).toBe("true");
    expect(blurred.ariaDescribedBy).toBe("vbd-err");
    expect(blurred.errorMessage).toContain("greater than 0");

    const ecErrors = validateExternalCircuitDraft({
      ...externalCircuitDraft(null),
      z0: "0",
    });
    expect(ecErrors.z0).toContain("greater than 0");
  });

  it("places MTJ modules in Explorer physicsGraphTree and maps click selection to Inspector routes", () => {
    const graph = {
      schema_version: "physics_graph.v1",
      edges: [],
      modules: [
        {
          id: "tb_1",
          kind: "tunnel_barrier",
          activation: "active",
          capability: "semantic_only",
          applies_to: [{ kind: "cross_object", object_ids: ["pinned", "free"] }],
        },
        {
          id: "eb_1",
          kind: "exchange_bias",
          activation: "blocked",
          capability: "unsupported",
          applies_to: [{ kind: "object", object_id: "pinned" }],
        },
      ],
    };
    const nodes = buildPhysicsGraphTree({
      graph,
      objects: [{ id: "pinned", label: "Pinned" }],
    });

    const tbNode = nodes.flatMap((n) => n.children ?? []).find((c) => c.physicsModuleId === "tb_1");
    expect(tbNode).toBeDefined();
    expect(tbNode?.label).toContain("Tunnel Barrier");
    const tbSelection = selectionFromExplorerNode(tbNode!);
    expect(tbSelection.kind).toBe("physics.tunnel-barrier");
    expect(tbSelection.ref?.type).toBe("tunnel-barrier");

    const ebNode = nodes.flatMap((n) => n.children ?? []).find((c) => c.physicsModuleId === "eb_1");
    expect(ebNode?.status).toBe("validation-blocked");
    expect(selectionFromExplorerNode(ebNode!).kind).toBe("physics.exchange-bias");
    expect(selectionForPhysicsGraphModule(graph, "tunnel_barrier", "tb_1")).toEqual(tbSelection);
    expect(selectionForPhysicsGraphModule(graph, "exchange_bias", "eb_1")).toEqual(selectionFromExplorerNode(ebNode!));
    expect(selectionForPhysicsGraphModule(graph, "exchange_bias", "tb_1")).toBeNull();
    expect(selectionForPhysicsGraphModule(graph, "tunnel_barrier", "pending")).toBeNull();
  });
});
