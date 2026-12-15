//! Multi-domain magnetoelastic & phonon planner lowering (`fullmag-plan`).
//!
//! Implements:
//! - Bond stress rotation `C_V^lab = M_sigma(R) C_V^cryst M_sigma(R)^T` (02 §3.4.5),
//! - Conditional interface stabilizer `theta_c in (0, 1]` (03 §1.2, 06 §1.1),
//! - Adaptive vertical elastic & viscous HEVI multipliers `alpha_z`, `alpha_kv_z` (06 §1.2),
//! - Spherical Christoffel maximization & Kelvin-Mandel CFL without double rho division (06 §1.2),
//! - Stress-free cubic magnetostriction anisotropy renormalization `Delta K_{c1}^{ms}` (02 §3.5.1),
//! - Monolayer `PlaneStress2D` automatic layout & `SpectralZThomasPcg` void/free-wall guards (03 §2.1),
//! - Multi-component connected-component Fredholm rotational-torque contract (04 §4.1.2, 06 §1.6),
//! - Consistent `Tet4`/`Tet10`/`Prism6`/`Hex8` locking & incompressibility policy (06 §3.3),
//! - v2.1 Barnett gyromagnetic, Nanson shape-rotation, and incompressible Taylor-Hood / FDM mixed u-p contracts,
//! - Certified `EquilibriumMechanicalStateIR` gate & forced-GPU fail-closed guard.

use fullmag_ir::{
    parse_canonical_fdm_periodic_axis, parse_mechanical_surface_spec, AbsorbingBoundaryProfileIR,
    AnisotropyReferenceIR, AxisBoundary, ElasticBodyIR, ElasticKinematicsIR, ElasticMaterialIR,
    ElectricBoundaryConditionIR, EnergyTermIR, EquilibriumMechanicalStateIR, ExecutionPrecision,
    FdmElastodynamicsPlanIR, FdmMechanicalLayoutIR, FdmMechanicalModeIR,
    FdmMechanicalSolverKindIR, FemCellTypeIR, FemMagnetoelasticPlanIR, FemMechanicalModeIR,
    FemMechanicalPlanIR, FemMechanicalSolverKindIR, FemMechanicalTimeSchemeIR, FemMeshPartIR,
    FemObjectSegmentIR, FiniteStrainConstitutiveModelIR, GeometryEntryIR, GridDimensions,
    InitialMagnetizationIR, InterfaceCellThetaPlanIR, MagnetIR, MagnetostrictionLawIR, MaterialIR,
    MechanicalBoundaryConditionIR, MechanicalDampingIR, MechanicalInterfaceIR, MechanicalLoadIR,
    MechanicsIR, MeshIR, NonlinearMechanicsSolverConfigIR, ObjectMagnetoelasticModuleIR,
    ObjectPiezoelectricModuleIR, PhysicsObjectTypeIR, ProblemIR, ResolvedAbsorbingLayerPlanIR,
    ResolvedAcousticDrivePlanIR, ResolvedElasticMaterialPlanIR, ResolvedElectricBoundaryPlanIR,
    ResolvedFdmMechanicalBcPlanIR, ResolvedMechanicalInterfacePlanIR,
    ResolvedPiezoelectricMaterialPlanIR, StiffnessTensorIR, StudyIR,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::geometry::{extract_multilayer_geometry, ir_to_shape, shape_local_bounds};
use crate::util::runtime_requests_cuda;
use crate::PlanError;

pub(crate) type Mat3 = [[f64; 3]; 3];
pub(crate) type Mat6 = [[f64; 6]; 6];

const IDENTITY_3X3: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
const MU0_SI: f64 = 4.0 * std::f64::consts::PI * 1.0e-7;
const DEFAULT_GAMMA0_M_A_S: f64 = 2.2127615e5;

// ---------------------------------------------------------------------------
// Predicates & Policy Extraction
// ---------------------------------------------------------------------------

pub(crate) fn problem_has_v2_mechanics(problem: &ProblemIR) -> bool {
    !problem.elasticity_modules.is_empty()
        || !problem.magnetoelastic_modules.is_empty()
        || !problem.piezoelectric_modules.is_empty()
}

pub(crate) fn problem_has_any_mechanics(problem: &ProblemIR) -> bool {
    problem_has_v2_mechanics(problem)
        || problem
            .energy_terms
            .iter()
            .any(|term| matches!(term, EnergyTermIR::Magnetoelastic { .. }))
}

/// Legacy coupling has one strain slot. Never pick the first of several loads.
pub(crate) fn validate_legacy_loads(problem: &ProblemIR) -> Result<(), PlanError> {
    if problem.study.disables_mechanics() || problem_has_v2_mechanics(problem) {
        return Ok(());
    }
    if !problem.mechanical_loads.is_empty() && !problem_has_any_mechanics(problem) {
        return Err(PlanError {
            reasons: vec!["mechanical_loads[0] requires an active mechanical model".into()],
        });
    }
    if !problem.mechanical_loads.is_empty() {
        validate_single_strain(&problem.mechanical_loads)?;
    }
    Ok(())
}

fn validate_single_strain(loads: &[MechanicalLoadIR]) -> Result<(), PlanError> {
    let bad_index = match loads {
        [MechanicalLoadIR::PrescribedStrain { .. }] => return Ok(()),
        [MechanicalLoadIR::PrescribedStrain { .. }, ..] => 1,
        _ => 0,
    };
    Err(PlanError {
        reasons: vec![format!(
            "mechanical_loads[{bad_index}]: this one-way solver requires exactly one prescribed_strain"
        )],
    })
}

pub(crate) fn validate_module_loads(
    loads: &[MechanicalLoadIR],
    prescribed: bool,
    backend: fullmag_ir::BackendTarget,
) -> Result<(), PlanError> {
    if prescribed && backend == fullmag_ir::BackendTarget::Fem {
        return validate_single_strain(loads);
    }
    for (index, load) in loads.iter().enumerate() {
        let reason = match (prescribed, load) {
            (true, MechanicalLoadIR::BodyForce { .. }) => "body_force requires a displacement solve",
            (false, MechanicalLoadIR::PrescribedStrain { .. }) => {
                "prescribed_strain is only valid with one-way mechanics"
            }
            _ => continue,
        };
        return Err(PlanError {
            reasons: vec![format!("mechanical_loads[{index}]: {reason}")],
        });
    }
    Ok(())
}

pub(crate) fn problem_has_bidirectional_mechanics(problem: &ProblemIR) -> bool {
    match problem.study.mechanics() {
        Some(MechanicsIR::QuasistaticElasticity { .. } | MechanicsIR::Elastodynamics { .. }) => {
            true
        }
        Some(MechanicsIR::Disabled) => false,
        Some(MechanicsIR::PrescribedStrain) | None => matches!(
            problem.study,
            StudyIR::Eigenmodes {
                include_mechanics: true,
                ..
            } | StudyIR::FrequencyResponse {
                include_mechanics: true,
                ..
            }
        ),
    }
}

pub(crate) fn problem_has_elastic_thermal_bath(problem: &ProblemIR) -> bool {
    !problem.study.disables_mechanics() && problem
        .elasticity_modules
        .iter()
        .any(|module| module.thermal_bath_enabled)
}

#[derive(Debug, Clone, Default)]
pub(crate) struct MechanicalRuntimePolicy {
    pub mechanical_scheme: Option<String>,
    pub mechanical_solver: Option<String>,
    pub mechanical_layout: Option<String>,
    pub rho_inf: Option<f64>,
    pub kinematics: Option<String>,
    pub newton_max_iterations: Option<u32>,
    pub newton_rtol: Option<f64>,
    pub newton_atol: Option<f64>,
    pub load_steps: Option<u32>,
}

pub(crate) fn extract_mechanical_policy(problem: &ProblemIR) -> MechanicalRuntimePolicy {
    let mut policy = MechanicalRuntimePolicy::default();
    if let Some(obj) = problem
        .problem_meta
        .runtime_metadata
        .get("mechanical_policy")
        .and_then(|v| v.as_object())
    {
        policy.mechanical_scheme = obj
            .get("mechanical_scheme")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase());
        policy.mechanical_solver = obj
            .get("mechanical_solver")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase());
        policy.mechanical_layout = obj
            .get("mechanical_layout")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase());
        policy.rho_inf = obj.get("rho_inf").and_then(|v| v.as_f64());
        policy.kinematics = obj
            .get("kinematics")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase());
        policy.newton_max_iterations = obj
            .get("newton_max_iterations")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok());
        policy.newton_rtol = obj.get("newton_rtol").and_then(|v| v.as_f64());
        policy.newton_atol = obj.get("newton_atol").and_then(|v| v.as_f64());
        policy.load_steps = obj
            .get("load_steps")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok());
    }
    policy
}

fn checked_mechanical_policy(problem: &ProblemIR) -> Result<MechanicalRuntimePolicy, PlanError> {
    let policy = extract_mechanical_policy(problem);
    if let Some(raw) = problem.problem_meta.runtime_metadata.get("mechanical_policy")
        .filter(|value| !value.is_null())
    {
        let obj = raw.as_object().ok_or_else(|| PlanError {
            reasons: vec!["mechanical_policy must be an object".into()],
        })?;
        for (key, valid) in [
            ("mechanical_layout", policy.mechanical_layout.is_some()),
            ("rho_inf", policy.rho_inf.is_some()),
            ("mechanical_scheme", policy.mechanical_scheme.is_some()),
            ("mechanical_solver", policy.mechanical_solver.is_some()),
            ("kinematics", policy.kinematics.is_some()),
            ("newton_max_iterations", policy.newton_max_iterations.is_some()),
            ("newton_rtol", policy.newton_rtol.is_some()),
            ("newton_atol", policy.newton_atol.is_some()),
            ("load_steps", policy.load_steps.is_some()),
        ] {
            if !valid && obj.get(key).is_some_and(|value| !value.is_null()) {
                return Err(PlanError {
                    reasons: vec![format!("invalid type or range for mechanical_policy.{key}")],
                });
            }
        }
    }
    Ok(policy)
}

pub(crate) fn problem_uses_green_lagrange(problem: &ProblemIR) -> bool {
    problem
        .elasticity_modules
        .iter()
        .any(|m| m.kinematics == ElasticKinematicsIR::GreenLagrange)
        || extract_mechanical_policy(problem).kinematics.as_deref() == Some("green_lagrange")
}

pub(crate) fn problem_has_v22_mechanics(problem: &ProblemIR) -> bool {
    !problem.mechanical_interfaces.is_empty() || problem_uses_green_lagrange(problem)
}

pub(crate) fn is_cuda_gpu_available(problem: &ProblemIR) -> bool {
    if problem
        .problem_meta
        .runtime_metadata
        .get("gpu_available")
        .and_then(|value| value.as_bool())
        == Some(false)
    {
        return false;
    }
    if std::env::var("FULLMAG_DISABLE_GPU")
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"))
    {
        return false;
    }
    if let Ok(visible) = std::env::var("CUDA_VISIBLE_DEVICES") {
        let trimmed = visible.trim();
        if trimmed.is_empty()
            || trimmed == "-1"
            || trimmed.eq_ignore_ascii_case("none")
            || trimmed.eq_ignore_ascii_case("nodevfiles")
        {
            return false;
        }
    }
    #[cfg(target_os = "linux")]
    {
        if !std::path::Path::new("/dev/nvidiactl").exists()
            && !std::path::Path::new("/dev/dxg").exists()
        {
            return false;
        }
    }
    true
}

pub(crate) fn validate_deferred_v2_1_flags_and_gpu(problem: &ProblemIR) -> Result<(), PlanError> {
    let mut errors = Vec::new();
    for (idx, module) in problem.magnetoelastic_modules.iter().enumerate() {
        if module.include_shape_rotation {
            let n = module.shape_normal;
            let norm_sq = n[0] * n[0] + n[1] * n[1] + n[2] * n[2];
            if !n.iter().all(|v| v.is_finite()) || !norm_sq.is_finite() || norm_sq.sqrt() <= 1.0e-12
            {
                errors.push(format!(
                    "invalid_shape_normal: magnetoelastic_modules[{idx}] ('{}') requires finite non-zero shape_normal with ||n0||_2 > 1e-12 when include_shape_rotation=true (got {:?})",
                    module.object_id, n
                ));
            }
        }
    }
    if problem_has_v22_mechanics(problem)
        && problem.backend_policy.execution_precision != ExecutionPrecision::Double
    {
        errors.push(
            "v22_mechanics_requires_fp64: Track B2 v2.2 mechanics features (Schoenberg interfaces, finite-strain Green-Lagrange kinematics, and Taylor-Hood spectral) require FP64 (execution_precision='double') across all 4 lanes"
                .to_string(),
        );
    }
    if !problem.piezoelectric_modules.is_empty()
        && problem.backend_policy.execution_precision != ExecutionPrecision::Double
    {
        errors.push(
            "piezoelectric_requires_fp64_double: coupled piezoelectricity requires execution_precision='double' (FP64) across all FDM/FEM CPU/GPU lanes; single-precision (FP32) is rejected fail-closed"
                .to_string(),
        );
    }
    if !problem.electric_bcs.is_empty() && problem.piezoelectric_modules.is_empty() {
        errors.push(
            "electric_bc_requires_piezoelectric_module: electric_bcs require at least one ObjectPiezoelectricModuleIR"
                .to_string(),
        );
    }
    if problem_has_any_mechanics(problem)
        && runtime_requests_cuda(problem)
        && !is_cuda_gpu_available(problem)
    {
        errors.push(
            "forced_gpu_unavailable_no_cpu_fallback: device='gpu' was requested for magnetoelastic planning/execution but no CUDA GPU is available; refusing silent CPU fallback"
                .to_string(),
        );
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(PlanError { reasons: errors })
    }
}

pub(crate) fn validate_certified_equilibrium_mechanical_state(
    study_state: Option<&EquilibriumMechanicalStateIR>,
    problem_state: Option<&EquilibriumMechanicalStateIR>,
    required: bool,
) -> Result<Option<EquilibriumMechanicalStateIR>, PlanError> {
    let state = study_state.or(problem_state);
    match state {
        None => {
            if required {
                Err(PlanError {
                    reasons: vec![
                        "coupled_eigenmodes_require_certified_equilibrium_mechanical_state: eigenmodes(include_mechanics=True) requires a certified EquilibriumMechanicalStateIR from quasistatic relaxation"
                            .to_string(),
                    ],
                })
            } else {
                Ok(None)
            }
        }
        Some(eq) => {
            if eq.u0_tensor_id.trim().is_empty()
                || !eq.elastic_residual_norm.is_finite()
                || eq.elastic_residual_norm < 0.0
                || eq.elastic_residual_norm > 1.0e-10
            {
                Err(PlanError {
                    reasons: vec![format!(
                        "equilibrium_mechanical_state_not_certified: equilibrium_mechanics requires non-empty u0_tensor_id and finite elastic_residual_norm <= 1e-10 (got residual={:e})",
                        eq.elastic_residual_norm
                    )],
                })
            } else {
                Ok(Some(eq.clone()))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Object / Geometry Identity Resolution (Task 4 -> Task 5 handoff)
// ---------------------------------------------------------------------------

pub(crate) fn resolve_object_geometry_name(problem: &ProblemIR, owner: &str) -> Option<String> {
    if let Some(obj) = problem
        .physics_objects
        .iter()
        .find(|o| o.object_id == owner || o.name == owner)
    {
        return Some(obj.geometry_id.clone());
    }
    if let Some(objects) = problem
        .physics_graph
        .as_ref()
        .and_then(|g| g.get("objects"))
        .and_then(|v| v.as_array())
    {
        for obj in objects {
            let oid = obj.get("object_id").and_then(|v| v.as_str());
            let name = obj.get("name").and_then(|v| v.as_str());
            if oid == Some(owner) || name == Some(owner) {
                if let Some(gid) = obj.get("geometry_id").and_then(|v| v.as_str()) {
                    return Some(gid.to_string());
                }
            }
        }
    }
    if let Some(magnet) = problem
        .magnets
        .iter()
        .find(|m| m.object_id.as_deref() == Some(owner) || m.name == owner)
    {
        if let Some(region) = problem.regions.iter().find(|r| r.name == magnet.region) {
            return Some(region.geometry.clone());
        }
    }
    if let Some(region) = problem.regions.iter().find(|r| r.name == owner) {
        return Some(region.geometry.clone());
    }
    if problem.geometry.entries.iter().any(|e| e.name() == owner) {
        return Some(owner.to_string());
    }
    None
}

pub(crate) fn find_magnet_for_object<'a>(
    problem: &'a ProblemIR,
    object_id: &str,
    geometry_name: &str,
) -> Option<&'a MagnetIR> {
    let region_to_geom: BTreeMap<&str, &str> = problem
        .regions
        .iter()
        .map(|r| (r.name.as_str(), r.geometry.as_str()))
        .collect();
    problem.magnets.iter().find(|m| {
        m.object_id.as_deref() == Some(object_id)
            || m.name == object_id
            || m.region == object_id
            || region_to_geom
                .get(m.region.as_str())
                .is_some_and(|&g| g == geometry_name)
    })
}

pub(crate) fn is_ferromagnet_object(
    problem: &ProblemIR,
    object_id: &str,
    geometry_name: &str,
) -> bool {
    if find_magnet_for_object(problem, object_id, geometry_name).is_some() {
        return true;
    }
    problem.physics_objects.iter().any(|o| {
        (o.object_id == object_id || o.name == object_id || o.geometry_id == geometry_name)
            && matches!(o.object_type, PhysicsObjectTypeIR::Ferromagnet)
    })
}

fn object_aliases(problem: &ProblemIR, object_id: &str, geometry_name: &str) -> BTreeSet<String> {
    let mut aliases = BTreeSet::new();
    aliases.insert(object_id.to_string());
    aliases.insert(geometry_name.to_string());
    for obj in &problem.physics_objects {
        if obj.object_id == object_id
            || obj.name == object_id
            || obj.geometry_id == geometry_name
        {
            aliases.insert(obj.object_id.clone());
            aliases.insert(obj.name.clone());
            aliases.insert(obj.geometry_id.clone());
        }
    }
    if let Some(m) = find_magnet_for_object(problem, object_id, geometry_name) {
        aliases.insert(m.name.clone());
        aliases.insert(m.region.clone());
        if let Some(oid) = &m.object_id {
            aliases.insert(oid.clone());
        }
    }
    aliases
}

// ---------------------------------------------------------------------------
// Pure Linear Algebra, Bond Matrix, Jacobi Eigenvalues, Christoffel & KM Norm
// ---------------------------------------------------------------------------

pub(crate) fn upper21_to_mat6(u: &[f64; 21]) -> Mat6 {
    let mut m = [[0.0_f64; 6]; 6];
    let mut idx = 0usize;
    for r in 0..6 {
        for c in r..6 {
            let v = u[idx];
            m[r][c] = v;
            m[c][r] = v;
            idx += 1;
        }
    }
    m
}

pub(crate) fn mat6_to_upper21(m: &Mat6) -> [f64; 21] {
    let mut u = [0.0_f64; 21];
    let mut idx = 0usize;
    for r in 0..6 {
        for c in r..6 {
            u[idx] = 0.5 * (m[r][c] + m[c][r]);
            idx += 1;
        }
    }
    u
}

pub(crate) fn upper6_to_mat3(u: &[f64; 6]) -> Mat3 {
    [
        [u[0], u[1], u[2]],
        [u[1], u[3], u[4]],
        [u[2], u[4], u[5]],
    ]
}

pub(crate) fn mat3_to_upper6(m: &Mat3) -> [f64; 6] {
    [
        m[0][0],
        0.5 * (m[0][1] + m[1][0]),
        0.5 * (m[0][2] + m[2][0]),
        m[1][1],
        0.5 * (m[1][2] + m[2][1]),
        m[2][2],
    ]
}

/// Exact SO(3) rotation of clamped permittivity: `eps^{S,lab} = R * eps^{S,cryst} * R^T`.
pub(crate) fn rotate_permittivity_3x3(eps_cryst: &Mat3, r: &Mat3) -> Mat3 {
    let mut tmp = [[0.0_f64; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            let mut sum = 0.0;
            for k in 0..3 {
                sum += r[i][k] * eps_cryst[k][j];
            }
            tmp[i][j] = sum;
        }
    }
    let mut out = [[0.0_f64; 3]; 3];
    for i in 0..3 {
        for j in i..3 {
            let mut sum = 0.0;
            for k in 0..3 {
                sum += tmp[i][k] * r[j][k];
            }
            out[i][j] = sum;
            out[j][i] = sum;
        }
    }
    out
}

/// Exact SO(3) rotation of 3x6 piezoelectric stress tensor (Voigt `[11,22,33,23,13,12]`):
/// `e_V^lab = R * e_V^cryst * M_sigma(R)^T`, algebraically identical to
/// `e^lab_{kij} = R_{kr} R_{ip} R_{jq} e^cryst_{rpq}`.
pub(crate) fn rotate_piezo_e_3x6(e_cryst: &[[f64; 6]; 3], r: &Mat3) -> [[f64; 6]; 3] {
    let m = bond_matrix_sigma(r);
    let mut tmp = [[0.0_f64; 6]; 3];
    for k in 0..3 {
        for j in 0..6 {
            let mut sum = 0.0;
            for p in 0..3 {
                sum += r[k][p] * e_cryst[p][j];
            }
            tmp[k][j] = sum;
        }
    }
    let mut out = [[0.0_f64; 6]; 3];
    for k in 0..3 {
        for i in 0..6 {
            let mut sum = 0.0;
            for j in 0..6 {
                sum += tmp[k][j] * m[i][j];
            }
            out[k][i] = sum;
        }
    }
    out
}

/// Piezoelectrically stiffened Christoffel matrix (Kyame / Auld):
/// `Gamma^piezo_{ik}(n) = Gamma^E_{ik}(n) + gamma_i(n) * gamma_k(n) / (n^T eps^S n)`,
/// where `gamma_i(n) = e_{pij} n_p n_j = (L(n)^T e^T n)_i`.
pub(crate) fn stiffened_christoffel_matrix(
    c: &Mat6,
    piezo: Option<&([[f64; 6]; 3], Mat3)>,
    n: [f64; 3],
) -> Mat3 {
    let mut g = christoffel_matrix(c, n);
    let Some((e, eps)) = piezo else {
        return g;
    };
    let [nx, ny, nz] = n;
    let eps_nn = nx * (eps[0][0] * nx + eps[0][1] * ny + eps[0][2] * nz)
        + ny * (eps[1][0] * nx + eps[1][1] * ny + eps[1][2] * nz)
        + nz * (eps[2][0] * nx + eps[2][1] * ny + eps[2][2] * nz);
    if !eps_nn.is_finite() || eps_nn <= 0.0 {
        return g;
    }
    let mut v = [0.0_f64; 6];
    for col in 0..6 {
        v[col] = nx * e[0][col] + ny * e[1][col] + nz * e[2][col];
    }
    let gamma = [
        nx * v[0] + nz * v[4] + ny * v[5],
        ny * v[1] + nz * v[3] + nx * v[5],
        nz * v[2] + ny * v[3] + nx * v[4],
    ];
    let inv_eps_nn = 1.0 / eps_nn;
    for i in 0..3 {
        for j in 0..3 {
            g[i][j] += gamma[i] * gamma[j] * inv_eps_nn;
        }
    }
    g
}

pub(crate) fn spherical_max_stiffened_christoffel(
    c: &Mat6,
    piezo: Option<&([[f64; 6]; 3], Mat3)>,
) -> f64 {
    let Some(_) = piezo else {
        return spherical_max_christoffel(c);
    };
    let mut best_val = 0.0_f64;
    let mut eval_dir = |dir: [f64; 3]| {
        let norm = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        if norm <= 0.0 {
            return;
        }
        let n = [dir[0] / norm, dir[1] / norm, dir[2] / norm];
        let val = sym_eigenvalues_3x3(&stiffened_christoffel_matrix(c, piezo, n))[2];
        if val > best_val {
            best_val = val;
        }
    };
    let high_sym: [[f64; 3]; 13] = [
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 1.0, 0.0],
        [1.0, -1.0, 0.0],
        [1.0, 0.0, 1.0],
        [1.0, 0.0, -1.0],
        [0.0, 1.0, 1.0],
        [0.0, 1.0, -1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, -1.0],
    ];
    for dir in high_sym {
        eval_dir(dir);
    }
    let n_theta = 48usize;
    let n_phi = 96usize;
    for it in 1..=n_theta {
        let theta = (it as f64 / n_theta as f64) * std::f64::consts::FRAC_PI_2;
        let sin_t = theta.sin();
        let cos_t = theta.cos();
        for ip in 0..n_phi {
            let phi = (ip as f64 / n_phi as f64) * std::f64::consts::TAU;
            eval_dir([sin_t * phi.cos(), sin_t * phi.sin(), cos_t]);
        }
    }
    best_val.max(0.0)
}

pub(crate) fn stiffness_tensor_to_voigt_cryst(stiffness: &StiffnessTensorIR) -> Mat6 {
    let mut c = [[0.0_f64; 6]; 6];
    match *stiffness {
        StiffnessTensorIR::Isotropic { lambda_pa, mu_pa } => {
            let c11 = lambda_pa + 2.0 * mu_pa;
            for i in 0..3 {
                c[i][i] = c11;
                for j in 0..3 {
                    if i != j {
                        c[i][j] = lambda_pa;
                    }
                }
            }
            c[3][3] = mu_pa;
            c[4][4] = mu_pa;
            c[5][5] = mu_pa;
        }
        StiffnessTensorIR::Cubic {
            c11_pa,
            c12_pa,
            c44_pa,
        } => {
            for i in 0..3 {
                c[i][i] = c11_pa;
                for j in 0..3 {
                    if i != j {
                        c[i][j] = c12_pa;
                    }
                }
            }
            c[3][3] = c44_pa;
            c[4][4] = c44_pa;
            c[5][5] = c44_pa;
        }
        StiffnessTensorIR::Hexagonal {
            c11_pa,
            c12_pa,
            c13_pa,
            c33_pa,
            c44_pa,
        } => {
            c[0][0] = c11_pa;
            c[1][1] = c11_pa;
            c[2][2] = c33_pa;
            c[0][1] = c12_pa;
            c[1][0] = c12_pa;
            c[0][2] = c13_pa;
            c[2][0] = c13_pa;
            c[1][2] = c13_pa;
            c[2][1] = c13_pa;
            c[3][3] = c44_pa;
            c[4][4] = c44_pa;
            c[5][5] = 0.5 * (c11_pa - c12_pa);
        }
        StiffnessTensorIR::Trigonal3m {
            c11_pa,
            c12_pa,
            c13_pa,
            c14_pa,
            c33_pa,
            c44_pa,
        } => {
            c[0][0] = c11_pa;
            c[1][1] = c11_pa;
            c[2][2] = c33_pa;
            c[0][1] = c12_pa;
            c[1][0] = c12_pa;
            c[0][2] = c13_pa;
            c[2][0] = c13_pa;
            c[1][2] = c13_pa;
            c[2][1] = c13_pa;
            c[0][3] = c14_pa;
            c[3][0] = c14_pa;
            c[1][3] = -c14_pa;
            c[3][1] = -c14_pa;
            c[4][5] = c14_pa;
            c[5][4] = c14_pa;
            c[3][3] = c44_pa;
            c[4][4] = c44_pa;
            c[5][5] = 0.5 * (c11_pa - c12_pa);
        }
        StiffnessTensorIR::Tetragonal4mmm {
            c11_pa,
            c12_pa,
            c13_pa,
            c33_pa,
            c44_pa,
            c66_pa,
        } => {
            c[0][0] = c11_pa;
            c[1][1] = c11_pa;
            c[2][2] = c33_pa;
            c[0][1] = c12_pa;
            c[1][0] = c12_pa;
            c[0][2] = c13_pa;
            c[2][0] = c13_pa;
            c[1][2] = c13_pa;
            c[2][1] = c13_pa;
            c[3][3] = c44_pa;
            c[4][4] = c44_pa;
            c[5][5] = c66_pa;
        }
        StiffnessTensorIR::Orthorhombic {
            c11_pa,
            c12_pa,
            c13_pa,
            c22_pa,
            c23_pa,
            c33_pa,
            c44_pa,
            c55_pa,
            c66_pa,
        } => {
            c[0][0] = c11_pa;
            c[1][1] = c22_pa;
            c[2][2] = c33_pa;
            c[0][1] = c12_pa;
            c[1][0] = c12_pa;
            c[0][2] = c13_pa;
            c[2][0] = c13_pa;
            c[1][2] = c23_pa;
            c[2][1] = c23_pa;
            c[3][3] = c44_pa;
            c[4][4] = c55_pa;
            c[5][5] = c66_pa;
        }
        StiffnessTensorIR::AnisotropicVoigt21 { upper_triangle_pa } => {
            c = upper21_to_mat6(&upper_triangle_pa);
        }
    }
    c
}

/// 6x6 Bond stress transformation matrix `M_sigma(R)` in Voigt order `[11, 22, 33, 23, 13, 12]`
/// (02 §3.4.5).
pub(crate) fn bond_matrix_sigma(r: &Mat3) -> Mat6 {
    [
        [
            r[0][0] * r[0][0],
            r[0][1] * r[0][1],
            r[0][2] * r[0][2],
            2.0 * r[0][1] * r[0][2],
            2.0 * r[0][0] * r[0][2],
            2.0 * r[0][0] * r[0][1],
        ],
        [
            r[1][0] * r[1][0],
            r[1][1] * r[1][1],
            r[1][2] * r[1][2],
            2.0 * r[1][1] * r[1][2],
            2.0 * r[1][0] * r[1][2],
            2.0 * r[1][0] * r[1][1],
        ],
        [
            r[2][0] * r[2][0],
            r[2][1] * r[2][1],
            r[2][2] * r[2][2],
            2.0 * r[2][1] * r[2][2],
            2.0 * r[2][0] * r[2][2],
            2.0 * r[2][0] * r[2][1],
        ],
        [
            r[1][0] * r[2][0],
            r[1][1] * r[2][1],
            r[1][2] * r[2][2],
            r[1][1] * r[2][2] + r[1][2] * r[2][1],
            r[1][0] * r[2][2] + r[1][2] * r[2][0],
            r[1][0] * r[2][1] + r[1][1] * r[2][0],
        ],
        [
            r[0][0] * r[2][0],
            r[0][1] * r[2][1],
            r[0][2] * r[2][2],
            r[0][1] * r[2][2] + r[0][2] * r[2][1],
            r[0][0] * r[2][2] + r[0][2] * r[2][0],
            r[0][0] * r[2][1] + r[0][1] * r[2][0],
        ],
        [
            r[0][0] * r[1][0],
            r[0][1] * r[1][1],
            r[0][2] * r[1][2],
            r[0][1] * r[1][2] + r[0][2] * r[1][1],
            r[0][0] * r[1][2] + r[0][2] * r[1][0],
            r[0][0] * r[1][1] + r[0][1] * r[1][0],
        ],
    ]
}

/// `C_V^lab = M_sigma(R) C_V^cryst M_sigma(R)^T` (explicitly symmetrized).
pub(crate) fn rotate_voigt_matrix(c_cryst: &Mat6, r: &Mat3) -> Mat6 {
    let m = bond_matrix_sigma(r);
    let mut tmp = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        for j in 0..6 {
            let mut sum = 0.0;
            for k in 0..6 {
                sum += m[i][k] * c_cryst[k][j];
            }
            tmp[i][j] = sum;
        }
    }
    let mut out = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        for j in i..6 {
            let mut sum = 0.0;
            for k in 0..6 {
                sum += tmp[i][k] * m[j][k];
            }
            out[i][j] = sum;
            out[j][i] = sum;
        }
    }
    out
}

pub(crate) fn sym_eigenvalues_3x3(input: &Mat3) -> [f64; 3] {
    let mut a = [[0.0_f64; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            a[i][j] = 0.5 * (input[i][j] + input[j][i]);
        }
    }
    let scale = a
        .iter()
        .flatten()
        .fold(0.0_f64, |acc, &v| acc.max(v.abs()));
    if scale == 0.0 {
        return [0.0, 0.0, 0.0];
    }
    for _ in 0..40 {
        let mut max_off = 0.0_f64;
        for p in 0..3 {
            for q in (p + 1)..3 {
                let apq = a[p][q];
                max_off = max_off.max(apq.abs());
                if apq.abs() <= 1e-15 * scale {
                    continue;
                }
                let app = a[p][p];
                let aqq = a[q][q];
                let tau = (aqq - app) / (2.0 * apq);
                let t = if tau >= 0.0 {
                    1.0 / (tau + (1.0 + tau * tau).sqrt())
                } else {
                    -1.0 / (-tau + (1.0 + tau * tau).sqrt())
                };
                let c = 1.0 / (1.0 + t * t).sqrt();
                let s = t * c;
                a[p][p] = app - t * apq;
                a[q][q] = aqq + t * apq;
                a[p][q] = 0.0;
                a[q][p] = 0.0;
                for r in 0..3 {
                    if r != p && r != q {
                        let arp = a[r][p];
                        let arq = a[r][q];
                        a[r][p] = c * arp - s * arq;
                        a[p][r] = a[r][p];
                        a[r][q] = s * arp + c * arq;
                        a[q][r] = a[r][q];
                    }
                }
            }
        }
        if max_off <= 1e-15 * scale {
            break;
        }
    }
    let mut eigs = [a[0][0], a[1][1], a[2][2]];
    eigs.sort_by(|x, y| x.total_cmp(y));
    eigs
}

pub(crate) fn sym_eigenvalues_6x6(input: &Mat6) -> [f64; 6] {
    let mut a = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        for j in 0..6 {
            a[i][j] = 0.5 * (input[i][j] + input[j][i]);
        }
    }
    let scale = a
        .iter()
        .flatten()
        .fold(0.0_f64, |acc, &v| acc.max(v.abs()));
    if scale == 0.0 {
        return [0.0; 6];
    }
    for _ in 0..80 {
        let mut max_off = 0.0_f64;
        for p in 0..6 {
            for q in (p + 1)..6 {
                let apq = a[p][q];
                max_off = max_off.max(apq.abs());
                if apq.abs() <= 1e-15 * scale {
                    continue;
                }
                let app = a[p][p];
                let aqq = a[q][q];
                let tau = (aqq - app) / (2.0 * apq);
                let t = if tau >= 0.0 {
                    1.0 / (tau + (1.0 + tau * tau).sqrt())
                } else {
                    -1.0 / (-tau + (1.0 + tau * tau).sqrt())
                };
                let c = 1.0 / (1.0 + t * t).sqrt();
                let s = t * c;
                a[p][p] = app - t * apq;
                a[q][q] = aqq + t * apq;
                a[p][q] = 0.0;
                a[q][p] = 0.0;
                for r in 0..6 {
                    if r != p && r != q {
                        let arp = a[r][p];
                        let arq = a[r][q];
                        a[r][p] = c * arp - s * arq;
                        a[p][r] = a[r][p];
                        a[r][q] = s * arp + c * arq;
                        a[q][r] = a[r][q];
                    }
                }
            }
        }
        if max_off <= 1e-15 * scale {
            break;
        }
    }
    let mut eigs = [a[0][0], a[1][1], a[2][2], a[3][3], a[4][4], a[5][5]];
    eigs.sort_by(|x, y| x.total_cmp(y));
    eigs
}

/// Christoffel matrix `Gamma(n) = L(n)^T C L(n)` (without normalizing `n`).
pub(crate) fn christoffel_matrix(c: &Mat6, n: [f64; 3]) -> Mat3 {
    let [nx, ny, nz] = n;
    let l: [[f64; 3]; 6] = [
        [nx, 0.0, 0.0],
        [0.0, ny, 0.0],
        [0.0, 0.0, nz],
        [0.0, nz, ny],
        [nz, 0.0, nx],
        [ny, nx, 0.0],
    ];
    let mut cl = [[0.0_f64; 3]; 6];
    for r in 0..6 {
        for j in 0..3 {
            let mut sum = 0.0;
            for k in 0..6 {
                sum += c[r][k] * l[k][j];
            }
            cl[r][j] = sum;
        }
    }
    let mut g = [[0.0_f64; 3]; 3];
    for i in 0..3 {
        for j in i..3 {
            let mut sum = 0.0;
            for r in 0..6 {
                sum += l[r][i] * cl[r][j];
            }
            g[i][j] = sum;
            g[j][i] = sum;
        }
    }
    g
}

