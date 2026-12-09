import type {
  KnownSceneExchangeBiasInterface,
  KnownSceneExternalCircuit,
  KnownSceneInterfacialAnisotropy,
  KnownSceneTunnelBarrier,
  SceneExchangeBiasInterface,
  SceneExternalCircuit,
  SceneInterfacialAnisotropy,
  SceneTunnelBarrier,
} from "@/kernel/api/apiTypes";

export type MtjAuthoringFamily =
  | "tunnel_barrier"
  | "exchange_bias"
  | "interfacial_anisotropy"
  | "external_circuit";

export type AnyMtjSceneRecord =
  | SceneTunnelBarrier
  | SceneExchangeBiasInterface
  | SceneInterfacialAnisotropy
  | SceneExternalCircuit;

function asRecord(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

export function isUnsupportedMtjRecord(value: unknown): boolean {
  const rec = asRecord(value);
  if (!rec) return false;
  return rec.kind === "unsupported" || ("raw" in rec && !("id" in rec));
}

export function isKnownTunnelBarrier(
  value: unknown,
): value is KnownSceneTunnelBarrier {
  const rec = asRecord(value);
  return (
    rec !== null &&
    !isUnsupportedMtjRecord(rec) &&
    typeof rec.id === "string" &&
    ("v_breakdown" in rec || "ra_p" in rec || "barrier_formulation" in rec)
  );
}

export function isKnownExchangeBiasInterface(
  value: unknown,
): value is KnownSceneExchangeBiasInterface {
  const rec = asRecord(value);
  return (
    rec !== null &&
    !isUnsupportedMtjRecord(rec) &&
    typeof rec.id === "string" &&
    "J_eb" in rec
  );
}

export function isKnownInterfacialAnisotropy(
  value: unknown,
): value is KnownSceneInterfacialAnisotropy {
  const rec = asRecord(value);
  return (
    rec !== null &&
    !isUnsupportedMtjRecord(rec) &&
    typeof rec.id === "string" &&
    "K_s" in rec
  );
}

export function isKnownExternalCircuit(
  value: unknown,
): value is KnownSceneExternalCircuit {
  const rec = asRecord(value);
  return (
    rec !== null &&
    !isUnsupportedMtjRecord(rec) &&
    typeof rec.id === "string" &&
    "topology" in rec &&
    "tunnel_barrier_id" in rec
  );
}

export function mtjRecordId(value: unknown, fallbackIndex?: number): string {
  const rec = asRecord(value);
  if (rec && typeof rec.id === "string" && rec.id.trim().length > 0) {
    return rec.id;
  }
  return fallbackIndex !== undefined ? `unsupported_${fallbackIndex}` : "unsupported";
}

export function mtjRecordLabel(
  family: MtjAuthoringFamily,
  value: unknown,
  fallbackIndex?: number,
): string {
  const id = mtjRecordId(value, fallbackIndex);
  if (isUnsupportedMtjRecord(value)) {
    return `${id} (Unsupported read-only)`;
  }
  switch (family) {
    case "tunnel_barrier":
      return `Tunnel Barrier · ${id}`;
    case "exchange_bias":
      return `Exchange Bias · ${id}`;
    case "interfacial_anisotropy":
      return `Interfacial Anisotropy · ${id}`;
    case "external_circuit":
      return `External Circuit · ${id}`;
  }
}
