function roundClean(value: number, sigDigits = 6): number {
  if (!Number.isFinite(value) || value === 0) return 0;
  return Number(value.toPrecision(sigDigits));
}

export interface ScenePhysicsMaterialPatch {
  Ms?: number;
  Aex?: number;
  Ku_perp_kJpm3?: number;
  d_nm?: number;
  alpha?: number;
  H0_mT?: number;
  theta_H_deg?: number;
  D_int_mJpm2?: number;
  gamma?: number;
}

/**
 * Extracts active session material, geometry thickness, external field, and
 * gyromagnetic ratio from `/v2/sessions/current/model/scene` so Analyze modules
 * (Dispersion and Eigensolve) initialize to the actual simulated film instead
 * of hardcoded Permalloy defaults.
 */
export function extractScenePhysicsMaterialPatch(
  scene: unknown,
): ScenePhysicsMaterialPatch | null {
  if (!scene || typeof scene !== "object") return null;
  const root = scene as Record<string, unknown>;
  const doc =
    root.scene_document && typeof root.scene_document === "object"
      ? (root.scene_document as Record<string, unknown>)
      : root;
  const patch: ScenePhysicsMaterialPatch = {};
  let foundAny = false;

  const materials = Array.isArray(doc.materials) ? doc.materials : [];
  for (const item of materials) {
    if (!item || typeof item !== "object") continue;
    const props = (item as Record<string, unknown>).properties;
    if (!props || typeof props !== "object") continue;
    const p = props as Record<string, unknown>;
    const ms = Number(p.Ms);
    if (Number.isFinite(ms) && ms > 0) {
      patch.Ms = ms;
      foundAny = true;
      const aex = Number(p.Aex);
      if (Number.isFinite(aex) && aex > 0) {
        patch.Aex = aex;
      }
      const alpha = Number(p.alpha);
      if (Number.isFinite(alpha) && alpha > 0) {
        patch.alpha = alpha;
      }
      const ku1 = Number(p.Ku1);
      if (Number.isFinite(ku1) && ku1 !== 0) {
        const axis = Array.isArray(p.anisU) ? p.anisU.map(Number) : [0, 0, 1];
        if (Math.abs(axis[2] ?? 0) >= 0.7) {
          patch.Ku_perp_kJpm3 = roundClean(ku1 * 1e-3);
        }
      }
      const dind = Number(p.Dind ?? p.D_int);
      if (Number.isFinite(dind) && dind !== 0) {
        patch.D_int_mJpm2 = roundClean(dind * 1e3);
      }
      break;
    }
  }

  const objects = Array.isArray(doc.objects) ? doc.objects : [];
  for (const obj of objects) {
    if (!obj || typeof obj !== "object") continue;
    const rec = obj as Record<string, unknown>;
    const geom = rec.geometry as Record<string, unknown> | undefined;
    const geomParams = geom?.geometry_params as Record<string, unknown> | undefined;
    const shape = rec.shape as Record<string, unknown> | undefined;
    const sizeArr = Array.isArray(geomParams?.size)
      ? geomParams.size
      : Array.isArray(shape?.size)
        ? shape.size
        : null;
    if (sizeArr && sizeArr.length === 3) {
      const dz = Number(sizeArr[2]);
      if (Number.isFinite(dz) && dz > 0 && dz < 1e-5) {
        patch.d_nm = roundClean(dz * 1e9);
        foundAny = true;
      }
    }
    const stack = Array.isArray(rec.physics_stack) ? rec.physics_stack : [];
    for (const term of stack) {
      if (!term || typeof term !== "object") continue;
      const t = term as Record<string, unknown>;
      if (t.enabled === false || !t.params || typeof t.params !== "object") continue;
      const tp = t.params as Record<string, unknown>;
      if (t.kind === "uniaxial_anisotropy") {
        const ku1 = Number(tp.ku1);
        const axis = Array.isArray(tp.axis) ? tp.axis.map(Number) : [0, 0, 1];
        if (Number.isFinite(ku1) && Math.abs(axis[2] ?? 0) >= 0.7) {
          patch.Ku_perp_kJpm3 = roundClean(ku1 * 1e-3);
          foundAny = true;
        }
      } else if (t.kind === "interfacial_dmi") {
        const dind = Number(tp.d_ind ?? tp.Dind ?? tp.d);
        if (Number.isFinite(dind)) {
          patch.D_int_mJpm2 = roundClean(dind * 1e3);
          foundAny = true;
        }
      }
    }
    if (patch.d_nm != null || patch.Ku_perp_kJpm3 != null) break;
  }

  const study =
    doc.study && typeof doc.study === "object"
      ? (doc.study as Record<string, unknown>)
      : null;
  if (study) {
    if (Array.isArray(study.external_field) && study.external_field.length === 3) {
      const [bx, by, bz] = study.external_field.map(Number);
      if (Number.isFinite(bx) && Number.isFinite(by) && Number.isFinite(bz)) {
        const bMagT = Math.hypot(bx, by, bz);
        if (bMagT > 0) {
          patch.H0_mT = roundClean(bMagT * 1e3);
          patch.theta_H_deg = roundClean(
            (Math.asin(Math.min(1, Math.abs(bz) / bMagT)) * 180) / Math.PI,
            5,
          );
          foundAny = true;
        }
      }
    }
    const solver =
      study.solver && typeof study.solver === "object"
        ? (study.solver as Record<string, unknown>)
        : null;
    const gammaFullmag = Number(solver?.gamma);
    if (Number.isFinite(gammaFullmag) && gammaFullmag > 1e3) {
      const MU0 = 4.0e-7 * Math.PI;
      const gammaGHzPerT = gammaFullmag / (2 * Math.PI * MU0 * 1e9);
      if (gammaGHzPerT > 10 && gammaGHzPerT < 60) {
        patch.gamma = roundClean(gammaGHzPerT);
        foundAny = true;
      }
    }
  }

  return foundAny ? patch : null;
}
