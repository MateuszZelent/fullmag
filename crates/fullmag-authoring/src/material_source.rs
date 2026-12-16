//! Optional catalog provenance. It never supplies effective solver parameters.
use crate::SceneMaterialReference;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MaterialClass {
    #[default]
    Ferromagnet,
    Magnetoelastic,
    ElasticSolid,
}

impl MaterialClass {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::Ferromagnet)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ferromagnet => "ferromagnet",
            Self::Magnetoelastic => "magnetoelastic",
            Self::ElasticSolid => "elastic_solid",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MaterialElasticSymmetry {
    Isotropic,
    Cubic,
    Hexagonal,
    /// Canonical wire string is "trigonal_3m"; alias accepts fullmag-ir's StiffnessTensorIR tag "trigonal3m".
    #[serde(rename = "trigonal_3m", alias = "trigonal3m")]
    Trigonal3m,
    /// Canonical wire string is "tetragonal_4mmm"; alias accepts fullmag-ir's StiffnessTensorIR tag "tetragonal4mmm".
    #[serde(rename = "tetragonal_4mmm", alias = "tetragonal4mmm")]
    Tetragonal4mmm,
    Orthorhombic,
    /// Canonical wire string is "anisotropic"; aliases accept IR and legacy DSL tags.
    #[serde(
        rename = "anisotropic",
        alias = "anisotropic_voigt21",
        alias = "anisotropic_voigt_21",
        alias = "general_anisotropic"
    )]
    Anisotropic,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MaterialMechanicalDamping {
    /// Zero mechanical damping.
    None,
    /// Mass-proportional Rayleigh-like drag `f_damp = -rho * eta_m * v` [s^-1].
    MassProportional { eta_m_per_s: f64 },
    /// Kelvin-Voigt viscous stress `sigma_visc = eta_V : eps_dot`.
    /// Strict XOR: either `viscosity_voigt_pa_s` (21 upper-triangular Voigt entries [Pa*s], PSD)
    /// OR both `fq_longitudinal_hz` and `fq_transverse_hz` (> 0 [Hz], Akhiezer f*Q products
    /// resolved via `eta_V = D C_V D` at IR lowering).
    KelvinVoigt {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        viscosity_voigt_pa_s: Option<[f64; 21]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fq_longitudinal_hz: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fq_transverse_hz: Option<f64>,
    },
    /// Rayleigh proportional damping `C = alpha_R M + beta_R K`.
    Rayleigh { alpha_r_per_s: f64, beta_r_s: f64 },
    /// Combined mass-proportional drag + Kelvin-Voigt viscous tensor.
    Combined {
        eta_m_per_s: f64,
        viscosity_voigt_pa_s: [f64; 21],
    },
}

pub const VOIGT21_DIAGONAL_INDICES: [usize; 6] = [0, 6, 11, 15, 18, 20];
pub const SO3_TOLERANCE: f64 = 1.0e-12;
const IDENTITY_3X3: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MaterialMagnetoelasticKind {
    Isotropic,
    Cubic,
    Hexagonal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MaterialAnisotropyReference {
    Clamped,
    StressFree,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneMaterialSourceKind {
    Builtin,
    Custom,
    Modified,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SceneMaterialSourceProperties {
    #[serde(default, rename = "Ms")]
    pub ms: Option<f64>,
    #[serde(default, rename = "Aex")]
    pub aex: Option<f64>,
    #[serde(
        default,
        rename = "A_perp",
        alias = "exchange_stiffness_perp",
        alias = "aex_perp",
        skip_serializing_if = "Option::is_none"
    )]
    pub a_perp: Option<f64>,
    #[serde(
        default,
        rename = "Tc",
        alias = "curie_temperature",
        alias = "tc",
        skip_serializing_if = "Option::is_none"
    )]
    pub tc: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha: Option<f64>,
    #[serde(default, rename = "Dind")]
    pub dind: Option<f64>,
    #[serde(default, rename = "Dbulk")]
    pub dbulk: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density_kg_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elastic_symmetry: Option<MaterialElasticSymmetry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub youngs_modulus_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poissons_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c11_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c12_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c44_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c13_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c33_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c14_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c22_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c23_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c55_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c66_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voigt_21_pa: Option<[f64; 21]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crystal_rotation_so3: Option<[[f64; 3]; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_damping_eta_m_per_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_damping: Option<MaterialMechanicalDamping>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetoelastic_kind: Option<MaterialMagnetoelasticKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b1_j_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b2_j_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b3_j_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b4_j_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lambda_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lambda_100: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lambda_111: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anisotropy_reference: Option<MaterialAnisotropyReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_lattice_rotation: Option<bool>,
}

impl SceneMaterialSourceProperties {
    pub fn has_magnetic_fields(&self) -> bool {
        self.ms.is_some()
            || self.aex.is_some()
            || self.a_perp.is_some()
            || self.tc.is_some()
            || self.alpha.is_some()
            || self.dind.is_some()
            || self.dbulk.is_some()
    }

    pub fn has_mechanical_fields(&self) -> bool {
        self.density_kg_m3.is_some()
            || self.elastic_symmetry.is_some()
            || self.youngs_modulus_pa.is_some()
            || self.poissons_ratio.is_some()
            || self.c11_pa.is_some()
            || self.c12_pa.is_some()
            || self.c44_pa.is_some()
            || self.c13_pa.is_some()
            || self.c33_pa.is_some()
            || self.c14_pa.is_some()
            || self.c22_pa.is_some()
            || self.c23_pa.is_some()
            || self.c55_pa.is_some()
            || self.c66_pa.is_some()
            || self.voigt_21_pa.is_some()
            || self.crystal_rotation_so3.is_some()
            || self.mechanical_damping_eta_m_per_s.is_some()
            || self.mechanical_damping.is_some()
    }

    pub fn has_magnetoelastic_fields(&self) -> bool {
        self.magnetoelastic_kind.is_some()
            || self.b1_j_m3.is_some()
            || self.b2_j_m3.is_some()
            || self.b3_j_m3.is_some()
            || self.b4_j_m3.is_some()
            || self.lambda_s.is_some()
            || self.lambda_100.is_some()
            || self.lambda_111.is_some()
            || self.anisotropy_reference.is_some()
            || self.include_lattice_rotation.is_some()
    }

    /// Assembles the full symmetric 6x6 crystal-frame Voigt stiffness matrix `[11, 22, 33, 23, 13, 12]`
    /// in Pascals for any of the 7 supported elastic crystal symmetries.
    pub fn voigt_matrix_6x6(&self) -> Result<[[f64; 6]; 6], String> {
        let symmetry = self
            .elastic_symmetry
            .ok_or_else(|| "mechanical material requires elastic_symmetry".to_string())?;
        let mut c = [[0.0_f64; 6]; 6];
        match symmetry {
            MaterialElasticSymmetry::Isotropic => {
                let e = self
                    .youngs_modulus_pa
                    .ok_or_else(|| "isotropic elasticity requires youngs_modulus_pa".to_string())?;
                let nu = self
                    .poissons_ratio
                    .ok_or_else(|| "isotropic elasticity requires poissons_ratio".to_string())?;
                if !e.is_finite() || e <= 0.0 {
                    return Err(
                        "isotropic elasticity requires finite youngs_modulus_pa > 0".into(),
                    );
                }
                if !nu.is_finite() || nu <= -1.0 || nu >= 0.5 {
                    return Err(
                        "isotropic elasticity requires finite poissons_ratio strictly in (-1, 0.5)"
                            .into(),
                    );
                }
                let mu = e / (2.0 * (1.0 + nu));
                let lambda = (e * nu) / ((1.0 + nu) * (1.0 - 2.0 * nu));
                if !mu.is_finite() || !lambda.is_finite() {
                    return Err(
                        "isotropic moduli fail Born stability (mu > 0 and 3*lambda + 2*mu > 0)"
                            .into(),
                    );
                }
                let c11 = lambda + 2.0 * mu;
                let c12 = lambda;
                let c44 = mu;
                for i in 0..3 {
                    for j in 0..3 {
                        c[i][j] = if i == j { c11 } else { c12 };
                    }
                }
                c[3][3] = c44;
                c[4][4] = c44;
                c[5][5] = c44;
            }
            MaterialElasticSymmetry::Cubic => {
                let c11 = self
                    .c11_pa
                    .ok_or_else(|| "cubic elasticity requires c11_pa".to_string())?;
                let c12 = self
                    .c12_pa
                    .ok_or_else(|| "cubic elasticity requires c12_pa".to_string())?;
                let c44 = self
                    .c44_pa
                    .ok_or_else(|| "cubic elasticity requires c44_pa".to_string())?;
                if ![c11, c12, c44].iter().all(|v| v.is_finite()) {
                    return Err("cubic elastic moduli must be finite".into());
                }
                for i in 0..3 {
                    for j in 0..3 {
                        c[i][j] = if i == j { c11 } else { c12 };
                    }
                }
                c[3][3] = c44;
                c[4][4] = c44;
                c[5][5] = c44;
            }
            MaterialElasticSymmetry::Hexagonal => {
                let c11 = self
                    .c11_pa
                    .ok_or_else(|| "hexagonal elasticity requires c11_pa".to_string())?;
                let c12 = self
                    .c12_pa
                    .ok_or_else(|| "hexagonal elasticity requires c12_pa".to_string())?;
                let c13 = self
                    .c13_pa
                    .ok_or_else(|| "hexagonal elasticity requires c13_pa".to_string())?;
                let c33 = self
                    .c33_pa
                    .ok_or_else(|| "hexagonal elasticity requires c33_pa".to_string())?;
                let c44 = self
                    .c44_pa
                    .ok_or_else(|| "hexagonal elasticity requires c44_pa".to_string())?;
                if ![c11, c12, c13, c33, c44].iter().all(|v| v.is_finite()) {
                    return Err("hexagonal elastic moduli must be finite".into());
                }
                c[0][0] = c11;
                c[1][1] = c11;
                c[2][2] = c33;
                c[0][1] = c12;
                c[1][0] = c12;
                c[0][2] = c13;
                c[2][0] = c13;
                c[1][2] = c13;
                c[2][1] = c13;
                c[3][3] = c44;
                c[4][4] = c44;
                c[5][5] = 0.5 * (c11 - c12);
            }
            MaterialElasticSymmetry::Trigonal3m => {
                let c11 = self
                    .c11_pa
                    .ok_or_else(|| "trigonal_3m elasticity requires c11_pa".to_string())?;
                let c12 = self
                    .c12_pa
                    .ok_or_else(|| "trigonal_3m elasticity requires c12_pa".to_string())?;
                let c13 = self
                    .c13_pa
                    .ok_or_else(|| "trigonal_3m elasticity requires c13_pa".to_string())?;
                let c14 = self
                    .c14_pa
                    .ok_or_else(|| "trigonal_3m elasticity requires c14_pa".to_string())?;
                let c33 = self
                    .c33_pa
                    .ok_or_else(|| "trigonal_3m elasticity requires c33_pa".to_string())?;
                let c44 = self
                    .c44_pa
                    .ok_or_else(|| "trigonal_3m elasticity requires c44_pa".to_string())?;
                if ![c11, c12, c13, c14, c33, c44].iter().all(|v| v.is_finite()) {
                    return Err("trigonal_3m elastic moduli must be finite".into());
                }
                c[0][0] = c11;
                c[1][1] = c11;
                c[2][2] = c33;
                c[0][1] = c12;
                c[1][0] = c12;
                c[0][2] = c13;
                c[2][0] = c13;
                c[1][2] = c13;
                c[2][1] = c13;
                c[3][3] = c44;
                c[4][4] = c44;
                c[5][5] = 0.5 * (c11 - c12);
                c[0][3] = c14;
                c[3][0] = c14;
                c[1][3] = -c14;
                c[3][1] = -c14;
                c[4][5] = c14;
                c[5][4] = c14;
            }
            MaterialElasticSymmetry::Tetragonal4mmm => {
                let c11 = self
                    .c11_pa
                    .ok_or_else(|| "tetragonal_4mmm elasticity requires c11_pa".to_string())?;
                let c12 = self
                    .c12_pa
                    .ok_or_else(|| "tetragonal_4mmm elasticity requires c12_pa".to_string())?;
                let c13 = self
                    .c13_pa
                    .ok_or_else(|| "tetragonal_4mmm elasticity requires c13_pa".to_string())?;
                let c33 = self
                    .c33_pa
                    .ok_or_else(|| "tetragonal_4mmm elasticity requires c33_pa".to_string())?;
                let c44 = self
                    .c44_pa
                    .ok_or_else(|| "tetragonal_4mmm elasticity requires c44_pa".to_string())?;
                let c66 = self
                    .c66_pa
                    .ok_or_else(|| "tetragonal_4mmm elasticity requires c66_pa".to_string())?;
                if ![c11, c12, c13, c33, c44, c66].iter().all(|v| v.is_finite()) {
                    return Err("tetragonal_4mmm elastic moduli must be finite".into());
                }
                c[0][0] = c11;
                c[1][1] = c11;
                c[2][2] = c33;
                c[0][1] = c12;
                c[1][0] = c12;
                c[0][2] = c13;
                c[2][0] = c13;
                c[1][2] = c13;
                c[2][1] = c13;
                c[3][3] = c44;
                c[4][4] = c44;
                c[5][5] = c66;
            }
            MaterialElasticSymmetry::Orthorhombic => {
                let c11 = self
                    .c11_pa
                    .ok_or_else(|| "orthorhombic elasticity requires c11_pa".to_string())?;
                let c12 = self
                    .c12_pa
                    .ok_or_else(|| "orthorhombic elasticity requires c12_pa".to_string())?;
                let c13 = self
                    .c13_pa
                    .ok_or_else(|| "orthorhombic elasticity requires c13_pa".to_string())?;
                let c22 = self
                    .c22_pa
                    .ok_or_else(|| "orthorhombic elasticity requires c22_pa".to_string())?;
                let c23 = self
                    .c23_pa
                    .ok_or_else(|| "orthorhombic elasticity requires c23_pa".to_string())?;
                let c33 = self
                    .c33_pa
                    .ok_or_else(|| "orthorhombic elasticity requires c33_pa".to_string())?;
                let c44 = self
                    .c44_pa
                    .ok_or_else(|| "orthorhombic elasticity requires c44_pa".to_string())?;
                let c55 = self
                    .c55_pa
                    .ok_or_else(|| "orthorhombic elasticity requires c55_pa".to_string())?;
                let c66 = self
                    .c66_pa
                    .ok_or_else(|| "orthorhombic elasticity requires c66_pa".to_string())?;
                if ![c11, c12, c13, c22, c23, c33, c44, c55, c66]
                    .iter()
                    .all(|v| v.is_finite())
                {
                    return Err("orthorhombic elastic moduli must be finite".into());
                }
                c[0][0] = c11;
                c[1][1] = c22;
                c[2][2] = c33;
                c[0][1] = c12;
                c[1][0] = c12;
                c[0][2] = c13;
                c[2][0] = c13;
                c[1][2] = c23;
                c[2][1] = c23;
                c[3][3] = c44;
                c[4][4] = c55;
                c[5][5] = c66;
            }
            MaterialElasticSymmetry::Anisotropic => {
                let upper = self
                    .voigt_21_pa
                    .ok_or_else(|| "anisotropic elasticity requires voigt_21_pa".to_string())?;
                if upper.iter().any(|v| !v.is_finite()) {
                    return Err("anisotropic voigt_21_pa entries must be finite".into());
                }
                let mut idx = 0usize;
                for r in 0..6 {
                    for col in r..6 {
                        let v = upper[idx];
                        c[r][col] = v;
                        c[col][r] = v;
                        idx += 1;
                    }
                }
            }
        }
        Ok(c)
    }

