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
}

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
    pub mechanical_damping_eta_m_per_s: Option<f64>,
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
            || self.mechanical_damping_eta_m_per_s.is_some()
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
        };
        let damping = match self.mechanical_damping_eta_m_per_s {
            Some(eta_m_per_s) if eta_m_per_s > 0.0 => {
                fullmag_ir::MechanicalDampingIR::MassProportional { eta_m_per_s }
            }
            _ => fullmag_ir::MechanicalDampingIR::None,
        };
        Ok(fullmag_ir::ObjectElasticityModuleIR {
            id: format!("{object_id}_elasticity"),
            object_id: object_id.to_string(),
            density_kg_m3,
            stiffness,
            crystal_rotation_so3: None,
            damping,
            absorbing_boundary: None,
            thermal_bath_enabled: false,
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

fn validate_mechanical_properties(properties: &SceneMaterialSourceProperties) -> Result<(), String> {
    let rho = properties
        .density_kg_m3
        .ok_or_else(|| "mechanical material requires density_kg_m3".to_string())?;
    if !rho.is_finite() || rho <= 0.0 {
        return Err("invalid density_kg_m3: expected a finite positive value in kg/m^3".into());
    }
    if let Some(eta) = properties.mechanical_damping_eta_m_per_s {
        if !eta.is_finite() || eta < 0.0 {
            return Err(
                "invalid mechanical_damping_eta_m_per_s: expected a finite non-negative value"
                    .into(),
            );
        }
    }
    let symmetry = properties
        .elastic_symmetry
        .ok_or_else(|| "mechanical material requires elastic_symmetry".to_string())?;
    let reject_fields = |fields: &[(&str, bool)], sym_label: &str| -> Result<(), String> {
        for (name, present) in fields {
            if *present {
                return Err(format!(
                    "elastic_symmetry '{sym_label}' forbids extraneous stiffness field '{name}'"
                ));
            }
        }
        Ok(())
    };
    match symmetry {
        MaterialElasticSymmetry::Isotropic => {
            reject_fields(
                &[
                    ("c11_pa", properties.c11_pa.is_some()),
                    ("c12_pa", properties.c12_pa.is_some()),
                    ("c44_pa", properties.c44_pa.is_some()),
                    ("c13_pa", properties.c13_pa.is_some()),
                    ("c33_pa", properties.c33_pa.is_some()),
                    ("c14_pa", properties.c14_pa.is_some()),
                ],
                "isotropic",
            )?;
            let e = properties
                .youngs_modulus_pa
                .ok_or_else(|| "isotropic elasticity requires youngs_modulus_pa".to_string())?;
            let nu = properties
                .poissons_ratio
                .ok_or_else(|| "isotropic elasticity requires poissons_ratio".to_string())?;
            if !e.is_finite() || e <= 0.0 {
                return Err("isotropic elasticity requires finite youngs_modulus_pa > 0".into());
            }
            if !nu.is_finite() || nu <= -1.0 || nu >= 0.5 {
                return Err(
                    "isotropic elasticity requires finite poissons_ratio strictly in (-1, 0.5)"
                        .into(),
                );
            }
            let mu_pa = e / (2.0 * (1.0 + nu));
            let lambda_pa = (e * nu) / ((1.0 + nu) * (1.0 - 2.0 * nu));
            if !mu_pa.is_finite()
                || !lambda_pa.is_finite()
                || mu_pa <= 0.0
                || 3.0 * lambda_pa + 2.0 * mu_pa <= 0.0
            {
                return Err(
                    "isotropic moduli fail Born stability (mu > 0 and 3*lambda + 2*mu > 0)".into(),
                );
            }
        }
        MaterialElasticSymmetry::Cubic => {
            reject_fields(
                &[
                    ("youngs_modulus_pa", properties.youngs_modulus_pa.is_some()),
                    ("poissons_ratio", properties.poissons_ratio.is_some()),
                    ("c13_pa", properties.c13_pa.is_some()),
                    ("c33_pa", properties.c33_pa.is_some()),
                    ("c14_pa", properties.c14_pa.is_some()),
                ],
                "cubic",
            )?;
            let c11 = properties
                .c11_pa
                .ok_or_else(|| "cubic elasticity requires c11_pa".to_string())?;
            let c12 = properties
                .c12_pa
                .ok_or_else(|| "cubic elasticity requires c12_pa".to_string())?;
            let c44 = properties
                .c44_pa
                .ok_or_else(|| "cubic elasticity requires c44_pa".to_string())?;
            if ![c11, c12, c44].iter().all(|v| v.is_finite()) {
                return Err("cubic elastic moduli must be finite".into());
            }
            if c11 <= 0.0
                || c44 <= 0.0
                || c11 <= c12.abs()
                || (c11 - c12) <= 0.0
                || c11 + 2.0 * c12 <= 0.0
            {
                return Err(
                    "cubic moduli fail Born stability (c11 - c12 > 0, c11 + 2*c12 > 0, c44 > 0)"
                        .into(),
                );
            }
        }
        MaterialElasticSymmetry::Hexagonal => {
            reject_fields(
                &[
                    ("youngs_modulus_pa", properties.youngs_modulus_pa.is_some()),
                    ("poissons_ratio", properties.poissons_ratio.is_some()),
                    ("c14_pa", properties.c14_pa.is_some()),
                ],
                "hexagonal",
            )?;
            let c11 = properties
                .c11_pa
                .ok_or_else(|| "hexagonal elasticity requires c11_pa".to_string())?;
            let c12 = properties
                .c12_pa
                .ok_or_else(|| "hexagonal elasticity requires c12_pa".to_string())?;
            let c13 = properties
                .c13_pa
                .ok_or_else(|| "hexagonal elasticity requires c13_pa".to_string())?;
            let c33 = properties
                .c33_pa
                .ok_or_else(|| "hexagonal elasticity requires c33_pa".to_string())?;
            let c44 = properties
                .c44_pa
                .ok_or_else(|| "hexagonal elasticity requires c44_pa".to_string())?;
            if ![c11, c12, c13, c33, c44].iter().all(|v| v.is_finite()) {
                return Err("hexagonal elastic moduli must be finite".into());
            }
            if c11 <= 0.0
                || c33 <= 0.0
                || c44 <= 0.0
                || c11 <= c12.abs()
                || (c11 + c12) * c33 <= 2.0 * c13 * c13
            {
                return Err(
                    "hexagonal moduli fail Born stability (c11 > |c12|, (c11 + c12)*c33 > 2*c13^2, c33 > 0, c44 > 0)"
                        .into(),
                );
            }
        }
        MaterialElasticSymmetry::Trigonal3m => {
            reject_fields(
                &[
                    ("youngs_modulus_pa", properties.youngs_modulus_pa.is_some()),
                    ("poissons_ratio", properties.poissons_ratio.is_some()),
                ],
                "trigonal_3m",
            )?;
            let c11 = properties
                .c11_pa
                .ok_or_else(|| "trigonal_3m elasticity requires c11_pa".to_string())?;
            let c12 = properties
                .c12_pa
                .ok_or_else(|| "trigonal_3m elasticity requires c12_pa".to_string())?;
            let c13 = properties
                .c13_pa
                .ok_or_else(|| "trigonal_3m elasticity requires c13_pa".to_string())?;
            let c14 = properties
                .c14_pa
                .ok_or_else(|| "trigonal_3m elasticity requires c14_pa".to_string())?;
            let c33 = properties
                .c33_pa
                .ok_or_else(|| "trigonal_3m elasticity requires c33_pa".to_string())?;
            let c44 = properties
                .c44_pa
                .ok_or_else(|| "trigonal_3m elasticity requires c44_pa".to_string())?;
            if ![c11, c12, c13, c14, c33, c44]
                .iter()
                .all(|v| v.is_finite())
            {
                return Err("trigonal_3m elastic moduli must be finite".into());
            }
            if c11 <= 0.0
                || c33 <= 0.0
                || c44 <= 0.0
                || c11 <= c12.abs()
                || (c11 + c12) * c33 <= 2.0 * c13 * c13
                || (c11 - c12) * c44 <= 2.0 * c14 * c14
            {
                return Err(
                    "trigonal_3m moduli fail Born stability (c11 > |c12|, (c11 + c12)*c33 > 2*c13^2, (c11 - c12)*c44 > 2*c14^2, c33 > 0, c44 > 0)"
                        .into(),
                );
            }
        }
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
}
