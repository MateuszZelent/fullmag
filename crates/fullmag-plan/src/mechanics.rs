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
//! - Deferred v2.1 flags (`include_barnett_gyromagnetic`, `include_shape_rotation`),
//! - Certified `EquilibriumMechanicalStateIR` gate & forced-GPU fail-closed guard.

use fullmag_ir::{
    AnisotropyReferenceIR, AxisBoundary, ElasticBodyIR, ElasticMaterialIR,
    EnergyTermIR, EquilibriumMechanicalStateIR, FdmElastodynamicsPlanIR, FdmMechanicalLayoutIR,
    FdmMechanicalModeIR, FdmMechanicalSolverKindIR, FemCellTypeIR, FemMagnetoelasticPlanIR,
    FemMechanicalModeIR, FemMechanicalPlanIR, FemMechanicalSolverKindIR, FemMechanicalTimeSchemeIR,
    FemMeshPartIR, FemObjectSegmentIR, GeometryEntryIR, GridDimensions, InitialMagnetizationIR,
    MagnetIR, MagnetostrictionLawIR, MaterialIR, MechanicalBoundaryConditionIR,
    MechanicalDampingIR, MechanicalLoadIR, MechanicsIR, MeshIR,
    ObjectMagnetoelasticModuleIR, PhysicsObjectTypeIR, ProblemIR, ResolvedAcousticDrivePlanIR,
    ResolvedElasticMaterialPlanIR, ResolvedFdmMechanicalBcPlanIR, StiffnessTensorIR, StudyIR,
};
use std::collections::{BTreeMap, BTreeSet};

use crate::geometry::{extract_multilayer_geometry, ir_to_shape, shape_local_bounds};
use crate::util::runtime_requests_cuda;
use crate::PlanError;

pub(crate) type Mat3 = [[f64; 3]; 3];
pub(crate) type Mat6 = [[f64; 6]; 6];

const IDENTITY_3X3: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

// ---------------------------------------------------------------------------
// Predicates & Policy Extraction
// ---------------------------------------------------------------------------

pub(crate) fn problem_has_v2_mechanics(problem: &ProblemIR) -> bool {
    !problem.elasticity_modules.is_empty() || !problem.magnetoelastic_modules.is_empty()
}

pub(crate) fn problem_has_any_mechanics(problem: &ProblemIR) -> bool {
    problem_has_v2_mechanics(problem)
        || problem
            .energy_terms
            .iter()
            .any(|term| matches!(term, EnergyTermIR::Magnetoelastic { .. }))
}