    /// Resolves structured `mechanical_damping` and legacy scalar `mechanical_damping_eta_m_per_s`
    /// while validating variant constraints and enforcing coexistence consistency.
    pub fn resolve_mechanical_damping(&self) -> Result<MaterialMechanicalDamping, String> {
        if let Some(eta) = self.mechanical_damping_eta_m_per_s {
            if !eta.is_finite() || eta < 0.0 {
                return Err(
                    "invalid mechanical_damping_eta_m_per_s: expected a finite non-negative value"
                        .into(),
                );
            }
        }
        if let Some(damping) = &self.mechanical_damping {
            validate_material_mechanical_damping(damping)?;
        }
        match (self.mechanical_damping_eta_m_per_s, &self.mechanical_damping) {
            (Some(eta), Some(MaterialMechanicalDamping::None)) => {
                if eta == 0.0 {
                    Ok(MaterialMechanicalDamping::None)
                } else {
                    Err(
                        "conflicting mechanical_damping and mechanical_damping_eta_m_per_s; specify only one"
                            .into(),
                    )
                }
            }
            (
                Some(eta),
                Some(MaterialMechanicalDamping::MassProportional { eta_m_per_s }),
            ) => {
                let tol = 1.0e-12 * eta.abs().max(eta_m_per_s.abs()) + 1.0e-15;
                if (eta - eta_m_per_s).abs() <= tol {
                    Ok(MaterialMechanicalDamping::MassProportional {
                        eta_m_per_s: *eta_m_per_s,
                    })
                } else {
                    Err(
                        "conflicting mechanical_damping and mechanical_damping_eta_m_per_s; specify only one"
                            .into(),
                    )
                }
            }
            (Some(_), Some(_)) => Err(
                "conflicting mechanical_damping and mechanical_damping_eta_m_per_s; specify only one"
                    .into(),
            ),
            (None, Some(damping)) => Ok(damping.clone()),
            (Some(eta), None) => {
                if eta > 0.0 {
                    Ok(MaterialMechanicalDamping::MassProportional { eta_m_per_s: eta })
                } else {
                    Ok(MaterialMechanicalDamping::None)
                }
            }
            (None, None) => Ok(MaterialMechanicalDamping::None),
        }
    }

    pub fn to_elasticity_module_ir(
        &self,
        object_id: &str,
    ) -> Result<fullmag_ir::ObjectElasticityModuleIR, String> {
        validate_mechanical_properties(self)?;
        let density_kg_m3 = self
            .density_kg_m3
            .ok_or_else(|| "missing density_kg_m3 for elasticity module".to_string())?;
        let symmetry = self
            .elastic_symmetry
            .ok_or_else(|| "missing elastic_symmetry for elasticity module".to_string())?;
        let stiffness = match symmetry {
            MaterialElasticSymmetry::Isotropic => {
                let e = self
                    .youngs_modulus_pa
                    .ok_or_else(|| "missing youngs_modulus_pa".to_string())?;
                let nu = self
                    .poissons_ratio
                    .ok_or_else(|| "missing poissons_ratio".to_string())?;
                let mu_pa = e / (2.0 * (1.0 + nu));
                let lambda_pa = (e * nu) / ((1.0 + nu) * (1.0 - 2.0 * nu));
                fullmag_ir::StiffnessTensorIR::Isotropic { lambda_pa, mu_pa }
            }
            MaterialElasticSymmetry::Cubic => fullmag_ir::StiffnessTensorIR::Cubic {
                c11_pa: self.c11_pa.ok_or_else(|| "missing c11_pa".to_string())?,
                c12_pa: self.c12_pa.ok_or_else(|| "missing c12_pa".to_string())?,
                c44_pa: self.c44_pa.ok_or_else(|| "missing c44_pa".to_string())?,
            },
            MaterialElasticSymmetry::Hexagonal => fullmag_ir::StiffnessTensorIR::Hexagonal {
                c11_pa: self.c11_pa.ok_or_else(|| "missing c11_pa".to_string())?,
                c12_pa: self.c12_pa.ok_or_else(|| "missing c12_pa".to_string())?,
                c13_pa: self.c13_pa.ok_or_else(|| "missing c13_pa".to_string())?,
                c33_pa: self.c33_pa.ok_or_else(|| "missing c33_pa".to_string())?,
                c44_pa: self.c44_pa.ok_or_else(|| "missing c44_pa".to_string())?,
            },
            MaterialElasticSymmetry::Trigonal3m => fullmag_ir::StiffnessTensorIR::Trigonal3m {
                c11_pa: self.c11_pa.ok_or_else(|| "missing c11_pa".to_string())?,
                c12_pa: self.c12_pa.ok_or_else(|| "missing c12_pa".to_string())?,
                c13_pa: self.c13_pa.ok_or_else(|| "missing c13_pa".to_string())?,
                c14_pa: self.c14_pa.ok_or_else(|| "missing c14_pa".to_string())?,
                c33_pa: self.c33_pa.ok_or_else(|| "missing c33_pa".to_string())?,
                c44_pa: self.c44_pa.ok_or_else(|| "missing c44_pa".to_string())?,
            },
            MaterialElasticSymmetry::Tetragonal4mmm => {
                fullmag_ir::StiffnessTensorIR::Tetragonal4mmm {
                    c11_pa: self.c11_pa.ok_or_else(|| "missing c11_pa".to_string())?,
                    c12_pa: self.c12_pa.ok_or_else(|| "missing c12_pa".to_string())?,
                    c13_pa: self.c13_pa.ok_or_else(|| "missing c13_pa".to_string())?,
                    c33_pa: self.c33_pa.ok_or_else(|| "missing c33_pa".to_string())?,
                    c44_pa: self.c44_pa.ok_or_else(|| "missing c44_pa".to_string())?,
                    c66_pa: self.c66_pa.ok_or_else(|| "missing c66_pa".to_string())?,
                }
            }
            MaterialElasticSymmetry::Orthorhombic => fullmag_ir::StiffnessTensorIR::Orthorhombic {
                c11_pa: self.c11_pa.ok_or_else(|| "missing c11_pa".to_string())?,
                c12_pa: self.c12_pa.ok_or_else(|| "missing c12_pa".to_string())?,
                c13_pa: self.c13_pa.ok_or_else(|| "missing c13_pa".to_string())?,
                c22_pa: self.c22_pa.ok_or_else(|| "missing c22_pa".to_string())?,
                c23_pa: self.c23_pa.ok_or_else(|| "missing c23_pa".to_string())?,
                c33_pa: self.c33_pa.ok_or_else(|| "missing c33_pa".to_string())?,
                c44_pa: self.c44_pa.ok_or_else(|| "missing c44_pa".to_string())?,
                c55_pa: self.c55_pa.ok_or_else(|| "missing c55_pa".to_string())?,
                c66_pa: self.c66_pa.ok_or_else(|| "missing c66_pa".to_string())?,
            },
            MaterialElasticSymmetry::Anisotropic => {
                fullmag_ir::StiffnessTensorIR::AnisotropicVoigt21 {
                    upper_triangle_pa: self
                        .voigt_21_pa
                        .ok_or_else(|| "missing voigt_21_pa".to_string())?,
                }
            }
        };
        let damping = match self.resolve_mechanical_damping()? {
            MaterialMechanicalDamping::None => fullmag_ir::MechanicalDampingIR::None,
            MaterialMechanicalDamping::MassProportional { eta_m_per_s } => {
                if eta_m_per_s > 0.0 {
                    fullmag_ir::MechanicalDampingIR::MassProportional { eta_m_per_s }
                } else {
                    fullmag_ir::MechanicalDampingIR::None
                }
            }
            MaterialMechanicalDamping::KelvinVoigt {
                viscosity_voigt_pa_s: Some(viscosity_voigt_pa_s),
                fq_longitudinal_hz: None,
                fq_transverse_hz: None,
            } => fullmag_ir::MechanicalDampingIR::KelvinVoigt {
                viscosity_voigt_pa_s,
            },
            MaterialMechanicalDamping::KelvinVoigt {
                viscosity_voigt_pa_s: None,
                fq_longitudinal_hz: Some(fq_l),
                fq_transverse_hz: Some(fq_t),
            } => {
                let stiffness_6x6 = self.voigt_matrix_6x6()?;
                let viscosity_voigt_pa_s =
                    resolve_kelvin_voigt_from_fq(&stiffness_6x6, fq_l, fq_t)?;
                fullmag_ir::MechanicalDampingIR::KelvinVoigt {
                    viscosity_voigt_pa_s,
                }
            }
            MaterialMechanicalDamping::KelvinVoigt { .. } => {
                return Err(
                    "kelvin_voigt damping requires either viscosity_voigt_pa_s or both fq_longitudinal_hz and fq_transverse_hz"
                        .into(),
                );
            }
            MaterialMechanicalDamping::Rayleigh {
                alpha_r_per_s,
                beta_r_s,
            } => fullmag_ir::MechanicalDampingIR::Rayleigh {
                alpha_r_per_s,
                beta_r_s,
            },
            MaterialMechanicalDamping::Combined {
                eta_m_per_s,
                viscosity_voigt_pa_s,
            } => fullmag_ir::MechanicalDampingIR::Combined {
                eta_m_per_s,
                viscosity_voigt_pa_s,
            },
        };
        Ok(fullmag_ir::ObjectElasticityModuleIR {
            id: format!("{object_id}_elasticity"),
            object_id: object_id.to_string(),
            density_kg_m3,
            stiffness,
            crystal_rotation_so3: self.crystal_rotation_so3,
            damping,
            absorbing_boundary: None,
            thermal_bath_enabled: false,
            kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
            constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
        })
    }

    pub fn to_magnetoelastic_module_ir(
        &self,
        object_id: &str,
    ) -> Result<fullmag_ir::ObjectMagnetoelasticModuleIR, String> {
        validate_mechanical_properties(self)?;
        validate_magnetoelastic_properties(self)?;
        let kind = self
            .magnetoelastic_kind
            .ok_or_else(|| "missing magnetoelastic_kind for magnetoelastic module".to_string())?;
        let law_name = format!("{object_id}_mel");
        let law = match kind {
            MaterialMagnetoelasticKind::Isotropic => fullmag_ir::MagnetostrictionLawIR::Isotropic {
                name: law_name,
                lambda_s: self
                    .lambda_s
                    .ok_or_else(|| "missing lambda_s for isotropic magnetoelastic law".to_string())?,
            },
            MaterialMagnetoelasticKind::Cubic => {
                let (c11_minus_c12, c44) = match self.elastic_symmetry {
                    Some(MaterialElasticSymmetry::Cubic) => {
                        let c11 = self.c11_pa.unwrap_or_default();
                        let c12 = self.c12_pa.unwrap_or_default();
                        let c44 = self.c44_pa.unwrap_or_default();
                        (c11 - c12, c44)
                    }
                    Some(MaterialElasticSymmetry::Isotropic) => {
                        let e = self.youngs_modulus_pa.unwrap_or_default();
                        let nu = self.poissons_ratio.unwrap_or_default();
                        let mu = e / (2.0 * (1.0 + nu));
                        (2.0 * mu, mu)
                    }
                    _ => (0.0, 0.0),
                };
                let b1 = match (self.b1_j_m3, self.lambda_100) {
                    (Some(b1), None) => b1,
                    (None, Some(lambda_100)) => -1.5 * c11_minus_c12 * lambda_100,
                    _ => {
                        return Err(
                            "cubic magnetoelastic coupling requires exactly one of b1_j_m3 or lambda_100"
                                .to_string(),
                        )
                    }
                };
                let b2 = match (self.b2_j_m3, self.lambda_111) {
                    (Some(b2), None) => b2,
                    (None, Some(lambda_111)) => -3.0 * c44 * lambda_111,
                    _ => {
                        return Err(
                            "cubic magnetoelastic coupling requires exactly one of b2_j_m3 or lambda_111"
                                .to_string(),
                        )
                    }
                };
                fullmag_ir::MagnetostrictionLawIR::Cubic {
                    name: law_name,
                    b1,
                    b2,
                }
            }
            MaterialMagnetoelasticKind::Hexagonal => fullmag_ir::MagnetostrictionLawIR::Hexagonal {
                name: law_name,
                b1_pa: self.b1_j_m3.ok_or_else(|| "missing b1_j_m3".to_string())?,
                b2_pa: self.b2_j_m3.ok_or_else(|| "missing b2_j_m3".to_string())?,
                b3_pa: self.b3_j_m3.ok_or_else(|| "missing b3_j_m3".to_string())?,
                b4_pa: self.b4_j_m3.ok_or_else(|| "missing b4_j_m3".to_string())?,
            },
        };
        let anisotropy_reference = match self.anisotropy_reference {
            Some(MaterialAnisotropyReference::Clamped) => fullmag_ir::AnisotropyReferenceIR::Clamped,
            Some(MaterialAnisotropyReference::StressFree) | None => {
                fullmag_ir::AnisotropyReferenceIR::StressFree
            }
        };
        Ok(fullmag_ir::ObjectMagnetoelasticModuleIR {
            id: format!("{object_id}_magnetoelastic"),
            object_id: object_id.to_string(),
            law,
            include_lattice_rotation: self.include_lattice_rotation.unwrap_or(true),
            include_shape_rotation: false,
            include_barnett_gyromagnetic: false,
            anisotropy_reference,
            shape_normal: [0.0, 0.0, 1.0],
        })
    }
}

