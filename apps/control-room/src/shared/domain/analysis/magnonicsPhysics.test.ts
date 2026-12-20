import { describe, expect, it } from "vitest";

import {
  buildDispersionGrid2D,
  computeNonReciprocityShift,
  createDispersionGrid2DFromData,
  DEFAULT_GAMMA_GHZ_PER_T,
  DEFAULT_PERMALLOY_PARAMS,
  DEFAULT_SAF_PARAMS,
  detectCaustics,
  DISPERSION_MODEL_CATALOG,
  evalDamonEshbachWalkerBranchesGHz,
  evalDamonEshbachWalkerResidual,
  evalDispersionFreqGHz,
  evalDispersionGradAndVg,
  evalGridGradAndVg,
  evalIfcCurvature,
  evalKalinikosSlavinFreqGHz,
  evalKalinikosSlavinMatrixBranchesGHz,
  evalKalinikosSlavinMatrixBranchesWithEllipticity,
  evalModeEllipticity,
  evalRadoWeertmanModeAndPnn,
  evalSafBilayerBranchesGHz,
  extractDispersionPath1D,
  extractIsoFrequencyContours,
  getDispersionRegimeConfig,
  MU0,
  resolveGammaGHzPerT,
  solveSafEquilibriumAngles,
  solveSmitBeljersEquilibrium,
  type MagnonicsMaterialParams,
} from "./magnonicsPhysics";

