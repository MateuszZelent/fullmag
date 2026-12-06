import type {
  MechanicalInterfaceIR,
  MechanicalInterfaceKind,
} from "@/shared/domain/physics/mechanicalInterfaceAuthoring";

export interface MechanicalInterfaceEditorDraft {
  readonly isNew: boolean;
  readonly previousId: string | null;
  readonly kind: MechanicalInterfaceKind;
  readonly id: string;
  readonly objectA: string;
  readonly objectB: string;
  readonly kNPaPerM: number;
  readonly kT1PaPerM: number;
  readonly kT2PaPerM: number;
  readonly dNPaSPerM: number;
  readonly dT1PaSPerM: number;
  readonly dT2PaSPerM: number;
  readonly hasExplicitNormal: boolean;
  readonly normal: readonly [number, number, number];
  readonly hasExplicitTangentAxis: boolean;
  readonly tangentAxis: readonly [number, number, number];
}

export function hydrateMechanicalInterfaceDraft(
  iface: MechanicalInterfaceIR,
  isNew: boolean,
): MechanicalInterfaceEditorDraft {
  return {
    isNew,
    previousId: isNew ? null : iface.id,
    kind: iface.kind,
    id: iface.id,
    objectA: iface.object_a,
    objectB: iface.object_b,
    kNPaPerM: iface.k_n_pa_per_m,
    kT1PaPerM: iface.k_t1_pa_per_m,
    kT2PaPerM: iface.k_t2_pa_per_m,
    dNPaSPerM: iface.d_n_pa_s_per_m,
    dT1PaSPerM: iface.d_t1_pa_s_per_m,
    dT2PaSPerM: iface.d_t2_pa_s_per_m,
    hasExplicitNormal: iface.normal !== undefined,
    normal: iface.normal ? [iface.normal[0], iface.normal[1], iface.normal[2]] : [0, 0, 1],
    hasExplicitTangentAxis: iface.tangent_axis !== undefined,
    tangentAxis: iface.tangent_axis
      ? [iface.tangent_axis[0], iface.tangent_axis[1], iface.tangent_axis[2]]
      : [1, 0, 0],
  };
}

export function buildMechanicalInterfaceFromDraft(
  draft: MechanicalInterfaceEditorDraft,
): MechanicalInterfaceIR {
  return {
    kind: "schoenberg_linear_slip",
    id: draft.id.trim(),
    object_a: draft.objectA.trim(),
    object_b: draft.objectB.trim(),
    k_n_pa_per_m: draft.kNPaPerM,
    k_t1_pa_per_m: draft.kT1PaPerM,
    k_t2_pa_per_m: draft.kT2PaPerM,
    d_n_pa_s_per_m: draft.dNPaSPerM,
    d_t1_pa_s_per_m: draft.dT1PaSPerM,
    d_t2_pa_s_per_m: draft.dT2PaSPerM,
    ...(draft.hasExplicitNormal
      ? { normal: [draft.normal[0], draft.normal[1], draft.normal[2]] }
      : {}),
    ...(draft.hasExplicitTangentAxis
      ? {
          tangent_axis: [
            draft.tangentAxis[0],
            draft.tangentAxis[1],
            draft.tangentAxis[2],
          ],
        }
      : {}),
  };
}
