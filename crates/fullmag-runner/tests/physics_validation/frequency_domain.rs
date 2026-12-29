use super::*;
use fullmag_ir::{
    ExecutionDevice, FemFrequencyResponsePlanIR, FrequencyExcitationIR,
    FrequencyResponseNormalizationIR, FrequencySweepIR, SpatialRfProfileIR,
};
use fullmag_runner::{
    assemble_llg_tangent_rf_rhs, evaluate_localized_rf_source_field,
    evaluate_modal_expansion_driven_response, isotropic_macrospin_circular_response,
    solve_fem_frequency_response_reference_operator,
};
use num_complex::Complex64;

const MU0: f64 = 4.0e-7 * std::f64::consts::PI;

fn build_bar_tet_mesh(nx: usize, lx_m: f64, ly_m: f64, lz_m: f64) -> MeshIR {
    let dx = lx_m / (nx as f64);
    let mut nodes = Vec::with_capacity((nx + 1) * 4);
    for ix in 0..=nx {
        let x = ix as f64 * dx;
        nodes.push([x, 0.0, 0.0]);
        nodes.push([x, ly_m, 0.0]);
        nodes.push([x, 0.0, lz_m]);
        nodes.push([x, ly_m, lz_m]);
    }
    let idx = |ix: usize, iy: usize, iz: usize| -> u32 { (ix * 4 + iz * 2 + iy) as u32 };
    let mut elements = Vec::with_capacity(nx * 6);
    for ix in 0..nx {
        let n000 = idx(ix, 0, 0);
        let n100 = idx(ix + 1, 0, 0);
        let n010 = idx(ix, 1, 0);
        let n110 = idx(ix + 1, 1, 0);
        let n001 = idx(ix, 0, 1);
        let n101 = idx(ix + 1, 0, 1);
        let n011 = idx(ix, 1, 1);
        let n111 = idx(ix + 1, 1, 1);
        // Translation-invariant 6-tetrahedron Kuhn decomposition: conforming across x-faces
        // (diagonal (y=0,z=0)-(y=1,z=1) on both x=0 and x=1) with strictly positive orientation.
        elements.push([n000, n100, n110, n111]);
        elements.push([n000, n100, n111, n101]);
        elements.push([n000, n001, n101, n111]);
        elements.push([n000, n010, n111, n110]);
        elements.push([n000, n010, n011, n111]);
        elements.push([n000, n001, n111, n011]);
    }
    let element_markers = vec![1u32; elements.len()];
    MeshIR::from_legacy_tet4(
        format!("fd18_bar_{nx}"),
        nodes,
        elements,
        element_markers,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        std::collections::HashMap::new(),
    )
}

fn fd18_cube_mesh(side_nm: f64) -> MeshIR {
    let side_m = side_nm * 1e-9;
    build_bar_tet_mesh(1, side_m, side_m, side_m)
}

