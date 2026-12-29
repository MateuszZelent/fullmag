import type { AuthoringTransactionRequest } from "@/kernel/api/apiTypes";
import {
  findInteractionSpec,
  type InteractionSpec,
  type PhysicsInteractionId,
} from "@/shared/domain/physics/interactions";

import { mechanicsModuleHelp, type ModuleHelpContent } from "./physicsModuleHelp";

type SceneCouplingLocal = Extract<
  AuthoringTransactionRequest,
  { kind: "create_coupling" }
>["coupling"];
type SceneCouplingEndpointLocal = SceneCouplingLocal["source"];
type SceneCouplingCapabilityPolicyLocal = NonNullable<
  SceneCouplingLocal["capability_policy"]
>;

export function buildModuleHelpContent(
  kind: string,
  objectId: string | null,
): ModuleHelpContent {
  const mechanics = mechanicsModuleHelp(kind);
  if (mechanics) return mechanics;

  const knownSpec: InteractionSpec | undefined = findInteractionSpec(
    kind as PhysicsInteractionId,
    objectId,
  );
  if (knownSpec) {
    return {
      title: knownSpec.label,
      description: knownSpec.description,
      scope:
        knownSpec.scope === "global"
          ? "Global"
          : knownSpec.scope === "global_or_object_or_region"
            ? "Global, object, or region"
            : "Object or region",
      storage:
        knownSpec.storage === "object_interaction"
          ? "Object interaction resource"
          : knownSpec.storage === "study"
            ? "Study transaction"
            : "Planner / backend deferred",
      docsPage: knownSpec.docsPage,
      fields: knownSpec.fields,
    };
  }
  if (kind === "thermal_noise") {
    return {
      title: "Thermal Stochastic Field",
      description:
        "Brownian stochastic thermal fluctuation field governed by the fluctuation-dissipation theorem.",
      scope: "Global",
      storage: "Study transaction (study.thermal_noise)",
      fields: [
        {
          id: "temperature",
          label: "Bath temperature T",
          unit: "K",
          description: "Strictly positive bath temperature in kelvin.",
        },
        {
          id: "seed",
          label: "Deterministic PRNG seed",
          unit: null,
          description:
            "Optional positive decimal u64 seed (without leading zeroes); leave empty for entropy.",
        },
      ],
    };
  }
  if (kind === "periodic_bc") {
    return {
      title: "Periodic Boundary Conditions",
      description:
        "Translational periodic boundary conditions across lattice axes with truncated periodic-image magnetostatics.",
      scope: "Global",
      storage: "Study transaction (study.pbc)",
      fields: [
        {
          id: "axes",
          label: "Periodic axes [x, y, z]",
          unit: null,
          description: "Per-axis boundary condition ('periodic' or 'open').",
        },
        {
          id: "demag",
          label: "Demag periodicity",
          unit: null,
          description:
            "Truncated periodic images ('truncated_images') or open kernel when demag is disabled.",
        },
      ],
    };
  }
  if (kind === "thermodynamics") {
    return {
      title: "Strain Thermodynamics & Curie Temperature Field",
      description:
        "Spatially varying Curie temperature Tc(r) and Kuz'min / power-law strain thermodynamic scaling (StrainThermodynamicLaw) for Ms(r,T), A(r,T), K(r,T), and D(r,T) with optional paramagnetic zero-Ms subdomains.",
      scope: objectId ? "Object + Global Study" : "Global",
      storage: "Object material_parameter_fields (tc) & study.thermodynamics",
      fields: [
        {
          id: "tc",
          label: "Curie temperature Tc / Tc(r)",
          unit: "K",
          description: "Uniform scalar Tc or spatial field expression Tc(x, y, z) > 0 K.",
        },
        {
          id: "scaling",
          label: "StrainThermodynamicLaw",
          unit: null,
          description:
            "Kuz'min spontaneous magnetization law m_e(T/Tc) and exchange/anisotropy/DMI exponents (nu_A, nu_K, nu_D).",
        },
      ],
    };
  }
  if (kind === "llb_dynamics") {
    return {
      title: "Spin Dynamics Equation (LLG vs LLB)",
      description:
        "Cleanly separates constant-length Landau-Lifshitz-Gilbert (LLG, |m| = 1) dynamics from finite-temperature Landau-Lifshitz-Bloch (LLB, m in R^3) longitudinal + transverse relaxation near Tc(r).",
      scope: "Global",
      storage: "Study transaction (study.dynamics)",
      fields: [
        {
          id: "temperature_k",
          label: "Bath temperature T",
          unit: "K",
          description: "Strictly positive bath temperature T > 0 K for LLB susceptibilities.",
        },
        {
          id: "spin_s",
          label: "Atomic spin quantum number S",
          unit: null,
          description: "Effective Brillouin spin quantum number (e.g., S = 1.5 for Cr3+ in CGT).",
        },
        {
          id: "lambda_damp",
          label: "Microscopic bath coupling lambda",
          unit: null,
          description: "Dimensionless atomistic coupling lambda > 0 governing alpha_parallel and alpha_perp.",
        },
      ],
    };
  }
  return {
    title: kind,
    description: "Graph-reported physics module.",
    scope: objectId ? "Object" : "Global",
    storage: "Scene graph projection",
    fields: [],
  };
}

