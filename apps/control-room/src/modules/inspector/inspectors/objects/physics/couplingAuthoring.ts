import type { CouplingSpecDraft } from "./physicsCouplingAndHelp";
import type { SceneCoupling } from "./physicsShared";

type CouplingHamiltonian = Pick<SceneCoupling, "kind" | "parameters">;
type HamiltonianDraft = Pick<
  CouplingSpecDraft,
  "kind" | "table" | "iecBinding" | "legacyRkky" | "j1" | "j2" |
  "exchangeMode" | "explicitAex" | "hasExchangeScale" | "exchangeScale"
>;

// The versioned RKKY request is represented by a constant IEC with J2 = 0.
// Legacy RKKY records retain their original wire representation.
export function buildCouplingHamiltonian(draft: HamiltonianDraft): CouplingHamiltonian {
  if (draft.table) return { kind: "interlayer_exchange", parameters: draft.table };
  if (draft.kind === "rkky") {
    if (draft.legacyRkky) {
      return { kind: "rkky", parameters: { kind: "rkky", j1: draft.j1 } };
    }
    const binding = draft.iecBinding?.version === "constant_iec.v1"
      ? { ...draft.iecBinding, requested_kind: "rkky" }
      : { version: "constant_iec.v1", requested_kind: "rkky" };
    return {
      kind: "interlayer_exchange",
      parameters: { kind: "interlayer_exchange", j1: draft.j1, j2: 0, binding },
    };
  }
  if (draft.kind === "interlayer_exchange") {
    const binding = draft.iecBinding?.version === "constant_iec.v1" &&
      (draft.iecBinding.requested_kind === "interlayer_exchange" || draft.iecBinding.spacer)
      ? { ...draft.iecBinding, requested_kind: "interlayer_exchange" }
      : null;
    return {
      kind: "interlayer_exchange",
      parameters: {
        kind: "interlayer_exchange", j1: draft.j1, j2: draft.j2,
        ...(binding ? { binding } : {}),
      },
    };
  }
  return {
    kind: "exchange",
    parameters: {
      kind: "exchange", mode: draft.exchangeMode,
      ...(draft.exchangeMode === "explicit" ? { inter_exchange: draft.explicitAex } : {}),
      ...(draft.exchangeMode !== "disabled" && draft.hasExchangeScale
        ? { scale: draft.exchangeScale } : {}),
    },
  };
}

export function isIecSurfaceSelector(selector: string): boolean {
  const face = selector.trim().toLowerCase();
  return face === "top" || face === "bottom" || face === "auto_facing" ||
    (face.startsWith("marker:") && Boolean(face.slice("marker:".length).trim()));
}

export function couplingDraftError(draft: CouplingSpecDraft): string | null {
  if (draft.kind === "rkky" && !draft.legacyRkky && draft.j2 !== 0) {
    return "Versioned RKKY requires J2 = 0.";
  }
  if (draft.kind !== "exchange" && !(draft.kind === "rkky" && draft.legacyRkky)) {
    if (!draft.endpointAKey.startsWith("surface::") ||
        !draft.endpointBKey.startsWith("surface::")) {
      return "IEC requires two magnetic surface endpoints.";
    }
    if (draft.endpointAKey === draft.endpointBKey) {
      return "IEC requires two distinct magnetic objects.";
    }
    if (!isIecSurfaceSelector(draft.endpointASurfaceSelector) ||
        !isIecSurfaceSelector(draft.endpointBSurfaceSelector)) {
      return "IEC surface selectors must be auto_facing, top, bottom, or marker:<name>.";
    }
  }
  return null;
}

export function buildNewCoupling(
  id: string, kind: CouplingSpecDraft["kind"], sourceId: string, targetId: string,
): SceneCoupling {
  const hamiltonian = buildCouplingHamiltonian({
    kind, table: null, iecBinding: null, legacyRkky: false,
    j1: -1e-3, j2: 0, exchangeMode: "harmonic_mean", explicitAex: 10e-12,
    hasExchangeScale: false, exchangeScale: 1,
  });
  return {
    coupling_id: id, ...hamiltonian, enabled: true,
    source: kind === "exchange" ? { kind: "object", object: sourceId }
      : { kind: "surface", object: sourceId, selector: "auto_facing" },
    target: kind === "exchange" ? { kind: "object", object: targetId }
      : { kind: "surface", object: targetId, selector: "auto_facing" },
  };
}