/// A stable published material key and the provenance recorded at publication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneMaterialVersionSource {
    pub family: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copied_from_family: Option<String>,
}

pub const PUBLISHED_MATERIAL_ID_PREFIX: &str = "custom:published:";

impl SceneMaterialVersionSource {
    pub fn catalog_id(&self) -> String {
        format!(
            "{PUBLISHED_MATERIAL_ID_PREFIX}{}:{}",
            self.family, self.version
        )
    }

    pub fn validate(&self) -> Result<(), String> {
        validate_material_version_key("family", &self.family)?;
        validate_material_version_key("version", &self.version)?;
        if let Some(family) = &self.copied_from_family {
            validate_material_version_key("copied_from_family", family)?;
            if family == &self.family {
                return Err("copied_from_family must differ from the published family".into());
            }
        }
        if let Some(project) = &self.source_project {
            validate_material_source_project(project)?;
        }
        Ok(())
    }
}

pub fn validate_material_source_project(project: &str) -> Result<(), String> {
    if project.trim().is_empty() || project.len() > 4096 {
        return Err("material source project must contain 1 to 4096 bytes".into());
    }
    Ok(())
}

pub fn validate_material_version_key(field: &str, key: &str) -> Result<(), String> {
    const PYTHON_KEYWORDS: &[&str] = &[
        "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
        "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is",
        "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with",
        "yield",
    ];
    if key.len() > 48
        || !key.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        || PYTHON_KEYWORDS.contains(&key)
    {
        return Err(format!(
            "material {field} must be a non-keyword ASCII Python identifier, starting with a lowercase letter and using at most 48 lowercase letters, digits or underscores"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SceneMaterialSource {
    pub catalog_id: String,
    pub catalog_revision: u64,
    pub name: String,
    pub kind: SceneMaterialSourceKind,
    #[serde(default, skip_serializing_if = "MaterialClass::is_default")]
    pub material_class: MaterialClass,
    pub properties: SceneMaterialSourceProperties,
    #[serde(default)]
    pub references: Vec<SceneMaterialReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<SceneMaterialVersionSource>,
}

/// Validates strict positive-definiteness of a symmetric 6x6 Voigt stiffness matrix
/// using FP64 Cholesky factorization, returning the 6 diagonal pivots `L[i][i]^2`.
pub fn validate_voigt6x6_cholesky_spd(matrix: &[[f64; 6]; 6]) -> Result<[f64; 6], String> {
    for (i, row) in matrix.iter().enumerate() {
        for (j, &val) in row.iter().enumerate() {
            if !val.is_finite() {
                return Err(format!(
                    "non-finite entry at ({}, {}) in 6x6 Voigt stiffness matrix",
                    i + 1,
                    j + 1
                ));
            }
        }
        if row[i] <= 0.0 {
            return Err(format!(
                "diagonal C_{}{} must be > 0 (got {})",
                i + 1,
                i + 1,
                row[i]
            ));
        }
    }
    let mut lower = [[0.0_f64; 6]; 6];
    let mut pivots = [0.0_f64; 6];
    for i in 0..6 {
        for j in 0..=i {
            let mut sum = matrix[i][j];
            for k in 0..j {
                sum -= lower[i][k] * lower[j][k];
            }
            if i == j {
                if !sum.is_finite() || sum <= 0.0 {
                    return Err(format!(
                        "6x6 Voigt stiffness is not strictly positive definite (Cholesky pivot {} = {:.6e} <= 0)",
                        i + 1,
                        sum
                    ));
                }
                lower[i][j] = sum.sqrt();
                pivots[i] = sum;
            } else {
                lower[i][j] = sum / lower[j][j];
            }
        }
    }
    Ok(pivots)
}

/// Validates that a 3x3 row-major matrix belongs to SO(3) within `SO3_TOLERANCE` (1e-12):
/// all entries finite, `max |R^T R - I| <= 1e-12`, and `|det(R) - 1| <= 1e-12`.
pub fn validate_crystal_rotation_so3(matrix: &[[f64; 3]; 3]) -> Result<(), String> {
    if matrix.iter().flatten().any(|v| !v.is_finite()) {
        return Err("crystal_rotation_so3 must contain finite entries".into());
    }
    let mut max_ortho_err = 0.0_f64;
    for i in 0..3 {
        for j in 0..3 {
            let entry = matrix[0][i] * matrix[0][j]
                + matrix[1][i] * matrix[1][j]
                + matrix[2][i] * matrix[2][j];
            let expected = if i == j { 1.0 } else { 0.0 };
            max_ortho_err = max_ortho_err.max((entry - expected).abs());
        }
    }
    if !max_ortho_err.is_finite() || max_ortho_err > SO3_TOLERANCE {
        return Err(format!(
            "crystal_rotation_so3 must be orthonormal within tolerance {SO3_TOLERANCE:e} (max |R^T R - I| = {max_ortho_err:.6e})"
        ));
    }
    let det = matrix[0][0] * (matrix[1][1] * matrix[2][2] - matrix[1][2] * matrix[2][1])
        - matrix[0][1] * (matrix[1][0] * matrix[2][2] - matrix[1][2] * matrix[2][0])
        + matrix[0][2] * (matrix[1][0] * matrix[2][1] - matrix[1][1] * matrix[2][0]);
    if !det.is_finite() || (det - 1.0).abs() > SO3_TOLERANCE {
        return Err(format!(
            "crystal_rotation_so3 must have det(R) == +1 within tolerance {SO3_TOLERANCE:e} (det(R) = {det:.12})"
        ));
    }
    Ok(())
}

/// Validates positive semi-definiteness of a 21-entry upper-triangular Voigt viscosity tensor
/// using 6x6 cyclic Jacobi eigenvalue decomposition (matching `fullmag-ir`), returning the
/// minimum eigenvalue in Pa*s.
pub fn validate_voigt21_psd(upper: &[f64; 21]) -> Result<f64, String> {
    if upper.iter().any(|v| !v.is_finite()) {
        return Err("viscosity_voigt_pa_s entries must be finite".into());
    }
    for &idx in &VOIGT21_DIAGONAL_INDICES {
        if upper[idx] < 0.0 {
            return Err(format!(
                "diagonal viscosity entry at index {idx} must be >= 0 (got {})",
                upper[idx]
            ));
        }
    }
    let scale = upper.iter().fold(0.0_f64, |acc, v| acc.max(v.abs()));
    if scale == 0.0 {
        return Ok(0.0);
    }
    let mut a = [[0.0_f64; 6]; 6];
    let mut idx = 0usize;
    for r in 0..6 {
        for c in r..6 {
            let v = upper[idx] / scale;
            a[r][c] = v;
            a[c][r] = v;
            idx += 1;
        }
    }
    let mut frob_sq = 0.0_f64;
    for row in &a {
        for &v in row {
            frob_sq += v * v;
        }
    }
    let frob = frob_sq.sqrt();
    let eps = 1.0e-15 * frob.max(1.0);
    for _ in 0..100 {
        let mut max_off = 0.0_f64;
        for p in 0..6 {
            for q in (p + 1)..6 {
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
                let app = a[p][p];
                let aqq = a[q][q];
                a[p][p] = app - t * apq;
                a[q][q] = aqq + t * apq;
                a[p][q] = 0.0;
                a[q][p] = 0.0;
                for r in 0..6 {
                    if r == p || r == q {
                        continue;
                    }
                    let arp = a[r][p];
                    let arq = a[r][q];
                    let vrp = c * arp - s * arq;
                    let vrq = s * arp + c * arq;
                    a[r][p] = vrp;
                    a[p][r] = vrp;
                    a[r][q] = vrq;
                    a[q][r] = vrq;
                }
            }
        }
        if max_off <= eps {
            break;
        }
    }
    let mut min_eig_scaled = a[0][0];
    for row in a.iter().skip(1).enumerate() {
        let diag = row.1[row.0 + 1];
        if diag < min_eig_scaled {
            min_eig_scaled = diag;
        }
    }
    let min_eig = min_eig_scaled * scale;
    if !min_eig_scaled.is_finite() || min_eig_scaled < -1.0e-12 * frob.max(1.0) {
        return Err(format!(
            "viscosity_voigt_pa_s must be positive semidefinite (min eigenvalue {min_eig:.6e} < 0)"
        ));
    }
    Ok(min_eig)
}

/// Resolves Akhiezer `from_fQ` parameters into a 21-entry Voigt viscosity tensor [Pa*s]
/// via congruence `eta_V = D C_V D`, where `D = diag(sqrt(tau_L) x 3, sqrt(tau_T) x 3)`
/// and `tau = 1 / (2 * pi * fQ)`.
pub fn resolve_kelvin_voigt_from_fq(
    stiffness_6x6: &[[f64; 6]; 6],
    fq_l: f64,
    fq_t: f64,
) -> Result<[f64; 21], String> {
    if !fq_l.is_finite() || fq_l <= 0.0 {
        return Err("kelvin_voigt fq_longitudinal_hz must be finite and > 0".into());
    }
    if !fq_t.is_finite() || fq_t <= 0.0 {
        return Err("kelvin_voigt fq_transverse_hz must be finite and > 0".into());
    }
    let tau_l = 1.0 / (2.0 * std::f64::consts::PI * fq_l);
    let tau_t = 1.0 / (2.0 * std::f64::consts::PI * fq_t);
    let s_l = tau_l.sqrt();
    let s_t = tau_t.sqrt();
    let d = [s_l, s_l, s_l, s_t, s_t, s_t];
    let mut out = [0.0_f64; 21];
    let mut idx = 0usize;
    for r in 0..6 {
        for c in r..6 {
            let v = stiffness_6x6[r][c] * d[r] * d[c];
            if !v.is_finite() {
                return Err(format!(
                    "resolved kelvin_voigt viscosity entry ({}, {}) is non-finite",
                    r + 1,
                    c + 1
                ));
            }
            out[idx] = v;
            idx += 1;
        }
    }
    Ok(out)
}

fn validate_material_mechanical_damping(damping: &MaterialMechanicalDamping) -> Result<(), String> {
    match damping {
        MaterialMechanicalDamping::None => Ok(()),
        MaterialMechanicalDamping::MassProportional { eta_m_per_s } => {
            if !eta_m_per_s.is_finite() || *eta_m_per_s < 0.0 {
                return Err(
                    "invalid mechanical_damping.eta_m_per_s: expected a finite non-negative value"
                        .into(),
                );
            }
            Ok(())
        }
        MaterialMechanicalDamping::KelvinVoigt {
            viscosity_voigt_pa_s,
            fq_longitudinal_hz,
            fq_transverse_hz,
        } => match (viscosity_voigt_pa_s, fq_longitudinal_hz, fq_transverse_hz) {
            (Some(visc), None, None) => {
                validate_voigt21_psd(visc)?;
                Ok(())
            }
            (None, Some(fq_l), Some(fq_t)) => {
                if !fq_l.is_finite() || *fq_l <= 0.0 {
                    return Err(
                        "kelvin_voigt fq_longitudinal_hz must be finite and strictly positive"
                            .into(),
                    );
                }
                if !fq_t.is_finite() || *fq_t <= 0.0 {
                    return Err(
                        "kelvin_voigt fq_transverse_hz must be finite and strictly positive".into(),
                    );
                }
                Ok(())
            }
            (Some(_), Some(_), _) | (Some(_), _, Some(_)) => Err(
                "kelvin_voigt damping cannot specify both viscosity_voigt_pa_s and fq_longitudinal_hz/fq_transverse_hz"
                    .into(),
            ),
            (None, Some(_), None) | (None, None, Some(_)) => Err(
                "kelvin_voigt f*Q damping requires both fq_longitudinal_hz and fq_transverse_hz"
                    .into(),
            ),
            (None, None, None) => Err(
                "kelvin_voigt damping requires either viscosity_voigt_pa_s or both fq_longitudinal_hz and fq_transverse_hz"
                    .into(),
            ),
        },
        MaterialMechanicalDamping::Rayleigh {
            alpha_r_per_s,
            beta_r_s,
        } => {
            if !alpha_r_per_s.is_finite() || *alpha_r_per_s < 0.0 {
                return Err("rayleigh alpha_r_per_s must be finite and >= 0".into());
            }
            if !beta_r_s.is_finite() || *beta_r_s < 0.0 {
                return Err("rayleigh beta_r_s must be finite and >= 0".into());
            }
            Ok(())
        }
        MaterialMechanicalDamping::Combined {
            eta_m_per_s,
            viscosity_voigt_pa_s,
        } => {
            if !eta_m_per_s.is_finite() || *eta_m_per_s < 0.0 {
                return Err("combined eta_m_per_s must be finite and >= 0".into());
            }
            validate_voigt21_psd(viscosity_voigt_pa_s)?;
            Ok(())
        }
    }
}

fn approx_eq_mechanics(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1.0e-9 * a.abs().max(b.abs()) + 1.0e-12
}

fn crystal_rotations_match(
    a: Option<[[f64; 3]; 3]>,
    b: Option<[[f64; 3]; 3]>,
) -> bool {
    let mat_eq = |lhs: &[[f64; 3]; 3], rhs: &[[f64; 3]; 3]| {
        lhs.iter()
            .flatten()
            .zip(rhs.iter().flatten())
            .all(|(x, y)| (x - y).abs() <= SO3_TOLERANCE)
    };
    match (a, b) {
        (None, None) => true,
        (Some(ra), Some(rb)) => mat_eq(&ra, &rb),
        (None, Some(r)) | (Some(r), None) => mat_eq(&r, &IDENTITY_3X3),
    }
}

fn stiffness_tensors_match(
    a: &fullmag_ir::StiffnessTensorIR,
    b: &fullmag_ir::StiffnessTensorIR,
) -> bool {
    use fullmag_ir::StiffnessTensorIR;
    match (a, b) {
        (
            StiffnessTensorIR::Isotropic {
                lambda_pa: l1,
                mu_pa: m1,
            },
            StiffnessTensorIR::Isotropic {
                lambda_pa: l2,
                mu_pa: m2,
            },
        ) => approx_eq_mechanics(*l1, *l2) && approx_eq_mechanics(*m1, *m2),
        (
            StiffnessTensorIR::Cubic {
                c11_pa: a11,
                c12_pa: a12,
                c44_pa: a44,
            },
            StiffnessTensorIR::Cubic {
                c11_pa: b11,
                c12_pa: b12,
                c44_pa: b44,
            },
        ) => {
            approx_eq_mechanics(*a11, *b11)
                && approx_eq_mechanics(*a12, *b12)
                && approx_eq_mechanics(*a44, *b44)
        }
        (
            StiffnessTensorIR::Hexagonal {
                c11_pa: a11,
                c12_pa: a12,
                c13_pa: a13,
                c33_pa: a33,
                c44_pa: a44,
            },
            StiffnessTensorIR::Hexagonal {
                c11_pa: b11,
                c12_pa: b12,
                c13_pa: b13,
                c33_pa: b33,
                c44_pa: b44,
            },
        ) => {
            approx_eq_mechanics(*a11, *b11)
                && approx_eq_mechanics(*a12, *b12)
                && approx_eq_mechanics(*a13, *b13)
                && approx_eq_mechanics(*a33, *b33)
                && approx_eq_mechanics(*a44, *b44)
        }
        (
            StiffnessTensorIR::Trigonal3m {
                c11_pa: a11,
                c12_pa: a12,
                c13_pa: a13,
                c14_pa: a14,
                c33_pa: a33,
                c44_pa: a44,
            },
            StiffnessTensorIR::Trigonal3m {
                c11_pa: b11,
                c12_pa: b12,
                c13_pa: b13,
                c14_pa: b14,
                c33_pa: b33,
                c44_pa: b44,
            },
        ) => {
            approx_eq_mechanics(*a11, *b11)
                && approx_eq_mechanics(*a12, *b12)
                && approx_eq_mechanics(*a13, *b13)
                && approx_eq_mechanics(*a14, *b14)
                && approx_eq_mechanics(*a33, *b33)
                && approx_eq_mechanics(*a44, *b44)
        }
        (
            StiffnessTensorIR::Tetragonal4mmm {
                c11_pa: a11,
                c12_pa: a12,
                c13_pa: a13,
                c33_pa: a33,
                c44_pa: a44,
                c66_pa: a66,
            },
            StiffnessTensorIR::Tetragonal4mmm {
                c11_pa: b11,
                c12_pa: b12,
                c13_pa: b13,
                c33_pa: b33,
                c44_pa: b44,
                c66_pa: b66,
            },
        ) => {
            approx_eq_mechanics(*a11, *b11)
                && approx_eq_mechanics(*a12, *b12)
                && approx_eq_mechanics(*a13, *b13)
                && approx_eq_mechanics(*a33, *b33)
                && approx_eq_mechanics(*a44, *b44)
                && approx_eq_mechanics(*a66, *b66)
        }
        (
            StiffnessTensorIR::Orthorhombic {
                c11_pa: a11,
                c12_pa: a12,
                c13_pa: a13,
                c22_pa: a22,
                c23_pa: a23,
                c33_pa: a33,
                c44_pa: a44,
                c55_pa: a55,
                c66_pa: a66,
            },
            StiffnessTensorIR::Orthorhombic {
                c11_pa: b11,
                c12_pa: b12,
                c13_pa: b13,
                c22_pa: b22,
                c23_pa: b23,
                c33_pa: b33,
                c44_pa: b44,
                c55_pa: b55,
                c66_pa: b66,
            },
        ) => {
            approx_eq_mechanics(*a11, *b11)
                && approx_eq_mechanics(*a12, *b12)
                && approx_eq_mechanics(*a13, *b13)
                && approx_eq_mechanics(*a22, *b22)
                && approx_eq_mechanics(*a23, *b23)
                && approx_eq_mechanics(*a33, *b33)
                && approx_eq_mechanics(*a44, *b44)
                && approx_eq_mechanics(*a55, *b55)
                && approx_eq_mechanics(*a66, *b66)
        }
        (
            StiffnessTensorIR::AnisotropicVoigt21 {
                upper_triangle_pa: a,
            },
            StiffnessTensorIR::AnisotropicVoigt21 {
                upper_triangle_pa: b,
            },
        ) => a.iter().zip(b.iter()).all(|(x, y)| approx_eq_mechanics(*x, *y)),
        _ => false,
    }
}

fn mechanical_damping_ir_matches(
    a: &fullmag_ir::MechanicalDampingIR,
    b: &fullmag_ir::MechanicalDampingIR,
) -> bool {
    use fullmag_ir::MechanicalDampingIR;
    match (a, b) {
        (MechanicalDampingIR::None, MechanicalDampingIR::None) => true,
        (
            MechanicalDampingIR::None,
            MechanicalDampingIR::MassProportional { eta_m_per_s },
        )
        | (
            MechanicalDampingIR::MassProportional { eta_m_per_s },
            MechanicalDampingIR::None,
        ) => eta_m_per_s.abs() <= 1.0e-12,
        (
            MechanicalDampingIR::MassProportional { eta_m_per_s: e1 },
            MechanicalDampingIR::MassProportional { eta_m_per_s: e2 },
        ) => approx_eq_mechanics(*e1, *e2),
        (
            MechanicalDampingIR::KelvinVoigt {
                viscosity_voigt_pa_s: v1,
            },
            MechanicalDampingIR::KelvinVoigt {
                viscosity_voigt_pa_s: v2,
            },
        ) => v1
            .iter()
            .zip(v2.iter())
            .all(|(x, y)| approx_eq_mechanics(*x, *y)),
        (
            MechanicalDampingIR::Rayleigh {
                alpha_r_per_s: a1,
                beta_r_s: b1,
            },
            MechanicalDampingIR::Rayleigh {
                alpha_r_per_s: a2,
                beta_r_s: b2,
            },
        ) => approx_eq_mechanics(*a1, *a2) && approx_eq_mechanics(*b1, *b2),
        (
            MechanicalDampingIR::Combined {
                eta_m_per_s: e1,
                viscosity_voigt_pa_s: v1,
            },
            MechanicalDampingIR::Combined {
                eta_m_per_s: e2,
                viscosity_voigt_pa_s: v2,
            },
        ) => {
            approx_eq_mechanics(*e1, *e2)
                && v1
                    .iter()
                    .zip(v2.iter())
                    .all(|(x, y)| approx_eq_mechanics(*x, *y))
        }
        _ => false,
    }
}

/// Compares material source properties against an `ObjectElasticityModuleIR` across
/// density, all 7 stiffness symmetries, SO(3) crystal rotation, and all 5 damping models
/// (including Akhiezer `from_fQ` against materialized Kelvin-Voigt viscosity).
pub fn elasticity_module_ir_matches(
    properties: &SceneMaterialSourceProperties,
    module: &fullmag_ir::ObjectElasticityModuleIR,
    object_id: &str,
) -> bool {
    let Ok(derived) = properties.to_elasticity_module_ir(object_id) else {
        return false;
    };
    approx_eq_mechanics(derived.density_kg_m3, module.density_kg_m3)
        && stiffness_tensors_match(&derived.stiffness, &module.stiffness)
        && crystal_rotations_match(derived.crystal_rotation_so3, module.crystal_rotation_so3)
        && mechanical_damping_ir_matches(&derived.damping, &module.damping)
}

fn validate_mechanical_properties(properties: &SceneMaterialSourceProperties) -> Result<(), String> {
    let rho = properties
        .density_kg_m3
        .ok_or_else(|| "mechanical material requires density_kg_m3".to_string())?;
    if !rho.is_finite() || rho <= 0.0 {
        return Err("invalid density_kg_m3: expected a finite positive value in kg/m^3".into());
    }
    let symmetry = properties
        .elastic_symmetry
        .ok_or_else(|| "mechanical material requires elastic_symmetry".to_string())?;
    let all_stiffness = [
        ("youngs_modulus_pa", properties.youngs_modulus_pa.is_some()),
        ("poissons_ratio", properties.poissons_ratio.is_some()),
        ("c11_pa", properties.c11_pa.is_some()),
        ("c12_pa", properties.c12_pa.is_some()),
        ("c44_pa", properties.c44_pa.is_some()),
        ("c13_pa", properties.c13_pa.is_some()),
        ("c33_pa", properties.c33_pa.is_some()),
        ("c14_pa", properties.c14_pa.is_some()),
        ("c22_pa", properties.c22_pa.is_some()),
        ("c23_pa", properties.c23_pa.is_some()),
        ("c55_pa", properties.c55_pa.is_some()),
        ("c66_pa", properties.c66_pa.is_some()),
        ("voigt_21_pa", properties.voigt_21_pa.is_some()),
    ];
    let (sym_label, allowed): (&str, &[&str]) = match symmetry {
        MaterialElasticSymmetry::Isotropic => {
            ("isotropic", &["youngs_modulus_pa", "poissons_ratio"])
        }
        MaterialElasticSymmetry::Cubic => ("cubic", &["c11_pa", "c12_pa", "c44_pa"]),
        MaterialElasticSymmetry::Hexagonal => (
            "hexagonal",
            &["c11_pa", "c12_pa", "c13_pa", "c33_pa", "c44_pa"],
        ),
        MaterialElasticSymmetry::Trigonal3m => (
            "trigonal_3m",
            &["c11_pa", "c12_pa", "c13_pa", "c14_pa", "c33_pa", "c44_pa"],
        ),
        MaterialElasticSymmetry::Tetragonal4mmm => (
            "tetragonal_4mmm",
            &["c11_pa", "c12_pa", "c13_pa", "c33_pa", "c44_pa", "c66_pa"],
        ),
        MaterialElasticSymmetry::Orthorhombic => (
            "orthorhombic",
            &[
                "c11_pa", "c12_pa", "c13_pa", "c22_pa", "c23_pa", "c33_pa", "c44_pa", "c55_pa",
                "c66_pa",
            ],
        ),
        MaterialElasticSymmetry::Anisotropic => ("anisotropic", &["voigt_21_pa"]),
    };
    for (name, present) in all_stiffness {
        if present && !allowed.contains(&name) {
            return Err(format!(
                "elastic_symmetry '{sym_label}' forbids extraneous stiffness field '{name}'"
            ));
        }
    }

    let matrix = properties.voigt_matrix_6x6()?;
    // Exact boundary algebraic checks for closed-form symmetries so exact-zero boundaries
    // cannot slip past FP64 sqrt rounding, followed by the authoritative 6x6 Cholesky gate.
    let algebraic_failure: Option<&'static str> = match symmetry {
        MaterialElasticSymmetry::Isotropic => {
            let e = properties.youngs_modulus_pa.unwrap_or_default();
            let nu = properties.poissons_ratio.unwrap_or_default();
            let mu_pa = e / (2.0 * (1.0 + nu));
            let lambda_pa = (e * nu) / ((1.0 + nu) * (1.0 - 2.0 * nu));
            if !mu_pa.is_finite()
                || !lambda_pa.is_finite()
                || mu_pa <= 0.0
                || 3.0 * lambda_pa + 2.0 * mu_pa <= 0.0
            {
                Some("isotropic moduli fail Born stability (mu > 0 and 3*lambda + 2*mu > 0)")
            } else {
                None
            }
        }
        MaterialElasticSymmetry::Cubic => {
            let c11 = properties.c11_pa.unwrap_or_default();
            let c12 = properties.c12_pa.unwrap_or_default();
            let c44 = properties.c44_pa.unwrap_or_default();
            if c11 <= 0.0 || c44 <= 0.0 || c11 <= c12.abs() || c11 + 2.0 * c12 <= 0.0 {
                Some("cubic moduli fail Born stability (c11 - c12 > 0, c11 + 2*c12 > 0, c44 > 0)")
            } else {
                None
            }
        }
        MaterialElasticSymmetry::Hexagonal => {
            let c11 = properties.c11_pa.unwrap_or_default();
            let c12 = properties.c12_pa.unwrap_or_default();
            let c13 = properties.c13_pa.unwrap_or_default();
            let c33 = properties.c33_pa.unwrap_or_default();
            let c44 = properties.c44_pa.unwrap_or_default();
            if c11 <= 0.0
                || c33 <= 0.0
                || c44 <= 0.0
                || c11 <= c12.abs()
                || (c11 + c12) * c33 <= 2.0 * c13 * c13
            {
                Some(
                    "hexagonal moduli fail Born stability (c11 > |c12|, (c11 + c12)*c33 > 2*c13^2, c33 > 0, c44 > 0)",
                )
            } else {
                None
            }
        }
        MaterialElasticSymmetry::Trigonal3m => {
            let c11 = properties.c11_pa.unwrap_or_default();
            let c12 = properties.c12_pa.unwrap_or_default();
            let c13 = properties.c13_pa.unwrap_or_default();
            let c14 = properties.c14_pa.unwrap_or_default();
            let c33 = properties.c33_pa.unwrap_or_default();
            let c44 = properties.c44_pa.unwrap_or_default();
            if c11 <= 0.0
                || c33 <= 0.0
                || c44 <= 0.0
                || c11 <= c12.abs()
                || (c11 + c12) * c33 <= 2.0 * c13 * c13
                || (c11 - c12) * c44 <= 2.0 * c14 * c14
            {
                Some(
                    "trigonal_3m moduli fail Born stability (c11 > |c12|, (c11 + c12)*c33 > 2*c13^2, (c11 - c12)*c44 > 2*c14^2, c33 > 0, c44 > 0)",
                )
            } else {
                None
            }
        }
        MaterialElasticSymmetry::Tetragonal4mmm => {
            let c11 = properties.c11_pa.unwrap_or_default();
            let c12 = properties.c12_pa.unwrap_or_default();
            let c13 = properties.c13_pa.unwrap_or_default();
            let c33 = properties.c33_pa.unwrap_or_default();
            let c44 = properties.c44_pa.unwrap_or_default();
            let c66 = properties.c66_pa.unwrap_or_default();
            if c11 <= 0.0
                || c33 <= 0.0
                || c44 <= 0.0
                || c66 <= 0.0
                || c11 <= c12.abs()
                || (c11 + c12) * c33 <= 2.0 * c13 * c13
            {
                Some(
                    "tetragonal_4mmm moduli fail Born stability (c11 > |c12|, (c11 + c12)*c33 > 2*c13^2, c33 > 0, c44 > 0, c66 > 0)",
                )
            } else {
                None
            }
        }
        MaterialElasticSymmetry::Orthorhombic | MaterialElasticSymmetry::Anisotropic => None,
    };

    match (algebraic_failure, validate_voigt6x6_cholesky_spd(&matrix)) {
        (Some(summary), Err(cholesky_err)) => return Err(format!("{summary}: {cholesky_err}")),
        (Some(summary), Ok(_)) => return Err(summary.into()),
        (None, Err(cholesky_err)) => {
            let prefix = match symmetry {
                MaterialElasticSymmetry::Isotropic => {
                    "isotropic moduli fail Born stability (mu > 0 and 3*lambda + 2*mu > 0)"
                }
                MaterialElasticSymmetry::Cubic => {
                    "cubic moduli fail Born stability (c11 - c12 > 0, c11 + 2*c12 > 0, c44 > 0)"
                }
                MaterialElasticSymmetry::Hexagonal => {
                    "hexagonal moduli fail Born stability (c11 > |c12|, (c11 + c12)*c33 > 2*c13^2, c33 > 0, c44 > 0)"
                }
                MaterialElasticSymmetry::Trigonal3m => {
                    "trigonal_3m moduli fail Born stability (c11 > |c12|, (c11 + c12)*c33 > 2*c13^2, (c11 - c12)*c44 > 2*c14^2, c33 > 0, c44 > 0)"
                }
                MaterialElasticSymmetry::Tetragonal4mmm => {
                    "tetragonal_4mmm moduli fail Born stability (c11 > |c12|, (c11 + c12)*c33 > 2*c13^2, c33 > 0, c44 > 0, c66 > 0)"
                }
                MaterialElasticSymmetry::Orthorhombic => "orthorhombic moduli fail Born stability",
                MaterialElasticSymmetry::Anisotropic => {
                    "anisotropic voigt_21_pa fails Born stability"
                }
            };
            return Err(format!("{prefix}: {cholesky_err}"));
        }
        (None, Ok(_)) => {}
    }

    if let Some(rot) = properties.crystal_rotation_so3 {
        validate_crystal_rotation_so3(&rot)?;
    }

    let resolved_damping = properties.resolve_mechanical_damping()?;
    if let MaterialMechanicalDamping::KelvinVoigt {
        viscosity_voigt_pa_s: None,
        fq_longitudinal_hz: Some(fq_l),
        fq_transverse_hz: Some(fq_t),
    } = resolved_damping
    {
        // Verify congruence materialization produces finite PSD viscosity entries.
        let visc = resolve_kelvin_voigt_from_fq(&matrix, fq_l, fq_t)?;
        validate_voigt21_psd(&visc)?;
    }

    Ok(())
}

fn validate_magnetoelastic_properties(
    properties: &SceneMaterialSourceProperties,
) -> Result<(), String> {
    let kind = properties
        .magnetoelastic_kind
        .ok_or_else(|| "magnetoelastic material requires magnetoelastic_kind".to_string())?;
    let reject_fields = |fields: &[(&str, bool)], kind_label: &str| -> Result<(), String> {
        for (name, present) in fields {
            if *present {
                return Err(format!(
                    "magnetoelastic_kind '{kind_label}' forbids extraneous field '{name}'"
                ));
            }
        }
        Ok(())
    };
    match kind {
        MaterialMagnetoelasticKind::Isotropic => {
            if properties.elastic_symmetry != Some(MaterialElasticSymmetry::Isotropic) {
                return Err(
                    "isotropic magnetoelastic coupling requires elastic_symmetry 'isotropic'".into(),
                );
            }
            reject_fields(
                &[
                    ("b1_j_m3", properties.b1_j_m3.is_some()),
                    ("b2_j_m3", properties.b2_j_m3.is_some()),
                    ("b3_j_m3", properties.b3_j_m3.is_some()),
                    ("b4_j_m3", properties.b4_j_m3.is_some()),
                    ("lambda_100", properties.lambda_100.is_some()),
                    ("lambda_111", properties.lambda_111.is_some()),
                ],
                "isotropic",
            )?;
            let lambda_s = properties
                .lambda_s
                .ok_or_else(|| "isotropic magnetoelastic coupling requires lambda_s".to_string())?;
            if !lambda_s.is_finite() {
                return Err("isotropic magnetoelastic lambda_s must be finite".into());
            }
        }
        MaterialMagnetoelasticKind::Cubic => {
            reject_fields(
                &[
                    ("b3_j_m3", properties.b3_j_m3.is_some()),
                    ("b4_j_m3", properties.b4_j_m3.is_some()),
                    ("lambda_s", properties.lambda_s.is_some()),
                ],
                "cubic",
            )?;
            match (properties.b1_j_m3, properties.lambda_100) {
                (Some(v), None) | (None, Some(v)) if v.is_finite() => {}
                (Some(_), Some(_)) => {
                    return Err(
                        "cubic magnetoelastic coupling cannot specify both b1_j_m3 and lambda_100"
                            .into(),
                    );
                }
                (None, None) => {
                    return Err(
                        "cubic magnetoelastic coupling requires either b1_j_m3 or lambda_100".into(),
                    );
                }
                _ => {
                    return Err(
                        "cubic magnetoelastic coupling b1_j_m3 / lambda_100 must be finite".into(),
                    );
                }
            }
            match (properties.b2_j_m3, properties.lambda_111) {
                (Some(v), None) | (None, Some(v)) if v.is_finite() => {}
                (Some(_), Some(_)) => {
                    return Err(
                        "cubic magnetoelastic coupling cannot specify both b2_j_m3 and lambda_111"
                            .into(),
                    );
                }
                (None, None) => {
                    return Err(
                        "cubic magnetoelastic coupling requires either b2_j_m3 or lambda_111".into(),
                    );
                }
                _ => {
                    return Err(
                        "cubic magnetoelastic coupling b2_j_m3 / lambda_111 must be finite".into(),
                    );
                }
            }
            if (properties.lambda_100.is_some() || properties.lambda_111.is_some())
                && !matches!(
                    properties.elastic_symmetry,
                    Some(MaterialElasticSymmetry::Cubic | MaterialElasticSymmetry::Isotropic)
                )
            {
                return Err(
                    "cubic magnetoelastic coupling with lambda_100/lambda_111 requires cubic or isotropic elastic_symmetry"
                        .into(),
                );
            }
        }
        MaterialMagnetoelasticKind::Hexagonal => {
            reject_fields(
                &[
                    ("lambda_s", properties.lambda_s.is_some()),
                    ("lambda_100", properties.lambda_100.is_some()),
                    ("lambda_111", properties.lambda_111.is_some()),
                ],
                "hexagonal",
            )?;
            for (name, value) in [
                ("b1_j_m3", properties.b1_j_m3),
                ("b2_j_m3", properties.b2_j_m3),
                ("b3_j_m3", properties.b3_j_m3),
                ("b4_j_m3", properties.b4_j_m3),
            ] {
                let value = value.ok_or_else(|| {
                    format!("hexagonal magnetoelastic coupling requires {name}")
                })?;
                if !value.is_finite() {
                    return Err(format!(
                        "hexagonal magnetoelastic coupling {name} must be finite"
                    ));
                }
            }
        }
    }
    Ok(())
}

pub fn validate_material_properties_for_class(
    material_class: MaterialClass,
    properties: &SceneMaterialSourceProperties,
    require_publish_complete: bool,
) -> Result<(), String> {
    match material_class {
        MaterialClass::Ferromagnet => {
            if properties.has_mechanical_fields() {
                return Err(
                    "ferromagnet material forbids mechanical/elasticity properties; use material_class 'magnetoelastic' or 'elastic_solid'"
                        .into(),
                );
            }
            if properties.has_magnetoelastic_fields() {
                return Err(
                    "ferromagnet material forbids magnetoelastic properties; use material_class 'magnetoelastic'"
                        .into(),
                );
            }
            let alpha = properties
                .alpha
                .ok_or_else(|| "ferromagnet material requires alpha".to_string())?;
            if !alpha.is_finite() || alpha < 0.0 {
                return Err(
                    "invalid alpha: expected a finite SI value within the authoring range".into(),
                );
            }
            if let Some(ms) = properties.ms {
                if !ms.is_finite() || ms <= 0.0 {
                    return Err(
                        "invalid Ms: expected a finite SI value within the authoring range".into(),
                    );
                }
            }
            if let Some(aex) = properties.aex {
                if !aex.is_finite() || aex < 0.0 {
                    return Err(
                        "invalid Aex: expected a finite SI value within the authoring range".into(),
                    );
                }
            }
            if let Some(a_perp) = properties.a_perp {
                if !a_perp.is_finite() || a_perp < 0.0 {
                    return Err(
                        "invalid A_perp: expected a finite non-negative SI value (J/m)".into(),
                    );
                }
            }
            if let Some(tc) = properties.tc {
                if !tc.is_finite() || tc <= 0.0 {
                    return Err(
                        "invalid Tc: expected a finite positive Curie temperature (K)".into(),
                    );
                }
            }
            for (name, value) in [("Dind", properties.dind), ("Dbulk", properties.dbulk)] {
                if let Some(value) = value {
                    if !value.is_finite() {
                        return Err(format!(
                            "invalid {name}: expected a finite SI value within the authoring range"
                        ));
                    }
                }
            }
            if require_publish_complete
                && (properties.ms.is_none() || !properties.aex.is_some_and(|aex| aex > 0.0))
            {
                return Err("published material source requires Ms and positive Aex".into());
            }
            Ok(())
        }
        MaterialClass::Magnetoelastic => {
            let ms = properties.ms.ok_or_else(|| {
                if require_publish_complete {
                    "published material source requires Ms and positive Aex".to_string()
                } else {
                    "magnetoelastic material requires Ms".to_string()
                }
            })?;
            if !ms.is_finite() || ms <= 0.0 {
                return Err(
                    "invalid Ms: expected a finite SI value within the authoring range".into(),
                );
            }
            let aex = properties.aex.ok_or_else(|| {
                if require_publish_complete {
                    "published material source requires Ms and positive Aex".to_string()
                } else {
                    "magnetoelastic material requires Aex".to_string()
                }
            })?;
            if !aex.is_finite() || aex < 0.0 {
                return Err(
                    "invalid Aex: expected a finite SI value within the authoring range".into(),
                );
            }
            if require_publish_complete && aex <= 0.0 {
                return Err("published material source requires Ms and positive Aex".into());
            }
            if let Some(a_perp) = properties.a_perp {
                if !a_perp.is_finite() || a_perp < 0.0 {
                    return Err(
                        "invalid A_perp: expected a finite non-negative SI value (J/m)".into(),
                    );
                }
            }
            if let Some(tc) = properties.tc {
                if !tc.is_finite() || tc <= 0.0 {
                    return Err(
                        "invalid Tc: expected a finite positive Curie temperature (K)".into(),
                    );
                }
            }
            let alpha = properties
                .alpha
                .ok_or_else(|| "magnetoelastic material requires alpha".to_string())?;
            if !alpha.is_finite() || alpha < 0.0 {
                return Err(
                    "invalid alpha: expected a finite SI value within the authoring range".into(),
                );
            }
            for (name, value) in [("Dind", properties.dind), ("Dbulk", properties.dbulk)] {
                if let Some(value) = value {
                    if !value.is_finite() {
                        return Err(format!(
                            "invalid {name}: expected a finite SI value within the authoring range"
                        ));
                    }
                }
            }
            validate_mechanical_properties(properties)?;
            validate_magnetoelastic_properties(properties)?;
            Ok(())
        }
        MaterialClass::ElasticSolid => {
            if properties.has_magnetic_fields() {
                return Err(
                    "elastic_solid material forbids magnetic properties (Ms, Aex, alpha, Dind, Dbulk)"
                        .into(),
                );
            }
            if properties.has_magnetoelastic_fields() {
                return Err("elastic_solid material forbids magnetoelastic properties".into());
            }
            validate_mechanical_properties(properties)?;
            Ok(())
        }
    }
}

/// Converts mechanical/magnetoelastic material properties to canonical IR modules and verifies
/// them with `fullmag_ir::validate_v2_mechanics_components`.
pub fn validate_material_mechanics_against_ir(
    material_class: MaterialClass,
    properties: &SceneMaterialSourceProperties,
    object_id: &str,
) -> Result<(), String> {
    if material_class == MaterialClass::Ferromagnet {
        return Ok(());
    }
    let el = properties.to_elasticity_module_ir(object_id)?;
    let mut mel = Vec::new();
    let mut fm_ids = std::collections::BTreeSet::new();
    if material_class == MaterialClass::Magnetoelastic {
        mel.push(properties.to_magnetoelastic_module_ir(object_id)?);
        fm_ids.insert(object_id);
    }
    let known = std::collections::BTreeSet::from([object_id]);
    let mut errors = Vec::new();
    fullmag_ir::validate_v2_mechanics_components(
        &[el],
        &mel,
        &[],
        &[],
        None,
        &known,
        &fm_ids,
        &std::collections::BTreeSet::new(),
        &mut errors,
    );
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    Ok(())
}

/// Role-to-material-class compatibility for scene documents and object patches:
/// - `elastic_solid` requires `role == "solid"`
/// - `magnetoelastic` requires `role == "magnet"`
/// - `ferromagnet` rejects `role == "solid"` while permitting `"magnet"` and legacy
///   non-solid roles (`"conductor"`, `"electrode"`, `"antenna"`, `"auxiliary"`, etc.).
pub fn validate_scene_object_role_material_class(
    role: &str,
    material_class: MaterialClass,
) -> Result<(), String> {
    match material_class {
        MaterialClass::ElasticSolid => {
            if role != "solid" {
                return Err("elastic_solid material assignment requires a solid object".into());
            }
        }
        MaterialClass::Magnetoelastic => {
            if role != "magnet" {
                return Err("material assignment requires a magnetic object".into());
            }
        }
        MaterialClass::Ferromagnet => {
            if role == "solid" {
                return Err("material assignment requires a magnetic object".into());
            }
        }
    }
    Ok(())
}

pub fn validate_material_references(references: &[SceneMaterialReference]) -> Result<(), String> {
    if references.len() > 64 {
        return Err("at most 64 material references are supported".into());
    }
    for reference in references {
        for (value, maximum) in [
            (&reference.label, 512),
            (&reference.url, 4096),
            (&reference.citation, 16384),
        ] {
            if value.as_ref().is_some_and(|value| value.len() > maximum) {
                return Err("material reference exceeds its size limit".into());
            }
        }
        if let Some(url) = &reference.url {
            let rest = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .ok_or_else(|| "material reference URL must use http:// or https://".to_string())?;
            let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
            if authority.is_empty()
                || authority.starts_with(':')
                || url
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
            {
                return Err(
                    "material reference URL must have a valid host and no whitespace".into(),
                );
            }
        }
    }
    Ok(())
}

pub fn validate_material_source(source: &SceneMaterialSource) -> Result<(), String> {
    if source.catalog_id.is_empty()
        || source.catalog_id.len() > 160
        || source.catalog_revision == 0
        || source.name.trim().is_empty()
        || source.name.chars().count() > 240
    {
        return Err(
            "material source requires a bounded identity, name and positive revision".into(),
        );
    }
    if !source
        .catalog_id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b":_-".contains(&byte))
    {
        return Err("material source identity contains invalid characters".into());
    }
    let prefix = match source.kind {
        SceneMaterialSourceKind::Builtin => "builtin:",
        _ => "custom:",
    };
    if !source.catalog_id.starts_with(prefix) {
        return Err("material source kind and identity disagree".into());
    }
    if let Some(version) = &source.version {
        version.validate()?;
        if source.catalog_id != version.catalog_id() {
            return Err("material source identity and published key disagree".into());
        }
    }
    let require_publish_complete = source.version.is_some();
    validate_material_properties_for_class(
        source.material_class,
        &source.properties,
        require_publish_complete,
    )?;
    validate_material_references(&source.references)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SceneMaterialAssetsVersion {
    #[serde(rename = "fullmag.material-assets.v1")]
    V1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MaterialDmiCoefficient {
    #[serde(rename = "Dind")]
    Interfacial,
    #[serde(rename = "Dbulk")]
    Bulk,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "MaterialAssetsMetadataWire")]
pub struct SceneMaterialAssetsMetadata {
    pub version: SceneMaterialAssetsVersion,
    pub materials: Vec<crate::SceneMaterialAsset>,
    pub assignments: std::collections::BTreeMap<String, String>,
    pub object_ids: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub inactive_dmi: std::collections::BTreeMap<String, Vec<MaterialDmiCoefficient>>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub active_dmi_without_coefficient: std::collections::BTreeMap<String, Vec<MaterialDmiCoefficient>>,
}
#[derive(Deserialize)]
struct MaterialAssetsMetadataWire {
    version: SceneMaterialAssetsVersion,
    materials: Vec<crate::SceneMaterialAsset>,
    assignments: std::collections::BTreeMap<String, String>,
    object_ids: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    inactive_dmi: std::collections::BTreeMap<String, Vec<MaterialDmiCoefficient>>,
    #[serde(default)]
    active_dmi_without_coefficient: std::collections::BTreeMap<String, Vec<MaterialDmiCoefficient>>,
}
impl TryFrom<MaterialAssetsMetadataWire> for SceneMaterialAssetsMetadata {
    type Error = String;
    fn try_from(value: MaterialAssetsMetadataWire) -> Result<Self, Self::Error> {
        if value.materials.len() > 10000
            || value.assignments.len() > 10000
            || value.object_ids.len() > 10000
        {
            return Err("material metadata exceeds its item limit".into());
        }
        let mut ids = std::collections::BTreeSet::new();
        for material in &value.materials {
            if material.id.trim().is_empty() || !ids.insert(material.id.as_str()) {
                return Err("material metadata contains empty or duplicate identities".into());
            }
            // Effective references are authored scene data, including older archives.
            if let Some(source) = &material.source {
                validate_material_source(source)?;
            }
        }
        if value
            .assignments
            .iter()
            .any(|(object, material)| object.trim().is_empty() || !ids.contains(material.as_str()))
        {
            return Err("material metadata assignment refers to an unknown material".into());
        }
        let mut object_ids = std::collections::BTreeSet::new();
        if value.object_ids.iter().any(|(name, id)| {
            name.trim().is_empty() || id.trim().is_empty() || !object_ids.insert(id)
        }) {
            return Err("material metadata contains empty or duplicate object identities".into());
        }
        if value.inactive_dmi.iter().chain(&value.active_dmi_without_coefficient).any(|(object, flags)| {
            !value.assignments.contains_key(object)
                || flags.len() > 2
                || (flags.len() == 2 && flags[0] == flags[1])
        }) {
            return Err("material metadata has invalid DMI editor state".into());
        }
        Ok(Self {
            version: value.version,
            materials: value.materials,
            assignments: value.assignments,
            object_ids: value.object_ids,
            inactive_dmi: value.inactive_dmi,
            active_dmi_without_coefficient: value.active_dmi_without_coefficient,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn yig_magnetoelastic_props() -> SceneMaterialSourceProperties {
        SceneMaterialSourceProperties {
            ms: Some(140_000.0),
            aex: Some(3.7e-12),
            alpha: Some(1e-4),
            density_kg_m3: Some(5170.0),
            elastic_symmetry: Some(MaterialElasticSymmetry::Cubic),
            c11_pa: Some(269.0e9),
            c12_pa: Some(107.7e9),
            c44_pa: Some(76.4e9),
            magnetoelastic_kind: Some(MaterialMagnetoelasticKind::Cubic),
            b1_j_m3: Some(0.348e6),
            b2_j_m3: Some(0.696e6),
            anisotropy_reference: Some(MaterialAnisotropyReference::StressFree),
            include_lattice_rotation: Some(true),
            ..Default::default()
        }
    }

    fn yz_linbo3_props() -> SceneMaterialSourceProperties {
        SceneMaterialSourceProperties {
            density_kg_m3: Some(4647.0),
            elastic_symmetry: Some(MaterialElasticSymmetry::Trigonal3m),
            c11_pa: Some(203.0e9),
            c12_pa: Some(53.0e9),
            c13_pa: Some(75.0e9),
            c14_pa: Some(9.0e9),
            c33_pa: Some(245.0e9),
            c44_pa: Some(60.0e9),
            ..Default::default()
        }
    }

    #[test]
    fn trigonal3m_alias_deserializes_and_serializes_canonically() {
        let from_alias: MaterialElasticSymmetry =
            serde_json::from_value(json!("trigonal3m")).unwrap();
        assert_eq!(from_alias, MaterialElasticSymmetry::Trigonal3m);
        let from_canonical: MaterialElasticSymmetry =
            serde_json::from_value(json!("trigonal_3m")).unwrap();
        assert_eq!(from_canonical, MaterialElasticSymmetry::Trigonal3m);
        assert_eq!(
            serde_json::to_value(MaterialElasticSymmetry::Trigonal3m).unwrap(),
            json!("trigonal_3m")
        );
    }

    #[test]
    fn ferromagnet_source_serialization_omits_default_class_and_empty_mechanics() {
        let source = SceneMaterialSource {
            catalog_id: "custom:py".into(),
            catalog_revision: 1,
            name: "Py".into(),
            kind: SceneMaterialSourceKind::Custom,
            material_class: MaterialClass::Ferromagnet,
            properties: SceneMaterialSourceProperties {
                ms: Some(800_000.0),
                aex: Some(1.3e-11),
                alpha: Some(0.01),
                ..Default::default()
            },
            references: vec![],
            version: None,
        };
        let wire = serde_json::to_value(&source).unwrap();
        assert!(wire.get("material_class").is_none());
        assert!(wire["properties"].get("density_kg_m3").is_none());
        assert!(wire["properties"].get("magnetoelastic_kind").is_none());
        assert_eq!(wire["properties"]["alpha"], json!(0.01));
    }

    #[test]
    fn validates_all_three_classes_and_rejects_cross_class_contamination() {
        let ferro = SceneMaterialSourceProperties {
            ms: Some(800_000.0),
            aex: Some(1.3e-11),
            alpha: Some(0.01),
            ..Default::default()
        };
        assert!(validate_material_properties_for_class(MaterialClass::Ferromagnet, &ferro, true).is_ok());

        // Ferromagnet forbids mechanical or magnetoelastic fields.
        let mut ferro_with_mech = ferro.clone();
        ferro_with_mech.density_kg_m3 = Some(8700.0);
        assert!(validate_material_properties_for_class(MaterialClass::Ferromagnet, &ferro_with_mech, false).is_err());

        let mut ferro_with_mel = ferro.clone();
        ferro_with_mel.lambda_s = Some(1e-6);
        assert!(validate_material_properties_for_class(MaterialClass::Ferromagnet, &ferro_with_mel, false).is_err());

        // Magnetoelastic passes and converts to valid IR modules.
        let yig = yig_magnetoelastic_props();
        assert!(validate_material_properties_for_class(MaterialClass::Magnetoelastic, &yig, true).is_ok());
        let el = yig.to_elasticity_module_ir("yig_body").unwrap();
        let mel = yig.to_magnetoelastic_module_ir("yig_body").unwrap();
        let known = std::collections::BTreeSet::from(["yig_body"]);
        let mut errors = Vec::new();
        fullmag_ir::validate_v2_mechanics_components(
            &[el],
            &[mel],
            &[],
            &[],
            None,
            &known,
            &known,
            &std::collections::BTreeSet::new(),
            &mut errors,
        );
        assert!(errors.is_empty(), "{errors:?}");

        // Elastic solid passes without Ms/Aex/alpha, and rejects magnetic or magnetoelastic fields.
        let linbo3 = yz_linbo3_props();
        assert!(validate_material_properties_for_class(MaterialClass::ElasticSolid, &linbo3, true).is_ok());
        let el_solid = linbo3.to_elasticity_module_ir("substrate").unwrap();
        let known_solid = std::collections::BTreeSet::from(["substrate"]);
        let mut solid_errors = Vec::new();
        fullmag_ir::validate_v2_mechanics_components(
            &[el_solid],
            &[],
            &[],
            &[],
            None,
            &known_solid,
            &std::collections::BTreeSet::new(),
            &std::collections::BTreeSet::new(),
            &mut solid_errors,
        );
        assert!(solid_errors.is_empty(), "{solid_errors:?}");

        let mut elastic_with_ms = linbo3.clone();
        elastic_with_ms.ms = Some(1000.0);
        assert!(validate_material_properties_for_class(MaterialClass::ElasticSolid, &elastic_with_ms, false).is_err());

        let mut elastic_with_alpha = linbo3.clone();
        elastic_with_alpha.alpha = Some(0.01);
        assert!(validate_material_properties_for_class(MaterialClass::ElasticSolid, &elastic_with_alpha, false).is_err());

        let mut elastic_with_mel = linbo3;
        elastic_with_mel.b1_j_m3 = Some(1e6);
        assert!(validate_material_properties_for_class(MaterialClass::ElasticSolid, &elastic_with_mel, false).is_err());
    }

    #[test]
    fn born_stability_rejects_unstable_stiffness_across_all_four_symmetries() {
        // 1. Isotropic: nu = 0.5 and nu = -1.0 and E <= 0 fail; extraneous c11 fails.
        for (e, nu) in [(0.0, 0.3), (-10e9, 0.3), (100e9, 0.5), (100e9, -1.0)] {
            let props = SceneMaterialSourceProperties {
                density_kg_m3: Some(2200.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Isotropic),
                youngs_modulus_pa: Some(e),
                poissons_ratio: Some(nu),
                ..Default::default()
            };
            assert!(
                validate_material_properties_for_class(MaterialClass::ElasticSolid, &props, false).is_err(),
                "expected isotropic ({e}, {nu}) to fail"
            );
        }
        let iso_extra = SceneMaterialSourceProperties {
            density_kg_m3: Some(2200.0),
            elastic_symmetry: Some(MaterialElasticSymmetry::Isotropic),
            youngs_modulus_pa: Some(73e9),
            poissons_ratio: Some(0.17),
            c11_pa: Some(100e9),
            ..Default::default()
        };
        assert!(validate_material_properties_for_class(MaterialClass::ElasticSolid, &iso_extra, false).is_err());

        // 2. Cubic: C11 <= C12, C11 + 2*C12 <= 0, C44 <= 0 fail.
        for (c11, c12, c44) in [
            (100e9, 100e9, 50e9),
            (100e9, -50e9, 50e9),
            (100e9, 40e9, 0.0),
        ] {
            let props = SceneMaterialSourceProperties {
                density_kg_m3: Some(7000.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Cubic),
                c11_pa: Some(c11),
                c12_pa: Some(c12),
                c44_pa: Some(c44),
                ..Default::default()
            };
            assert!(
                validate_material_properties_for_class(MaterialClass::ElasticSolid, &props, false).is_err(),
                "expected cubic ({c11}, {c12}, {c44}) to fail"
            );
        }

        // 3. Hexagonal: (C11+C12)*C33 <= 2*C13^2 fails; valid hexagonal passes.
        let hex_ok = SceneMaterialSourceProperties {
            density_kg_m3: Some(8900.0),
            elastic_symmetry: Some(MaterialElasticSymmetry::Hexagonal),
            c11_pa: Some(307e9),
            c12_pa: Some(165e9),
            c13_pa: Some(103e9),
            c33_pa: Some(358e9),
            c44_pa: Some(75.5e9),
            ..Default::default()
        };
        assert!(validate_material_properties_for_class(MaterialClass::ElasticSolid, &hex_ok, true).is_ok());
        let mut hex_bad = hex_ok;
        hex_bad.c13_pa = Some(300e9); // 2 * 300^2 = 180000 > (307+165)*358 = 168976
        assert!(validate_material_properties_for_class(MaterialClass::ElasticSolid, &hex_bad, false).is_err());

        // 4. Trigonal 3m: (C11-C12)*C44 <= 2*C14^2 fails.
        let mut trig_bad = yz_linbo3_props();
        trig_bad.c14_pa = Some(70.0e9); // (203-53)*60 = 9000 <= 2*4900 = 9800
        assert!(validate_material_properties_for_class(MaterialClass::ElasticSolid, &trig_bad, false).is_err());
    }

    #[test]
    fn validates_magnetoelastic_coupling_rules_and_lambda_conversions() {
        // Isotropic coupling requires isotropic elasticity.
        let mut iso_on_cubic = yig_magnetoelastic_props();
        iso_on_cubic.magnetoelastic_kind = Some(MaterialMagnetoelasticKind::Isotropic);
        iso_on_cubic.b1_j_m3 = None;
        iso_on_cubic.b2_j_m3 = None;
        iso_on_cubic.lambda_s = Some(1e-6);
        assert!(validate_material_properties_for_class(MaterialClass::Magnetoelastic, &iso_on_cubic, false).is_err());

        // Cubic coupling XOR (b1 vs lambda_100, b2 vs lambda_111).
        let mut both_b1_l100 = yig_magnetoelastic_props();
        both_b1_l100.lambda_100 = Some(-1.4e-6);
        assert!(validate_material_properties_for_class(MaterialClass::Magnetoelastic, &both_b1_l100, false).is_err());

        // Valid cubic with lambda_100 and lambda_111 converts properly to B1, B2.
        let mut cubic_lambdas = yig_magnetoelastic_props();
        cubic_lambdas.b1_j_m3 = None;
        cubic_lambdas.b2_j_m3 = None;
        cubic_lambdas.lambda_100 = Some(-1.44e-6);
        cubic_lambdas.lambda_111 = Some(-3.04e-6);
        assert!(validate_material_properties_for_class(MaterialClass::Magnetoelastic, &cubic_lambdas, true).is_ok());
        let mel_ir = cubic_lambdas.to_magnetoelastic_module_ir("yig").unwrap();
        match mel_ir.law {
            fullmag_ir::MagnetostrictionLawIR::Cubic { b1, b2, .. } => {
                let expected_b1 = -1.5 * (269.0e9 - 107.7e9) * (-1.44e-6);
                let expected_b2 = -3.0 * 76.4e9 * (-3.04e-6);
                assert!((b1 - expected_b1).abs() < 1e-6);
                assert!((b2 - expected_b2).abs() < 1e-6);
            }
            other => panic!("expected cubic law, got {other:?}"),
        }

        // Hexagonal coupling passes with b1..b4.
        let hex_mel = SceneMaterialSourceProperties {
            ms: Some(1.4e6),
            aex: Some(3.0e-11),
            alpha: Some(0.01),
            density_kg_m3: Some(8900.0),
            elastic_symmetry: Some(MaterialElasticSymmetry::Hexagonal),
            c11_pa: Some(307e9),
            c12_pa: Some(165e9),
            c13_pa: Some(103e9),
            c33_pa: Some(358e9),
            c44_pa: Some(75.5e9),
            magnetoelastic_kind: Some(MaterialMagnetoelasticKind::Hexagonal),
            b1_j_m3: Some(1.0e6),
            b2_j_m3: Some(2.0e6),
            b3_j_m3: Some(-3.0e6),
            b4_j_m3: Some(4.0e6),
            ..Default::default()
        };
        assert!(validate_material_properties_for_class(MaterialClass::Magnetoelastic, &hex_mel, true).is_ok());
        assert!(hex_mel.to_magnetoelastic_module_ir("co").is_ok());
    }

    #[test]
    fn published_elastic_solid_material_source_passes_without_ms_or_aex() {
        let source = SceneMaterialSource {
            catalog_id: "custom:published:ggg:substrate_v1".into(),
            catalog_revision: 2,
            name: "GGG Substrate v1".into(),
            kind: SceneMaterialSourceKind::Modified,
            material_class: MaterialClass::ElasticSolid,
            properties: SceneMaterialSourceProperties {
                density_kg_m3: Some(7080.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Cubic),
                c11_pa: Some(285.7e9),
                c12_pa: Some(114.9e9),
                c44_pa: Some(90.2e9),
                ..Default::default()
            },
            references: vec![],
            version: Some(SceneMaterialVersionSource {
                family: "ggg".into(),
                version: "substrate_v1".into(),
                source_project: None,
                copied_from_family: None,
            }),
        };
        assert!(validate_material_source(&source).is_ok());
    }

    fn miller_111_rotation() -> [[f64; 3]; 3] {
        let inv_sqrt2 = 1.0 / 2.0_f64.sqrt();
        let inv_sqrt6 = 1.0 / 6.0_f64.sqrt();
        let inv_sqrt3 = 1.0 / 3.0_f64.sqrt();
        // x = (1, -1, 0)/sqrt(2), z = (1, 1, 1)/sqrt(3), y = z x x = (1, 1, -2)/sqrt(6)
        [
            [inv_sqrt2, -inv_sqrt2, 0.0],
            [inv_sqrt6, inv_sqrt6, -2.0 * inv_sqrt6],
            [inv_sqrt3, inv_sqrt3, inv_sqrt3],
        ]
    }

    fn pack_voigt6x6_upper(mat: &[[f64; 6]; 6]) -> [f64; 21] {
        let mut out = [0.0_f64; 21];
        let mut idx = 0;
        for r in 0..6 {
            for c in r..6 {
                out[idx] = mat[r][c];
                idx += 1;
            }
        }
        out
    }

    #[test]
    fn symmetry_aliases_deserialize_and_serialize_canonically() {
        for (wire, expected, canonical) in [
            ("trigonal3m", MaterialElasticSymmetry::Trigonal3m, "trigonal_3m"),
            ("trigonal_3m", MaterialElasticSymmetry::Trigonal3m, "trigonal_3m"),
            (
                "tetragonal4mmm",
                MaterialElasticSymmetry::Tetragonal4mmm,
                "tetragonal_4mmm",
            ),
            (
                "tetragonal_4mmm",
                MaterialElasticSymmetry::Tetragonal4mmm,
                "tetragonal_4mmm",
            ),
            (
                "orthorhombic",
                MaterialElasticSymmetry::Orthorhombic,
                "orthorhombic",
            ),
            ("anisotropic", MaterialElasticSymmetry::Anisotropic, "anisotropic"),
            (
                "anisotropic_voigt21",
                MaterialElasticSymmetry::Anisotropic,
                "anisotropic",
            ),
            (
                "anisotropic_voigt_21",
                MaterialElasticSymmetry::Anisotropic,
                "anisotropic",
            ),
            (
                "general_anisotropic",
                MaterialElasticSymmetry::Anisotropic,
                "anisotropic",
            ),
        ] {
            let parsed: MaterialElasticSymmetry = serde_json::from_value(json!(wire)).unwrap();
            assert_eq!(parsed, expected, "alias {wire}");
            assert_eq!(serde_json::to_value(parsed).unwrap(), json!(canonical));
        }
    }

    #[test]
    fn cholesky_born_stability_covers_tetragonal_orthorhombic_and_anisotropic_boundaries() {
        // 5. Tetragonal 4/mmm (e.g. rutile TiO2-like constants)
        let tet_ok = SceneMaterialSourceProperties {
            density_kg_m3: Some(4250.0),
            elastic_symmetry: Some(MaterialElasticSymmetry::Tetragonal4mmm),
            c11_pa: Some(268.0e9),
            c12_pa: Some(175.0e9),
            c13_pa: Some(147.0e9),
            c33_pa: Some(484.0e9),
            c44_pa: Some(124.0e9),
            c66_pa: Some(190.0e9),
            ..Default::default()
        };
        assert!(
            validate_material_properties_for_class(MaterialClass::ElasticSolid, &tet_ok, true)
                .is_ok()
        );
        validate_material_mechanics_against_ir(MaterialClass::ElasticSolid, &tet_ok, "rutile")
            .unwrap();

        let mut tet_bad_c66 = tet_ok.clone();
        tet_bad_c66.c66_pa = Some(0.0);
        assert!(
            validate_material_properties_for_class(MaterialClass::ElasticSolid, &tet_bad_c66, false)
                .is_err()
        );

        let mut tet_bad_c13 = tet_ok.clone();
        tet_bad_c13.c13_pa = Some(330.0e9); // 2*330^2 = 217800 > (268+175)*484 = 214412
        let err = validate_material_properties_for_class(
            MaterialClass::ElasticSolid,
            &tet_bad_c13,
            false,
        )
        .unwrap_err();
        assert!(err.contains("(c11 + c12)*c33 > 2*c13^2"), "{err}");

        let mut tet_extra = tet_ok;
        tet_extra.c55_pa = Some(100.0e9);
        assert!(
            validate_material_properties_for_class(MaterialClass::ElasticSolid, &tet_extra, false)
                .is_err()
        );

        // 6. Orthorhombic: positive diagonals & 2x2 minors, but negative 3x3 determinant caught by Cholesky!
        let ortho_ok = SceneMaterialSourceProperties {
            density_kg_m3: Some(3200.0),
            elastic_symmetry: Some(MaterialElasticSymmetry::Orthorhombic),
            c11_pa: Some(220.0e9),
            c12_pa: Some(60.0e9),
            c13_pa: Some(50.0e9),
            c22_pa: Some(200.0e9),
            c23_pa: Some(55.0e9),
            c33_pa: Some(240.0e9),
            c44_pa: Some(70.0e9),
            c55_pa: Some(65.0e9),
            c66_pa: Some(80.0e9),
            ..Default::default()
        };
        assert!(
            validate_material_properties_for_class(MaterialClass::ElasticSolid, &ortho_ok, true)
                .is_ok()
        );
        validate_material_mechanics_against_ir(MaterialClass::ElasticSolid, &ortho_ok, "ortho")
            .unwrap();

        // Construct orthorhombic tensor with C11=100, C22=100, C33=100, C12=70, C13=70, C23=-70:
        // All diagonals > 0, all 2x2 minors = 10000 - 4900 = 5100 > 0,
        // but 3x3 det = 100*(10000-4900) - 70*(7000+4900) + 70*(-4900-7000) = 510000 - 1666000 < 0!
        let ortho_bad_det3 = SceneMaterialSourceProperties {
            density_kg_m3: Some(3200.0),
            elastic_symmetry: Some(MaterialElasticSymmetry::Orthorhombic),
            c11_pa: Some(100.0e9),
            c12_pa: Some(70.0e9),
            c13_pa: Some(70.0e9),
            c22_pa: Some(100.0e9),
            c23_pa: Some(-70.0e9),
            c33_pa: Some(100.0e9),
            c44_pa: Some(40.0e9),
            c55_pa: Some(45.0e9),
            c66_pa: Some(50.0e9),
            ..Default::default()
        };
        let err = validate_material_properties_for_class(
            MaterialClass::ElasticSolid,
            &ortho_bad_det3,
            false,
        )
        .unwrap_err();
        assert!(err.contains("Cholesky pivot 3"), "{err}");

        // 7. General Anisotropic (21-entry Voigt upper triangle): SPD quartz/LiNbO3-like passes;
        //    perturbing off-diagonal to break SPD fails at exact pivot.
        let mut aniso_mat = yz_linbo3_props().voigt_matrix_6x6().unwrap();
        // Add small general anisotropic coupling (C15, C26) keeping SPD.
        aniso_mat[0][4] = 3.0e9;
        aniso_mat[4][0] = 3.0e9;
        aniso_mat[1][5] = -2.5e9;
        aniso_mat[5][1] = -2.5e9;
        let aniso_ok = SceneMaterialSourceProperties {
            density_kg_m3: Some(4647.0),
            elastic_symmetry: Some(MaterialElasticSymmetry::Anisotropic),
            voigt_21_pa: Some(pack_voigt6x6_upper(&aniso_mat)),
            ..Default::default()
        };
        assert!(
            validate_material_properties_for_class(MaterialClass::ElasticSolid, &aniso_ok, true)
                .is_ok()
        );
        validate_material_mechanics_against_ir(MaterialClass::ElasticSolid, &aniso_ok, "aniso")
            .unwrap();

        // Break pivot 6 by making C56 huge.
        let mut aniso_bad_mat = aniso_mat;
        aniso_bad_mat[4][5] = 80.0e9;
        aniso_bad_mat[5][4] = 80.0e9;
        let aniso_bad = SceneMaterialSourceProperties {
            density_kg_m3: Some(4647.0),
            elastic_symmetry: Some(MaterialElasticSymmetry::Anisotropic),
            voigt_21_pa: Some(pack_voigt6x6_upper(&aniso_bad_mat)),
            ..Default::default()
        };
        let err = validate_material_properties_for_class(
            MaterialClass::ElasticSolid,
            &aniso_bad,
            false,
        )
        .unwrap_err();
        assert!(err.contains("Cholesky pivot 6"), "{err}");

        // Anisotropic forbids scalar stiffness keys.
        let mut aniso_extra = aniso_ok;
        aniso_extra.c11_pa = Some(203.0e9);
        assert!(
            validate_material_properties_for_class(MaterialClass::ElasticSolid, &aniso_extra, false)
                .is_err()
        );
    }

    #[test]
    fn validates_crystal_rotation_so3_precision_and_improper_rejections() {
        assert!(validate_crystal_rotation_so3(&IDENTITY_3X3).is_ok());
        assert!(validate_crystal_rotation_so3(&miller_111_rotation()).is_ok());

        // Reflection det = -1 fails.
        let reflection = [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        assert!(validate_crystal_rotation_so3(&reflection).is_err());

        // Orthogonality error 2e-12 > 1e-12 fails.
        let slightly_non_ortho = [
            [1.0 + 1.5e-12, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        assert!(validate_crystal_rotation_so3(&slightly_non_ortho).is_err());

        // Non-finite fails.
        let nan_mat = [[f64::NAN, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        assert!(validate_crystal_rotation_so3(&nan_mat).is_err());
        let inf_mat = [[f64::INFINITY, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        assert!(validate_crystal_rotation_so3(&inf_mat).is_err());

        // Flows cleanly into ObjectElasticityModuleIR and passes fullmag-ir validation.
        let mut props = yz_linbo3_props();
        props.crystal_rotation_so3 = Some(miller_111_rotation());
        let ir = props.to_elasticity_module_ir("wafer").unwrap();
        assert_eq!(ir.crystal_rotation_so3, Some(miller_111_rotation()));
        validate_material_mechanics_against_ir(MaterialClass::ElasticSolid, &props, "wafer")
            .unwrap();
    }

    #[test]
    fn validates_all_five_damping_models_fq_congruence_psd_and_legacy_coexistence() {
        let base_cubic = SceneMaterialSourceProperties {
            density_kg_m3: Some(7080.0),
            elastic_symmetry: Some(MaterialElasticSymmetry::Cubic),
            c11_pa: Some(285.7e9),
            c12_pa: Some(114.9e9),
            c44_pa: Some(90.2e9),
            ..Default::default()
        };

        // 1. None
        let ir_none = base_cubic.to_elasticity_module_ir("ggg").unwrap();
        assert_eq!(ir_none.damping, fullmag_ir::MechanicalDampingIR::None);

        // 2. Legacy scalar eta_m preserved
        let mut legacy = base_cubic.clone();
        legacy.mechanical_damping_eta_m_per_s = Some(2500.0);
        let ir_legacy = legacy.to_elasticity_module_ir("ggg").unwrap();
        assert_eq!(
            ir_legacy.damping,
            fullmag_ir::MechanicalDampingIR::MassProportional {
                eta_m_per_s: 2500.0
            }
        );

        // Consistent pair (eta_m + matching MassProportional) accepted; (0.0 + None) accepted.
        let mut consistent_mp = legacy.clone();
        consistent_mp.mechanical_damping = Some(MaterialMechanicalDamping::MassProportional {
            eta_m_per_s: 2500.0,
        });
        assert!(validate_material_properties_for_class(
            MaterialClass::ElasticSolid,
            &consistent_mp,
            false
        )
        .is_ok());

        let mut consistent_zero = base_cubic.clone();
        consistent_zero.mechanical_damping_eta_m_per_s = Some(0.0);
        consistent_zero.mechanical_damping = Some(MaterialMechanicalDamping::None);
        assert!(validate_material_properties_for_class(
            MaterialClass::ElasticSolid,
            &consistent_zero,
            false
        )
        .is_ok());

        // Conflicting pair rejected with exact contract error message.
        let mut conflicting = legacy.clone();
        conflicting.mechanical_damping = Some(MaterialMechanicalDamping::Rayleigh {
            alpha_r_per_s: 100.0,
            beta_r_s: 1.0e-12,
        });
        let err = validate_material_properties_for_class(
            MaterialClass::ElasticSolid,
            &conflicting,
            false,
        )
        .unwrap_err();
        assert_eq!(
            err,
            "conflicting mechanical_damping and mechanical_damping_eta_m_per_s; specify only one"
        );

        // 3a. Kelvin-Voigt from_fQ matches exact D C_V D congruence to <= 1e-14 relative error.
        let mut kv_fq = base_cubic.clone();
        let fq_l = 1.0e13_f64;
        let fq_t = 5.0e12_f64;
        kv_fq.mechanical_damping = Some(MaterialMechanicalDamping::KelvinVoigt {
            viscosity_voigt_pa_s: None,
            fq_longitudinal_hz: Some(fq_l),
            fq_transverse_hz: Some(fq_t),
        });
        let ir_kv_fq = kv_fq.to_elasticity_module_ir("ggg").unwrap();
        validate_material_mechanics_against_ir(MaterialClass::ElasticSolid, &kv_fq, "ggg").unwrap();
        let tau_l = 1.0 / (2.0 * std::f64::consts::PI * fq_l);
        let tau_t = 1.0 / (2.0 * std::f64::consts::PI * fq_t);
        match ir_kv_fq.damping {
            fullmag_ir::MechanicalDampingIR::KelvinVoigt {
                viscosity_voigt_pa_s,
            } => {
                let expected_c11 = 285.7e9 * tau_l;
                let expected_c12 = 114.9e9 * tau_l;
                let expected_c44 = 90.2e9 * tau_t;
                assert!((viscosity_voigt_pa_s[0] - expected_c11).abs() / expected_c11 <= 1e-14);
                assert!((viscosity_voigt_pa_s[1] - expected_c12).abs() / expected_c12 <= 1e-14);
                assert!((viscosity_voigt_pa_s[15] - expected_c44).abs() / expected_c44 <= 1e-14);
                assert!(elasticity_module_ir_matches(&kv_fq, &ir_kv_fq, "ggg"));
            }
            other => panic!("expected KelvinVoigt IR, got {other:?}"),
        }

        // 3b. Kelvin-Voigt strict XOR violations rejected.
        let mut kv_both = base_cubic.clone();
        kv_both.mechanical_damping = Some(MaterialMechanicalDamping::KelvinVoigt {
            viscosity_voigt_pa_s: Some([0.0; 21]),
            fq_longitudinal_hz: Some(1e13),
            fq_transverse_hz: Some(5e12),
        });
        assert!(validate_material_properties_for_class(
            MaterialClass::ElasticSolid,
            &kv_both,
            false
        )
        .is_err());

        let mut kv_half = base_cubic.clone();
        kv_half.mechanical_damping = Some(MaterialMechanicalDamping::KelvinVoigt {
            viscosity_voigt_pa_s: None,
            fq_longitudinal_hz: Some(1e13),
            fq_transverse_hz: None,
        });
        assert!(validate_material_properties_for_class(
            MaterialClass::ElasticSolid,
            &kv_half,
            false
        )
        .is_err());

        // Non-PSD viscosity rejected.
        let mut bad_visc = [0.0; 21];
        bad_visc[0] = 1.0e-3;
        bad_visc[6] = 1.0e-3;
        bad_visc[1] = 2.0e-3; // off-diagonal > diagonal => negative eigenvalue!
        let mut kv_non_psd = base_cubic.clone();
        kv_non_psd.mechanical_damping = Some(MaterialMechanicalDamping::KelvinVoigt {
            viscosity_voigt_pa_s: Some(bad_visc),
            fq_longitudinal_hz: None,
            fq_transverse_hz: None,
        });
        assert!(validate_material_properties_for_class(
            MaterialClass::ElasticSolid,
            &kv_non_psd,
            false
        )
        .is_err());

        // 4. Rayleigh
        let mut rayleigh = base_cubic.clone();
        rayleigh.mechanical_damping = Some(MaterialMechanicalDamping::Rayleigh {
            alpha_r_per_s: 120.0,
            beta_r_s: 2.5e-12,
        });
        let ir_rayleigh = rayleigh.to_elasticity_module_ir("ggg").unwrap();
        assert_eq!(
            ir_rayleigh.damping,
            fullmag_ir::MechanicalDampingIR::Rayleigh {
                alpha_r_per_s: 120.0,
                beta_r_s: 2.5e-12,
            }
        );
        validate_material_mechanics_against_ir(MaterialClass::ElasticSolid, &rayleigh, "ggg")
            .unwrap();

        // 5. Combined
        let mut psd_visc = [0.0; 21];
        for idx in VOIGT21_DIAGONAL_INDICES {
            psd_visc[idx] = 1.5e-3;
        }
        let mut combined = base_cubic;
        combined.mechanical_damping = Some(MaterialMechanicalDamping::Combined {
            eta_m_per_s: 500.0,
            viscosity_voigt_pa_s: psd_visc,
        });
        let ir_combined = combined.to_elasticity_module_ir("ggg").unwrap();
        assert_eq!(
            ir_combined.damping,
            fullmag_ir::MechanicalDampingIR::Combined {
                eta_m_per_s: 500.0,
                viscosity_voigt_pa_s: psd_visc,
            }
        );
        validate_material_mechanics_against_ir(MaterialClass::ElasticSolid, &combined, "ggg")
            .unwrap();
    }

    #[test]
    fn ferromagnet_rejects_all_seven_new_mechanical_fields() {
        let base_ferro = SceneMaterialSourceProperties {
            ms: Some(800_000.0),
            aex: Some(1.3e-11),
            alpha: Some(0.01),
            ..Default::default()
        };
        let mut cases: Vec<(&str, SceneMaterialSourceProperties)> = Vec::new();
        let mut p = base_ferro.clone();
        p.c22_pa = Some(200.0e9);
        cases.push(("c22_pa", p));
        let mut p = base_ferro.clone();
        p.c23_pa = Some(55.0e9);
        cases.push(("c23_pa", p));
        let mut p = base_ferro.clone();
        p.c55_pa = Some(65.0e9);
        cases.push(("c55_pa", p));
        let mut p = base_ferro.clone();
        p.c66_pa = Some(80.0e9);
        cases.push(("c66_pa", p));
        let mut p = base_ferro.clone();
        p.voigt_21_pa = Some([0.0; 21]);
        cases.push(("voigt_21_pa", p));
        let mut p = base_ferro.clone();
        p.crystal_rotation_so3 = Some(IDENTITY_3X3);
        cases.push(("crystal_rotation_so3", p));
        let mut p = base_ferro;
        p.mechanical_damping = Some(MaterialMechanicalDamping::Rayleigh {
            alpha_r_per_s: 10.0,
            beta_r_s: 1e-12,
        });
        cases.push(("mechanical_damping", p));

        for (label, props) in cases {
            assert!(props.has_mechanical_fields(), "{label} should be mechanical");
            assert!(
                validate_material_properties_for_class(MaterialClass::Ferromagnet, &props, false)
                    .is_err(),
                "ferromagnet must reject {label}"
            );
        }
    }

    #[test]
    fn script_builder_material_state_apply_elasticity_module_ir_round_trips_all_symmetries_so3_and_damping()
    {
        let aniso_upper = pack_voigt6x6_upper(&yz_linbo3_props().voigt_matrix_6x6().unwrap());
        let mut kv_visc = [0.0; 21];
        for idx in VOIGT21_DIAGONAL_INDICES {
            kv_visc[idx] = 2.0e-3;
        }
        let rot = miller_111_rotation();

        let modules = vec![
            fullmag_ir::ObjectElasticityModuleIR {
                id: "m0".into(),
                object_id: "o0".into(),
                density_kg_m3: 2200.0,
                stiffness: fullmag_ir::StiffnessTensorIR::Isotropic {
                    lambda_pa: 16.0e9,
                    mu_pa: 31.0e9,
                },
                crystal_rotation_so3: None,
                damping: fullmag_ir::MechanicalDampingIR::None,
                absorbing_boundary: None,
                thermal_bath_enabled: false,
                kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
                constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
            },
            fullmag_ir::ObjectElasticityModuleIR {
                id: "m1".into(),
                object_id: "o1".into(),
                density_kg_m3: 7080.0,
                stiffness: fullmag_ir::StiffnessTensorIR::Cubic {
                    c11_pa: 285.7e9,
                    c12_pa: 114.9e9,
                    c44_pa: 90.2e9,
                },
                crystal_rotation_so3: Some(rot),
                damping: fullmag_ir::MechanicalDampingIR::MassProportional {
                    eta_m_per_s: 2500.0,
                },
                absorbing_boundary: None,
                thermal_bath_enabled: false,
                kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
                constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
            },
            fullmag_ir::ObjectElasticityModuleIR {
                id: "m2".into(),
                object_id: "o2".into(),
                density_kg_m3: 8900.0,
                stiffness: fullmag_ir::StiffnessTensorIR::Hexagonal {
                    c11_pa: 307.0e9,
                    c12_pa: 165.0e9,
                    c13_pa: 103.0e9,
                    c33_pa: 358.0e9,
                    c44_pa: 75.5e9,
                },
                crystal_rotation_so3: None,
                damping: fullmag_ir::MechanicalDampingIR::KelvinVoigt {
                    viscosity_voigt_pa_s: kv_visc,
                },
                absorbing_boundary: None,
                thermal_bath_enabled: false,
                kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
                constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
            },
            fullmag_ir::ObjectElasticityModuleIR {
                id: "m3".into(),
                object_id: "o3".into(),
                density_kg_m3: 4647.0,
                stiffness: fullmag_ir::StiffnessTensorIR::Trigonal3m {
                    c11_pa: 203.0e9,
                    c12_pa: 53.0e9,
                    c13_pa: 75.0e9,
                    c14_pa: 9.0e9,
                    c33_pa: 245.0e9,
                    c44_pa: 60.0e9,
                },
                crystal_rotation_so3: Some(rot),
                damping: fullmag_ir::MechanicalDampingIR::Rayleigh {
                    alpha_r_per_s: 50.0,
                    beta_r_s: 1.5e-12,
                },
                absorbing_boundary: None,
                thermal_bath_enabled: false,
                kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
                constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
            },
            fullmag_ir::ObjectElasticityModuleIR {
                id: "m4".into(),
                object_id: "o4".into(),
                density_kg_m3: 4250.0,
                stiffness: fullmag_ir::StiffnessTensorIR::Tetragonal4mmm {
                    c11_pa: 268.0e9,
                    c12_pa: 175.0e9,
                    c13_pa: 147.0e9,
                    c33_pa: 484.0e9,
                    c44_pa: 124.0e9,
                    c66_pa: 190.0e9,
                },
                crystal_rotation_so3: Some(rot),
                damping: fullmag_ir::MechanicalDampingIR::Combined {
                    eta_m_per_s: 400.0,
                    viscosity_voigt_pa_s: kv_visc,
                },
                absorbing_boundary: None,
                thermal_bath_enabled: false,
                kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
                constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
            },
            fullmag_ir::ObjectElasticityModuleIR {
                id: "m5".into(),
                object_id: "o5".into(),
                density_kg_m3: 3200.0,
                stiffness: fullmag_ir::StiffnessTensorIR::Orthorhombic {
                    c11_pa: 220.0e9,
                    c12_pa: 60.0e9,
                    c13_pa: 50.0e9,
                    c22_pa: 200.0e9,
                    c23_pa: 55.0e9,
                    c33_pa: 240.0e9,
                    c44_pa: 70.0e9,
                    c55_pa: 65.0e9,
                    c66_pa: 80.0e9,
                },
                crystal_rotation_so3: None,
                damping: fullmag_ir::MechanicalDampingIR::None,
                absorbing_boundary: None,
                thermal_bath_enabled: false,
                kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
                constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
            },
            fullmag_ir::ObjectElasticityModuleIR {
                id: "m6".into(),
                object_id: "o6".into(),
                density_kg_m3: 4647.0,
                stiffness: fullmag_ir::StiffnessTensorIR::AnisotropicVoigt21 {
                    upper_triangle_pa: aniso_upper,
                },
                crystal_rotation_so3: Some(rot),
                damping: fullmag_ir::MechanicalDampingIR::Rayleigh {
                    alpha_r_per_s: 10.0,
                    beta_r_s: 2.0e-12,
                },
                absorbing_boundary: None,
                thermal_bath_enabled: false,
                kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
                constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
            },
        ];

        // Reuse one state across all modules to also verify stale stiffness/damping fields are cleared.
        let mut state = crate::ScriptBuilderMaterialState::default();
        for module in &modules {
            state.apply_elasticity_module_ir(module);
            let source_props = state.to_source_properties();
            validate_material_properties_for_class(MaterialClass::ElasticSolid, &source_props, true)
                .unwrap_or_else(|e| panic!("module {} failed validation: {e}", module.id));
            assert!(
                elasticity_module_ir_matches(&source_props, module, &module.object_id),
                "round-trip mismatch for {}",
                module.id
            );
            // Verify canonical damping serialization rule (MassProportional -> eta_m only, others -> mechanical_damping only).
            match &module.damping {
                fullmag_ir::MechanicalDampingIR::None => {
                    assert!(state.mechanical_damping_eta_m_per_s.is_none());
                    assert!(state.mechanical_damping.is_none());
                }
                fullmag_ir::MechanicalDampingIR::MassProportional { eta_m_per_s } => {
                    assert_eq!(state.mechanical_damping_eta_m_per_s, Some(*eta_m_per_s));
                    assert!(state.mechanical_damping.is_none());
                }
                _ => {
                    assert!(state.mechanical_damping_eta_m_per_s.is_none());
                    assert!(state.mechanical_damping.is_some());
                }
            }
        }
    }
}