pub(crate) fn problem_has_bidirectional_mechanics(problem: &ProblemIR) -> bool {
    match problem.study.mechanics() {
        Some(MechanicsIR::QuasistaticElasticity { .. } | MechanicsIR::Elastodynamics { .. }) => {
            true
        }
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
    problem
        .elasticity_modules
        .iter()
        .any(|module| module.thermal_bath_enabled)
}

#[derive(Debug, Clone, Default)]
pub(crate) struct MechanicalRuntimePolicy {
    pub mechanical_scheme: Option<String>,
    pub mechanical_solver: Option<String>,
    pub mechanical_layout: Option<String>,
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
    }
    policy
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
        if module.include_barnett_gyromagnetic {
            errors.push(format!(
                "barnett_gyromagnetic_deferred_to_v2_1: magnetoelastic_modules[{idx}] ('{}') requested include_barnett_gyromagnetic=true, which is deferred to v2.1",
                module.object_id
            ));
        }
        if module.include_shape_rotation {
            errors.push(format!(
                "shape_rotation_deferred_to_v2_1: magnetoelastic_modules[{idx}] ('{}') requested include_shape_rotation=true, which is deferred to v2.1",
                module.object_id
            ));
        }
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

/// Maximum of `lambda_max(Gamma(n_hat))` over `n_hat in S^2` (with local refinement).
pub(crate) fn spherical_max_christoffel(c: &Mat6) -> f64 {
    let scale = c
        .iter()
        .flatten()
        .fold(0.0_f64, |acc, &v| acc.max(v.abs()));
    if scale == 0.0 {
        return 0.0;
    }

    let mut best_val = 0.0_f64;
    let mut best_dir = [1.0, 0.0, 0.0];

    let mut eval = |dir: [f64; 3]| {
        let norm = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        if norm <= 0.0 {
            return;
        }
        let n = [dir[0] / norm, dir[1] / norm, dir[2] / norm];
        let val = sym_eigenvalues_3x3(&christoffel_matrix(c, n))[2];
        if val > best_val {
            best_val = val;
            best_dir = n;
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
        eval(dir);
    }

    // Deterministic dense upper-hemisphere grid (Gamma(-n) == Gamma(n)).
    let n_theta = 32usize;
    let n_phi = 64usize;
    for it in 1..=n_theta {
        let theta = (it as f64 / n_theta as f64) * std::f64::consts::FRAC_PI_2;
        let sin_t = theta.sin();
        let cos_t = theta.cos();
        for ip in 0..n_phi {
            let phi = (ip as f64 / n_phi as f64) * std::f64::consts::TAU;
            eval([sin_t * phi.cos(), sin_t * phi.sin(), cos_t]);
        }
    }

    // Coordinate pattern refinement on the unit sphere around `best_dir`.
    let mut step = 0.08_f64;
    for _ in 0..24 {
        let base = best_dir;
        let mut improved = false;
        // Construct two tangent vectors orthogonal to `base`.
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
            if val > best_val {
                best_val = val;
                best_dir = cand;
                improved = true;
            }
        }
        if !improved {
            step *= 0.5;
            if step < 1e-10 {
                break;
            }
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

pub(crate) fn effective_voigt_poisson_ratio(c: &Mat6) -> f64 {
    let k_v = ((c[0][0] + c[1][1] + c[2][2]) + 2.0 * (c[0][1] + c[0][2] + c[1][2])) / 9.0;
    let g_v = ((c[0][0] + c[1][1] + c[2][2]) - (c[0][1] + c[0][2] + c[1][2])
        + 3.0 * (c[3][3] + c[4][4] + c[5][5]))
        / 15.0;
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
    match *law {
        MagnetostrictionLawIR::Cubic { b1, b2, .. } => {
            (b2 * b2) / (2.0 * c44) - (b1 * b1) / (c11 - c12)
        }
        MagnetostrictionLawIR::Isotropic { lambda_s, .. } => {
            let b1 = -1.5 * lambda_s * (c11 - c12);
            let b2 = -3.0 * lambda_s * c44;
            (b2 * b2) / (2.0 * c44) - (b1 * b1) / (c11 - c12)
        }
        MagnetostrictionLawIR::Hexagonal { .. } => 0.0,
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

/// Conditional interface stabilizer `theta_c in (0, 1]` (03 §1.2, 06 §1.1).
///
/// Active ONLY when at least one adjacent shear modulus strictly reduces
/// `C_{aa,c}^{harm}` below `C'_{aa,c}` for `a in {3, 4, 5}` (Voigt 44, 55, 66).
pub(crate) fn compute_conditional_interface_theta(
    c_lab: &Mat6,
    adjacent_c_labs: &[&Mat6],
) -> (f64, bool) {
    let mut c_harm = [c_lab[3][3], c_lab[4][4], c_lab[5][5]];
    for adj in adjacent_c_labs {
        for (idx, a) in (3..6).enumerate() {
            let ca = c_lab[a][a];
            let cb = adj[a][a];
            if ca > 0.0 && cb > 0.0 {
                let h = 2.0 * ca * cb / (ca + cb);
                if h < c_harm[idx] {
                    c_harm[idx] = h;
                }
            }
        }
    }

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
            let is_shear_coupling = (r < 3 && s >= 3) || (r >= 3 && s < 3) || (r >= 3 && s >= 3 && r != s);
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

// ---------------------------------------------------------------------------
// Resolve Per-Object Elastic Material Table
// ---------------------------------------------------------------------------

struct MaterialBuildRow {
    resolved: ResolvedElasticMaterialPlanIR,
    c_lab: Mat6,
    c_cryst: Mat6,
    nu_max_xy_m2_s: f64,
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
        let km_norm = kelvin_mandel_norm(&c_lab);
        let max_gamma = spherical_max_christoffel(&c_lab);
        let v_max = (max_gamma / rho).max(0.0).sqrt();
        let v_max_km_upper = (km_norm / rho).max(0.0).sqrt();

        let (damping_lab, eta_lab) = rotate_damping_to_lab(&module.damping, &r, &c_lab);
        let nu_max = spherical_max_christoffel(&eta_lab) / rho;
        let nu_max_xy = horizontal_max_christoffel(&eta_lab) / rho;

        let c_z = christoffel_matrix(&c_lab, [0.0, 0.0, 1.0]);
        let alpha_z = (generalized_max_eig_3x3_diag(&c_z) / 1.80).max(1.0);

        let eta_z = christoffel_matrix(&eta_lab, [0.0, 0.0, 1.0]);
        let alpha_kv_z = (2.0 * generalized_max_eig_3x3_diag(&eta_z)).max(2.0);

        let nu_eff = effective_voigt_poisson_ratio(&c_lab);
        let is_fm = is_ferromagnet_object(problem, &module.object_id, &geometry_name);

        let mel = mel_by_object
            .get(module.object_id.as_str())
            .copied()
            .or_else(|| mel_by_object.get(geometry_name.as_str()).copied());
        let (magnetostriction_law, include_lattice_rotation, anisotropy_reference, delta_kc1_ms_j_m3) =
            if let Some(m) = mel {
                let dkc1 = compute_delta_kc1_ms(&c_cryst, &m.law, m.anisotropy_reference);
                (
                    Some(m.law.clone()),
                    m.include_lattice_rotation,
                    m.anisotropy_reference,
                    dkc1,
                )
            } else {
                (None, false, AnisotropyReferenceIR::StressFree, 0.0)
            };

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
            },
            c_lab,
            c_cryst,
            nu_max_xy_m2_s: nu_max_xy,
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

/// Rodrigues rotation `R(axis_angle) * v`.
fn rodrigues_rotate(w: [f64; 3], v: [f64; 3]) -> [f64; 3] {
    let theta = norm3(w);
    if theta < 1e-15 {
        return v;
    }
    let k = [w[0] / theta, w[1] / theta, w[2] / theta];
    let c = theta.cos();
    let s = theta.sin();
    let kxv = cross3(k, v);
    let kdv = dot3(k, v);
    [
        v[0] * c + kxv[0] * s + k[0] * kdv * (1.0 - c),
        v[1] * c + kxv[1] * s + k[1] * kdv * (1.0 - c),
        v[2] * c + kxv[2] * s + k[2] * kdv * (1.0 - c),
    ]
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
    fn from_material(material: &MaterialIR, delta_kc1_ms: f64) -> Self {
        let u_axis = normalize3(material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]));
        let c1 = normalize3(material.cubic_anisotropy_axis1.unwrap_or([1.0, 0.0, 0.0]));
        let raw_c2 = material.cubic_anisotropy_axis2.unwrap_or([0.0, 1.0, 0.0]);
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

    /// Torque density on the lattice `tau_ani = -d e_ani / d omega = +(m x (d e_ani / d m))`.
    fn lattice_torque_density(&self, m: [f64; 3]) -> [f64; 3] {
        let g = self.grad_m(m);
        cross3(m, g)
    }

    /// 3x3 rotational Hessian `H_rot,2 = d^2 e_ani(R(-omega) m) / (d omega d omega^T)` at `omega = 0`.
    fn rotational_hessian(&self, m: [f64; 3]) -> Mat3 {
        let h = 1e-5_f64;
        let e0 = self.energy_density(m);
        let eval_w = |w: [f64; 3]| -> f64 {
            let m_rot = rodrigues_rotate([-w[0], -w[1], -w[2]], m);
            self.energy_density(m_rot)
        };
        let mut hess = [[0.0_f64; 3]; 3];
        for i in 0..3 {
            let mut wp = [0.0; 3];
            let mut wm = [0.0; 3];
            wp[i] = h;
            wm[i] = -h;
            hess[i][i] = (eval_w(wp) - 2.0 * e0 + eval_w(wm)) / (h * h);
            for j in (i + 1)..3 {
                let mut wpp = [0.0; 3];
                let mut wpm = [0.0; 3];
                let mut wmp = [0.0; 3];
                let mut wmm = [0.0; 3];
                wpp[i] = h;
                wpp[j] = h;
                wpm[i] = h;
                wpm[j] = -h;
                wmp[i] = -h;
                wmp[j] = h;
                wmm[i] = -h;
                wmm[j] = -h;
                let val = (eval_w(wpp) - eval_w(wpm) - eval_w(wmp) + eval_w(wmm)) / (4.0 * h * h);
                hess[i][j] = val;
                hess[j][i] = val;
            }
        }
        hess
    }

    /// Relax macrospin `m` on `S^2` to local equilibrium under `e_ani(m) - Ms m . B_ext`.
    fn relax_macrospin(&self, m0: [f64; 3], b_ext: [f64; 3]) -> [f64; 3] {
        let mut m = normalize3(m0);
        let energy = |dir: [f64; 3]| self.energy_density(dir) - self.ms * dot3(dir, b_ext);
        let scale = (self.ku1.abs() + self.ku2.abs() + self.kc1.abs() + self.kc2.abs() + self.kc3.abs())
            .max(self.ms * norm3(b_ext))
            .max(1.0);
        let mut step = 0.25 / scale;
        for _ in 0..600 {
            let mut grad = self.grad_m(m);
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

fn bc_pins_component(
    bcs: &[MechanicalBoundaryConditionIR],
    component_aliases: &BTreeSet<String>,
) -> bool {
    for bc in bcs {
        let surface = match bc {
            MechanicalBoundaryConditionIR::Clamped { surface }
            | MechanicalBoundaryConditionIR::PrescribedDisplacement { surface, .. } => surface,
            _ => continue,
        };
        if let Some((owner, _face)) = surface.split_once(':') {
            if component_aliases.contains(owner.trim()) {
                return true;
            }
        } else {
            // Unscoped global clamped / prescribed-displacement BC constrains all components.
            return true;
        }
    }
    false
}

struct FredholmSummary {
    free_component_count: u32,
    expected_rbm_nullspace_dim: u32,
}

/// Evaluate the multi-component Fredholm rotational-torque solvability contract
/// (04 §4.1.2, 06 §1.6) across all mechanical connected components.
fn evaluate_multicomponent_fredholm(
    problem: &ProblemIR,
    materials: &[ResolvedElasticMaterialPlanIR],
    components: &[Vec<usize>],
    object_volumes: &[f64],
    is_quasistatic: bool,
) -> Result<FredholmSummary, PlanError> {
    let b_ext = problem_zeeman_b_tesla(problem);
    let material_by_name: BTreeMap<&str, &MaterialIR> = problem
        .materials
        .iter()
        .map(|m| (m.name.as_str(), m))
        .collect();

    let pbc_axes = problem.pbc.as_ref().map_or([false; 3], |pbc| {
        [
            matches!(pbc.axes[0], AxisBoundary::Periodic),
            matches!(pbc.axes[1], AxisBoundary::Periodic),
            matches!(pbc.axes[2], AxisBoundary::Periodic),
        ]
    });
    let pbc_axis_count = pbc_axes.iter().filter(|&&p| p).count();
    let mech_periodic_pairs: BTreeSet<&str> = problem
        .mechanical_bcs
        .iter()
        .filter_map(|bc| match bc {
            MechanicalBoundaryConditionIR::Periodic { pair_id } => Some(pair_id.as_str()),
            _ => None,
        })
        .collect();
    let periodic_count = pbc_axis_count.max(mech_periodic_pairs.len());
    let single_periodic_axis: Option<[f64; 3]> = if pbc_axis_count == 1 && mech_periodic_pairs.len() <= 1 {
        if pbc_axes[0] {
            Some([1.0, 0.0, 0.0])
        } else if pbc_axes[1] {
            Some([0.0, 1.0, 0.0])
        } else {
            Some([0.0, 0.0, 1.0])
        }
    } else {
        None
    };

    let mut free_component_count = 0u32;
    let mut expected_rbm_nullspace_dim = 0u32;
    let mut errors = Vec::new();

    for (comp_idx, member_indices) in components.iter().enumerate() {
        let mut comp_aliases = BTreeSet::new();
        for &idx in member_indices {
            let mat = &materials[idx];
            comp_aliases.extend(object_aliases(problem, &mat.object_id, &mat.geometry_name));
        }
        if bc_pins_component(&problem.mechanical_bcs, &comp_aliases) {
            continue;
        }

        free_component_count += 1;
        // >= 2 periodic axes eliminate all 3 rigid rotations (leaving only 3 translations).
        if periodic_count >= 2 {
            expected_rbm_nullspace_dim += 3;
            continue;
        }
        let base_rot_rbms: u32 = if periodic_count == 1 { 1 } else { 3 };
        if !is_quasistatic {
            expected_rbm_nullspace_dim += 3 + base_rot_rbms;
            continue;
        }

        let mut any_rot_coupling = false;
        let mut any_nonuniform_m0 = false;
        let mut has_nonzero_ani_or_zeeman = false;
        let mut tau_mag_0 = [0.0_f64; 3];
        let mut tau_ani_0 = [0.0_f64; 3];
        let mut tau_mag_eq = [0.0_f64; 3];
        let mut tau_ani_eq = [0.0_f64; 3];
        let mut hess_0 = [[0.0_f64; 3]; 3];
        let mut hess_eq = [[0.0_f64; 3]; 3];
        let mut energy_scale = 0.0_f64;

        for &idx in member_indices {
            let mat = &materials[idx];
            if !mat.is_ferromagnet || !mat.include_lattice_rotation {
                continue;
            }
            any_rot_coupling = true;
            let vol = object_volumes.get(idx).copied().unwrap_or(1.0).max(1e-30);
            let Some(magnet) = find_magnet_for_object(problem, &mat.object_id, &mat.geometry_name)
            else {
                continue;
            };
            let Some(mag_mat) = material_by_name.get(magnet.material.as_str()).copied() else {
                continue;
            };
            let macrospin = MacrospinAnisotropy::from_material(mag_mat, mat.delta_kc1_ms_j_m3);
            let ani_zeeman_density = (macrospin.ku1.abs()
                + macrospin.ku2.abs()
                + macrospin.kc1.abs()
                + macrospin.kc2.abs()
                + macrospin.kc3.abs())
            .max(macrospin.ms * norm3(b_ext));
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
            let m_eq = macrospin.relax_macrospin(m0, b_ext);

            let tm0 = cross3(m0, b_ext);
            let ta0 = macrospin.lattice_torque_density(m0);
            let tmeq = cross3(m_eq, b_ext);
            let taeq = macrospin.lattice_torque_density(m_eq);
            for k in 0..3 {
                tau_mag_0[k] += vol * macrospin.ms * tm0[k];
                tau_ani_0[k] += vol * ta0[k];
                tau_mag_eq[k] += vol * macrospin.ms * tmeq[k];
                tau_ani_eq[k] += vol * taeq[k];
            }
            let h0 = macrospin.rotational_hessian(m0);
            let heq = macrospin.rotational_hessian(m_eq);
            for r in 0..3 {
                for c in 0..3 {
                    hess_0[r][c] += vol * h0[r][c];
                    hess_eq[r][c] += vol * heq[r][c];
                }
            }
        }

        if !any_rot_coupling {
            expected_rbm_nullspace_dim += 3 + base_rot_rbms;
            continue;
        }

        let tol = 1e-8 * energy_scale.max(1e-30);
        if let Some(axis) = single_periodic_axis {
            // 1 periodic axis eliminates 2 rotations; check Fredholm solvability along `axis` only.
            let proj_h = |h: &Mat3| -> f64 {
                let mut sum = 0.0;
                for r in 0..3 {
                    for c in 0..3 {
                        sum += axis[r] * h[r][c] * axis[c];
                    }
                }
                sum
            };
            let h0_axis = proj_h(&hess_0);
            let heq_axis = proj_h(&hess_eq);
            let tm_axis = dot3(tau_mag_0, axis).abs().max(dot3(tau_mag_eq, axis).abs());
            let ta_axis = dot3(tau_ani_0, axis).abs().max(dot3(tau_ani_eq, axis).abs());
            let torque_nonzero = tm_axis > tol || ta_axis > tol;
            let hessian_indefinite = h0_axis < -tol || heq_axis < -tol;
            if torque_nonzero || hessian_indefinite || (any_nonuniform_m0 && has_nonzero_ani_or_zeeman)
            {
                let names: Vec<&str> = member_indices
                    .iter()
                    .map(|&i| materials[i].object_id.as_str())
                    .collect();
                errors.push(format!(
                    "free_body_rotational_torque_requires_clamped_bc_or_elastodynamics: free mechanical component {comp_idx} ({}) with include_lattice_rotation=true in quasistatics fails Fredholm rotational solvability/stability along periodic axis (|tau_mag|={tm_axis:.3e}, |tau_ani|={ta_axis:.3e}, H_rot={:.3e}); add a clamped/Dirichlet mechanical BC or switch to elastodynamics",
                    names.join(","),
                    h0_axis.min(heq_axis),
                ));
                continue;
            }
            let stiffened_rot = u32::from(heq_axis > tol);
            expected_rbm_nullspace_dim += 3 + 1u32.saturating_sub(stiffened_rot);
            continue;
        }

        let eigs_0 = sym_eigenvalues_3x3(&hess_0);
        let eigs_eq = sym_eigenvalues_3x3(&hess_eq);
        let torque_nonzero = norm3(tau_mag_0) > tol
            || norm3(tau_ani_0) > tol
            || norm3(tau_mag_eq) > tol
            || norm3(tau_ani_eq) > tol;
        let hessian_indefinite = eigs_0[0] < -tol || eigs_eq[0] < -tol;

        if torque_nonzero || hessian_indefinite || (any_nonuniform_m0 && has_nonzero_ani_or_zeeman) {
            let names: Vec<&str> = member_indices
                .iter()
                .map(|&i| materials[i].object_id.as_str())
                .collect();
            errors.push(format!(
                "free_body_rotational_torque_requires_clamped_bc_or_elastodynamics: free mechanical component {comp_idx} ({}) with include_lattice_rotation=true in quasistatics fails Fredholm rotational solvability/stability (||tau_mag||={:.3e}, ||tau_ani||={:.3e}, lambda_min(H_rot)={:.3e}); add a clamped/Dirichlet mechanical BC or switch to elastodynamics",
                names.join(","),
                norm3(tau_mag_eq).max(norm3(tau_mag_0)),
                norm3(tau_ani_eq).max(norm3(tau_ani_0)),
                eigs_0[0].min(eigs_eq[0]),
            ));
            continue;
        }

        // Zero net torque & PSD rotational stiffness K_stat >= 0 -> count stiffened rotations!
        let stiffened_rot = eigs_eq.iter().filter(|&&lam| lam > tol).count() as u32;
        expected_rbm_nullspace_dim += 3 + base_rot_rbms.saturating_sub(stiffened_rot);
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

fn parse_clamped_face_mask(face_spec: &str) -> [bool; 6] {
    let mut mask = [false; 6];
    for raw in face_spec.split([',', ';', ' ']) {
        match raw.trim().to_ascii_lowercase().as_str() {
            "x-" | "xmin" | "x_min" | "left" | "-x" => mask[0] = true,
            "x+" | "xmax" | "x_max" | "right" | "+x" => mask[1] = true,
            "y-" | "ymin" | "y_min" | "front" | "-y" => mask[2] = true,
            "y+" | "ymax" | "y_max" | "back" | "+y" => mask[3] = true,
            "z-" | "zmin" | "z_min" | "bottom" | "-z" => mask[4] = true,
            "z+" | "zmax" | "z_max" | "top" | "+z" => mask[5] = true,
            "all" | "outer" | "exterior" | "boundary" => mask = [true; 6],
            _ => {}
        }
    }
    mask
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
        if let Some((owner, face_spec)) = surface.split_once(':') {
            let owner_trimmed = owner.trim();
            let fmask = parse_clamped_face_mask(face_spec);
            for (m_idx, aliases) in obj_aliases.iter().enumerate() {
                if aliases.contains(owner_trimmed) {
                    for f in 0..6 {
                        per_object_clamped_faces[m_idx][f] |= fmask[f];
                    }
                }
            }
        } else {
            let fmask = parse_clamped_face_mask(surface);
            for f in 0..6 {
                global_clamped_faces[f] |= fmask[f];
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

pub(crate) struct FdmMechanicsLoweringOutput {
    pub elastodynamics: Option<FdmElastodynamicsPlanIR>,
    /// Legacy one-way Mode 1 fields when `EnergyTermIR::Magnetoelastic` + `PrescribedStrain` is used.
    pub legacy_mel_b1: Option<f64>,
    pub legacy_mel_b2: Option<f64>,
    pub legacy_mel_uniform_strain: Option<[f64; 6]>,
    /// Per-object `Delta K_{c1}^{ms}` to add onto FDM magnetic material(s).
    pub delta_kc1_by_object: BTreeMap<String, f64>,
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

pub(crate) fn lower_fdm_mechanics(
    problem: &ProblemIR,
    mag_origin_m: [f64; 3],
    mag_cells: [u32; 3],
    cell_size: [f64; 3],
    mag_fixed_timestep: Option<f64>,
    force_spectral_quasistatic: bool,
) -> Result<FdmMechanicsLoweringOutput, PlanError> {
    if !problem_has_any_mechanics(problem) {
        return Ok(FdmMechanicsLoweringOutput {
            elastodynamics: None,
            legacy_mel_b1: None,
            legacy_mel_b2: None,
            legacy_mel_uniform_strain: None,
            delta_kc1_by_object: BTreeMap::new(),
        });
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
        });
    }

    let mut rows = build_resolved_materials(problem)?;
    let geometry_by_name: BTreeMap<&str, &GeometryEntryIR> = problem
        .geometry
        .entries
        .iter()
        .map(|entry| (entry.name(), entry))
        .collect();

    // Compute union world AABB of magnetic domain + all elastic bodies.
    let mut union_min = mag_origin_m;
    let mut union_max = [
        mag_origin_m[0] + (mag_cells[0] as f64) * cell_size[0],
        mag_origin_m[1] + (mag_cells[1] as f64) * cell_size[1],
        mag_origin_m[2] + (mag_cells[2] as f64) * cell_size[2],
    ];

    let mut compiled_shapes = Vec::with_capacity(rows.len());
    let mut object_bounds = Vec::with_capacity(rows.len());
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
                object_bounds.push((bmin, bmax));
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
        let neg_pad = ((mag_origin_m[axis] - union_min[axis]) / cell_size[axis])
            .round()
            .max(0.0) as u32;
        mech_origin_m[axis] = mag_origin_m[axis] - (neg_pad as f64) * cell_size[axis];
        let total = ((union_max[axis] - mech_origin_m[axis]) / cell_size[axis])
            .round()
            .max(1.0) as u32;
        mech_cells[axis] = total.max(neg_pad + mag_cells[axis]);
        mag_subgrid_offset[axis] = neg_pad;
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
    let has_air_voids = material_id_mask.iter().any(|&id| id == 0);

    // Build exact face-adjacency graph across material IDs (respecting periodic axes).
    let pbc_periodic = problem.pbc.as_ref().map_or([false; 3], |pbc| {
        [
            matches!(pbc.axes[0], AxisBoundary::Periodic),
            matches!(pbc.axes[1], AxisBoundary::Periodic),
            matches!(pbc.axes[2], AxisBoundary::Periodic),
        ]
    });
    let mut adj_sets: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); rows.len()];
    let mut dsu = DisjointSet::new(rows.len());
    let mut link_cells = |a_id: u16, b_id: u16| {
        if a_id > 0 && b_id > 0 && a_id != b_id {
            let ia = (a_id - 1) as usize;
            let ib = (b_id - 1) as usize;
            adj_sets[ia].insert(ib);
            adj_sets[ib].insert(ia);
            dsu.union(ia, ib);
        }
    };
    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let id = material_id_mask[(iz * ny + iy) * nx + ix];
                if id == 0 {
                    continue;
                }
                if ix + 1 < nx {
                    link_cells(id, material_id_mask[(iz * ny + iy) * nx + (ix + 1)]);
                } else if pbc_periodic[0] && nx > 1 {
                    link_cells(id, material_id_mask[(iz * ny + iy) * nx]);
                }
                if iy + 1 < ny {
                    link_cells(id, material_id_mask[(iz * ny + (iy + 1)) * nx + ix]);
                } else if pbc_periodic[1] && ny > 1 {
                    link_cells(id, material_id_mask[(iz * ny) * nx + ix]);
                }
                if iz + 1 < nz {
                    link_cells(id, material_id_mask[((iz + 1) * ny + iy) * nx + ix]);
                } else if pbc_periodic[2] && nz > 1 {
                    link_cells(id, material_id_mask[iy * nx + ix]);
                }
            }
        }
    }

    // Compute conditional interface stabilizer theta_c for each material (06 §1.1).
    let c_labs: Vec<Mat6> = rows.iter().map(|r| r.c_lab).collect();
    for i in 0..rows.len() {
        let adj_refs: Vec<&Mat6> = adj_sets[i].iter().map(|&j| &c_labs[j]).collect();
        let (theta_c, active) = compute_conditional_interface_theta(&c_labs[i], &adj_refs);
        rows[i].resolved.theta_c = theta_c;
        rows[i].resolved.interface_stabilizer_active = active;
    }

    // Group connected mechanical components and compute object volumes.
    let mut comp_map: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..rows.len() {
        let root = dsu.find(i);
        comp_map.entry(root).or_default().push(i);
    }
    let components: Vec<Vec<usize>> = comp_map.into_values().collect();
    let cell_vol = cell_size[0] * cell_size[1] * cell_size[2];
    let object_volumes: Vec<f64> = (0..rows.len())
        .map(|i| {
            if cell_counts[i] > 0 {
                (cell_counts[i] as f64) * cell_vol
            } else {
                let (bmin, bmax) = object_bounds[i];
                ((bmax[0] - bmin[0]) * (bmax[1] - bmin[1]) * (bmax[2] - bmin[2])).max(cell_vol)
            }
        })
        .collect();

    // Layout selection: N_z == 1 -> automatic PlaneStress2D!
    let policy = extract_mechanical_policy(problem);
    let any_shear_coupling = rows.iter().any(|r| has_shear_coupling_entries(&r.c_lab));
    let layout = if mech_cells[2] == 1 {
        FdmMechanicalLayoutIR::PlaneStress2D
    } else if matches!(
        policy.mechanical_layout.as_deref(),
        Some("lebedev" | "lebedev_4grid")
    ) {
        FdmMechanicalLayoutIR::Lebedev4Grid
    } else if any_shear_coupling {
        FdmMechanicalLayoutIR::VirieuxSplitAnis
    } else {
        FdmMechanicalLayoutIR::Virieux3d
    };

    let materials_resolved: Vec<ResolvedElasticMaterialPlanIR> =
        rows.iter().map(|r| r.resolved.clone()).collect();

    if matches!(
        layout,
        FdmMechanicalLayoutIR::Virieux3d | FdmMechanicalLayoutIR::VirieuxSplitAnis
    ) {
        validate_virieux_3d_topology(
            problem,
            &materials_resolved,
            [nx, ny, nz],
            pbc_periodic,
            &material_id_mask,
            has_air_voids,
        )?;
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
        .map(|r| compute_material_v_imex(&r.c_lab, r.resolved.density_kg_m3, r.resolved.alpha_z))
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
                        if layout != FdmMechanicalLayoutIR::PlaneStress2D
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

    // Multi-component Fredholm rotational-torque solvability check (06 §1.6).
    let fredholm = evaluate_multicomponent_fredholm(
        problem,
        &materials_resolved,
        &components,
        &object_volumes,
        mode == FdmMechanicalModeIR::Quasistatic,
    )?;

    // Linear solver selection & SpectralZThomasPcg eligibility guard (Test 2b/2c/2d).
    let lateral_periodic = pbc_periodic[0] && pbc_periodic[1];
    let spectral_eligible = lateral_periodic && !has_air_voids && mech_cells[2] > 1;
    let (requested_linear_solver, resolved_linear_solver) = match policy.mechanical_solver.as_deref()
    {
        Some("spectral_z_thomas_pcg" | "spectral") => {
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
        Some("iterative" | "geometric_mg") => (
            FdmMechanicalSolverKindIR::GeometricMg,
            FdmMechanicalSolverKindIR::GeometricMg,
        ),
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
                    if spectral_eligible {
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

    let dt_mech_eff = mechanical_dt.unwrap_or(match mode {
        FdmMechanicalModeIR::ImexZHevi => dt_imex_z_cfl_s,
        _ => dt_explicit_cfl_s,
    });
    let subcycle_ratio_k = match mag_fixed_timestep {
        Some(dt_mag) if dt_mag > 0.0 && dt_mech_eff > 0.0 => {
            (dt_mag / dt_mech_eff).ceil().clamp(1.0, 100_000.0) as u32
        }
        _ => 1,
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
                        (face.to_string(), Some(owner.to_string()))
                    } else {
                        (surface.clone(), None)
                    }
                }
                MechanicalBoundaryConditionIR::Periodic { pair_id } => (pair_id.clone(), None),
                MechanicalBoundaryConditionIR::AdeCfsPml { faces, .. } => (faces.join(","), None),
            };
            ResolvedFdmMechanicalBcPlanIR {
                object_id,
                surface,
                bc: bc.clone(),
            }
        })
        .collect();

    let acoustic_drives = resolve_acoustic_drives(problem)?;
    let (thermal_temperature_k, thermal_rng_seed) = resolve_thermal_bath(problem);
    let absorbing_layers: Vec<_> = problem
        .elasticity_modules
        .iter()
        .filter_map(|m| m.absorbing_boundary.clone())
        .collect();

    let mut delta_kc1_by_object = BTreeMap::new();
    for m in &materials_resolved {
        if m.is_ferromagnet && m.delta_kc1_ms_j_m3 != 0.0 {
            for alias in object_aliases(problem, &m.object_id, &m.geometry_name) {
                delta_kc1_by_object.insert(alias, m.delta_kc1_ms_j_m3);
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
            materials_voigt_lab: materials_resolved,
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
        }),
        legacy_mel_b1: None,
        legacy_mel_b2: None,
        legacy_mel_uniform_strain: None,
        delta_kc1_by_object,
    })
}

// ---------------------------------------------------------------------------
// FEM Lowering (Multi-Domain Time/Relax, Eigenmodes & FrequencyResponse)
// ---------------------------------------------------------------------------

pub(crate) struct FemMechanicsLoweringOutput {
    pub magnetoelastic: Option<FemMagnetoelasticPlanIR>,
    pub mechanics: Option<FemMechanicalPlanIR>,
    pub delta_kc1_by_object: BTreeMap<String, f64>,
}

fn cell_volume(mesh: &MeshIR, cell_idx: usize) -> f64 {
    let start = mesh.cells.offsets.get(cell_idx).copied().unwrap_or(0) as usize;
    let end = mesh.cells.offsets.get(cell_idx + 1).copied().unwrap_or(start as u32) as usize;
    if end <= start || end > mesh.cells.nodes.len() {
        return 0.0;
    }
    let nodes = &mesh.cells.nodes[start..end];
    let tet_vol = |i0: u32, i1: u32, i2: u32, i3: u32| -> f64 {
        let p0 = mesh.nodes[i0 as usize];
        let p1 = mesh.nodes[i1 as usize];
        let p2 = mesh.nodes[i2 as usize];
        let p3 = mesh.nodes[i3 as usize];
        let a = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let b = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let c = [p3[0] - p0[0], p3[1] - p0[1], p3[2] - p0[2]];
        (dot3(a, cross3(b, c))).abs() / 6.0
    };
    match mesh.cells.types.get(cell_idx).copied() {
        Some(FemCellTypeIR::Tet4) if nodes.len() >= 4 => {
            tet_vol(nodes[0], nodes[1], nodes[2], nodes[3])
        }
        Some(FemCellTypeIR::Prism6) if nodes.len() >= 6 => {
            tet_vol(nodes[0], nodes[1], nodes[2], nodes[3])
                + tet_vol(nodes[1], nodes[2], nodes[3], nodes[4])
                + tet_vol(nodes[2], nodes[3], nodes[4], nodes[5])
        }
        Some(FemCellTypeIR::Hex8) if nodes.len() >= 8 => {
            tet_vol(nodes[0], nodes[1], nodes[3], nodes[4])
                + tet_vol(nodes[1], nodes[2], nodes[3], nodes[6])
                + tet_vol(nodes[4], nodes[5], nodes[6], nodes[1])
                + tet_vol(nodes[4], nodes[6], nodes[7], nodes[3])
                + tet_vol(nodes[1], nodes[3], nodes[4], nodes[6])
        }
        Some(FemCellTypeIR::Pyramid5) if nodes.len() >= 5 => {
            tet_vol(nodes[0], nodes[1], nodes[2], nodes[4])
                + tet_vol(nodes[0], nodes[2], nodes[3], nodes[4])
        }
        _ => 0.0,
    }
}

pub(crate) fn lower_fem_v2_mechanics(
    problem: &ProblemIR,
    mesh: &MeshIR,
    object_segments: &[FemObjectSegmentIR],
    mesh_parts: &[FemMeshPartIR],
    fe_order: u32,
    force_spectral_quasistatic: bool,
) -> Result<FemMechanicsLoweringOutput, PlanError> {
    validate_deferred_v2_1_flags_and_gpu(problem)?;

    let rows = build_resolved_materials(problem)?;
    let materials: Vec<ResolvedElasticMaterialPlanIR> =
        rows.iter().map(|r| r.resolved.clone()).collect();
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
    let mut object_volumes = vec![0.0_f64; materials.len()];

    // Build connected components across mechanical objects via shared mesh vertices AND
    // coincident interface coordinates (shared-domain FEM segmentation splits shared interface
    // nodes into duplicate coincident vertices per object segment for discontinuous M).
    let mut bmin = [f64::INFINITY; 3];
    let mut bmax = [f64::NEG_INFINITY; 3];
    for p in &mesh.nodes {
        for a in 0..3 {
            bmin[a] = bmin[a].min(p[a]);
            bmax[a] = bmax[a].max(p[a]);
        }
    }
    let diag = ((bmax[0] - bmin[0]).powi(2)
        + (bmax[1] - bmin[1]).powi(2)
        + (bmax[2] - bmin[2]).powi(2))
    .sqrt();
    let coord_tol = if diag.is_finite() && diag > 0.0 {
        (diag * 1e-9).max(1e-18)
    } else {
        1e-15
    };
    let quantize_coord = |p: [f64; 3]| -> [i64; 3] {
        [
            (p[0] / coord_tol).round() as i64,
            (p[1] / coord_tol).round() as i64,
            (p[2] / coord_tol).round() as i64,
        ]
    };

    let mut dsu = DisjointSet::new(materials.len());
    let mut node_owner: BTreeMap<u32, usize> = BTreeMap::new();
    let mut coord_owner: BTreeMap<[i64; 3], usize> = BTreeMap::new();
    for ci in 0..cell_count {
        let Some(m_idx) = cell_to_mat[ci] else {
            continue;
        };
        mat_cell_counts[m_idx] += 1;
        object_volumes[m_idx] += cell_volume(mesh, ci);
        match mesh.cells.types[ci] {
            FemCellTypeIR::Tet4 => {
                mat_has_tet[m_idx] = true;
                if fe_order >= 2 {
                    mat_has_tet10[m_idx] = true;
                } else {
                    mat_has_tet4[m_idx] = true;
                }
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
            if let Some(&prev) = node_owner.get(&node_id) {
                dsu.union(prev, m_idx);
            } else {
                node_owner.insert(node_id, m_idx);
            }
            if let Some(&pos) = mesh.nodes.get(node_id as usize) {
                let key = quantize_coord(pos);
                if let Some(&prev) = coord_owner.get(&key) {
                    dsu.union(prev, m_idx);
                } else {
                    coord_owner.insert(key, m_idx);
                }
            }
        }
    }

    let mut errors = Vec::new();
    for (idx, mat) in materials.iter().enumerate() {
        if mat_cell_counts[idx] == 0 {
            errors.push(format!(
                "fem_elastic_object_unmapped_zero_cells: elastic object '{}' (geometry '{}') mapped to 0 mesh cells; ensure the shared-domain FEM mesh includes non-air elements and region_markers for every declared elastic body",
                mat.object_id, mat.geometry_name
            ));
            continue;
        }
        let nu = mat.nu_eff;
        if mat_has_tet[idx] && nu >= 0.499 {
            errors.push(format!(
                "incompressible_taylor_hood_deferred_to_v2_1: object '{}' has effective Poisson ratio nu_eff={nu:.5} >= 0.499 on tetrahedral elements; mixed u-p Taylor-Hood elements are deferred to v2.1",
                mat.object_id
            ));
        } else if mat_has_tet4[idx] && nu >= 0.48 {
            errors.push(format!(
                "tet4_volumetric_locking_blocked_for_nu_ge_0_48: object '{}' has nu_eff={nu:.5} >= 0.48 on linear tet4 elements; upgrade to order=2 (Tet10 with B-bar/SRI) or Prism6/Hex8",
                mat.object_id
            ));
        } else if mat_has_tet10[idx] && nu > 0.45 && nu < 0.499 {
            use_b_bar_sri = true;
        }
    }
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    // Group connected mechanical components.
    let mut comp_map: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..materials.len() {
        let root = dsu.find(i);
        comp_map.entry(root).or_default().push(i);
    }
    let components: Vec<Vec<usize>> = comp_map.into_values().collect();
    for v in &mut object_volumes {
        if *v <= 0.0 {
            *v = 1e-24;
        }
    }

    // Determine FEM mechanical mode, time scheme, and linear solver.
    let policy = extract_mechanical_policy(problem);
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

    // Multi-component Fredholm rotational-torque solvability check (06 §1.6).
    let fredholm = evaluate_multicomponent_fredholm(
        problem,
        &materials,
        &components,
        &object_volumes,
        mode == FemMechanicalModeIR::QuasistaticElasticity,
    )?;

    let total_dofs = mesh.nodes.len() * 3;
    let (requested_linear_solver, resolved_linear_solver) = match policy.mechanical_solver.as_deref()
    {
        Some("direct" | "direct_cudss_mkl") => (
            FemMechanicalSolverKindIR::DirectCudssMkl,
            FemMechanicalSolverKindIR::DirectCudssMkl,
        ),
        Some("iterative" | "pcg_boomeramg_rbm") => (
            FemMechanicalSolverKindIR::PcgBoomeramgRbm,
            FemMechanicalSolverKindIR::PcgBoomeramgRbm,
        ),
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
                    if total_dofs <= 150_000 {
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

    let acoustic_drives = resolve_acoustic_drives(problem)?;
    let (thermal_temperature_k, thermal_rng_seed) = resolve_thermal_bath(problem);
    let absorbing_boundaries: Vec<_> = problem
        .elasticity_modules
        .iter()
        .filter_map(|m| m.absorbing_boundary.clone())
        .collect();
    let mech_object_ids: Vec<String> = materials.iter().map(|m| m.object_id.clone()).collect();

    // Synthesize backward-compatible primary body/material/law fields from first FM (or first) object.
    let primary_idx = materials
        .iter()
        .position(|m| m.is_ferromagnet && m.magnetostriction_law.is_some())
        .or_else(|| materials.iter().position(|m| m.is_ferromagnet))
        .unwrap_or(0);
    let primary = &materials[primary_idx];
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
    for m in &materials {
        if m.is_ferromagnet && m.delta_kc1_ms_j_m3 != 0.0 {
            for alias in object_aliases(problem, &m.object_id, &m.geometry_name) {
                delta_kc1_by_object.insert(alias, m.delta_kc1_ms_j_m3);
            }
        }
    }

    Ok(FemMechanicsLoweringOutput {
        magnetoelastic: fem_mel_compat,
        mechanics: Some(FemMechanicalPlanIR {
            mode,
            body: primary_body,
            elastic_material: primary_material,
            magnetostriction_law: primary_law,
            mech_object_ids,
            boundary_conditions: problem.mechanical_bcs.clone(),
            loads: problem.mechanical_loads.clone(),
            same_mesh_only: true,
            max_picard_iterations,
            picard_tolerance,
            mechanical_dt,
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
        }),
        delta_kc1_by_object,
    })
}
