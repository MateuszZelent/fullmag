use crate::ExecutionMode;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HybridHintsIR {
    pub demag: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ValidationProfileIR {
    pub execution_mode: ExecutionMode,
}

// ---------------------------------------------------------------------------
// Magnetoelastic IR types
// ---------------------------------------------------------------------------

/// Linear elastic material with cubic symmetry constants.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ElasticMaterialIR {
    pub name: String,
    /// Elastic constant C11 [Pa].
    pub c11: f64,
    /// Elastic constant C12 [Pa].
    pub c12: f64,
    /// Elastic constant C44 [Pa].
    pub c44: f64,
    /// Mass density [kg/m³].
    pub density: f64,
    /// Mechanical damping coefficient (dimensionless, for elastodynamics).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_damping: Option<f64>,
}

/// Elastic domain bound to a geometry and an elastic material.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ElasticBodyIR {
    pub name: String,
    /// References a GeometryIR entry name.
    pub geometry: String,
    /// References an ElasticMaterialIR name.
    pub elastic_material: String,
}

/// Elastic stiffness tensor in the crystal frame (Voigt order `[11, 22, 33, 23, 13, 12]`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "symmetry", rename_all = "snake_case")]
pub enum StiffnessTensorIR {
    Isotropic {
        lambda_pa: f64,
        mu_pa: f64,
    },
    Cubic {
        c11_pa: f64,
        c12_pa: f64,
        c44_pa: f64,
    },
    Hexagonal {
        c11_pa: f64,
        c12_pa: f64,
        c13_pa: f64,
        c33_pa: f64,
        c44_pa: f64,
    },
    Trigonal3m {
        c11_pa: f64,
        c12_pa: f64,
        c13_pa: f64,
        c14_pa: f64,
        c33_pa: f64,
        c44_pa: f64,
    },
    Tetragonal4mmm {
        c11_pa: f64,
        c12_pa: f64,
        c13_pa: f64,
        c33_pa: f64,
        c44_pa: f64,
        c66_pa: f64,
    },
    Orthorhombic {
        c11_pa: f64,
        c12_pa: f64,
        c13_pa: f64,
        c22_pa: f64,
        c23_pa: f64,
        c33_pa: f64,
        c44_pa: f64,
        c55_pa: f64,
        c66_pa: f64,
    },
    /// Symmetric 6x6 Voigt matrix in `[11, 22, 33, 23, 13, 12]` order,
    /// row-major upper triangle `[C11..C16, C22..C26, ..., C66]`.
    AnisotropicVoigt21 {
        upper_triangle_pa: [f64; 21],
    },
}

/// Magnetostriction coupling law (100% backward compatible with v1 `name` field).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MagnetostrictionLawIR {
    /// Cubic magnetostriction: B1, B2 coupling constants [Pa].
    Cubic { name: String, b1: f64, b2: f64 },
    /// Isotropic magnetostriction: saturation magnetostriction λ_s [1].
    Isotropic { name: String, lambda_s: f64 },
    /// Hexagonal magnetostriction: canonical 4 independent constants [Pa].
    Hexagonal {
        name: String,
        b1_pa: f64,
        b2_pa: f64,
        b3_pa: f64,
        b4_pa: f64,
    },
}

impl MagnetostrictionLawIR {
    pub fn name(&self) -> &str {
        match self {
            Self::Cubic { name, .. }
            | Self::Isotropic { name, .. }
            | Self::Hexagonal { name, .. } => name,
        }
    }
}

/// Thermodynamic reference state for magnetocrystalline anisotropy constants.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AnisotropyReferenceIR {
    #[default]
    StressFree,
    Clamped,
}

/// Mutually disjoint mechanical damping models (defaults strictly to `None` / `0.0`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MechanicalDampingIR {
    #[default]
    None,
    MassProportional {
        eta_m_per_s: f64,
    },
    KelvinVoigt {
        viscosity_voigt_pa_s: [f64; 21],
    },
    Rayleigh {
        alpha_r_per_s: f64,
        beta_r_s: f64,
    },
    Combined {
        eta_m_per_s: f64,
        viscosity_voigt_pa_s: [f64; 21],
    },
}

/// Mechanical boundary condition.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MechanicalBoundaryConditionIR {
    TractionFree { surface: String },
    Clamped { surface: String },
    PrescribedDisplacement { surface: String, u: [f64; 3] },
    PrescribedTraction { surface: String, t: [f64; 3] },
    RollerSymmetry { surface: String },
    Periodic { pair_id: String },
    LysmerKuhlemeyer { surface: String },
    AdeCfsPml {
        faces: Vec<String>,
        width_m: f64,
        target_reflection: f64,
        f0_hz: f64,
    },
}