/// Exact Kelvin-Mandel spectral norm `||C_KM||_2 = lambda_max(S_KM C_V S_KM)` (06 §1.2).
pub(crate) fn kelvin_mandel_norm(c: &Mat6) -> f64 {
    let s2 = std::f64::consts::SQRT_2;
    let s = [1.0, 1.0, 1.0, s2, s2, s2];
    let mut c_km = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        for j in 0..6 {
            c_km[i][j] = s[i] * c[i][j] * s[j];
        }
    }
    sym_eigenvalues_6x6(&c_km)[5].max(0.0)
}

/// Maximum of `lambda_max(Gamma(n_hat))` over `n_hat in S^2` using dense hemispherical
/// sampling plus multi-start local coordinate refinement across the top distinct peaks.
pub(crate) fn spherical_max_christoffel(c: &Mat6) -> f64 {
    let scale = c
        .iter()
        .flatten()
        .fold(0.0_f64, |acc, &v| acc.max(v.abs()));
    if scale == 0.0 {
        return 0.0;
    }

    let mut seeds: Vec<(f64, [f64; 3])> = Vec::with_capacity(8);
    let mut best_val = 0.0_f64;

    let mut record = |dir: [f64; 3]| {
        let norm = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        if norm <= 0.0 {
            return;
        }
        let n = [dir[0] / norm, dir[1] / norm, dir[2] / norm];
        let val = sym_eigenvalues_3x3(&christoffel_matrix(c, n))[2];
        if val > best_val {
            best_val = val;
        }
        if let Some(existing) = seeds.iter_mut().find(|(_, s)| dot3(*s, n).abs() > 0.94) {
            if val > existing.0 {
                *existing = (val, n);
            }
        } else if seeds.len() < 4 {
            seeds.push((val, n));
        } else if let Some((min_idx, &(min_val, _))) = seeds
            .iter()
            .enumerate()
            .min_by(|a, b| a.1 .0.total_cmp(&b.1 .0))
        {
            if val > min_val {
                seeds[min_idx] = (val, n);
            }
        }
    };

    // High-symmetry crystallographic & diagonal directions.
    let high_sym: [[f64; 3]; 13] = [
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 1.0, 0.0],
        [1.0, -1.0, 0.0],
        [1.0, 0.0, 1.0],
        [1.0, 0.0, -1.0],
        [0.0, 1.0, 1.0],
        [0.0, 1.0, -1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, -1.0],
    ];
    for dir in high_sym {
        record(dir);
    }

    // Deterministic dense upper-hemisphere grid (Gamma(-n) == Gamma(n)).
    let n_theta = 48usize;
    let n_phi = 96usize;
    for it in 1..=n_theta {
        let theta = (it as f64 / n_theta as f64) * std::f64::consts::FRAC_PI_2;
        let sin_t = theta.sin();
        let cos_t = theta.cos();
        for ip in 0..n_phi {
            let phi = (ip as f64 / n_phi as f64) * std::f64::consts::TAU;
            record([sin_t * phi.cos(), sin_t * phi.sin(), cos_t]);
        }
    }

    // Multi-start coordinate pattern refinement on S^2 around each top distinct peak.
    for (mut val_seed, mut dir_seed) in seeds {
        let mut step = 0.06_f64;
        for _ in 0..32 {
            let base = dir_seed;
            let mut improved = false;
            let helper = if base[2].abs() < 0.9 {
                [0.0, 0.0, 1.0]
            } else {
                [1.0, 0.0, 0.0]
            };
            let t1 = normalize3(cross3(base, helper));
            let t2 = normalize3(cross3(base, t1));
            for &(du, dv) in &[
                (step, 0.0),
                (-step, 0.0),
                (0.0, step),
                (0.0, -step),
                (step, step),
                (step, -step),
                (-step, step),
                (-step, -step),
            ] {
                let cand = normalize3([
                    base[0] + du * t1[0] + dv * t2[0],
                    base[1] + du * t1[1] + dv * t2[1],
                    base[2] + du * t1[2] + dv * t2[2],
                ]);
                let val = sym_eigenvalues_3x3(&christoffel_matrix(c, cand))[2];
                if val > val_seed {
                    val_seed = val;
                    dir_seed = cand;
                    improved = true;
                }
            }
            if !improved {
                step *= 0.5;
                if step < 1e-12 {
                    break;
                }
            }
        }
        if val_seed > best_val {
            best_val = val_seed;
        }
    }
    best_val.max(0.0)
}

/// Computes `lambda_max((A_diag)^-1 A)` for symmetric PSD/SPD 3x3 matrix `A`.
pub(crate) fn generalized_max_eig_3x3_diag(a: &Mat3) -> f64 {
    let mut s = [[0.0_f64; 3]; 3];
    let mut any_pos = false;
    for i in 0..3 {
        if a[i][i] > 0.0 {
            any_pos = true;
        }
    }
    if !any_pos {
        return 0.0;
    }
    for i in 0..3 {
        for j in 0..3 {
            if a[i][i] > 0.0 && a[j][j] > 0.0 {
                s[i][j] = 0.5 * (a[i][j] + a[j][i]) / (a[i][i] * a[j][j]).sqrt();
            }
        }
    }
    sym_eigenvalues_3x3(&s)[2].max(0.0)
}

/// Computes `max_{phi in [0, pi)} lambda_max(Gamma(cos phi, sin phi, 0))` for horizontal
/// viscous/elastic bounds (03 §3.3). Samples `N_phi = 128` (explicitly containing cardinal and
/// diagonal angles `{0, pi/4, pi/2, 3pi/4}`) plus local ternary refinement.
pub(crate) fn horizontal_max_christoffel(mat: &Mat6) -> f64 {
    let eval_phi = |phi: f64| -> f64 {
        let g = christoffel_matrix(mat, [phi.cos(), phi.sin(), 0.0]);
        sym_eigenvalues_3x3(&g)[2].max(0.0)
    };
    let n_phi = 128usize;
    let d_phi = std::f64::consts::PI / (n_phi as f64);
    let mut best_phi = 0.0_f64;
    let mut best_val = 0.0_f64;
    for m in 0..n_phi {
        let phi = (m as f64) * d_phi;
        let val = eval_phi(phi);
        if val > best_val {
            best_val = val;
            best_phi = phi;
        }
    }
    let mut lo = best_phi - d_phi;
    let mut hi = best_phi + d_phi;
    for _ in 0..32 {
        let m1 = lo + (hi - lo) / 3.0;
        let m2 = hi - (hi - lo) / 3.0;
        let v1 = eval_phi(m1);
        let v2 = eval_phi(m2);
        best_val = best_val.max(v1).max(v2);
        if v1 < v2 {
            lo = m1;
        } else {
            hi = m2;
        }
    }
    best_val
}

/// Computes `v_IMEX` for one material under the diagonal vertical implicit stabilizer
/// `C_{z,c}^{imp} = alpha_{z,c} * diag(Gamma(0,0,1))` over unbounded `zeta in R` (03 §3.3).
/// Parameterizes `zeta = tan(theta)` on `theta in (-pi/2, pi/2)` with dynamic outward expansion
/// whenever the peak lies near the boundary, followed by local ternary refinement.
pub(crate) fn compute_material_v_imex(c_lab: &Mat6, rho: f64, alpha_z: f64) -> f64 {
    let c_z = christoffel_matrix(c_lab, [0.0, 0.0, 1.0]);
    let c_z_imp_diag = [
        alpha_z * c_z[0][0],
        alpha_z * c_z[1][1],
        alpha_z * c_z[2][2],
    ];
    let eval_phi_zeta = |cos_p: f64, sin_p: f64, zeta: f64| -> f64 {
        let mut g = christoffel_matrix(c_lab, [cos_p, sin_p, zeta]);
        let z2 = 2.0 * zeta * zeta;
        g[0][0] -= z2 * c_z_imp_diag[0];
        g[1][1] -= z2 * c_z_imp_diag[1];
        g[2][2] -= z2 * c_z_imp_diag[2];
        sym_eigenvalues_3x3(&g)[2].max(0.0)
    };

    let mut max_lambda = 0.0_f64;
    let n_phi = 128usize;
    let n_half_theta = 180isize;
    let theta_max = 1.562_f64; // tan(1.562) ~= 113.6
    let d_theta = theta_max / (n_half_theta as f64);

    for m in 0..n_phi {
        let phi = (m as f64) * std::f64::consts::PI / (n_phi as f64);
        let cos_p = phi.cos();
        let sin_p = phi.sin();
        let mut best_theta = 0.0_f64;
        let mut best_for_phi = eval_phi_zeta(cos_p, sin_p, 0.0);

        for k in -n_half_theta..=n_half_theta {
            let theta = (k as f64) * d_theta;
            let val = eval_phi_zeta(cos_p, sin_p, theta.tan());
            if val > best_for_phi {
                best_for_phi = val;
                best_theta = theta;
            }
        }

        // Dynamic outward expansion if lambda_max remains positive past |zeta| = tan(theta_max).
        let mut lo_theta = (best_theta - d_theta).max(-std::f64::consts::FRAC_PI_2 + 1e-7);
        let mut hi_theta = (best_theta + d_theta).min(std::f64::consts::FRAC_PI_2 - 1e-7);
        for sign in [-1.0_f64, 1.0_f64] {
            let mut z = sign * theta_max.tan();
            while z.abs() <= 1.0e6 {
                let val = eval_phi_zeta(cos_p, sin_p, z);
                if val > best_for_phi {
                    best_for_phi = val;
                    let th = z.atan();
                    let th_prev = (0.5 * z).atan();
                    let th_next = (2.0 * z).atan();
                    lo_theta = th.min(th_prev).min(th_next);
                    hi_theta = th.max(th_prev).max(th_next);
                }
                if val <= 0.0 {
                    break;
                }
                z *= 2.0;
            }
        }

        // Local ternary refinement in theta around the peak.
        for _ in 0..36 {
            let m1 = lo_theta + (hi_theta - lo_theta) / 3.0;
            let m2 = hi_theta - (hi_theta - lo_theta) / 3.0;
            let v1 = eval_phi_zeta(cos_p, sin_p, m1.tan());
            let v2 = eval_phi_zeta(cos_p, sin_p, m2.tan());
            best_for_phi = best_for_phi.max(v1).max(v2);
            if v1 < v2 {
                lo_theta = m1;
            } else {
                hi_theta = m2;
            }
        }
        if best_for_phi > max_lambda {
            max_lambda = best_for_phi;
        }
    }
    (max_lambda / rho).max(0.0).sqrt()
}

fn voigt_shear_modulus(c: &Mat6) -> f64 {
    ((c[0][0] + c[1][1] + c[2][2]) - (c[0][1] + c[0][2] + c[1][2])
        + 3.0 * (c[3][3] + c[4][4] + c[5][5]))
        / 15.0
}

pub(crate) fn effective_voigt_poisson_ratio(c: &Mat6) -> f64 {
    let k_v = ((c[0][0] + c[1][1] + c[2][2]) + 2.0 * (c[0][1] + c[0][2] + c[1][2])) / 9.0;
    let g_v = voigt_shear_modulus(c);
    let denom = 2.0 * (3.0 * k_v + g_v);
    if denom.abs() > 0.0 {
        (3.0 * k_v - 2.0 * g_v) / denom
    } else {
        0.0
    }
}

pub(crate) fn compute_delta_kc1_ms(
    stiffness_cryst: &Mat6,
    law: &MagnetostrictionLawIR,
    anisotropy_reference: AnisotropyReferenceIR,
) -> f64 {
    if anisotropy_reference != AnisotropyReferenceIR::StressFree {
        return 0.0;
    }
    let c11 = stiffness_cryst[0][0];
    let c12 = stiffness_cryst[0][1];
    let c44 = stiffness_cryst[3][3];
    if c44 <= 0.0 || (c11 - c12).abs() <= 0.0 {
        return 0.0;
    }
    let (b1, b2) = match *law {
        MagnetostrictionLawIR::Cubic { b1, b2, .. } => (b1, b2),
        MagnetostrictionLawIR::Isotropic { lambda_s, .. } => {
            let b = -3.0 * lambda_s * voigt_shear_modulus(stiffness_cryst);
            (b, b)
        }
        MagnetostrictionLawIR::Hexagonal { .. } => return 0.0,
    };
    (b2 * b2) / (2.0 * c44) - (b1 * b1) / (c11 - c12)
}

#[cfg(test)]
mod magnetostriction_reference_tests {
    use super::*;

    #[test]
    fn fem_pml_admission_preserves_owner_and_rejects_overlapping_planes() {
        let face = |side: usize, vertex: i64| {
            let mut mask = [false; 6];
            mask[side] = true;
            ExposedBoundaryFace { comp_idx: 0, mat_idx: 0, normal: CARDINAL_NORMALS[side],
                area: 1.0, centroid: [if side == 1 { 1.0 } else { 0.0 }, 0.0, 0.0],
                object_face_mask: mask, global_face_mask: mask, vertex_keys: vec![[vertex,0,0]] }
        };
        let facets = [face(0, 0), face(1, 1), face(2, 0)];
        let owners = [BTreeSet::from(["alias".to_owned(), "canonical".to_owned()])];
        let bc = |name: &str, width_m| MechanicalBoundaryConditionIR::AdeCfsPml {
            faces: vec![format!("alias:{name}")], width_m, target_reflection: 0.1, f0_hz: 5.0,
        };
        let admitted = |bcs: &[MechanicalBoundaryConditionIR], selections: &[Vec<usize>]| {
            resolve_fem_bc_surfaces(bcs, selections, &facets, &owners, &["canonical"])
        };
        let bcs = admitted(&[bc("x-", 0.2), bc("x+", 0.4)], &[vec![0], vec![1]]).unwrap();
        assert!(matches!(&bcs[0], MechanicalBoundaryConditionIR::AdeCfsPml { faces, .. }
            if faces == &["canonical:x-".to_owned()]));
        for (face_name, width, index) in [("x+", 0.9, 1), ("y-", 0.1, 2)] {
            let error = admitted(&[bc("x-", 0.2), bc(face_name, width)], &[vec![0], vec![index]]).unwrap_err();
            assert!(error.reasons[0].contains("fem_ade_cfs_pml_overlapping_stretches"));
        }
    }

    #[test]
    fn isotropic_law_uses_one_voigt_modulus_for_the_cubic_reference_shift() {
        let c = stiffness_tensor_to_voigt_cryst(&StiffnessTensorIR::Cubic {
            c11_pa: 200e9,
            c12_pa: 100e9,
            c44_pa: 80e9,
        });
        let law = MagnetostrictionLawIR::Isotropic {
            name: "test".into(),
            lambda_s: 20e-6,
        };
        let shift = compute_delta_kc1_ms(&c, &law, AnisotropyReferenceIR::StressFree);
        assert!((shift + 62.424).abs() < 1e-12, "shift {shift} J/m³");
        assert_eq!(compute_delta_kc1_ms(&c, &law, AnisotropyReferenceIR::Clamped), 0.0);
    }
}

fn rotate_damping_to_lab(
    damping: &MechanicalDampingIR,
    r: &Mat3,
    c_lab: &Mat6,
) -> (MechanicalDampingIR, Mat6) {
    match damping {
        MechanicalDampingIR::None => (MechanicalDampingIR::None, [[0.0; 6]; 6]),
        MechanicalDampingIR::MassProportional { eta_m_per_s } => (
            MechanicalDampingIR::MassProportional {
                eta_m_per_s: *eta_m_per_s,
            },
            [[0.0; 6]; 6],
        ),
        MechanicalDampingIR::KelvinVoigt {
            viscosity_voigt_pa_s,
        } => {
            let eta_cryst = upper21_to_mat6(viscosity_voigt_pa_s);
            let eta_lab = rotate_voigt_matrix(&eta_cryst, r);
            (
                MechanicalDampingIR::KelvinVoigt {
                    viscosity_voigt_pa_s: mat6_to_upper21(&eta_lab),
                },
                eta_lab,
            )
        }
        MechanicalDampingIR::Rayleigh {
            alpha_r_per_s,
            beta_r_s,
        } => {
            let mut eta_lab = [[0.0; 6]; 6];
            for i in 0..6 {
                for j in 0..6 {
                    eta_lab[i][j] = beta_r_s * c_lab[i][j];
                }
            }
            (
                MechanicalDampingIR::Rayleigh {
                    alpha_r_per_s: *alpha_r_per_s,
                    beta_r_s: *beta_r_s,
                },
                eta_lab,
            )
        }
        MechanicalDampingIR::Combined {
            eta_m_per_s,
            viscosity_voigt_pa_s,
        } => {
            let eta_cryst = upper21_to_mat6(viscosity_voigt_pa_s);
            let eta_lab = rotate_voigt_matrix(&eta_cryst, r);
            (
                MechanicalDampingIR::Combined {
                    eta_m_per_s: *eta_m_per_s,
                    viscosity_voigt_pa_s: mat6_to_upper21(&eta_lab),
                },
                eta_lab,
            )
        }
    }
}

fn has_shear_coupling_entries(c: &Mat6) -> bool {
    let max_diag = (0..6).fold(0.0_f64, |acc, i| acc.max(c[i][i].abs()));
    let tol = 1e-12 * max_diag.max(1.0);
    for r in 0..6 {
        for s in (r + 1)..6 {
            let is_shear_coupling = (r < 3 && s >= 3) || (r >= 3 && s >= 3);
            if is_shear_coupling && c[r][s].abs() > tol {
                return true;
            }
        }
    }
    false
}

/// Computes conditional interface stabilizer `theta_c in (0, 1]` for a single cell
/// given the minimum 4-cell Virieux harmonic shear moduli `c_harm = [C44_h, C55_h, C66_h]`
/// across its incident `(yz, xz, xy)` shear edges (03 §1.2, 06 §1.1).
pub(crate) fn compute_theta_from_c_harm(c_lab: &Mat6, c_harm: [f64; 3]) -> (f64, bool) {
    let shear_reduced = (0..3).any(|idx| {
        let a = idx + 3;
        let tol = 1e-12 * c_lab[a][a].abs().max(1.0);
        c_harm[idx] < c_lab[a][a] - tol
    });
    if !shear_reduced {
        return (1.0, false);
    }

    let mut c_diag_harm = *c_lab;
    let mut delta_anis = [[0.0_f64; 6]; 6];
    let mut anis_norm_sq = 0.0_f64;
    let mut c_norm_sq = 0.0_f64;
    for r in 0..6 {
        for s in 0..6 {
            c_norm_sq += c_lab[r][s] * c_lab[r][s];
            let is_shear_coupling =
                (r < 3 && s >= 3) || (r >= 3 && s < 3) || (r >= 3 && s >= 3 && r != s);
            if is_shear_coupling {
                delta_anis[r][s] = c_lab[r][s];
                anis_norm_sq += c_lab[r][s] * c_lab[r][s];
                c_diag_harm[r][s] = 0.0;
            }
        }
    }
    for idx in 0..3 {
        let a = idx + 3;
        c_diag_harm[a][a] = c_harm[idx];
    }

    if anis_norm_sq.sqrt() <= 1e-15 * c_norm_sq.sqrt().max(1.0) {
        return (1.0, false);
    }

    let lmin_orig = sym_eigenvalues_6x6(c_lab)[0];
    let lmin_diag_harm = sym_eigenvalues_6x6(&c_diag_harm)[0];
    let mu_spd = lmin_orig.min(0.05 * lmin_diag_harm);

    let eval_theta = |theta: f64| -> f64 {
        let mut m = c_diag_harm;
        for r in 0..6 {
            for s in 0..6 {
                m[r][s] += theta * delta_anis[r][s];
            }
        }
        sym_eigenvalues_6x6(&m)[0]
    };

    if eval_theta(1.0) >= mu_spd {
        return (1.0, false);
    }

    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        if eval_theta(mid) >= mu_spd {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let theta_c = lo.clamp(1e-12, 1.0);
    (theta_c, theta_c < 1.0 - 1e-12)
}

/// Compute localized per-cell interface stabilizers from actual 4-cell `(yz, xz, xy)`
/// Virieux shear-edge stencils on `material_id_mask`, keeping exact `theta_cell == 1.0`
/// in every homogeneous interior cell and certifying local positivity on arbitrary 1:3,
/// 1:1:2, 2:2, and vacuum-adjacent corners.
fn compute_fdm_interface_thetas(
    dims: [usize; 3],
    periodic: [bool; 3],
    material_id_mask: &[u16],
    rows: &mut [MaterialBuildRow],
) -> Vec<InterfaceCellThetaPlanIR> {
    let [nx, ny, nz] = dims;
    let c_labs: Vec<Mat6> = rows.iter().map(|r| r.c_lab).collect();
    let mut min_theta_per_mat = vec![1.0_f64; rows.len()];
    let mut cache: BTreeMap<(usize, [u64; 3]), (f64, bool)> = BTreeMap::new();
    let mut interface_cells: Vec<InterfaceCellThetaPlanIR> = Vec::new();

    let cell_mat = |ix: isize, iy: isize, iz: isize| -> Option<usize> {
        let resolve = |c: isize, n: usize, per: bool| -> Option<usize> {
            if c >= 0 && (c as usize) < n {
                Some(c as usize)
            } else if per && n > 0 {
                Some(c.rem_euclid(n as isize) as usize)
            } else {
                None
            }
        };
        let x = resolve(ix, nx, periodic[0])?;
        let y = resolve(iy, ny, periodic[1])?;
        let z = resolve(iz, nz, periodic[2])?;
        let id = material_id_mask[(z * ny + y) * nx + x];
        if id > 0 {
            Some((id - 1) as usize)
        } else {
            None
        }
    };

    let edge_harm_4 = |coords: [(isize, isize, isize); 4], voigt_diag: usize| -> Option<f64> {
        let mut count = 0usize;
        let mut inv_sum = 0.0_f64;
        for (x, y, z) in coords {
            if let Some(m_idx) = cell_mat(x, y, z) {
                let c_val = c_labs[m_idx][voigt_diag][voigt_diag];
                if c_val > 0.0 {
                    inv_sum += 1.0 / c_val;
                    count += 1;
                }
            }
        }
        if count > 0 && inv_sum > 0.0 {
            Some((count as f64) / inv_sum)
        } else {
            None
        }
    };

    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let flat = (iz * ny + iy) * nx + ix;
                let mat_id = material_id_mask[flat];
                if mat_id == 0 {
                    continue;
                }
                let m_idx = (mat_id - 1) as usize;
                let c_self = &c_labs[m_idx];
                let mut c_harm = [c_self[3][3], c_self[4][4], c_self[5][5]];
                let (x, y, z) = (ix as isize, iy as isize, iz as isize);

                // yz shear edges (C44, Voigt index 3)
                for dy in [-1isize, 0] {
                    for dz in [-1isize, 0] {
                        if let Some(h) = edge_harm_4(
                            [
                                (x, y + dy, z + dz),
                                (x, y + dy + 1, z + dz),
                                (x, y + dy, z + dz + 1),
                                (x, y + dy + 1, z + dz + 1),
                            ],
                            3,
                        ) {
                            if h < c_harm[0] {
                                c_harm[0] = h;
                            }
                        }
                    }
                }
                // xz shear edges (C55, Voigt index 4)
                for dx in [-1isize, 0] {
                    for dz in [-1isize, 0] {
                        if let Some(h) = edge_harm_4(
                            [
                                (x + dx, y, z + dz),
                                (x + dx + 1, y, z + dz),
                                (x + dx, y, z + dz + 1),
                                (x + dx + 1, y, z + dz + 1),
                            ],
                            4,
                        ) {
                            if h < c_harm[1] {
                                c_harm[1] = h;
                            }
                        }
                    }
                }
                // xy shear edges (C66, Voigt index 5)
                for dx in [-1isize, 0] {
                    for dy in [-1isize, 0] {
                        if let Some(h) = edge_harm_4(
                            [
                                (x + dx, y + dy, z),
                                (x + dx + 1, y + dy, z),
                                (x + dx, y + dy + 1, z),
                                (x + dx + 1, y + dy + 1, z),
                            ],
                            5,
                        ) {
                            if h < c_harm[2] {
                                c_harm[2] = h;
                            }
                        }
                    }
                }

                let key = (
                    m_idx,
                    [c_harm[0].to_bits(), c_harm[1].to_bits(), c_harm[2].to_bits()],
                );
                let (theta, active) = *cache
                    .entry(key)
                    .or_insert_with(|| compute_theta_from_c_harm(c_self, c_harm));
                if active {
                    if theta < min_theta_per_mat[m_idx] {
                        min_theta_per_mat[m_idx] = theta;
                    }
                    interface_cells.push(InterfaceCellThetaPlanIR {
                        cell_index: flat as u64,
                        material_id: mat_id,
                        theta,
                    });
                }
            }
        }
    }

    for (m_idx, row) in rows.iter_mut().enumerate() {
        let th = min_theta_per_mat[m_idx];
        row.resolved.theta_c = th;
        row.resolved.interface_stabilizer_active = th < 1.0 - 1e-12;
    }
    interface_cells
}

/// Checks whether two right-handed orthonormal triads represent the exact same cubic
/// anisotropy crystal frame modulo the 24 proper cubic signed-permutation symmetries.
pub(super) fn triads_equivalent_under_cubic_symmetry(a: [[f64; 3]; 3], b: [[f64; 3]; 3]) -> bool {
    let mut col_used = [false; 3];
    for i in 0..3 {
        let mut matched_col = None;
        for j in 0..3 {
            let d = dot3(a[i], b[j]).abs();
            if (d - 1.0).abs() <= 1e-6 {
                if matched_col.is_some() {
                    return false;
                }
                matched_col = Some(j);
            } else if d > 1e-6 {
                return false;
            }
        }
        let Some(col) = matched_col else {
            return false;
        };
        if col_used[col] {
            return false;
        }
        col_used[col] = true;
    }
    true
}

pub(super) fn cubic_axis_triad(axes: [[f64; 3]; 2]) -> [[f64; 3]; 3] {
    let a = normalize3(axes[0]);
    let b = axes[1];
    let proj = dot3(a, b);
    let b = normalize3([b[0] - proj * a[0], b[1] - proj * a[1], b[2] - proj * a[2]]);
    [a, b, normalize3(cross3(a, b))]
}

fn crystal_axes_from_rotation(r: &Mat3) -> [[f64; 3]; 3] {
    // v_lab = R * v_crystal => crystal basis vectors in lab frame are columns of R.
    let c1 = normalize3([r[0][0], r[1][0], r[2][0]]);
    let c2_raw = [r[0][1], r[1][1], r[2][1]];
    let proj = dot3(c2_raw, c1);
    let c2 = normalize3([
        c2_raw[0] - proj * c1[0],
        c2_raw[1] - proj * c1[1],
        c2_raw[2] - proj * c1[2],
    ]);
    let c3 = normalize3(cross3(c1, c2));
    [c1, c2, c3]
}

fn validate_elastic_absorber(
    layer: &fullmag_ir::SpatialAbsorbingLayerIR,
    backend: fullmag_ir::BackendTarget,
) -> Result<(), PlanError> {
    use fullmag_ir::{AbsorbingBoundaryFrameIR, BackendTarget, SpatialAbsorbingGeometryIR};
    if !layer.enabled {
        return Ok(());
    }
    let fail = |reason: &str| PlanError {
        reasons: vec![format!("elastic_abl_unsupported: layer '{}': {reason}", layer.layer_id)],
    };
    if layer.region_id.is_some()
        || matches!(layer.geometry, SpatialAbsorbingGeometryIR::RegionBoundary { .. })
    {
        return Err(fail("mechanical region masks and region boundaries require a resolved region distance"));
    }
    if !matches!(layer.geometry, SpatialAbsorbingGeometryIR::Faces { .. }) {
        if backend == BackendTarget::Fem {
            return Err(fail("FEM mechanical absorbers support cardinal faces only"));
        }
        if layer.frame == AbsorbingBoundaryFrameIR::Object {
            return Err(fail("use the universe frame for non-face FDM mechanical absorbers"));
        }
    }
    if layer.profile == AbsorbingBoundaryProfileIR::Custom {
        if backend == BackendTarget::Fem {
            return Err(fail("FEM mechanical absorbers require a built-in profile"));
        }
        if layer.target_reflection.is_some() {
            return Err(fail("specify max_damping in 1/s for a custom profile"));
        }
    }
    Ok(())
}

#[test]
fn magnetoelastic_abl_rejects_unrepresentable_profiles_and_region_masks() {
    use fullmag_ir::{AbsorbingBoundaryFrameIR, BackendTarget, SpatialAbsorbingGeometryIR};
    let mut layer = fullmag_ir::SpatialAbsorbingLayerIR {
        layer_id: "band".into(), name: "test".into(), enabled: true, region_id: None,
        frame: AbsorbingBoundaryFrameIR::Universe, total_width_m: 1e-7, ramp_width_m: 6e-8,
        max_damping: 1e11, target_reflection: None,
        profile: AbsorbingBoundaryProfileIR::Custom, expression: Some("u*u*u".into()),
        geometry: SpatialAbsorbingGeometryIR::Faces { faces: vec![fullmag_ir::AbsorbingBoundaryFaceIR::XPlus] },
    };
    assert!(validate_elastic_absorber(&layer, BackendTarget::Fem).is_err());
    assert!(validate_elastic_absorber(&layer, BackendTarget::Fdm).is_ok());
    layer.max_damping = 0.0;
    layer.target_reflection = Some(0.01);
    assert!(validate_elastic_absorber(&layer, BackendTarget::Fdm).is_err());
    layer.profile = AbsorbingBoundaryProfileIR::Tanh;
    layer.expression = None;
    assert!(validate_elastic_absorber(&layer, BackendTarget::Fem).is_ok());
    layer.geometry = SpatialAbsorbingGeometryIR::Expression { expression: "x".into() };
    assert!(validate_elastic_absorber(&layer, BackendTarget::Fdm).is_ok());
    assert!(validate_elastic_absorber(&layer, BackendTarget::Fem).is_err());
    layer.frame = AbsorbingBoundaryFrameIR::Object;
    assert!(validate_elastic_absorber(&layer, BackendTarget::Fdm).is_err());
    layer.frame = AbsorbingBoundaryFrameIR::Universe;
    layer.region_id = Some("only-film".into());
    assert!(validate_elastic_absorber(&layer, BackendTarget::Fdm).is_err());
    layer.enabled = false;
    assert!(validate_elastic_absorber(&layer, BackendTarget::Fem).is_ok());
}

