import type { ReactNode } from "react";

import { resolveCanonicalQuantityId } from "@/kernel/api/quantityIds";

export interface PhysicsSymbolParts {
  base: string;
  sub?: string;
}

const QUANTITY_SYMBOLS: Readonly<Record<string, PhysicsSymbolParts>> = {
  B_drive: { base: "B", sub: "drive" },
  E_ani: { base: "E", sub: "ani" },
  E_demag: { base: "E", sub: "demag" },
  E_dmi: { base: "E", sub: "DMI" },
  E_ex: { base: "E", sub: "ex" },
  E_ext: { base: "E", sub: "ext" },
  E_total: { base: "E", sub: "tot" },
  H_ani: { base: "H", sub: "ani" },
  H_ani_cubic: { base: "H", sub: "ani" },
  H_ant: { base: "H", sub: "ant" },
  H_demag: { base: "H", sub: "demag" },
  H_dmi: { base: "H", sub: "DMI" },
  H_dmi_bulk: { base: "H", sub: "DMI" },
  H_drive: { base: "H", sub: "drive" },
  H_eff: { base: "H", sub: "eff" },
  H_ex: { base: "H", sub: "ex" },
  H_ext: { base: "H", sub: "ext" },
  H_mel: { base: "H", sub: "mel" },
  H_oe: { base: "H", sub: "Oe" },
  H_rotated_dmi: { base: "H", sub: "DMI" },
  H_therm: { base: "H", sub: "th" },
  J_charge: { base: "J", sub: "c" },
  V_electric: { base: "V" },
  d_field: { base: "D" },
  dm_dt: { base: "∂m/∂t" },
  e_field: { base: "E" },
  eden_ani: { base: "e", sub: "ani" },
  eden_demag: { base: "e", sub: "demag" },
  eden_dmi: { base: "e", sub: "DMI" },
  eden_drive: { base: "e", sub: "drive" },
  eden_el: { base: "e", sub: "el" },
  eden_ex: { base: "e", sub: "ex" },
  eden_ext: { base: "e", sub: "ext" },
  eden_kin_el: { base: "e", sub: "kin" },
  eden_mel: { base: "e", sub: "mel" },
  eden_rotated_dmi: { base: "e", sub: "DMI" },
  eden_total: { base: "e", sub: "tot" },
  eps: { base: "ε" },
  gl_strain: { base: "E", sub: "GL" },
  m: { base: "m" },
  mat_aex: { base: "A", sub: "ex" },
  mat_alpha: { base: "α" },
  mat_dbulk: { base: "D", sub: "bulk" },
  mat_dind: { base: "D", sub: "ind" },
  mat_ms: { base: "M", sub: "s" },
  omega_lat_dot: { base: "Ω", sub: "lat" },
  omega_rot: { base: "ω", sub: "rot" },
  phi: { base: "φ" },
  phi_e: { base: "φ", sub: "e" },
  pk1_stress: { base: "P", sub: "PK1" },
  pk2_stress: { base: "S", sub: "PK2" },
  pressure: { base: "p" },
  sigma: { base: "σ" },
  sigma_edh: { base: "σ", sub: "EdH" },
  sigma_rot: { base: "σ", sub: "rot" },
  spin_current_tensor: { base: "J", sub: "s" },
  spin_potential: { base: "μ", sub: "s" },
  torque: { base: "τ" },
  u: { base: "u" },
  u_dot: { base: "u̇" },
};

export function quantitySymbolParts(quantityId: string | null | undefined): PhysicsSymbolParts {
  if (!quantityId) return { base: "f" };
  const canonical = resolveCanonicalQuantityId(quantityId);
  return QUANTITY_SYMBOLS[canonical] ?? { base: canonical || "f" };
}

export function renderQuantitySymbol(quantityId: string | null | undefined): ReactNode {
  const { base, sub } = quantitySymbolParts(quantityId);
  return (
    <span className="fm-sym">
      {base}
      {sub ? <sub>{sub}</sub> : null}
    </span>
  );
}