/// Parsed mechanical boundary face selector (`[x-, x+, y-, y+, z-, z+]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MechanicalFaceSelector {
    pub faces: [bool; 6],
    /// `true` when `all`/`outer`/`exterior`/`boundary` was requested (matches curved exterior facets too).
    pub all_exterior: bool,
}

/// Strictly parse `<face_spec>` or `<owner>:<face_spec>` for a mechanical BC surface.
///
/// Fails closed on empty owner/face components or any unrecognized face selector token.
pub fn parse_mechanical_surface_spec(
    raw: &str,
) -> Result<(Option<&str>, MechanicalFaceSelector), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("unassigned_mechanical_bc_face: surface selector must not be empty".to_string());
    }
    let (owner_opt, face_spec) = if let Some((owner, face)) = trimmed.split_once(':') {
        let owner_t = owner.trim();
        let face_t = face.trim();
        if owner_t.is_empty() {
            return Err(format!(
                "unassigned_mechanical_bc_owner: surface selector '{raw}' has an empty owner prefix before ':'"
            ));
        }
        if face_t.is_empty() {
            return Err(format!(
                "unassigned_mechanical_bc_face: surface selector '{raw}' has an empty face selector after ':'"
            ));
        }
        (Some(owner_t), face_t)
    } else {
        (None, trimmed)
    };

    let mut faces = [false; 6];
    let mut all_exterior = false;
    let mut token_count = 0usize;
    for part in face_spec.split([',', ';', ' ', '\t']) {
        let tok = part.trim();
        if tok.is_empty() {
            continue;
        }
        token_count += 1;
        match tok.to_ascii_lowercase().as_str() {
            "x-" | "xmin" | "x_min" | "left" | "-x" => faces[0] = true,
            "x+" | "xmax" | "x_max" | "right" | "+x" => faces[1] = true,
            "y-" | "ymin" | "y_min" | "front" | "-y" => faces[2] = true,
            "y+" | "ymax" | "y_max" | "back" | "+y" => faces[3] = true,
            "z-" | "zmin" | "z_min" | "bottom" | "-z" => faces[4] = true,
            "z+" | "zmax" | "z_max" | "top" | "+z" => faces[5] = true,
            "all" | "outer" | "exterior" | "boundary" => {
                faces = [true; 6];
                all_exterior = true;
            }
            _ => {
                return Err(format!(
                    "unassigned_mechanical_bc_face: unrecognized mechanical boundary face token '{tok}' in surface '{raw}'; expected x-/x+/y-/y+/z-/z+ or all/outer/exterior/boundary"
                ));
            }
        }
    }
    if token_count == 0 {
        return Err(format!(
            "unassigned_mechanical_bc_face: surface selector '{raw}' contains no valid face tokens"
        ));
    }
    Ok((
        owner_opt,
        MechanicalFaceSelector {
            faces,
            all_exterior,
        },
    ))
}

/// Strictly parse canonical FDM periodic axis `pair_id` into axis index `0 (x)`, `1 (y)`, or `2 (z)`.
///
/// Fails closed on unassigned or non-canonical `pair_id` tokens (e.g. `unassigned_pair_38`).
pub fn parse_canonical_fdm_periodic_axis(pair_id: &str) -> Result<usize, String> {
    let low = pair_id.trim().to_ascii_lowercase();
    match low.as_str() {
        "x" | "x_faces" | "x_pair" | "periodic_x" | "x-x+" | "x+x-" | "x-:x+" | "x+:x-"
        | "x-,x+" | "x+,x-" | "x-/x+" | "x+/x-" | "xmin_xmax" | "x_min_x_max" => Ok(0),
        "y" | "y_faces" | "y_pair" | "periodic_y" | "y-y+" | "y+y-" | "y-:y+" | "y+:y-"
        | "y-,y+" | "y+,y-" | "y-/y+" | "y+/y-" | "ymin_ymax" | "y_min_y_max" => Ok(1),
        "z" | "z_faces" | "z_pair" | "periodic_z" | "z-z+" | "z+z-" | "z-:z+" | "z+:z-"
        | "z-,z+" | "z+,z-" | "z-/z+" | "z+/z-" | "zmin_zmax" | "z_min_z_max" => Ok(2),
        _ => Err(format!(
            "unassigned_mechanical_periodic_pair: mechanical periodic pair_id '{pair_id}' does not resolve to a canonical FDM axis pair (x/y/z, x_faces/y_faces/z_faces, x_pair/y_pair/z_pair, x-x+/y-y+/z-z+)"
        )),
    }
}