fn resolve_absorbing_layers(
    problem: &ProblemIR,
    rows: &[MaterialBuildRow],
    backend: fullmag_ir::BackendTarget,
) -> Result<Vec<ResolvedAbsorbingLayerPlanIR>, PlanError> {
    let mut out = Vec::new();
    for (module, row) in problem.elasticity_modules.iter().zip(rows.iter()) {
        if let Some(layer) = &module.absorbing_boundary {
            if !layer.enabled {
                continue;
            }
            validate_elastic_absorber(layer, backend)?;
            let resolved_max_damping_per_s = if let Some(refl) = layer.target_reflection {
                let profile_integral = match layer.profile {
                    AbsorbingBoundaryProfileIR::Quadratic => 1.0 / 3.0,
                    AbsorbingBoundaryProfileIR::Logarithmic => {
                        10.0 / 9.0 - 1.0 / 10.0_f64.ln()
                    }
                    AbsorbingBoundaryProfileIR::Linear
                    | AbsorbingBoundaryProfileIR::Smootherstep
                    | AbsorbingBoundaryProfileIR::Tanh
                    | AbsorbingBoundaryProfileIR::Custom => 0.5,
                };
                let l_eff = ((layer.total_width_m - layer.ramp_width_m)
                    + profile_integral * layer.ramp_width_m)
                    .max(1e-30);
                (-row.resolved.v_max_m_s * refl.ln()) / l_eff
            } else {
                layer.max_damping
            };
            out.push(ResolvedAbsorbingLayerPlanIR {
                object_id: Some(module.object_id.clone()),
                layer: layer.clone(),
                resolved_max_damping_per_s,
            });
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Resolve Per-Object Elastic Material Table
// ---------------------------------------------------------------------------

struct MaterialBuildRow {
    resolved: ResolvedElasticMaterialPlanIR,
    c_lab: Mat6,
    c_cryst: Mat6,
    piezo_lab: Option<([[f64; 6]; 3], Mat3)>,
    nu_max_xy_m2_s: f64,
    /// Propagated crystal cubic axes `[c1, c2]` when `StressFree` requires crystal-frame `Delta K_{c1}^{ms}`.
    propagated_cubic_axes: Option<[[f64; 3]; 2]>,
}

fn build_resolved_materials(
    problem: &ProblemIR,
) -> Result<Vec<MaterialBuildRow>, PlanError> {
    let mut errors = Vec::new();
    let mut rows = Vec::with_capacity(problem.elasticity_modules.len());
    let mel_by_object: BTreeMap<&str, &ObjectMagnetoelasticModuleIR> = problem
        .magnetoelastic_modules
        .iter()
        .map(|m| (m.object_id.as_str(), m))
        .collect();
    let piezo_by_object: BTreeMap<&str, &ObjectPiezoelectricModuleIR> = problem
        .piezoelectric_modules
        .iter()
        .map(|m| (m.object_id.as_str(), m))
        .collect();
    let material_by_name: BTreeMap<&str, &MaterialIR> = problem
        .materials
        .iter()
        .map(|m| (m.name.as_str(), m))
        .collect();
    let study_gamma0 = problem
        .study
        .optional_dynamics()
        .map(|d| match d {
            fullmag_ir::DynamicsIR::Llg {
                gyromagnetic_ratio, ..
            } => *gyromagnetic_ratio,
        })
        .filter(|g| g.is_finite() && *g > 0.0)
        .unwrap_or(DEFAULT_GAMMA0_M_A_S);

    for (index, module) in problem.elasticity_modules.iter().enumerate() {
        let Some(geometry_name) = resolve_object_geometry_name(problem, &module.object_id) else {
            errors.push(format!(
                "elasticity_modules[{index}] ('{}') cannot be mapped to any geometry entry",
                module.object_id
            ));
            continue;
        };
        let r = module.crystal_rotation_so3.unwrap_or(IDENTITY_3X3);
        let c_cryst = stiffness_tensor_to_voigt_cryst(&module.stiffness);
        let c_lab = rotate_voigt_matrix(&c_cryst, &r);
        let lmin = sym_eigenvalues_6x6(&c_lab)[0];
        if !lmin.is_finite() || lmin <= 0.0 {
            errors.push(format!(
                "elasticity_modules[{index}] ('{}') rotated lab-frame stiffness is not strictly SPD (lambda_min={lmin:e} Pa)",
                module.object_id
            ));
            continue;
        }

        let rho = module.density_kg_m3;
        let piezo_mod = piezo_by_object
            .get(module.object_id.as_str())
            .copied()
            .or_else(|| piezo_by_object.get(geometry_name.as_str()).copied());
        let (resolved_piezo, piezo_lab) = if let Some(pz) = piezo_mod {
            let r_pz = match (module.crystal_rotation_so3, pz.crystal_rotation_so3) {
                (Some(re), Some(rp)) => {
                    let max_diff = (0..3)
                        .flat_map(|i| (0..3).map(move |j| (re[i][j] - rp[i][j]).abs()))
                        .fold(0.0_f64, f64::max);
                    if max_diff > 1e-9 {
                        errors.push(format!(
                            "conflicting_piezoelectric_crystal_rotation: object '{}' piezoelectric crystal_rotation_so3 disagrees with elasticity rotation (max diff {max_diff:.3e})",
                            module.object_id
                        ));
                    }
                    re
                }
                (Some(re), None) => re,
                (None, Some(rp)) => rp,
                (None, None) => IDENTITY_3X3,
            };
            let eps_cryst = upper6_to_mat3(&pz.epsilon_s_upper_f_per_m);
            let eps_lab = rotate_permittivity_3x3(&eps_cryst, &r_pz);
            let eps_min = sym_eigenvalues_3x3(&eps_lab)[0];
            if !eps_min.is_finite() || eps_min <= 0.0 {
                errors.push(format!(
                    "invalid_piezoelectric_permittivity_not_spd: object '{}' rotated lab-frame clamped permittivity epsilon^S is not strictly SPD (lambda_min={eps_min:e} F/m)",
                    module.object_id
                ));
                (None, None)
            } else {
                let e_lab = rotate_piezo_e_3x6(&pz.e_voigt_c_per_m2, &r_pz);
                (
                    Some(ResolvedPiezoelectricMaterialPlanIR {
                        e_voigt_lab_c_per_m2: e_lab,
                        epsilon_s_lab_upper_f_per_m: mat3_to_upper6(&eps_lab),
                        epsilon_s_min_eigenvalue_f_per_m: eps_min,
                        free_charge_density_c_per_m3: pz.free_charge_density_c_per_m3,
                    }),
                    Some((e_lab, eps_lab)),
                )
            }
        } else {
            (None, None)
        };

        let km_norm = kelvin_mandel_norm(&c_lab);
        let max_gamma = spherical_max_stiffened_christoffel(&c_lab, piezo_lab.as_ref());
        let v_max = (max_gamma / rho).max(0.0).sqrt();
        let v_max_km_upper = (km_norm / rho).max(0.0).sqrt().max(v_max);

        let (damping_lab, eta_lab) = rotate_damping_to_lab(&module.damping, &r, &c_lab);
        let mut nu_max = spherical_max_christoffel(&eta_lab) / rho;
        let mut nu_max_xy = horizontal_max_christoffel(&eta_lab) / rho;

        let c_z = stiffened_christoffel_matrix(&c_lab, piezo_lab.as_ref(), [0.0, 0.0, 1.0]);
        let alpha_z = (generalized_max_eig_3x3_diag(&c_z) / 1.80).max(1.0);

        let mut eta_z = christoffel_matrix(&eta_lab, [0.0, 0.0, 1.0]);

        let nu_eff = effective_voigt_poisson_ratio(&c_lab);
        let is_fm = is_ferromagnet_object(problem, &module.object_id, &geometry_name);

        let mel = mel_by_object
            .get(module.object_id.as_str())
            .copied()
            .or_else(|| mel_by_object.get(geometry_name.as_str()).copied());
        let mut propagated_cubic_axes: Option<[[f64; 3]; 2]> = None;
        let (
            magnetostriction_law,
            include_lattice_rotation,
            include_shape_rotation,
            shape_normal,
            include_barnett_gyromagnetic,
            anisotropy_reference,
            delta_kc1_ms_j_m3,
        ) = if let Some(m) = mel {
            let n_raw = m.shape_normal;
            let n_norm_sq = n_raw[0] * n_raw[0] + n_raw[1] * n_raw[1] + n_raw[2] * n_raw[2];
            let resolved_shape_normal = if n_raw.iter().all(|v| v.is_finite())
                && n_norm_sq.is_finite()
                && n_norm_sq.sqrt() > 1.0e-12
            {
                let inv = 1.0 / n_norm_sq.sqrt();
                [n_raw[0] * inv, n_raw[1] * inv, n_raw[2] * inv]
            } else if m.include_shape_rotation {
                errors.push(format!(
                    "invalid_shape_normal: object '{}' requires finite non-zero shape_normal with ||n0||_2 > 1e-12 when include_shape_rotation=true (got {:?})",
                    module.object_id, n_raw
                ));
                [0.0, 0.0, 1.0]
            } else {
                [0.0, 0.0, 1.0]
            };
            if m.anisotropy_reference == AnisotropyReferenceIR::StressFree {
                let stiffness_is_cubic_or_iso = matches!(
                    module.stiffness,
                    StiffnessTensorIR::Cubic { .. } | StiffnessTensorIR::Isotropic { .. }
                );
                let law_is_cubic_or_iso = matches!(
                    m.law,
                    MagnetostrictionLawIR::Cubic { .. } | MagnetostrictionLawIR::Isotropic { .. }
                );
                if !stiffness_is_cubic_or_iso || !law_is_cubic_or_iso {
                    errors.push(format!(
                        "stress_free_anisotropy_reference_requires_cubic_or_isotropic_elasticity: object '{}' requests anisotropy_reference='stress_free' with non-cubic elasticity or magnetoelastic law; use anisotropy_reference='clamped' or cubic/isotropic elasticity",
                        module.object_id
                    ));
                }
            }
            let dkc1 = compute_delta_kc1_ms(&c_cryst, &m.law, m.anisotropy_reference);
            if m.anisotropy_reference == AnisotropyReferenceIR::StressFree
                && dkc1.abs() > 0.0
                && is_fm
            {
                let el_triad = crystal_axes_from_rotation(&r);
                if let Some(magnet) =
                    find_magnet_for_object(problem, &module.object_id, &geometry_name)
                {
                    if let Some(mag_mat) = material_by_name.get(magnet.material.as_str()).copied() {
                        let has_existing_cubic = mag_mat
                            .cubic_anisotropy_kc1
                            .is_some_and(|v| v != 0.0)
                            || mag_mat.cubic_anisotropy_kc2.is_some_and(|v| v != 0.0)
                            || mag_mat.cubic_anisotropy_kc3.is_some_and(|v| v != 0.0)
                            || [&mag_mat.kc1_field, &mag_mat.kc2_field, &mag_mat.kc3_field]
                                .into_iter()
                                .flatten()
                                .any(|field| field.iter().any(|&v| v != 0.0))
                            || mag_mat.cubic_anisotropy_axis1.is_some()
                            || mag_mat.cubic_anisotropy_axis2.is_some();
                        if has_existing_cubic {
                            let magnetic_axes = cubic_axis_triad([
                                mag_mat.cubic_anisotropy_axis1.unwrap_or([1.0, 0.0, 0.0]),
                                mag_mat.cubic_anisotropy_axis2.unwrap_or([0.0, 1.0, 0.0]),
                            ]);
                            if !triads_equivalent_under_cubic_symmetry(el_triad, magnetic_axes) {
                                errors.push(format!(
                                    "stress_free_crystal_orientation_mismatch_with_magnetic_cubic_axes: object '{}' uses anisotropy_reference='stress_free' with rotated elastic crystal_rotation_so3 that does not align with magnetic cubic_anisotropy_axis1/2; align cubic_anisotropy_axis1/2 to the crystal orientation or use anisotropy_reference='clamped'",
                                    module.object_id
                                ));
                            } else if mag_mat.cubic_anisotropy_axis1.is_none()
                                && mag_mat.cubic_anisotropy_axis2.is_none()
                            {
                                propagated_cubic_axes = Some([el_triad[0], el_triad[1]]);
                            }
                        } else {
                            propagated_cubic_axes = Some([el_triad[0], el_triad[1]]);
                        }
                    }
                }
            }
            (
                Some(m.law.clone()),
                m.include_lattice_rotation,
                m.include_shape_rotation,
                resolved_shape_normal,
                m.include_barnett_gyromagnetic,
                m.anisotropy_reference,
                dkc1,
            )
        } else {
            (
                None,
                false,
                false,
                [0.0, 0.0, 1.0],
                false,
                AnisotropyReferenceIR::StressFree,
                0.0,
            )
        };

        if include_barnett_gyromagnetic && is_fm {
            if let Some(magnet) =
                find_magnet_for_object(problem, &module.object_id, &geometry_name)
            {
                if let Some(mag_mat) = material_by_name.get(magnet.material.as_str()).copied() {
                    let mut ms_max = mag_mat.saturation_magnetisation.max(0.0);
                    if let Some(field) = &mag_mat.ms_field {
                        for &v in field {
                            if v.is_finite() && v > ms_max {
                                ms_max = v;
                            }
                        }
                    }
                    let mut alpha_max = mag_mat.damping.max(0.0);
                    if let Some(field) = &mag_mat.alpha_field {
                        for &v in field {
                            if v.is_finite() && v > alpha_max {
                                alpha_max = v;
                            }
                        }
                    }
                    if ms_max > 0.0 && alpha_max > 0.0 {
                        let eta_barnett = (alpha_max * MU0_SI * ms_max) / (4.0 * study_gamma0);
                        let nu_barnett = eta_barnett / rho;
                        nu_max += nu_barnett;
                        nu_max_xy += nu_barnett;
                        eta_z[0][0] += eta_barnett;
                        eta_z[1][1] += eta_barnett;
                    }
                }
            }
        }
        let alpha_kv_z = (2.0 * generalized_max_eig_3x3_diag(&eta_z)).max(2.0);

        rows.push(MaterialBuildRow {
            resolved: ResolvedElasticMaterialPlanIR {
                material_id: (index + 1) as u16,
                object_id: module.object_id.clone(),
                geometry_name,
                is_ferromagnet: is_fm,
                density_kg_m3: rho,
                stiffness_voigt_lab_upper_pa: mat6_to_upper21(&c_lab),
                crystal_rotation_so3: r,
                theta_c: 1.0,
                interface_stabilizer_active: false,
                stiffness_min_eigenvalue_pa: lmin,
                kelvin_mandel_stiffness_norm_pa: km_norm,
                v_max_m_s: v_max,
                v_max_kelvin_mandel_upper_m_s: v_max_km_upper,
                nu_max_m2_s: nu_max,
                alpha_z,
                alpha_kv_z,
                damping: damping_lab,
                nu_eff,
                magnetostriction_law,
                include_lattice_rotation,
                anisotropy_reference,
                delta_kc1_ms_j_m3,
                thermal_bath_enabled: module.thermal_bath_enabled,
                include_shape_rotation,
                shape_normal,
                include_barnett_gyromagnetic,
                kinematics: module.kinematics,
                constitutive_model: module.constitutive_model,
                piezoelectric: resolved_piezo,
            },
            c_lab,
            c_cryst,
            piezo_lab,
            nu_max_xy_m2_s: nu_max_xy,
            propagated_cubic_axes,
        });
    }

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }
    Ok(rows)
}

fn resolve_acoustic_drives(
    problem: &ProblemIR,
) -> Result<Vec<ResolvedAcousticDrivePlanIR>, PlanError> {
    let mut out = Vec::with_capacity(problem.acoustic_drives.len());
    let mut errors = Vec::new();
    for drive in &problem.acoustic_drives {
        let oid = drive.object_id();
        let Some(geometry_name) = resolve_object_geometry_name(problem, oid) else {
            errors.push(format!(
                "acoustic drive '{}' references object '{}' with no geometry binding",
                drive.drive_id(),
                oid
            ));
            continue;
        };
        out.push(ResolvedAcousticDrivePlanIR {
            drive_id: drive.drive_id().to_string(),
            object_id: oid.to_string(),
            geometry_name,
            drive: drive.clone(),
        });
    }
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }
    Ok(out)
}

fn resolve_electric_bcs_and_gauge(
    problem: &ProblemIR,
    materials: &[ResolvedElasticMaterialPlanIR],
    mat_aliases: &[BTreeSet<String>],
    components: &[MechanicalComponentInfo],
) -> Result<(Vec<ResolvedElectricBoundaryPlanIR>, u32, u32), PlanError> {
    let has_piezo = materials.iter().any(|m| m.piezoelectric.is_some());
    if !has_piezo {
        if !problem.electric_bcs.is_empty() {
            return Err(PlanError {
                reasons: vec![
                    "electric_bc_requires_piezoelectric_module: electric_bcs require at least one ObjectPiezoelectricModuleIR"
                        .to_string(),
                ],
            });
        }
        return Ok((Vec::new(), 0, 0));
    }

    let mut errors = Vec::new();
    let mut resolved = Vec::with_capacity(problem.electric_bcs.len());
    let mut floating_electrode_count = 0u32;
    let mut pinned_components: BTreeSet<usize> = BTreeSet::new();
    let mut floating_charge_by_comp: BTreeMap<usize, (f64, f64)> = BTreeMap::new();

    let mat_to_comps = |m_idx: usize| -> Vec<usize> {
        components
            .iter()
            .enumerate()
            .filter_map(|(c_idx, comp)| comp.member_indices.contains(&m_idx).then_some(c_idx))
            .collect()
    };
    let all_piezo_comps: Vec<usize> = components
        .iter()
        .enumerate()
        .filter_map(|(c_idx, comp)| {
            comp.member_indices
                .iter()
                .any(|&m_idx| materials[m_idx].piezoelectric.is_some())
                .then_some(c_idx)
        })
        .collect();

    for (idx, bc) in problem.electric_bcs.iter().enumerate() {
        let label = format!("electric_bcs[{idx}]");
        let (raw_surface, explicit_owner, is_dirichlet_pin, is_floating, floating_q) = match bc {
            ElectricBoundaryConditionIR::DirichletPotential { surface, .. } => {
                (surface.as_str(), None, true, false, 0.0)
            }
            ElectricBoundaryConditionIR::Grounded { surface } => {
                (surface.as_str(), None, true, false, 0.0)
            }
            ElectricBoundaryConditionIR::OpenCircuit { surface } => {
                (surface.as_str(), None, false, false, 0.0)
            }
            ElectricBoundaryConditionIR::FloatingElectrode {
                surface,
                total_charge_c,
                ..
            } => (surface.as_str(), None, false, true, *total_charge_c),
            ElectricBoundaryConditionIR::IdtVoltageDrive {
                object_id, surface, ..
            } => (surface.as_str(), Some(object_id.as_str()), true, false, 0.0),
        };

        let (surface_owner, _) = match parse_mechanical_surface_spec(raw_surface) {
            Ok(parsed) => parsed,
            Err(err) => {
                errors.push(format!("{label}.surface: {err}"));
                continue;
            }
        };

        let owner_token = surface_owner.or(explicit_owner);
        let (canonical_oid, mat_id_opt, target_comps) = if let Some(owner_tok) = owner_token {
            match mat_aliases
                .iter()
                .position(|aliases| aliases.contains(owner_tok))
            {
                Some(m_idx) => {
                    if materials[m_idx].piezoelectric.is_none() {
                        errors.push(format!(
                            "unassigned_electric_bc_owner: {label} targets object '{}' which has no piezoelectric module",
                            materials[m_idx].object_id
                        ));
                        continue;
                    }
                    let oid = materials[m_idx].object_id.clone();
                    let mid = materials[m_idx].material_id;
                    (Some(oid), Some(mid), mat_to_comps(m_idx))
                }
                None => {
                    errors.push(format!(
                        "unassigned_electric_bc_owner: {label} references unknown object '{owner_tok}'"
                    ));
                    continue;
                }
            }
        } else {
            (None, None, all_piezo_comps.clone())
        };

        let clean_surface = if let Some((_, face_part)) = raw_surface.split_once(':') {
            face_part.trim().to_string()
        } else {
            raw_surface.trim().to_string()
        };

        if is_dirichlet_pin {
            for &c_idx in &target_comps {
                pinned_components.insert(c_idx);
            }
        }
        let electrode_index = if is_floating {
            let e_idx = floating_electrode_count;
            floating_electrode_count += 1;
            if target_comps.len() == 1 {
                let entry = floating_charge_by_comp
                    .entry(target_comps[0])
                    .or_insert((0.0, 0.0));
                entry.0 += floating_q;
                entry.1 += floating_q.abs();
            }
            Some(e_idx)
        } else {
            None
        };

        let mut normalized_bc = bc.clone();
        if let ElectricBoundaryConditionIR::IdtVoltageDrive {
            object_id,
            direction,
            ..
        } = &mut normalized_bc
        {
            if let Some(ref oid) = canonical_oid {
                *object_id = oid.clone();
            }
            let norm = norm3(*direction);
            if norm > 0.0 {
                *direction = [direction[0] / norm, direction[1] / norm, direction[2] / norm];
            }
        }

        resolved.push(ResolvedElectricBoundaryPlanIR {
            object_id: canonical_oid,
            material_id: mat_id_opt,
            surface: clean_surface,
            electrode_index,
            bc: normalized_bc,
        });
    }

    let mut unpinned_piezo_component_count = 0u32;
    for &c_idx in &all_piezo_comps {
        if pinned_components.contains(&c_idx) {
            continue;
        }
        unpinned_piezo_component_count += 1;
        let comp = &components[c_idx];
        let mut net_charge = 0.0_f64;
        let mut abs_scale = 0.0_f64;
        for (&m_idx, &vol) in &comp.material_volumes {
            if let Some(ref pz) = materials[m_idx].piezoelectric {
                let q_vol = pz.free_charge_density_c_per_m3 * vol;
                net_charge += q_vol;
                abs_scale += q_vol.abs();
            }
        }
        if let Some(&(q_float, q_float_abs)) = floating_charge_by_comp.get(&c_idx) {
            net_charge += q_float;
            abs_scale += q_float_abs;
        }
        let tol = 1e-12 * abs_scale + 1e-24;
        if net_charge.abs() > tol {
            errors.push(format!(
                "piezo_unpinned_component_charge_neutrality_violated: connected piezoelectric component {c_idx} has no Dirichlet/Grounded/IDT potential pin and non-zero net free charge {net_charge:.3e} C; add a grounded/Dirichlet electrode or restore charge neutrality"
            ));
        }
    }

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }
    Ok((resolved, floating_electrode_count, unpinned_piezo_component_count))
}

fn resolve_thermal_bath(problem: &ProblemIR) -> (Option<f64>, Option<u64>) {
    if !problem_has_elastic_thermal_bath(problem) {
        return (None, None);
    }
    for term in &problem.energy_terms {
        if let EnergyTermIR::ThermalNoise { temperature, seed } = term {
            return (Some(*temperature), *seed);
        }
    }
    (problem.temperature, None)
}

// ---------------------------------------------------------------------------
// Multi-Component Fredholm Rotational-Torque Contract (04 §4.1.2, 06 §1.6)
// ---------------------------------------------------------------------------

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm3(v: [f64; 3]) -> f64 {
    dot3(v, v).sqrt()
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = norm3(v);
    if n > 0.0 {
        [v[0] / n, v[1] / n, v[2] / n]
    } else {
        [0.0, 0.0, 1.0]
    }
}

struct MacrospinAnisotropy {
    ms: f64,
    ku1: f64,
    ku2: f64,
    u_axis: [f64; 3],
    kc1: f64,
    kc2: f64,
    kc3: f64,
    c1: [f64; 3],
    c2: [f64; 3],
    c3: [f64; 3],
}

impl MacrospinAnisotropy {
    fn from_material(
        material: &MaterialIR,
        delta_kc1_ms: f64,
        propagated_cubic_axes: Option<[[f64; 3]; 2]>,
    ) -> Self {
        let u_axis = normalize3(material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]));
        let (raw_c1, raw_c2) = match (
            material.cubic_anisotropy_axis1,
            material.cubic_anisotropy_axis2,
            propagated_cubic_axes,
        ) {
            (Some(a1), Some(a2), _) => (a1, a2),
            (Some(a1), None, _) => (a1, [0.0, 1.0, 0.0]),
            (None, Some(a2), _) => ([1.0, 0.0, 0.0], a2),
            (None, None, Some([e1, e2])) => (e1, e2),
            (None, None, None) => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        };
        let c1 = normalize3(raw_c1);
        let proj = dot3(raw_c2, c1);
        let c2 = normalize3([
            raw_c2[0] - proj * c1[0],
            raw_c2[1] - proj * c1[1],
            raw_c2[2] - proj * c1[2],
        ]);
        let c3 = normalize3(cross3(c1, c2));
        Self {
            ms: material.saturation_magnetisation,
            ku1: material.uniaxial_anisotropy.unwrap_or(0.0),
            ku2: material.uniaxial_anisotropy_k2.unwrap_or(0.0),
            u_axis,
            kc1: material.cubic_anisotropy_kc1.unwrap_or(0.0) + delta_kc1_ms,
            kc2: material.cubic_anisotropy_kc2.unwrap_or(0.0),
            kc3: material.cubic_anisotropy_kc3.unwrap_or(0.0),
            c1,
            c2,
            c3,
        }
    }

    fn energy_density(&self, m: [f64; 3]) -> f64 {
        let p = dot3(m, self.u_axis);
        let one_minus_p2 = 1.0 - p * p;
        let e_uni = self.ku1 * one_minus_p2 + self.ku2 * one_minus_p2 * one_minus_p2;

        let a1 = dot3(m, self.c1);
        let a2 = dot3(m, self.c2);
        let a3 = dot3(m, self.c3);
        let a1_2 = a1 * a1;
        let a2_2 = a2 * a2;
        let a3_2 = a3 * a3;
        let sigma = a1_2 * a2_2 + a2_2 * a3_2 + a3_2 * a1_2;
        let e_cub = self.kc1 * sigma
            + self.kc2 * a1_2 * a2_2 * a3_2
            + self.kc3 * sigma * sigma;
        e_uni + e_cub
    }

    /// `d e_ani / d m` [J/m^3].
    fn grad_m(&self, m: [f64; 3]) -> [f64; 3] {
        let p = dot3(m, self.u_axis);
        let uni_coeff = -(2.0 * self.ku1 * p + 4.0 * self.ku2 * p * (1.0 - p * p));
        let mut g = [
            uni_coeff * self.u_axis[0],
            uni_coeff * self.u_axis[1],
            uni_coeff * self.u_axis[2],
        ];
        if self.kc1 != 0.0 || self.kc2 != 0.0 || self.kc3 != 0.0 {
            let a1 = dot3(m, self.c1);
            let a2 = dot3(m, self.c2);
            let a3 = dot3(m, self.c3);
            let sigma = a1 * a1 * a2 * a2 + a2 * a2 * a3 * a3 + a3 * a3 * a1 * a1;
            let k1_eff = self.kc1 + 2.0 * self.kc3 * sigma;
            let d1 = 2.0 * k1_eff * a1 * (a2 * a2 + a3 * a3) + 2.0 * self.kc2 * a1 * a2 * a2 * a3 * a3;
            let d2 = 2.0 * k1_eff * a2 * (a1 * a1 + a3 * a3) + 2.0 * self.kc2 * a2 * a1 * a1 * a3 * a3;
            let d3 = 2.0 * k1_eff * a3 * (a1 * a1 + a2 * a2) + 2.0 * self.kc2 * a3 * a1 * a1 * a2 * a2;
            for i in 0..3 {
                g[i] += d1 * self.c1[i] + d2 * self.c2[i] + d3 * self.c3[i];
            }
        }
        g
    }

    /// Exact analytical Euclidean Hessian `H_m = d^2 e_ani / (d m d m^T)` [J/m^3].
    fn hess_m(&self, m: [f64; 3]) -> Mat3 {
        let p = dot3(m, self.u_axis);
        let uni_d2 = -2.0 * self.ku1 - 4.0 * self.ku2 * (1.0 - 3.0 * p * p);
        let mut hm = [[0.0_f64; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                hm[i][j] = uni_d2 * self.u_axis[i] * self.u_axis[j];
            }
        }
        if self.kc1 != 0.0 || self.kc2 != 0.0 || self.kc3 != 0.0 {
            let a = [dot3(m, self.c1), dot3(m, self.c2), dot3(m, self.c3)];
            let a2 = [a[0] * a[0], a[1] * a[1], a[2] * a[2]];
            let sigma = a2[0] * a2[1] + a2[1] * a2[2] + a2[2] * a2[0];
            let s = [
                2.0 * a[0] * (a2[1] + a2[2]),
                2.0 * a[1] * (a2[0] + a2[2]),
                2.0 * a[2] * (a2[0] + a2[1]),
            ];
            let k1_eff = self.kc1 + 2.0 * self.kc3 * sigma;
            let mut h_cryst = [[0.0_f64; 3]; 3];
            for i in 0..3 {
                let other_sum = match i {
                    0 => a2[1] + a2[2],
                    1 => a2[0] + a2[2],
                    _ => a2[0] + a2[1],
                };
                let other_prod = match i {
                    0 => a2[1] * a2[2],
                    1 => a2[0] * a2[2],
                    _ => a2[0] * a2[1],
                };
                h_cryst[i][i] = k1_eff * (2.0 * other_sum)
                    + 2.0 * self.kc3 * s[i] * s[i]
                    + self.kc2 * (2.0 * other_prod);
                for j in (i + 1)..3 {
                    let k = 3 - i - j;
                    let sig_ij = 4.0 * a[i] * a[j];
                    let p_ij = 4.0 * a[i] * a[j] * a2[k];
                    let val = k1_eff * sig_ij + 2.0 * self.kc3 * s[i] * s[j] + self.kc2 * p_ij;
                    h_cryst[i][j] = val;
                    h_cryst[j][i] = val;
                }
            }
            let c_axes = [self.c1, self.c2, self.c3];
            for p_idx in 0..3 {
                for q_idx in 0..3 {
                    let coeff = h_cryst[p_idx][q_idx];
                    if coeff == 0.0 {
                        continue;
                    }
                    for i in 0..3 {
                        for j in 0..3 {
                            hm[i][j] += coeff * c_axes[p_idx][i] * c_axes[q_idx][j];
                        }
                    }
                }
            }
        }
        hm
    }

    /// Torque density on the lattice `tau_ani = -d e_ani / d omega = +(m x (d e_ani / d m))`.
    fn lattice_torque_density(&self, m: [f64; 3]) -> [f64; 3] {
        let g = self.grad_m(m);
        cross3(m, g)
    }

    /// Exact analytical 3x3 rotational Hessian `H_rot,2 = d^2 e_ani(R(-omega) m) / (d omega d omega^T)`
    /// at `omega = 0`:
    /// `H_rot = -[m]_x H_m [m]_x + 1/2 (g m^T + m g^T) - (g . m) I_3`.
    fn rotational_hessian(&self, m: [f64; 3]) -> Mat3 {
        let g = self.grad_m(m);
        let hm = self.hess_m(m);
        let mx = [
            [0.0, -m[2], m[1]],
            [m[2], 0.0, -m[0]],
            [-m[1], m[0], 0.0],
        ];
        let mut tmp = [[0.0_f64; 3]; 3];
        for a in 0..3 {
            for b in 0..3 {
                tmp[a][b] = hm[a][0] * mx[0][b] + hm[a][1] * mx[1][b] + hm[a][2] * mx[2][b];
            }
        }
        let gm = dot3(g, m);
        let mut hess = [[0.0_f64; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                let quad = -(mx[i][0] * tmp[0][j] + mx[i][1] * tmp[1][j] + mx[i][2] * tmp[2][j]);
                let geom = 0.5 * (g[i] * m[j] + m[i] * g[j]) - if i == j { gm } else { 0.0 };
                hess[i][j] = quad + geom;
            }
        }
        // Explicitly symmetrize to eliminate floating-point asymmetry.
        for i in 0..3 {
            for j in (i + 1)..3 {
                let avg = 0.5 * (hess[i][j] + hess[j][i]);
                hess[i][j] = avg;
                hess[j][i] = avg;
            }
        }
        hess
    }

    /// Exact thin-film Nanson shape-rotation torque density on the lattice:
    /// `tau_shape = -d e_shape / d theta = +mu0 * Ms^2 * (m . n0) * (m x n0)` [J/m^3].
    fn shape_torque_density(ms: f64, m: [f64; 3], n0: [f64; 3]) -> [f64; 3] {
        let mu0_ms2 = MU0_SI * ms * ms;
        let mn = dot3(m, n0);
        let mxn = cross3(m, n0);
        [
            mu0_ms2 * mn * mxn[0],
            mu0_ms2 * mn * mxn[1],
            mu0_ms2 * mn * mxn[2],
        ]
    }

    /// Exact analytical 3x3 rotational Hessian of the Nanson shape-rotation energy
    /// `e_shape^def(m, s)` under rigid-body rotation `s = -[n0]_x theta`:
    /// `H_rot^shape = [n0]_x^T K_ss^shape(m) [n0]_x = mu0 * Ms^2 * ((m x n0)(m x n0)^T - (m . n0)^2 (I_3 - n0 n0^T))` [J/m^3].
    fn shape_rotational_hessian(ms: f64, m: [f64; 3], n0: [f64; 3]) -> Mat3 {
        let mu0_ms2 = MU0_SI * ms * ms;
        let mn = dot3(m, n0);
        let mn2 = mn * mn;
        let mxn = cross3(m, n0);
        let mut hess = [[0.0_f64; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                let p_perp_ij = (if i == j { 1.0 } else { 0.0 }) - n0[i] * n0[j];
                hess[i][j] = mu0_ms2 * (mxn[i] * mxn[j] - mn2 * p_perp_ij);
            }
        }
        for i in 0..3 {
            for j in (i + 1)..3 {
                let avg = 0.5 * (hess[i][j] + hess[j][i]);
                hess[i][j] = avg;
                hess[j][i] = avg;
            }
        }
        hess
    }

    /// Relax macrospin `m` on `S^2` to local equilibrium under
    /// `e_ani(m) + e_shape(m) - Ms m . B_ext`.
    fn relax_macrospin(
        &self,
        m0: [f64; 3],
        b_ext: [f64; 3],
        shape_normal: Option<[f64; 3]>,
    ) -> [f64; 3] {
        let mut m = normalize3(m0);
        let mu0_ms2 = MU0_SI * self.ms * self.ms;
        let energy = |dir: [f64; 3]| {
            let e_shape = shape_normal.map_or(0.0, |n0| {
                let mn = dot3(dir, n0);
                0.5 * mu0_ms2 * mn * mn
            });
            self.energy_density(dir) + e_shape - self.ms * dot3(dir, b_ext)
        };
        let shape_scale = if shape_normal.is_some() {
            0.5 * mu0_ms2
        } else {
            0.0
        };
        let scale = (self.ku1.abs()
            + self.ku2.abs()
            + self.kc1.abs()
            + self.kc2.abs()
            + self.kc3.abs()
            + shape_scale)
            .max(self.ms * norm3(b_ext))
            .max(1.0);
        let mut step = 0.25 / scale;
        for _ in 0..600 {
            let mut grad = self.grad_m(m);
            if let Some(n0) = shape_normal {
                let mn = dot3(m, n0);
                for i in 0..3 {
                    grad[i] += mu0_ms2 * mn * n0[i];
                }
            }
            for i in 0..3 {
                grad[i] -= self.ms * b_ext[i];
            }
            // Tangent gradient on S^2: g_t = grad - (grad . m) m
            let gm = dot3(grad, m);
            let gt = [grad[0] - gm * m[0], grad[1] - gm * m[1], grad[2] - gm * m[2]];
            let gn = norm3(gt);
            if gn <= 1e-12 * scale {
                break;
            }
            let e_cur = energy(m);
            let mut accepted = false;
            for _ in 0..16 {
                let cand = normalize3([
                    m[0] - step * gt[0],
                    m[1] - step * gt[1],
                    m[2] - step * gt[2],
                ]);
                if energy(cand) <= e_cur {
                    m = cand;
                    step = (step * 1.1).min(2.0 / scale);
                    accepted = true;
                    break;
                }
                step *= 0.5;
            }
            if !accepted {
                break;
            }
        }
        m
    }
}

fn problem_zeeman_b_tesla(problem: &ProblemIR) -> [f64; 3] {
    let mut b = [0.0_f64; 3];
    for term in &problem.energy_terms {
        if let EnergyTermIR::Zeeman { b: term_b } = term {
            b[0] += term_b[0];
            b[1] += term_b[1];
            b[2] += term_b[2];
        }
    }
    b
}

fn sym_eigen_nxn(mut a: Vec<Vec<f64>>) -> (Vec<f64>, Vec<Vec<f64>>) {
    let n = a.len();
    if n == 0 {
        return (Vec::new(), Vec::new());
    }
    let mut v = vec![vec![0.0_f64; n]; n];
    for i in 0..n {
        v[i][i] = 1.0;
        for j in (i + 1)..n {
            let avg = 0.5 * (a[i][j] + a[j][i]);
            a[i][j] = avg;
            a[j][i] = avg;
        }
    }
    let mut frob_sq = 0.0_f64;
    for row in &a {
        for &val in row {
            frob_sq += val * val;
        }
    }
    let frob = frob_sq.sqrt();
    if frob > 0.0 {
        let eps = 1e-15 * frob;
        for _ in 0..120 {
            let mut max_off = 0.0_f64;
            for p in 0..n {
                for q in (p + 1)..n {
                    let apq = a[p][q];
                    let abs_apq = apq.abs();
                    if abs_apq > max_off {
                        max_off = abs_apq;
                    }
                    if abs_apq <= eps {
                        continue;
                    }
                    let tau = (a[q][q] - a[p][p]) / (2.0 * apq);
                    let t = if tau >= 0.0 {
                        1.0 / (tau + (1.0 + tau * tau).sqrt())
                    } else {
                        -1.0 / (-tau + (1.0 + tau * tau).sqrt())
                    };
                    let c = 1.0 / (1.0 + t * t).sqrt();
                    let s = t * c;
                    a[p][p] -= t * apq;
                    a[q][q] += t * apq;
                    a[p][q] = 0.0;
                    a[q][p] = 0.0;
                    for k in 0..n {
                        if k != p && k != q {
                            let akp = a[k][p];
                            let akq = a[k][q];
                            let vkp = c * akp - s * akq;
                            let vkq = s * akp + c * akq;
                            a[k][p] = vkp;
                            a[p][k] = vkp;
                            a[k][q] = vkq;
                            a[q][k] = vkq;
                        }
                        let v_kp = v[k][p];
                        let v_kq = v[k][q];
                        v[k][p] = c * v_kp - s * v_kq;
                        v[k][q] = s * v_kp + c * v_kq;
                    }
                }
            }
            if max_off <= eps {
                break;
            }
        }
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| a[i][i].total_cmp(&a[j][j]));
    let eigs: Vec<f64> = order.iter().map(|&i| a[i][i]).collect();
    let mut sorted_v = vec![vec![0.0_f64; n]; n];
    for (col_new, &col_old) in order.iter().enumerate() {
        for row in 0..n {
            sorted_v[row][col_new] = v[row][col_old];
        }
    }
    (eigs, sorted_v)
}