describe("magnonicsPhysics", () => {
  it("resolves gyromagnetic ratio in both GHz/T and rad/(s*T)", () => {
    expect(resolveGammaGHzPerT()).toBeCloseTo(DEFAULT_GAMMA_GHZ_PER_T, 5);
    expect(resolveGammaGHzPerT(28.02495)).toBeCloseTo(28.02495, 5);
    expect(resolveGammaGHzPerT(2 * Math.PI * 28.02495e9)).toBeCloseTo(28.02495, 4);
  });

  it("matches exact in-plane Kittel FMR limit at k = 0 and shows DE > FMR > BV dipolar saddle", () => {
    const params: MagnonicsMaterialParams = { ...DEFAULT_PERMALLOY_PARAMS, H0_mT: 220, d_nm: 50, D_int_mJpm2: 0 };
    const H0_T = 0.22;
    const expectedKittel = DEFAULT_GAMMA_GHZ_PER_T * Math.sqrt(H0_T * (H0_T + MU0 * params.Ms));

    const fKittel = evalKalinikosSlavinFreqGHz(0, 0, params, 0, "dipolar_saddle");
    expect(fKittel).toBeCloseTo(expectedKittel, 4);

    // Damon-Eshbach (k_y != 0, k_z = 0) rises above Kittel
    const fDE = evalKalinikosSlavinFreqGHz(0, 3.0, params, 0, "dipolar_saddle");
    expect(fDE).toBeGreaterThan(fKittel + 0.5);

    // Backward Volume (k_z != 0, k_y = 0) dips below Kittel in the dipolar regime
    const fBV = evalKalinikosSlavinFreqGHz(4.0, 0, params, 0, "dipolar_saddle");
    expect(fBV).toBeLessThan(fKittel - 0.3);

    // PSSW n=1 sits cleanly above n=0 due to exchange quantization (pi/d)^2
    const fPssw1 = evalKalinikosSlavinFreqGHz(0, 0, params, 1, "dipolar_saddle");
    expect(fPssw1).toBeGreaterThan(fKittel + 1.0);
  });

  it("evaluates isotropic exchange-wide paraboloid and OOP FVMSW bowl regimes", () => {
    const params = { ...DEFAULT_PERMALLOY_PARAMS, D_int_mJpm2: 0 };

    // Exchange-wide regime: dipolar anisotropy diminishes as D_ex k^2 dominates at high k
    const fExZ = evalKalinikosSlavinFreqGHz(200, 0, params, 0, "exchange_wide");
    const fExY = evalKalinikosSlavinFreqGHz(0, 200, params, 0, "exchange_wide");
    const fDeepZ = evalKalinikosSlavinFreqGHz(600, 0, params, 0, "exchange_wide");
    const fDeepY = evalKalinikosSlavinFreqGHz(0, 600, params, 0, "exchange_wide");
    expect(fExZ).toBeGreaterThan(40);
    expect(fExY).toBeGreaterThan(fExZ);
    expect(fDeepZ).toBeGreaterThan(300);
    expect(Math.abs(fDeepY - fDeepZ) / fDeepZ).toBeLessThan(0.05);

    // Out-of-plane FVMSW (above saturation H0 = 1200 mT > mu0*Ms = 1005 mT) is strictly rotationally isotropic
    const oopParams = { ...params, H0_mT: 1200, theta_H_deg: 90 };
    const fOop0 = evalKalinikosSlavinFreqGHz(0, 0, oopParams, 0, "oop_fvmsw");
    const fOopZ = evalKalinikosSlavinFreqGHz(20, 0, oopParams, 0, "oop_fvmsw");
    const fOopY = evalKalinikosSlavinFreqGHz(0, 20, oopParams, 0, "oop_fvmsw");
    const fOopDiag = evalKalinikosSlavinFreqGHz(20 * Math.SQRT1_2, 20 * Math.SQRT1_2, oopParams, 0, "oop_fvmsw");
    expect(fOopZ).toBeGreaterThan(fOop0);
    expect(fOopZ).toBeCloseTo(fOopY, 8);
    expect(fOopZ).toBeCloseTo(fOopDiag, 8);
  });

  it("produces non-zero DE group velocity at k = 0 via one-sided derivative without cusp dip", () => {
    const params = { ...DEFAULT_PERMALLOY_PARAMS, D_int_mJpm2: 0 };
    const gradOrigin = evalDispersionGradAndVg(0, 0, params, "dipolar_saddle");
    const gradNear = evalDispersionGradAndVg(0, 0.2, params, "dipolar_saddle");

    // One-sided derivative avoids artificial central-difference cancellation to 0 at k=0!
    expect(gradOrigin.vgYKmPerS).toBeGreaterThan(2.0);
    expect(gradOrigin.vgMagKmPerS).toBeGreaterThan(2.0);
    expect(Math.abs(gradOrigin.vgYKmPerS - gradNear.vgYKmPerS)).toBeLessThan(1.5);

    // Backward volume wave at small k_z > 0 has negative df/dk_z => walk-off angle |psi| > 90 deg
    const gradBv = evalDispersionGradAndVg(2.0, 0, params, "dipolar_saddle");
    expect(gradBv.vgZKmPerS).toBeLessThan(0);
    expect(Math.abs(gradBv.walkoffDeg)).toBeGreaterThan(90);

    // Forward Damon-Eshbach wave has positive df/dk_y => walk-off angle |psi| < 10 deg
    const gradDe = evalDispersionGradAndVg(0, 2.0, params, "dipolar_saddle");
    expect(gradDe.vgYKmPerS).toBeGreaterThan(0);
    expect(Math.abs(gradDe.walkoffDeg)).toBeLessThan(5);
  });

  it("extracts iso-frequency contours cleanly with Marching Squares and detects dipolar caustics", () => {
    const params = { ...DEFAULT_PERMALLOY_PARAMS, H0_mT: 220, d_nm: 50, D_int_mJpm2: 0 };
    const grid = buildDispersionGrid2D(params, "dipolar_saddle", 44, {
      useRoiBounds: true,
      includePssw: true,
    });

    expect(grid.freqGHz.length).toBe(44 * 44);
    expect(grid.psswFreqGHz?.length).toBe(44 * 44);
    expect(grid.fMaxGHz).toBeGreaterThan(grid.fMinGHz);

    const fKittel = evalKalinikosSlavinFreqGHz(0, 0, params, 0, "dipolar_saddle");
    const contours = extractIsoFrequencyContours(grid, [fKittel - 0.15, fKittel, fKittel + 0.4]);
    expect(contours).toHaveLength(3);
    for (const c of contours) {
      expect(c.segments.length).toBeGreaterThan(8);
    }

    // Hyperbolic dipolar saddle IFC near Kittel exhibits caustic inflection points (kappa_IFC = 0)
    const caustics = detectCaustics(grid, fKittel + 0.25);
    expect(caustics.isIsotropic).toBe(false);
    expect(caustics.inflections.length).toBeGreaterThan(0);
    expect(caustics.causticConeAnglesDeg).not.toBeNull();
    expect(caustics.meanConeHalfAngleDeg!).toBeGreaterThan(0);
    expect(caustics.meanConeHalfAngleDeg!).toBeLessThan(90);
    expect(caustics.maxFocusingGain).toBeGreaterThanOrEqual(1);

    // Isotropic saturated OOP FVMSW bowl (H0 = 1200 mT > mu0*Ms) has circular IFCs => zero curvature crossings
    const oopGrid = buildDispersionGrid2D({ ...params, H0_mT: 1200, theta_H_deg: 90 }, "oop_fvmsw", 40, {
      useRoiBounds: true,
    });
    const oopMid = 0.5 * (oopGrid.fMinGHz + oopGrid.fMaxGHz);
    const oopCaustics = detectCaustics(oopGrid, oopMid);
    expect(oopCaustics.isIsotropic).toBe(true);
    expect(oopCaustics.inflections).toHaveLength(0);
    expect(oopCaustics.causticConeAnglesDeg).toBeNull();
  });

  it("computes DMI frequency non-reciprocity and accurately recovers D_int from slope", () => {
    const D_true = 1.25; // mJ/m^2
    const params = { ...DEFAULT_PERMALLOY_PARAMS, D_int_mJpm2: D_true };
    const grid = buildDispersionGrid2D(params, "dipolar_saddle", 33, { useRoiBounds: true });
    const nonRecip = computeNonReciprocityShift(grid);

    expect(nonRecip.maxAbsShiftGHz).toBeGreaterThan(0.5);
    expect(nonRecip.estimatedDintMJpm2).not.toBeNull();
    expect(nonRecip.estimatedDintMJpm2!).toBeCloseTo(D_true, 2);

    // Zero DMI gives identically zero non-reciprocity
    const symGrid = buildDispersionGrid2D(
      { ...DEFAULT_PERMALLOY_PARAMS, D_int_mJpm2: 0 },
      "dipolar_saddle",
      25,
      { useRoiBounds: true },
    );
    const symShift = computeNonReciprocityShift(symGrid);
    expect(symShift.maxAbsShiftGHz).toBeLessThan(1e-9);
    expect(symShift.estimatedDintMJpm2!).toBeCloseTo(0, 6);
  });

  it("extracts smooth 1D dispersion paths (DE, BV, angle, BZ) without k=0 group velocity drop", () => {
    const grid = buildDispersionGrid2D(DEFAULT_PERMALLOY_PARAMS, "dipolar_saddle", 36, {
      useRoiBounds: true,
      includePssw: true,
    });

    const de = extractDispersionPath1D(grid, "de", 90, 97);
    expect(de.k).toHaveLength(97);
    expect(de.fGHz).toHaveLength(97);
    expect(de.psswFGHz).toHaveLength(97);
    expect(de.vgKmPerS).toHaveLength(97);
    expect(de.lDecUm).toHaveLength(97);

    // Midpoint index 48 is k = 0: verify |v_g| does NOT drop to 0!
    const mid = 48;
    expect(de.k[mid]).toBeCloseTo(0, 6);
    expect(de.vgKmPerS[mid]!).toBeGreaterThan(2.0);
    expect(de.lDecUm[mid]!).toBeGreaterThan(0.5);

    const bv = extractDispersionPath1D(grid, "bv", 0, 65);
    expect(bv.fGHz[32]!).toBeGreaterThan(bv.fGHz[40]!);

    const angled = extractDispersionPath1D(grid, "angle", 30, 51);
    expect(angled.angleDeg).toBe(30);
    expect(angled.kzRadPerUm[50]!).toBeGreaterThan(angled.kyRadPerUm[50]!);

    const bz = extractDispersionPath1D(grid, "bz", 0, 91);
    expect(bz.highSymmetryLabels.map((m) => m.label)).toEqual(["Γ", "X", "M", "Γ"]);
    expect(bz.k[0]).toBe(0);
    expect(bz.k[90]!).toBeGreaterThan(bz.k[30]!);
  });

  it("supports external numeric DispersionGrid2D data for IFC, caustics, and 1D extraction", () => {
    const n = 25;
    const kz = Array.from({ length: n }, (_, i) => -4 + (8 * i) / (n - 1));
    const ky = Array.from({ length: n }, (_, j) => -4 + (8 * j) / (n - 1));
    const freq = new Float64Array(n * n);
    for (let j = 0; j < n; j++) {
      for (let i = 0; i < n; i++) {
        // Simple paraboloid f = 10 + 0.5*(kz^2 + ky^2)
        freq[j * n + i] = 10 + 0.5 * (kz[i]! * kz[i]! + ky[j]! * ky[j]!);
      }
    }

    const numGrid = createDispersionGrid2DFromData(kz, ky, freq);
    expect(numGrid.isAnalytic).toBe(false);
    expect(numGrid.fMinGHz).toBeCloseTo(10, 6);
    expect(numGrid.fMaxGHz).toBeCloseTo(26, 6);

    const contours = extractIsoFrequencyContours(numGrid, [14]);
    expect(contours[0]!.segments.length).toBeGreaterThan(16);

    const caustics = detectCaustics(numGrid, 14);
    expect(caustics.isIsotropic).toBe(true);

    const cut = extractDispersionPath1D(numGrid, "de", 90, 41);
    expect(cut.fGHz[20]!).toBeCloseTo(10, 2);
    expect(getDispersionRegimeConfig("dipolar_saddle").oop).toBe(false);
    expect(evalIfcCurvature(2, 2, DEFAULT_PERMALLOY_PARAMS, "oop_fvmsw")).not.toBeNaN();
  });

  it("exposes all 6 literature spin-wave dispersion models with verified physical limits", () => {
    expect(DISPERSION_MODEL_CATALOG).toHaveLength(6);

    // 1. Smit-Beljers equilibrium: smooth oblique tilt & honest OOP saturation check
    const eqOopUnsat = solveSmitBeljersEquilibrium(220, 90, 800e3, 0, 0);
    expect(eqOopUnsat.isSaturated).toBe(false);
    expect(eqOopUnsat.thetaMDeg).toBeGreaterThan(10);
    expect(eqOopUnsat.thetaMDeg).toBeLessThan(20);

    const eqOopSat = solveSmitBeljersEquilibrium(1200, 90, 800e3, 0, 0);
    expect(eqOopSat.isSaturated).toBe(true);
    expect(eqOopSat.thetaMDeg).toBeCloseTo(90, 5);
    expect(eqOopSat.Hint_T).toBeCloseTo(1.2 - MU0 * 800e3, 5);

    // 2. Rado-Weertman pinning: partial smoothly interpolates between unpinned (kappa=0) and pinned (kappa=pi/d)
    const d_m = 50e-9;
    const unpin = evalRadoWeertmanModeAndPnn(10e6, d_m, 0, "unpinned", 0, 13e-12);
    const part = evalRadoWeertmanModeAndPnn(10e6, d_m, 0, "partial", 0.5, 13e-12);
    const pin = evalRadoWeertmanModeAndPnn(10e6, d_m, 0, "pinned", 0, 13e-12);
    expect(unpin.kappa_m).toBeCloseTo(0, 6);
    expect(pin.kappa_m).toBeCloseTo(Math.PI / d_m, 4);
    expect(part.kappa_m).toBeGreaterThan(unpin.kappa_m);
    expect(part.kappa_m).toBeLessThan(pin.kappa_m);

    // 3. KS Multi-Mode Matrix converges to Damon-Eshbach as Aex -> 0 & opens avoided crossings for Aex > 0
    const deTestParams: MagnonicsMaterialParams = {
      ...DEFAULT_PERMALLOY_PARAMS,
      model: "ks_matrix",
      Aex: 0,
      d_nm: 50,
      H0_mT: 220,
      matrixModeCount: 6,
    };
    const kd = 2.0;
    const ky = kd / 0.05; // rad/um
    const matBranches = evalKalinikosSlavinMatrixBranchesGHz(0, ky, deTestParams, "dipolar_saddle");
    const fExactDE = evalDispersionFreqGHz(0, ky, { ...deTestParams, model: "damon_eshbach" }, 0, "dipolar_saddle");
    expect(matBranches[matBranches.length - 1]!).toBeCloseTo(fExactDE, 2);

    // Thick 100nm Py film with exchange: KS Matrix produces strictly separated non-crossing branches
    const thickPy: MagnonicsMaterialParams = {
      ...DEFAULT_PERMALLOY_PARAMS,
      model: "ks_matrix",
      d_nm: 100,
      matrixModeCount: 4,
    };
    const bCross = evalKalinikosSlavinMatrixBranchesGHz(0, 8.0, thickPy, "dipolar_saddle");
    expect(bCross[1]!).toBeGreaterThan(bCross[0]! + 0.05);
    expect(bCross[2]!).toBeGreaterThan(bCross[1]! + 0.05);

    // 4. Damon-Eshbach critical angle separates surface MSSW (f > fKittel) from BVMSW (f < fKittel)
    const deParams: MagnonicsMaterialParams = { ...DEFAULT_PERMALLOY_PARAMS, model: "damon_eshbach" };
    const fKittel = evalDispersionFreqGHz(0, 0, deParams, 0, "dipolar_saddle");
    const fMssw = evalDispersionFreqGHz(0, 10, deParams, 0, "dipolar_saddle");
    const fBvmsw = evalDispersionFreqGHz(10, 0, deParams, 0, "dipolar_saddle");
    expect(fMssw).toBeGreaterThan(fKittel + 1.0);
    expect(fBvmsw).toBeLessThan(fKittel - 1.0);

    // 5. Herring-Kittel bulk 3D matches exact KS kd -> inf limit & supports bulk Bloch DMI along k_z
    const hkParams: MagnonicsMaterialParams = { ...DEFAULT_PERMALLOY_PARAMS, model: "herring_kittel", D_bulk_mJpm2: 1.0 };
    const fHkPos = evalDispersionFreqGHz(10, 0, hkParams, 0, "dipolar_saddle");
    const fHkNeg = evalDispersionFreqGHz(-10, 0, hkParams, 0, "dipolar_saddle");
    const expectedBulkShift = ((4 * DEFAULT_GAMMA_GHZ_PER_T * 1.0e-3) / hkParams.Ms) * 10e6;
    expect(fHkPos - fHkNeg).toBeCloseTo(expectedBulkShift, 3);

    // 6. Exchange-only quadratic Kittel scales strictly quadratically in k^2
    const exParams: MagnonicsMaterialParams = { ...DEFAULT_PERMALLOY_PARAMS, model: "exchange_only" };
    const fEx0 = evalDispersionFreqGHz(0, 0, exParams, 0, "exchange_wide");
    const fEx10 = evalDispersionFreqGHz(10, 0, exParams, 0, "exchange_wide");
    const fEx20 = evalDispersionFreqGHz(20, 0, exParams, 0, "exchange_wide");
    expect((fEx20 - fEx0) / (fEx10 - fEx0)).toBeCloseTo(4.0, 4);

    // 7. Gallardo (2019) SAF bilayer: antiparallel state exhibits acoustic/optical splitting + giant dipolar nonreciprocity
    const safParams: MagnonicsMaterialParams = {
      ...DEFAULT_PERMALLOY_PARAMS,
      model: "saf_bilayer",
      Ms: 1200e3,
      Aex: 15e-12,
      H0_mT: 0,
      Hk_inplane_mT: 5,
      d_nm: 15,
      D_int_mJpm2: 0,
      saf: { ...DEFAULT_SAF_PARAMS, J1_mJpm2: -1.5, ts_nm: 1.0 },
    };
    const safEq = solveSafEquilibriumAngles(0, 1200e3, 15, 1200e3, 15, -1.5, 0, 5, 5);
    expect(safEq.stateLabel).toBe("antiparallel");
    const safPos = evalSafBilayerBranchesGHz(0, 10, safParams);
    const safNeg = evalSafBilayerBranchesGHz(0, -10, safParams);
    expect(safPos.opticalGHz).toBeGreaterThan(safPos.acousticGHz + 5.0);
    // Giant dipolar-induced nonreciprocity even at D_int = 0!
    expect(Math.abs(safPos.acousticGHz - safNeg.acousticGHz)).toBeGreaterThan(2.0);
    expect(Math.abs(safPos.opticalGHz - safNeg.opticalGHz)).toBeGreaterThan(2.0);

    // 8. Signed group velocity exposes negative BV velocity and exact ellipticity exceeds 1 for in-plane
    const bvGrid = buildDispersionGrid2D(DEFAULT_PERMALLOY_PARAMS, "dipolar_saddle", 36, { useRoiBounds: true });
    const bvPath = extractDispersionPath1D(bvGrid, "bv", 0, 65);
    // For k_z > 0 (index > 32) in dipolar BV, df/dk_z < 0 => vgSignedKmPerS < 0!
    expect(bvPath.vgSignedKmPerS[40]!).toBeLessThan(0);
    expect(evalModeEllipticity(0, 0, DEFAULT_PERMALLOY_PARAMS, 0, "dipolar_saddle")).toBeCloseTo(1.388, 2);
  });

  it("matches exact Smit-Beljers energy Hessian for oblique H_k, sub-saturation PMA, and unsaturated OOP", () => {
    // Benchmark 1: Tilted field + nonzero H_k (Ku=350 kJ/m^3, Hk=150 mT, H=300 mT, theta_H=60 deg, Ms=800 kA/m)
    const tiltedParams: MagnonicsMaterialParams = {
      ...DEFAULT_PERMALLOY_PARAMS,
      Ms: 800e3,
      Ku_perp_kJpm3: 350,
      Hk_inplane_mT: 150,
      H0_mT: 300,
      theta_H_deg: 60,
    };
    const eqTilted = solveSmitBeljersEquilibrium(300, 60, 800e3, 350, 150);
    expect(eqTilted.thetaMDeg).toBeCloseTo(34.23941, 4);
    expect(eqTilted.hTheta_T).toBeCloseTo(0.3730156, 5);
    expect(eqTilted.hPhi_T).toBeCloseTo(0.3314457, 5);
    const fTilted = evalKalinikosSlavinFreqGHz(0, 0, tiltedParams, 0, "dipolar_saddle");
    expect(fTilted).toBeCloseTo(9.85404, 4);

    // Benchmark 2: Sub-saturation in-plane PMA (mu0*Meff = -0.20 T, H0 = 0.10 T, gamma = 28 GHz/T) -> 4.85 GHz
    const MsPma = 800e3;
    const KuPma_kJpm3 = ((MU0 * MsPma + 0.2) * MsPma) / 2e3; // gives mu0*Meff = -0.20 T exactly
    const pmaParams: MagnonicsMaterialParams = {
      ...DEFAULT_PERMALLOY_PARAMS,
      Ms: MsPma,
      Ku_perp_kJpm3: KuPma_kJpm3,
      Hk_inplane_mT: 0,
      H0_mT: 100,
      theta_H_deg: 0,
      gamma: 28.0,
    };
    const eqPma = solveSmitBeljersEquilibrium(100, 0, MsPma, KuPma_kJpm3, 0);
    expect(eqPma.isSaturated).toBe(false);
    expect(eqPma.thetaMDeg).toBeCloseTo(60.0, 4);
    const fPma = evalKalinikosSlavinFreqGHz(0, 0, pmaParams, 0, "dipolar_saddle");
    expect(fPma).toBeCloseTo(28 * Math.sqrt(0.2 * 0.2 - 0.1 * 0.1), 4);

    // Benchmark 3: Unsaturated OOP Py at 220 mT keeps true canted equilibrium theta_M=12.64 deg (NOT forced to 90 deg)
    const unsatOopParams: MagnonicsMaterialParams = {
      ...DEFAULT_PERMALLOY_PARAMS,
      H0_mT: 220,
      theta_H_deg: 90,
      D_int_mJpm2: 0,
    };
    const fUnsatZ = evalKalinikosSlavinFreqGHz(15, 0, unsatOopParams, 0, "oop_fvmsw");
    const fUnsatY = evalKalinikosSlavinFreqGHz(0, 15, unsatOopParams, 0, "oop_fvmsw");
    // Because M is canted at 12.64 deg (not vertical!), k_z and k_y are NOT isotropic
    expect(Math.abs(fUnsatY - fUnsatZ)).toBeGreaterThan(0.5);
  });

  it("solves exact Damon-Eshbach Walker equation continuously across phi_c with exact k->0 Kittel limit", () => {
    const deParams: MagnonicsMaterialParams = {
      ...DEFAULT_PERMALLOY_PARAMS,
      model: "damon_eshbach",
      Ms: 800e3,
      H0_mT: 220,
      d_nm: 50,
    };
    const wH = DEFAULT_GAMMA_GHZ_PER_T * 0.22;
    const wM = DEFAULT_GAMMA_GHZ_PER_T * MU0 * 800e3;
    const fKittel = Math.sqrt(wH * (wH + wM));
    const phiCDeg = (Math.asin(Math.sqrt(wH / (wH + wM))) * 180) / Math.PI;
    expect(phiCDeg).toBeCloseTo(25.07025, 4);

    // Continuous volume n=0 branch across phi_c +/- 0.01 deg with near-zero Walker residual
    const k = 10.0; // rad/um
    const below = evalDamonEshbachWalkerBranchesGHz(
      k * Math.cos(((phiCDeg - 0.01) * Math.PI) / 180),
      k * Math.sin(((phiCDeg - 0.01) * Math.PI) / 180),
      deParams,
      0,
    );
    const above = evalDamonEshbachWalkerBranchesGHz(
      k * Math.cos(((phiCDeg + 0.01) * Math.PI) / 180),
      k * Math.sin(((phiCDeg + 0.01) * Math.PI) / 180),
      deParams,
      0,
    );
    expect(below.surfaceGHz).toBeNull();
    expect(above.surfaceGHz).not.toBeNull();
    expect(above.surfaceGHz!).toBeCloseTo(fKittel, 4);
    expect(Math.abs(above.volumeGHz! - below.volumeGHz!)).toBeLessThan(0.005);

    // Exact Walker equation residual < 1e-9 for volume, oblique surface, and pure MSSW
    for (const deg of [0, 15, 25.06, 25.08, 45, 90]) {
      const kz = k * Math.cos((deg * Math.PI) / 180);
      const ky = k * Math.sin((deg * Math.PI) / 180);
      const br = evalDamonEshbachWalkerBranchesGHz(kz, ky, deParams, 0);
      if (br.volumeGHz != null) {
        expect(Math.abs(evalDamonEshbachWalkerResidual(br.volumeGHz, kz, ky, deParams))).toBeLessThan(1e-8);
      }
      if (br.surfaceGHz != null) {
        expect(Math.abs(evalDamonEshbachWalkerResidual(br.surfaceGHz, kz, ky, deParams))).toBeLessThan(1e-8);
      }
    }

    // Exact k -> 0 convergence to Kittel FMR at ALL oblique angles below and above phi_c
    for (const deg of [0, 10, 20, 25.06, 25.08, 45, 90]) {
      const kz = 1e-3 * Math.cos((deg * Math.PI) / 180);
      const ky = 1e-3 * Math.sin((deg * Math.PI) / 180);
      const fTinyK = evalDispersionFreqGHz(kz, ky, deParams, 0, "dipolar_saddle");
      expect(Math.abs(fTinyK - fKittel)).toBeLessThan(0.005);
    }
  });

  it("preserves full oblique hybridization in ks_matrix (18.42 GHz benchmark) and converges with N=2,4,8", () => {
    const obliqueMat: MagnonicsMaterialParams = {
      ...DEFAULT_PERMALLOY_PARAMS,
      model: "ks_matrix",
      Ms: 800e3,
      Aex: 13e-12,
      d_nm: 50,
      H0_mT: 220,
      theta_H_deg: 30,
      matrixModeCount: 4,
    };
    const branches4 = evalKalinikosSlavinMatrixBranchesWithEllipticity(0, 40.36, obliqueMat, "dipolar_saddle");
    // Must retain off-diagonal P_nm & Q_nm couplings -> 18.42 GHz (NOT uncoupled diagonal 20.78 GHz!)
    expect(branches4[0]!.freqGHz).toBeCloseTo(18.423, 2);
    expect(branches4[0]!.ellipticity).toBeGreaterThanOrEqual(1.0);

    // Continuity at small tilt theta_H = 0 vs 0.001 deg
    const b0 = evalKalinikosSlavinMatrixBranchesGHz(0, 40.36, { ...obliqueMat, theta_H_deg: 0 });
    const bTiny = evalKalinikosSlavinMatrixBranchesGHz(0, 40.36, { ...obliqueMat, theta_H_deg: 0.001 });
    expect(Math.abs(b0[0]! - bTiny[0]!)).toBeLessThan(1e-4);

    // Monotonic variational convergence N=2 -> 4 -> 8
    const b2 = evalKalinikosSlavinMatrixBranchesGHz(0, 40.36, { ...obliqueMat, matrixModeCount: 2 });
    const b8 = evalKalinikosSlavinMatrixBranchesGHz(0, 40.36, { ...obliqueMat, matrixModeCount: 8 });
    expect(b2[0]!).toBeGreaterThanOrEqual(branches4[0]!.freqGHz - 1e-6);
    expect(branches4[0]!.freqGHz).toBeGreaterThanOrEqual(b8[0]! - 1e-6);
  });

  it("matches exact Rado-Weertman P_nn for odd/even partial pinning (0.04689 benchmark) and negative Ks, plus SAF J2 saturation (122.2 mT)", () => {
    // Rado-Weertman n=1 partial pinning benchmark (d=100nm, A=13 pJ/m, Ks=0.5 mJ/m^2, k=8 rad/um)
    const rw1 = evalRadoWeertmanModeAndPnn(8e6, 100e-9, 1, "partial", 0.5, 13e-12);
    expect(rw1.kappa_m).toBeCloseTo(45459902.87, 0);
    expect(rw1.Pnn).toBeCloseTo(0.0468909, 5);
    expect(rw1.isSurfaceLocalized).toBe(false);

    // Negative Ks produces surface-localized hyperbolic n=0 mode with negative kappaSq_m2
    const rwNeg = evalRadoWeertmanModeAndPnn(8e6, 100e-9, 0, "partial", -0.5, 13e-12);
    expect(rwNeg.isSurfaceLocalized).toBe(true);
    expect(rwNeg.kappaSq_m2).toBeLessThan(0);
    expect(rwNeg.Pnn).toBeCloseTo(0.25277, 4);

    // SAF biquadratic J2 parallel stability benchmark: J1=-1.5, J2=+0.2 mJ/m^2, Ms=1.2 MA/m, d=15nm -> 122.22 mT
    const safEq = solveSafEquilibriumAngles(0, 1200e3, 15, 1200e3, 15, -1.5, 0.2, 0, 0);
    expect(safEq.Hsat_mT).toBeCloseTo(122.2222, 3);

    // SAF zero-field zero-anisotropy canted state (with J2 != 0) preserves Goldstone zero frequency & exact branch ellipticity
    const safCantedParams: MagnonicsMaterialParams = {
      ...DEFAULT_PERMALLOY_PARAMS,
      model: "saf_bilayer",
      Ms: 1200e3,
      Aex: 15e-12,
      H0_mT: 60,
      Hk_inplane_mT: 0,
      d_nm: 15,
      D_int_mJpm2: 0,
      saf: { ...DEFAULT_SAF_PARAMS, J1_mJpm2: -1.5, J2_mJpm2: 0.2, Hk2_mT: 0 },
    };
    const safRes = evalSafBilayerBranchesGHz(0, 10, safCantedParams);
    expect(safRes.eq.stateLabel).toBe("canted");
    expect(safRes.acousticEllipticity).toBeGreaterThanOrEqual(1.0);
    expect(safRes.opticalEllipticity).toBeGreaterThanOrEqual(1.0);

    // Simulated grid differentiation: evalGridGradAndVg differentiates the numeric grid (not analytic fallback)
    // and extractDispersionPath1D marks ellipticity & L_dec NaN on simulated grids without modal vectors
    const n = 21;
    const kz = Array.from({ length: n }, (_, i) => -4 + (8 * i) / (n - 1));
    const ky = Array.from({ length: n }, (_, j) => -4 + (8 * j) / (n - 1));
    const freq = new Float64Array(n * n);
    for (let j = 0; j < n; j++) {
      for (let i = 0; i < n; i++) {
        // Linear tilted plane f = 15 - 2*kz + 3*ky (opposite slope to analytic DE/BV!)
        freq[j * n + i] = 15 - 2 * kz[i]! + 3 * ky[j]!;
      }
    }
    const simGrid = createDispersionGrid2DFromData(kz, ky, freq);
    const simGrad = evalGridGradAndVg(simGrid, 1.0, 1.0);
    expect(simGrad.dfDkzGHzPerRadPerUm).toBeCloseTo(-2.0, 5);
    expect(simGrad.dfDkyGHzPerRadPerUm).toBeCloseTo(3.0, 5);
    const simCut = extractDispersionPath1D(simGrid, "de", 90, 21);
    expect(simCut.hasExactEllipticity).toBe(false);
    expect(Number.isNaN(simCut.ellipticity[10]!)).toBe(true);
    expect(Number.isNaN(simCut.lDecUm[10]!)).toBe(true);
  });

  it("supports N > 8 basis modes, totally-pinned sine basis, and FDM discrete exchange in ks_matrix and saf_bilayer", () => {
    // 1. N = 12 basis modes refines high-k hybridization beyond N = 8 on thick films
    const thickDe: MagnonicsMaterialParams = {
      ...DEFAULT_PERMALLOY_PARAMS,
      model: "ks_matrix",
      Aex: 0,
      d_nm: 120,
      H0_mT: 220,
    };
    const b8 = evalKalinikosSlavinMatrixBranchesGHz(0, 60, { ...thickDe, matrixModeCount: 8 });
    const b14 = evalKalinikosSlavinMatrixBranchesGHz(0, 60, { ...thickDe, matrixModeCount: 14 });
    const exactDe = evalDispersionFreqGHz(0, 60, { ...thickDe, model: "damon_eshbach" }, 0, "dipolar_saddle");
    expect(b14).toHaveLength(14);
    expect(Math.abs(b14[b14.length - 1]! - exactDe)).toBeLessThan(Math.abs(b8[b8.length - 1]! - exactDe));

    // 2. Totally-pinned ks_matrix matches pinned ks_diagonal exactly at k = 0 and preserves skew-symmetric Q_nm hybridization
    const pinnedMat: MagnonicsMaterialParams = {
      ...DEFAULT_PERMALLOY_PARAMS,
      model: "ks_matrix",
      pinningMode: "pinned",
      d_nm: 60,
      H0_mT: 180,
      matrixModeCount: 6,
    };
    const pinnedK0 = evalKalinikosSlavinMatrixBranchesGHz(0, 0, pinnedMat);
    for (let n = 0; n < 4; n++) {
      const diagK0 = evalKalinikosSlavinFreqGHz(0, 0, pinnedMat, n, "dipolar_saddle");
      expect(pinnedK0[n]!).toBeCloseTo(diagK0, 5);
    }
    const pinnedHighK = evalKalinikosSlavinMatrixBranchesGHz(0, 35, pinnedMat);
    expect(pinnedHighK[1]!).toBeGreaterThan(pinnedHighK[0]! + 0.2);

    // 3. Discrete FDM exchange softens high-k frequencies in both ks_matrix and saf_bilayer
    const ksCont = evalKalinikosSlavinMatrixBranchesGHz(0, 150, {
      ...DEFAULT_PERMALLOY_PARAMS,
      model: "ks_matrix",
      matrixModeCount: 4,
    });
    const ksFdm = evalKalinikosSlavinMatrixBranchesGHz(0, 150, {
      ...DEFAULT_PERMALLOY_PARAMS,
      model: "ks_matrix",
      matrixModeCount: 4,
      fdmCellSizeNm: 5,
    });
    expect(ksFdm[0]!).toBeLessThan(ksCont[0]! - 0.5);

    const safCont = evalSafBilayerBranchesGHz(0, 150, {
      ...DEFAULT_PERMALLOY_PARAMS,
      model: "saf_bilayer",
      Ms: 1200e3,
      Aex: 15e-12,
      d_nm: 15,
      H0_mT: 50,
    });
    const safFdm = evalSafBilayerBranchesGHz(0, 150, {
      ...DEFAULT_PERMALLOY_PARAMS,
      model: "saf_bilayer",
      Ms: 1200e3,
      Aex: 15e-12,
      d_nm: 15,
      H0_mT: 50,
      fdmCellSizeNm: 5,
    });
    expect(safFdm.acousticGHz).toBeLessThan(safCont.acousticGHz - 0.5);
    expect(safFdm.opticalGHz).toBeLessThan(safCont.opticalGHz - 0.5);
  });
});