/// Continuum strain kinematics formulation for elasticity.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ElasticKinematicsIR {
    #[default]
    SmallStrain,
    GreenLagrange,
}

impl ElasticKinematicsIR {
    pub fn is_small_strain(&self) -> bool {
        matches!(self, Self::SmallStrain)
    }
}

/// Finite-strain hyperelastic constitutive model (active when `kinematics == GreenLagrange`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum FiniteStrainConstitutiveModelIR {
    /// Saint Venant-Kirchhoff: `S = C : E`, `P = F S`, `Psi = 1/2 E : C : E` (full 21-constant C).
    #[default]
    SaintVenantKirchhoff,
    /// Compressible Neo-Hookean (isotropic only):
    /// `Psi = (mu/2)(tr(C) - 3) - mu ln(J) + (lambda/2)(ln J)^2`.
    NeoHookean,
}

impl FiniteStrainConstitutiveModelIR {
    pub fn is_default_svk(&self) -> bool {
        matches!(self, Self::SaintVenantKirchhoff)
    }
}

fn default_newton_max_iterations() -> u32 {
    25
}

fn default_newton_rtol() -> f64 {
    1.0e-10
}

fn default_newton_atol() -> f64 {
    1.0e-12
}

fn default_load_steps() -> u32 {
    1
}

/// Nonlinear Newton-Raphson solver parameters for finite-strain Total-Lagrangian elasticity.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct NonlinearMechanicsSolverConfigIR {
    #[serde(default = "default_newton_max_iterations")]
    pub newton_max_iterations: u32,
    #[serde(default = "default_newton_rtol")]
    pub newton_rtol: f64,
    #[serde(default = "default_newton_atol")]
    pub newton_atol: f64,
    #[serde(default = "default_load_steps")]
    pub load_steps: u32,
}

impl Default for NonlinearMechanicsSolverConfigIR {
    fn default() -> Self {
        Self {
            newton_max_iterations: default_newton_max_iterations(),
            newton_rtol: default_newton_rtol(),
            newton_atol: default_newton_atol(),
            load_steps: default_load_steps(),
        }
    }
}

/// Compliant internal mechanical interface between two elastic domains (`object_a`, `object_b`).
///
/// Schoenberg linear-slip law on internal interface `Gamma_if` with unit normal `n` (`a -> b`):
///   `[[sigma . n]] = 0`, `t = K_if [[u]] + D_if [[u_dot]]`,
///   `K_if = K_n (n x n) + K_t1 (t1 x t1) + K_t2 (t2 x t2)` (SPD, `[N/m^3 = Pa/m]`),
///   `D_if = D_n (n x n) + D_t1 (t1 x t1) + D_t2 (t2 x t2)` (PSD, `[Pa*s/m]`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MechanicalInterfaceIR {
    SchoenbergLinearSlip {
        id: String,
        object_a: String,
        object_b: String,
        /// Normal interface stiffness `K_n > 0` [N/m^3 = Pa/m].
        k_n_pa_per_m: f64,
        /// First tangential interface stiffness `K_t1 > 0` [N/m^3 = Pa/m].
        k_t1_pa_per_m: f64,
        /// Second tangential interface stiffness `K_t2 > 0` [N/m^3 = Pa/m].
        k_t2_pa_per_m: f64,
        /// Passive normal viscous interface damping `D_n >= 0` [Pa*s/m].
        #[serde(default)]
        d_n_pa_s_per_m: f64,
        /// Passive first tangential viscous interface damping `D_t1 >= 0` [Pa*s/m].
        #[serde(default)]
        d_t1_pa_s_per_m: f64,
        /// Passive second tangential viscous interface damping `D_t2 >= 0` [Pa*s/m].
        #[serde(default)]
        d_t2_pa_s_per_m: f64,
        /// Optional explicit unit normal vector pointing from `object_a` to `object_b`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normal: Option<[f64; 3]>,
        /// Optional reference vector defining local tangent axis `t1` (projected orthogonal to `n`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tangent_axis: Option<[f64; 3]>,
    },
}

impl MechanicalInterfaceIR {
    pub fn id(&self) -> &str {
        match self {
            Self::SchoenbergLinearSlip { id, .. } => id,
        }
    }

    pub fn object_a(&self) -> &str {
        match self {
            Self::SchoenbergLinearSlip { object_a, .. } => object_a,
        }
    }

    pub fn object_b(&self) -> &str {
        match self {
            Self::SchoenbergLinearSlip { object_b, .. } => object_b,
        }
    }
}