fn orthonormal_tangent_pair(normal: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let n = normalize3(normal);
    let helper = if n[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let e1 = normalize3(cross3(n, helper));
    let e2 = normalize3(cross3(n, e1));
    (e1, e2)
}

const CARDINAL_NORMALS: [[f64; 3]; 6] = [
    [-1.0, 0.0, 0.0],
    [1.0, 0.0, 0.0],
    [0.0, -1.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, -1.0],
    [0.0, 0.0, 1.0],
];

struct MechanicalComponentInfo {
    /// Per-material volume [m^3] belonging to this geometric connected component.
    material_volumes: BTreeMap<usize, f64>,
    /// Volume centroid [m].
    centroid: [f64; 3],
    /// World bounding box `(min, max)` [m].
    bbox: ([f64; 3], [f64; 3]),
    /// Material indices present in this component.
    member_indices: Vec<usize>,
}

struct SharedContactPoint {
    comp_a: usize,
    comp_b: usize,
    point: [f64; 3],
}

/// One concrete exposed exterior boundary face (FDM voxel face or FEM exterior facet).
struct ExposedBoundaryFace {
    comp_idx: usize,
    mat_idx: usize,
    normal: [f64; 3],
    area: f64,
    centroid: [f64; 3],
    /// Cardinal face match mask `[x-, x+, y-, y+, z-, z+]` for object-scoped selector.
    object_face_mask: [bool; 6],
    /// Cardinal face match mask `[x-, x+, y-, y+, z-, z+]` for global (unscoped) selector.
    global_face_mask: [bool; 6],
    /// Quantized vertex keys for shared-node Dirichlet conflict detection.
    vertex_keys: Vec<[i64; 3]>,
}

/// Admit the uniaxial CFS time-domain realization at concrete FEM boundary facets.
fn resolve_fem_bc_surfaces(
    boundary_conditions: &[MechanicalBoundaryConditionIR],
    matched: &[Vec<usize>],
    facets: &[ExposedBoundaryFace],
    aliases: &[BTreeSet<String>],
    material_ids: &[&str],
) -> Result<Vec<MechanicalBoundaryConditionIR>, PlanError> {
    let fail = |reason: &str| PlanError { reasons: vec![reason.to_owned()] };
    let canonicalize = |raw: &mut String| -> Result<Option<usize>, PlanError> {
        let Some((owner, selector)) = raw.split_once(':') else { return Ok(None) };
        let mut owners = aliases.iter().enumerate().filter(|(_, names)| names.contains(owner.trim()));
        let index = owners.next().map(|(i, _)| i)
            .filter(|_| owners.next().is_none())
            .ok_or_else(|| fail(&format!("unassigned_mechanical_bc_owner: '{owner}' has no unique material")))?;
        *raw = format!("{}:{}", material_ids[index], selector.trim());
        Ok(Some(index))
    };
    let mut bcs = boundary_conditions.to_vec();
    let mut vertex_profiles = BTreeMap::new();
    let mut planes: BTreeMap<(usize, usize), (f64, f64)> = BTreeMap::new();
    for (bc_index, bc) in bcs.iter_mut().enumerate() {
        let (faces, width, reflection, frequency) = match bc {
            MechanicalBoundaryConditionIR::AdeCfsPml { faces, width_m, target_reflection, f0_hz } =>
                (faces, *width_m, *target_reflection, *f0_hz),
            MechanicalBoundaryConditionIR::TractionFree { surface }
            | MechanicalBoundaryConditionIR::Clamped { surface }
            | MechanicalBoundaryConditionIR::PrescribedDisplacement { surface, .. }
            | MechanicalBoundaryConditionIR::PrescribedTraction { surface, .. }
            | MechanicalBoundaryConditionIR::RollerSymmetry { surface }
            | MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface } => {
                canonicalize(surface)?;
                continue;
            }
            MechanicalBoundaryConditionIR::Periodic { .. } => continue,
        };
        for raw in faces {
            let owner = canonicalize(raw)?;
            let (_, selector) = parse_mechanical_surface_spec(raw).map_err(|why| fail(&why))?;
            let mut found = [false; 6];
            for &idx in &matched[bc_index] {
                let facet = &facets[idx];
                if owner.is_some_and(|index| index != facet.mat_idx) { continue; }
                let mask = if owner.is_some() { facet.object_face_mask } else { facet.global_face_mask };
                if selector.all_exterior && !mask.iter().any(|&v| v) {
                    return Err(fail("fem_ade_cfs_pml_requires_cartesian_face: exterior includes a non-Cartesian facet"));
                }
                for side in 0..6 {
                    if !(mask[side] && selector.faces[side]) { continue; }
                    found[side] = true;
                    for vertex in &facet.vertex_keys {
                        let profile = (side, width, reflection, frequency);
                        if vertex_profiles.insert((facet.mat_idx, *vertex), profile)
                            .is_some_and(|other| other != profile) {
                            return Err(fail("fem_ade_cfs_pml_overlapping_stretches: different profiles share a material boundary vertex"));
                        }
                    }
                    let coordinate = facet.centroid[side / 2];
                    if let Some(&(other, other_width)) = planes.get(&(facet.mat_idx, side ^ 1)) {
                        let distance = (coordinate - other).abs();
                        if width + other_width > distance * (1.0 + 16.0 * f64::EPSILON) {
                            return Err(fail("fem_ade_cfs_pml_overlapping_stretches: opposite layer widths overlap"));
                        }
                    }
                    planes.insert((facet.mat_idx, side), (coordinate, width));
                }
            }
            if !selector.all_exterior && (0..6).any(|s| selector.faces[s] && !found[s]) {
                return Err(fail("fem_ade_cfs_pml_invalid_layer: selected Cartesian face has no exposed facets"));
            }
        }
    }
    Ok(bcs)
}

struct FemMechanicalBoundaryFacet {
    comp_idx: usize,
    mat_idx: usize,
    face_nodes: Vec<u32>,
    qverts: Vec<[i64; 3]>,
    normal: [f64; 3],
    area: f64,
    centroid: [f64; 3],
}

struct ResolvedConcreteMechanicalBcs {
    /// For each entry in `problem.mechanical_bcs`, the matched exposed face indices.
    matched_faces_by_bc: Vec<Vec<usize>>,
    /// Unit lattice vectors from validated `Periodic` BCs + `problem.pbc`.
    periodic_axis_vecs: Vec<[f64; 3]>,
}

fn push_unique_axis_vec(axes: &mut Vec<[f64; 3]>, dir: [f64; 3]) {
    let unit = normalize3(dir);
    if !axes.iter().any(|existing| dot3(*existing, unit).abs() > 1.0 - 1e-6) {
        axes.push(unit);
    }
}

/// Strictly resolve FDM `MechanicalBoundaryConditionIR::Periodic` entries against `mech_grid`
/// and merge validated periodic axes with `problem.pbc`.
fn resolve_fdm_periodic_bcs(
    problem: &ProblemIR,
    dims: [usize; 3],
    material_id_mask: &[u16],
    pbc_periodic: [bool; 3],
) -> Result<([bool; 3], Vec<[f64; 3]>), PlanError> {
    let [nx, ny, nz] = dims;
    let axis_names = ["x", "y", "z"];
    let mut bc_axes = [false; 3];
    let mut seen_pair_ids: BTreeSet<String> = BTreeSet::new();
    let mut errors = Vec::new();

    for (index, bc) in problem.mechanical_bcs.iter().enumerate() {
        let MechanicalBoundaryConditionIR::Periodic { pair_id } = bc else {
            continue;
        };
        let pid = pair_id.trim();
        if !seen_pair_ids.insert(pid.to_string()) {
            errors.push(format!(
                "duplicate_mechanical_periodic_pair: mechanical_bcs[{index}] duplicates periodic pair_id '{pid}'"
            ));
            continue;
        }
        let axis = match parse_canonical_fdm_periodic_axis(pid) {
            Ok(a) => a,
            Err(err) => {
                errors.push(format!("mechanical_bcs[{index}]: {err}"));
                continue;
            }
        };
        if bc_axes[axis] {
            errors.push(format!(
                "duplicate_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') targets axis '{}' which already has a periodic mechanical BC",
                axis_names[axis]
            ));
            continue;
        }
        if dims[axis] < 2 {
            errors.push(format!(
                "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') along axis '{}' requires >= 2 cells so opposite faces are distinct (got {})",
                axis_names[axis], dims[axis]
            ));
            continue;
        }

        // Verify both opposite slices along `axis` have non-empty active mechanical support
        // with an exact 1-to-1 matching transverse active footprint (equal face count & area).
        let mut active_minus = 0usize;
        let mut active_plus = 0usize;
        let mut mismatches = 0usize;
        match axis {
            0 => {
                for iz in 0..nz {
                    for iy in 0..ny {
                        let a0 = material_id_mask[(iz * ny + iy) * nx] > 0;
                        let a1 = material_id_mask[(iz * ny + iy) * nx + (nx - 1)] > 0;
                        active_minus += usize::from(a0);
                        active_plus += usize::from(a1);
                        if a0 != a1 {
                            mismatches += 1;
                        }
                    }
                }
            }
            1 => {
                for iz in 0..nz {
                    for ix in 0..nx {
                        let a0 = material_id_mask[(iz * ny) * nx + ix] > 0;
                        let a1 = material_id_mask[(iz * ny + (ny - 1)) * nx + ix] > 0;
                        active_minus += usize::from(a0);
                        active_plus += usize::from(a1);
                        if a0 != a1 {
                            mismatches += 1;
                        }
                    }
                }
            }
            _ => {
                for iy in 0..ny {
                    for ix in 0..nx {
                        let a0 = material_id_mask[iy * nx + ix] > 0;
                        let a1 = material_id_mask[((nz - 1) * ny + iy) * nx + ix] > 0;
                        active_minus += usize::from(a0);
                        active_plus += usize::from(a1);
                        if a0 != a1 {
                            mismatches += 1;
                        }
                    }
                }
            }
        }
        if active_minus == 0 || active_plus == 0 {
            errors.push(format!(
                "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') has empty opposite boundary support along '{}' (minus_faces={active_minus}, plus_faces={active_plus})",
                axis_names[axis]
            ));
            continue;
        }
        if mismatches > 0 {
            errors.push(format!(
                "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') has mismatched opposite boundary geometry along '{}' ({mismatches} unmatched transverse face pairs; minus_faces={active_minus}, plus_faces={active_plus})",
                axis_names[axis]
            ));
            continue;
        }
        bc_axes[axis] = true;
    }

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let mech_periodic = [
        pbc_periodic[0] || bc_axes[0],
        pbc_periodic[1] || bc_axes[1],
        pbc_periodic[2] || bc_axes[2],
    ];
    let mut periodic_axis_vecs = Vec::new();
    if mech_periodic[0] {
        push_unique_axis_vec(&mut periodic_axis_vecs, [1.0, 0.0, 0.0]);
    }
    if mech_periodic[1] {
        push_unique_axis_vec(&mut periodic_axis_vecs, [0.0, 1.0, 0.0]);
    }
    if mech_periodic[2] {
        push_unique_axis_vec(&mut periodic_axis_vecs, [0.0, 0.0, 1.0]);
    }
    Ok((mech_periodic, periodic_axis_vecs))
}

/// Build the concrete list of exposed exterior voxel faces on `mech_grid`.
fn build_fdm_exposed_faces(
    dims: [usize; 3],
    mech_origin_m: [f64; 3],
    cell_size: [f64; 3],
    mech_periodic: [bool; 3],
    material_id_mask: &[u16],
    cell_to_comp: &[usize],
    num_materials: usize,
) -> Vec<ExposedBoundaryFace> {
    let [nx, ny, nz] = dims;
    let [dx, dy, dz] = cell_size;
    let mut faces = Vec::new();

    // Compute per-object active-cell extremal planes so owner-scoped cardinal BCs
    // match FEM extremal plane semantics and `validate_virieux_3d_topology` 1:1.
    let mut obj_cell_min = vec![[usize::MAX; 3]; num_materials];
    let mut obj_cell_max = vec![[0usize; 3]; num_materials];
    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let mat_id = material_id_mask[(iz * ny + iy) * nx + ix];
                if mat_id > 0 {
                    let m = (mat_id - 1) as usize;
                    if m < num_materials {
                        obj_cell_min[m][0] = obj_cell_min[m][0].min(ix);
                        obj_cell_min[m][1] = obj_cell_min[m][1].min(iy);
                        obj_cell_min[m][2] = obj_cell_min[m][2].min(iz);
                        obj_cell_max[m][0] = obj_cell_max[m][0].max(ix);
                        obj_cell_max[m][1] = obj_cell_max[m][1].max(iy);
                        obj_cell_max[m][2] = obj_cell_max[m][2].max(iz);
                    }
                }
            }
        }
    }

    let is_active_cell = |ix: isize, iy: isize, iz: isize| -> bool {
        let resolve = |c: isize, n: usize, per: bool| -> Option<usize> {
            if c >= 0 && (c as usize) < n {
                Some(c as usize)
            } else if per && n > 0 {
                Some(c.rem_euclid(n as isize) as usize)
            } else {
                None
            }
        };
        let (Some(x), Some(y), Some(z)) = (
            resolve(ix, nx, mech_periodic[0]),
            resolve(iy, ny, mech_periodic[1]),
            resolve(iz, nz, mech_periodic[2]),
        ) else {
            return false;
        };
        material_id_mask[(z * ny + y) * nx + x] > 0
    };

    let wrap_vertex = |v: usize, n: usize, per: bool| -> i64 {
        if per && n > 0 {
            (v % n) as i64
        } else {
            v as i64
        }
    };

    for iz in 0..nz {
        let z0 = mech_origin_m[2] + (iz as f64) * dz;
        let zc = z0 + 0.5 * dz;
        for iy in 0..ny {
            let y0 = mech_origin_m[1] + (iy as f64) * dy;
            let yc = y0 + 0.5 * dy;
            for ix in 0..nx {
                let flat = (iz * ny + iy) * nx + ix;
                let mat_id = material_id_mask[flat];
                if mat_id == 0 {
                    continue;
                }
                let mat_idx = (mat_id - 1) as usize;
                let comp_idx = cell_to_comp[flat];
                let x0 = mech_origin_m[0] + (ix as f64) * dx;
                let xc = x0 + 0.5 * dx;

                let x_i = ix as isize;
                let y_i = iy as isize;
                let z_i = iz as isize;
                let candidates: [(usize, bool, bool, f64, [f64; 3], [(usize, usize, usize); 4]); 6] = [
                    (
                        0,
                        !is_active_cell(x_i - 1, y_i, z_i),
                        !mech_periodic[0] && ix == 0,
                        dy * dz,
                        [x0, yc, zc],
                        [(ix, iy, iz), (ix, iy + 1, iz), (ix, iy, iz + 1), (ix, iy + 1, iz + 1)],
                    ),
                    (
                        1,
                        !is_active_cell(x_i + 1, y_i, z_i),
                        !mech_periodic[0] && ix + 1 == nx,
                        dy * dz,
                        [x0 + dx, yc, zc],
                        [
                            (ix + 1, iy, iz),
                            (ix + 1, iy + 1, iz),
                            (ix + 1, iy, iz + 1),
                            (ix + 1, iy + 1, iz + 1),
                        ],
                    ),
                    (
                        2,
                        !is_active_cell(x_i, y_i - 1, z_i),
                        !mech_periodic[1] && iy == 0,
                        dx * dz,
                        [xc, y0, zc],
                        [(ix, iy, iz), (ix + 1, iy, iz), (ix, iy, iz + 1), (ix + 1, iy, iz + 1)],
                    ),
                    (
                        3,
                        !is_active_cell(x_i, y_i + 1, z_i),
                        !mech_periodic[1] && iy + 1 == ny,
                        dx * dz,
                        [xc, y0 + dy, zc],
                        [
                            (ix, iy + 1, iz),
                            (ix + 1, iy + 1, iz),
                            (ix, iy + 1, iz + 1),
                            (ix + 1, iy + 1, iz + 1),
                        ],
                    ),
                    (
                        4,
                        !is_active_cell(x_i, y_i, z_i - 1),
                        !mech_periodic[2] && iz == 0,
                        dx * dy,
                        [xc, yc, z0],
                        [(ix, iy, iz), (ix + 1, iy, iz), (ix, iy + 1, iz), (ix + 1, iy + 1, iz)],
                    ),
                    (
                        5,
                        !is_active_cell(x_i, y_i, z_i + 1),
                        !mech_periodic[2] && iz + 1 == nz,
                        dx * dy,
                        [xc, yc, z0 + dz],
                        [
                            (ix, iy, iz + 1),
                            (ix + 1, iy, iz + 1),
                            (ix, iy + 1, iz + 1),
                            (ix + 1, iy + 1, iz + 1),
                        ],
                    ),
                ];

                let on_object_by_face = if mat_idx < num_materials {
                    [
                        !mech_periodic[0] && ix == obj_cell_min[mat_idx][0],
                        !mech_periodic[0] && ix == obj_cell_max[mat_idx][0],
                        !mech_periodic[1] && iy == obj_cell_min[mat_idx][1],
                        !mech_periodic[1] && iy == obj_cell_max[mat_idx][1],
                        !mech_periodic[2] && iz == obj_cell_min[mat_idx][2],
                        !mech_periodic[2] && iz == obj_cell_max[mat_idx][2],
                    ]
                } else {
                    [false; 6]
                };

                for (f, exposed, on_global, area, centroid, corners) in candidates {
                    if !exposed {
                        continue;
                    }
                    let mut object_face_mask = [false; 6];
                    object_face_mask[f] = on_object_by_face[f];
                    let mut global_face_mask = [false; 6];
                    global_face_mask[f] = on_global;
                    let vertex_keys = corners
                        .iter()
                        .map(|&(vx, vy, vz)| {
                            [
                                wrap_vertex(vx, nx, mech_periodic[0]),
                                wrap_vertex(vy, ny, mech_periodic[1]),
                                wrap_vertex(vz, nz, mech_periodic[2]),
                            ]
                        })
                        .collect();
                    faces.push(ExposedBoundaryFace {
                        comp_idx,
                        mat_idx,
                        normal: CARDINAL_NORMALS[f],
                        area,
                        centroid,
                        object_face_mask,
                        global_face_mask,
                        vertex_keys,
                    });
                }
            }
        }
    }
    faces
}

struct ResolvedFemPeriodicSeam {
    seam_face_keys: BTreeSet<Vec<[i64; 3]>>,
    periodic_axis_vecs: Vec<[f64; 3]>,
    canonical_vertex_map: BTreeMap<[i64; 3], [i64; 3]>,
}

fn uf_find_qvert(parent: &mut BTreeMap<[i64; 3], [i64; 3]>, k: [i64; 3]) -> [i64; 3] {
    let mut cur = k;
    while let Some(&p) = parent.get(&cur) {
        if p == cur {
            break;
        }
        cur = p;
    }
    let root = cur;
    let mut c = k;
    while let Some(&p) = parent.get(&c) {
        if p == root {
            break;
        }
        parent.insert(c, root);
        c = p;
    }
    root
}

fn uf_union_qvert(parent: &mut BTreeMap<[i64; 3], [i64; 3]>, a: [i64; 3], b: [i64; 3]) {
    parent.entry(a).or_insert(a);
    parent.entry(b).or_insert(b);
    let ra = uf_find_qvert(parent, a);
    let rb = uf_find_qvert(parent, b);
    if ra != rb {
        if ra < rb {
            parent.insert(rb, ra);
        } else {
            parent.insert(ra, rb);
        }
    }
}

/// Strictly validate FEM `MechanicalBoundaryConditionIR::Periodic` pairs against
/// `mesh.periodic_boundary_pairs`, `mesh.periodic_node_pairs`, and mechanical exterior facets,
/// and also collect periodic seam exclusions and vertex equivalences for implicit `problem.pbc` axes.
fn resolve_fem_periodic_bcs(
    problem: &ProblemIR,
    mesh: &MeshIR,
    boundary_facets: &[FemMechanicalBoundaryFacet],
    face_tol: f64,
    coord_tol: f64,
) -> Result<ResolvedFemPeriodicSeam, PlanError> {
    let quantize_coord = |p: [f64; 3]| -> [i64; 3] {
        [
            (p[0] / coord_tol).round() as i64,
            (p[1] / coord_tol).round() as i64,
            (p[2] / coord_tol).round() as i64,
        ]
    };
    let pbc_periodic = problem.pbc.as_ref().map_or([false; 3], |pbc| {
        [
            matches!(pbc.axes[0], AxisBoundary::Periodic),
            matches!(pbc.axes[1], AxisBoundary::Periodic),
            matches!(pbc.axes[2], AxisBoundary::Periodic),
        ]
    });
    let mut periodic_axis_vecs = Vec::new();
    if pbc_periodic[0] {
        push_unique_axis_vec(&mut periodic_axis_vecs, [1.0, 0.0, 0.0]);
    }
    if pbc_periodic[1] {
        push_unique_axis_vec(&mut periodic_axis_vecs, [0.0, 1.0, 0.0]);
    }
    if pbc_periodic[2] {
        push_unique_axis_vec(&mut periodic_axis_vecs, [0.0, 0.0, 1.0]);
    }

    let mech_boundary_nodes: BTreeSet<u32> = boundary_facets
        .iter()
        .flat_map(|f| f.face_nodes.iter().copied())
        .collect();
    let mut seen_pair_ids: BTreeSet<String> = BTreeSet::new();
    let mut periodic_seam_face_keys: BTreeSet<Vec<[i64; 3]>> = BTreeSet::new();
    let mut uf_parent: BTreeMap<[i64; 3], [i64; 3]> = BTreeMap::new();
    let mut errors = Vec::new();

    for (index, bc) in problem.mechanical_bcs.iter().enumerate() {
        let MechanicalBoundaryConditionIR::Periodic { pair_id } = bc else {
            continue;
        };
        let pid = pair_id.trim();
        if pid.is_empty() {
            errors.push(format!(
                "unassigned_mechanical_periodic_pair: mechanical_bcs[{index}].pair_id must not be empty"
            ));
            continue;
        }
        if !seen_pair_ids.insert(pid.to_string()) {
            errors.push(format!(
                "duplicate_mechanical_periodic_pair: mechanical_bcs[{index}] duplicates periodic pair_id '{pid}'"
            ));
            continue;
        }
        let matching_pairs: Vec<&fullmag_ir::MeshPeriodicBoundaryPairIR> = mesh
            .periodic_boundary_pairs
            .iter()
            .filter(|pair| pair.pair_id == pid)
            .collect();
        if matching_pairs.is_empty() {
            errors.push(format!(
                "unassigned_mechanical_periodic_pair: mechanical_bcs[{index}] references periodic pair_id '{pid}' which is not defined in mesh.periodic_boundary_pairs"
            ));
            continue;
        }

        let mut translation_opt: Option<[f64; 3]> = None;
        let mut pair_tol = face_tol;
        let mut translation_err = false;
        for pair in &matching_pairs {
            let Some(t) = pair.translation else {
                errors.push(format!(
                    "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') periodic boundary pair is missing a finite lattice translation vector"
                ));
                translation_err = true;
                break;
            };
            if !t.iter().all(|v| v.is_finite()) || norm3(t) <= 1e-18 {
                errors.push(format!(
                    "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') periodic translation {:?} must be finite and non-zero",
                    t
                ));
                translation_err = true;
                break;
            }
            if let Some(tol) = pair.tolerance {
                if tol.is_finite() && tol > 0.0 {
                    pair_tol = pair_tol.max(tol);
                }
            }
            if let Some(prev) = translation_opt {
                let diff = [t[0] - prev[0], t[1] - prev[1], t[2] - prev[2]];
                if norm3(diff) > pair_tol {
                    errors.push(format!(
                        "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') has inconsistent periodic_boundary_pairs translations {:?} vs {:?}",
                        prev, t
                    ));
                    translation_err = true;
                    break;
                }
            } else {
                translation_opt = Some(t);
            }
        }
        if translation_err {
            continue;
        }
        let translation = translation_opt.expect("non-empty matching_pairs checked above");

        let mut node_map: BTreeMap<u32, u32> = BTreeMap::new();
        let mut src_nodes: BTreeSet<u32> = BTreeSet::new();
        let mut dst_nodes: BTreeSet<u32> = BTreeSet::new();
        let mut pair_bad = false;
        for np in mesh
            .periodic_node_pairs
            .iter()
            .filter(|np| np.pair_id == pid)
        {
            let a = np.node_a;
            let b = np.node_b;
            if (a as usize) >= mesh.nodes.len() || (b as usize) >= mesh.nodes.len() || a == b {
                errors.push(format!(
                    "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') has invalid periodic node pair ({a}, {b})"
                ));
                pair_bad = true;
                break;
            }
            let a_mech = mech_boundary_nodes.contains(&a);
            let b_mech = mech_boundary_nodes.contains(&b);
            if !a_mech && !b_mech {
                // Air-only periodic seam node pair outside Omega_mech.
                continue;
            }
            if a_mech != b_mech {
                errors.push(format!(
                    "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') pairs mechanical boundary node with non-mechanical/interior node ({a}, {b})"
                ));
                pair_bad = true;
                break;
            }
            let pa = mesh.nodes[a as usize];
            let pb = mesh.nodes[b as usize];
            let residual = [
                (pb[0] - pa[0]) - translation[0],
                (pb[1] - pa[1]) - translation[1],
                (pb[2] - pa[2]) - translation[2],
            ];
            if norm3(residual) > pair_tol {
                errors.push(format!(
                    "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') node pair ({a}, {b}) violates translation bijection (residual={:.3e} m > tol={:.3e} m)",
                    norm3(residual),
                    pair_tol
                ));
                pair_bad = true;
                break;
            }
            if !src_nodes.insert(a) || !dst_nodes.insert(b) {
                errors.push(format!(
                    "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') periodic node pairs do not form a 1-to-1 bijection"
                ));
                pair_bad = true;
                break;
            }
            node_map.insert(a, b);
        }
        if pair_bad {
            continue;
        }
        if node_map.is_empty() || !src_nodes.is_disjoint(&dst_nodes) {
            errors.push(format!(
                "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') resolved no disjoint mechanical boundary periodic node bijection"
            ));
            continue;
        }

        let mut src_facets: Vec<&FemMechanicalBoundaryFacet> = Vec::new();
        let mut dst_facets: Vec<&FemMechanicalBoundaryFacet> = Vec::new();
        for facet in boundary_facets {
            if facet.face_nodes.iter().all(|nid| src_nodes.contains(nid)) {
                src_facets.push(facet);
            } else if facet.face_nodes.iter().all(|nid| dst_nodes.contains(nid)) {
                dst_facets.push(facet);
            }
        }
        if src_facets.is_empty() || dst_facets.is_empty() {
            errors.push(format!(
                "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') requires non-empty paired opposing mechanical boundary facets (src={}, dst={})",
                src_facets.len(),
                dst_facets.len()
            ));
            continue;
        }
        if src_facets.len() != dst_facets.len() {
            errors.push(format!(
                "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') has unequal opposing facet counts (src={}, dst={})",
                src_facets.len(),
                dst_facets.len()
            ));
            continue;
        }

        let mut area_src = 0.0_f64;
        let mut area_dst = 0.0_f64;
        let mut n_src = [0.0_f64; 3];
        let mut n_dst = [0.0_f64; 3];
        for f in &src_facets {
            area_src += f.area;
            for a in 0..3 {
                n_src[a] += f.area * f.normal[a];
            }
        }
        for f in &dst_facets {
            area_dst += f.area;
            for a in 0..3 {
                n_dst[a] += f.area * f.normal[a];
            }
        }
        let area_tol = 1e-6 * area_src.max(area_dst).max(1e-30);
        if (area_src - area_dst).abs() > area_tol {
            errors.push(format!(
                "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') opposing facet areas mismatch ({area_src:.6e} m^2 vs {area_dst:.6e} m^2)"
            ));
            continue;
        }
        let normal_dot = dot3(normalize3(n_src), normalize3(n_dst));
        if normal_dot > -0.99 {
            errors.push(format!(
                "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') paired surfaces do not have opposing outward normals (n_src . n_dst = {normal_dot:.6})"
            ));
            continue;
        }

        let dst_by_nodes: BTreeMap<Vec<u32>, &FemMechanicalBoundaryFacet> = dst_facets
            .iter()
            .map(|&f| {
                let mut sorted = f.face_nodes.clone();
                sorted.sort_unstable();
                (sorted, f)
            })
            .collect();
        let mut matched_dst: BTreeSet<Vec<u32>> = BTreeSet::new();
        let mut bijection_ok = true;
        let mut per_facet_normal_err: Option<f64> = None;
        for &src_f in &src_facets {
            let mut mapped: Vec<u32> = src_f
                .face_nodes
                .iter()
                .filter_map(|nid| node_map.get(nid).copied())
                .collect();
            mapped.sort_unstable();
            let Some(&dst_f) = (mapped.len() == src_f.face_nodes.len())
                .then(|| dst_by_nodes.get(&mapped))
                .flatten()
            else {
                bijection_ok = false;
                break;
            };
            if !matched_dst.insert(mapped) {
                bijection_ok = false;
                break;
            }
            let fdot = dot3(src_f.normal, dst_f.normal);
            if fdot > -0.99 {
                per_facet_normal_err = Some(fdot);
                break;
            }
        }
        if !bijection_ok {
            errors.push(format!(
                "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') source and destination facets do not form a 1-to-1 translation bijection"
            ));
            continue;
        }
        if let Some(fdot) = per_facet_normal_err {
            errors.push(format!(
                "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') matched periodic facets do not have opposing outward normals (n_src_f . n_dst_f = {fdot:.6})"
            ));
            continue;
        }

        let mut overlap = false;
        for f in src_facets.iter().chain(dst_facets.iter()) {
            if !periodic_seam_face_keys.insert(f.qverts.clone()) {
                overlap = true;
            }
        }
        if overlap {
            errors.push(format!(
                "invalid_mechanical_periodic_pair: mechanical_bcs[{index}] ('{pid}') overlaps boundary facets already claimed by another periodic pair"
            ));
            continue;
        }
        for (&a, &b) in &node_map {
            uf_union_qvert(
                &mut uf_parent,
                quantize_coord(mesh.nodes[a as usize]),
                quantize_coord(mesh.nodes[b as usize]),
            );
        }
        push_unique_axis_vec(&mut periodic_axis_vecs, translation);
    }

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    // For periodic axes declared via `problem.pbc` without an explicit `MechanicalBoundaryConditionIR::Periodic`
    // entry, exclude the corresponding periodic seam facets from `exposed_faces` and canonicalize paired
    // seam vertices identically to FDM.
    if pbc_periodic.iter().any(|&p| p) {
        let pair_axis = |pair: &fullmag_ir::MeshPeriodicBoundaryPairIR| -> Option<usize> {
            if let Some(hint) = pair.axis_hint.as_deref() {
                match hint.trim().to_ascii_lowercase().as_str() {
                    "x" | "0" => return Some(0),
                    "y" | "1" => return Some(1),
                    "z" | "2" => return Some(2),
                    _ => {}
                }
            }
            if let Some(t) = pair.translation {
                if t.iter().all(|v| v.is_finite()) && norm3(t) > 1e-18 {
                    let tn = normalize3(t);
                    for axis in 0..3 {
                        if tn[axis].abs() > 0.99 {
                            return Some(axis);
                        }
                    }
                }
            }
            fullmag_ir::parse_canonical_fdm_periodic_axis(&pair.pair_id).ok()
        };

        let mut handled_ids = seen_pair_ids.clone();
        for pair in &mesh.periodic_boundary_pairs {
            if handled_ids.contains(&pair.pair_id) {
                continue;
            }
            let Some(axis) = pair_axis(pair) else {
                continue;
            };
            if !pbc_periodic[axis] {
                continue;
            }
            handled_ids.insert(pair.pair_id.clone());
            let mut src_nodes: BTreeSet<u32> = BTreeSet::new();
            let mut dst_nodes: BTreeSet<u32> = BTreeSet::new();
            for np in mesh
                .periodic_node_pairs
                .iter()
                .filter(|np| np.pair_id == pair.pair_id)
            {
                let (a, b) = (np.node_a, np.node_b);
                if (a as usize) < mesh.nodes.len()
                    && (b as usize) < mesh.nodes.len()
                    && a != b
                    && mech_boundary_nodes.contains(&a)
                    && mech_boundary_nodes.contains(&b)
                {
                    src_nodes.insert(a);
                    dst_nodes.insert(b);
                    uf_union_qvert(
                        &mut uf_parent,
                        quantize_coord(mesh.nodes[a as usize]),
                        quantize_coord(mesh.nodes[b as usize]),
                    );
                }
            }
            for facet in boundary_facets {
                if facet.face_nodes.iter().all(|nid| src_nodes.contains(nid))
                    || facet.face_nodes.iter().all(|nid| dst_nodes.contains(nid))
                {
                    periodic_seam_face_keys.insert(facet.qverts.clone());
                }
            }
        }

        // Also handle any `mesh.periodic_node_pairs` whose `pair_id` was not listed in `periodic_boundary_pairs`.
        let mut orphan_groups: BTreeMap<&str, Vec<(u32, u32)>> = BTreeMap::new();
        for np in &mesh.periodic_node_pairs {
            if handled_ids.contains(&np.pair_id) {
                continue;
            }
            let (a, b) = (np.node_a, np.node_b);
            if (a as usize) < mesh.nodes.len()
                && (b as usize) < mesh.nodes.len()
                && a != b
                && mech_boundary_nodes.contains(&a)
                && mech_boundary_nodes.contains(&b)
            {
                orphan_groups
                    .entry(np.pair_id.as_str())
                    .or_default()
                    .push((a, b));
            }
        }
        for (_pid, pairs) in orphan_groups {
            let mut src_nodes: BTreeSet<u32> = BTreeSet::new();
            let mut dst_nodes: BTreeSet<u32> = BTreeSet::new();
            let mut any_axis_match = false;
            for (a, b) in pairs {
                let pa = mesh.nodes[a as usize];
                let pb = mesh.nodes[b as usize];
                let d = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
                if norm3(d) <= 1e-18 {
                    continue;
                }
                let dn = normalize3(d);
                if (0..3).any(|axis| pbc_periodic[axis] && dn[axis].abs() > 0.99) {
                    any_axis_match = true;
                    src_nodes.insert(a);
                    dst_nodes.insert(b);
                    uf_union_qvert(&mut uf_parent, quantize_coord(pa), quantize_coord(pb));
                }
            }
            if any_axis_match {
                for facet in boundary_facets {
                    if facet.face_nodes.iter().all(|nid| src_nodes.contains(nid))
                        || facet.face_nodes.iter().all(|nid| dst_nodes.contains(nid))
                    {
                        periodic_seam_face_keys.insert(facet.qverts.clone());
                    }
                }
            }
        }
    }

    let keys: Vec<[i64; 3]> = uf_parent.keys().copied().collect();
    let mut canonical_vertex_map: BTreeMap<[i64; 3], [i64; 3]> = BTreeMap::new();
    for k in keys {
        let root = uf_find_qvert(&mut uf_parent, k);
        canonical_vertex_map.insert(k, root);
    }

    Ok(ResolvedFemPeriodicSeam {
        seam_face_keys: periodic_seam_face_keys,
        periodic_axis_vecs,
        canonical_vertex_map,
    })
}

