//! Canonical quantity identifiers.

use serde::{Deserialize, Serialize};

/// Canonical quantity identifier.
///
/// The `as_str()` representation is the frozen wire-format string used
/// across IR, API, Python, and frontend.  These values **must not change**.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuantityId {
    M,
    /// Resolved Frozen Spins degree-of-freedom mask (`1` frozen, `0` free).
    FrozenSpins,
    HEx,
    HDemag,
    HExt,
    HAnt,
    HDrive,
    HEff,
    Torque,
    HAni,
    HDmi,
    HDmiRotated,
    HMel,
    U,
    Eps,
    Sigma,
    GlStrain,
    Pk1Stress,
    Pk2Stress,
    HAniCubic,
    HDmiBulk,
    HOe,
    HTherm,
    EEx,
    EDemag,
    EExt,
    EDrive,
    EAni,
    EDmi,
    ERotatedDmi,
    EEl,
    EKinEl,
    ElasticResidualNorm,
    ETotal,
    ModeAmplitude,
    ModeReal,
    ModeImag,
    ModePhase,
    // ── Second wave (QB-17) ──
    /// Spatial exchange energy density (J/m³).
    EdenEx,
    /// Spatial demagnetization energy density (J/m³).
    EdenDemag,
    /// Magnetostatic scalar potential from the Poisson demag solve.
    DemagPhi,
    /// Spatial Zeeman energy density (J/m³).
    EdenExt,
    EdenDrive,
    /// Spatial anisotropy energy density (J/m³).
    EdenAni,
    /// Spatial DMI energy density (J/m³).
    EdenDmi,
    /// Spatial rotated-interfacial DMI energy density (J/m³).
    EdenRotatedDmi,
    /// Spatial total energy density (J/m³).
    EdenTotal,
    /// Resolved saturation magnetization material parameter (A/m).
    MatMs,
    /// Resolved exchange stiffness material parameter (J/m).
    MatAex,
    /// Resolved Gilbert damping material parameter (dimensionless).
    MatAlpha,
    /// Resolved interfacial DMI material parameter (J/m²).
    MatDind,
    /// Resolved bulk DMI material parameter (J/m²).
    MatDbulk,
    /// Magnetization rate of change (spatial vector field).
    DmDt,
    /// Electric scalar potential from charge transport.
    VElectric,
    /// Charge-current density.
    JCharge,
    /// Spin-accumulation potential.
    SpinPotential,
    /// Spin-current tensor in row-major Q_ia order.
    SpinCurrentTensor,
    /// Spin-transfer torque — adiabatic / field-like (spatial vector field).
    TorqueStt,
    /// Spin-orbit torque — damping-like (spatial vector field).
    TorqueSot,
    // ── Bidirectional magnetoelastic / phonon quantities ──
    /// Mechanical velocity field v = du/dt (m/s).
    UDot,
    /// Total magnetoelastic + magnetorotational coupling energy (J).
    EMel,
    /// Spatial elastic strain energy density (J/m³).
    EdenEl,
    /// Spatial canonical traceless magnetoelastic + magnetorotational energy density (J/m³).
    EdenMel,
    /// Spatial mechanical kinetic energy density (J/m³).
    EdenKinEl,
    /// Antisymmetric local lattice rotation [omega_23, omega_13, omega_12] (dimensionless).
    OmegaRot,
    /// Antisymmetric Melcher magnetorotational stress [sigma_rot_23, sigma_rot_13, sigma_rot_12] (Pa).
    SigmaRot,
    /// Hydrostatic / mixed u-p mechanical pressure p = -tr(sigma)/3 (Pa).
    Pressure,
    /// Local lattice angular velocity Omega_lat = 1/2 curl(v) [Omega_x, Omega_y, Omega_z] (rad/s).
    OmegaLatDot,
    /// Antisymmetric Einstein-de Haas / Barnett stress [sigma_EdH_23, sigma_EdH_13, sigma_EdH_12] (Pa).
    SigmaEdh,
    /// Quasi-electrostatic piezoelectric scalar potential phi_e (V).
    PhiE,
    /// Quasi-electrostatic piezoelectric electric field E = -grad(phi_e) [Ex, Ey, Ez] (V/m).
    EField,
    /// Piezoelectric electric displacement field D = e:eps + eps^S E [Dx, Dy, Dz] (C/m^2).
    DField,
    /// Dimensionless phonon participation index chi_ph in [0, 1] per coupled eigenmode.
    ModeHybridizationIndex,
    /// Two-terminal / differential MTJ stack resistance.
    MtjResistance,
    /// Two-terminal / differential MTJ stack conductance.
    MtjConductance,
    /// Terminal or junction voltage across the MTJ tunnel barrier.
    MtjVoltage,
    /// Total electric current flowing through the MTJ tunnel barrier.
    MtjCurrent,
    /// Effective voltage-dependent TMR ratio (R - R_P) / R_P.
    MtjTmr,
    /// Instantaneous MTJ Ohmic + barrier Joule dissipation power.
    MtjJoulePower,
    /// Peak dielectric breakdown stress ratio max|DeltaPhi| / V_bd.
    MtjBreakdownRatio,
    /// Spin-diode DC rectified open-circuit or loaded output voltage.
    SpinDiodeRectifiedVoltage,
    /// In-phase lock-in demodulated RF voltage component.
    SpinDiodeInPhase,
    /// Quadrature lock-in demodulated RF voltage component.
    SpinDiodeQuadrature,
    /// Spin-diode voltage-to-RF-power sensitivity |V_rec| / P_inc.
    SpinDiodeSensitivity,
    /// Tracked vortex core polarity, chirality, position, and core radius state.
    VortexCoreState,
    /// Moving-aperture core-local micromagnetic energy.
    VortexCoreLocalEnergy,
}