fn build_fr_plan(
    mesh: MeshIR,
    m0: Vec<[f64; 3]>,
    material: MaterialIR,
    external_field: [f64; 3],
    enable_exchange: bool,
    excitation: FrequencyExcitationIR,
    frequencies_hz: Vec<f64>,
) -> FemFrequencyResponsePlanIR {
    FemFrequencyResponsePlanIR {
        dg0_material: None,
        mapped_uniform_handoff_sha256: None,
        mesh_name: mesh.mesh_name.clone(),
        mesh_source: None,
        mesh,
        object_segments: Vec::new(),
        mesh_parts: Vec::new(),
        mesh_build_report: None,
        domain_mesh_mode: fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh,
        domain_mesh_workflow_mode: None,
        domain_frame: None,
        fe_order: 1,
        hmax: 20e-9,
        equilibrium_magnetization: m0,
        material,
        operator: EigenOperatorConfigIR {
            kind: EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        equilibrium: EquilibriumSourceIR::Provided,
        k_sampling: None,
        normalization: FrequencyResponseNormalizationIR::UnitL2,
        damping_policy: EigenDampingPolicyIR::Include,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: Default::default(),
        excitation,
        frequencies_hz: FrequencySweepIR { values_hz: frequencies_hz },
        solver_policy: None,
        enable_exchange,
        enable_demag: false,
        interfacial_dmi: None,
        dmi_interface_normal: None,
        bulk_dmi: None,
        external_field: Some(external_field),
        gyromagnetic_ratio: 2.211e5,
        precision: ExecutionPrecision::Double,
        requested_device: ExecutionDevice::Cpu,
        exchange_bc: ExchangeBoundaryCondition::Neumann,
        demag_realization: None,
        air_box_config: None,
        demag_solver_policy: None,
        periodic_constraint_sets: Vec::new(),
        equilibrium_provenance: None,
        include_mechanics: false,
        mechanical_plan: None,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    }
}

#[test]
fn frequency_domain_golden_artifacts_are_contract_shaped() {
    let golden_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("tests/golden/frequency_domain/exchange_chain_gamma_x");

    let problem: serde_json::Value = serde_json::from_slice(
        &std::fs::read(golden_dir.join("problem.json")).expect("problem golden should exist"),
    )
    .expect("problem golden should be valid json");
    assert_eq!(
        problem["physics"]["spin_wave_bc"]["phase_convention"],
        "exp_minus_i_k_dot_delta_r"
    );

    let spectrum: serde_json::Value = serde_json::from_slice(
        &std::fs::read(golden_dir.join("spectrum.v2.json"))
            .expect("spectrum.v2 golden should exist"),
    )
    .expect("spectrum.v2 golden should be valid json");
    assert_eq!(spectrum["schema_version"], "eigen_spectrum.v2");
    assert_eq!(spectrum["samples"][1]["label"], "X");
    assert_eq!(spectrum["samples"][1]["path_s"], 50_000_000.0);
    assert_eq!(spectrum["samples"][1]["modes"][0]["branch_id"], 0);

    let branches: serde_json::Value = serde_json::from_slice(
        &std::fs::read(golden_dir.join("branches.v2.json"))
            .expect("branches.v2 golden should exist"),
    )
    .expect("branches.v2 golden should be valid json");
    assert_eq!(branches["schema_version"], "eigen_branches.v2");
    assert_eq!(branches["branches"][0]["points"][1]["sample_index"], 1);
    assert_eq!(branches["branches"][0]["points"][1]["overlap_prev"], 0.99);

    let dispersion = std::fs::read_to_string(golden_dir.join("dispersion.csv"))
        .expect("csv golden should exist");
    let header = dispersion.lines().next().expect("csv should have a header");
    for required in [
        "sample_index",
        "path_s_rad_per_m",
        "kx_rad_per_m",
        "ky_rad_per_m",
        "kz_rad_per_m",
        "branch_id",
        "residual_norm",
    ] {
        assert!(
            header.split(',').any(|column| column == required),
            "golden dispersion.csv header must contain {required}, got {header}"
        );
    }
}

#[test]
fn fd18_reference_rejects_p2_before_using_only_the_vertex_trace() {
    let mesh = fd18_cube_mesh(20.0);
    let vertices = mesh.nodes.len();
    let coefficients = mesh.p2_tet4_dof_count().unwrap();
    let mut plan = build_fr_plan(
        mesh,
        vec![[0.0, 0.0, 1.0]; vertices],
        fem_permalloy(),
        [0.0, 0.0, 80_000.0],
        true,
        FrequencyExcitationIR {
            field_au_per_m: [10.0, 0.0, 0.0],
            phase_rad: 0.0,
            spatial_profile: None,
        },
        vec![1.0e9],
    );
    plan.fe_order = 2;
    for count in [vertices, coefficients] {
        plan.equilibrium_magnetization.resize(count, [0.0, 0.0, 1.0]);
        let error = solve_fem_frequency_response_reference_operator(&plan).unwrap_err();
        assert!(error.message.contains("P1"), "unexpected refusal: {error}");
    }
}

/// FD18a: Macrospin Kittel DC susceptibility, resonant frequency, resonant
/// absorption magnitude, Lorentzian FWHM = 2 * alpha * f0, and exact agreement
/// with the analytical circular-drive oracle.
#[test]
fn fd18_macrospin_kittel_dc_susceptibility_resonance_and_lorentzian_linewidth() {
    let mesh = fd18_cube_mesh(20.0);
    let n_nodes = mesh.nodes.len();
    let m0 = vec![[0.0, 0.0, 1.0]; n_nodes];
    let h0 = 80_000.0_f64; // A/m (~100.5 mT)
    let alpha = 0.01_f64;
    let gamma0 = 2.211e5_f64;
    let f0 = gamma0 * h0 / std::f64::consts::TAU;
    let fwhm_expected = 2.0 * alpha * f0;

    let mut mat = fem_permalloy();
    mat.damping = alpha;

    // Sample DC, exact resonance, half-maximum points (f0 +/- alpha * f0), and dense sweep around f0.
    let mut freqs = vec![0.0, f0, f0 - alpha * f0, f0 + alpha * f0];
    let n_sweep = 41;
    for i in 0..n_sweep {
        let frac = (i as f64) / ((n_sweep - 1) as f64);
        freqs.push(f0 * (1.0 - 4.0 * alpha + 8.0 * alpha * frac));
    }

    let plan = build_fr_plan(
        mesh,
        m0,
        mat,
        [0.0, 0.0, h0],
        true,
        FrequencyExcitationIR {
            field_au_per_m: [10.0, 0.0, 0.0],
            phase_rad: 0.0,
            spatial_profile: None,
        },
        freqs,
    );

    let sweep = solve_fem_frequency_response_reference_operator(&plan)
        .expect("FD18a macrospin sweep must succeed");
    assert_eq!(sweep.active_node_count, n_nodes);
    for pt in &sweep.points {
        assert!(
            pt.relative_residual_l2 < 1.0e-12,
            "FD18a residual too large at f={}: {}",
            pt.frequency_hz,
            pt.relative_residual_l2
        );
        assert!(
            pt.tangent_leakage_max < 1.0e-14,
            "FD18a tangent leakage too large: {}",
            pt.tangent_leakage_max
        );
    }

    // 1. Exact DC susceptibility: chi_xx(0) = +1/H0 (m/A), chi_SI(0) = Ms / H0
    let chi_dc = sweep.points[0].chi_drive_norm_m_per_a;
    let expected_dc = 1.0 / h0;
    assert!(
        ((chi_dc.re - expected_dc) / expected_dc).abs() < 1.0e-12 && chi_dc.im.abs() < 1.0e-12 / h0,
        "FD18a DC susceptibility mismatch: got {chi_dc:?}, expected {expected_dc}"
    );
    let expected_si_dc = 800e3 / h0;
    assert!(
        ((sweep.points[0].chi_drive_si.re - expected_si_dc) / expected_si_dc).abs() < 1.0e-12,
        "FD18a dimensionless SI DC susceptibility mismatch"
    );

    // 2. Resonant absorption at f0: Im(chi_xx(f0)) = -1/(2 * alpha * H0)
    let chi_res = sweep.points[1].chi_drive_norm_m_per_a;
    let expected_im_res = -1.0 / (2.0 * alpha * h0);
    assert!(
        chi_res.im < 0.0 && ((chi_res.im - expected_im_res) / expected_im_res).abs() < 5.0e-4,
        "FD18a resonant absorption mismatch: got {chi_res:?}, expected Im={expected_im_res}"
    );

    // 3. Lorentzian half-maximum at f0 +/- alpha * f0 (FWHM = 2 * alpha * f0)
    let im_minus = -sweep.points[2].chi_drive_norm_m_per_a.im;
    let im_plus = -sweep.points[3].chi_drive_norm_m_per_a.im;
    let im_peak = -chi_res.im;
    assert!(
        ((im_minus / im_peak) - 0.5).abs() < 0.02 && ((im_plus / im_peak) - 0.5).abs() < 0.02,
        "FD18a Lorentzian half-max points deviate from 0.5*peak: minus={}, plus={}, fwhm_expected={}",
        im_minus / im_peak,
        im_plus / im_peak,
        fwhm_expected
    );

    // 4. Peak frequency in sweep matches analytical Kittel f0 within 1e-3
    let peak_pt = sweep.points[4..]
        .iter()
        .max_by(|a, b| (-a.chi_drive_norm_m_per_a.im).total_cmp(&(-b.chi_drive_norm_m_per_a.im)))
        .expect("sweep must contain peak");
    assert!(
        ((peak_pt.frequency_hz - f0) / f0).abs() < 1.0e-3,
        "FD18a peak frequency {} deviates from Kittel f0={}",
        peak_pt.frequency_hz,
        f0
    );

    // 5. Cross-check against analytical circular-drive oracle `isotropic_macrospin_circular_response`
    // For linearly polarized x-drive at off-resonant omega:
    // chi_xx(omega) = (psi(+omega) + conj(psi(-omega))) / (2 * b_rf / mu0)
    let f_test = f0 * 1.05;
    let omega_test = std::f64::consts::TAU * f_test;
    let gamma_rad_per_s_t = gamma0 / MU0;
    let b0_t = MU0 * h0;
    let b_rf_t = MU0 * 1.0;
    let psi_pos = isotropic_macrospin_circular_response(omega_test, gamma_rad_per_s_t, b0_t, alpha, b_rf_t);
    let psi_neg = isotropic_macrospin_circular_response(-omega_test, gamma_rad_per_s_t, b0_t, alpha, b_rf_t);
    let chi_xx_analytic = (psi_pos + psi_neg.conj()) * 0.5;
    let mut single_plan = plan;
    single_plan.frequencies_hz.values_hz = vec![f_test];
    let single = solve_fem_frequency_response_reference_operator(&single_plan)
        .expect("off-resonant check must succeed");
    let chi_xx_fem = single.points[0].chi_drive_norm_m_per_a;
    assert!(
        (chi_xx_fem - chi_xx_analytic).norm() / chi_xx_analytic.norm() < 1.0e-11,
        "FD18a FEM operator chi_xx={chi_xx_fem:?} must match analytical circular-drive decomposition {chi_xx_analytic:?}"
    );
}

/// FD18b: Uniaxial magnetocrystalline anisotropy `Ku1` along the equilibrium
/// axis quantitatively shifts the resonance frequency by `Hk = 2*Ku1/(mu0*Ms)`.
#[test]
fn fd18_uniaxial_anisotropy_shifts_resonance_frequency_quantitatively() {
    let mesh = fd18_cube_mesh(20.0);
    let n_nodes = mesh.nodes.len();
    let m0 = vec![[0.0, 0.0, 1.0]; n_nodes];
    let h0 = 50_000.0_f64;
    let ku1 = 5.0e4_f64; // J/m^3 -> Hk = 2*Ku1/(mu0*Ms) ~ 99.47 kA/m
    let ms = 800e3_f64;
    let hk = 2.0 * ku1 / (MU0 * ms);
    let h_eff = h0 + hk;
    let alpha = 0.01_f64;
    let gamma0 = 2.211e5_f64;
    let f_shifted = gamma0 * h_eff / std::f64::consts::TAU;
    let f_zeeman_only = gamma0 * h0 / std::f64::consts::TAU;

    let mut mat = fem_permalloy();
    mat.damping = alpha;
    mat.uniaxial_anisotropy = Some(ku1);
    mat.anisotropy_axis = Some([0.0, 0.0, 1.0]);

    let freqs = vec![0.0, f_zeeman_only, f_shifted * 0.99, f_shifted, f_shifted * 1.01];
    let plan = build_fr_plan(
        mesh,
        m0,
        mat,
        [0.0, 0.0, h0],
        true,
        FrequencyExcitationIR {
            field_au_per_m: [1.0, 0.0, 0.0],
            phase_rad: 0.0,
            spatial_profile: None,
        },
        freqs,
    );

    let sweep = solve_fem_frequency_response_reference_operator(&plan)
        .expect("FD18b anisotropy sweep must succeed");

    // DC susceptibility equals 1 / (H0 + Hk)
    let expected_dc = 1.0 / h_eff;
    let chi_dc = sweep.points[0].chi_drive_norm_m_per_a;
    assert!(
        ((chi_dc.re - expected_dc) / expected_dc).abs() < 1.0e-12,
        "FD18b DC susceptibility with Ku1: got {:?}, expected {expected_dc}",
        chi_dc
    );

    // Shifted peak at f_shifted dominates over the unshifted Zeeman frequency and sidebands
    let abs_zeeman = -sweep.points[1].chi_drive_norm_m_per_a.im;
    let abs_low = -sweep.points[2].chi_drive_norm_m_per_a.im;
    let abs_peak = -sweep.points[3].chi_drive_norm_m_per_a.im;
    let abs_high = -sweep.points[4].chi_drive_norm_m_per_a.im;
    let expected_im_peak = 1.0 / (2.0 * alpha * h_eff);
    assert!(
        abs_peak > abs_low && abs_peak > abs_high && abs_peak > 50.0 * abs_zeeman,
        "FD18b resonance must peak at shifted frequency f_shifted={f_shifted:.3e} Hz (peak={abs_peak:.3e}, zeeman={abs_zeeman:.3e})"
    );
    assert!(
        ((abs_peak - expected_im_peak) / expected_im_peak).abs() < 5.0e-4,
        "FD18b shifted peak absorption {abs_peak} must match 1/(2*alpha*(H0+Hk))={expected_im_peak}"
    );
}

/// FD18c: Exchange-coupled standing spin waves on a 3D tetrahedral FEM bar:
/// uniform drive excites only n=0 while spatially localized RF drive excites
/// the n=1 exchange-shifted standing spin-wave resonance at f1 = f0 + Delta_f_exch.
#[test]
fn fd18_exchange_standing_spin_wave_resonance_and_spatial_drive_selectivity() {
    let lx = 120e-9_f64;
    let mesh = build_bar_tet_mesh(12, lx, 10e-9, 10e-9);
    let n_nodes = mesh.nodes.len();
    let m0 = vec![[0.0, 0.0, 1.0]; n_nodes];
    let h0 = 80_000.0_f64;
    let alpha = 0.005_f64;
    let gamma0 = 2.211e5_f64;
    let mut mat = fem_permalloy();
    mat.damping = alpha;

    let f0 = gamma0 * h0 / std::f64::consts::TAU;
    let k1 = std::f64::consts::PI / lx;
    let delta_f1_analytic = (gamma0 / std::f64::consts::TAU)
        * (2.0 * mat.exchange_stiffness / (MU0 * mat.saturation_magnetisation))
        * k1
        * k1;

    // 1. Locate the exact n=1 FEM exchange standing spin-wave resonance frequency via localized RF sweep
    let localized_excitation = FrequencyExcitationIR {
        field_au_per_m: [1.0, 0.0, 0.0],
        phase_rad: 0.0,
        spatial_profile: Some(SpatialRfProfileIR::GaussianSpot {
            center_m: [0.0, 5e-9, 5e-9],
            sigma_m: 25e-9,
            k_src_rad_per_m: [k1, 0.0, 0.0],
            region_id: None,
        }),
    };
    let n_coarse = 61usize;
    let coarse_freqs: Vec<f64> = (0..n_coarse)
        .map(|i| {
            let frac = (i as f64) / ((n_coarse - 1) as f64);
            f0 + delta_f1_analytic * (0.85 + 0.30 * frac)
        })
        .collect();
    let coarse_plan = build_fr_plan(
        mesh.clone(),
        m0.clone(),
        mat.clone(),
        [0.0, 0.0, h0],
        true,
        localized_excitation.clone(),
        coarse_freqs,
    );
    let coarse_sweep = solve_fem_frequency_response_reference_operator(&coarse_plan)
        .expect("FD18c coarse localized RF sweep must succeed");
    let f1_coarse = coarse_sweep
        .points
        .iter()
        .max_by(|a, b| {
            (-a.chi_drive_norm_m_per_a.im).total_cmp(&(-b.chi_drive_norm_m_per_a.im))
        })
        .expect("FD18c coarse sweep must contain a peak")
        .frequency_hz;

    let n_fine = 17usize;
    let fine_half_span = 0.008 * delta_f1_analytic;
    let fine_freqs: Vec<f64> = (0..n_fine)
        .map(|i| {
            let frac = (i as f64) / ((n_fine - 1) as f64);
            (f1_coarse - fine_half_span) + 2.0 * fine_half_span * frac
        })
        .collect();
    let fine_plan = build_fr_plan(
        mesh.clone(),
        m0.clone(),
        mat.clone(),
        [0.0, 0.0, h0],
        true,
        localized_excitation.clone(),
        fine_freqs,
    );
    let fine_sweep = solve_fem_frequency_response_reference_operator(&fine_plan)
        .expect("FD18c fine localized RF sweep must succeed");
    let f1 = fine_sweep
        .points
        .iter()
        .max_by(|a, b| {
            (-a.chi_drive_norm_m_per_a.im).total_cmp(&(-b.chi_drive_norm_m_per_a.im))
        })
        .expect("FD18c fine sweep must contain a peak")
        .frequency_hz;

    // Verify f1 - f0 agrees with continuum exchange dispersion (pi/L)^2 * 2*Aex/(mu0*Ms) within P1 discretization tolerance (<10%)
    let delta_f1_fem = f1 - f0;
    assert!(
        ((delta_f1_fem - delta_f1_analytic) / delta_f1_analytic).abs() < 0.10,
        "FD18c exchange splitting f1-f0={delta_f1_fem:.3e} Hz deviates from analytic {delta_f1_analytic:.3e} Hz"
    );

    // 2. Uniform RF drive: peaks strongly at f0, silent at odd-parity standing wave f1
    let uniform_plan = build_fr_plan(
        mesh.clone(),
        m0.clone(),
        mat.clone(),
        [0.0, 0.0, h0],
        true,
        FrequencyExcitationIR {
            field_au_per_m: [1.0, 0.0, 0.0],
            phase_rad: 0.0,
            spatial_profile: None,
        },
        vec![f0, f1 * 0.98, f1, f1 * 1.02],
    );
    let uniform_sweep = solve_fem_frequency_response_reference_operator(&uniform_plan)
        .expect("FD18c uniform sweep must succeed");
    let uniform_at_f0 = -uniform_sweep.points[0].chi_drive_norm_m_per_a.im;
    let uniform_at_f1 = -uniform_sweep.points[2].chi_drive_norm_m_per_a.im;
    assert!(
        uniform_at_f0 > 50.0 * uniform_at_f1,
        "FD18c uniform drive must excite f0 ({uniform_at_f0:.3e}) and not the odd n=1 mode f1 ({uniform_at_f1:.3e})"
    );

    // 3. Localized Gaussian RF drive at one end (x=0, sigma=25nm) breaks parity and excites n=1 at f1
    let localized_plan = build_fr_plan(
        mesh,
        m0,
        mat,
        [0.0, 0.0, h0],
        true,
        localized_excitation,
        vec![f1 * 0.96, f1, f1 * 1.04],
    );
    let localized_sweep = solve_fem_frequency_response_reference_operator(&localized_plan)
        .expect("FD18c localized RF sweep must succeed");
    let loc_low = -localized_sweep.points[0].chi_drive_norm_m_per_a.im;
    let loc_peak = -localized_sweep.points[1].chi_drive_norm_m_per_a.im;
    let loc_high = -localized_sweep.points[2].chi_drive_norm_m_per_a.im;
    assert!(
        loc_peak > 5.0 * loc_low && loc_peak > 5.0 * loc_high && loc_peak > 5.0 * uniform_at_f1,
        "FD18c localized RF drive must resonate sharply at exchange standing mode f1={f1:.3e} Hz (low={loc_low:.3e}, peak={loc_peak:.3e}, high={loc_high:.3e})"
    );
}

/// FD18d: Sharp ultra-low-damping resonance (`alpha <= 1e-3`): verifies
/// `Q >= 500`, linear `1/alpha` peak scaling, tight linear residual, and
/// strict dissipative causality sign (`Im(chi) < 0` for `omega > 0`).
#[test]
fn fd18_sharp_low_damping_resonance_alpha_le_1e3_and_causality_sign() {
    let mesh = fd18_cube_mesh(20.0);
    let n_nodes = mesh.nodes.len();
    let m0 = vec![[0.0, 0.0, 1.0]; n_nodes];
    let h0 = 100_000.0_f64;
    let gamma0 = 2.211e5_f64;
    let f0 = gamma0 * h0 / std::f64::consts::TAU;

    let run_alpha = |alpha: f64| -> (f64, f64, f64) {
        let mut mat = fem_permalloy();
        mat.damping = alpha;
        let freqs = vec![
            f0 * 0.5,
            f0 - alpha * f0,
            f0,
            f0 + alpha * f0,
            f0 * 1.5,
        ];
        let plan = build_fr_plan(
            mesh.clone(),
            m0.clone(),
            mat,
            [0.0, 0.0, h0],
            true,
            FrequencyExcitationIR {
                field_au_per_m: [1.0, 0.0, 0.0],
                phase_rad: 0.0,
                spatial_profile: None,
            },
            freqs,
        );
        let sweep = solve_fem_frequency_response_reference_operator(&plan)
            .expect("FD18d low-damping sweep must succeed");
        for pt in &sweep.points {
            assert!(
                pt.relative_residual_l2 < 1.0e-11,
                "FD18d residual exceeded 1e-11 for alpha={alpha}: {}",
                pt.relative_residual_l2
            );
            assert!(
                pt.chi_drive_norm_m_per_a.im < 0.0,
                "FD18d causality violated (Im(chi) must be < 0 for f > 0): alpha={alpha}, f={}, chi={:?}",
                pt.frequency_hz,
                pt.chi_drive_norm_m_per_a
            );
        }
        let peak = -sweep.points[2].chi_drive_norm_m_per_a.im;
        let hm_lo = -sweep.points[1].chi_drive_norm_m_per_a.im;
        let hm_hi = -sweep.points[3].chi_drive_norm_m_per_a.im;
        (peak, hm_lo / peak, hm_hi / peak)
    };

    let (peak_1e3, hm_lo_1e3, hm_hi_1e3) = run_alpha(1.0e-3);
    let (peak_5e4, hm_lo_5e4, hm_hi_5e4) = run_alpha(5.0e-4);

    // Peak scales inversely with alpha: alpha=5e-4 gives 2.0x peak of alpha=1e-3 (Q=1000 vs Q=500)
    let ratio = peak_5e4 / peak_1e3;
    assert!(
        (ratio - 2.0).abs() < 1.0e-4,
        "FD18d peak scaling ratio for alpha 1e-3 -> 5e-4 must be 2.0, got {ratio}"
    );
    for (label, frac) in [
        ("1e-3 lo", hm_lo_1e3),
        ("1e-3 hi", hm_hi_1e3),
        ("5e-4 lo", hm_lo_5e4),
        ("5e-4 hi", hm_hi_5e4),
    ] {
        assert!(
            (frac - 0.5).abs() < 2.0e-3,
            "FD18d half-maximum fraction ({label}) must be 0.500 for sharp Lorentzian (Q>=500), got {frac}"
        );
    }
}

/// FD18e: Non-uniform textured equilibrium `m0(r)` + localized RF drive:
/// verifies machine-precision tangent orthogonality `delta_m . m0 == 0` at every
/// node, exact drive-amplitude linearity, and exact parity between
/// `assemble_llg_tangent_rf_rhs` + `evaluate_modal_expansion_driven_response`
/// and the direct harmonic operator solve.
#[test]
fn fd18_textured_equilibrium_tangent_orthogonality_linearity_and_modal_expansion_parity() {
    let lx = 80e-9_f64;
    let mesh = build_bar_tet_mesh(8, lx, 10e-9, 10e-9);
    // Smoothly rotating spin-spiral / domain-wall texture m0(x) = (sin(theta), 0, cos(theta))
    let m0: Vec<[f64; 3]> = mesh
        .nodes
        .iter()
        .map(|pos| {
            let theta = 0.6 * std::f64::consts::PI * (pos[0] / lx);
            [theta.sin(), 0.0, theta.cos()]
        })
        .collect();
    let h0 = 120_000.0_f64;
    let alpha = 0.02_f64;
    let mut mat = fem_permalloy();
    mat.damping = alpha;

    let profile = SpatialRfProfileIR::GaussianSpot {
        center_m: [0.5 * lx, 5e-9, 5e-9],
        sigma_m: 20e-9,
        k_src_rad_per_m: [0.0, 0.0, 0.0],
        region_id: None,
    };
    let plan_1x = build_fr_plan(
        mesh.clone(),
        m0.clone(),
        mat.clone(),
        [0.0, 0.0, h0],
        true,
        FrequencyExcitationIR {
            field_au_per_m: [0.0, 10.0, 0.0],
            phase_rad: 0.35,
            spatial_profile: Some(profile.clone()),
        },
        vec![3.5e9, 5.0e9],
    );
    let plan_2x = build_fr_plan(
        mesh,
        m0.clone(),
        mat,
        [0.0, 0.0, h0],
        true,
        FrequencyExcitationIR {
            field_au_per_m: [0.0, 20.0, 0.0],
            phase_rad: 0.35,
            spatial_profile: Some(profile),
        },
        vec![3.5e9, 5.0e9],
    );

    let sweep_1x = solve_fem_frequency_response_reference_operator(&plan_1x)
        .expect("FD18e textured 1x sweep must succeed");
    let sweep_2x = solve_fem_frequency_response_reference_operator(&plan_2x)
        .expect("FD18e textured 2x sweep must succeed");

    for (p1, p2) in sweep_1x.points.iter().zip(&sweep_2x.points) {
        assert!(p1.relative_residual_l2 < 1.0e-12);
        assert!(
            p1.tangent_leakage_max < 1.0e-14,
            "FD18e textured tangent orthogonality broken: max |dm . m0| = {}",
            p1.tangent_leakage_max
        );
        // Exact 2x linearity across all spatial nodes
        let mut max_diff = 0.0_f64;
        let mut max_norm = 0.0_f64;
        for (v1, v2) in p1.delta_m_xyz.iter().zip(&p2.delta_m_xyz) {
            for axis in 0..3 {
                max_diff = max_diff.max((v2[axis] - v1[axis] * 2.0).norm());
                max_norm = max_norm.max(v2[axis].norm());
            }
        }
        assert!(max_norm > 0.0, "FD18e textured response must be non-trivial");
        assert!(
            max_diff / max_norm < 1.0e-13,
            "FD18e drive linearity violated: rel diff = {}",
            max_diff / max_norm
        );
    }

    // Modal expansion parity check using public `evaluate_localized_rf_source_field`,
    // `assemble_llg_tangent_rf_rhs`, and `evaluate_modal_expansion_driven_response`
    let gamma0 = 2.211e5_f64;
    let omega0 = gamma0 * h0;
    let inv_one_plus_a2 = 1.0 / (1.0 + alpha * alpha);
    let lambda_plus = Complex64::new(-alpha * omega0 * inv_one_plus_a2, omega0 * inv_one_plus_a2);
    let lambda_minus = lambda_plus.conj();
    let v_plus = vec![Complex64::new(1.0, 0.0), Complex64::new(0.0, -1.0)];
    let v_minus = vec![Complex64::new(1.0, 0.0), Complex64::new(0.0, 1.0)];
    // Biorthonormal left modes satisfying u_m^\dagger B_alpha v_n = delta_{mn} for B_alpha = I - alpha*J
    let scale_plus = Complex64::new(2.0, -2.0 * alpha);
    let scale_minus = Complex64::new(2.0, 2.0 * alpha);
    let u_plus = vec![
        v_plus[0] / scale_plus.conj(),
        v_plus[1] / scale_plus.conj(),
    ];
    let u_minus = vec![
        v_minus[0] / scale_minus.conj(),
        v_minus[1] / scale_minus.conj(),
    ];

    let excitation = FrequencyExcitationIR {
        field_au_per_m: [10.0, 0.0, 0.0],
        phase_rad: 0.0,
        spatial_profile: None,
    };
    let h_field = evaluate_localized_rf_source_field(&[[0.0, 0.0, 0.0]], &excitation);
    let b_rhs = assemble_llg_tangent_rf_rhs(&[[0.0, 0.0, 1.0]], &h_field, &[1.0], gamma0)
        .expect("assemble_llg_tangent_rf_rhs must succeed");
    let f_eval = omega0 / std::f64::consts::TAU * 1.02;
    let omega_eval = std::f64::consts::TAU * f_eval;
    let q_modal = evaluate_modal_expansion_driven_response(
        omega_eval,
        &[lambda_plus, lambda_minus],
        &[v_plus, v_minus],
        &[u_plus, u_minus],
        &b_rhs,
    )
    .expect("modal expansion must succeed");

    // Compare against direct 3D FEM macrospin solve at the exact same frequency
    let mut macro_mat = fem_permalloy();
    macro_mat.damping = alpha;
    let macro_cube = fd18_cube_mesh(20.0);
    let macro_n = macro_cube.nodes.len();
    let macro_plan = build_fr_plan(
        macro_cube,
        vec![[0.0, 0.0, 1.0]; macro_n],
        macro_mat,
        [0.0, 0.0, h0],
        true,
        excitation,
        vec![f_eval],
    );
    let macro_sweep = solve_fem_frequency_response_reference_operator(&macro_plan)
        .expect("macrospin comparison solve must succeed");
    // Compare lab-frame x response amplitude |dm_x| (basis-rotation invariant in xy plane!)
    let modal_xy_norm = (q_modal[0].norm_sqr() + q_modal[1].norm_sqr()).sqrt();
    let direct_dm = macro_sweep.points[0].mean_delta_m_xyz;
    let direct_xy_norm = (direct_dm[0].norm_sqr() + direct_dm[1].norm_sqr()).sqrt();
    assert!(
        ((modal_xy_norm - direct_xy_norm) / direct_xy_norm).abs() < 1.0e-12,
        "FD18e modal expansion ||q||={modal_xy_norm:.15e} must match direct harmonic solve ||dm||={direct_xy_norm:.15e}"
    );
}