/// Strictly resolve all mechanical BCs against concrete exposed boundary faces/facets and
/// fail closed on unknown face selectors, unknown/non-elastic owners, empty support, or
/// conflicting Dirichlet constraints on any shared face/facet or shared boundary vertex.
fn validate_and_resolve_concrete_mechanical_bcs(
    problem: &ProblemIR,
    exposed_faces: &[ExposedBoundaryFace],
    mat_aliases: &[BTreeSet<String>],
    periodic_axis_vecs: Vec<[f64; 3]>,
) -> Result<ResolvedConcreteMechanicalBcs, PlanError> {
    const COMP_NAMES: [&str; 3] = ["x", "y", "z"];
    let mut errors = Vec::new();
    let mut matched_faces_by_bc: Vec<Vec<usize>> = Vec::with_capacity(problem.mechanical_bcs.len());

    let resolve_surface =
        |pointer: &str, raw_surface: &str, errors: &mut Vec<String>| -> Option<Vec<usize>> {
            let (owner_opt, selector) = match parse_mechanical_surface_spec(raw_surface) {
                Ok(parsed) => parsed,
                Err(err) => {
                    errors.push(format!("{pointer}: {err}"));
                    return None;
                }
            };
            if let Some(owner) = owner_opt {
                let owner_known = mat_aliases.iter().any(|set| set.contains(owner));
                if !owner_known {
                    errors.push(format!(
                        "unassigned_mechanical_bc_owner: {pointer} references unknown or non-elastic owner '{owner}' in surface '{raw_surface}'"
                    ));
                    return None;
                }
            }
            let matched: Vec<usize> = exposed_faces
                .iter()
                .enumerate()
                .filter_map(|(face_idx, face)| {
                    if let Some(owner) = owner_opt {
                        if !mat_aliases
                            .get(face.mat_idx)
                            .is_some_and(|set| set.contains(owner))
                        {
                            return None;
                        }
                    }
                    if selector.all_exterior {
                        return Some(face_idx);
                    }
                    let mask = if owner_opt.is_some() {
                        &face.object_face_mask
                    } else {
                        &face.global_face_mask
                    };
                    if (0..6).any(|f| selector.faces[f] && mask[f]) {
                        Some(face_idx)
                    } else {
                        None
                    }
                })
                .collect();
            if matched.is_empty() {
                errors.push(format!(
                    "mechanical_bc_empty_support: {pointer} surface '{raw_surface}' resolved to 0 exposed exterior mechanical boundary faces"
                ));
                return None;
            }
            Some(matched)
        };

    let mut face_dirichlet: Vec<[Option<(f64, usize)>; 3]> = vec![[None; 3]; exposed_faces.len()];
    let mut face_roller_oblique: Vec<Vec<([f64; 3], usize)>> = vec![Vec::new(); exposed_faces.len()];
    let mut vertex_dirichlet: BTreeMap<[i64; 3], [Option<(f64, usize)>; 3]> = BTreeMap::new();
    let mut vertex_roller_oblique: BTreeMap<[i64; 3], Vec<([f64; 3], usize)>> = BTreeMap::new();
    let mut reported_conflicts: BTreeSet<(usize, usize, usize)> = BTreeSet::new();

    let mut record_comp = |slot: &mut [Option<(f64, usize)>; 3],
                           comp: usize,
                           val: f64,
                           bc_idx: usize,
                           where_label: &str,
                           errors: &mut Vec<String>| {
        if let Some((prev_val, prev_bc)) = slot[comp] {
            let tol = 1e-12 * val.abs().max(prev_val.abs()) + 1e-24;
            if (val - prev_val).abs() > tol
                && reported_conflicts.insert((prev_bc.min(bc_idx), prev_bc.max(bc_idx), comp))
            {
                errors.push(format!(
                    "conflicting_mechanical_dirichlet_bc: mechanical_bcs[{prev_bc}] and mechanical_bcs[{bc_idx}] assign conflicting displacement component u_{} ({prev_val:.6e} m vs {val:.6e} m) on {where_label}",
                    COMP_NAMES[comp]
                ));
            }
        } else {
            slot[comp] = Some((val, bc_idx));
        }
    };

    for (bc_idx, bc) in problem.mechanical_bcs.iter().enumerate() {
        let label = format!("mechanical_bcs[{bc_idx}]");
        match bc {
            MechanicalBoundaryConditionIR::Periodic { .. } => {
                matched_faces_by_bc.push(Vec::new());
            }
            MechanicalBoundaryConditionIR::TractionFree { surface }
            | MechanicalBoundaryConditionIR::PrescribedTraction { surface, .. }
            | MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface } => {
                let matched =
                    resolve_surface(&format!("{label}.surface"), surface, &mut errors)
                        .unwrap_or_default();
                matched_faces_by_bc.push(matched);
            }
            MechanicalBoundaryConditionIR::AdeCfsPml { faces, .. } => {
                let mut union_set = BTreeSet::new();
                for (fidx, face_str) in faces.iter().enumerate() {
                    if let Some(m) =
                        resolve_surface(&format!("{label}.faces[{fidx}]"), face_str, &mut errors)
                    {
                        union_set.extend(m);
                    }
                }
                matched_faces_by_bc.push(union_set.into_iter().collect());
            }
            MechanicalBoundaryConditionIR::Clamped { surface } => {
                let matched =
                    resolve_surface(&format!("{label}.surface"), surface, &mut errors)
                        .unwrap_or_default();
                for &face_idx in &matched {
                    for comp in 0..3 {
                        record_comp(
                            &mut face_dirichlet[face_idx],
                            comp,
                            0.0,
                            bc_idx,
                            "shared boundary face",
                            &mut errors,
                        );
                    }
                    for &vk in &exposed_faces[face_idx].vertex_keys {
                        let vslot = vertex_dirichlet.entry(vk).or_insert([None; 3]);
                        for comp in 0..3 {
                            record_comp(
                                vslot,
                                comp,
                                0.0,
                                bc_idx,
                                "shared boundary node/edge",
                                &mut errors,
                            );
                        }
                    }
                }
                matched_faces_by_bc.push(matched);
            }
            MechanicalBoundaryConditionIR::PrescribedDisplacement { surface, u } => {
                let matched =
                    resolve_surface(&format!("{label}.surface"), surface, &mut errors)
                        .unwrap_or_default();
                for &face_idx in &matched {
                    for comp in 0..3 {
                        record_comp(
                            &mut face_dirichlet[face_idx],
                            comp,
                            u[comp],
                            bc_idx,
                            "shared boundary face",
                            &mut errors,
                        );
                    }
                    for &vk in &exposed_faces[face_idx].vertex_keys {
                        let vslot = vertex_dirichlet.entry(vk).or_insert([None; 3]);
                        for comp in 0..3 {
                            record_comp(
                                vslot,
                                comp,
                                u[comp],
                                bc_idx,
                                "shared boundary node/edge",
                                &mut errors,
                            );
                        }
                    }
                }
                matched_faces_by_bc.push(matched);
            }
            MechanicalBoundaryConditionIR::RollerSymmetry { surface } => {
                let matched =
                    resolve_surface(&format!("{label}.surface"), surface, &mut errors)
                        .unwrap_or_default();
                for &face_idx in &matched {
                    let n = exposed_faces[face_idx].normal;
                    let cardinal_axis = (0..3).find(|&a| n[a].abs() > 1.0 - 1e-6);
                    if let Some(axis) = cardinal_axis {
                        record_comp(
                            &mut face_dirichlet[face_idx],
                            axis,
                            0.0,
                            bc_idx,
                            "shared boundary face",
                            &mut errors,
                        );
                        for &vk in &exposed_faces[face_idx].vertex_keys {
                            let vslot = vertex_dirichlet.entry(vk).or_insert([None; 3]);
                            record_comp(
                                vslot,
                                axis,
                                0.0,
                                bc_idx,
                                "shared boundary node/edge",
                                &mut errors,
                            );
                        }
                    } else {
                        face_roller_oblique[face_idx].push((n, bc_idx));
                        for &vk in &exposed_faces[face_idx].vertex_keys {
                            vertex_roller_oblique.entry(vk).or_default().push((n, bc_idx));
                        }
                    }
                }
                matched_faces_by_bc.push(matched);
            }
        }
    }

    // Verify any oblique RollerSymmetry normal constraint `n . u = 0` against prescribed 3-vectors.
    let mut check_oblique = |slot: &[Option<(f64, usize)>; 3],
                             obliques: &[([f64; 3], usize)],
                             where_label: &str,
                             errors: &mut Vec<String>| {
        if obliques.is_empty() {
            return;
        }
        if let (Some((u0, b0)), Some((u1, _)), Some((u2, _))) = (slot[0], slot[1], slot[2]) {
            let u = [u0, u1, u2];
            let tol = 1e-12 * norm3(u) + 1e-24;
            for &(n, r_bc) in obliques {
                let un = dot3(n, u);
                if un.abs() > tol && reported_conflicts.insert((b0.min(r_bc), b0.max(r_bc), 3)) {
                    errors.push(format!(
                        "conflicting_mechanical_dirichlet_bc: mechanical_bcs[{b0}] and roller_symmetry mechanical_bcs[{r_bc}] disagree on normal displacement u . n = {un:.6e} m on {where_label}"
                    ));
                }
            }
        }
    };
    for (face_idx, obliques) in face_roller_oblique.iter().enumerate() {
        check_oblique(
            &face_dirichlet[face_idx],
            obliques,
            "shared boundary face",
            &mut errors,
        );
    }
    for (vk, obliques) in &vertex_roller_oblique {
        if let Some(slot) = vertex_dirichlet.get(vk) {
            check_oblique(slot, obliques, "shared boundary node/edge", &mut errors);
        }
    }

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }
    Ok(ResolvedConcreteMechanicalBcs {
        matched_faces_by_bc,
        periodic_axis_vecs,
    })
}

struct FredholmSummary {
    free_component_count: u32,
    expected_rbm_nullspace_dim: u32,
}

/// Evaluate the general multi-component Fredholm equilibrium & RBM nullspace contract
/// (04 §4.1.2, 06 §1.6) across geometric connected components and shared-vertex contacts.
///
/// Builds the explicit orthonormal RBM nullspace basis `R in R^{6k x r}` from:
/// - `Clamped` / `PrescribedDisplacement` BCs resolved to concrete exposed faces/facets,
/// - `RollerSymmetry` plane-normal constraints (`t . n = 0`, `omega x n = 0`) from actual face normals,
/// - validated `Periodic` axis constraints,
/// - shared-vertex hinge constraints `u_a(p) = u_b(p)` between non-face-bonded components.
/// In quasistatics, integrates external traction force `F = sum_f A_f t` and torque
/// `M = sum_f A_f (r_f - r_c) x t` by exact surface quadrature over actual exposed faces/facets,
/// enforcing both `R^T f_ext = 0` and analytical magnetic/anisotropy rotational equilibrium & PSD stability on `R`.
#[allow(clippy::too_many_arguments)]
fn evaluate_multicomponent_fredholm(
    problem: &ProblemIR,
    materials: &[ResolvedElasticMaterialPlanIR],
    propagated_cubic_axes: &[Option<[[f64; 3]; 2]>],
    components: &[MechanicalComponentInfo],
    shared_contacts: &[SharedContactPoint],
    exposed_faces: &[ExposedBoundaryFace],
    resolved_bcs: &ResolvedConcreteMechanicalBcs,
    is_quasistatic: bool,
) -> Result<FredholmSummary, PlanError> {
    if components.is_empty() {
        return Ok(FredholmSummary {
            free_component_count: 0,
            expected_rbm_nullspace_dim: 0,
        });
    }

    let b_ext = problem_zeeman_b_tesla(problem);
    let material_by_name: BTreeMap<&str, &MaterialIR> = problem
        .materials
        .iter()
        .map(|m| (m.name.as_str(), m))
        .collect();
    let periodic_axis_vecs = &resolved_bcs.periodic_axis_vecs;

    // Group geometric components into contact clusters via shared-vertex hinges.
    let mut cluster_dsu = DisjointSet::new(components.len());
    for contact in shared_contacts {
        if contact.comp_a < components.len() && contact.comp_b < components.len() {
            cluster_dsu.union(contact.comp_a, contact.comp_b);
        }
    }
    let mut clusters: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for c_idx in 0..components.len() {
        clusters.entry(cluster_dsu.find(c_idx)).or_default().push(c_idx);
    }

    let mut free_component_count = 0u32;
    let mut expected_rbm_nullspace_dim = 0u32;
    let mut errors = Vec::new();

    for (cluster_id, cluster_comps) in clusters.values().enumerate() {
        let k = cluster_comps.len();
        let n_dof = 6 * k;
        let local_index: BTreeMap<usize, usize> = cluster_comps
            .iter()
            .enumerate()
            .map(|(loc, &glob)| (glob, loc))
            .collect();

        let mut cmin = [f64::INFINITY; 3];
        let mut cmax = [f64::NEG_INFINITY; 3];
        for &c_idx in cluster_comps {
            let (mn, mx) = components[c_idx].bbox;
            for a in 0..3 {
                cmin[a] = cmin[a].min(mn[a]);
                cmax[a] = cmax[a].max(mx[a]);
            }
        }
        let cluster_diag = ((cmax[0] - cmin[0]).powi(2)
            + (cmax[1] - cmin[1]).powi(2)
            + (cmax[2] - cmin[2]).powi(2))
        .sqrt();
        let l_ref = if cluster_diag.is_finite() && cluster_diag > 1e-18 {
            cluster_diag
        } else {
            1.0
        };

        let mut constraint_rows: Vec<Vec<f64>> = Vec::new();
        let add_unit_row = |rows: &mut Vec<Vec<f64>>, dof_idx: usize| {
            let mut row = vec![0.0_f64; n_dof];
            row[dof_idx] = 1.0;
            rows.push(row);
        };

        // Periodic axes constrain rigid rotations orthogonal to each periodic lattice vector.
        for loc in 0..k {
            let base = 6 * loc;
            for &axis in periodic_axis_vecs {
                let (e1, e2) = orthonormal_tangent_pair(axis);
                let mut r1 = vec![0.0_f64; n_dof];
                let mut r2 = vec![0.0_f64; n_dof];
                for a in 0..3 {
                    r1[base + 3 + a] = e1[a];
                    r2[base + 3 + a] = e2[a];
                }
                constraint_rows.push(r1);
                constraint_rows.push(r2);
            }
        }

        // Resolve RBM constraints directly from matched concrete exposed faces/facets.
        let mut comp_fully_clamped = vec![false; k];
        let mut comp_roller_normals: Vec<Vec<[f64; 3]>> = vec![Vec::new(); k];
        for (bc_idx, bc) in problem.mechanical_bcs.iter().enumerate() {
            let matched = &resolved_bcs.matched_faces_by_bc[bc_idx];
            match bc {
                MechanicalBoundaryConditionIR::Clamped { .. }
                | MechanicalBoundaryConditionIR::PrescribedDisplacement { .. } => {
                    for &face_idx in matched {
                        let face = &exposed_faces[face_idx];
                        if let Some(&loc) = local_index.get(&face.comp_idx) {
                            comp_fully_clamped[loc] = true;
                        }
                    }
                }
                MechanicalBoundaryConditionIR::RollerSymmetry { .. } => {
                    for &face_idx in matched {
                        let face = &exposed_faces[face_idx];
                        if let Some(&loc) = local_index.get(&face.comp_idx) {
                            let n = normalize3(face.normal);
                            if !comp_roller_normals[loc]
                                .iter()
                                .any(|existing| dot3(*existing, n).abs() > 1.0 - 1e-6)
                            {
                                comp_roller_normals[loc].push(n);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for loc in 0..k {
            let base = 6 * loc;
            if comp_fully_clamped[loc] {
                for d in 0..6 {
                    add_unit_row(&mut constraint_rows, base + d);
                }
            }
            for &n in &comp_roller_normals[loc] {
                let (e1, e2) = orthonormal_tangent_pair(n);
                let mut rt = vec![0.0_f64; n_dof];
                let mut rw1 = vec![0.0_f64; n_dof];
                let mut rw2 = vec![0.0_f64; n_dof];
                for a in 0..3 {
                    rt[base + a] = n[a];
                    rw1[base + 3 + a] = e1[a];
                    rw2[base + 3 + a] = e2[a];
                }
                constraint_rows.push(rt);
                constraint_rows.push(rw1);
                constraint_rows.push(rw2);
            }
        }

        // Shared-vertex hinge continuity equations: u_a(p) - u_b(p) = 0
        // => t_a - [d_a]_x w_tilde_a - t_b + [d_b]_x w_tilde_b = 0.
        for contact in shared_contacts {
            let (Some(&la), Some(&lb)) = (
                local_index.get(&contact.comp_a),
                local_index.get(&contact.comp_b),
            ) else {
                continue;
            };
            if la == lb {
                continue;
            }
            let ca = components[contact.comp_a].centroid;
            let cb = components[contact.comp_b].centroid;
            let da = [
                (contact.point[0] - ca[0]) / l_ref,
                (contact.point[1] - ca[1]) / l_ref,
                (contact.point[2] - ca[2]) / l_ref,
            ];
            let db = [
                (contact.point[0] - cb[0]) / l_ref,
                (contact.point[1] - cb[1]) / l_ref,
                (contact.point[2] - cb[2]) / l_ref,
            ];
            let neg_da_x = [
                [0.0, da[2], -da[1]],
                [-da[2], 0.0, da[0]],
                [da[1], -da[0], 0.0],
            ];
            let pos_db_x = [
                [0.0, -db[2], db[1]],
                [db[2], 0.0, -db[0]],
                [-db[1], db[0], 0.0],
            ];
            for coord in 0..3 {
                let mut row = vec![0.0_f64; n_dof];
                row[6 * la + coord] = 1.0;
                row[6 * lb + coord] = -1.0;
                for j in 0..3 {
                    row[6 * la + 3 + j] = neg_da_x[coord][j];
                    row[6 * lb + 3 + j] = pos_db_x[coord][j];
                }
                constraint_rows.push(row);
            }
        }

        // Compute orthonormal RBM nullspace basis R (n_dof x r) from ker(A^T A).
        let mut gram = vec![vec![0.0_f64; n_dof]; n_dof];
        for row in &constraint_rows {
            for i in 0..n_dof {
                let ri = row[i];
                if ri == 0.0 {
                    continue;
                }
                for j in i..n_dof {
                    let prod = ri * row[j];
                    gram[i][j] += prod;
                    if i != j {
                        gram[j][i] += prod;
                    }
                }
            }
        }
        let (gram_eigs, gram_vecs) = sym_eigen_nxn(gram);
        let gram_max = gram_eigs.last().copied().unwrap_or(0.0).max(1.0);
        let null_tol = 1e-10 * gram_max;
        let null_cols: Vec<usize> = gram_eigs
            .iter()
            .enumerate()
            .filter_map(|(col, &lam)| if lam <= null_tol { Some(col) } else { None })
            .collect();
        let r_dim = null_cols.len();
        if r_dim == 0 {
            continue;
        }
        // R[i][col] for i in 0..n_dof, col in 0..r_dim
        let mut r_basis = vec![vec![0.0_f64; r_dim]; n_dof];
        for (j, &col) in null_cols.iter().enumerate() {
            for i in 0..n_dof {
                r_basis[i][j] = gram_vecs[i][col];
            }
        }

        for loc in 0..k {
            let mut block_sq = 0.0_f64;
            for d in 0..6 {
                for j in 0..r_dim {
                    let v = r_basis[6 * loc + d][j];
                    block_sq += v * v;
                }
            }
            if block_sq.sqrt() > 1e-7 {
                free_component_count += 1;
            }
        }

        if !is_quasistatic {
            expected_rbm_nullspace_dim += r_dim as u32;
            continue;
        }

        // 1. Quasistatic external load Fredholm balance: R^T f_ext == 0.
        // Integrated by EXACT discrete surface quadrature over matched exposed voxel faces / FEM facets!
        let mut f_ext = vec![0.0_f64; n_dof];
        let mut ext_load_scale = 0.0_f64;
        for (bc_idx, bc) in problem.mechanical_bcs.iter().enumerate() {
            let MechanicalBoundaryConditionIR::PrescribedTraction { t, .. } = bc else {
                continue;
            };
            for &face_idx in &resolved_bcs.matched_faces_by_bc[bc_idx] {
                let face = &exposed_faces[face_idx];
                let Some(&loc) = local_index.get(&face.comp_idx) else {
                    continue;
                };
                let comp = &components[face.comp_idx];
                let base = 6 * loc;
                let force = [face.area * t[0], face.area * t[1], face.area * t[2]];
                let lever = [
                    face.centroid[0] - comp.centroid[0],
                    face.centroid[1] - comp.centroid[1],
                    face.centroid[2] - comp.centroid[2],
                ];
                let moment = cross3(lever, force);
                for a in 0..3 {
                    f_ext[base + a] += force[a];
                    f_ext[base + 3 + a] += moment[a] / l_ref;
                }
                ext_load_scale += norm3(force) + norm3(moment) / l_ref;
            }
        }
        for (loc, &c_idx) in cluster_comps.iter().enumerate() {
            let comp = &components[c_idx];
            let base = 6 * loc;
            let comp_vol: f64 = comp.material_volumes.values().sum();
            for load in &problem.mechanical_loads {
                match load {
                    MechanicalLoadIR::BodyForce { f } => {
                        let fvec = [comp_vol * f[0], comp_vol * f[1], comp_vol * f[2]];
                        for a in 0..3 {
                            f_ext[base + a] += fvec[a];
                        }
                        ext_load_scale += norm3(fvec);
                    }
                    MechanicalLoadIR::PrescribedStrain { .. }
                    | MechanicalLoadIR::PrescribedStress { .. } => {}
                }
            }
        }

        let proj_vec = |vec: &[f64]| -> f64 {
            let mut sq = 0.0_f64;
            for j in 0..r_dim {
                let mut s = 0.0_f64;
                for i in 0..n_dof {
                    s += r_basis[i][j] * vec[i];
                }
                sq += s * s;
            }
            sq.sqrt()
        };

        let ext_res = proj_vec(&f_ext);
        if ext_load_scale > 0.0 && ext_res > 1e-8 * ext_load_scale {
            let names: Vec<&str> = cluster_comps
                .iter()
                .flat_map(|&c| components[c].member_indices.iter().map(|&m| materials[m].object_id.as_str()))
                .collect();
            errors.push(format!(
                "quasistatic_unbalanced_external_load_on_free_component: free mechanical cluster {cluster_id} ({}) fails Fredholm external equilibrium ||R^T f_ext||={ext_res:.3e} N > tol {:.3e} N (rbm_dim={r_dim}); balance external tractions/body forces or constrain rigid-body modes",
                names.join(","),
                1e-8 * ext_load_scale,
            ));
            continue;
        }

        // 2. Magnetic & anisotropy rotational torque + exact analytical rotational Hessian on R.
        let mut any_rot_coupling = false;
        let mut rot_rbm_active_on_fm = false;
        let mut any_nonuniform_m0 = false;
        let mut has_nonzero_ani_or_zeeman = false;
        let mut g_mag_0 = vec![0.0_f64; n_dof];
        let mut g_ani_0 = vec![0.0_f64; n_dof];
        let mut g_mag_eq = vec![0.0_f64; n_dof];
        let mut g_ani_eq = vec![0.0_f64; n_dof];
        let mut h_0 = vec![vec![0.0_f64; n_dof]; n_dof];
        let mut h_eq = vec![vec![0.0_f64; n_dof]; n_dof];
        let mut energy_scale = 0.0_f64;

        for (loc, &c_idx) in cluster_comps.iter().enumerate() {
            let comp = &components[c_idx];
            let base = 6 * loc;
            let mut comp_has_fm_rot = false;
            for (&m_idx, &vol_raw) in &comp.material_volumes {
                let mat = &materials[m_idx];
                if !mat.is_ferromagnet
                    || (!mat.include_lattice_rotation && !mat.include_shape_rotation)
                {
                    continue;
                }
                any_rot_coupling = true;
                comp_has_fm_rot = true;
                let vol = vol_raw.max(1e-30);
                let Some(magnet) =
                    find_magnet_for_object(problem, &mat.object_id, &mat.geometry_name)
                else {
                    continue;
                };
                let Some(mag_mat) = material_by_name.get(magnet.material.as_str()).copied() else {
                    continue;
                };
                let macrospin = MacrospinAnisotropy::from_material(
                    mag_mat,
                    mat.delta_kc1_ms_j_m3,
                    propagated_cubic_axes.get(m_idx).copied().flatten(),
                );
                let crystal_density = if mat.include_lattice_rotation {
                    macrospin.ku1.abs()
                        + macrospin.ku2.abs()
                        + macrospin.kc1.abs()
                        + macrospin.kc2.abs()
                        + macrospin.kc3.abs()
                } else {
                    0.0
                };
                let shape_density = if mat.include_shape_rotation {
                    0.5 * MU0_SI * macrospin.ms * macrospin.ms
                } else {
                    0.0
                };
                let ani_zeeman_density =
                    (crystal_density + shape_density).max(macrospin.ms * norm3(b_ext));
                if ani_zeeman_density > 0.0 {
                    has_nonzero_ani_or_zeeman = true;
                    energy_scale += vol * ani_zeeman_density;
                }

                let m0 = match extract_uniform_initial_magnetization(
                    magnet.initial_magnetization.as_ref(),
                ) {
                    Some(dir) => dir,
                    None => {
                        any_nonuniform_m0 = true;
                        [0.0, 0.0, 1.0]
                    }
                };
                let shape_normal = mat.include_shape_rotation.then_some(mat.shape_normal);
                let m_eq = macrospin.relax_macrospin(m0, b_ext, shape_normal);
                let tm0 = cross3(m0, b_ext);
                let tmeq = cross3(m_eq, b_ext);
                let mut ta0 = [0.0_f64; 3];
                let mut taeq = [0.0_f64; 3];
                let mut hm0 = [[0.0_f64; 3]; 3];
                let mut hmeq = [[0.0_f64; 3]; 3];
                if mat.include_lattice_rotation {
                    let c0 = macrospin.lattice_torque_density(m0);
                    let ceq = macrospin.lattice_torque_density(m_eq);
                    let hc0 = macrospin.rotational_hessian(m0);
                    let hceq = macrospin.rotational_hessian(m_eq);
                    for a in 0..3 {
                        ta0[a] += c0[a];
                        taeq[a] += ceq[a];
                        for b in 0..3 {
                            hm0[a][b] += hc0[a][b];
                            hmeq[a][b] += hceq[a][b];
                        }
                    }
                }
                if let Some(n0) = shape_normal {
                    let s0 = MacrospinAnisotropy::shape_torque_density(macrospin.ms, m0, n0);
                    let seq = MacrospinAnisotropy::shape_torque_density(macrospin.ms, m_eq, n0);
                    let hs0 = MacrospinAnisotropy::shape_rotational_hessian(macrospin.ms, m0, n0);
                    let hseq =
                        MacrospinAnisotropy::shape_rotational_hessian(macrospin.ms, m_eq, n0);
                    for a in 0..3 {
                        ta0[a] += s0[a];
                        taeq[a] += seq[a];
                        for b in 0..3 {
                            hm0[a][b] += hs0[a][b];
                            hmeq[a][b] += hseq[a][b];
                        }
                    }
                }
                for a in 0..3 {
                    g_mag_0[base + 3 + a] += (vol * macrospin.ms * tm0[a]) / l_ref;
                    g_ani_0[base + 3 + a] += (vol * ta0[a]) / l_ref;
                    g_mag_eq[base + 3 + a] += (vol * macrospin.ms * tmeq[a]) / l_ref;
                    g_ani_eq[base + 3 + a] += (vol * taeq[a]) / l_ref;
                }
                let inv_l2 = 1.0 / (l_ref * l_ref);
                for r in 0..3 {
                    for c in 0..3 {
                        h_0[base + 3 + r][base + 3 + c] += vol * hm0[r][c] * inv_l2;
                        h_eq[base + 3 + r][base + 3 + c] += vol * hmeq[r][c] * inv_l2;
                    }
                }
            }
            if comp_has_fm_rot {
                let mut rot_sq = 0.0_f64;
                for a in 0..3 {
                    for j in 0..r_dim {
                        let v = r_basis[base + 3 + a][j];
                        rot_sq += v * v;
                    }
                }
                if rot_sq.sqrt() > 1e-7 {
                    rot_rbm_active_on_fm = true;
                }
            }
        }

        if !any_rot_coupling || !rot_rbm_active_on_fm {
            expected_rbm_nullspace_dim += r_dim as u32;
            continue;
        }

        let proj_mat = |h: &[Vec<f64>]| -> Vec<Vec<f64>> {
            let mut hr = vec![vec![0.0_f64; r_dim]; n_dof];
            for i in 0..n_dof {
                for p in 0..n_dof {
                    let hip = h[i][p];
                    if hip == 0.0 {
                        continue;
                    }
                    for j in 0..r_dim {
                        hr[i][j] += hip * r_basis[p][j];
                    }
                }
            }
            let mut out = vec![vec![0.0_f64; r_dim]; r_dim];
            for a in 0..r_dim {
                for b in a..r_dim {
                    let mut s = 0.0_f64;
                    for i in 0..n_dof {
                        s += r_basis[i][a] * hr[i][b];
                    }
                    out[a][b] = s;
                    out[b][a] = s;
                }
            }
            out
        };

        let (eigs_0, _) = sym_eigen_nxn(proj_mat(&h_0));
        let (eigs_eq, _) = sym_eigen_nxn(proj_mat(&h_eq));
        let tol_g = 1e-8 * (energy_scale / l_ref).max(1e-30);
        let tol_h = 1e-8 * (energy_scale / (l_ref * l_ref)).max(1e-30);

        let tm_norm = proj_vec(&g_mag_0).max(proj_vec(&g_mag_eq));
        let ta_norm = proj_vec(&g_ani_0).max(proj_vec(&g_ani_eq));
        let min_h = eigs_0[0].min(eigs_eq[0]);
        let torque_nonzero = tm_norm > tol_g || ta_norm > tol_g;
        let hessian_indefinite = min_h < -tol_h;

        if torque_nonzero || hessian_indefinite || (any_nonuniform_m0 && has_nonzero_ani_or_zeeman) {
            let names: Vec<&str> = cluster_comps
                .iter()
                .flat_map(|&c| components[c].member_indices.iter().map(|&m| materials[m].object_id.as_str()))
                .collect();
            errors.push(format!(
                "free_body_rotational_torque_requires_clamped_bc_or_elastodynamics: free mechanical cluster {cluster_id} ({}) with include_lattice_rotation=true or include_shape_rotation=true in quasistatics fails Fredholm rotational solvability/stability (||R^T tau_mag||={:.3e}, ||R^T tau_ani||={:.3e}, lambda_min(R^T H_rot R)={:.3e}); add a clamped/Dirichlet mechanical BC or switch to elastodynamics",
                names.join(","),
                tm_norm * l_ref,
                ta_norm * l_ref,
                min_h * l_ref * l_ref,
            ));
            continue;
        }

        let stiffened_rot = eigs_eq.iter().filter(|&&lam| lam > tol_h).count() as u32;
        expected_rbm_nullspace_dim += (r_dim as u32).saturating_sub(stiffened_rot);
    }

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }
    Ok(FredholmSummary {
        free_component_count,
        expected_rbm_nullspace_dim,
    })
}

struct DisjointSet {
    parent: Vec<usize>,
}

/// Validates 3D Virieux staggered-grid mask topology (02 §2.1):
/// 1. Every non-periodic 3D axis has at least 2 cells (`N_alpha >= 2`).
/// 2. Every active cell not pinned by a clamped/prescribed-displacement face belongs to at least
///    one active 2x2 interior shear stencil in each of the three planes (yz, xz, xy),
///    eliminating unclamped 1-cell protrusions and columnar zero-energy modes.
fn validate_virieux_3d_topology(
    problem: &ProblemIR,
    materials: &[ResolvedElasticMaterialPlanIR],
    dims: [usize; 3],
    periodic: [bool; 3],
    material_id_mask: &[u16],
    has_air_voids: bool,
) -> Result<(), PlanError> {
    let [nx, ny, nz] = dims;
    let axis_names = ["x", "y", "z"];
    for axis in 0..3 {
        if !periodic[axis] && dims[axis] < 2 {
            return Err(PlanError {
                reasons: vec![format!(
                    "virieux_3d_topology_invalid: non-periodic axis '{}' has mechanical thickness {} < 2 cells; refine the grid to >= 2 cells along non-periodic axes (monolayer N_z=1 automatically uses plane_stress_2d)",
                    axis_names[axis], dims[axis]
                )],
            });
        }
    }
    if !has_air_voids {
        return Ok(());
    }

    // Track per-face clamping strictly from Clamped / PrescribedDisplacement BCs.
    let mut global_clamped_faces = [false; 6];
    let mut per_object_clamped_faces = vec![[false; 6]; materials.len()];
    let obj_aliases: Vec<BTreeSet<String>> = materials
        .iter()
        .map(|m| object_aliases(problem, &m.object_id, &m.geometry_name))
        .collect();
    for bc in &problem.mechanical_bcs {
        let surface = match bc {
            MechanicalBoundaryConditionIR::Clamped { surface }
            | MechanicalBoundaryConditionIR::PrescribedDisplacement { surface, .. } => surface,
            _ => continue,
        };
        let Ok((owner_opt, selector)) = parse_mechanical_surface_spec(surface) else {
            continue;
        };
        if let Some(owner_trimmed) = owner_opt {
            for (m_idx, aliases) in obj_aliases.iter().enumerate() {
                if aliases.contains(owner_trimmed) {
                    for f in 0..6 {
                        per_object_clamped_faces[m_idx][f] |= selector.faces[f];
                    }
                }
            }
        } else {
            for f in 0..6 {
                global_clamped_faces[f] |= selector.faces[f];
            }
        }
    }

    // Compute per-object cell bounding boxes so scoped `owner:face` only pins that object's face.
    let mut obj_min = vec![[usize::MAX; 3]; materials.len()];
    let mut obj_max = vec![[0usize; 3]; materials.len()];
    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let id = material_id_mask[(iz * ny + iy) * nx + ix];
                if id == 0 {
                    continue;
                }
                let owner = (id - 1) as usize;
                if owner < materials.len() {
                    obj_min[owner][0] = obj_min[owner][0].min(ix);
                    obj_min[owner][1] = obj_min[owner][1].min(iy);
                    obj_min[owner][2] = obj_min[owner][2].min(iz);
                    obj_max[owner][0] = obj_max[owner][0].max(ix);
                    obj_max[owner][1] = obj_max[owner][1].max(iy);
                    obj_max[owner][2] = obj_max[owner][2].max(iz);
                }
            }
        }
    }

    let is_active = |ix: isize, iy: isize, iz: isize| -> bool {
        let resolve = |c: isize, n: usize, per: bool| -> Option<usize> {
            if c >= 0 && (c as usize) < n {
                Some(c as usize)
            } else if per && n > 0 {
                Some(c.rem_euclid(n as isize) as usize)
            } else {
                None
            }
        };
        let (Some(x), Some(y), Some(z)) = (
            resolve(ix, nx, periodic[0]),
            resolve(iy, ny, periodic[1]),
            resolve(iz, nz, periodic[2]),
        ) else {
            return false;
        };
        material_id_mask[(z * ny + y) * nx + x] > 0
    };
    let cell_is_clamped = |ix: usize, iy: usize, iz: usize, owner: usize| -> bool {
        let g = global_clamped_faces;
        if (g[0] && !periodic[0] && ix == 0)
            || (g[1] && !periodic[0] && ix + 1 == nx)
            || (g[2] && !periodic[1] && iy == 0)
            || (g[3] && !periodic[1] && iy + 1 == ny)
            || (g[4] && !periodic[2] && iz == 0)
            || (g[5] && !periodic[2] && iz + 1 == nz)
        {
            return true;
        }
        if owner < materials.len() {
            let p = per_object_clamped_faces[owner];
            let mn = obj_min[owner];
            let mx = obj_max[owner];
            if (p[0] && !periodic[0] && ix == mn[0])
                || (p[1] && !periodic[0] && ix == mx[0])
                || (p[2] && !periodic[1] && iy == mn[1])
                || (p[3] && !periodic[1] && iy == mx[1])
                || (p[4] && !periodic[2] && iz == mn[2])
                || (p[5] && !periodic[2] && iz == mx[2])
            {
                return true;
            }
        }
        false
    };

    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let id = material_id_mask[(iz * ny + iy) * nx + ix];
                if id == 0 {
                    continue;
                }
                let owner = (id - 1) as usize;
                if cell_is_clamped(ix, iy, iz, owner) {
                    continue;
                }
                let (x, y, z) = (ix as isize, iy as isize, iz as isize);
                let has_yz = [-1isize, 0]
                    .iter()
                    .any(|&dy| {
                        [-1isize, 0].iter().any(|&dz| {
                            is_active(x, y + dy, z + dz)
                                && is_active(x, y + dy + 1, z + dz)
                                && is_active(x, y + dy, z + dz + 1)
                                && is_active(x, y + dy + 1, z + dz + 1)
                        })
                    });
                let has_xz = [-1isize, 0]
                    .iter()
                    .any(|&dx| {
                        [-1isize, 0].iter().any(|&dz| {
                            is_active(x + dx, y, z + dz)
                                && is_active(x + dx + 1, y, z + dz)
                                && is_active(x + dx, y, z + dz + 1)
                                && is_active(x + dx + 1, y, z + dz + 1)
                        })
                    });
                let has_xy = [-1isize, 0]
                    .iter()
                    .any(|&dx| {
                        [-1isize, 0].iter().any(|&dy| {
                            is_active(x + dx, y + dy, z)
                                && is_active(x + dx + 1, y + dy, z)
                                && is_active(x + dx, y + dy + 1, z)
                                && is_active(x + dx + 1, y + dy + 1, z)
                        })
                    });
                if !(has_yz && has_xz && has_xy) {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "virieux_3d_topology_invalid: active mechanical cell ({ix}, {iy}, {iz}) lacks an interior 2x2 shear stencil in plane(s) (yz={has_yz}, xz={has_xz}, xy={has_xy}); refine thin 1-cell protrusions to >= 2 cells or clamp exterior faces"
                        )],
                    });
                }
            }
        }
    }
    Ok(())
}

fn rotate_vec_by_quat_xyzw(v: [f64; 3], q: [f64; 4]) -> [f64; 3] {
    let qn = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if !qn.is_finite() || qn <= 1e-30 {
        return v;
    }
    let qx = q[0] / qn;
    let qy = q[1] / qn;
    let qz = q[2] / qn;
    let qw = q[3] / qn;
    let qvec = [qx, qy, qz];
    let qxv = cross3(qvec, v);
    let t = [2.0 * qxv[0], 2.0 * qxv[1], 2.0 * qxv[2]];
    let qxt = cross3(qvec, t);
    [
        v[0] + qw * t[0] + qxt[0],
        v[1] + qw * t[1] + qxt[1],
        v[2] + qw * t[2] + qxt[2],
    ]
}