/// Multi-domain elasticity module attached to an FM (`Ω_FM`) or NM (`Ω_NM`) object.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObjectElasticityModuleIR {
    pub id: String,
    pub object_id: String,
    pub density_kg_m3: f64,
    pub stiffness: StiffnessTensorIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crystal_rotation_so3: Option<[[f64; 3]; 3]>,
    #[serde(default)]
    pub damping: MechanicalDampingIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absorbing_boundary: Option<crate::SpatialAbsorbingLayerIR>,
    #[serde(default)]
    pub thermal_bath_enabled: bool,
    /// Strain kinematics (`small_strain` default, or finite-strain `green_lagrange`).
    #[serde(default, skip_serializing_if = "ElasticKinematicsIR::is_small_strain")]
    pub kinematics: ElasticKinematicsIR,
    /// Hyperelastic constitutive law when `kinematics == GreenLagrange` (default SVK).
    #[serde(
        default,
        skip_serializing_if = "FiniteStrainConstitutiveModelIR::is_default_svk"
    )]
    pub constitutive_model: FiniteStrainConstitutiveModelIR,
}

fn default_include_lattice_rotation() -> bool {
    true
}

pub fn default_shape_normal() -> [f64; 3] {
    [0.0, 0.0, 1.0]
}

/// Magnetoelastic coupling module attached exclusively to an FM (`Ω_FM`) object.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObjectMagnetoelasticModuleIR {
    pub id: String,
    pub object_id: String,
    pub law: MagnetostrictionLawIR,
    #[serde(default = "default_include_lattice_rotation")]
    pub include_lattice_rotation: bool,
    /// Enable Xu et al. Nanson surface-tilt shape-anisotropy coupling.
    #[serde(default)]
    pub include_shape_rotation: bool,
    /// Enable Barnett / Einstein-de Haas gyromagnetic lattice-rotation coupling.
    #[serde(default)]
    pub include_barnett_gyromagnetic: bool,
    #[serde(default)]
    pub anisotropy_reference: AnisotropyReferenceIR,
    /// Reference unit film/surface normal `n_0` for Nanson shape-rotation coupling.
    #[serde(default = "default_shape_normal")]
    pub shape_normal: [f64; 3],
}

/// External acoustic / optoacoustic surface or harmonic drive.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AcousticDriveIR {
    IdtSurfaceTraction {
        drive_id: String,
        object_id: String,
        surface: String,
        center_m: [f64; 3],
        direction: [f64; 3],
        pitch_m: f64,
        finger_pairs: u32,
        metallization_ratio: f64,
        aperture_m: f64,
        traction_amplitude_pa: [f64; 3],
        frequency_hz: f64,
        phase_rad: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        envelope: Option<crate::TimeEnvelopeIR>,
    },
    PicosecondLaserStrain {
        drive_id: String,
        object_id: String,
        surface: String,
        sigma_peak_pa: f64,
        absorption_depth_m: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spot_radius_m: Option<f64>,
        t0_s: f64,
        tau_rise_s: f64,
        tau_cool_s: f64,
    },
    HarmonicSurfaceTraction {
        drive_id: String,
        object_id: String,
        surface: String,
        traction_phasor_pa: [[f64; 2]; 3],
    },
}

impl AcousticDriveIR {
    pub fn drive_id(&self) -> &str {
        match self {
            Self::IdtSurfaceTraction { drive_id, .. }
            | Self::PicosecondLaserStrain { drive_id, .. }
            | Self::HarmonicSurfaceTraction { drive_id, .. } => drive_id,
        }
    }

    pub fn object_id(&self) -> &str {
        match self {
            Self::IdtSurfaceTraction { object_id, .. }
            | Self::PicosecondLaserStrain { object_id, .. }
            | Self::HarmonicSurfaceTraction { object_id, .. } => object_id,
        }
    }
}

/// Certified equilibrium mechanical state handoff from quasistatic relaxation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EquilibriumMechanicalStateIR {
    pub u0_tensor_id: String,
    /// SHA-256 of exactly the displacement bytes passed to the JSON decoder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub u0_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eps0_tensor_id: Option<String>,
    pub elastic_residual_norm: f64,
    /// Assigned by the stage executor only. Authored JSON cannot claim a measured residual.
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub producer: Option<MechanicalEquilibriumProducerIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MechanicalEquilibriumProducerIR {
    pub run_id: String,
    pub stage_id: String,
    pub step: u64,
    pub m0_sha256: String,
    pub domain_fingerprint: String,
    pub static_source_sha256: String,
}