impl QuantityId {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::M => "m",
            Self::FrozenSpins => "frozen_spins",
            Self::HEx => "H_ex",
            Self::HDemag => "H_demag",
            Self::HExt => "H_ext",
            Self::HAnt => "H_ant",
            Self::HDrive => "H_drive",
            Self::HEff => "H_eff",
            Self::Torque => "torque",
            Self::HAni => "H_ani",
            Self::HDmi => "H_dmi",
            Self::HDmiRotated => "H_rotated_dmi",
            Self::HMel => "H_mel",
            Self::U => "u",
            Self::Eps => "eps",
            Self::Sigma => "sigma",
            Self::GlStrain => "gl_strain",
            Self::Pk1Stress => "pk1_stress",
            Self::Pk2Stress => "pk2_stress",
            Self::HAniCubic => "H_ani_cubic",
            Self::HDmiBulk => "H_dmi_bulk",
            Self::HOe => "H_oe",
            Self::HTherm => "H_therm",
            Self::EEx => "E_ex",
            Self::EDemag => "E_demag",
            Self::EExt => "E_ext",
            Self::EDrive => "E_drive",
            Self::EAni => "E_ani",
            Self::EDmi => "E_dmi",
            Self::ERotatedDmi => "E_rotated_dmi",
            Self::EEl => "E_el",
            Self::EKinEl => "E_kin_el",
            Self::ElasticResidualNorm => "elastic_residual_norm",
            Self::ETotal => "E_total",
            Self::ModeAmplitude => "mode_amplitude",
            Self::ModeReal => "mode_real",
            Self::ModeImag => "mode_imag",
            Self::ModePhase => "mode_phase",
            // Second wave (QB-17)
            Self::EdenEx => "eden_ex",
            Self::EdenDemag => "eden_demag",
            Self::DemagPhi => "demag_phi",
            Self::EdenExt => "eden_ext",
            Self::EdenDrive => "eden_drive",
            Self::EdenAni => "eden_ani",
            Self::EdenDmi => "eden_dmi",
            Self::EdenRotatedDmi => "eden_rotated_dmi",
            Self::EdenTotal => "eden_total",
            Self::MatMs => "mat_ms",
            Self::MatAex => "mat_aex",
            Self::MatAlpha => "mat_alpha",
            Self::MatDind => "mat_dind",
            Self::MatDbulk => "mat_dbulk",
            Self::DmDt => "dm_dt",
            Self::VElectric => "V_electric",
            Self::JCharge => "J_charge",
            Self::SpinPotential => "spin_potential",
            Self::SpinCurrentTensor => "spin_current_tensor",
            Self::TorqueStt => "torque_stt",
            Self::TorqueSot => "torque_sot",
            // Bidirectional magnetoelastic / phonon quantities
            Self::UDot => "u_dot",
            Self::EMel => "E_mel",
            Self::EdenEl => "eden_el",
            Self::EdenMel => "eden_mel",
            Self::EdenKinEl => "eden_kin_el",
            Self::OmegaRot => "omega_rot",
            Self::SigmaRot => "sigma_rot",
            Self::Pressure => "pressure",
            Self::OmegaLatDot => "omega_lat_dot",
            Self::SigmaEdh => "sigma_edh",
            Self::PhiE => "phi_e",
            Self::EField => "e_field",
            Self::DField => "d_field",
            Self::ModeHybridizationIndex => "mode_hybridization_index",
            Self::MtjResistance => "mtj_resistance",
            Self::MtjConductance => "mtj_conductance",
            Self::MtjVoltage => "mtj_voltage",
            Self::MtjCurrent => "mtj_current",
            Self::MtjTmr => "mtj_tmr",
            Self::MtjJoulePower => "mtj_joule_power",
            Self::MtjBreakdownRatio => "mtj_breakdown_ratio",
            Self::SpinDiodeRectifiedVoltage => "spin_diode_rectified_voltage",
            Self::SpinDiodeInPhase => "spin_diode_in_phase",
            Self::SpinDiodeQuadrature => "spin_diode_quadrature",
            Self::SpinDiodeSensitivity => "spin_diode_sensitivity",
            Self::VortexCoreState => "vortex_core_state",
            Self::VortexCoreLocalEnergy => "vortex_core_local_energy",
        }
    }

    /// All defined quantity IDs.
    pub const ALL: &'static [QuantityId] = &[
        Self::M,
        Self::FrozenSpins,
        Self::HEx,
        Self::HDemag,
        Self::HExt,
        Self::HAnt,
        Self::HDrive,
        Self::HEff,
        Self::Torque,
        Self::HAni,
        Self::HDmi,
        Self::HDmiRotated,
        Self::HMel,
        Self::U,
        Self::Eps,
        Self::Sigma,
        Self::GlStrain,
        Self::Pk1Stress,
        Self::Pk2Stress,
        Self::HAniCubic,
        Self::HDmiBulk,
        Self::HOe,
        Self::HTherm,
        Self::EEx,
        Self::EDemag,
        Self::EExt,
        Self::EDrive,
        Self::EAni,
        Self::EDmi,
        Self::ERotatedDmi,
        Self::EEl,
        Self::EKinEl,
        Self::ElasticResidualNorm,
        Self::ETotal,
        Self::ModeAmplitude,
        Self::ModeReal,
        Self::ModeImag,
        Self::ModePhase,
        // Second wave (QB-17)
        Self::EdenEx,
        Self::EdenDemag,
        Self::DemagPhi,
        Self::EdenExt,
        Self::EdenDrive,
        Self::EdenAni,
        Self::EdenDmi,
        Self::EdenRotatedDmi,
        Self::EdenTotal,
        Self::MatMs,
        Self::MatAex,
        Self::MatAlpha,
        Self::MatDind,
        Self::MatDbulk,
        Self::DmDt,
        Self::VElectric,
        Self::JCharge,
        Self::SpinPotential,
        Self::SpinCurrentTensor,
        Self::TorqueStt,
        Self::TorqueSot,
        // Bidirectional magnetoelastic / phonon quantities
        Self::UDot,
        Self::EMel,
        Self::EdenEl,
        Self::EdenMel,
        Self::EdenKinEl,
        Self::OmegaRot,
        Self::SigmaRot,
        Self::Pressure,
        Self::OmegaLatDot,
        Self::SigmaEdh,
        Self::PhiE,
        Self::EField,
        Self::DField,
        Self::ModeHybridizationIndex,
        Self::MtjResistance,
        Self::MtjConductance,
        Self::MtjVoltage,
        Self::MtjCurrent,
        Self::MtjTmr,
        Self::MtjJoulePower,
        Self::MtjBreakdownRatio,
        Self::SpinDiodeRectifiedVoltage,
        Self::SpinDiodeInPhase,
        Self::SpinDiodeQuadrature,
        Self::SpinDiodeSensitivity,
        Self::VortexCoreState,
        Self::VortexCoreLocalEnergy,
    ];
}