fn extract_uniform_initial_magnetization(
    init: Option<&InitialMagnetizationIR>,
) -> Option<[f64; 3]> {
    match init {
        None => Some([0.0, 0.0, 1.0]),
        Some(InitialMagnetizationIR::Uniform { value }) => Some(normalize3(*value)),
        Some(InitialMagnetizationIR::PresetTexture {
            preset_kind,
            preset_params,
            texture_transform,
            ..
        }) if preset_kind.eq_ignore_ascii_case("uniform") => {
            let mut dir = [1.0, 0.0, 0.0];
            if let Some(arr) = preset_params
                .get("direction")
                .and_then(|value| value.as_array())
            {
                if arr.len() == 3 {
                    let parsed = [
                        arr[0].as_f64()?,
                        arr[1].as_f64()?,
                        arr[2].as_f64()?,
                    ];
                    if parsed.iter().all(|c| c.is_finite()) && norm3(parsed) > 1e-30 {
                        dir = parsed;
                    }
                }
            }
            let mut unit = normalize3(dir);
            if texture_transform.rotate_vectors {
                unit = normalize3(rotate_vec_by_quat_xyzw(unit, texture_transform.rotation_quat));
            }
            Some(unit)
        }
        Some(InitialMagnetizationIR::SampledField { values }) => {
            let first = values.iter().find(|v| norm3(**v) > 1e-12)?;
            let ref_dir = normalize3(*first);
            let all_match = values
                .iter()
                .filter(|v| norm3(**v) > 1e-12)
                .all(|v| {
                    let u = normalize3(*v);
                    (u[0] - ref_dir[0]).abs() <= 1e-9
                        && (u[1] - ref_dir[1]).abs() <= 1e-9
                        && (u[2] - ref_dir[2]).abs() <= 1e-9
                });
            if all_match {
                Some(ref_dir)
            } else {
                None
            }
        }
        Some(_) => None,
    }
}

impl DisjointSet {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
        }
    }
    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }
    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.parent[rb] = ra;
        }
    }
}

// ---------------------------------------------------------------------------
// FDM Lowering (Single-Grid, Multilayer, Coupled Eigen & FrequencyResponse)
// ---------------------------------------------------------------------------

#[derive(Default)]
pub(crate) struct FdmMechanicsLoweringOutput {
    pub elastodynamics: Option<FdmElastodynamicsPlanIR>,
    /// Legacy one-way Mode 1 fields when `EnergyTermIR::Magnetoelastic` + `PrescribedStrain` is used.
    pub legacy_mel_b1: Option<f64>,
    pub legacy_mel_b2: Option<f64>,
    pub legacy_mel_uniform_strain: Option<[f64; 6]>,
    /// Per-object `Delta K_{c1}^{ms}` to add onto FDM magnetic material(s).
    pub delta_kc1_by_object: BTreeMap<String, f64>,
    /// Per-object crystal cubic axes `[c1, c2]` propagated under `StressFree` on rotated crystals.
    pub cubic_axes_by_object: BTreeMap<String, [[f64; 3]; 2]>,
}

fn geometry_world_bounds(entry: &GeometryEntryIR) -> Result<([f64; 3], [f64; 3]), String> {
    let placed = extract_multilayer_geometry(entry)?;
    let (local_min, local_max) = shape_local_bounds(&placed.shape).ok_or_else(|| {
        format!(
            "cannot compute world bounds for elastic geometry '{}'",
            entry.name()
        )
    })?;
    Ok((
        [
            local_min[0] + placed.translation[0],
            local_min[1] + placed.translation[1],
            local_min[2] + placed.translation[2],
        ],
        [
            local_max[0] + placed.translation[0],
            local_max[1] + placed.translation[1],
            local_max[2] + placed.translation[2],
        ],
    ))
}

fn resolve_v22_kinematics_and_nonlinear_solver(
    problem: &ProblemIR,
    policy: &MechanicalRuntimePolicy,
    materials: &mut [ResolvedElasticMaterialPlanIR],
    force_spectral_quasistatic: bool,
) -> Result<(ElasticKinematicsIR, Option<NonlinearMechanicsSolverConfigIR>), PlanError> {
    let mut errors = Vec::new();
    let policy_kinematics = match policy.kinematics.as_deref() {
        None => None,
        Some("small_strain") => Some(ElasticKinematicsIR::SmallStrain),
        Some("green_lagrange") => Some(ElasticKinematicsIR::GreenLagrange),
        Some(other) => {
            errors.push(format!(
                "invalid_elastic_kinematics: mechanical_policy.kinematics='{other}' must be 'small_strain' or 'green_lagrange'"
            ));
            None
        }
    };

    if let Some(pk) = policy_kinematics {
        for mat in materials.iter_mut() {
            if pk == ElasticKinematicsIR::SmallStrain
                && mat.kinematics == ElasticKinematicsIR::GreenLagrange
            {
                errors.push(format!(
                    "conflicting_elastic_kinematics: object '{}' specifies kinematics='green_lagrange' which conflicts with stage mechanical_policy.kinematics='small_strain'",
                    mat.object_id
                ));
            } else if pk == ElasticKinematicsIR::GreenLagrange {
                mat.kinematics = ElasticKinematicsIR::GreenLagrange;
            }
        }
    }

    for (idx, module) in problem.elasticity_modules.iter().enumerate() {
        let resolved_kin = materials
            .get(idx)
            .map(|m| m.kinematics)
            .unwrap_or(module.kinematics);
        if module.constitutive_model == FiniteStrainConstitutiveModelIR::NeoHookean {
            if resolved_kin != ElasticKinematicsIR::GreenLagrange {
                errors.push(format!(
                    "neo_hookean_requires_green_lagrange_kinematics: object '{}' specifies constitutive_model='neo_hookean' without kinematics='green_lagrange'",
                    module.object_id
                ));
            }
            if !matches!(module.stiffness, StiffnessTensorIR::Isotropic { .. }) {
                errors.push(format!(
                    "neo_hookean_requires_isotropic_stiffness: object '{}' specifies constitutive_model='neo_hookean' with non-isotropic stiffness",
                    module.object_id
                ));
            }
        }
    }

    let effective_kinematics = if materials
        .iter()
        .any(|m| m.kinematics == ElasticKinematicsIR::GreenLagrange)
    {
        ElasticKinematicsIR::GreenLagrange
    } else {
        ElasticKinematicsIR::SmallStrain
    };

    let mut nonlinear_solver = None;
    if effective_kinematics == ElasticKinematicsIR::GreenLagrange {
        if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
            errors.push(
                "v22_mechanics_requires_fp64: finite-strain green_lagrange kinematics requires FP64 (execution_precision='double')"
                    .to_string(),
            );
        }
        if force_spectral_quasistatic {
            errors.push(
                "green_lagrange_spectral_unsupported_without_equilibrium_tangent: finite-strain green_lagrange kinematics is unsupported in linear spectral Eigenmodes/FrequencyResponse without a certified equilibrium tangent linearization"
                    .to_string(),
            );
        }
        let defaults = NonlinearMechanicsSolverConfigIR::default();
        let newton_max_iterations = policy
            .newton_max_iterations
            .unwrap_or(defaults.newton_max_iterations);
        let newton_rtol = policy.newton_rtol.unwrap_or(defaults.newton_rtol);
        let newton_atol = policy.newton_atol.unwrap_or(defaults.newton_atol);
        let load_steps = policy.load_steps.unwrap_or(defaults.load_steps);
        if newton_max_iterations == 0 {
            errors.push(
                "invalid_nonlinear_mechanics_solver: newton_max_iterations must be >= 1"
                    .to_string(),
            );
        }
        if !newton_rtol.is_finite() || newton_rtol <= 0.0 {
            errors.push(format!(
                "invalid_nonlinear_mechanics_solver: newton_rtol must be finite and > 0 (got {newton_rtol:e})"
            ));
        }
        if !newton_atol.is_finite() || newton_atol < 0.0 {
            errors.push(format!(
                "invalid_nonlinear_mechanics_solver: newton_atol must be finite and >= 0 (got {newton_atol:e})"
            ));
        }
        if load_steps == 0 {
            errors.push(
                "invalid_nonlinear_mechanics_solver: load_steps must be >= 1".to_string(),
            );
        }
        nonlinear_solver = Some(NonlinearMechanicsSolverConfigIR {
            newton_max_iterations,
            newton_rtol,
            newton_atol,
            load_steps,
        });
    }

    if errors.is_empty() {
        Ok((effective_kinematics, nonlinear_solver))
    } else {
        Err(PlanError { reasons: errors })
    }
}

fn build_orthonormal_interface_triad(
    raw_normal: [f64; 3],
    tangent_axis: Option<[f64; 3]>,
    context: &str,
) -> Result<([f64; 3], [f64; 3], [f64; 3]), String> {
    let n_len = dot3(raw_normal, raw_normal).sqrt();
    if !raw_normal.iter().all(|v| v.is_finite()) || !n_len.is_finite() || n_len <= 1.0e-12 {
        return Err(format!(
            "invalid_schoenberg_interface_normal: {context} has non-finite or zero interface normal"
        ));
    }
    let n = [
        raw_normal[0] / n_len,
        raw_normal[1] / n_len,
        raw_normal[2] / n_len,
    ];
    let t1_raw = if let Some(t) = tangent_axis {
        if !t.iter().all(|v| v.is_finite()) {
            return Err(format!(
                "invalid_schoenberg_interface_tangent: {context}.tangent_axis must be finite"
            ));
        }
        let proj = dot3(t, n);
        let orth = [t[0] - proj * n[0], t[1] - proj * n[1], t[2] - proj * n[2]];
        let o_len = dot3(orth, orth).sqrt();
        if !o_len.is_finite() || o_len <= 1.0e-9 * dot3(t, t).sqrt().max(1.0) {
            return Err(format!(
                "invalid_schoenberg_interface_tangent: {context}.tangent_axis is collinear with interface normal"
            ));
        }
        [orth[0] / o_len, orth[1] / o_len, orth[2] / o_len]
    } else {
        let ref_vec = if n[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let proj = dot3(ref_vec, n);
        let orth = [
            ref_vec[0] - proj * n[0],
            ref_vec[1] - proj * n[1],
            ref_vec[2] - proj * n[2],
        ];
        let o_len = dot3(orth, orth).sqrt();
        [orth[0] / o_len, orth[1] / o_len, orth[2] / o_len]
    };
    let t2_raw = cross3(n, t1_raw);
    let t2_len = dot3(t2_raw, t2_raw).sqrt();
    let t2 = [t2_raw[0] / t2_len, t2_raw[1] / t2_len, t2_raw[2] / t2_len];
    Ok((n, t1_raw, t2))
}

fn assemble_interface_tensor_upper6(
    n: [f64; 3],
    t1: [f64; 3],
    t2: [f64; 3],
    principal: [f64; 3],
) -> [f64; 6] {
    let mut m = [[0.0_f64; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            m[r][c] = principal[0] * n[r] * n[c]
                + principal[1] * t1[r] * t1[c]
                + principal[2] * t2[r] * t2[c];
        }
    }
    [
        m[0][0],
        0.5 * (m[0][1] + m[1][0]),
        0.5 * (m[0][2] + m[2][0]),
        m[1][1],
        0.5 * (m[1][2] + m[2][1]),
        m[2][2],
    ]
}

fn match_material_index_by_owner(
    owner: &str,
    mat_aliases: &[BTreeSet<String>],
) -> Option<usize> {
    mat_aliases
        .iter()
        .position(|aliases| aliases.contains(owner))
}

fn resolve_fdm_mechanical_interfaces(
    problem: &ProblemIR,
    materials: &[ResolvedElasticMaterialPlanIR],
    mat_aliases: &[BTreeSet<String>],
    dims: [usize; 3],
    periodic: [bool; 3],
    material_id_mask: &[u16],
) -> Result<Vec<ResolvedMechanicalInterfacePlanIR>, PlanError> {
    if problem.mechanical_interfaces.is_empty() {
        return Ok(Vec::new());
    }
    let mut errors = Vec::new();
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
        errors.push(
            "v22_mechanics_requires_fp64: Schoenberg linear-slip mechanical_interfaces require FP64 (execution_precision='double')"
                .to_string(),
        );
    }

    let [nx, ny, nz] = dims;
    // Accumulate (count_per_axis[3], signed_normal_sum[3], total_faces) for ordered pair (id_a, id_b) with id_a < id_b.
    let mut pair_contacts: BTreeMap<(u16, u16), ([u64; 3], [f64; 3], u64)> = BTreeMap::new();
    let dirs: [(isize, isize, isize, usize); 3] = [(1, 0, 0, 0), (0, 1, 0, 1), (0, 0, 1, 2)];
    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let id_here = material_id_mask[(iz * ny + iy) * nx + ix];
                if id_here == 0 {
                    continue;
                }
                for (dx, dy, dz, axis) in dirs {
                    let nx_i = ix as isize + dx;
                    let ny_i = iy as isize + dy;
                    let nz_i = iz as isize + dz;
                    let rx = if nx_i < nx as isize {
                        Some(nx_i as usize)
                    } else if periodic[0] && nx > 1 {
                        Some(0)
                    } else {
                        None
                    };
                    let ry = if ny_i < ny as isize {
                        Some(ny_i as usize)
                    } else if periodic[1] && ny > 1 {
                        Some(0)
                    } else {
                        None
                    };
                    let rz = if nz_i < nz as isize {
                        Some(nz_i as usize)
                    } else if periodic[2] && nz > 1 {
                        Some(0)
                    } else {
                        None
                    };
                    if let (Some(cx), Some(cy), Some(cz)) = (rx, ry, rz) {
                        let id_nbr = material_id_mask[(cz * ny + cy) * nx + cx];
                        if id_nbr == 0 || id_nbr == id_here {
                            continue;
                        }
                        let (lo, hi, sign) = if id_here < id_nbr {
                            (id_here, id_nbr, 1.0_f64)
                        } else {
                            (id_nbr, id_here, -1.0_f64)
                        };
                        let entry = pair_contacts
                            .entry((lo, hi))
                            .or_insert(([0u64; 3], [0.0; 3], 0u64));
                        entry.0[axis] += 1;
                        entry.1[axis] += sign;
                        entry.2 += 1;
                    }
                }
            }
        }
    }

    let mut resolved = Vec::with_capacity(problem.mechanical_interfaces.len());
    let mut seen_ids = BTreeSet::new();
    let mut seen_pairs = BTreeSet::new();
    for (idx, iface) in problem.mechanical_interfaces.iter().enumerate() {
        let label = format!("mechanical_interfaces[{idx}]");
        match iface {
            MechanicalInterfaceIR::SchoenbergLinearSlip {
                id,
                object_a,
                object_b,
                k_n_pa_per_m,
                k_t1_pa_per_m,
                k_t2_pa_per_m,
                d_n_pa_s_per_m,
                d_t1_pa_s_per_m,
                d_t2_pa_s_per_m,
                normal,
                tangent_axis,
            } => {
                if id.trim().is_empty() || !seen_ids.insert(id.clone()) {
                    errors.push(format!("{label}.id must be non-empty and unique"));
                    continue;
                }
                let idx_a = match_material_index_by_owner(object_a, mat_aliases);
                let idx_b = match_material_index_by_owner(object_b, mat_aliases);
                let (Some(ma), Some(mb)) = (idx_a, idx_b) else {
                    errors.push(format!(
                        "unassigned_mechanical_interface_owner: {label} ('{id}') references unresolved elastic object(s) ('{object_a}', '{object_b}')"
                    ));
                    continue;
                };
                if ma == mb {
                    errors.push(format!(
                        "invalid_schoenberg_interface_self_pair: {label} ('{id}') requires two distinct elastic objects"
                    ));
                    continue;
                }
                let mat_id_a = materials[ma].material_id;
                let mat_id_b = materials[mb].material_id;
                let canon_pair = if mat_id_a < mat_id_b {
                    (mat_id_a, mat_id_b)
                } else {
                    (mat_id_b, mat_id_a)
                };
                if !seen_pairs.insert(canon_pair) {
                    errors.push(format!(
                        "duplicate_schoenberg_interface_pair: {label} ('{id}') duplicates interface between '{}' and '{}'",
                        materials[ma].object_id, materials[mb].object_id
                    ));
                    continue;
                }
                let k_principal = [*k_n_pa_per_m, *k_t1_pa_per_m, *k_t2_pa_per_m];
                let d_principal = [*d_n_pa_s_per_m, *d_t1_pa_s_per_m, *d_t2_pa_s_per_m];
                if !k_principal.iter().all(|v| v.is_finite() && *v > 0.0) {
                    errors.push(format!(
                        "invalid_schoenberg_interface_stiffness: {label} ('{id}') requires finite strictly positive K_n, K_t1, K_t2 > 0 [N/m^3] (got {:?})",
                        k_principal
                    ));
                    continue;
                }
                if !d_principal.iter().all(|v| v.is_finite() && *v >= 0.0) {
                    errors.push(format!(
                        "invalid_schoenberg_interface_damping: {label} ('{id}') requires finite non-negative D_n, D_t1, D_t2 >= 0 [Pa*s/m] (got {:?})",
                        d_principal
                    ));
                    continue;
                }
                let Some(&(axis_counts, raw_sum_lo_to_hi, total_faces)) =
                    pair_contacts.get(&canon_pair)
                else {
                    errors.push(format!(
                        "schoenberg_interface_no_contact_faces: {label} ('{id}') between '{}' and '{}' has 0 adjacent contact faces on mech_grid",
                        materials[ma].object_id, materials[mb].object_id
                    ));
                    continue;
                };
                if total_faces == 0 {
                    errors.push(format!(
                        "schoenberg_interface_no_contact_faces: {label} ('{id}') between '{}' and '{}' has 0 adjacent contact faces on mech_grid",
                        materials[ma].object_id, materials[mb].object_id
                    ));
                    continue;
                }
                let dir_sign = if mat_id_a < mat_id_b { 1.0 } else { -1.0 };
                let inferred_normal = [
                    raw_sum_lo_to_hi[0] * dir_sign,
                    raw_sum_lo_to_hi[1] * dir_sign,
                    raw_sum_lo_to_hi[2] * dir_sign,
                ];
                let dominant_axis = (0..3)
                    .max_by_key(|&a| axis_counts[a])
                    .unwrap_or(2) as u8;
                let raw_n = if let Some(n_user) = normal {
                    *n_user
                } else if dot3(inferred_normal, inferred_normal).sqrt() > 1.0e-12 {
                    inferred_normal
                } else {
                    let mut axis_n = [0.0; 3];
                    axis_n[dominant_axis as usize] = 1.0;
                    axis_n
                };
                let (n, t1, t2) = match build_orthonormal_interface_triad(
                    raw_n,
                    *tangent_axis,
                    &format!("{label} ('{id}')"),
                ) {
                    Ok(triad) => triad,
                    Err(msg) => {
                        errors.push(msg);
                        continue;
                    }
                };
                resolved.push(ResolvedMechanicalInterfacePlanIR {
                    id: id.clone(),
                    object_a: materials[ma].object_id.clone(),
                    object_b: materials[mb].object_id.clone(),
                    material_id_a: mat_id_a,
                    material_id_b: mat_id_b,
                    normal_lab: n,
                    tangent1_lab: t1,
                    tangent2_lab: t2,
                    k_principal_pa_per_m: k_principal,
                    d_principal_pa_s_per_m: d_principal,
                    k_lab_upper6_pa_per_m: assemble_interface_tensor_upper6(n, t1, t2, k_principal),
                    d_lab_upper6_pa_s_per_m: assemble_interface_tensor_upper6(n, t1, t2, d_principal),
                    fdm_axis: Some(dominant_axis),
                    contact_face_count: total_faces,
                });
            }
        }
    }

    if errors.is_empty() {
        Ok(resolved)
    } else {
        Err(PlanError { reasons: errors })
    }
}

fn resolve_fem_mechanical_interfaces(
    problem: &ProblemIR,
    materials: &[ResolvedElasticMaterialPlanIR],
    mat_aliases: &[BTreeSet<String>],
    inter_mat_contacts: &BTreeMap<(usize, usize), ([f64; 3], u64)>,
) -> Result<Vec<ResolvedMechanicalInterfacePlanIR>, PlanError> {
    if problem.mechanical_interfaces.is_empty() {
        return Ok(Vec::new());
    }
    let mut errors = Vec::new();
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
        errors.push(
            "v22_mechanics_requires_fp64: Schoenberg linear-slip mechanical_interfaces require FP64 (execution_precision='double')"
                .to_string(),
        );
    }

    let mut resolved = Vec::with_capacity(problem.mechanical_interfaces.len());
    let mut seen_ids = BTreeSet::new();
    let mut seen_pairs = BTreeSet::new();
    for (idx, iface) in problem.mechanical_interfaces.iter().enumerate() {
        let label = format!("mechanical_interfaces[{idx}]");
        match iface {
            MechanicalInterfaceIR::SchoenbergLinearSlip {
                id,
                object_a,
                object_b,
                k_n_pa_per_m,
                k_t1_pa_per_m,
                k_t2_pa_per_m,
                d_n_pa_s_per_m,
                d_t1_pa_s_per_m,
                d_t2_pa_s_per_m,
                normal,
                tangent_axis,
            } => {
                if id.trim().is_empty() || !seen_ids.insert(id.clone()) {
                    errors.push(format!("{label}.id must be non-empty and unique"));
                    continue;
                }
                let idx_a = match_material_index_by_owner(object_a, mat_aliases);
                let idx_b = match_material_index_by_owner(object_b, mat_aliases);
                let (Some(ma), Some(mb)) = (idx_a, idx_b) else {
                    errors.push(format!(
                        "unassigned_mechanical_interface_owner: {label} ('{id}') references unresolved elastic object(s) ('{object_a}', '{object_b}')"
                    ));
                    continue;
                };
                if ma == mb {
                    errors.push(format!(
                        "invalid_schoenberg_interface_self_pair: {label} ('{id}') requires two distinct elastic objects"
                    ));
                    continue;
                }
                let canon_pair = if ma < mb { (ma, mb) } else { (mb, ma) };
                if !seen_pairs.insert(canon_pair) {
                    errors.push(format!(
                        "duplicate_schoenberg_interface_pair: {label} ('{id}') duplicates interface between '{}' and '{}'",
                        materials[ma].object_id, materials[mb].object_id
                    ));
                    continue;
                }
                let k_principal = [*k_n_pa_per_m, *k_t1_pa_per_m, *k_t2_pa_per_m];
                let d_principal = [*d_n_pa_s_per_m, *d_t1_pa_s_per_m, *d_t2_pa_s_per_m];
                if !k_principal.iter().all(|v| v.is_finite() && *v > 0.0) {
                    errors.push(format!(
                        "invalid_schoenberg_interface_stiffness: {label} ('{id}') requires finite strictly positive K_n, K_t1, K_t2 > 0 [N/m^3] (got {:?})",
                        k_principal
                    ));
                    continue;
                }
                if !d_principal.iter().all(|v| v.is_finite() && *v >= 0.0) {
                    errors.push(format!(
                        "invalid_schoenberg_interface_damping: {label} ('{id}') requires finite non-negative D_n, D_t1, D_t2 >= 0 [Pa*s/m] (got {:?})",
                        d_principal
                    ));
                    continue;
                }
                let Some(&(area_normal_lo_to_hi, face_count)) = inter_mat_contacts.get(&canon_pair)
                else {
                    errors.push(format!(
                        "schoenberg_interface_no_contact_faces: {label} ('{id}') between '{}' and '{}' has 0 shared interior facets on the FEM mesh",
                        materials[ma].object_id, materials[mb].object_id
                    ));
                    continue;
                };
                if face_count == 0 {
                    errors.push(format!(
                        "schoenberg_interface_no_contact_faces: {label} ('{id}') between '{}' and '{}' has 0 shared interior facets on the FEM mesh",
                        materials[ma].object_id, materials[mb].object_id
                    ));
                    continue;
                }
                let dir_sign = if ma < mb { 1.0 } else { -1.0 };
                let inferred_normal = [
                    area_normal_lo_to_hi[0] * dir_sign,
                    area_normal_lo_to_hi[1] * dir_sign,
                    area_normal_lo_to_hi[2] * dir_sign,
                ];
                let raw_n = if let Some(n_user) = normal {
                    *n_user
                } else if dot3(inferred_normal, inferred_normal).sqrt() > 1.0e-12 {
                    inferred_normal
                } else {
                    [0.0, 0.0, 1.0]
                };
                let (n, t1, t2) = match build_orthonormal_interface_triad(
                    raw_n,
                    *tangent_axis,
                    &format!("{label} ('{id}')"),
                ) {
                    Ok(triad) => triad,
                    Err(msg) => {
                        errors.push(msg);
                        continue;
                    }
                };
                resolved.push(ResolvedMechanicalInterfacePlanIR {
                    id: id.clone(),
                    object_a: materials[ma].object_id.clone(),
                    object_b: materials[mb].object_id.clone(),
                    material_id_a: materials[ma].material_id,
                    material_id_b: materials[mb].material_id,
                    normal_lab: n,
                    tangent1_lab: t1,
                    tangent2_lab: t2,
                    k_principal_pa_per_m: k_principal,
                    d_principal_pa_s_per_m: d_principal,
                    k_lab_upper6_pa_per_m: assemble_interface_tensor_upper6(n, t1, t2, k_principal),
                    d_lab_upper6_pa_s_per_m: assemble_interface_tensor_upper6(n, t1, t2, d_principal),
                    fdm_axis: None,
                    contact_face_count: face_count,
                });
            }
        }
    }

    if errors.is_empty() {
        Ok(resolved)
    } else {
        Err(PlanError { reasons: errors })
    }
}