export interface CouplingSpecDraft {
  couplingId: string;
  exists: boolean;
  enabled: boolean;
  kind: "rkky" | "interlayer_exchange" | "exchange";
  capabilityPolicy: "" | SceneCouplingCapabilityPolicyLocal;
  endpointAKey: string;
  endpointASurfaceSelector: string;
  endpointBKey: string;
  endpointBSurfaceSelector: string;
  table: Extract<SceneCouplingLocal["parameters"], { kind: "interlayer_exchange_table" }> | null;
  iecBinding: NonNullable<Extract<SceneCouplingLocal["parameters"], { kind: "interlayer_exchange" }>["binding"]> | null;
  legacyRkky: boolean;
  j1: number;
  j2: number;
  exchangeMode: "harmonic_mean" | "explicit" | "disabled";
  explicitAex: number;
  hasExchangeScale: boolean;
  exchangeScale: number;
}

export function encodeEndpointKey(
  ep: Record<string, unknown> | null | undefined,
  fallbackObj: string,
): { key: string; surfaceSelector: string } {
  if (!ep) return { key: `object::${fallbackObj}`, surfaceSelector: "+z" };
  const objId =
    typeof ep.object === "string" && ep.object.trim()
      ? ep.object.trim()
      : typeof ep.object_id === "string" && ep.object_id.trim()
        ? ep.object_id.trim()
        : fallbackObj;
  const kind = typeof ep.kind === "string" ? ep.kind.trim() : "";
  const selector = typeof ep.selector === "string" ? ep.selector.trim() : "";
  const regId = typeof ep.region_id === "string" ? ep.region_id.trim() : "";
  if (kind === "surface" || selector) {
    return {
      key: `surface::${objId}`,
      surfaceSelector: selector || "+z",
    };
  }
  if (kind === "region" || regId) {
    return {
      key: `region::${objId}::${regId}`,
      surfaceSelector: "+z",
    };
  }
  return {
    key: `object::${objId}`,
    surfaceSelector: "+z",
  };
}

export function decodeEndpointKey(
  key: string,
  surfaceSelector: string,
): SceneCouplingEndpointLocal {
  const parts = key.split("::");
  const mode = parts[0] ?? "object";
  const object = parts[1] ?? "";
  if (mode === "surface") {
    return {
      kind: "surface",
      object,
      selector: surfaceSelector.trim() || "+z",
    };
  }
  if (mode === "region" && parts[2]) {
    return {
      kind: "region",
      object,
      region_id: parts[2],
    };
  }
  return { kind: "object", object };
}

export function endpointSignature(key: string, surfaceSelector: string): string {
  return key.startsWith("surface::")
    ? `${key}::${surfaceSelector.trim() || "+z"}`
    : key;
}

export function formatEndpointResolutionStatus(
  status: string | null | undefined,
): string {
  if (!status || status === "resolution_unavailable") {
    return "Pending mesh resolution";
  }
  return status.replace(/_/g, " ");
}

export function formatToleranceMeters(tolerance: number | null | undefined): string {
  if (typeof tolerance !== "number" || !Number.isFinite(tolerance)) {
    return "Default solver tolerance";
  }
  return `${tolerance.toExponential(3)} m`;
}

export function uniqueCouplingId(existingIds: ReadonlySet<string>): string {
  let idx = 1;
  while (existingIds.has(`coupling-${idx}`)) {
    idx += 1;
  }
  return `coupling-${idx}`;
}