impl std::fmt::Display for QuantityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when a quantity ID string is not recognized.
#[derive(Debug, Clone)]
pub struct QuantityIdError {
    pub requested: String,
}

impl std::fmt::Display for QuantityIdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unsupported quantity '{}'", self.requested)
    }
}

impl std::error::Error for QuantityIdError {}

/// Parse a string into a canonical `QuantityId`.
///
/// Accepts the canonical wire-format strings plus common aliases
/// (e.g. `"M"` → `QuantityId::M`).
pub fn normalize_quantity_id(requested: &str) -> Result<QuantityId, QuantityIdError> {
    match requested {
        "m" | "M" => Ok(QuantityId::M),
        "frozen_spins" | "frozen_mask" => Ok(QuantityId::FrozenSpins),
        "H_ex" | "h_ex" => Ok(QuantityId::HEx),
        "H_demag" | "h_demag" => Ok(QuantityId::HDemag),
        "H_ext" | "h_ext" => Ok(QuantityId::HExt),
        "H_ant" | "h_ant" => Ok(QuantityId::HAnt),
        "H_drive" | "h_drive" => Ok(QuantityId::HDrive),
        "H_eff" | "h_eff" => Ok(QuantityId::HEff),
        "torque" => Ok(QuantityId::Torque),
        "H_ani" | "h_ani" => Ok(QuantityId::HAni),
        "H_dmi" | "h_dmi" => Ok(QuantityId::HDmi),
        "H_rotated_dmi" | "h_rotated_dmi" => Ok(QuantityId::HDmiRotated),
        "H_mel" | "h_mel" => Ok(QuantityId::HMel),
        "u" => Ok(QuantityId::U),
        "eps" => Ok(QuantityId::Eps),
        "sigma" => Ok(QuantityId::Sigma),
        "gl_strain" => Ok(QuantityId::GlStrain),
        "pk1_stress" => Ok(QuantityId::Pk1Stress),
        "pk2_stress" => Ok(QuantityId::Pk2Stress),
        "H_ani_cubic" | "h_ani_cubic" => Ok(QuantityId::HAniCubic),
        "H_dmi_bulk" | "h_dmi_bulk" => Ok(QuantityId::HDmiBulk),
        "H_oe" | "h_oe" | "H_OE" => Ok(QuantityId::HOe),
        "H_therm" | "h_therm" => Ok(QuantityId::HTherm),
        "E_ex" | "e_ex" => Ok(QuantityId::EEx),
        "E_demag" | "e_demag" => Ok(QuantityId::EDemag),
        "E_ext" | "e_ext" => Ok(QuantityId::EExt),
        "E_drive" | "e_drive" => Ok(QuantityId::EDrive),
        "E_ani" | "e_ani" => Ok(QuantityId::EAni),
        "E_dmi" | "e_dmi" => Ok(QuantityId::EDmi),
        "E_rotated_dmi" | "e_rotated_dmi" => Ok(QuantityId::ERotatedDmi),
        "E_el" | "e_el" => Ok(QuantityId::EEl),
        "E_kin_el" | "e_kin_el" => Ok(QuantityId::EKinEl),
        "elastic_residual_norm" => Ok(QuantityId::ElasticResidualNorm),
        "E_total" | "e_total" => Ok(QuantityId::ETotal),
        "mode_amplitude" => Ok(QuantityId::ModeAmplitude),
        "mode_real" => Ok(QuantityId::ModeReal),
        "mode_imag" => Ok(QuantityId::ModeImag),
        "mode_phase" => Ok(QuantityId::ModePhase),
        // Second wave (QB-17)
        "eden_ex" => Ok(QuantityId::EdenEx),
        "eden_demag" => Ok(QuantityId::EdenDemag),
        "demag_phi" | "phi" | "magnetostatic_potential" => Ok(QuantityId::DemagPhi),
        "eden_ext" => Ok(QuantityId::EdenExt),
        "eden_drive" => Ok(QuantityId::EdenDrive),
        "eden_ani" => Ok(QuantityId::EdenAni),
        "eden_dmi" => Ok(QuantityId::EdenDmi),
        "eden_rotated_dmi" => Ok(QuantityId::EdenRotatedDmi),
        "eden_total" => Ok(QuantityId::EdenTotal),
        "mat_ms" | "material_ms" => Ok(QuantityId::MatMs),
        "mat_aex" | "material_aex" | "material_a" => Ok(QuantityId::MatAex),
        "mat_alpha" | "material_alpha" => Ok(QuantityId::MatAlpha),
        "mat_dind" | "material_dind" => Ok(QuantityId::MatDind),
        "mat_dbulk" | "material_dbulk" => Ok(QuantityId::MatDbulk),
        "dm_dt" => Ok(QuantityId::DmDt),
        "V_electric" | "v_electric" => Ok(QuantityId::VElectric),
        "J_charge" | "j_charge" => Ok(QuantityId::JCharge),
        "spin_potential" => Ok(QuantityId::SpinPotential),
        "spin_current_tensor" => Ok(QuantityId::SpinCurrentTensor),
        "torque_stt" => Ok(QuantityId::TorqueStt),
        "torque_sot" => Ok(QuantityId::TorqueSot),
        // Bidirectional magnetoelastic / phonon quantities
        "u_dot" => Ok(QuantityId::UDot),
        "E_mel" | "e_mel" => Ok(QuantityId::EMel),
        "eden_el" => Ok(QuantityId::EdenEl),
        "eden_mel" => Ok(QuantityId::EdenMel),
        "eden_kin_el" => Ok(QuantityId::EdenKinEl),
        "omega_rot" => Ok(QuantityId::OmegaRot),
        "sigma_rot" => Ok(QuantityId::SigmaRot),
        "pressure" => Ok(QuantityId::Pressure),
        "omega_lat_dot" => Ok(QuantityId::OmegaLatDot),
        "sigma_edh" => Ok(QuantityId::SigmaEdh),
        "phi_e" | "piezo_phi" => Ok(QuantityId::PhiE),
        "e_field" | "E_field" => Ok(QuantityId::EField),
        "d_field" | "D_field" => Ok(QuantityId::DField),
        "mode_hybridization_index" => Ok(QuantityId::ModeHybridizationIndex),
        "mtj_resistance" => Ok(QuantityId::MtjResistance),
        "mtj_conductance" => Ok(QuantityId::MtjConductance),
        "mtj_voltage" => Ok(QuantityId::MtjVoltage),
        "mtj_current" => Ok(QuantityId::MtjCurrent),
        "mtj_tmr" => Ok(QuantityId::MtjTmr),
        "mtj_joule_power" => Ok(QuantityId::MtjJoulePower),
        "mtj_breakdown_ratio" => Ok(QuantityId::MtjBreakdownRatio),
        "spin_diode_rectified_voltage" => Ok(QuantityId::SpinDiodeRectifiedVoltage),
        "spin_diode_in_phase" => Ok(QuantityId::SpinDiodeInPhase),
        "spin_diode_quadrature" => Ok(QuantityId::SpinDiodeQuadrature),
        "spin_diode_sensitivity" => Ok(QuantityId::SpinDiodeSensitivity),
        "vortex_core_state" => Ok(QuantityId::VortexCoreState),
        "vortex_core_local_energy" => Ok(QuantityId::VortexCoreLocalEnergy),
        other => Err(QuantityIdError {
            requested: other.to_string(),
        }),
    }
}