pub(crate) fn lower_fdm_mechanics(
    problem: &ProblemIR,
    mag_origin_m: [f64; 3],
    mag_cells: [u32; 3],
    cell_size: [f64; 3],
    mag_fixed_timestep: Option<f64>,
    force_spectral_quasistatic: bool,
) -> Result<FdmMechanicsLoweringOutput, PlanError> {
    if (!force_spectral_quasistatic && problem.study.disables_mechanics()) || !problem_has_any_mechanics(problem) {
        return Ok(FdmMechanicsLoweringOutput::default());
    }

    validate_deferred_v2_1_flags_and_gpu(problem)?;

    // Legacy Mode 1 (prescribed strain via EnergyTermIR::Magnetoelastic, no elasticity_modules)
    if !problem_has_v2_mechanics(problem) {
        let mut legacy_b1 = None;
        let mut legacy_b2 = None;
        for term in &problem.energy_terms {
            if let EnergyTermIR::Magnetoelastic { law, .. } = term {
                if let Some(law_ir) = problem
                    .magnetostriction_laws
                    .iter()
                    .find(|l| l.name() == law)
                {
                    if let MagnetostrictionLawIR::Cubic { b1, b2, .. } = law_ir {
                        legacy_b1 = Some(*b1);
                        legacy_b2 = Some(*b2);
                    }
                }
            }
        }
        let strain = problem.mechanical_loads.iter().find_map(|load| {
            if let MechanicalLoadIR::PrescribedStrain { strain } = load {
                Some(*strain)
            } else {
                None
            }
        });
        return Ok(FdmMechanicsLoweringOutput {
            elastodynamics: None,
            legacy_mel_b1: legacy_b1,
            legacy_mel_b2: legacy_b2,
            legacy_mel_uniform_strain: strain,
            delta_kc1_by_object: BTreeMap::new(),
            cubic_axes_by_object: BTreeMap::new(),
        });
    }

    let mut rows = build_resolved_materials(problem)?;
    let geometry_by_name: BTreeMap<&str, &GeometryEntryIR> = problem
        .geometry
        .entries
        .iter()
        .map(|entry| (entry.name(), entry))
        .collect();

    // Compute union world AABB of magnetic domain (if present) + all elastic bodies.
    let has_mag_domain = mag_cells[0] > 0 && mag_cells[1] > 0 && mag_cells[2] > 0;
    let mut union_min = if has_mag_domain {
        mag_origin_m
    } else {
        [f64::INFINITY; 3]
    };
    let mut union_max = if has_mag_domain {
        [
            mag_origin_m[0] + (mag_cells[0] as f64) * cell_size[0],
            mag_origin_m[1] + (mag_cells[1] as f64) * cell_size[1],
            mag_origin_m[2] + (mag_cells[2] as f64) * cell_size[2],
        ]
    } else {
        [f64::NEG_INFINITY; 3]
    };

    let mut compiled_shapes = Vec::with_capacity(rows.len());
    let mut errors = Vec::new();
    for row in &rows {
        let Some(entry) = geometry_by_name.get(row.resolved.geometry_name.as_str()).copied() else {
            errors.push(format!(
                "elastic object '{}' references missing geometry '{}'",
                row.resolved.object_id, row.resolved.geometry_name
            ));
            continue;
        };
        match geometry_world_bounds(entry) {
            Ok((bmin, bmax)) => {
                for axis in 0..3 {
                    union_min[axis] = union_min[axis].min(bmin[axis]);
                    union_max[axis] = union_max[axis].max(bmax[axis]);
                }
            }
            Err(e) => {
                errors.push(e);
                continue;
            }
        }
        match ir_to_shape(entry).and_then(|s| s.compile().map_err(|e| e.to_string())) {
            Ok(compiled) => compiled_shapes.push(compiled),
            Err(e) => errors.push(format!(
                "failed to compile elastic geometry '{}': {e}",
                row.resolved.geometry_name
            )),
        }
    }
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let mut mech_origin_m = [0.0_f64; 3];
    let mut mech_cells = [0u32; 3];
    let mut mag_subgrid_offset = [0u32; 3];
    for axis in 0..3 {
        if has_mag_domain {
            let neg_pad = ((mag_origin_m[axis] - union_min[axis]) / cell_size[axis])
                .round()
                .max(0.0) as u32;
            mech_origin_m[axis] = mag_origin_m[axis] - (neg_pad as f64) * cell_size[axis];
            let total = ((union_max[axis] - mech_origin_m[axis]) / cell_size[axis])
                .round()
                .max(1.0) as u32;
            mech_cells[axis] = total.max(neg_pad + mag_cells[axis]);
            mag_subgrid_offset[axis] = neg_pad;
        } else {
            mech_origin_m[axis] = union_min[axis];
            mech_cells[axis] = ((union_max[axis] - union_min[axis]) / cell_size[axis])
                .round()
                .max(1.0) as u32;
            mag_subgrid_offset[axis] = 0;
        }
    }

    let nx = mech_cells[0] as usize;
    let ny = mech_cells[1] as usize;
    let nz = mech_cells[2] as usize;
    let total_cells = nx
        .checked_mul(ny)
        .and_then(|v| v.checked_mul(nz))
        .ok_or_else(|| PlanError {
            reasons: vec!["fdm_mech_grid_overflow: mech_grid cell count overflows usize".to_string()],
        })?;

    // Voxelize material_id_mask (0 = air/void, 1..=M = material index + 1).
    let mut material_id_mask = vec![0u16; total_cells];
    let mut cell_counts = vec![0u64; rows.len()];
    for iz in 0..nz {
        let z = mech_origin_m[2] + (iz as f64 + 0.5) * cell_size[2];
        for iy in 0..ny {
            let y = mech_origin_m[1] + (iy as f64 + 0.5) * cell_size[1];
            for ix in 0..nx {
                let x = mech_origin_m[0] + (ix as f64 + 0.5) * cell_size[0];
                let idx = (iz * ny + iy) * nx + ix;
                for (m_idx, shape) in compiled_shapes.iter().enumerate() {
                    if shape.contains([x, y, z]).unwrap_or(false) {
                        material_id_mask[idx] = (m_idx + 1) as u16;
                        cell_counts[m_idx] += 1;
                        break;
                    }
                }
            }
        }
    }

    // Fail-closed if ANY declared elastic object was dropped to 0 cells on the FDM grid (P1.7).
    for (m_idx, row) in rows.iter().enumerate() {
        if cell_counts[m_idx] == 0 {
            return Err(PlanError {
                reasons: vec![format!(
                    "elastic_object_unresolved_on_fdm_grid: elastic object '{}' (geometry '{}') mapped to 0 cells on mechanical grid {:?} with cell size {:?} m; refine cell_size so every declared elastic body spans >= 1 cell (or >= 2 cells in 3D Virieux)",
                    row.resolved.object_id, row.resolved.geometry_name, mech_cells, cell_size
                )],
            });
        }
    }
    let has_air_voids = material_id_mask.iter().any(|&id| id == 0);

    let pbc_periodic = problem.pbc.as_ref().map_or([false; 3], |pbc| {
        [
            matches!(pbc.axes[0], AxisBoundary::Periodic),
            matches!(pbc.axes[1], AxisBoundary::Periodic),
            matches!(pbc.axes[2], AxisBoundary::Periodic),
        ]
    });

    // Strictly resolve & validate Periodic mechanical BCs against mech_grid geometry.
    let (mech_periodic, periodic_axis_vecs) =
        resolve_fdm_periodic_bcs(problem, [nx, ny, nz], &material_id_mask, pbc_periodic)?;

    // Compute exact localized 4-cell Virieux shear-edge stabilizers (P1.3).
    let interface_cell_thetas =
        compute_fdm_interface_thetas([nx, ny, nz], mech_periodic, &material_id_mask, &mut rows);

    // Build exact 3D active-voxel connected components via BFS on material_id_mask (P1.6).
    let cell_vol = cell_size[0] * cell_size[1] * cell_size[2];
    let mut visited = vec![false; total_cells];
    let mut cell_to_comp = vec![0usize; total_cells];
    let mut components: Vec<MechanicalComponentInfo> = Vec::new();
    let mut queue: VecDeque<(usize, usize, usize)> = VecDeque::new();
    for sz in 0..nz {
        for sy in 0..ny {
            for sx in 0..nx {
                let start_flat = (sz * ny + sy) * nx + sx;
                if visited[start_flat] || material_id_mask[start_flat] == 0 {
                    continue;
                }
                let comp_idx = components.len();
                visited[start_flat] = true;
                queue.push_back((sx, sy, sz));
                let mut mat_vols: BTreeMap<usize, f64> = BTreeMap::new();
                let mut total_island_cells = 0u64;
                let mut sum_pos = [0.0_f64; 3];
                let mut bmin = [f64::INFINITY; 3];
                let mut bmax = [f64::NEG_INFINITY; 3];

                while let Some((ix, iy, iz)) = queue.pop_front() {
                    let flat = (iz * ny + iy) * nx + ix;
                    cell_to_comp[flat] = comp_idx;
                    let m_idx = (material_id_mask[flat] - 1) as usize;
                    *mat_vols.entry(m_idx).or_insert(0.0) += cell_vol;
                    total_island_cells += 1;

                    let x0 = mech_origin_m[0] + (ix as f64) * cell_size[0];
                    let y0 = mech_origin_m[1] + (iy as f64) * cell_size[1];
                    let z0 = mech_origin_m[2] + (iz as f64) * cell_size[2];
                    sum_pos[0] += x0 + 0.5 * cell_size[0];
                    sum_pos[1] += y0 + 0.5 * cell_size[1];
                    sum_pos[2] += z0 + 0.5 * cell_size[2];
                    bmin[0] = bmin[0].min(x0);
                    bmin[1] = bmin[1].min(y0);
                    bmin[2] = bmin[2].min(z0);
                    bmax[0] = bmax[0].max(x0 + cell_size[0]);
                    bmax[1] = bmax[1].max(y0 + cell_size[1]);
                    bmax[2] = bmax[2].max(z0 + cell_size[2]);

                    // 6-connected active-voxel neighbors (with PBC wrapping).
                    let nbrs = [
                        (ix as isize - 1, iy as isize, iz as isize),
                        (ix as isize + 1, iy as isize, iz as isize),
                        (ix as isize, iy as isize - 1, iz as isize),
                        (ix as isize, iy as isize + 1, iz as isize),
                        (ix as isize, iy as isize, iz as isize - 1),
                        (ix as isize, iy as isize, iz as isize + 1),
                    ];
                    for (nx_i, ny_i, nz_i) in nbrs {
                        let rx = if nx_i >= 0 && (nx_i as usize) < nx {
                            Some(nx_i as usize)
                        } else if mech_periodic[0] && nx > 1 {
                            Some(nx_i.rem_euclid(nx as isize) as usize)
                        } else {
                            None
                        };
                        let ry = if ny_i >= 0 && (ny_i as usize) < ny {
                            Some(ny_i as usize)
                        } else if mech_periodic[1] && ny > 1 {
                            Some(ny_i.rem_euclid(ny as isize) as usize)
                        } else {
                            None
                        };
                        let rz = if nz_i >= 0 && (nz_i as usize) < nz {
                            Some(nz_i as usize)
                        } else if mech_periodic[2] && nz > 1 {
                            Some(nz_i.rem_euclid(nz as isize) as usize)
                        } else {
                            None
                        };
                        if let (Some(cx), Some(cy), Some(cz)) = (rx, ry, rz) {
                            let nflat = (cz * ny + cy) * nx + cx;
                            if !visited[nflat] && material_id_mask[nflat] > 0 {
                                visited[nflat] = true;
                                queue.push_back((cx, cy, cz));
                            }
                        }
                    }
                }

                let inv_cnt = 1.0 / (total_island_cells.max(1) as f64);
                let member_indices: Vec<usize> = mat_vols.keys().copied().collect();
                components.push(MechanicalComponentInfo {
                    material_volumes: mat_vols,
                    centroid: [
                        sum_pos[0] * inv_cnt,
                        sum_pos[1] * inv_cnt,
                        sum_pos[2] * inv_cnt,
                    ],
                    bbox: (bmin, bmax),
                    member_indices,
                });
            }
        }
    }

    // Build concrete exposed exterior voxel faces and strictly validate & resolve all mechanical BCs.
    let exposed_faces = build_fdm_exposed_faces(
        [nx, ny, nz],
        mech_origin_m,
        cell_size,
        mech_periodic,
        &material_id_mask,
        &cell_to_comp,
        rows.len(),
    );
    let mut materials_resolved: Vec<ResolvedElasticMaterialPlanIR> =
        rows.iter().map(|r| r.resolved.clone()).collect();
    let mat_aliases: Vec<BTreeSet<String>> = materials_resolved
        .iter()
        .map(|m| object_aliases(problem, &m.object_id, &m.geometry_name))
        .collect();
    let resolved_bcs = validate_and_resolve_concrete_mechanical_bcs(
        problem,
        &exposed_faces,
        &mat_aliases,
        periodic_axis_vecs,
    )?;

    // Layout selection: N_z == 1 -> automatic PlaneStress2D!
    let policy = checked_mechanical_policy(problem)?;
    if policy.rho_inf.is_some() {
        return Err(PlanError {
            reasons: vec!["rho_inf requires FEM generalized_alpha elastodynamics".into()],
        });
    }
    let use_lebedev = match policy.mechanical_layout.as_deref() {
        None | Some("auto") => false,
        Some("lebedev" | "lebedev_4grid" | "lebedev4_grid") => true,
        Some(other) => return Err(PlanError {
            reasons: vec![format!("unsupported FDM mechanical_layout '{other}'")],
        }),
    };
    let (kinematics, nonlinear_solver) = resolve_v22_kinematics_and_nonlinear_solver(
        problem,
        &policy,
        &mut materials_resolved,
        force_spectral_quasistatic,
    )?;
    let mechanical_interfaces = resolve_fdm_mechanical_interfaces(
        problem,
        &materials_resolved,
        &mat_aliases,
        [nx, ny, nz],
        mech_periodic,
        &material_id_mask,
    )?;
    let any_shear_coupling = rows.iter().any(|r| has_shear_coupling_entries(&r.c_lab));
    if use_lebedev && (mech_cells[2] == 1 || problem_has_v22_mechanics(problem)
        || kinematics == ElasticKinematicsIR::GreenLagrange) {
        return Err(PlanError {
            reasons: vec!["mechanical_layout='lebedev_4grid' requires a 3D small-strain grid without slip interfaces".into()],
        });
    }
    let layout = if mech_cells[2] == 1 {
        if kinematics == ElasticKinematicsIR::GreenLagrange {
            return Err(PlanError {
                reasons: vec![
                    "green_lagrange_requires_3d_fdm_grid: finite-strain green_lagrange FDM elasticity requires N_z^mech >= 2 (3D Total-Lagrangian kinematics; PlaneStress2D linear static condensation is unsupported)"
                        .to_string(),
                ],
            });
        }
        FdmMechanicalLayoutIR::PlaneStress2D
    } else if use_lebedev {
        FdmMechanicalLayoutIR::Lebedev4Grid
    } else if any_shear_coupling {
        FdmMechanicalLayoutIR::VirieuxSplitAnis
    } else {
        FdmMechanicalLayoutIR::Virieux3d
    };

    let propagated_axes_by_mat: Vec<Option<[[f64; 3]; 2]>> =
        rows.iter().map(|r| r.propagated_cubic_axes).collect();

    if matches!(
        layout,
        FdmMechanicalLayoutIR::Virieux3d | FdmMechanicalLayoutIR::VirieuxSplitAnis
    ) {
        validate_virieux_3d_topology(
            problem,
            &materials_resolved,
            [nx, ny, nz],
            mech_periodic,
            &material_id_mask,
            has_air_voids,
        )?;
    }

    if layout == FdmMechanicalLayoutIR::PlaneStress2D {
        for mat in &materials_resolved {
            if mat.include_shape_rotation && mat.shape_normal[2].abs() > 1.0e-12 {
                return Err(PlanError {
                    reasons: vec![format!(
                        "shape_rotation_requires_3d_virieux_thickness_ge_2: object '{}' requests include_shape_rotation=true with non-in-plane shape_normal={:?} (|n0.z|={:.3e} > 1e-12) on PlaneStress2D monolayer layout (N_z=1); refine z-discretization to N_z >= 2 for 3D Virieux elasticity",
                        mat.object_id,
                        mat.shape_normal,
                        mat.shape_normal[2].abs()
                    )],
                });
            }
        }
    }

    // Global wave speeds, IMEX-z speed, parabolic Kelvin-Voigt viscous limits, and CFL timesteps (03 §3.1, §3.3).
    let cfl_safety = if layout == FdmMechanicalLayoutIR::Lebedev4Grid {
        0.80
    } else {
        0.85
    };
    let v_max_global = rows
        .iter()
        .map(|r| r.resolved.v_max_m_s)
        .fold(0.0_f64, f64::max)
        .max(1e-30);
    let v_imex_global = rows
        .iter()
        .map(|r| {
            let base = compute_material_v_imex(&r.c_lab, r.resolved.density_kg_m3, r.resolved.alpha_z);
            if r.piezo_lab.is_some() {
                base.max(r.resolved.v_max_m_s)
            } else {
                base
            }
        })
        .fold(0.0_f64, f64::max)
        .max(1e-30);
    let nu_max_global = rows
        .iter()
        .map(|r| r.resolved.nu_max_m2_s)
        .fold(0.0_f64, f64::max)
        .max(0.0);
    let nu_max_xy_global = rows
        .iter()
        .map(|r| r.nu_max_xy_m2_s)
        .fold(0.0_f64, f64::max)
        .max(0.0);

    let inv_h_xy_sq = 1.0 / (cell_size[0] * cell_size[0]) + 1.0 / (cell_size[1] * cell_size[1]);
    let inv_h_3d_sq = inv_h_xy_sq + 1.0 / (cell_size[2] * cell_size[2]);
    let inv_h_xy = inv_h_xy_sq.sqrt();
    let inv_h_3d = inv_h_3d_sq.sqrt();

    let (dt_exp_hyp, nu_eff_exp, inv_h_exp_sq) = if layout == FdmMechanicalLayoutIR::PlaneStress2D {
        (1.0 / (v_max_global * inv_h_xy), nu_max_xy_global, inv_h_xy_sq)
    } else {
        (1.0 / (v_max_global * inv_h_3d), nu_max_global, inv_h_3d_sq)
    };
    // Cancellation-free form of sqrt(1 + zeta^2) - zeta = 1 / (zeta + sqrt(1 + zeta^2)).
    let zeta_kv = dt_exp_hyp * (2.0 * nu_eff_exp * inv_h_exp_sq);
    let dt_explicit_cfl_s = cfl_safety * dt_exp_hyp / (zeta_kv + (1.0 + zeta_kv * zeta_kv).sqrt());

    let dt_imex_hyp = 1.0 / (v_imex_global * inv_h_xy);
    let zeta_kv_xy = dt_imex_hyp * (4.0 * nu_max_xy_global * inv_h_xy_sq);
    let dt_imex_z_cfl_s =
        cfl_safety * dt_imex_hyp / (zeta_kv_xy + (1.0 + zeta_kv_xy * zeta_kv_xy).sqrt());

    // Mode selection.
    let (mode, max_picard_iterations, picard_tolerance, mechanical_dt) = if force_spectral_quasistatic {
        (FdmMechanicalModeIR::Quasistatic, Some(50), Some(1e-10), None)
    } else {
        match problem.study.mechanics() {
            Some(MechanicsIR::Disabled) => return Ok(FdmMechanicsLoweringOutput::default()),
            Some(MechanicsIR::PrescribedStrain) => {
                (FdmMechanicalModeIR::PrescribedStrain, None, None, None)
            }
            Some(MechanicsIR::QuasistaticElasticity {
                max_picard_iterations,
                picard_tolerance,
            }) => (
                FdmMechanicalModeIR::Quasistatic,
                Some(*max_picard_iterations),
                Some(*picard_tolerance),
                None,
            ),
            Some(MechanicsIR::Elastodynamics { mechanical_dt }) => {
                let resolved_mode = match policy.mechanical_scheme.as_deref() {
                    Some("verlet" | "explicit_verlet" | "verlet_subcycled") => {
                        FdmMechanicalModeIR::VerletSubcycled
                    }
                    Some("imex_z" | "imex_z_hevi") => FdmMechanicalModeIR::ImexZHevi,
                    Some("hht" | "implicit_hht") => FdmMechanicalModeIR::ImplicitHht,
                    Some("auto") | None => {
                        if !use_lebedev
                            && kinematics != ElasticKinematicsIR::GreenLagrange
                            && layout != FdmMechanicalLayoutIR::PlaneStress2D
                            && dt_imex_z_cfl_s > 1.5 * dt_explicit_cfl_s
                        {
                            FdmMechanicalModeIR::ImexZHevi
                        } else {
                            FdmMechanicalModeIR::VerletSubcycled
                        }
                    }
                    Some(other) => {
                        return Err(PlanError {
                            reasons: vec![format!(
                                "fdm_mechanical_scheme_unsupported: mechanical_scheme='{other}' is not supported on backend='fdm'; use 'auto', 'verlet', 'imex_z', or 'implicit_hht'"
                            )],
                        });
                    }
                };
                (resolved_mode, None, None, *mechanical_dt)
            }
            None => (FdmMechanicalModeIR::Quasistatic, Some(50), Some(1e-10), None),
        }
    };

    if use_lebedev && !matches!(mode, FdmMechanicalModeIR::Quasistatic | FdmMechanicalModeIR::VerletSubcycled) {
        return Err(PlanError {
            reasons: vec!["mechanical_layout='lebedev_4grid' requires quasistatic mechanics or Verlet dynamics".into()],
        });
    }

    validate_module_loads(
        &problem.mechanical_loads,
        mode == FdmMechanicalModeIR::PrescribedStrain,
        fullmag_ir::BackendTarget::Fdm,
    )?;

    if kinematics == ElasticKinematicsIR::GreenLagrange {
        if mode == FdmMechanicalModeIR::PrescribedStrain {
            return Err(PlanError {
                reasons: vec![
                    "green_lagrange_incompatible_with_prescribed_strain: finite-strain green_lagrange kinematics cannot be paired with prescribed_strain mode"
                        .to_string(),
                ],
            });
        }
        if mode == FdmMechanicalModeIR::ImexZHevi {
            return Err(PlanError {
                reasons: vec![
                    "green_lagrange_incompatible_with_fdm_imex_z_hevi: finite-strain green_lagrange FDM elastodynamics requires explicit 'verlet' or nonlinear 'implicit_hht'; linear 'imex_z' is unsupported"
                        .to_string(),
                ],
            });
        }
    }

    // Fail-closed explicit mechanical_dt CFL check for explicit / IMEX-z modes (P1.2).
    if matches!(
        mode,
        FdmMechanicalModeIR::VerletSubcycled | FdmMechanicalModeIR::ImexZHevi
    ) {
        if let Some(dt_user) = mechanical_dt {
            let dt_limit = if mode == FdmMechanicalModeIR::ImexZHevi {
                dt_imex_z_cfl_s
            } else {
                dt_explicit_cfl_s
            };
            if dt_user > dt_limit * (1.0 + 1e-12) {
                return Err(PlanError {
                    reasons: vec![format!(
                        "explicit_mechanical_dt_exceeds_cfl_limit: requested mechanical_dt={dt_user:.3e} s exceeds stability limit {dt_limit:.3e} s for FDM mode {:?} ({:.2}x limit); reduce mechanical_dt, omit it for automatic CFL selection, or switch to implicit_hht",
                        mode,
                        dt_user / dt_limit.max(1e-30),
                    )],
                });
            }
        }
    }

    // Multi-component Fredholm equilibrium & rotational-torque contract (06 §1.6).
    let fredholm = evaluate_multicomponent_fredholm(
        problem,
        &materials_resolved,
        &propagated_axes_by_mat,
        &components,
        &[],
        &exposed_faces,
        &resolved_bcs,
        mode == FdmMechanicalModeIR::Quasistatic,
    )?;

    // Linear solver selection, SpectralZThomasPcg guard, near-incompressible mixed u-p,
    // and manual scheme/solver compatibility (P2.2, v2.1 §3.3).
    let max_nu_eff = materials_resolved
        .iter()
        .map(|m| m.nu_eff)
        .fold(0.0_f64, f64::max);
    let use_mixed_up_incompressible =
        layout != FdmMechanicalLayoutIR::PlaneStress2D && max_nu_eff >= 0.499;
    if kinematics == ElasticKinematicsIR::GreenLagrange && use_mixed_up_incompressible {
        return Err(PlanError {
            reasons: vec![format!(
                "green_lagrange_incompressible_mixed_up_unsupported: finite-strain green_lagrange kinematics cannot be combined with linear near-incompressible mixed u-p (max nu_eff={max_nu_eff:.5} >= 0.499)"
            )],
        });
    }
    let has_lateral_schoenberg = mechanical_interfaces
        .iter()
        .any(|iface| matches!(iface.fdm_axis, Some(0 | 1)));
    let has_piezoelectricity = materials_resolved.iter().any(|m| m.piezoelectric.is_some());
    let (electric_bcs, floating_electrode_count, unpinned_piezo_component_count) =
        resolve_electric_bcs_and_gauge(problem, &materials_resolved, &mat_aliases, &components)?;
    let lateral_periodic = mech_periodic[0] && mech_periodic[1];
    let spectral_eligible = lateral_periodic
        && !has_air_voids
        && !has_piezoelectricity
        && mech_cells[2] > 1
        && kinematics != ElasticKinematicsIR::GreenLagrange
        && !has_lateral_schoenberg;
    let (requested_linear_solver, resolved_linear_solver) = match policy.mechanical_solver.as_deref()
    {
        Some("spectral_z_thomas_pcg" | "spectral") => {
            if kinematics == ElasticKinematicsIR::GreenLagrange {
                return Err(PlanError {
                    reasons: vec![
                        "green_lagrange_incompatible_with_spectral_z_thomas_pcg: finite-strain green_lagrange Newton tangent is spatially varying and cannot use spectral_z_thomas_pcg; use 'auto', 'direct_cudss_mkl', or 'geometric_mg'"
                            .to_string(),
                    ],
                });
            }
            if has_lateral_schoenberg {
                return Err(PlanError {
                    reasons: vec![
                        "schoenberg_lateral_interface_incompatible_with_spectral_z_thomas_pcg: lateral x/y Schoenberg linear-slip interfaces break lateral translational invariance required by spectral_z_thomas_pcg; use 'auto', 'direct_cudss_mkl', or 'geometric_mg'"
                            .to_string(),
                    ],
                });
            }
            if use_mixed_up_incompressible {
                return Err(PlanError {
                    reasons: vec![format!(
                        "fdm_spectral_pcg_unsupported_for_incompressible_nu_ge_0_499: mechanical_solver='spectral_z_thomas_pcg' is unsupported for near-incompressible FDM elasticity (max nu_eff={max_nu_eff:.5} >= 0.499); use 'auto' or 'direct_cudss_mkl' for staggered mixed u-p saddle-point solve"
                    )],
                });
            }
            if has_piezoelectricity {
                return Err(PlanError {
                    reasons: vec![
                        "fdm_spectral_pcg_unsupported_for_piezoelectric: mechanical_solver='spectral_z_thomas_pcg' is unsupported for coupled piezoelectric FDM mechanics; use 'auto' or 'direct_cudss_mkl'"
                            .to_string(),
                    ],
                });
            }
            if !spectral_eligible {
                return Err(PlanError {
                    reasons: vec![
                        "spectral_z_thomas_pcg_requires_periodic_lateral_walls_and_no_air_voids: SpectralZThomasPcg requires periodic x/y lateral boundaries, no air voids Omega_air in mech_grid, and N_z^mech > 1; use 'auto', 'direct_cudss_mkl', or 'geometric_mg'"
                            .to_string(),
                    ],
                });
            }
            (
                FdmMechanicalSolverKindIR::SpectralZThomasPcg,
                FdmMechanicalSolverKindIR::SpectralZThomasPcg,
            )
        }
        Some("direct" | "direct_cudss_mkl") => (
            FdmMechanicalSolverKindIR::DirectCudssMkl,
            FdmMechanicalSolverKindIR::DirectCudssMkl,
        ),
        Some("iterative" | "geometric_mg") => {
            if use_mixed_up_incompressible {
                return Err(PlanError {
                    reasons: vec![format!(
                        "fdm_gmg_unsupported_for_incompressible_nu_ge_0_499: mechanical_solver='geometric_mg' is unsupported for near-incompressible FDM elasticity (max nu_eff={max_nu_eff:.5} >= 0.499); use 'auto' or 'direct_cudss_mkl' for staggered mixed u-p saddle-point solve"
                    )],
                });
            }
            (
                FdmMechanicalSolverKindIR::GeometricMg,
                FdmMechanicalSolverKindIR::GeometricMg,
            )
        }
        Some("explicit_only") => (
            FdmMechanicalSolverKindIR::ExplicitOnly,
            FdmMechanicalSolverKindIR::ExplicitOnly,
        ),
        Some("auto") | None => {
            let resolved = match mode {
                FdmMechanicalModeIR::VerletSubcycled | FdmMechanicalModeIR::PrescribedStrain => {
                    FdmMechanicalSolverKindIR::ExplicitOnly
                }
                FdmMechanicalModeIR::ImexZHevi
                | FdmMechanicalModeIR::Quasistatic
                | FdmMechanicalModeIR::ImplicitHht => {
                    if use_mixed_up_incompressible || has_piezoelectricity {
                        FdmMechanicalSolverKindIR::DirectCudssMkl
                    } else if spectral_eligible {
                        FdmMechanicalSolverKindIR::SpectralZThomasPcg
                    } else if total_cells <= 200_000 {
                        FdmMechanicalSolverKindIR::DirectCudssMkl
                    } else {
                        FdmMechanicalSolverKindIR::GeometricMg
                    }
                }
            };
            (FdmMechanicalSolverKindIR::Auto, resolved)
        }
        Some(other) => {
            return Err(PlanError {
                reasons: vec![format!(
                    "fdm_mechanical_solver_unsupported: mechanical_solver='{other}' is not recognized on backend='fdm'"
                )],
            });
        }
    };

    if requested_linear_solver != FdmMechanicalSolverKindIR::Auto {
        let mode_is_explicit = matches!(
            mode,
            FdmMechanicalModeIR::VerletSubcycled | FdmMechanicalModeIR::PrescribedStrain
        );
        if mode_is_explicit && requested_linear_solver != FdmMechanicalSolverKindIR::ExplicitOnly {
            return Err(PlanError {
                reasons: vec![format!(
                    "fdm_incompatible_mechanical_scheme_and_solver: explicit FDM mode {:?} cannot use linear solver {:?}; omit mechanical_solver ('auto') or specify 'explicit_only'",
                    mode, requested_linear_solver
                )],
            });
        }
        if !mode_is_explicit && requested_linear_solver == FdmMechanicalSolverKindIR::ExplicitOnly {
            return Err(PlanError {
                reasons: vec![format!(
                    "fdm_incompatible_mechanical_scheme_and_solver: implicit/quasistatic FDM mode {:?} requires a linear solver and cannot use 'explicit_only'",
                    mode
                )],
            });
        }
    }

    // Exact subcycle ratio K with fail-closed overflow guard (P1.2).
    let subcycle_ratio_k = match mode {
        FdmMechanicalModeIR::Quasistatic | FdmMechanicalModeIR::PrescribedStrain => 1,
        FdmMechanicalModeIR::VerletSubcycled
        | FdmMechanicalModeIR::ImexZHevi
        | FdmMechanicalModeIR::ImplicitHht => {
            let dt_mech_eff = match mode {
                FdmMechanicalModeIR::ImexZHevi => mechanical_dt.unwrap_or(dt_imex_z_cfl_s),
                FdmMechanicalModeIR::VerletSubcycled => mechanical_dt.unwrap_or(dt_explicit_cfl_s),
                FdmMechanicalModeIR::ImplicitHht => {
                    mechanical_dt.unwrap_or_else(|| mag_fixed_timestep.unwrap_or(dt_imex_z_cfl_s))
                }
                _ => dt_explicit_cfl_s,
            };
            match mag_fixed_timestep {
                Some(dt_mag) if dt_mag > 0.0 && dt_mech_eff > 0.0 => {
                    let ratio_f64 = (dt_mag / dt_mech_eff).ceil();
                    if !ratio_f64.is_finite() || ratio_f64 > 100_000.0 {
                        return Err(PlanError {
                            reasons: vec![format!(
                                "subcycle_ratio_exceeds_limit: required mechanical subcycle ratio ceil(dt_mag / dt_mech) = {ratio_f64:.0} exceeds maximum 100000 (dt_mag={dt_mag:.3e} s, dt_mech={dt_mech_eff:.3e} s); reduce magnetic timestep, refine/coarsen grid, or switch to imex_z / implicit_hht"
                            )],
                        });
                    }
                    ratio_f64.max(1.0) as u32
                }
                _ => 1,
            }
        }
    };

    let boundary_conditions = problem
        .mechanical_bcs
        .iter()
        .map(|bc| {
            let (surface, object_id) = match bc {
                MechanicalBoundaryConditionIR::TractionFree { surface }
                | MechanicalBoundaryConditionIR::Clamped { surface }
                | MechanicalBoundaryConditionIR::PrescribedDisplacement { surface, .. }
                | MechanicalBoundaryConditionIR::PrescribedTraction { surface, .. }
                | MechanicalBoundaryConditionIR::RollerSymmetry { surface }
                | MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface } => {
                    if let Some((owner, face)) = surface.split_once(':') {
                        let owner_t = owner.trim();
                        let canonical_oid = mat_aliases
                            .iter()
                            .enumerate()
                            .find(|(_, aliases)| aliases.contains(owner_t))
                            .map(|(m_idx, _)| materials_resolved[m_idx].object_id.clone())
                            .unwrap_or_else(|| owner_t.to_string());
                        (face.trim().to_string(), Some(canonical_oid))
                    } else {
                        (surface.clone(), None)
                    }
                }
                MechanicalBoundaryConditionIR::Periodic { pair_id } => (pair_id.clone(), None),
                MechanicalBoundaryConditionIR::AdeCfsPml { faces, .. } => (faces.join(","), None),
            };
            let mut resolved_bc = bc.clone();
            if let MechanicalBoundaryConditionIR::AdeCfsPml { faces, .. } = &mut resolved_bc {
                for face in faces {
                    if let Some((owner, selector)) = face.split_once(':') {
                        if let Some(idx) = mat_aliases.iter().position(|aliases| aliases.contains(owner.trim())) {
                            *face = format!("{}:{}", materials_resolved[idx].object_id, selector.trim());
                        }
                    }
                }
            }
            ResolvedFdmMechanicalBcPlanIR { object_id, surface, bc: resolved_bc }
        })
        .collect();

    let acoustic_drives = resolve_acoustic_drives(problem)?;
    let (thermal_temperature_k, thermal_rng_seed) = resolve_thermal_bath(problem);
    let absorbing_layers = resolve_absorbing_layers(problem, &rows, fullmag_ir::BackendTarget::Fdm)?;

    let mut delta_kc1_by_object = BTreeMap::new();
    let mut cubic_axes_by_object = BTreeMap::new();
    for (idx, m) in materials_resolved.iter().enumerate() {
        if m.is_ferromagnet && m.delta_kc1_ms_j_m3 != 0.0 {
            for alias in object_aliases(problem, &m.object_id, &m.geometry_name) {
                delta_kc1_by_object.insert(alias.clone(), m.delta_kc1_ms_j_m3);
                if let Some(axes) = propagated_axes_by_mat[idx] {
                    cubic_axes_by_object.insert(alias, axes);
                }
            }
        }
    }

    let include_lattice_rotation = materials_resolved
        .iter()
        .any(|m| m.include_lattice_rotation);
    let hht_alpha = if mode == FdmMechanicalModeIR::ImplicitHht {
        -0.05
    } else {
        0.0
    };

    Ok(FdmMechanicsLoweringOutput {
        elastodynamics: Some(FdmElastodynamicsPlanIR {
            mode,
            layout,
            requested_linear_solver,
            resolved_linear_solver,
            mech_grid: GridDimensions { cells: mech_cells },
            mech_origin_m,
            mech_cell_m: cell_size,
            mag_subgrid_offset,
            material_id_mask,
            has_air_voids,
            stationary_magnetic_materials: Vec::new(),
            materials_voigt_lab: materials_resolved,
            interface_cell_thetas,
            boundary_conditions,
            acoustic_drives,
            loads: problem.mechanical_loads.clone(),
            include_lattice_rotation,
            thermal_temperature_k: thermal_temperature_k.unwrap_or(0.0),
            thermal_rng_seed: thermal_rng_seed.unwrap_or(0),
            hht_alpha,
            cfl_safety,
            dt_explicit_cfl_s,
            dt_imex_z_cfl_s,
            v_imex_m_s: v_imex_global,
            subcycle_ratio_k,
            free_component_count: fredholm.free_component_count,
            expected_rbm_nullspace_dim: fredholm.expected_rbm_nullspace_dim,
            max_picard_iterations,
            picard_tolerance,
            mechanical_dt,
            absorbing_layers,
            use_mixed_up_incompressible,
            mechanical_interfaces,
            kinematics,
            nonlinear_solver,
            has_piezoelectricity,
            electric_bcs,
            floating_electrode_count,
            unpinned_piezo_component_count,
        }),
        legacy_mel_b1: None,
        legacy_mel_b2: None,
        legacy_mel_uniform_strain: None,
        delta_kc1_by_object,
        cubic_axes_by_object,
    })
}

// ---------------------------------------------------------------------------
// FEM Lowering (Multi-Domain Time/Relax, Eigenmodes & FrequencyResponse)
// ---------------------------------------------------------------------------

#[derive(Default)]
pub(crate) struct FemMechanicsLoweringOutput {
    pub magnetoelastic: Option<FemMagnetoelasticPlanIR>,
    pub mechanics: Option<FemMechanicalPlanIR>,
    pub delta_kc1_by_object: BTreeMap<String, f64>,
    pub cubic_axes_by_object: BTreeMap<String, [[f64; 3]; 2]>,
}

fn cell_volume_and_centroid(mesh: &MeshIR, cell_idx: usize) -> (f64, [f64; 3]) {
    let start = mesh.cells.offsets.get(cell_idx).copied().unwrap_or(0) as usize;
    let end = mesh.cells.offsets.get(cell_idx + 1).copied().unwrap_or(start as u32) as usize;
    if end <= start || end > mesh.cells.nodes.len() {
        return (0.0, [0.0; 3]);
    }
    let nodes = &mesh.cells.nodes[start..end];
    let mut total_vol = 0.0_f64;
    let mut wsum = [0.0_f64; 3];
    let mut accum_tet = |i0: u32, i1: u32, i2: u32, i3: u32| {
        let p0 = mesh.nodes[i0 as usize];
        let p1 = mesh.nodes[i1 as usize];
        let p2 = mesh.nodes[i2 as usize];
        let p3 = mesh.nodes[i3 as usize];
        let a = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let b = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let c = [p3[0] - p0[0], p3[1] - p0[1], p3[2] - p0[2]];
        let v = (dot3(a, cross3(b, c))).abs() / 6.0;
        total_vol += v;
        for d in 0..3 {
            wsum[d] += v * 0.25 * (p0[d] + p1[d] + p2[d] + p3[d]);
        }
    };
    match mesh.cells.types.get(cell_idx).copied() {
        Some(FemCellTypeIR::Tet4 | FemCellTypeIR::Tet10) if nodes.len() >= 4 => {
            accum_tet(nodes[0], nodes[1], nodes[2], nodes[3]);
        }
        Some(FemCellTypeIR::Prism6) if nodes.len() >= 6 => {
            accum_tet(nodes[0], nodes[1], nodes[2], nodes[3]);
            accum_tet(nodes[1], nodes[2], nodes[3], nodes[4]);
            accum_tet(nodes[2], nodes[3], nodes[4], nodes[5]);
        }
        Some(FemCellTypeIR::Hex8) if nodes.len() >= 8 => {
            accum_tet(nodes[0], nodes[1], nodes[3], nodes[4]);
            accum_tet(nodes[1], nodes[2], nodes[3], nodes[6]);
            accum_tet(nodes[4], nodes[5], nodes[6], nodes[1]);
            accum_tet(nodes[4], nodes[6], nodes[7], nodes[3]);
            accum_tet(nodes[1], nodes[3], nodes[4], nodes[6]);
        }
        Some(FemCellTypeIR::Pyramid5) if nodes.len() >= 5 => {
            accum_tet(nodes[0], nodes[1], nodes[2], nodes[4]);
            accum_tet(nodes[0], nodes[2], nodes[3], nodes[4]);
        }
        _ => {}
    }
    if total_vol > 0.0 {
        (
            total_vol,
            [
                wsum[0] / total_vol,
                wsum[1] / total_vol,
                wsum[2] / total_vol,
            ],
        )
    } else {
        let mut avg = [0.0_f64; 3];
        let mut cnt = 0usize;
        for &nid in nodes {
            if let Some(&p) = mesh.nodes.get(nid as usize) {
                for d in 0..3 {
                    avg[d] += p[d];
                }
                cnt += 1;
            }
        }
        if cnt > 0 {
            let inv = 1.0 / (cnt as f64);
            (0.0, [avg[0] * inv, avg[1] * inv, avg[2] * inv])
        } else {
            (0.0, [0.0; 3])
        }
    }
}

fn cell_faces_nodes(cell_type: FemCellTypeIR, nodes: &[u32]) -> Vec<Vec<u32>> {
    match cell_type {
        FemCellTypeIR::Tet4 | FemCellTypeIR::Tet10 if nodes.len() >= 4 => vec![
            vec![nodes[0], nodes[1], nodes[2]],
            vec![nodes[0], nodes[1], nodes[3]],
            vec![nodes[0], nodes[2], nodes[3]],
            vec![nodes[1], nodes[2], nodes[3]],
        ],
        FemCellTypeIR::Hex8 if nodes.len() >= 8 => vec![
            vec![nodes[0], nodes[1], nodes[2], nodes[3]],
            vec![nodes[4], nodes[5], nodes[6], nodes[7]],
            vec![nodes[0], nodes[1], nodes[5], nodes[4]],
            vec![nodes[1], nodes[2], nodes[6], nodes[5]],
            vec![nodes[2], nodes[3], nodes[7], nodes[6]],
            vec![nodes[3], nodes[0], nodes[4], nodes[7]],
        ],
        FemCellTypeIR::Prism6 if nodes.len() >= 6 => vec![
            vec![nodes[0], nodes[1], nodes[2]],
            vec![nodes[3], nodes[4], nodes[5]],
            vec![nodes[0], nodes[1], nodes[4], nodes[3]],
            vec![nodes[1], nodes[2], nodes[5], nodes[4]],
            vec![nodes[2], nodes[0], nodes[3], nodes[5]],
        ],
        FemCellTypeIR::Pyramid5 if nodes.len() >= 5 => vec![
            vec![nodes[0], nodes[1], nodes[2], nodes[3]],
            vec![nodes[0], nodes[1], nodes[4]],
            vec![nodes[1], nodes[2], nodes[4]],
            vec![nodes[2], nodes[3], nodes[4]],
            vec![nodes[3], nodes[0], nodes[4]],
        ],
        _ => Vec::new(),
    }
}

fn polygon_face_area(mesh: &MeshIR, face_nodes: &[u32]) -> f64 {
    if face_nodes.len() < 3 {
        return 0.0;
    }
    let Some(&p0) = mesh.nodes.get(face_nodes[0] as usize) else {
        return 0.0;
    };
    let mut area = 0.0_f64;
    for k in 1..(face_nodes.len() - 1) {
        let (Some(&p1), Some(&p2)) = (
            mesh.nodes.get(face_nodes[k] as usize),
            mesh.nodes.get(face_nodes[k + 1] as usize),
        ) else {
            return 0.0;
        };
        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        area += 0.5 * norm3(cross3(e1, e2));
    }
    area
}

fn polygon_face_area_centroid_normal(
    mesh: &MeshIR,
    face_nodes: &[u32],
    interior_ref: [f64; 3],
) -> (f64, [f64; 3], [f64; 3]) {
    if face_nodes.len() < 3 {
        return (0.0, [0.0; 3], [0.0, 0.0, 1.0]);
    }
    let Some(&p0) = mesh.nodes.get(face_nodes[0] as usize) else {
        return (0.0, [0.0; 3], [0.0, 0.0, 1.0]);
    };
    let mut total_area = 0.0_f64;
    let mut wcenter = [0.0_f64; 3];
    let mut vec_area = [0.0_f64; 3];
    for k in 1..(face_nodes.len() - 1) {
        let (Some(&p1), Some(&p2)) = (
            mesh.nodes.get(face_nodes[k] as usize),
            mesh.nodes.get(face_nodes[k + 1] as usize),
        ) else {
            return (0.0, [0.0; 3], [0.0, 0.0, 1.0]);
        };
        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let cr = cross3(e1, e2);
        let tri_area = 0.5 * norm3(cr);
        total_area += tri_area;
        for d in 0..3 {
            wcenter[d] += tri_area * (p0[d] + p1[d] + p2[d]) / 3.0;
            vec_area[d] += 0.5 * cr[d];
        }
    }
    if total_area <= 0.0 {
        return (0.0, p0, [0.0, 0.0, 1.0]);
    }
    let centroid = [
        wcenter[0] / total_area,
        wcenter[1] / total_area,
        wcenter[2] / total_area,
    ];
    let mut normal = normalize3(vec_area);
    let to_interior = [
        interior_ref[0] - centroid[0],
        interior_ref[1] - centroid[1],
        interior_ref[2] - centroid[2],
    ];
    if dot3(normal, to_interior) > 0.0 {
        normal = [-normal[0], -normal[1], -normal[2]];
    }
    (total_area, centroid, normal)
}