/// External mechanical load.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MechanicalLoadIR {
    BodyForce { f: [f64; 3] },
    PrescribedStrain { strain: [f64; 6] },
    PrescribedStress { stress: [f64; 6] },
}

/// Mechanical coupling mode within DynamicsIR.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MechanicsIR {
    /// Omit elastic evolution and magnetoelastic coupling on this stage.
    #[serde(rename = "none")]
    Disabled,
    PrescribedStrain,
    QuasistaticElasticity {
        max_picard_iterations: u32,
        picard_tolerance: f64,
    },
    Elastodynamics {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mechanical_dt: Option<f64>,
    },
}

// ---------------------------------------------------------------------------
// Piezoelectricity & Electric Boundary Conditions IR types (Track B1 / G12)
// ---------------------------------------------------------------------------

fn default_idt_bipolar() -> bool {
    true
}

/// Coupled piezoelectric module attached to an elastic solid (`Ω_NM`) or
/// magnetoelastic ferromagnet (`Ω_FM`) object alongside `ObjectElasticityModuleIR`.
///
/// Exact SI stress-charge constitutive law (IEEE Std 176-1987):
///   `T_V = C^E_V * eps_V - e_V^T * E`
///   `D   = e_V   * eps_V + eps^S * E`,   `E = -grad(phi_e)`,   `div(D) = rho_free`
///
/// Voigt order: `[11, 22, 33, 23, 13, 12]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ObjectPiezoelectricModuleIR {
    pub id: String,
    pub object_id: String,
    /// Crystal-frame piezoelectric stress tensor `e_{kI}` [C/m^2],
    /// 3 rows (electric axes x, y, z) x 6 Voigt columns `[11, 22, 33, 23, 13, 12]`.
    pub e_voigt_c_per_m2: [[f64; 6]; 3],
    /// Crystal-frame symmetric SPD clamped-strain permittivity `epsilon^S` [F/m],
    /// row-major upper triangle `[eps_11, eps_12, eps_13, eps_22, eps_23, eps_33]`.
    pub epsilon_s_upper_f_per_m: [f64; 6],
    /// Optional prescribed free volume charge density `rho_free` [C/m^3] (default 0.0).
    #[serde(default)]
    pub free_charge_density_c_per_m3: f64,
    /// Optional explicit crystal-to-lab rotation `R in SO(3)`.
    /// When `None`, inherits `crystal_rotation_so3` from the owner's `ObjectElasticityModuleIR`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crystal_rotation_so3: Option<[[f64; 3]; 3]>,
}

/// Quasi-electrostatic / piezoelectric boundary condition on `∂Ω_piezo`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ElectricBoundaryConditionIR {
    /// Prescribed Dirichlet electric potential `phi_e = voltage_v * envelope(t)` [V]
    /// (or complex harmonic phasor `voltage_phasor_v = [Re, Im]` [V] in FrequencyResponse).
    DirichletPotential {
        surface: String,
        voltage_v: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voltage_phasor_v: Option<[f64; 2]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        envelope: Option<crate::TimeEnvelopeIR>,
    },
    /// Grounded short-circuit electrode: `phi_e = 0` [V] on `surface`.
    Grounded {
        surface: String,
    },
    /// Electrically open-circuit insulating boundary: `D · n = 0` on `surface`.
    OpenCircuit {
        surface: String,
    },
    /// Floating equipotential electrode: `phi_e = V_float` (unknown constant on `surface`)
    /// subject to total free electrode charge constraint
    /// `Q_0 = -∫_Γ (D · n_out) dS = ∫_Γ (D · n_in) dS = total_charge_c` [C].
    FloatingElectrode {
        electrode_id: String,
        surface: String,
        #[serde(default)]
        total_charge_c: f64,
    },
    /// Interdigital transducer (IDT) alternating-finger voltage drive on `surface`.
    ///
    /// Periodic along unit `direction` with spatial wavelength `lambda_SAW = 2 * pitch_m`
    /// and `finger_pairs` pairs of alternating fingers (`+V, -V` when `bipolar = true`;
    /// `+V, 0` when `bipolar = false`).
    IdtVoltageDrive {
        drive_id: String,
        object_id: String,
        surface: String,
        center_m: [f64; 3],
        direction: [f64; 3],
        pitch_m: f64,
        finger_pairs: u32,
        metallization_ratio: f64,
        aperture_m: f64,
        voltage_amplitude_v: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voltage_phasor_v: Option<[f64; 2]>,
        frequency_hz: f64,
        #[serde(default)]
        phase_rad: f64,
        #[serde(default = "default_idt_bipolar")]
        bipolar: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        envelope: Option<crate::TimeEnvelopeIR>,
    },
}