pub(crate) fn lower_fem_v2_mechanics(
    problem: &ProblemIR,
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
    mesh_parts: &[FemMeshPartIR],
    fe_order: u32,
    force_spectral_quasistatic: bool,
) -> Result<FemMechanicsLoweringOutput, PlanError> {
    if !force_spectral_quasistatic && problem.study.disables_mechanics() {
        return Ok(FemMechanicsLoweringOutput::default());
    }
    validate_deferred_v2_1_flags_and_gpu(problem)?;

    let rows = build_resolved_materials(problem)?;
    let mut materials: Vec<ResolvedElasticMaterialPlanIR> =
        rows.iter().map(|r| r.resolved.clone()).collect();
    let policy = checked_mechanical_policy(problem)?;
    if !matches!(policy.mechanical_layout.as_deref(), None | Some("auto")) {
        return Err(PlanError {
            reasons: vec!["mechanical_layout selects an FDM grid and is unavailable for FEM".into()],
        });
    }
    let (kinematics, nonlinear_solver) = resolve_v22_kinematics_and_nonlinear_solver(
        problem,
        &policy,
        &mut materials,
        force_spectral_quasistatic,
    )?;
    let has_finite_strain_magnetostriction = materials.iter().any(|mat| {
        if !mat.is_ferromagnet || mat.kinematics != ElasticKinematicsIR::GreenLagrange {
            return false;
        }
        match mat.magnetostriction_law.as_ref() {
            Some(MagnetostrictionLawIR::Cubic { b1, b2, .. }) => *b1 != 0.0 || *b2 != 0.0,
            Some(MagnetostrictionLawIR::Isotropic { lambda_s, .. }) => *lambda_s != 0.0,
            Some(MagnetostrictionLawIR::Hexagonal {
                b1_pa,
                b2_pa,
                b3_pa,
                b4_pa,
                ..
            }) => *b1_pa != 0.0 || *b2_pa != 0.0 || *b3_pa != 0.0 || *b4_pa != 0.0,
            None => false,
        }
    });
    if has_finite_strain_magnetostriction {
        return Err(PlanError {
            reasons: vec![
                "green_lagrange_incompatible_with_magnetostriction: FEM Green-Lagrange mechanics cannot be combined with active magnetostriction; use small_strain kinematics or disable the coupling"
                    .to_string(),
            ],
        });
    }
    let propagated_axes_by_mat: Vec<Option<[[f64; 3]; 2]>> =
        rows.iter().map(|r| r.propagated_cubic_axes).collect();
    if materials.is_empty() {
        return Err(PlanError {
            reasons: vec![
                "fem_mechanics_requires_elasticity_modules: at least one ObjectElasticityModuleIR is required"
                    .to_string(),
            ],
        });
    }

    // Map mesh cells -> elastic material index (strictly excluding air elements!).
    let cell_count = mesh.cells.types.len();
    let mut air_markers: BTreeSet<u32> = BTreeSet::new();
    air_markers.insert(0);
    let mut air_cell_mask: Vec<bool> = vec![false; cell_count];
    for part in mesh_parts {
        if part.role == fullmag_ir::FemMeshPartRole::Air {
            match &part.element_selector {
                fullmag_ir::FemMeshPartSelector::ElementMarkerSet { markers } => {
                    air_markers.extend(markers.iter().copied());
                }
                fullmag_ir::FemMeshPartSelector::ElementRange { start, count } => {
                    let s = *start as usize;
                    let e = (s + *count as usize).min(cell_count);
                    for flag in &mut air_cell_mask[s..e] {
                        *flag = true;
                    }
                }
                _ => {}
            }
        }
    }
    for ci in 0..cell_count {
        if let Some(&marker) = mesh.element_markers.get(ci) {
            if air_markers.contains(&marker) {
                air_cell_mask[ci] = true;
            }
        }
    }

    let mut cell_to_mat: Vec<Option<usize>> = vec![None; cell_count];
    let mut alias_to_mat: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, mat) in materials.iter().enumerate() {
        for alias in object_aliases(problem, &mat.object_id, &mat.geometry_name) {
            alias_to_mat.insert(alias, idx);
        }
    }

    // 1. Match via object_segments (canonical shared-domain mapping for FM objects).
    for seg in object_segments {
        let matched = alias_to_mat
            .get(seg.object_id.as_str())
            .copied()
            .or_else(|| {
                seg.geometry_id
                    .as_deref()
                    .and_then(|gid| alias_to_mat.get(gid).copied())
            });
        if let Some(m_idx) = matched {
            let start = seg.element_start as usize;
            let end = (start + seg.element_count as usize).min(cell_count);
            for ci in start..end {
                if cell_to_mat[ci].is_none() && !air_cell_mask[ci] {
                    cell_to_mat[ci] = Some(m_idx);
                }
            }
        }
    }
    // 2. Match remaining unassigned non-air cells via mesh_parts (populates NM solids too).
    for part in mesh_parts {
        if part.role == fullmag_ir::FemMeshPartRole::Air {
            continue;
        }
        let matched = part
            .object_id
            .as_deref()
            .and_then(|oid| alias_to_mat.get(oid).copied())
            .or_else(|| {
                part.geometry_id
                    .as_deref()
                    .and_then(|gid| alias_to_mat.get(gid).copied())
            });
        if let Some(m_idx) = matched {
            match &part.element_selector {
                fullmag_ir::FemMeshPartSelector::ElementMarkerSet { markers } => {
                    let mset: BTreeSet<u32> = markers.iter().copied().collect();
                    for (ci, &marker) in mesh.element_markers.iter().enumerate() {
                        if ci < cell_count
                            && cell_to_mat[ci].is_none()
                            && !air_cell_mask[ci]
                            && mset.contains(&marker)
                        {
                            cell_to_mat[ci] = Some(m_idx);
                        }
                    }
                }
                fullmag_ir::FemMeshPartSelector::ElementRange { start, count } => {
                    let s = *start as usize;
                    let e = (s + *count as usize).min(cell_count);
                    for ci in s..e {
                        if cell_to_mat[ci].is_none() && !air_cell_mask[ci] {
                            cell_to_mat[ci] = Some(m_idx);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    // 3. Match remaining unassigned non-air cells via fem_domain_mesh_asset region/object markers.
    if let Some(domain_asset) = problem
        .geometry_assets
        .as_ref()
        .and_then(|a| a.fem_domain_mesh_asset.as_ref())
    {
        let mut marker_to_mat: BTreeMap<u32, usize> = BTreeMap::new();
        for rm in domain_asset
            .region_markers
            .iter()
            .chain(domain_asset.object_region_markers.iter())
        {
            if !air_markers.contains(&rm.marker) {
                if let Some(&m_idx) = alias_to_mat.get(rm.geometry_name.as_str()) {
                    marker_to_mat.entry(rm.marker).or_insert(m_idx);
                }
            }
        }
        for ci in 0..cell_count {
            if cell_to_mat[ci].is_some() || air_cell_mask[ci] {
                continue;
            }
            if let Some(&marker) = mesh.element_markers.get(ci) {
                if let Some(&m_idx) = marker_to_mat.get(&marker) {
                    cell_to_mat[ci] = Some(m_idx);
                }
            }
        }
    }
    // 4. Fallback for single-body mesh assets (all non-air cells belong to the single elastic object).
    if cell_to_mat.iter().all(Option::is_none) && materials.len() == 1 {
        for ci in 0..cell_count {
            if !air_cell_mask[ci] {
                cell_to_mat[ci] = Some(0);
            }
        }
    }

    // Inspect cell families per mechanical object (Tet4/Tet10 locking & MITC6/EAS-1 policy, 06 §3.3).
    let mut use_mitc6_ans_eas = false;
    let mut use_b_bar_sri = false;
    let mut mat_cell_counts = vec![0usize; materials.len()];
    let mut mat_has_tet = vec![false; materials.len()];
    let mut mat_has_tet4 = vec![false; materials.len()];
    let mut mat_has_tet10 = vec![false; materials.len()];

    let mut glob_bmin = [f64::INFINITY; 3];
    let mut glob_bmax = [f64::NEG_INFINITY; 3];
    let mut obj_bmin = vec![[f64::INFINITY; 3]; materials.len()];
    let mut obj_bmax = vec![[f64::NEG_INFINITY; 3]; materials.len()];
    for ci in 0..cell_count {
        let Some(m_idx) = cell_to_mat[ci] else {
            continue;
        };
        mat_cell_counts[m_idx] += 1;
        match mesh.cells.types[ci] {
            FemCellTypeIR::Tet4 => {
                mat_has_tet[m_idx] = true;
                if fe_order >= 2 {
                    mat_has_tet10[m_idx] = true;
                } else {
                    mat_has_tet4[m_idx] = true;
                }
            }
            FemCellTypeIR::Tet10 => {
                mat_has_tet[m_idx] = true;
                mat_has_tet10[m_idx] = true;
            }
            FemCellTypeIR::Prism6 | FemCellTypeIR::Hex8 => {
                if fe_order <= 1 {
                    use_mitc6_ans_eas = true;
                }
            }
            FemCellTypeIR::Pyramid5 => {}
        }
        let start = mesh.cells.offsets.get(ci).copied().unwrap_or(0) as usize;
        let end = mesh.cells.offsets.get(ci + 1).copied().unwrap_or(start as u32) as usize;
        for &node_id in &mesh.cells.nodes[start..end.min(mesh.cells.nodes.len())] {
            if let Some(&pos) = mesh.nodes.get(node_id as usize) {
                for a in 0..3 {
                    glob_bmin[a] = glob_bmin[a].min(pos[a]);
                    glob_bmax[a] = glob_bmax[a].max(pos[a]);
                    obj_bmin[m_idx][a] = obj_bmin[m_idx][a].min(pos[a]);
                    obj_bmax[m_idx][a] = obj_bmax[m_idx][a].max(pos[a]);
                }
            }
        }
    }

    let mut errors = Vec::new();
    let mut use_taylor_hood_p2_p1 = false;
    for (idx, mat) in materials.iter().enumerate() {
        if mat_cell_counts[idx] == 0 {
            errors.push(format!(
                "fem_elastic_object_unmapped_zero_cells: elastic object '{}' (geometry '{}') mapped to 0 mesh cells; ensure the shared-domain FEM mesh includes non-air elements and region_markers for every declared elastic body",
                mat.object_id, mat.geometry_name
            ));
            continue;
        }
        if mat_has_tet[idx] && mat.nu_eff >= 0.499 {
            use_taylor_hood_p2_p1 = true;
        }
    }
    let displacement_order: u32 = if use_taylor_hood_p2_p1 {
        if kinematics == ElasticKinematicsIR::GreenLagrange {
            errors.push(
                "green_lagrange_incompressible_mixed_up_unsupported: finite-strain green_lagrange kinematics cannot be combined with linear Taylor-Hood P2/P1 mixed u-p (nu_eff >= 0.499)"
                    .to_string(),
            );
        }
        use_b_bar_sri = false;
        use_mitc6_ans_eas = false;
        2
    } else {
        for (idx, mat) in materials.iter().enumerate() {
            if mat_cell_counts[idx] == 0 {
                continue;
            }
            let nu = mat.nu_eff;
            if mat_has_tet4[idx] && nu >= 0.48 {
                errors.push(format!(
                    "tet4_volumetric_locking_blocked_for_nu_ge_0_48: object '{}' has nu_eff={nu:.5} >= 0.48 on linear tet4 elements; upgrade to order=2 (Tet10 with B-bar/SRI) or Prism6/Hex8",
                    mat.object_id
                ));
            } else if mat_has_tet10[idx]
                && nu > 0.45
                && nu < 0.499
                && kinematics != ElasticKinematicsIR::GreenLagrange
            {
                use_b_bar_sri = true;
            }
        }
        if kinematics == ElasticKinematicsIR::GreenLagrange {
            use_mitc6_ans_eas = false;
            use_b_bar_sri = false;
        }
        fe_order.clamp(1, 2)
    };
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    // Build FEM face-bonded connected components (P1.6):
    // Merge elements into the same rigid-body component ONLY when they share a non-degenerate
    // face (>= 3 non-collinear shared/coincident vertices with area > 1e-24 m^2).
    // Tight tolerance (1e-11 * diag) matches split-node conformal interfaces without bridging real gaps!
    let diag = ((glob_bmax[0] - glob_bmin[0]).powi(2)
        + (glob_bmax[1] - glob_bmin[1]).powi(2)
        + (glob_bmax[2] - glob_bmin[2]).powi(2))
    .sqrt();
    let coord_tol = if diag.is_finite() && diag > 0.0 {
        (diag * 1e-11).max(1e-20)
    } else {
        1e-18
    };
    let face_tol = if diag.is_finite() && diag > 0.0 {
        (diag * 1e-6).max(1e-15)
    } else {
        1e-12
    };
    let quantize_coord = |p: [f64; 3]| -> [i64; 3] {
        [
            (p[0] / coord_tol).round() as i64,
            (p[1] / coord_tol).round() as i64,
            (p[2] / coord_tol).round() as i64,
        ]
    };

    let mut cell_dsu = DisjointSet::new(cell_count);
    let mut face_owners: BTreeMap<Vec<[i64; 3]>, (usize, Vec<u32>, usize)> = BTreeMap::new();
    let mut inter_mat_contacts: BTreeMap<(usize, usize), ([f64; 3], u64)> = BTreeMap::new();
    for ci in 0..cell_count {
        let Some(cur_mat) = cell_to_mat[ci] else {
            continue;
        };
        let start = mesh.cells.offsets.get(ci).copied().unwrap_or(0) as usize;
        let end = mesh.cells.offsets.get(ci + 1).copied().unwrap_or(start as u32) as usize;
        let nodes = &mesh.cells.nodes[start..end.min(mesh.cells.nodes.len())];
        for face in cell_faces_nodes(mesh.cells.types[ci], nodes) {
            if polygon_face_area(mesh, &face) <= 1e-24 {
                continue;
            }
            let mut qverts: Vec<[i64; 3]> = face
                .iter()
                .filter_map(|&nid| mesh.nodes.get(nid as usize).map(|&p| quantize_coord(p)))
                .collect();
            qverts.sort_unstable();
            qverts.dedup();
            if qverts.len() < 3 {
                continue;
            }
            if let Some((prev_ci, prev_face, count)) = face_owners.get_mut(&qverts) {
                cell_dsu.union(*prev_ci, ci);
                *count += 1;
                if let Some(prev_mat) = cell_to_mat[*prev_ci] {
                    if prev_mat != cur_mat {
                        let (lo_mat, hi_mat, lo_cell) = if prev_mat < cur_mat {
                            (prev_mat, cur_mat, *prev_ci)
                        } else {
                            (cur_mat, prev_mat, ci)
                        };
                        let (_, lo_centroid) = cell_volume_and_centroid(mesh, lo_cell);
                        let (area, _, normal_lo_to_hi) =
                            polygon_face_area_centroid_normal(mesh, prev_face, lo_centroid);
                        let entry = inter_mat_contacts
                            .entry((lo_mat, hi_mat))
                            .or_insert(([0.0; 3], 0u64));
                        for a in 0..3 {
                            entry.0[a] += area * normal_lo_to_hi[a];
                        }
                        entry.1 += 1;
                    }
                }
            } else {
                face_owners.insert(qverts, (ci, face, 1));
            }
        }
    }

    let mut root_to_comp_idx: BTreeMap<usize, usize> = BTreeMap::new();
    let mut comp_cells: Vec<Vec<usize>> = Vec::new();
    let mut cell_to_comp: Vec<Option<usize>> = vec![None; cell_count];
    for ci in 0..cell_count {
        if cell_to_mat[ci].is_none() {
            continue;
        }
        let root = cell_dsu.find(ci);
        let comp_idx = *root_to_comp_idx.entry(root).or_insert_with(|| {
            let idx = comp_cells.len();
            comp_cells.push(Vec::new());
            idx
        });
        comp_cells[comp_idx].push(ci);
        cell_to_comp[ci] = Some(comp_idx);
    }

    let mut components: Vec<MechanicalComponentInfo> = Vec::with_capacity(comp_cells.len());
    let mut vertex_components: BTreeMap<[i64; 3], (BTreeSet<usize>, [f64; 3])> = BTreeMap::new();
    let mut cell_centroids = vec![[0.0_f64; 3]; cell_count];
    for (comp_idx, cells) in comp_cells.iter().enumerate() {
        let mut mat_vols: BTreeMap<usize, f64> = BTreeMap::new();
        let mut total_vol = 0.0_f64;
        let mut weighted_center = [0.0_f64; 3];
        let mut bmin = [f64::INFINITY; 3];
        let mut bmax = [f64::NEG_INFINITY; 3];

        for &ci in cells {
            let m_idx = cell_to_mat[ci].expect("active mechanical cell");
            let (vol_raw, c_center) = cell_volume_and_centroid(mesh, ci);
            let vol = vol_raw.max(1e-30);
            cell_centroids[ci] = c_center;
            *mat_vols.entry(m_idx).or_insert(0.0) += vol;
            total_vol += vol;
            for a in 0..3 {
                weighted_center[a] += vol * c_center[a];
            }

            let start = mesh.cells.offsets.get(ci).copied().unwrap_or(0) as usize;
            let end = mesh.cells.offsets.get(ci + 1).copied().unwrap_or(start as u32) as usize;
            let nodes = &mesh.cells.nodes[start..end.min(mesh.cells.nodes.len())];
            for &nid in nodes {
                if let Some(&pos) = mesh.nodes.get(nid as usize) {
                    for a in 0..3 {
                        bmin[a] = bmin[a].min(pos[a]);
                        bmax[a] = bmax[a].max(pos[a]);
                    }
                    let qk = quantize_coord(pos);
                    let entry = vertex_components
                        .entry(qk)
                        .or_insert_with(|| (BTreeSet::new(), pos));
                    entry.0.insert(comp_idx);
                }
            }
        }
        let centroid = if total_vol > 0.0 {
            [
                weighted_center[0] / total_vol,
                weighted_center[1] / total_vol,
                weighted_center[2] / total_vol,
            ]
        } else {
            [
                0.5 * (bmin[0] + bmax[0]),
                0.5 * (bmin[1] + bmax[1]),
                0.5 * (bmin[2] + bmax[2]),
            ]
        };
        let member_indices: Vec<usize> = mat_vols.keys().copied().collect();
        components.push(MechanicalComponentInfo {
            material_volumes: mat_vols,
            centroid,
            bbox: (bmin, bmax),
            member_indices,
        });
    }

    // Reconstruct exact exterior mechanical boundary facets (owner count == 1 on Omega_mech),
    // validate Periodic pairs against mesh.periodic_boundary_pairs / periodic_node_pairs,
    // and strictly validate & resolve all mechanical BCs against concrete exposed facets.
    let mut all_boundary_facets: Vec<FemMechanicalBoundaryFacet> = Vec::new();
    for (qverts, (ci, face_nodes, count)) in face_owners {
        if count != 1 {
            continue;
        }
        let (Some(comp_idx), Some(mat_idx)) = (cell_to_comp[ci], cell_to_mat[ci]) else {
            continue;
        };
        let (area, centroid, normal) =
            polygon_face_area_centroid_normal(mesh, &face_nodes, cell_centroids[ci]);
        if area <= 1e-24 {
            continue;
        }
        all_boundary_facets.push(FemMechanicalBoundaryFacet {
            comp_idx,
            mat_idx,
            face_nodes,
            qverts,
            normal,
            area,
            centroid,
        });
    }
    let fem_periodic =
        resolve_fem_periodic_bcs(problem, mesh, &all_boundary_facets, face_tol, coord_tol)?;

    let mut exposed_faces: Vec<ExposedBoundaryFace> = Vec::with_capacity(all_boundary_facets.len());
    for facet in all_boundary_facets {
        if fem_periodic.seam_face_keys.contains(&facet.qverts) {
            continue;
        }
        let mut object_face_mask = [false; 6];
        let mut global_face_mask = [false; 6];
        for f in 0..6 {
            if dot3(facet.normal, CARDINAL_NORMALS[f]) <= 0.9 {
                continue;
            }
            let axis = f / 2;
            let is_max = (f % 2) == 1;
            let obj_target = if is_max {
                obj_bmax[facet.mat_idx][axis]
            } else {
                obj_bmin[facet.mat_idx][axis]
            };
            let glob_target = if is_max {
                glob_bmax[axis]
            } else {
                glob_bmin[axis]
            };
            object_face_mask[f] = facet.face_nodes.iter().all(|&nid| {
                mesh.nodes
                    .get(nid as usize)
                    .is_some_and(|p| (p[axis] - obj_target).abs() <= face_tol)
            });
            global_face_mask[f] = facet.face_nodes.iter().all(|&nid| {
                mesh.nodes
                    .get(nid as usize)
                    .is_some_and(|p| (p[axis] - glob_target).abs() <= face_tol)
            });
        }
        let vertex_keys: Vec<[i64; 3]> = facet
            .qverts
            .into_iter()
            .map(|vk| {
                fem_periodic
                    .canonical_vertex_map
                    .get(&vk)
                    .copied()
                    .unwrap_or(vk)
            })
            .collect();
        exposed_faces.push(ExposedBoundaryFace {
            comp_idx: facet.comp_idx,
            mat_idx: facet.mat_idx,
            normal: facet.normal,
            area: facet.area,
            centroid: facet.centroid,
            object_face_mask,
            global_face_mask,
            vertex_keys,
        });
    }
    let mat_aliases: Vec<BTreeSet<String>> = materials
        .iter()
        .map(|m| object_aliases(problem, &m.object_id, &m.geometry_name))
        .collect();
    let resolved_bcs = validate_and_resolve_concrete_mechanical_bcs(
        problem,
        &exposed_faces,
        &mat_aliases,
        fem_periodic.periodic_axis_vecs,
    )?;

    let material_ids: Vec<&str> = materials.iter().map(|m| m.object_id.as_str()).collect();
    let boundary_conditions = resolve_fem_bc_surfaces(
        &problem.mechanical_bcs, &resolved_bcs.matched_faces_by_bc, &exposed_faces, &mat_aliases,
        &material_ids,
    )?;

    // Collect shared-vertex contact hinges between distinct face-bonded components.
    // Single-point contact -> 3 translation constraints (12 - 3 = 9 RBMs);
    // Single-edge contact -> 5 constraints (12 - 5 = 7 RBMs).
    let mut shared_contacts: Vec<SharedContactPoint> = Vec::new();
    for (comp_set, point) in vertex_components.values() {
        if comp_set.len() >= 2 {
            let list: Vec<usize> = comp_set.iter().copied().collect();
            let first = list[0];
            for &other in &list[1..] {
                shared_contacts.push(SharedContactPoint {
                    comp_a: first,
                    comp_b: other,
                    point: *point,
                });
            }
        }
    }

    // Determine FEM mechanical mode, time scheme, and linear solver.
    let mechanical_interfaces = resolve_fem_mechanical_interfaces(
        problem,
        &materials,
        &mat_aliases,
        &inter_mat_contacts,
    )?;
    if let Some(rho) = policy.rho_inf {
        if !rho.is_finite() || !(0.0..=1.0).contains(&rho) {
            return Err(PlanError {
                reasons: vec![format!(
                    "fem_mechanical_rho_inf_invalid: mechanical_policy.rho_inf={rho} must be finite and lie in [0.0, 1.0]"
                )],
            });
        }
    }
    let (mode, time_scheme, max_picard_iterations, picard_tolerance, mechanical_dt) =
        if force_spectral_quasistatic {
            (
                FemMechanicalModeIR::QuasistaticElasticity,
                FemMechanicalTimeSchemeIR::Quasistatic,
                Some(50),
                Some(1e-10),
                None,
            )
        } else {
            match problem.study.mechanics() {
                Some(MechanicsIR::Disabled) => return Ok(FemMechanicsLoweringOutput::default()),
                Some(MechanicsIR::PrescribedStrain) => (
                    FemMechanicalModeIR::PrescribedStrain,
                    FemMechanicalTimeSchemeIR::PrescribedStrain,
                    None,
                    None,
                    None,
                ),
                Some(MechanicsIR::QuasistaticElasticity {
                    max_picard_iterations,
                    picard_tolerance,
                }) => (
                    FemMechanicalModeIR::QuasistaticElasticity,
                    FemMechanicalTimeSchemeIR::Quasistatic,
                    Some(*max_picard_iterations),
                    Some(*picard_tolerance),
                    None,
                ),
                Some(MechanicsIR::Elastodynamics { mechanical_dt }) => {
                    let scheme = match policy.mechanical_scheme.as_deref() {
                        Some("central_difference" | "verlet") => {
                            FemMechanicalTimeSchemeIR::CentralDifference
                        }
                        Some("generalized_alpha" | "newmark" | "auto") | None => {
                            FemMechanicalTimeSchemeIR::GeneralizedAlpha
                        }
                        Some(other) => {
                            return Err(PlanError {
                                reasons: vec![format!(
                                    "fem_mechanical_scheme_unsupported: mechanical_scheme='{other}' is not supported on backend='fem'; use 'auto', 'generalized_alpha', or 'central_difference'"
                                )],
                            });
                        }
                    };
                    (
                        FemMechanicalModeIR::Elastodynamics,
                        scheme,
                        None,
                        None,
                        *mechanical_dt,
                    )
                }
                None => (
                    FemMechanicalModeIR::QuasistaticElasticity,
                    FemMechanicalTimeSchemeIR::Quasistatic,
                    Some(50),
                    Some(1e-10),
                    None,
                ),
            }
        };

    if policy.rho_inf.is_some() && time_scheme != FemMechanicalTimeSchemeIR::GeneralizedAlpha {
        return Err(PlanError {
            reasons: vec!["rho_inf requires FEM generalized_alpha elastodynamics".into()],
        });
    }

    validate_module_loads(
        &problem.mechanical_loads,
        mode == FemMechanicalModeIR::PrescribedStrain,
        fullmag_ir::BackendTarget::Fem,
    )?;

    if kinematics == ElasticKinematicsIR::GreenLagrange {
        if let Some(index) = problem.mechanical_loads.iter().position(|load| {
            matches!(load, MechanicalLoadIR::PrescribedStress { .. })
        }) {
            return Err(PlanError {
                reasons: vec![format!(
                    "mechanical_loads[{index}]: FEM Green-Lagrange prescribed_stress requires the PK2 load tangent"
                )],
            });
        }
    }

    if kinematics == ElasticKinematicsIR::GreenLagrange
        && mode == FemMechanicalModeIR::PrescribedStrain
    {
        return Err(PlanError {
            reasons: vec![
                "green_lagrange_incompatible_with_prescribed_strain: finite-strain green_lagrange kinematics cannot be paired with prescribed_strain mode"
                    .to_string(),
            ],
        });
    }
    if use_taylor_hood_p2_p1 && time_scheme == FemMechanicalTimeSchemeIR::CentralDifference {
        return Err(PlanError {
            reasons: vec![
                "taylor_hood_incompatible_with_explicit_central_difference: mixed Taylor-Hood P2/P1 mechanics is incompatible with explicit central_difference time stepping; use mechanical_scheme='generalized_alpha' or 'quasistatic'"
                    .to_string(),
            ],
        });
    }

    // Multi-component Fredholm equilibrium & rotational-torque contract (06 §1.6).
    let fredholm = evaluate_multicomponent_fredholm(
        problem,
        &materials,
        &propagated_axes_by_mat,
        &components,
        &shared_contacts,
        &exposed_faces,
        &resolved_bcs,
        mode == FemMechanicalModeIR::QuasistaticElasticity,
    )?;

    let total_dofs = mesh.nodes.len() * 3;
    let (requested_linear_solver, resolved_linear_solver) = match policy.mechanical_solver.as_deref()
    {
        Some("direct" | "direct_cudss_mkl") => (
            FemMechanicalSolverKindIR::DirectCudssMkl,
            FemMechanicalSolverKindIR::DirectCudssMkl,
        ),
        Some("iterative" | "pcg_boomeramg_rbm") => {
            if use_taylor_hood_p2_p1 {
                return Err(PlanError {
                    reasons: vec![
                        "taylor_hood_requires_symmetric_indefinite_direct_solver: mixed Taylor-Hood P2/P1 saddle-point mechanics cannot use SPD iterative solver pcg_boomeramg_rbm; use mechanical_solver='auto', 'direct_cudss_mkl', or 'mpi_superlu_dist_mumps'"
                            .to_string(),
                    ],
                });
            }
            (
                FemMechanicalSolverKindIR::PcgBoomeramgRbm,
                FemMechanicalSolverKindIR::PcgBoomeramgRbm,
            )
        }
        Some("mpi_direct" | "mpi_superlu_dist_mumps") => (
            FemMechanicalSolverKindIR::MpiSuperluDistMumps,
            FemMechanicalSolverKindIR::MpiSuperluDistMumps,
        ),
        Some("explicit_lumped_mass") => (
            FemMechanicalSolverKindIR::ExplicitLumpedMass,
            FemMechanicalSolverKindIR::ExplicitLumpedMass,
        ),
        Some("auto") | None => {
            let resolved = match time_scheme {
                FemMechanicalTimeSchemeIR::CentralDifference
                | FemMechanicalTimeSchemeIR::PrescribedStrain => {
                    FemMechanicalSolverKindIR::ExplicitLumpedMass
                }
                FemMechanicalTimeSchemeIR::Quasistatic
                | FemMechanicalTimeSchemeIR::GeneralizedAlpha => {
                    if use_taylor_hood_p2_p1
                        || materials.iter().any(|m| m.piezoelectric.is_some())
                        || total_dofs <= 150_000
                    {
                        FemMechanicalSolverKindIR::DirectCudssMkl
                    } else {
                        FemMechanicalSolverKindIR::PcgBoomeramgRbm
                    }
                }
            };
            (FemMechanicalSolverKindIR::Auto, resolved)
        }
        Some(other) => {
            return Err(PlanError {
                reasons: vec![format!(
                    "fem_mechanical_solver_unsupported: mechanical_solver='{other}' is not recognized on backend='fem'"
                )],
            });
        }
    };

    // Manual FEM scheme/solver compatibility guard (P2.2).
    if requested_linear_solver != FemMechanicalSolverKindIR::Auto {
        let scheme_is_explicit = matches!(
            time_scheme,
            FemMechanicalTimeSchemeIR::CentralDifference
                | FemMechanicalTimeSchemeIR::PrescribedStrain
        );
        if scheme_is_explicit
            && requested_linear_solver != FemMechanicalSolverKindIR::ExplicitLumpedMass
        {
            return Err(PlanError {
                reasons: vec![format!(
                    "fem_incompatible_mechanical_scheme_and_solver: explicit FEM scheme {:?} cannot use linear solver {:?}; omit mechanical_solver ('auto') or specify 'explicit_lumped_mass'",
                    time_scheme, requested_linear_solver
                )],
            });
        }
        if !scheme_is_explicit
            && requested_linear_solver == FemMechanicalSolverKindIR::ExplicitLumpedMass
        {
            return Err(PlanError {
                reasons: vec![format!(
                    "fem_incompatible_mechanical_scheme_and_solver: implicit/quasistatic FEM scheme {:?} requires a linear solver and cannot use 'explicit_lumped_mass'",
                    time_scheme
                )],
            });
        }
    }

    let acoustic_drives = resolve_acoustic_drives(problem)?;
    let (thermal_temperature_k, thermal_rng_seed) = resolve_thermal_bath(problem);
    let absorbing_boundaries = resolve_absorbing_layers(problem, &rows, fullmag_ir::BackendTarget::Fem)?;
    let mech_object_ids: Vec<String> = materials.iter().map(|m| m.object_id.clone()).collect();

    // Synthesize backward-compatible primary body/material/law fields from first FM (or first) object.
    let primary_idx = materials
        .iter()
        .position(|m| m.is_ferromagnet && m.magnetostriction_law.is_some())
        .or_else(|| materials.iter().position(|m| m.is_ferromagnet))
        .unwrap_or(0);
    let primary = &materials[primary_idx];
    if mode == FemMechanicalModeIR::PrescribedStrain
        && (!matches!(primary.magnetostriction_law.as_ref(), Some(MagnetostrictionLawIR::Cubic { .. }))
            || problem.magnetoelastic_modules.len() != 1)
    {
        return Err(PlanError {
            reasons: vec!["one-way FEM requires one cubic magnetoelastic module".into()],
        });
    }
    let primary_cryst = &rows[primary_idx].c_cryst;
    let primary_body = ElasticBodyIR {
        name: primary.object_id.clone(),
        geometry: primary.geometry_name.clone(),
        elastic_material: primary.object_id.clone(),
    };
    let primary_material = ElasticMaterialIR {
        name: primary.object_id.clone(),
        c11: primary_cryst[0][0],
        c12: primary_cryst[0][1],
        c44: primary_cryst[3][3],
        density: primary.density_kg_m3,
        mechanical_damping: match primary.damping {
            MechanicalDampingIR::MassProportional { eta_m_per_s }
            | MechanicalDampingIR::Combined { eta_m_per_s, .. } => Some(eta_m_per_s),
            MechanicalDampingIR::Rayleigh { alpha_r_per_s, .. } => Some(alpha_r_per_s),
            _ => None,
        },
    };
    let primary_law = primary
        .magnetostriction_law
        .clone()
        .unwrap_or(MagnetostrictionLawIR::Cubic {
            name: format!("{}:none", primary.object_id),
            b1: 0.0,
            b2: 0.0,
        });

    let fem_mel_compat = primary.magnetostriction_law.as_ref().and_then(|law| match law {
        MagnetostrictionLawIR::Cubic { b1, b2, .. } => Some(FemMagnetoelasticPlanIR {
            b1: *b1,
            b2: *b2,
            prescribed_strain: problem.mechanical_loads.iter().find_map(|load| {
                if let MechanicalLoadIR::PrescribedStrain { strain } = load {
                    Some(*strain)
                } else {
                    None
                }
            }),
        }),
        _ => None,
    });

    let mut delta_kc1_by_object = BTreeMap::new();
    let mut cubic_axes_by_object = BTreeMap::new();
    for (idx, m) in materials.iter().enumerate() {
        if m.is_ferromagnet && m.delta_kc1_ms_j_m3 != 0.0 {
            for alias in object_aliases(problem, &m.object_id, &m.geometry_name) {
                delta_kc1_by_object.insert(alias.clone(), m.delta_kc1_ms_j_m3);
                if let Some(axes) = propagated_axes_by_mat[idx] {
                    cubic_axes_by_object.insert(alias, axes);
                }
            }
        }
    }

    let has_piezoelectricity = materials.iter().any(|m| m.piezoelectric.is_some());
    let (electric_bcs, floating_electrode_count, unpinned_piezo_component_count) =
        resolve_electric_bcs_and_gauge(problem, &materials, &mat_aliases, &components)?;
    let potential_order = if has_piezoelectricity {
        displacement_order
    } else {
        1
    };

    Ok(FemMechanicsLoweringOutput {
        magnetoelastic: fem_mel_compat,
        mechanics: Some(FemMechanicalPlanIR {
            mode,
            body: primary_body,
            elastic_material: primary_material,
            magnetostriction_law: primary_law,
            mech_object_ids,
            boundary_conditions,
            loads: problem.mechanical_loads.clone(),
            same_mesh_only: true,
            max_picard_iterations,
            picard_tolerance,
            mechanical_dt,
            rho_inf: policy.rho_inf,
            materials_voigt_lab: materials,
            acoustic_drives,
            time_scheme,
            requested_linear_solver,
            resolved_linear_solver,
            use_mitc6_ans_eas,
            use_b_bar_sri,
            exclude_air_elements: true,
            free_component_count: fredholm.free_component_count,
            expected_rbm_nullspace_dim: fredholm.expected_rbm_nullspace_dim,
            thermal_temperature_k: thermal_temperature_k.unwrap_or(0.0),
            thermal_rng_seed: thermal_rng_seed.unwrap_or(0),
            absorbing_boundaries,
            displacement_order,
            use_taylor_hood_p2_p1,
            mechanical_interfaces,
            kinematics,
            nonlinear_solver,
            has_piezoelectricity,
            electric_bcs,
            floating_electrode_count,
            unpinned_piezo_component_count,
            potential_order,
        }),
        delta_kc1_by_object,
        cubic_axes_by_object,
    })
}
