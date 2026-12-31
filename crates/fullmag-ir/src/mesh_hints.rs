#[allow(unused_imports)]
use crate::{
    ExchangeBoundaryCondition, ExecutionPrecision, FdmMaterialIR, FdmPeriodicityIR,
    FdmProjectionPolicyIR, FemLinearSolverPolicy, FieldRefreshPolicyIR, HybridHintsIR,
    IntegratorChoice, QuadraticGeometryIR, RelaxationControlIR,
};
use serde::{
    de::{Error as DeError, MapAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet, HashMap, VecDeque}, fmt};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiscretizationHintsIR {
    pub fdm: Option<FdmHintsIR>,
    pub fem: Option<FemHintsIR>,
    pub hybrid: Option<HybridHintsIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FdmHintsIR {
    /// Legacy single-cell hint (backward compatible).
    #[serde(default, skip_serializing_if = "is_zero_cell")]
    pub cell: [f64; 3],
    /// New: explicit default cell (may differ from `cell` in future).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_cell: Option<[f64; 3]>,
    /// Per-magnet native grid overrides, keyed by magnet name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_magnet: Option<std::collections::BTreeMap<String, FdmGridHintsIR>>,
    /// Demagnetization solver policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag: Option<FdmDemagHintsIR>,
    /// Boundary correction: "none" | "volume" (T0) | "full" (T1)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_correction: Option<String>,
    /// Minimum volume fraction φ for T0/T1 stability clamping (0 < φ < 1, default 0.05).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_phi_floor: Option<f64>,
    /// Minimum intersection distance δ_min for T1 ECB stencil stability [physical length, m].
    /// Backend default: 0.1 × min(dx, dy, dz).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary_delta_min: Option<f64>,
    /// Projected-RK state constraint used by the FDM time integrator.
    /// `None` preserves the historical default and resolves to `unit_sphere`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection_policy: Option<FdmProjectionPolicyIR>,
}

fn is_zero_cell(cell: &[f64; 3]) -> bool {
    cell.iter().all(|component| *component == 0.0)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FdmGridHintsIR {
    pub cell: [f64; 3],
}

pub const FDM_DEMAG_STRATEGIES: &[&str] = &["auto", "single_grid", "multilayer_convolution"];
pub const FDM_DEMAG_MODES: &[&str] = &["auto", "two_d_stack", "three_d"];
pub const FDM_FFT_BACKENDS: &[&str] = &["auto", "rustfft", "fftw", "mkl", "cufft"];

fn default_fdm_fft_backend() -> String {
    "auto".to_string()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FdmDemagHintsIR {
    pub strategy: String,
    pub mode: String,
    #[serde(default = "default_fdm_fft_backend")]
    pub fft_backend: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub common_cells: Option<[u32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub common_cells_xy: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub common_cell_size: Option<[f64; 3]>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct FdmDemagHintsWireIR {
    strategy: String,
    mode: String,
    #[serde(default = "default_fdm_fft_backend")]
    fft_backend: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    common_cells: Option<[u32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    common_cells_xy: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    common_cell_size: Option<[f64; 3]>,
}

impl<'de> Deserialize<'de> for FdmDemagHintsIR {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = FdmDemagHintsWireIR::deserialize(deserializer)?;
        let hints = Self {
            strategy: wire.strategy,
            mode: wire.mode,
            fft_backend: wire.fft_backend,
            common_cells: wire.common_cells,
            common_cells_xy: wire.common_cells_xy,
            common_cell_size: wire.common_cell_size,
        };
        hints
            .validate()
            .map_err(|errors| D::Error::custom(errors.join("; ")))?;
        Ok(hints)
    }
}

impl FdmDemagHintsIR {
    /// Validate the public FDM demag wire contract without resolving `auto`.
    ///
    /// This is intentionally callable for programmatically-built IR as well as
    /// being enforced by the serde boundary above.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if !FDM_DEMAG_STRATEGIES.contains(&self.strategy.as_str()) {
            errors.push(format!(
                "fdm.demag.strategy '{}' is unsupported; expected one of auto, single_grid, multilayer_convolution",
                self.strategy
            ));
        }
        if !FDM_DEMAG_MODES.contains(&self.mode.as_str()) {
            errors.push(format!(
                "fdm.demag.mode '{}' is unsupported; expected one of auto, two_d_stack, three_d",
                self.mode
            ));
        }
        if !FDM_FFT_BACKENDS.contains(&self.fft_backend.as_str()) {
            errors.push(format!(
                "fdm.demag.fft_backend '{}' is unsupported; expected one of auto, rustfft, fftw, mkl, cufft",
                self.fft_backend
            ));
        }
        if self.common_cells.is_some() && self.common_cells_xy.is_some() {
            errors.push(
                "fdm.demag.common_cells and common_cells_xy are mutually exclusive".to_string(),
            );
        }
        if self.common_cell_size.is_some()
            && (self.common_cells.is_some() || self.common_cells_xy.is_some())
        {
            errors.push(
                "fdm.demag.common_cell_size is mutually exclusive with common_cells and common_cells_xy"
                    .to_string(),
            );
        }
        if let Some(cell_size) = self.common_cell_size {
            if cell_size
                .iter()
                .any(|component| !component.is_finite() || *component <= 0.0)
            {
                errors.push(
                    "fdm.demag.common_cell_size components must be finite and positive".to_string(),
                );
            }
            if self.mode == "two_d_stack" {
                errors.push(
                    "fdm.demag.common_cell_size is incompatible with explicit mode='two_d_stack'"
                        .to_string(),
                );
            }
        }
        if let Some(cells) = self.common_cells {
            if cells.contains(&0) {
                errors.push("fdm.demag.common_cells components must be positive".to_string());
            }
            if self.mode == "two_d_stack" {
                errors.push(
                    "fdm.demag.common_cells is incompatible with explicit mode='two_d_stack'"
                        .to_string(),
                );
            }
        }
        if let Some(cells_xy) = self.common_cells_xy {
            if cells_xy.contains(&0) {
                errors.push("fdm.demag.common_cells_xy components must be positive".to_string());
            }
            if self.mode == "three_d" {
                errors.push(
                    "fdm.demag.common_cells_xy is incompatible with explicit mode='three_d'"
                        .to_string(),
                );
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Resolve the mode after native layer geometry is known.
    ///
    /// Explicit modes are never overridden. `common_cells` selects the full
    /// three-dimensional path and `common_cells_xy` selects the one-cell-Z
    /// stack path. With no explicit common layout, `auto` follows the native
    /// layer Z resolution.
    pub fn resolve_mode(&self, native_z_cells: &[u32]) -> Result<String, Vec<String>> {
        self.validate()?;
        if self.mode != "auto" {
            return Ok(self.mode.clone());
        }
        if self.common_cells.is_some() {
            return Ok("three_d".to_string());
        }
        if self.common_cell_size.is_some() {
            return Ok("three_d".to_string());
        }
        if self.common_cells_xy.is_some() {
            return Ok("two_d_stack".to_string());
        }
        Ok(if native_z_cells.iter().all(|cells| *cells == 1) {
            "two_d_stack".to_string()
        } else {
            "three_d".to_string()
        })
    }
}

// ---------------------------------------------------------------------------
// Multilayer convolution plan IR types
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FdmMultilayerPlanIR {
    /// Deprecated compatibility mirror of `planner_summary.resolved_mode`.
    /// Runtime consumers must use the planner summary; deserialization
    /// validates equality so the legacy field cannot diverge.
    pub mode: String,
    pub common_cells: [u32; 3],
    /// Physics-first common convolution-grid resolution requested by the
    /// author. The resolved grid remains authoritative for execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_common_cell_size: Option<[f64; 3]>,
    /// Validated certificate for the resolved common convolution grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid_certificate: Option<crate::plan::FdmGridCertificateIR>,
    pub layers: Vec<FdmLayerPlanIR>,
    /// Resolved dense mask in canonical native-layer order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_spins: Option<crate::plan::ResolvedFrozenSpinsPlanIR>,
    pub enable_exchange: bool,
    pub enable_demag: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fft: Option<crate::plan::FdmFftPlanIR>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_field: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interfacial_dmi: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmi_interface_normal: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotated_interfacial_dmi: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bulk_dmi: Option<f64>,
    pub gyromagnetic_ratio: f64,
    pub precision: ExecutionPrecision,
    /// Planner-resolved storage/compute/FFT/reduction precision contract.
    pub precision_policy: crate::execution::FdmPrecisionPolicyIR,
    pub exchange_bc: ExchangeBoundaryCondition,
    /// Periodic boundary conditions configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub periodicity: Option<FdmPeriodicityIR>,
    /// Planner-resolved periodic image/padding budget consumed by runtime
    /// allocators for the common convolution grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_periodic_images: Option<crate::execution::ResolvedPeriodicImagesIR>,
    pub integrator: IntegratorChoice,
    pub fixed_timestep: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_refresh: Option<FieldRefreshPolicyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relaxation: Option<RelaxationControlIR>,
    /// Multi-domain elastodynamics / quasistatic mechanics plan lowered onto
    /// the common multilayer envelope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elastodynamics: Option<crate::plan::FdmElastodynamicsPlanIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interlayer_couplings: Vec<crate::mtj::ResolvedFdmInterlayerCouplingIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exchange_bias_interfaces: Vec<crate::mtj::ResolvedFdmExchangeBiasIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interfacial_anisotropies: Vec<crate::mtj::ResolvedFdmInterfacialAnisotropyIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtj_transport: Option<crate::mtj::ResolvedFdmMtjTransportPlanIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtj_circuit: Option<crate::mtj::ResolvedFdmExternalCircuitIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier2_spin_transport: Option<crate::ResolvedSpinTransportPlanIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voronoi_realizations: Vec<crate::VoronoiRealizationProvenanceIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_seed_config: Option<crate::ThermalSeedConfig>,
    pub planner_summary: FdmMultilayerSummaryIR,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FdmLayerPlanIR {
    /// Explicit layer coefficient; None inherits the legacy study-wide value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotated_interfacial_dmi: Option<f64>,
    pub magnet_name: String,
    /// Stable layer identity derived from the authored object identity.
    pub layer_id: String,
    /// Stable authored object identity for this layer.
    pub object_id: String,
    pub native_grid: [u32; 3],
    pub native_cell_size: [f64; 3],
    pub native_origin: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_active_mask: Option<Vec<bool>>,
    /// Object-local numeric region membership aligned with the native grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_region_mask: Option<Vec<u32>>,
    /// Stable mapping for `native_region_mask` numeric IDs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_region_legend: Option<Vec<crate::plan::FdmRegionLegendEntryIR>>,
    pub initial_magnetization: Vec<[f64; 3]>,
    pub material: FdmMaterialIR,
    pub convolution_grid: [u32; 3],
    pub convolution_cell_size: [f64; 3],
    pub convolution_origin: [f64; 3],
    pub transfer_kind: String,
}

#[derive(Debug, Clone, Deserialize)]
struct FdmLayerPlanWireIR {
    #[serde(default)]
    rotated_interfacial_dmi: Option<f64>,
    magnet_name: String,
    #[serde(default)]
    layer_id: Option<String>,
    #[serde(default)]
    object_id: Option<String>,
    native_grid: [u32; 3],
    native_cell_size: [f64; 3],
    native_origin: [f64; 3],
    #[serde(default)]
    native_active_mask: Option<Vec<bool>>,
    #[serde(default)]
    native_region_mask: Option<Vec<u32>>,
    #[serde(default)]
    native_region_legend: Option<Vec<crate::plan::FdmRegionLegendEntryIR>>,
    initial_magnetization: Vec<[f64; 3]>,
    material: FdmMaterialIR,
    convolution_grid: [u32; 3],
    convolution_cell_size: [f64; 3],
    convolution_origin: [f64; 3],
    transfer_kind: String,
}

impl<'de> Deserialize<'de> for FdmLayerPlanIR {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = FdmLayerPlanWireIR::deserialize(deserializer)?;
        if wire.rotated_interfacial_dmi.is_some_and(|d| !d.is_finite()) {
            return Err(serde::de::Error::custom("layer rotated_interfacial_dmi must be finite"));
        }
        Ok(Self {
            rotated_interfacial_dmi: wire.rotated_interfacial_dmi,
            layer_id: wire
                .layer_id
                .unwrap_or_else(|| format!("layer:{}", wire.magnet_name)),
            object_id: wire.object_id.unwrap_or_else(|| wire.magnet_name.clone()),
            magnet_name: wire.magnet_name,
            native_grid: wire.native_grid,
            native_cell_size: wire.native_cell_size,
            native_origin: wire.native_origin,
            native_active_mask: wire.native_active_mask,
            native_region_mask: wire.native_region_mask,
            native_region_legend: wire.native_region_legend,
            initial_magnetization: wire.initial_magnetization,
            material: wire.material,
            convolution_grid: wire.convolution_grid,
            convolution_cell_size: wire.convolution_cell_size,
            convolution_origin: wire.convolution_origin,
            transfer_kind: wire.transfer_kind,
        })
    }
}

/// Canonical topology payload for a multilayer FDM certificate.
///
/// The payload is intentionally integer-encoded so the planner and runner can
/// hash identical layer geometry/mask facts without floating-point formatting.
pub fn fdm_multilayer_topology_tokens(mode: &str, layers: &[FdmLayerPlanIR]) -> Vec<u32> {
    fdm_multilayer_topology_tokens_impl(mode, layers, true)
}

/// Topology encoding emitted before multilayer plans carried region membership.
/// It is retained only to verify and migrate persisted certificates.
pub fn fdm_multilayer_topology_tokens_without_membership(
    mode: &str,
    layers: &[FdmLayerPlanIR],
) -> Vec<u32> {
    fdm_multilayer_topology_tokens_impl(mode, layers, false)
}

fn fdm_multilayer_topology_tokens_impl(
    mode: &str,
    layers: &[FdmLayerPlanIR],
    include_membership: bool,
) -> Vec<u32> {
    fn push_f64(tokens: &mut Vec<u32>, value: f64) {
        let bits = value.to_bits();
        tokens.push((bits >> 32) as u32);
        tokens.push(bits as u32);
    }
    fn push_text(tokens: &mut Vec<u32>, value: &str) {
        tokens.push(value.len() as u32);
        tokens.extend(value.as_bytes().chunks(4).map(|chunk| {
            chunk
                .iter()
                .enumerate()
                .fold(0u32, |packed, (index, byte)| {
                    packed | (*byte as u32) << (index * 8)
                })
        }));
    }

    let mut tokens = Vec::new();
    // The resolved mode changes the physical operator (2-D moment-preserving
    // stack versus full 3-D convolution), so it is part of cache identity.
    push_text(&mut tokens, mode);
    tokens.push(layers.len() as u32);
    for layer in layers {
        push_text(&mut tokens, &layer.layer_id);
        push_text(&mut tokens, &layer.object_id);
        push_text(&mut tokens, &layer.magnet_name);
        tokens.extend(layer.native_grid);
        for value in layer.native_cell_size {
            push_f64(&mut tokens, value);
        }
        for value in layer.native_origin {
            push_f64(&mut tokens, value);
        }
        match layer.native_active_mask.as_deref() {
            Some(mask) => {
                tokens.push(mask.len() as u32);
                tokens.extend(mask.iter().map(|active| u32::from(*active)));
            }
            None => tokens.push(u32::MAX),
        }
        if include_membership {
            match layer.native_region_mask.as_deref() {
                Some(mask) => {
                    tokens.push(mask.len() as u32);
                    tokens.extend(mask);
                }
                None => tokens.push(u32::MAX),
            }
            match layer.native_region_legend.as_deref() {
                Some(legend) => {
                    tokens.push(legend.len() as u32);
                    for entry in legend {
                        tokens.push(entry.numeric_id);
                        push_text(&mut tokens, &entry.object_id);
                        push_text(&mut tokens, &entry.region_id);
                        tokens.push(entry.priority as u32);
                    }
                }
                None => tokens.push(u32::MAX),
            }
        }
        tokens.extend(layer.convolution_grid);
        for value in layer.convolution_cell_size {
            push_f64(&mut tokens, value);
        }
        for value in layer.convolution_origin {
            push_f64(&mut tokens, value);
        }
        push_text(&mut tokens, &layer.transfer_kind);
    }
    tokens
}

/// Pre-contract token encoding used by serialized 0.3 multilayer plans.  It
/// is retained solely to explain/rebuild an old certificate while the plan is
/// upgraded to the mode-and-identity-bound encoding above.
pub fn fdm_multilayer_topology_tokens_legacy(layers: &[FdmLayerPlanIR]) -> Vec<u32> {
    fn push_f64(tokens: &mut Vec<u32>, value: f64) {
        let bits = value.to_bits();
        tokens.push((bits >> 32) as u32);
        tokens.push(bits as u32);
    }
    fn push_text(tokens: &mut Vec<u32>, value: &str) {
        tokens.push(value.len() as u32);
        tokens.extend(value.as_bytes().chunks(4).map(|chunk| {
            chunk
                .iter()
                .enumerate()
                .fold(0u32, |packed, (index, byte)| {
                    packed | (*byte as u32) << (index * 8)
                })
        }));
    }

    let mut tokens = Vec::new();
    tokens.push(layers.len() as u32);
    for layer in layers {
        push_text(&mut tokens, &layer.magnet_name);
        tokens.extend(layer.native_grid);
        for value in layer.native_cell_size {
            push_f64(&mut tokens, value);
        }
        for value in layer.native_origin {
            push_f64(&mut tokens, value);
        }
        match layer.native_active_mask.as_deref() {
            Some(mask) => {
                tokens.push(mask.len() as u32);
                tokens.extend(mask.iter().map(|active| u32::from(*active)));
            }
            None => tokens.push(u32::MAX),
        }
        tokens.extend(layer.convolution_grid);
        for value in layer.convolution_cell_size {
            push_f64(&mut tokens, value);
        }
        for value in layer.convolution_origin {
            push_f64(&mut tokens, value);
        }
        push_text(&mut tokens, &layer.transfer_kind);
    }
    tokens
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FdmMultilayerSummaryIR {
    pub requested_strategy: String,
    pub selected_strategy: String,
    /// Original requested mode; never rewritten when `auto` resolves.
    pub requested_mode: String,
    /// Planner-owned resolved execution mode.
    pub resolved_mode: String,
    pub eligibility: String,
    pub estimated_pair_kernels: u32,
    pub estimated_unique_kernels: u32,
    pub estimated_kernel_bytes: u64,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct FdmMultilayerSummaryWireIR {
    requested_strategy: String,
    selected_strategy: String,
    #[serde(default)]
    requested_mode: Option<String>,
    #[serde(default)]
    resolved_mode: Option<String>,
    eligibility: String,
    estimated_pair_kernels: u32,
    estimated_unique_kernels: u32,
    estimated_kernel_bytes: u64,
    #[serde(default)]
    warnings: Vec<String>,
}

fn default_multilayer_mode() -> String {
    "auto".to_string()
}

impl<'de> Deserialize<'de> for FdmMultilayerSummaryIR {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = FdmMultilayerSummaryWireIR::deserialize(deserializer)?;
        Ok(Self {
            requested_strategy: wire.requested_strategy,
            selected_strategy: wire.selected_strategy,
            requested_mode: wire.requested_mode.unwrap_or_else(default_multilayer_mode),
            resolved_mode: wire.resolved_mode.unwrap_or_else(default_multilayer_mode),
            eligibility: wire.eligibility,
            estimated_pair_kernels: wire.estimated_pair_kernels,
            estimated_unique_kernels: wire.estimated_unique_kernels,
            estimated_kernel_bytes: wire.estimated_kernel_bytes,
            warnings: wire.warnings,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
struct FdmMultilayerPlanWireIR {
    mode: String,
    common_cells: [u32; 3],
    #[serde(default)]
    requested_common_cell_size: Option<[f64; 3]>,
    #[serde(default)]
    grid_certificate: Option<crate::plan::FdmGridCertificateIR>,
    layers: Vec<FdmLayerPlanIR>,
    #[serde(default)]
    frozen_spins: Option<crate::plan::ResolvedFrozenSpinsPlanIR>,
    enable_exchange: bool,
    enable_demag: bool,
    #[serde(default)]
    fft: Option<crate::plan::FdmFftPlanIR>,
    #[serde(default)]
    external_field: Option<[f64; 3]>,
    #[serde(default)]
    interfacial_dmi: Option<f64>,
    #[serde(default)]
    dmi_interface_normal: Option<[f64; 3]>,
    #[serde(default)]
    rotated_interfacial_dmi: Option<f64>,
    #[serde(default)]
    bulk_dmi: Option<f64>,
    gyromagnetic_ratio: f64,
    precision: ExecutionPrecision,
    #[serde(default)]
    precision_policy: Option<crate::execution::FdmPrecisionPolicyIR>,
    exchange_bc: ExchangeBoundaryCondition,
    #[serde(default)]
    periodicity: Option<FdmPeriodicityIR>,
    #[serde(default)]
    resolved_periodic_images: Option<crate::execution::ResolvedPeriodicImagesIR>,
    integrator: IntegratorChoice,
    fixed_timestep: Option<f64>,
    #[serde(default)]
    field_refresh: Option<FieldRefreshPolicyIR>,
    #[serde(default)]
    relaxation: Option<RelaxationControlIR>,
    #[serde(default)]
    elastodynamics: Option<crate::plan::FdmElastodynamicsPlanIR>,
    #[serde(default)]
    interlayer_couplings: Vec<crate::mtj::ResolvedFdmInterlayerCouplingIR>,
    #[serde(default)]
    exchange_bias_interfaces: Vec<crate::mtj::ResolvedFdmExchangeBiasIR>,
    #[serde(default)]
    interfacial_anisotropies: Vec<crate::mtj::ResolvedFdmInterfacialAnisotropyIR>,
    #[serde(default)]
    mtj_transport: Option<crate::mtj::ResolvedFdmMtjTransportPlanIR>,
    #[serde(default)]
    mtj_circuit: Option<crate::mtj::ResolvedFdmExternalCircuitIR>,
    #[serde(default)]
    tier2_spin_transport: Option<crate::ResolvedSpinTransportPlanIR>,
    #[serde(default)]
    voronoi_realizations: Vec<crate::VoronoiRealizationProvenanceIR>,
    #[serde(default)]
    temperature: Option<f64>,
    #[serde(default)]
    thermal_seed_config: Option<crate::ThermalSeedConfig>,
    planner_summary: FdmMultilayerSummaryIR,
}

fn infer_legacy_multilayer_resolved_mode(value: &Value) -> String {
    let plan_mode = value.get("mode").and_then(Value::as_str);
    if matches!(plan_mode, Some("two_d_stack" | "three_d")) {
        return plan_mode.unwrap().to_string();
    }
    let common_z = value
        .get("common_cells")
        .and_then(|cells| cells.as_array())
        .and_then(|cells| cells.get(2))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let all_native_single_z = value
        .get("layers")
        .and_then(Value::as_array)
        .is_some_and(|layers| {
            !layers.is_empty()
                && layers.iter().all(|layer| {
                    layer
                        .get("native_grid")
                        .and_then(Value::as_array)
                        .and_then(|grid| grid.get(2))
                        .and_then(Value::as_u64)
                        == Some(1)
                })
        });
    if common_z == 1 && all_native_single_z {
        "two_d_stack".to_string()
    } else {
        "three_d".to_string()
    }
}

/// Populate deterministic identities and planner-owned mode fields for plans
/// written before the multilayer contract became explicit.  The migration is
/// intentionally local to plan deserialization; current ProblemIR remains at
/// the same public IR version and does not rewrite authored intent.
fn migrate_legacy_multilayer_plan_value(value: &mut Value) -> Result<(), String> {
    let inferred_mode = infer_legacy_multilayer_resolved_mode(value);
    let legacy_layer_identity =
        value
            .get("layers")
            .and_then(Value::as_array)
            .is_some_and(|layers| {
                layers.iter().any(|layer| {
                    let object = layer.as_object();
                    object.is_none_or(|object| {
                        !object.contains_key("layer_id") || !object.contains_key("object_id")
                    })
                })
            });
    let legacy_summary_mode = value
        .get("planner_summary")
        .and_then(Value::as_object)
        .is_some_and(|summary| {
            !summary.contains_key("requested_mode") || !summary.contains_key("resolved_mode")
        });
    let legacy_top_level_mode = !matches!(
        value.get("mode").and_then(Value::as_str),
        Some("two_d_stack" | "three_d")
    );
    let legacy_certificate = legacy_layer_identity || legacy_summary_mode || legacy_top_level_mode;
    let legacy_membership = !legacy_certificate
        && value
            .get("layers")
            .and_then(Value::as_array)
            .is_some_and(|layers| {
                !layers.is_empty()
                    && layers.iter().all(|layer| {
                        layer.as_object().is_some_and(|object| {
                            !object.contains_key("native_region_mask")
                                && !object.contains_key("native_region_legend")
                        })
                    })
            });
    match value.get("mode").and_then(Value::as_str) {
        Some("two_d_stack" | "three_d") => {}
        Some("multilayer_convolution" | "auto") | None => {}
        Some(other) => {
            return Err(format!(
                "fdm multilayer mode '{other}' is not a recognized legacy alias"
            ));
        }
    }
    let object = value
        .as_object_mut()
        .ok_or_else(|| "FdmMultilayerPlanIR payload must be an object".to_string())?;
    if !matches!(
        object.get("mode").and_then(Value::as_str),
        Some("two_d_stack" | "three_d")
    ) {
        // Legacy plans used `multilayer_convolution` here as a strategy label.
        // The resolved mode is now planner-owned and must be the only runtime
        // authority, so normalize the legacy alias during read.
        object.insert("mode".to_string(), Value::String(inferred_mode.clone()));
    }
    if let Some(layers) = object.get_mut("layers").and_then(Value::as_array_mut) {
        for layer in layers {
            let Some(layer_object) = layer.as_object_mut() else {
                return Err("FdmMultilayerPlanIR.layers entries must be objects".to_string());
            };
            let magnet_name = layer_object
                .get("magnet_name")
                .and_then(Value::as_str)
                .ok_or_else(|| "legacy multilayer layer is missing magnet_name".to_string())?
                .to_string();
            layer_object
                .entry("layer_id")
                .or_insert_with(|| Value::String(format!("layer:{magnet_name}")));
            layer_object
                .entry("object_id")
                .or_insert_with(|| Value::String(magnet_name.to_string()));
        }
    }
    let summary = object
        .get_mut("planner_summary")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "FdmMultilayerPlanIR is missing planner_summary".to_string())?;
    summary
        .entry("requested_mode")
        .or_insert_with(|| Value::String("auto".to_string()));
    summary
        .entry("resolved_mode")
        .or_insert_with(|| Value::String(inferred_mode));

    if legacy_certificate || legacy_membership {
        // The old certificate fingerprint did not include layer/object IDs or
        // the resolved mode.  Rebind only its fingerprint to the canonical
        // post-migration token payload, preserving certificate metadata and
        // making old plans executable without accepting a stale topology hash.
        let certificate_value = object.get("grid_certificate").cloned();
        if let Some(certificate_value) = certificate_value {
            let certificate: crate::plan::FdmGridCertificateIR =
                serde_json::from_value(certificate_value)
                    .map_err(|error| format!("legacy multilayer certificate: {error}"))?;
            let layers_value = object
                .get("layers")
                .cloned()
                .ok_or_else(|| "legacy multilayer plan is missing layers".to_string())?;
            let layers: Vec<FdmLayerPlanIR> = serde_json::from_value(layers_value)
                .map_err(|error| format!("legacy multilayer layers: {error}"))?;
            let mode = object
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("three_d");
            let legacy_tokens = if legacy_certificate {
                fdm_multilayer_topology_tokens_legacy(&layers)
            } else {
                fdm_multilayer_topology_tokens_without_membership(mode, &layers)
            };
            certificate
                .validate_against_topology_tokens(None, &legacy_tokens)
                .map_err(|error| {
                    format!("legacy multilayer certificate fingerprint mismatch: {error}")
                })?;
            let tokens = fdm_multilayer_topology_tokens(mode, &layers);
            let rebound = crate::plan::FdmGridCertificateIR::new_with_topology_tokens(
                certificate.origin_m,
                certificate.counts,
                certificate.cell_m,
                certificate.active_cells,
                certificate.estimated_bytes,
                None,
                &tokens,
            )
            .map_err(|error| format!("legacy multilayer certificate rebind: {error}"))?;
            if let Some(certificate_object) = object
                .get_mut("grid_certificate")
                .and_then(Value::as_object_mut)
            {
                certificate_object.insert(
                    "grid_fingerprint".to_string(),
                    Value::String(rebound.grid_fingerprint),
                );
            }
        }
    }
    Ok(())
}

impl<'de> Deserialize<'de> for FdmMultilayerPlanIR {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let mut value = Value::deserialize(deserializer)?;
        migrate_legacy_multilayer_plan_value(&mut value).map_err(D::Error::custom)?;
        let wire = FdmMultilayerPlanWireIR::deserialize(value).map_err(D::Error::custom)?;
        let plan = Self {
            mode: wire.mode,
            common_cells: wire.common_cells,
            requested_common_cell_size: wire.requested_common_cell_size,
            grid_certificate: wire.grid_certificate,
            layers: wire.layers,
            frozen_spins: wire.frozen_spins,
            enable_exchange: wire.enable_exchange,
            enable_demag: wire.enable_demag,
            fft: wire.fft,
            external_field: wire.external_field,
            interfacial_dmi: wire.interfacial_dmi,
            dmi_interface_normal: wire.dmi_interface_normal,
            rotated_interfacial_dmi: wire.rotated_interfacial_dmi,
            bulk_dmi: wire.bulk_dmi,
            gyromagnetic_ratio: wire.gyromagnetic_ratio,
            precision: wire.precision,
            precision_policy: wire
                .precision_policy
                .unwrap_or_else(|| crate::execution::FdmPrecisionPolicyIR::resolve(wire.precision)),
            exchange_bc: wire.exchange_bc,
            periodicity: wire.periodicity,
            resolved_periodic_images: wire.resolved_periodic_images,
            integrator: wire.integrator,
            fixed_timestep: wire.fixed_timestep,
            field_refresh: wire.field_refresh,
            relaxation: wire.relaxation,
            elastodynamics: wire.elastodynamics,
            interlayer_couplings: wire.interlayer_couplings,
            exchange_bias_interfaces: wire.exchange_bias_interfaces,
            interfacial_anisotropies: wire.interfacial_anisotropies,
            mtj_transport: wire.mtj_transport,
            mtj_circuit: wire.mtj_circuit,
            tier2_spin_transport: wire.tier2_spin_transport,
            voronoi_realizations: wire.voronoi_realizations,
            temperature: wire.temperature,
            thermal_seed_config: wire.thermal_seed_config,
            planner_summary: wire.planner_summary,
        };
        plan.validate()
            .map_err(|errors| D::Error::custom(errors.join("; ")))?;
        Ok(plan)
    }
}

impl FdmMultilayerPlanIR {
    fn validate_requested_common_cell_size(&self, errors: &mut Vec<String>) {
        if let Some(cell_size) = self.requested_common_cell_size {
            for (axis, value) in ["x", "y", "z"].into_iter().zip(cell_size) {
                if !value.is_finite() || value <= 0.0 {
                    errors.push(format!(
                        "fdm multilayer requested common cell size on {axis} must be finite and positive"
                    ));
                }
            }
        }
    }

    /// Validate the resolved multilayer wire contract before a runner can use
    /// it.  Authored intent belongs to `planner_summary.requested_*`; runtime
    /// consumers must only observe the canonical resolved mode and transfer
    /// vocabulary here.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        self.validate_requested_common_cell_size(&mut errors);
        if let Err(error) = self.precision_policy.validate_for(self.precision) {
            errors.push(error);
        }
        if let Some(frozen) = self.frozen_spins.as_ref() {
            if let Err(error) = frozen.validate_intrinsic() {
                errors.push(error);
            }
            let native_cell_count = self
                .layers
                .iter()
                .map(|layer| {
                    layer
                        .native_grid
                        .iter()
                        .map(|value| *value as usize)
                        .product::<usize>()
                })
                .sum::<usize>();
            if frozen.frozen_mask.len() != native_cell_count {
                errors.push(format!(
                    "fdm multilayer Frozen Spins mask has {} entries, expected {native_cell_count} in native-layer order",
                    frozen.frozen_mask.len()
                ));
            }
        }
        if !matches!(self.mode.as_str(), "two_d_stack" | "three_d") {
            errors.push(format!(
                "fdm multilayer resolved mode '{}' is unsupported",
                self.mode
            ));
        }
        if !matches!(
            self.planner_summary.requested_mode.as_str(),
            "auto" | "two_d_stack" | "three_d"
        ) {
            errors.push(format!(
                "fdm multilayer requested mode '{}' is unsupported",
                self.planner_summary.requested_mode
            ));
        }
        if !matches!(
            self.planner_summary.resolved_mode.as_str(),
            "two_d_stack" | "three_d"
        ) {
            errors.push(format!(
                "fdm multilayer summary resolved mode '{}' is unsupported",
                self.planner_summary.resolved_mode
            ));
        }
        if self.planner_summary.resolved_mode != self.mode {
            errors.push(
                "fdm multilayer top-level mode must equal planner_summary.resolved_mode"
                    .to_string(),
            );
        }
        if self.planner_summary.requested_mode != "auto"
            && self.planner_summary.requested_mode != self.planner_summary.resolved_mode
        {
            errors.push(
                "fdm multilayer explicit requested_mode must equal planner_summary.resolved_mode"
                    .to_string(),
            );
        }
        if self.planner_summary.resolved_mode == "two_d_stack" {
            if self.common_cells[2] != 1 {
                errors.push("fdm multilayer two_d_stack requires common_cells[2] == 1".to_string());
            }
            for (index, layer) in self.layers.iter().enumerate() {
                if layer.native_grid[2] != 1 {
                    errors.push(format!(
                        "fdm multilayer two_d_stack layer[{index}] has native_grid[2]={}; an explicit moment_preserving transfer descriptor is required before 2-D reduction",
                        layer.native_grid[2]
                    ));
                }
            }
        }
        let mut layer_ids = BTreeSet::new();
        let mut object_ids = BTreeSet::new();
        for (index, layer) in self.layers.iter().enumerate() {
            let native_cell_count = match (layer.native_grid[0] as u64)
                .checked_mul(layer.native_grid[1] as u64)
                .and_then(|count| count.checked_mul(layer.native_grid[2] as u64))
            {
                Some(count) if count > 0 => count,
                _ => {
                    errors.push(format!(
                        "fdm multilayer layer[{index}] native_grid must have a positive, representable cell product"
                    ));
                    continue;
                }
            };
            let native_cell_count = match usize::try_from(native_cell_count) {
                Ok(count) => count,
                Err(_) => {
                    errors.push(format!(
                        "fdm multilayer layer[{index}] native_grid cell product is not addressable"
                    ));
                    continue;
                }
            };
            if layer.layer_id.trim().is_empty() {
                errors.push(format!(
                    "fdm multilayer layer[{index}] has an empty layer_id"
                ));
            }
            if layer.object_id.trim().is_empty() {
                errors.push(format!(
                    "fdm multilayer layer[{index}] has an empty object_id"
                ));
            }
            if !layer_ids.insert(layer.layer_id.clone()) {
                errors.push(format!(
                    "fdm multilayer layer[{index}] duplicates layer_id '{}'",
                    layer.layer_id
                ));
            }
            if !object_ids.insert(layer.object_id.clone()) {
                errors.push(format!(
                    "fdm multilayer layer[{index}] duplicates object_id '{}'",
                    layer.object_id
                ));
            }
            if !matches!(
                layer.transfer_kind.as_str(),
                "identity" | "push_pull" | "unsupported"
            ) {
                errors.push(format!(
                    "fdm multilayer layer[{index}] transfer_kind '{}' is unsupported",
                    layer.transfer_kind
                ));
            }
            if let Some(active_mask) = layer.native_active_mask.as_deref() {
                if active_mask.len() != native_cell_count {
                    errors.push(format!(
                        "fdm multilayer layer[{index}] native_active_mask length {} does not match native grid cell count {native_cell_count}",
                        active_mask.len()
                    ));
                }
            }
            if let Some(region_mask) = layer.native_region_mask.as_deref() {
                if region_mask.len() != native_cell_count {
                    errors.push(format!(
                        "fdm multilayer layer[{index}] native_region_mask length {} does not match native grid cell count {native_cell_count}",
                        region_mask.len()
                    ));
                }
            }

            let mut legend_ids = BTreeSet::new();
            if let Some(legend) = layer.native_region_legend.as_deref() {
                for entry in legend {
                    if entry.numeric_id == 0 || entry.numeric_id == u32::MAX {
                        errors.push(format!(
                            "fdm multilayer layer[{index}] native_region_legend numeric_id {} is reserved (0 = unnamed base region, u32::MAX = inactive)",
                            entry.numeric_id
                        ));
                    }
                    if !legend_ids.insert(entry.numeric_id) {
                        errors.push(format!(
                            "fdm multilayer layer[{index}] native_region_legend has duplicate numeric_id {}",
                            entry.numeric_id
                        ));
                    }
                    if entry.object_id.trim().is_empty() || entry.region_id.trim().is_empty() {
                        errors.push(format!(
                            "fdm multilayer layer[{index}] native_region_legend entry {} must include object_id and region_id",
                            entry.numeric_id
                        ));
                    }
                }
            }
            if let Some(region_mask) = layer.native_region_mask.as_deref() {
                for region_id in region_mask.iter().copied().filter(|id| *id != 0) {
                    if !legend_ids.contains(&region_id) {
                        errors.push(format!(
                            "fdm multilayer layer[{index}] native_region_mask numeric ID {region_id} has no legend entry"
                        ));
                    }
                }
                if let Some(active_mask) = layer.native_active_mask.as_deref() {
                    if active_mask.len() == region_mask.len()
                        && active_mask
                            .iter()
                            .zip(region_mask)
                            .any(|(active, region_id)| !active && *region_id != 0)
                    {
                        errors.push(format!(
                            "fdm multilayer layer[{index}] native_region_mask assigns a region to an inactive cell"
                        ));
                    }
                }
            } else if layer
                .native_region_legend
                .as_deref()
                .is_some_and(|legend| !legend.is_empty())
            {
                errors.push(format!(
                    "fdm multilayer layer[{index}] native_region_legend requires native_region_mask"
                ));
            }
        }
        if let Some(certificate) = self.grid_certificate.as_ref() {
            let tokens = fdm_multilayer_topology_tokens(&self.mode, &self.layers);
            if let Err(error) = certificate.validate_against_topology_tokens(None, &tokens) {
                errors.push(format!(
                    "fdm multilayer grid_certificate does not match resolved topology: {error}"
                ));
            }
        }
        for (idx, coupling) in self.interlayer_couplings.iter().enumerate() {
            if coupling.lower_layer_index as usize >= self.layers.len()
                || coupling.upper_layer_index as usize >= self.layers.len()
            {
                errors.push(format!(
                    "interlayer_couplings[{idx}] layer index out of bounds"
                ));
            }
            if coupling.lower_cell_ids.len() != coupling.upper_cell_ids.len()
                || coupling.lower_cell_ids.len() != coupling.face_areas_m2.len()
            {
                errors.push(format!(
                    "interlayer_couplings[{idx}] cell/area arrays must have equal length"
                ));
            }
            if coupling
                .face_areas_m2
                .iter()
                .any(|area| !area.is_finite() || *area <= 0.0)
            {
                errors.push(format!(
                    "interlayer_couplings[{idx}].face_areas_m2 must be finite and > 0"
                ));
            }
            if let Err(why) = crate::validate_iec_samples(
                &coupling.local_samples, coupling.spacer.as_ref(), coupling.face_areas_m2.len(), 1,
            ) {
                errors.push(format!("interlayer_couplings[{idx}] {why}"));
            }
            if !coupling.j1_j_per_m2.is_finite() || !coupling.j2_j_per_m2.is_finite() {
                errors.push(format!(
                    "interlayer_couplings[{idx}] J1/J2 must be finite"
                ));
            }
        }
        for (idx, eb) in self.exchange_bias_interfaces.iter().enumerate() {
            if eb.target_layer_index as usize >= self.layers.len() {
                errors.push(format!(
                    "exchange_bias_interfaces[{idx}].target_layer_index out of bounds"
                ));
            }
            if eb.target_cell_ids.len() != eb.face_areas_m2.len() {
                errors.push(format!(
                    "exchange_bias_interfaces[{idx}] target_cell_ids and face_areas_m2 lengths differ"
                ));
            }
            if eb
                .face_areas_m2
                .iter()
                .any(|area| !area.is_finite() || *area <= 0.0)
            {
                errors.push(format!(
                    "exchange_bias_interfaces[{idx}].face_areas_m2 must be finite and > 0"
                ));
            }
            if !eb.j_eb_j_per_m2.is_finite()
                || eb.j_eb_j_per_m2 < 0.0
                || !eb.k_rot_j_per_m2.is_finite()
                || eb.k_rot_j_per_m2 < 0.0
            {
                errors.push(format!(
                    "exchange_bias_interfaces[{idx}] J_eb and K_rot must be finite and >= 0"
                ));
            }
        }
        for (idx, ipma) in self.interfacial_anisotropies.iter().enumerate() {
            if ipma.target_layer_index as usize >= self.layers.len() {
                errors.push(format!(
                    "interfacial_anisotropies[{idx}].target_layer_index out of bounds"
                ));
            }
            if ipma.target_cell_ids.len() != ipma.face_areas_m2.len() {
                errors.push(format!(
                    "interfacial_anisotropies[{idx}] target_cell_ids and face_areas_m2 lengths differ"
                ));
            }
            if ipma
                .face_areas_m2
                .iter()
                .any(|area| !area.is_finite() || *area <= 0.0)
            {
                errors.push(format!(
                    "interfacial_anisotropies[{idx}].face_areas_m2 must be finite and > 0"
                ));
            }
            if !ipma.k_s_j_per_m2.is_finite() {
                errors.push(format!(
                    "interfacial_anisotropies[{idx}].k_s_j_per_m2 must be finite"
                ));
            }
        }
        if let Some(transport) = self.mtj_transport.as_ref() {
            if transport.charge_layers.is_empty() {
                errors.push("mtj_transport.charge_layers must not be empty".to_string());
            }
            if transport.tunnel_barriers.is_empty() {
                errors.push("mtj_transport.tunnel_barriers must not be empty".to_string());
            }
            if transport.bottom_terminal_layer_index as usize >= transport.charge_layers.len()
                || transport.top_terminal_layer_index as usize >= transport.charge_layers.len()
            {
                errors.push("mtj_transport terminal layer index out of bounds".to_string());
            }
            if transport.bottom_terminal_cells.is_empty() || transport.top_terminal_cells.is_empty()
            {
                errors.push("mtj_transport terminal cell sets must not be empty".to_string());
            }
            for (c_idx, cl) in transport.charge_layers.iter().enumerate() {
                if !cl.sigma_scalar_spm.is_finite() || cl.sigma_scalar_spm <= 0.0 {
                    errors.push(format!(
                        "mtj_transport.charge_layers[{c_idx}].sigma_scalar_spm must be finite and > 0"
                    ));
                }
                if let Some(mag_idx) = cl.magnetic_layer_index {
                    if mag_idx as usize >= self.layers.len() {
                        errors.push(format!(
                            "mtj_transport.charge_layers[{c_idx}].magnetic_layer_index out of bounds"
                        ));
                    }
                }
            }
            for (b_idx, tb) in transport.tunnel_barriers.iter().enumerate() {
                if tb.lower_charge_layer_index as usize >= transport.charge_layers.len()
                    || tb.upper_charge_layer_index as usize >= transport.charge_layers.len()
                    || tb.lower_mag_layer_index as usize >= self.layers.len()
                    || tb.upper_mag_layer_index as usize >= self.layers.len()
                {
                    errors.push(format!(
                        "mtj_transport.tunnel_barriers[{b_idx}] layer index out of bounds"
                    ));
                }
                if tb.lower_cell_ids.is_empty()
                    || tb.lower_cell_ids.len() != tb.upper_cell_ids.len()
                    || tb.lower_cell_ids.len() != tb.face_areas_m2.len()
                {
                    errors.push(format!(
                        "mtj_transport.tunnel_barriers[{b_idx}] face pair arrays must be non-empty and equal length"
                    ));
                }
                if !tb.g_p_s_per_m2.is_finite()
                    || tb.g_p_s_per_m2 <= 0.0
                    || !tb.g_ap_s_per_m2.is_finite()
                    || tb.g_ap_s_per_m2 <= 0.0
                    || tb.g_ap_s_per_m2 > tb.g_p_s_per_m2
                    || !tb.v_breakdown_v.is_finite()
                    || tb.v_breakdown_v <= 0.0
                {
                    errors.push(format!(
                        "mtj_transport.tunnel_barriers[{b_idx}] conductance or breakdown voltage is invalid"
                    ));
                }
            }
            for (v_idx, vcma) in transport.vcma_bindings.iter().enumerate() {
                if vcma.ipma_index as usize >= self.interfacial_anisotropies.len()
                    || vcma.tunnel_barrier_index as usize >= transport.tunnel_barriers.len()
                {
                    errors.push(format!(
                        "mtj_transport.vcma_bindings[{v_idx}] index out of bounds"
                    ));
                } else {
                    let expected_faces =
                        self.interfacial_anisotropies[vcma.ipma_index as usize]
                            .target_cell_ids
                            .len();
                    if vcma.ipma_to_barrier_face_map.len() != expected_faces {
                        errors.push(format!(
                            "mtj_transport.vcma_bindings[{v_idx}] face map length differs from target iPMA face count"
                        ));
                    }
                }
                if !vcma.vcma_xi_j_per_v_m.is_finite()
                    || !vcma.barrier_thickness_m.is_finite()
                    || vcma.barrier_thickness_m <= 0.0
                {
                    errors.push(format!(
                        "mtj_transport.vcma_bindings[{v_idx}] invalid vcma_xi or barrier_thickness_m"
                    ));
                }
            }
            if !transport.cg_rel_tol.is_finite()
                || transport.cg_rel_tol <= 0.0
                || !transport.flux_balance_tol.is_finite()
                || transport.flux_balance_tol <= 0.0
            {
                errors.push("mtj_transport tolerances must be finite and > 0".to_string());
            }
        }
        if let Some(circ) = self.mtj_circuit.as_ref() {
            let barrier_count = self
                .mtj_transport
                .as_ref()
                .map_or(0, |t| t.tunnel_barriers.len());
            if circ.tunnel_barrier_index as usize >= barrier_count {
                errors.push(
                    "mtj_circuit requires matching mtj_transport tunnel_barrier_index".to_string(),
                );
            }
            if !circ.z0_ohm.is_finite()
                || circ.z0_ohm <= 0.0
                || !circ.r_series_ohm.is_finite()
                || circ.r_series_ohm < 0.0
                || !circ.c_pad_f.is_finite()
                || circ.c_pad_f < 0.0
                || !circ.l_field_line_h.is_finite()
                || circ.l_field_line_h < 0.0
                || !circ.newton_tol_v.is_finite()
                || circ.newton_tol_v <= 0.0
            {
                errors.push("mtj_circuit has invalid scalar circuit parameters".to_string());
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// Coordinate interpolation on the common FEM mesh. Field order is independent.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FemGeometryOrderIR {
    Auto,
    Linear,
    Quadratic,
}

/// Per-run GPU projected-gradient BB direction policy. `Auto` retains intent.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FemGpuBbPreconditionerIR {
    Auto,
    None,
    ExchangeMass,
}

impl FemGpuBbPreconditionerIR {
    pub fn native_id(self) -> u32 {
        match self {
            Self::Auto => 0,
            Self::None => 1,
            Self::ExchangeMass => 2,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
            Self::ExchangeMass => "exchange_mass",
        }
    }
}

/// Basis, unit-vector constraints and mass used throughout magnetic P2.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FemP2FormulationIR {
    BernsteinLumped,
    LagrangeConsistent,
}

impl FemP2FormulationIR {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BernsteinLumped => "bernstein_lumped",
            Self::LagrangeConsistent => "lagrange_consistent",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FemHintsIR {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p2_formulation: Option<FemP2FormulationIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry_order: Option<FemGeometryOrderIR>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_bb_preconditioner: Option<FemGpuBbPreconditionerIR>,
    pub order: u32,
    pub hmax: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag_solver_policy: Option<FemLinearSolverPolicy>,
}

#[cfg(test)]
mod multilayer_contract_tests {
    use super::*;
    use crate::plan::FdmGridCertificateIR;

    #[test]
    fn formulation_is_opt_in_and_does_not_change_legacy_fem_hints() {
        let legacy = serde_json::json!({"order": 2, "hmax": 1e-8});
        let hints: FemHintsIR = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(hints.p2_formulation, None);
        assert_eq!(serde_json::to_value(hints).unwrap(), legacy);
        for value in ["lagrange_consistent", "bernstein_lumped"] {
            let input = serde_json::json!({"order": 2, "hmax": 1e-8, "p2_formulation": value});
            let hints: FemHintsIR = serde_json::from_value(input.clone()).unwrap();
            assert_eq!(hints.p2_formulation.unwrap().as_str(), value);
            assert_eq!(serde_json::to_value(hints).unwrap(), input);
        }
        let invalid = serde_json::json!({"order": 2, "hmax": 1e-8, "p2_formulation": "auto"});
        assert!(serde_json::from_value::<FemHintsIR>(invalid).is_err());
    }

    #[test]
    fn quadratic_geometry_does_not_change_corner_connectivity() {
        // Edge samples belong to MeshIR.quadratic_geometry, never to the native cell ABI.
        assert!(serde_json::from_str::<FemCellTypeIR>(r#""tet10""#).is_err());
        assert!(serde_json::from_str::<FemFacetTypeIR>(r#""tri6""#).is_err());
        assert_eq!(FemCellTypeIR::Tet4.arity(), 4);
        assert_eq!(FemFacetTypeIR::Tri3.arity(), 3);
    }

    #[test]
    fn geometry_order_survives_without_changing_the_solver_order() {
        for order in ["auto", "linear", "quadratic"] {
            let input = serde_json::json!({"order":2, "hmax":1e-8, "geometry_order":order});
            let decoded: FemHintsIR = serde_json::from_value(input.clone()).unwrap();
            assert_eq!(decoded.order, 2);
            assert_eq!(serde_json::to_value(decoded).unwrap(), input);
        }
        let legacy: FemHintsIR = serde_json::from_value(serde_json::json!({
            "order":1, "hmax":1e-8,
        })).unwrap();
        assert!(serde_json::to_value(legacy).unwrap().get("geometry_order").is_none());
        for invalid in [serde_json::json!(2), serde_json::json!("high")] {
            assert!(serde_json::from_value::<FemHintsIR>(serde_json::json!({
                "order":1, "hmax":1e-8, "geometry_order":invalid
            })).is_err());
        }
    }

    #[test]
    fn gpu_bb_policy_round_trip_and_native_ids_are_explicit() {
        for (name, native_id) in [("auto", 0), ("none", 1), ("exchange_mass", 2)] {
            let hints: FemHintsIR = serde_json::from_value(serde_json::json!({
                "order": 1, "hmax": 1e-9, "gpu_bb_preconditioner": name
            }))
            .unwrap();
            assert_eq!(hints.gpu_bb_preconditioner.unwrap().native_id(), native_id);
            assert_eq!(
                serde_json::to_value(hints).unwrap()["gpu_bb_preconditioner"],
                name
            );
        }
        let legacy: FemHintsIR =
            serde_json::from_value(serde_json::json!({"order": 1, "hmax": 1e-9})).unwrap();
        assert_eq!(legacy.gpu_bb_preconditioner, None);
        assert!(serde_json::to_value(legacy)
            .unwrap()
            .get("gpu_bb_preconditioner")
            .is_none());
        assert!(serde_json::from_value::<FemHintsIR>(serde_json::json!({
            "order": 1, "hmax": 1e-9, "gpu_bb_preconditioner": "vendor_magic"
        }))
        .is_err());
    }

    #[test]
    fn fdm_fft_legacy_demag_policy_defaults_backend_to_auto() {
        let hints: FdmDemagHintsIR = serde_json::from_value(serde_json::json!({
            "strategy": "auto",
            "mode": "auto"
        }))
        .expect("legacy FDM demag policy should remain compatible");

        assert_eq!(hints.fft_backend, "auto");
    }

    #[test]
    fn fdm_fft_demag_policy_round_trip_preserves_explicit_backend() {
        let hints: FdmDemagHintsIR = serde_json::from_value(serde_json::json!({
            "strategy": "single_grid",
            "mode": "three_d",
            "fft_backend": "fftw"
        }))
        .expect("known FFT backend request should deserialize");
        let encoded = serde_json::to_value(&hints).expect("FFT backend request should serialize");

        assert_eq!(encoded["fft_backend"], "fftw");
    }

    #[test]
    fn fdm_fft_demag_policy_rejects_unknown_backend() {
        let error = serde_json::from_value::<FdmDemagHintsIR>(serde_json::json!({
            "strategy": "auto",
            "mode": "auto",
            "fft_backend": "vendor_magic"
        }))
        .expect_err("unknown FFT backend must fail at the IR boundary");

        assert!(error.to_string().contains("fdm.demag.fft_backend"));
        assert!(error.to_string().contains("vendor_magic"));
    }

    fn legacy_plan_fixture() -> FdmMultilayerPlanIR {
        let layers = vec![FdmLayerPlanIR {
            rotated_interfacial_dmi: None,
            magnet_name: "free".to_string(),
            layer_id: "layer:free".to_string(),
            object_id: "free".to_string(),
            native_grid: [2, 1, 2],
            native_cell_size: [1.0, 1.0, 1.0],
            native_origin: [0.0, 0.0, 0.0],
            native_active_mask: None,
            native_region_mask: None,
            native_region_legend: None,
            initial_magnetization: vec![[1.0, 0.0, 0.0]; 4],
            material: FdmMaterialIR::default(),
            convolution_grid: [2, 1, 2],
            convolution_cell_size: [1.0, 1.0, 1.0],
            convolution_origin: [0.0, 0.0, 0.0],
            transfer_kind: "identity".to_string(),
        }];
        let legacy_tokens = fdm_multilayer_topology_tokens_legacy(&layers);
        let grid_certificate = FdmGridCertificateIR::new_with_topology_tokens(
            [0.0, 0.0, 0.0],
            [2, 1, 2],
            [1.0, 1.0, 1.0],
            4,
            128,
            None,
            &legacy_tokens,
        )
        .expect("legacy certificate");

        FdmMultilayerPlanIR {
            // Older plans used this field as a strategy-like label.  The
            // migration derives the resolved mode from the actual geometry.
            mode: "multilayer_convolution".to_string(),
            common_cells: [2, 1, 2],
            requested_common_cell_size: None,
            grid_certificate: Some(grid_certificate),
            layers,
            frozen_spins: None,
            enable_exchange: false,
            enable_demag: true,
            fft: None,
            external_field: None,
            interfacial_dmi: None,
            dmi_interface_normal: None,
            rotated_interfacial_dmi: None,
            bulk_dmi: None,
            gyromagnetic_ratio: 1.0,
            precision: ExecutionPrecision::Double,
            precision_policy: crate::FdmPrecisionPolicyIR::default(),
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            periodicity: None,
            resolved_periodic_images: None,
            integrator: IntegratorChoice::Heun,
            fixed_timestep: Some(1e-13),
            field_refresh: None,
            relaxation: None,
            elastodynamics: None,
            interlayer_couplings: Vec::new(),
            exchange_bias_interfaces: Vec::new(),
            interfacial_anisotropies: Vec::new(),
            mtj_transport: None,
            mtj_circuit: None,
            tier2_spin_transport: None,
            voronoi_realizations: Vec::new(),
            temperature: None,
            thermal_seed_config: None,
            planner_summary: FdmMultilayerSummaryIR {
                requested_strategy: "multilayer_convolution".to_string(),
                selected_strategy: "multilayer_convolution".to_string(),
                requested_mode: "auto".to_string(),
                resolved_mode: "three_d".to_string(),
                eligibility: "eligible".to_string(),
                estimated_pair_kernels: 1,
                estimated_unique_kernels: 1,
                estimated_kernel_bytes: 0,
                warnings: Vec::new(),
            },
        }
    }

    #[test]
    fn legacy_multilayer_plan_gets_stable_ids_and_resolved_mode() {
        let mut value = serde_json::to_value(legacy_plan_fixture()).expect("fixture serializes");
        let object = value.as_object_mut().expect("plan object");
        object
            .get_mut("layers")
            .and_then(Value::as_array_mut)
            .expect("layers")
            .iter_mut()
            .for_each(|layer| {
                let layer = layer.as_object_mut().expect("layer object");
                layer.remove("layer_id");
                layer.remove("object_id");
                layer.remove("native_region_mask");
                layer.remove("native_region_legend");
            });
        let summary = object
            .get_mut("planner_summary")
            .and_then(Value::as_object_mut)
            .expect("summary");
        summary.remove("requested_mode");
        summary.remove("resolved_mode");

        let decoded: FdmMultilayerPlanIR = serde_json::from_value(value).expect("legacy decodes");
        assert_eq!(decoded.mode, "three_d");
        assert_eq!(decoded.layers[0].layer_id, "layer:free");
        assert_eq!(decoded.layers[0].object_id, "free");
        assert_eq!(decoded.layers[0].native_region_mask, None);
        assert_eq!(decoded.layers[0].native_region_legend, None);
        assert_eq!(decoded.planner_summary.requested_mode, "auto");
        assert_eq!(decoded.planner_summary.resolved_mode, "three_d");
        let certificate = decoded.grid_certificate.as_ref().expect("certificate");
        let expected = FdmGridCertificateIR::new_with_topology_tokens(
            certificate.origin_m,
            certificate.counts,
            certificate.cell_m,
            certificate.active_cells,
            certificate.estimated_bytes,
            None,
            &fdm_multilayer_topology_tokens("three_d", &decoded.layers),
        )
        .expect("rebound certificate");
        assert_eq!(certificate.grid_fingerprint, expected.grid_fingerprint);
    }

    #[test]
    fn topology_identity_changes_with_resolved_mode() {
        let plan = legacy_plan_fixture();
        let two_d = fdm_multilayer_topology_tokens("two_d_stack", &plan.layers);
        let three_d = fdm_multilayer_topology_tokens("three_d", &plan.layers);
        assert_ne!(two_d, three_d);
    }

    #[test]
    fn topology_identity_changes_with_native_region_membership() {
        let plan = legacy_plan_fixture();
        let baseline = fdm_multilayer_topology_tokens("three_d", &plan.layers);
        let mut membership = plan.layers.clone();
        membership[0].native_region_mask = Some(vec![1, 0, 0, 0]);
        membership[0].native_region_legend = Some(vec![crate::plan::FdmRegionLegendEntryIR {
            numeric_id: 1,
            object_id: "free".to_string(),
            region_id: "free:core".to_string(),
            priority: 10,
        }]);

        assert_ne!(
            baseline,
            fdm_multilayer_topology_tokens("three_d", &membership)
        );
    }

    #[test]
    fn legacy_membership_absence_rebinds_a_pre_membership_fingerprint_without_changing_identity_or_mode(
    ) {
        let mut plan = legacy_plan_fixture();
        plan.mode = "three_d".to_string();
        plan.planner_summary.resolved_mode = "three_d".to_string();
        plan.planner_summary.requested_mode = "three_d".to_string();
        plan.layers[0].layer_id = "layer:authored-free".to_string();
        plan.layers[0].object_id = "object:authored-free".to_string();
        let legacy_tokens =
            fdm_multilayer_topology_tokens_without_membership("three_d", &plan.layers);
        plan.grid_certificate = Some(
            FdmGridCertificateIR::new_with_topology_tokens(
                [0.0, 0.0, 0.0],
                [2, 1, 2],
                [1.0, 1.0, 1.0],
                4,
                128,
                None,
                &legacy_tokens,
            )
            .expect("pre-membership certificate"),
        );
        let mut value = serde_json::to_value(plan).expect("plan serializes");
        for layer in value["layers"].as_array_mut().expect("layers") {
            let layer = layer.as_object_mut().expect("layer object");
            layer.remove("native_region_mask");
            layer.remove("native_region_legend");
        }

        let decoded: FdmMultilayerPlanIR =
            serde_json::from_value(value).expect("pre-membership payload migrates");
        let certificate = decoded.grid_certificate.expect("certificate");
        let expected = FdmGridCertificateIR::new_with_topology_tokens(
            certificate.origin_m,
            certificate.counts,
            certificate.cell_m,
            certificate.active_cells,
            certificate.estimated_bytes,
            None,
            &fdm_multilayer_topology_tokens("three_d", &decoded.layers),
        )
        .expect("current certificate");
        assert_eq!(certificate.grid_fingerprint, expected.grid_fingerprint);
        assert!(decoded.layers.iter().all(|layer| {
            layer.native_region_mask.is_none() && layer.native_region_legend.is_none()
        }));
        assert_eq!(decoded.mode, "three_d");
        assert_eq!(decoded.planner_summary.requested_mode, "three_d");
        assert_eq!(decoded.planner_summary.resolved_mode, "three_d");
        assert_eq!(decoded.layers[0].layer_id, "layer:authored-free");
        assert_eq!(decoded.layers[0].object_id, "object:authored-free");
    }

    #[test]
    fn plan_wire_rejects_membership_and_active_mask_contract_violations() {
        let cases = [
            (
                "region_mask_length",
                serde_json::json!({"native_region_mask": [0, 0, 0]}),
                "native_region_mask length",
            ),
            (
                "active_mask_length",
                serde_json::json!({"native_active_mask": [true, true, true]}),
                "native_active_mask length",
            ),
            (
                "unknown_region_id",
                serde_json::json!({
                    "native_region_mask": [1, 0, 0, 0],
                    "native_region_legend": [],
                }),
                "has no legend entry",
            ),
            (
                "duplicate_legend_id",
                serde_json::json!({
                    "native_region_mask": [1, 0, 0, 0],
                    "native_region_legend": [
                        {"numeric_id": 1, "object_id": "free", "region_id": "free:a", "priority": 0},
                        {"numeric_id": 1, "object_id": "free", "region_id": "free:b", "priority": 0},
                    ],
                }),
                "duplicate numeric_id",
            ),
            (
                "inactive_region_cell",
                serde_json::json!({
                    "native_active_mask": [false, true, true, true],
                    "native_region_mask": [1, 0, 0, 0],
                    "native_region_legend": [
                        {"numeric_id": 1, "object_id": "free", "region_id": "free:core", "priority": 0}
                    ],
                }),
                "assigns a region to an inactive cell",
            ),
        ];
        for (name, replacement, expected) in cases {
            let mut value =
                serde_json::to_value(legacy_plan_fixture()).expect("fixture serializes");
            value["mode"] = Value::String("three_d".to_string());
            value["planner_summary"]["resolved_mode"] = Value::String("three_d".to_string());
            value
                .as_object_mut()
                .expect("plan object")
                .remove("grid_certificate");
            let layer = value["layers"][0].as_object_mut().expect("layer object");
            for (key, value) in replacement.as_object().expect("replacement object") {
                layer.insert(key.clone(), value.clone());
            }
            let error = serde_json::from_value::<FdmMultilayerPlanIR>(value)
                .expect_err("{name} must fail closed");
            assert!(error.to_string().contains(expected), "{name}: {error}");
        }

        let mut value = serde_json::to_value(legacy_plan_fixture()).expect("fixture serializes");
        value["mode"] = Value::String("three_d".to_string());
        value["planner_summary"]["resolved_mode"] = Value::String("three_d".to_string());
        value
            .as_object_mut()
            .expect("plan object")
            .remove("grid_certificate");
        let layer = value["layers"][0].as_object_mut().expect("layer object");
        layer.remove("native_region_mask");
        layer.insert(
            "native_region_legend".to_string(),
            serde_json::json!([
                {"numeric_id": 1, "object_id": "free", "region_id": "free:core", "priority": 0}
            ]),
        );
        let error = serde_json::from_value::<FdmMultilayerPlanIR>(value)
            .expect_err("legend without a mask must fail closed");
        assert!(error
            .to_string()
            .contains("native_region_legend requires native_region_mask"));
    }

    #[test]
    fn plan_wire_rejects_current_payload_with_forged_topology_fingerprint() {
        let mut value = serde_json::to_value(legacy_plan_fixture()).expect("fixture serializes");
        value["mode"] = Value::String("three_d".to_string());
        value["planner_summary"]["resolved_mode"] = Value::String("three_d".to_string());
        value["grid_certificate"]["grid_fingerprint"] = Value::String("0".repeat(64));
        let error = serde_json::from_value::<FdmMultilayerPlanIR>(value)
            .expect_err("current payload fingerprint mismatch must fail closed");
        assert!(error.to_string().contains("fingerprint mismatch"));
    }

    #[test]
    fn plan_wire_rejects_unknown_transfer_kind() {
        let mut value = serde_json::to_value(legacy_plan_fixture()).expect("fixture serializes");
        value["mode"] = Value::String("three_d".to_string());
        value["planner_summary"]["resolved_mode"] = Value::String("three_d".to_string());
        value
            .as_object_mut()
            .expect("plan object")
            .remove("grid_certificate");
        value["layers"][0]["transfer_kind"] = Value::String("nearest".to_string());
        let error = serde_json::from_value::<FdmMultilayerPlanIR>(value)
            .expect_err("unknown transfer kind must fail closed");
        assert!(error.to_string().contains("transfer_kind"));
    }

    #[test]
    fn plan_wire_rejects_forged_two_d_thickness_without_explicit_average() {
        let mut value = serde_json::to_value(legacy_plan_fixture()).expect("fixture serializes");
        value["mode"] = Value::String("two_d_stack".to_string());
        value["common_cells"] = serde_json::json!([2, 1, 2]);
        value["planner_summary"]["requested_mode"] = Value::String("two_d_stack".to_string());
        value["planner_summary"]["resolved_mode"] = Value::String("two_d_stack".to_string());
        value
            .as_object_mut()
            .expect("plan object")
            .remove("grid_certificate");
        value["layers"][0]["native_grid"] = serde_json::json!([2, 1, 2]);
        let error = serde_json::from_value::<FdmMultilayerPlanIR>(value)
            .expect_err("forged two-dimensional thickness must fail closed");
        assert!(error.to_string().contains("moment_preserving"));
    }

    #[test]
    fn plan_wire_rejects_unknown_mode_instead_of_normalizing_it() {
        let mut value = serde_json::to_value(legacy_plan_fixture()).expect("fixture serializes");
        value["mode"] = Value::String("bogus".to_string());
        let error = serde_json::from_value::<FdmMultilayerPlanIR>(value)
            .expect_err("unknown mode must fail closed");
        assert!(error.to_string().contains("not a recognized legacy alias"));
    }
}

/// Per-domain element quality metrics, mirroring ``MeshQualityReport`` in Python.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MeshQualityIR {
    pub n_elements: u32,
    pub sicn_min: f64,
    pub sicn_max: f64,
    pub sicn_mean: f64,
    pub sicn_p5: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sicn_histogram: Vec<u32>,
    pub gamma_min: f64,
    pub gamma_mean: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gamma_histogram: Vec<u32>,
    pub volume_min: f64,
    pub volume_max: f64,
    pub volume_mean: f64,
    pub volume_std: f64,
    pub avg_quality: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum FemCellTypeIR {
    Tet4,
    Prism6,
    Pyramid5,
    Hex8,
}

impl FemCellTypeIR {
    pub const fn arity(self) -> usize {
        match self {
            Self::Tet4 => 4,
            Self::Prism6 => 6,
            Self::Pyramid5 => 5,
            Self::Hex8 => 8,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum FemFacetTypeIR {
    Tri3,
    Quad4,
}

impl FemFacetTypeIR {
    pub const fn arity(self) -> usize {
        match self {
            Self::Tri3 => 3,
            Self::Quad4 => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum FemFacetRoleIR {
    Exterior,
    MaterialInterface,
    PeriodicSeam,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum FemCellMeshPartIR {
    Magnetic,
    TransitionAir,
    FarAir,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FemConnectivityIR {
    pub types: Vec<FemCellTypeIR>,
    pub offsets: Vec<u32>,
    pub nodes: Vec<u32>,
    #[serde(default)]
    pub global_ordinals: Vec<u64>,
    #[serde(default)]
    pub mesh_parts: Vec<FemCellMeshPartIR>,
}

impl FemConnectivityIR {
    pub fn empty() -> Self {
        Self {
            types: Vec::new(),
            offsets: vec![0],
            nodes: Vec::new(),
            global_ordinals: Vec::new(),
            mesh_parts: Vec::new(),
        }
    }

    pub fn from_tet4(elements: Vec<[u32; 4]>) -> Self {
        let mut nodes = Vec::with_capacity(elements.len() * 4);
        for element in &elements {
            nodes.extend(element);
        }
        Self {
            types: vec![FemCellTypeIR::Tet4; elements.len()],
            offsets: (0..=elements.len())
                .map(|index| (index * 4) as u32)
                .collect(),
            nodes,
            global_ordinals: (0..elements.len() as u64).collect(),
            mesh_parts: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.types.len()
    }

    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }

    pub fn item_nodes(&self, ordinal: usize) -> Option<&[u32]> {
        let start = *self.offsets.get(ordinal)? as usize;
        let end = *self.offsets.get(ordinal + 1)? as usize;
        self.nodes.get(start..end)
    }

    pub fn iter(&self) -> impl Iterator<Item = FemCellView<'_>> {
        self.types
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(ordinal, cell_type)| {
                self.item_nodes(ordinal)
                    .zip(self.global_ordinals.get(ordinal))
                    .map(|(nodes, global_ordinal)| FemCellView {
                        ordinal,
                        global_ordinal: *global_ordinal,
                        cell_type,
                        nodes,
                    })
            })
    }

    pub fn require_tet4(&self) -> Result<Vec<[u32; 4]>, String> {
        let mut errors = Vec::new();
        validate_cell_connectivity(self, u32::MAX, &mut errors);
        if !errors.is_empty() {
            return Err(errors.join("; "));
        }
        let mut elements = Vec::with_capacity(self.types.len());
        for ordinal in 0..self.types.len() {
            let cell_type = self.types[ordinal];
            let global_ordinal = self.global_ordinals[ordinal];
            let nodes = self.item_nodes(ordinal).ok_or_else(|| {
                format!("mesh cell {ordinal} global ordinal {global_ordinal} has invalid CSR range")
            })?;
            if cell_type != FemCellTypeIR::Tet4 || nodes.len() != 4 {
                return Err(format!(
                    "tet4 topology required, but cell {global_ordinal} is {cell_type:?}"
                ));
            }
            elements.push([nodes[0], nodes[1], nodes[2], nodes[3]]);
        }
        Ok(elements)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FemCellView<'a> {
    pub ordinal: usize,
    pub global_ordinal: u64,
    pub cell_type: FemCellTypeIR,
    pub nodes: &'a [u32],
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FemFacetConnectivityIR {
    pub types: Vec<FemFacetTypeIR>,
    pub roles: Vec<FemFacetRoleIR>,
    pub offsets: Vec<u32>,
    pub nodes: Vec<u32>,
    #[serde(default)]
    pub global_ordinals: Vec<u64>,
}

impl FemFacetConnectivityIR {
    pub fn empty() -> Self {
        Self {
            types: Vec::new(),
            roles: Vec::new(),
            offsets: vec![0],
            nodes: Vec::new(),
            global_ordinals: Vec::new(),
        }
    }

    pub fn from_tri3(boundary_faces: Vec<[u32; 3]>) -> Self {
        let mut nodes = Vec::with_capacity(boundary_faces.len() * 3);
        for face in &boundary_faces {
            nodes.extend(face);
        }
        Self {
            types: vec![FemFacetTypeIR::Tri3; boundary_faces.len()],
            roles: vec![FemFacetRoleIR::Exterior; boundary_faces.len()],
            offsets: (0..=boundary_faces.len())
                .map(|index| (index * 3) as u32)
                .collect(),
            nodes,
            global_ordinals: (0..boundary_faces.len() as u64).collect(),
        }
    }

    pub fn len(&self) -> usize {
        self.types.len()
    }

    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }

    pub fn item_nodes(&self, ordinal: usize) -> Option<&[u32]> {
        let start = *self.offsets.get(ordinal)? as usize;
        let end = *self.offsets.get(ordinal + 1)? as usize;
        self.nodes.get(start..end)
    }

    pub fn iter(&self) -> impl Iterator<Item = FemFacetView<'_>> {
        self.types
            .iter()
            .copied()
            .zip(self.roles.iter().copied())
            .enumerate()
            .filter_map(|(ordinal, (facet_type, role))| {
                self.item_nodes(ordinal)
                    .zip(self.global_ordinals.get(ordinal))
                    .map(|(nodes, global_ordinal)| FemFacetView {
                        ordinal,
                        global_ordinal: *global_ordinal,
                        facet_type,
                        role,
                        nodes,
                    })
            })
    }

    pub fn require_tri3(&self) -> Result<Vec<[u32; 3]>, String> {
        let mut errors = Vec::new();
        validate_facet_connectivity(self, u32::MAX, &mut errors);
        if !errors.is_empty() {
            return Err(errors.join("; "));
        }
        let mut faces = Vec::with_capacity(self.types.len());
        for ordinal in 0..self.types.len() {
            let facet_type = self.types[ordinal];
            let global_ordinal = self.global_ordinals[ordinal];
            let nodes = self.item_nodes(ordinal).ok_or_else(|| {
                format!(
                    "mesh facet {ordinal} global ordinal {global_ordinal} has invalid CSR range"
                )
            })?;
            if facet_type != FemFacetTypeIR::Tri3 || nodes.len() != 3 {
                return Err(format!(
                    "tri3 topology required, but facet {global_ordinal} is {facet_type:?}"
                ));
            }
            faces.push([nodes[0], nodes[1], nodes[2]]);
        }
        Ok(faces)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FemFacetView<'a> {
    pub ordinal: usize,
    pub global_ordinal: u64,
    pub facet_type: FemFacetTypeIR,
    pub role: FemFacetRoleIR,
    pub nodes: &'a [u32],
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MeshIR {
    pub mesh_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quadratic_geometry: Option<QuadraticGeometryIR>,
    pub nodes: Vec<[f64; 3]>,
    pub cells: FemConnectivityIR,
    pub element_markers: Vec<u32>,
    pub facets: FemFacetConnectivityIR,
    pub boundary_markers: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub periodic_boundary_pairs: Vec<MeshPeriodicBoundaryPairIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub periodic_node_pairs: Vec<MeshPeriodicNodePairIR>,
    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        serialize_with = "serialize_ordered_mesh_quality"
    )]
    pub per_domain_quality: HashMap<u32, MeshQualityIR>,
}

/// Empty mesh scaffold used by programmatic plan builders before a concrete
/// topology is installed.  It is intentionally not a valid executable mesh;
/// runtime validators still require non-empty, positively oriented cells.
impl Default for MeshIR {
    fn default() -> Self {
        Self {
            mesh_name: String::new(),
            quadratic_geometry: None,
            nodes: Vec::new(),
            cells: FemConnectivityIR::empty(),
            element_markers: Vec::new(),
            facets: FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: HashMap::new(),
        }
    }
}

// Mesh bytes are used by sampling topology digests. HashMap iteration order
// must not change the identity when the same accepted mesh is read again.
fn serialize_ordered_mesh_quality<S>(
    values: &HashMap<u32, MeshQualityIR>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    values.iter().collect::<BTreeMap<_, _>>().serialize(serializer)
}

fn deserialize_canonical_u32_keyed_mesh_quality<'de, D>(
    deserializer: D,
) -> Result<HashMap<u32, MeshQualityIR>, D::Error>
where
    D: Deserializer<'de>,
{
    struct NumericKeyedMeshQualityVisitor;

    impl<'de> Visitor<'de> for NumericKeyedMeshQualityVisitor {
        type Value = HashMap<u32, MeshQualityIR>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("an object with canonical unsigned-integer string keys")
        }

        fn visit_map<M>(self, mut access: M) -> Result<Self::Value, M::Error>
        where
            M: MapAccess<'de>,
        {
            let mut values = HashMap::new();
            while let Some((key, value)) = access.next_entry::<String, MeshQualityIR>()? {
                let numeric_key = key.parse::<u32>().map_err(|_| {
                    M::Error::custom(format!(
                        "per_domain_quality key '{key}' is not a valid u32"
                    ))
                })?;
                if key != numeric_key.to_string() {
                    return Err(M::Error::custom(format!(
                        "per_domain_quality key '{key}' is not a canonical u32"
                    )));
                }
                if values.insert(numeric_key, value).is_some() {
                    return Err(M::Error::custom(format!(
                        "duplicate per_domain_quality numeric key '{key}'"
                    )));
                }
            }
            Ok(values)
        }
    }

    deserializer.deserialize_map(NumericKeyedMeshQualityVisitor)
}

#[derive(Deserialize)]
struct MeshIRWire {
    mesh_name: String,
    #[serde(default)]
    quadratic_geometry: Option<QuadraticGeometryIR>,
    nodes: Vec<[f64; 3]>,
    #[serde(default)]
    cells: Option<FemConnectivityIR>,
    #[serde(default)]
    facets: Option<FemFacetConnectivityIR>,
    #[serde(default)]
    elements: Option<Vec<[u32; 4]>>,
    #[serde(default)]
    boundary_faces: Option<Vec<[u32; 3]>>,
    element_markers: Vec<u32>,
    boundary_markers: Vec<u32>,
    #[serde(default)]
    periodic_boundary_pairs: Vec<MeshPeriodicBoundaryPairIR>,
    #[serde(default)]
    periodic_node_pairs: Vec<MeshPeriodicNodePairIR>,
    #[serde(
        default,
        deserialize_with = "deserialize_canonical_u32_keyed_mesh_quality"
    )]
    per_domain_quality: HashMap<u32, MeshQualityIR>,
}

impl<'de> Deserialize<'de> for MeshIR {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = MeshIRWire::deserialize(deserializer)?;
        let has_v2 = wire.cells.is_some() || wire.facets.is_some();
        let has_legacy = wire.elements.is_some() || wire.boundary_faces.is_some();
        if has_v2 && has_legacy {
            return Err(D::Error::custom(
                "mesh payload contains both legacy and v2 topology",
            ));
        }
        let (mut cells, mut facets) =
            if has_v2 {
                (
                    wire.cells
                        .ok_or_else(|| D::Error::custom("v2 mesh topology requires cells"))?,
                    wire.facets
                        .ok_or_else(|| D::Error::custom("v2 mesh topology requires facets"))?,
                )
            } else if has_legacy {
                (
                    FemConnectivityIR::from_tet4(wire.elements.ok_or_else(|| {
                        D::Error::custom("legacy mesh topology requires elements")
                    })?),
                    FemFacetConnectivityIR::from_tri3(wire.boundary_faces.ok_or_else(|| {
                        D::Error::custom("legacy mesh topology requires boundary_faces")
                    })?),
                )
            } else {
                return Err(D::Error::custom(
                    "mesh payload must provide either v2 or legacy topology",
                ));
            };
        // Pre-v2.1 serialized meshes did not carry immutable source ordinals.
        // Normalize them only at this explicit compatibility boundary; every
        // newly serialized canonical mesh writes the fields.
        if cells.global_ordinals.is_empty() && !cells.types.is_empty() {
            cells.global_ordinals = (0..cells.types.len() as u64).collect();
        }
        if facets.global_ordinals.is_empty() && !facets.types.is_empty() {
            facets.global_ordinals = (0..facets.types.len() as u64).collect();
        }
        let mesh = Self {
            mesh_name: wire.mesh_name,
            quadratic_geometry: wire.quadratic_geometry,
            nodes: wire.nodes,
            cells,
            element_markers: wire.element_markers,
            facets,
            boundary_markers: wire.boundary_markers,
            periodic_boundary_pairs: wire.periodic_boundary_pairs,
            periodic_node_pairs: wire.periodic_node_pairs,
            per_domain_quality: wire.per_domain_quality,
        };
        // Linear payloads retain the historical read path. A malformed curved
        // carrier must never reach a cache as an apparently valid linear mesh.
        if mesh.quadratic_geometry.is_some() {
            mesh.validate()
                .map_err(|errors| D::Error::custom(errors.join("; ")))?;
        }
        Ok(mesh)
    }
}

impl MeshIR {
    #[allow(clippy::too_many_arguments)]
    pub fn from_legacy_tet4(
        mesh_name: String,
        nodes: Vec<[f64; 3]>,
        elements: Vec<[u32; 4]>,
        element_markers: Vec<u32>,
        boundary_faces: Vec<[u32; 3]>,
        boundary_markers: Vec<u32>,
        periodic_boundary_pairs: Vec<MeshPeriodicBoundaryPairIR>,
        periodic_node_pairs: Vec<MeshPeriodicNodePairIR>,
        per_domain_quality: HashMap<u32, MeshQualityIR>,
    ) -> Self {
        Self {
            mesh_name,
            quadratic_geometry: None,
            nodes,
            cells: FemConnectivityIR::from_tet4(elements),
            element_markers,
            facets: FemFacetConnectivityIR::from_tri3(boundary_faces),
            boundary_markers,
            periodic_boundary_pairs,
            periodic_node_pairs,
            per_domain_quality,
        }
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    pub fn facet_count(&self) -> usize {
        self.facets.len()
    }

    pub fn require_tet4_elements(&self) -> Result<Vec<[u32; 4]>, String> {
        if self.element_markers.len() != self.cells.len() {
            return Err("mesh.element_markers length must match mesh.cells.types length".into());
        }
        self.cells.require_tet4()
    }

    /// Tet4 local edge order shared by the MFEM map and Bernstein coefficients.
    pub const TET4_EDGE_VERTICES: [(usize, usize); 6] =
        [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];

    /// Scalar dimension of unconstrained H1(P2) on a tetrahedral mesh.
    /// Numbering is owned by MFEM. This independent count also includes air.
    pub fn p2_tet4_dof_count(&self) -> Result<usize, String> {
        if self.nodes.is_empty() || self.cell_count() == 0
            || !self.periodic_boundary_pairs.is_empty() || !self.periodic_node_pairs.is_empty()
        {
            return Err("P2 requires a nonempty, nonperiodic Tet4 mesh".into());
        }
        let mut edges = std::collections::HashSet::new();
        for tet in self.require_tet4_elements()? {
            for (i, j) in Self::TET4_EDGE_VERTICES {
                let (a, b) = (tet[i].min(tet[j]), tet[i].max(tet[j]));
                if a == b || b as usize >= self.nodes.len() {
                    return Err("P2 requires distinct, in-range Tet4 vertices".into());
                }
                edges.insert([a, b]);
            }
        }
        self.nodes.len().checked_add(edges.len())
            .filter(|&n| u32::try_from(n).is_ok())
            .ok_or_else(|| "P2 scalar DOF count exceeds the MFEM map index range".into())
    }

    pub fn require_tri3_boundary_faces(&self) -> Result<Vec<[u32; 3]>, String> {
        if self.boundary_markers.len() != self.facets.len() {
            return Err("mesh.boundary_markers length must match mesh.facets.types length".into());
        }
        self.facets.require_tri3()
    }

    pub fn set_tet4_cells(&mut self, elements: Vec<[u32; 4]>) {
        self.cells = FemConnectivityIR::from_tet4(elements);
    }

    pub fn push_tet4_cell(&mut self, element: [u32; 4]) -> Result<(), String> {
        let mut elements = self.require_tet4_elements()?;
        elements.push(element);
        self.set_tet4_cells(elements);
        Ok(())
    }

    pub fn set_tri3_facets(&mut self, faces: Vec<[u32; 3]>) {
        self.facets = FemFacetConnectivityIR::from_tri3(faces);
    }

    pub fn push_tri3_facet(&mut self, face: [u32; 3]) -> Result<(), String> {
        let mut faces = self.require_tri3_boundary_faces()?;
        faces.push(face);
        self.set_tri3_facets(faces);
        Ok(())
    }

    pub fn extend_tri3_facets(
        &mut self,
        faces: impl IntoIterator<Item = [u32; 3]>,
    ) -> Result<(), String> {
        let mut existing = self.require_tri3_boundary_faces()?;
        existing.extend(faces);
        self.set_tri3_facets(existing);
        Ok(())
    }
}

/// Production v6 evidence for a mirrored FEM periodic mesh.
///
/// Pair lists are only input evidence; this certificate records the checked
/// face/node bijections and the closed equivalence-class identity consumed by
/// planner/runtime layers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PeriodicMeshCertificateV6IR {
    pub schema_version: String,
    pub certificate_status: String,
    pub topology_fingerprint: String,
    pub axis_pairs: Vec<PeriodicAxisCertificateV6IR>,
    pub magnetic_class_count: u64,
    pub magnetic_pair_count: u64,
    pub scalar_class_count: u64,
    pub scalar_pair_count: u64,
    pub magnetic_equivalence_classes_sha256: String,
    pub scalar_equivalence_classes_sha256: String,
    pub translation_residual_max_m: f64,
    pub orientation_residual_max: f64,
    pub normal_mismatch_max: f64,
    pub boundary_topology_match: bool,
    pub fe_order_match: bool,
    pub material_region_match: bool,
    pub corner_edge_cycle_unique: bool,
    /// Number of audited two-axis seam node classes.
    #[serde(default)]
    pub edge_class_count: u64,
    /// Number of audited three-or-more-axis seam node classes.
    #[serde(default)]
    pub corner_class_count: u64,
    /// Largest translation residual observed while checking commuting paths.
    #[serde(default)]
    pub max_commutation_residual_m: f64,
    pub m0_seam_mismatch_max: f64,
    pub h_demag0_seam_mismatch_max: f64,
    /// Stable identity of the marker/region assignment consumed by the seam.
    #[serde(default)]
    pub marker_map_fingerprint: String,
    /// Stable identity of realized FEM material coefficient payloads.
    #[serde(default)]
    pub material_realization_fingerprint: String,
    /// Number of non-trivial region/material equivalence classes.
    #[serde(default)]
    pub region_class_count: u64,
    /// Maximum normalized residual across paired realized coefficient values.
    #[serde(default)]
    pub max_material_residual: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PeriodicAxisCertificateV6IR {
    pub pair_id: String,
    pub axis: Option<String>,
    pub node_pair_count: u64,
    pub face_pair_count: u64,
    #[serde(default)]
    pub face_pairs: Vec<PeriodicFacePairCertificateV6IR>,
    pub translation_residual_max_m: f64,
    pub orientation_residual_max: f64,
    pub normal_mismatch_max: f64,
    pub boundary_topology_match: bool,
    pub material_region_match: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PeriodicFacePairCertificateV6IR {
    pub face_a: u64,
    pub face_b: u64,
    pub vertex_pairs: Vec<[u32; 2]>,
    pub translation_residual_max_m: f64,
    pub area_residual_m2: f64,
    pub normal_dot: f64,
    pub source_marker: u32,
    pub destination_marker: u32,
    pub source_element_markers: Vec<u32>,
    pub destination_element_markers: Vec<u32>,
}

fn sorted_face(face: [u32; 3]) -> [u32; 3] {
    let mut sorted = face;
    sorted.sort_unstable();
    sorted
}

pub const FEM_MESH_TOPOLOGY_FINGERPRINT_V2_DOMAIN: &[u8] =
    b"fullmag:fem-mesh-topology-fingerprint:v2";
pub const FEM_MESH_TOPOLOGY_FINGERPRINT_V3_DOMAIN: &[u8] =
    b"fullmag:fem-mesh-topology-fingerprint:v3";

/// Compatibility entry point for linear meshes. Use the MeshIR methods for solver data.
pub fn fem_mesh_topology_fingerprint_v2(
    nodes: &[[f64; 3]],
    cells: &FemConnectivityIR,
    element_markers: &[u32],
    facets: &FemFacetConnectivityIR,
    boundary_markers: &[u32],
    periodic_boundary_pairs: &[MeshPeriodicBoundaryPairIR],
    periodic_node_pairs: &[MeshPeriodicNodePairIR],
) -> String {
    fem_mesh_topology_fingerprint_v2_with_geometry(
        nodes,
        cells,
        element_markers,
        facets,
        boundary_markers,
        periodic_boundary_pairs,
        periodic_node_pairs,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn fem_mesh_topology_fingerprint_v2_with_geometry(
    nodes: &[[f64; 3]],
    cells: &FemConnectivityIR,
    element_markers: &[u32],
    facets: &FemFacetConnectivityIR,
    boundary_markers: &[u32],
    periodic_boundary_pairs: &[MeshPeriodicBoundaryPairIR],
    periodic_node_pairs: &[MeshPeriodicNodePairIR],
    quadratic_geometry: Option<&QuadraticGeometryIR>,
) -> String {
    #[derive(Serialize)]
    struct CanonicalCells<'a> {
        types: &'a [FemCellTypeIR],
        offsets: &'a [u32],
        nodes: &'a [u32],
        global_ordinals: &'a [u64],
        mesh_parts: &'a [FemCellMeshPartIR],
    }
    #[derive(Serialize)]
    struct CanonicalFacets<'a> {
        types: &'a [FemFacetTypeIR],
        roles: &'a [FemFacetRoleIR],
        offsets: &'a [u32],
        nodes: &'a [u32],
        global_ordinals: &'a [u64],
    }
    #[derive(Serialize)]
    struct CanonicalTopology<'a> {
        nodes: &'a [[f64; 3]],
        cells: CanonicalCells<'a>,
        element_markers: &'a [u32],
        facets: CanonicalFacets<'a>,
        boundary_markers: &'a [u32],
        periodic_boundary_pairs: &'a [MeshPeriodicBoundaryPairIR],
        periodic_node_pairs: &'a [MeshPeriodicNodePairIR],
    }
    let payload = CanonicalTopology {
        nodes,
        cells: CanonicalCells {
            types: &cells.types,
            offsets: &cells.offsets,
            nodes: &cells.nodes,
            global_ordinals: &cells.global_ordinals,
            mesh_parts: &cells.mesh_parts,
        },
        element_markers,
        facets: CanonicalFacets {
            types: &facets.types,
            roles: &facets.roles,
            offsets: &facets.offsets,
            nodes: &facets.nodes,
            global_ordinals: &facets.global_ordinals,
        },
        boundary_markers,
        periodic_boundary_pairs,
        periodic_node_pairs,
    };
    let encoded = serde_json::to_vec(&payload).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(FEM_MESH_TOPOLOGY_FINGERPRINT_V2_DOMAIN);
    hasher.update(encoded);
    finish_topology_digest(hasher, quadratic_geometry)
}

fn finish_topology_digest(hasher: Sha256, geometry: Option<&QuadraticGeometryIR>) -> String {
    let linear = hasher.finalize();
    let digest = match geometry {
        Some(geometry) => geometry.topology_digest(linear),
        None => linear,
    };
    format!("sha256:{digest:x}")
}

struct FemMeshTopologyFingerprintV3Writer {
    hasher: Sha256,
}

impl FemMeshTopologyFingerprintV3Writer {
    fn new() -> Self {
        let mut hasher = Sha256::new();
        hasher.update(FEM_MESH_TOPOLOGY_FINGERPRINT_V3_DOMAIN);
        Self { hasher }
    }

    fn u8(&mut self, value: u8) {
        self.hasher.update([value]);
    }

    fn u32(&mut self, value: u32) {
        self.hasher.update(value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.hasher.update(value.to_le_bytes());
    }

    fn f64(&mut self, value: f64) -> Result<(), String> {
        if !value.is_finite() {
            return Err("topology fingerprint v3 requires finite f64 values".to_string());
        }
        self.u64(value.to_bits());
        Ok(())
    }

    fn string(&mut self, value: &str) {
        self.u64(value.len() as u64);
        self.hasher.update(value.as_bytes());
    }

    fn option<T>(
        &mut self,
        value: Option<&T>,
        write: impl FnOnce(&mut Self, &T) -> Result<(), String>,
    ) -> Result<(), String> {
        match value {
            None => self.u8(0),
            Some(value) => {
                self.u8(1);
                write(self, value)?;
            }
        }
        Ok(())
    }
}

/// Compatibility entry point for linear meshes. Use the MeshIR methods for solver data.
pub fn fem_mesh_topology_fingerprint_v3(
    nodes: &[[f64; 3]],
    cells: &FemConnectivityIR,
    element_markers: &[u32],
    facets: &FemFacetConnectivityIR,
    boundary_markers: &[u32],
    periodic_boundary_pairs: &[MeshPeriodicBoundaryPairIR],
    periodic_node_pairs: &[MeshPeriodicNodePairIR],
) -> Result<String, String> {
    fem_mesh_topology_fingerprint_v3_with_geometry(
        nodes,
        cells,
        element_markers,
        facets,
        boundary_markers,
        periodic_boundary_pairs,
        periodic_node_pairs,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn fem_mesh_topology_fingerprint_v3_with_geometry(
    nodes: &[[f64; 3]],
    cells: &FemConnectivityIR,
    element_markers: &[u32],
    facets: &FemFacetConnectivityIR,
    boundary_markers: &[u32],
    periodic_boundary_pairs: &[MeshPeriodicBoundaryPairIR],
    periodic_node_pairs: &[MeshPeriodicNodePairIR],
    quadratic_geometry: Option<&QuadraticGeometryIR>,
) -> Result<String, String> {
    let mut writer = FemMeshTopologyFingerprintV3Writer::new();
    writer.u64(nodes.len() as u64);
    for node in nodes {
        for coordinate in node {
            writer.f64(*coordinate)?;
        }
    }
    writer.u64(cells.types.len() as u64);
    for cell_type in &cells.types {
        writer.u8(match cell_type {
            FemCellTypeIR::Tet4 => 1,
            FemCellTypeIR::Prism6 => 2,
            FemCellTypeIR::Pyramid5 => 3,
            FemCellTypeIR::Hex8 => 4,
        });
    }
    writer.u64(cells.offsets.len() as u64);
    for value in &cells.offsets {
        writer.u32(*value);
    }
    writer.u64(cells.nodes.len() as u64);
    for value in &cells.nodes {
        writer.u32(*value);
    }
    writer.u64(cells.global_ordinals.len() as u64);
    for value in &cells.global_ordinals {
        writer.u64(*value);
    }
    writer.u64(cells.mesh_parts.len() as u64);
    for part in &cells.mesh_parts {
        writer.u8(match part {
            FemCellMeshPartIR::Magnetic => 1,
            FemCellMeshPartIR::TransitionAir => 2,
            FemCellMeshPartIR::FarAir => 3,
        });
    }
    writer.u64(element_markers.len() as u64);
    for value in element_markers {
        writer.u32(*value);
    }
    writer.u64(facets.types.len() as u64);
    for facet_type in &facets.types {
        writer.u8(match facet_type {
            FemFacetTypeIR::Tri3 => 1,
            FemFacetTypeIR::Quad4 => 2,
        });
    }
    writer.u64(facets.roles.len() as u64);
    for role in &facets.roles {
        writer.u8(match role {
            FemFacetRoleIR::Exterior => 1,
            FemFacetRoleIR::MaterialInterface => 2,
            FemFacetRoleIR::PeriodicSeam => 3,
        });
    }
    writer.u64(facets.offsets.len() as u64);
    for value in &facets.offsets {
        writer.u32(*value);
    }
    writer.u64(facets.nodes.len() as u64);
    for value in &facets.nodes {
        writer.u32(*value);
    }
    writer.u64(facets.global_ordinals.len() as u64);
    for value in &facets.global_ordinals {
        writer.u64(*value);
    }
    writer.u64(boundary_markers.len() as u64);
    for value in boundary_markers {
        writer.u32(*value);
    }
    writer.u64(periodic_boundary_pairs.len() as u64);
    for pair in periodic_boundary_pairs {
        writer.string(&pair.pair_id);
        writer.option(pair.source_marker.as_ref(), |writer, value| {
            writer.string(value);
            Ok(())
        })?;
        writer.option(pair.destination_marker.as_ref(), |writer, value| {
            writer.string(value);
            Ok(())
        })?;
        writer.u32(pair.marker_a);
        writer.u32(pair.marker_b);
        writer.option(pair.translation.as_ref(), |writer, values| {
            for value in values {
                writer.f64(*value)?;
            }
            Ok(())
        })?;
        writer.option(pair.tolerance.as_ref(), |writer, value| writer.f64(*value))?;
        writer.option(pair.axis_hint.as_ref(), |writer, value| {
            writer.string(value);
            Ok(())
        })?;
        writer.option(pair.orientation.as_ref(), |writer, value| {
            writer.string(value);
            Ok(())
        })?;
        writer.option(pair.pairing_policy.as_ref(), |writer, value| {
            writer.string(value);
            Ok(())
        })?;
    }
    writer.u64(periodic_node_pairs.len() as u64);
    for pair in periodic_node_pairs {
        writer.string(&pair.pair_id);
        writer.u32(pair.node_a);
        writer.u32(pair.node_b);
    }
    if quadratic_geometry.is_some_and(|geometry| {
        geometry.points_m.iter().flatten().any(|value| !value.is_finite())
    }) {
        return Err("topology fingerprint v3 requires finite quadratic_geometry points_m".into());
    }
    Ok(finish_topology_digest(writer.hasher, quadratic_geometry))
}

fn mesh_topology_fingerprint(mesh: &MeshIR) -> String {
    fem_mesh_topology_fingerprint_v2_with_geometry(
        &mesh.nodes,
        &mesh.cells,
        &mesh.element_markers,
        &mesh.facets,
        &mesh.boundary_markers,
        &mesh.periodic_boundary_pairs,
        &mesh.periodic_node_pairs,
        mesh.quadratic_geometry.as_ref(),
    )
}

fn mesh_face_element_markers(mesh: &MeshIR) -> BTreeMap<[u32; 3], BTreeSet<u32>> {
    let mut result = BTreeMap::new();
    let Ok(elements) = mesh.require_tet4_elements() else {
        return result;
    };
    for (index, element) in elements.iter().enumerate() {
        let marker = mesh.element_markers.get(index).copied().unwrap_or(0);
        for face in [
            [element[0], element[1], element[2]],
            [element[0], element[1], element[3]],
            [element[0], element[2], element[3]],
            [element[1], element[2], element[3]],
        ] {
            result
                .entry(sorted_face(face))
                .or_insert_with(BTreeSet::new)
                .insert(marker);
        }
    }
    result
}

fn mesh_face_element_indices(mesh: &MeshIR) -> BTreeMap<[u32; 3], Vec<usize>> {
    let mut result = BTreeMap::<[u32; 3], Vec<usize>>::new();
    let Ok(elements) = mesh.require_tet4_elements() else {
        return result;
    };
    for (index, element) in elements.iter().enumerate() {
        for face in [
            [element[0], element[1], element[2]],
            [element[0], element[1], element[3]],
            [element[0], element[2], element[3]],
            [element[1], element[2], element[3]],
        ] {
            result.entry(sorted_face(face)).or_default().push(index);
        }
    }
    result
}

fn marker_map_fingerprint(mesh: &MeshIR) -> String {
    let payload = serde_json::json!({
        "element_markers": mesh.element_markers,
        "boundary_markers": mesh.boundary_markers,
        "periodic_boundary_pairs": mesh.periodic_boundary_pairs.iter().map(|pair| {
            serde_json::json!({
                "pair_id": pair.pair_id,
                "marker_a": pair.marker_a,
                "marker_b": pair.marker_b,
                "axis": pair.axis_hint,
            })
        }).collect::<Vec<_>>(),
    });
    let encoded = serde_json::to_vec(&payload).unwrap_or_default();
    format!("sha256:{:x}", Sha256::digest(encoded))
}

fn material_realization_fingerprint(
    ms_element_field: Option<&[f64]>,
    a_element_field: Option<&[f64]>,
) -> String {
    material_realization_fingerprint_with_nodal(ms_element_field, a_element_field, None, None)
}

fn material_realization_fingerprint_with_nodal(
    ms_element_field: Option<&[f64]>,
    a_element_field: Option<&[f64]>,
    ms_nodal_field: Option<&[f64]>,
    a_nodal_field: Option<&[f64]>,
) -> String {
    let payload = serde_json::json!({
      "ms_element_field": ms_element_field,
      "a_element_field": a_element_field,
      "ms_nodal_field": ms_nodal_field,
      "a_nodal_field": a_nodal_field,
    });
    let encoded = serde_json::to_vec(&payload).unwrap_or_default();
    format!("sha256:{:x}", Sha256::digest(encoded))
}

fn normalized_material_residual(left: f64, right: f64) -> f64 {
    if !left.is_finite() || !right.is_finite() {
        return f64::INFINITY;
    }
    (left - right).abs() / (1.0 + left.abs().max(right.abs()))
}

fn seam_material_residual(
    mesh: &MeshIR,
    certificate: &PeriodicMeshCertificateV6IR,
    ms_element_field: Option<&[f64]>,
    a_element_field: Option<&[f64]>,
) -> Result<f64, Vec<String>> {
    let boundary_faces = mesh.require_tri3_boundary_faces().map_err(|error| {
        vec![format!(
            "periodic material certification is tri3-only: {error}"
        )]
    })?;
    let face_elements = mesh_face_element_indices(mesh);
    let mut residual = 0.0_f64;
    let mut errors = Vec::new();
    for axis in &certificate.axis_pairs {
        for face in &axis.face_pairs {
            let source_face = boundary_faces
                .get(face.face_a as usize)
                .copied()
                .map(sorted_face);
            let destination_face = boundary_faces
                .get(face.face_b as usize)
                .copied()
                .map(sorted_face);
            let (Some(source_face), Some(destination_face)) = (source_face, destination_face)
            else {
                errors.push(format!(
                    "periodic material certificate '{}' references an invalid face pair",
                    axis.pair_id
                ));
                continue;
            };
            let source_indices = face_elements.get(&source_face).cloned().unwrap_or_default();
            let destination_indices = face_elements
                .get(&destination_face)
                .cloned()
                .unwrap_or_default();
            if source_indices.len() != destination_indices.len() {
                errors.push(format!(
                    "periodic material certificate '{}' has unequal adjacent element counts",
                    axis.pair_id
                ));
                continue;
            }
            for source_index in source_indices {
                let source_marker = mesh.element_markers.get(source_index).copied();
                let destination_index = destination_indices
                    .iter()
                    .copied()
                    .find(|index| mesh.element_markers.get(*index).copied() == source_marker);
                let Some(destination_index) = destination_index else {
                    errors.push(format!(
                        "periodic material certificate '{}' has mismatched adjacent region markers",
                        axis.pair_id
                    ));
                    continue;
                };
                for (label, field) in [("Ms", ms_element_field), ("A", a_element_field)] {
                    let Some(field) = field else { continue };
                    let (Some(left), Some(right)) =
                        (field.get(source_index), field.get(destination_index))
                    else {
                        errors.push(format!(
                            "periodic material certificate '{}' {} field length does not cover seam elements",
                            axis.pair_id, label
                        ));
                        continue;
                    };
                    residual = residual.max(normalized_material_residual(*left, *right));
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(residual)
    } else {
        Err(errors)
    }
}

fn seam_nodal_material_residual(
    mesh: &MeshIR,
    certificate: &PeriodicMeshCertificateV6IR,
    ms_nodal_field: Option<&[f64]>,
    a_nodal_field: Option<&[f64]>,
) -> Result<f64, Vec<String>> {
    let mut residual = 0.0_f64;
    let mut errors = Vec::new();
    for axis in &certificate.axis_pairs {
        for pair in mesh
            .periodic_node_pairs
            .iter()
            .filter(|pair| pair.pair_id == axis.pair_id)
        {
            for (label, field) in [("Ms", ms_nodal_field), ("A", a_nodal_field)] {
                let Some(field) = field else { continue };
                let (Some(left), Some(right)) = (
                    field.get(pair.node_a as usize),
                    field.get(pair.node_b as usize),
                ) else {
                    errors.push(format!(
                        "periodic material certificate '{}' {} nodal field length does not cover paired nodes",
                        axis.pair_id, label
                    ));
                    continue;
                };
                residual = residual.max(normalized_material_residual(*left, *right));
            }
        }
    }
    if errors.is_empty() {
        Ok(residual)
    } else {
        Err(errors)
    }
}

fn euclidean_residual(actual: [f64; 3], expected: [f64; 3]) -> f64 {
    ((actual[0] - expected[0]).powi(2)
        + (actual[1] - expected[1]).powi(2)
        + (actual[2] - expected[2]).powi(2))
    .sqrt()
}

fn triangle_normal(mesh: &MeshIR, face: [u32; 3]) -> [f64; 3] {
    let a = mesh.nodes[face[0] as usize];
    let b = mesh.nodes[face[1] as usize];
    let c = mesh.nodes[face[2] as usize];
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ]
}

fn triangle_area(mesh: &MeshIR, face: [u32; 3]) -> f64 {
    let normal = triangle_normal(mesh, face);
    0.5 * (normal[0].powi(2) + normal[1].powi(2) + normal[2].powi(2)).sqrt()
}

fn normalized_dot(left: [f64; 3], right: [f64; 3]) -> f64 {
    let left_norm = (left[0].powi(2) + left[1].powi(2) + left[2].powi(2)).sqrt();
    let right_norm = (right[0].powi(2) + right[1].powi(2) + right[2].powi(2)).sqrt();
    if left_norm <= f64::MIN_POSITIVE || right_norm <= f64::MIN_POSITIVE {
        return 1.0;
    }
    (left[0] * right[0] + left[1] * right[1] + left[2] * right[2]) / (left_norm * right_norm)
}

#[derive(Debug, Clone, Copy, Default)]
struct EdgeCornerClosureAudit {
    valid: bool,
    edge_class_count: u64,
    corner_class_count: u64,
    max_commutation_residual_m: f64,
}

fn audit_edge_corner_closure(mesh: &MeshIR, errors: &mut Vec<String>) -> EdgeCornerClosureAudit {
    type EdgeKey = (String, u32);
    type EdgeValue = (u32, [f64; 3]);

    let mut edges = BTreeMap::<EdgeKey, EdgeValue>::new();
    let mut tolerances = BTreeMap::<String, f64>::new();
    let mut audit = EdgeCornerClosureAudit {
        valid: true,
        ..EdgeCornerClosureAudit::default()
    };
    for boundary in &mesh.periodic_boundary_pairs {
        let axis = boundary
            .axis_hint
            .clone()
            .unwrap_or_else(|| boundary.pair_id.clone());
        tolerances.insert(axis.clone(), boundary.tolerance.unwrap_or(1.0e-9).max(0.0));
        let Some(translation) = boundary.translation else {
            continue;
        };
        for pair in mesh
            .periodic_node_pairs
            .iter()
            .filter(|pair| pair.pair_id == boundary.pair_id)
        {
            let forward = (pair.node_b, translation);
            let reverse = (
                pair.node_a,
                [-translation[0], -translation[1], -translation[2]],
            );
            for (key, value) in [
                ((axis.clone(), pair.node_a), forward),
                ((axis.clone(), pair.node_b), reverse),
            ] {
                if let Some(previous) = edges.insert(key.clone(), value) {
                    let tolerance = tolerances.get(&key.0).copied().unwrap_or(1.0e-9);
                    if previous.0 != value.0 || euclidean_residual(previous.1, value.1) > tolerance
                    {
                        errors.push(format!(
                            "periodic v6 edge/corner mapping is not unique for axis '{}' at node {}",
                            key.0, key.1
                        ));
                        audit.valid = false;
                    }
                }
            }
        }
    }

    let mut axes_by_node = BTreeMap::<u32, BTreeSet<String>>::new();
    for (axis, node) in edges.keys() {
        axes_by_node.entry(*node).or_default().insert(axis.clone());
    }
    for axes in axes_by_node.values() {
        if axes.len() == 2 {
            audit.edge_class_count += 1;
        } else if axes.len() >= 3 {
            audit.corner_class_count += 1;
        }
    }
    for (node, axes) in axes_by_node.iter().filter(|(_, axes)| axes.len() > 1) {
        let axes = axes.iter().cloned().collect::<Vec<_>>();
        for (index, axis_a) in axes.iter().enumerate() {
            for axis_b in axes.iter().skip(index + 1) {
                let Some((mid_ab, translation_ab)) = edges.get(&(axis_a.clone(), *node)) else {
                    continue;
                };
                let Some((end_ab, translation_ba)) = edges.get(&(axis_b.clone(), *mid_ab)) else {
                    errors.push(format!(
                        "periodic v6 edge/corner closure is incomplete at node {} for axes '{}'/'{}'",
                        node, axis_a, axis_b
                    ));
                    audit.valid = false;
                    continue;
                };
                let Some((mid_ba, translation_b)) = edges.get(&(axis_b.clone(), *node)) else {
                    continue;
                };
                let Some((end_ba, translation_ab_again)) = edges.get(&(axis_a.clone(), *mid_ba))
                else {
                    errors.push(format!(
                        "periodic v6 edge/corner closure is incomplete at node {} for axes '{}'/'{}'",
                        node, axis_a, axis_b
                    ));
                    audit.valid = false;
                    continue;
                };
                let tolerance = tolerances
                    .get(axis_a)
                    .copied()
                    .unwrap_or(1.0e-9)
                    .max(tolerances.get(axis_b).copied().unwrap_or(1.0e-9));
                let composed_ab = [
                    translation_ab[0] + translation_ba[0],
                    translation_ab[1] + translation_ba[1],
                    translation_ab[2] + translation_ba[2],
                ];
                let composed_ba = [
                    translation_b[0] + translation_ab_again[0],
                    translation_b[1] + translation_ab_again[1],
                    translation_b[2] + translation_ab_again[2],
                ];
                let commutation_residual = euclidean_residual(composed_ab, composed_ba);
                audit.max_commutation_residual_m =
                    audit.max_commutation_residual_m.max(commutation_residual);
                if end_ab != end_ba || commutation_residual > tolerance {
                    errors.push(format!(
                        "periodic v6 edge/corner translations do not commute at node {} for axes '{}'/'{}'",
                        node, axis_a, axis_b
                    ));
                    audit.valid = false;
                }
            }
        }
    }
    audit
}

fn periodic_equivalence_classes(mesh: &MeshIR) -> (Vec<Vec<(u32, [f64; 3])>>, Vec<String>) {
    periodic_equivalence_classes_with_node_limit(mesh, mesh.nodes.len())
}

fn periodic_equivalence_classes_with_node_limit(
    mesh: &MeshIR,
    node_limit: usize,
) -> (Vec<Vec<(u32, [f64; 3])>>, Vec<String>) {
    let mut graph: BTreeMap<u32, Vec<(u32, [f64; 3])>> = BTreeMap::new();
    let mut errors = Vec::new();
    for pair in &mesh.periodic_node_pairs {
        let source_in = (pair.node_a as usize) < node_limit;
        let destination_in = (pair.node_b as usize) < node_limit;
        if source_in != destination_in {
            errors.push(format!(
                "periodic v6 relation '{}' crosses certified node prefix {}",
                pair.pair_id, node_limit
            ));
            continue;
        }
        if !source_in {
            continue;
        }
        let Some(boundary_pair) = mesh
            .periodic_boundary_pairs
            .iter()
            .find(|boundary| boundary.pair_id == pair.pair_id)
        else {
            continue;
        };
        let Some(translation) = boundary_pair.translation else {
            continue;
        };
        graph
            .entry(pair.node_a)
            .or_default()
            .push((pair.node_b, translation));
        graph.entry(pair.node_b).or_default().push((
            pair.node_a,
            [-translation[0], -translation[1], -translation[2]],
        ));
    }
    let tolerance = mesh
        .periodic_boundary_pairs
        .iter()
        .filter_map(|pair| pair.tolerance)
        .fold(1.0e-9_f64, f64::max);
    let mut visited = BTreeSet::new();
    let mut classes = Vec::new();
    for &representative in graph.keys() {
        if visited.contains(&representative) {
            continue;
        }
        let mut queue = VecDeque::from([(representative, [0.0, 0.0, 0.0])]);
        let mut translations = BTreeMap::new();
        while let Some((node, translation_from_rep)) = queue.pop_front() {
            if let Some(previous) = translations.insert(node, translation_from_rep) {
                if euclidean_residual(previous, translation_from_rep) > tolerance {
                    errors.push(format!(
                        "periodic v6 equivalence class has path-dependent translation at node {node}"
                    ));
                }
                continue;
            }
            visited.insert(node);
            for (neighbor, edge_translation) in graph.get(&node).into_iter().flatten() {
                queue.push_back((
                    *neighbor,
                    [
                        translation_from_rep[0] + edge_translation[0],
                        translation_from_rep[1] + edge_translation[1],
                        translation_from_rep[2] + edge_translation[2],
                    ],
                ));
            }
        }
        classes.push(translations.into_iter().collect());
    }
    (classes, errors)
}

/// Semantic role assigned to a certified boundary marker.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryRole {
    MagneticBoundary,
    MagneticAirInterface,
    GammaOut,
}

/// Topology-backed proof that a marker has one boundary role.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BoundaryRoleIR {
    pub marker: u32,
    pub role: BoundaryRole,
    pub face_count: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct MeshValidationPolicy {
    #[serde(default = "default_require_positive_orientation")]
    pub require_positive_orientation: bool,
    #[serde(default)]
    pub eps_volume: Option<f64>,
}

fn default_require_positive_orientation() -> bool {
    true
}

impl Default for MeshValidationPolicy {
    fn default() -> Self {
        Self {
            require_positive_orientation: true,
            eps_volume: None,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct MeshGeometryValidationErrors {
    node_errors: Vec<String>,
    cell_errors: Vec<String>,
}

impl MeshGeometryValidationErrors {
    pub(crate) fn into_errors(self) -> Vec<String> {
        self.node_errors
            .into_iter()
            .chain(self.cell_errors)
            .collect()
    }
}

pub(crate) fn validate_mesh_geometry_from_jacobian_samples<I, S>(
    nodes: &[[f64; 3]],
    samples: I,
    policy: &MeshValidationPolicy,
) -> Result<(), MeshGeometryValidationErrors>
where
    I: IntoIterator<Item = (u64, FemCellTypeIR, S)>,
    S: AsRef<[f64]>,
{
    let mut node_errors = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        if node.iter().any(|value| !value.is_finite()) {
            node_errors.push(format!("mesh node {index} contains non-finite coordinates"));
        }
    }

    let bbox_scale = nodes
        .iter()
        .fold(None::<([f64; 3], [f64; 3])>, |acc, node| match acc {
            Some((mut min, mut max)) => {
                for axis in 0..3 {
                    min[axis] = min[axis].min(node[axis]);
                    max[axis] = max[axis].max(node[axis]);
                }
                Some((min, max))
            }
            None => Some((*node, *node)),
        })
        .map(|(min, max)| {
            (max[0] - min[0])
                .abs()
                .max((max[1] - min[1]).abs())
                .max((max[2] - min[2]).abs())
        })
        .unwrap_or(1.0);
    let eps = policy
        .eps_volume
        .unwrap_or_else(|| {
            let scale = if bbox_scale > 0.0 { bbox_scale } else { 1.0 };
            scale.powi(3) * 1e-18
        })
        .max(f64::MIN_POSITIVE);

    let mut cell_errors = Vec::new();
    for (global_ordinal, cell_type, determinants) in samples {
        let determinants = determinants.as_ref();
        if cell_type == FemCellTypeIR::Tet4 {
            let determinant = determinants[0];
            let volume = determinant / 6.0;
            if volume.abs() <= eps {
                cell_errors.push(format!(
                    "mesh element {global_ordinal} has degenerate tetra volume {volume:.6e} <= eps {eps:.6e}"
                ));
            } else if policy.require_positive_orientation && volume < 0.0 {
                cell_errors.push(format!(
                    "mesh element {global_ordinal} has negative tetra orientation {volume:.6e}"
                ));
            }
            continue;
        }
        let determinant_eps = eps * 6.0;
        let minimum_abs = determinants
            .iter()
            .map(|value| value.abs())
            .fold(f64::INFINITY, f64::min);
        if minimum_abs <= determinant_eps {
            cell_errors.push(format!(
                "mesh cell {global_ordinal} has degenerate {cell_type:?} Jacobian {minimum_abs:.6e} <= eps {determinant_eps:.6e}"
            ));
        } else if policy.require_positive_orientation
            && determinants.iter().any(|determinant| *determinant < 0.0)
        {
            let minimum = determinants.iter().copied().fold(f64::INFINITY, f64::min);
            cell_errors.push(format!(
                "mesh cell {global_ordinal} has negative {cell_type:?} Jacobian {minimum:.6e}"
            ));
        }
    }

    if node_errors.is_empty() && cell_errors.is_empty() {
        Ok(())
    } else {
        Err(MeshGeometryValidationErrors {
            node_errors,
            cell_errors,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MeshPeriodicBoundaryPairIR {
    pub pair_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_marker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_marker: Option<String>,
    #[serde(default)]
    pub marker_a: u32,
    #[serde(default)]
    pub marker_b: u32,
    /// Lattice translation vector connecting face A to face B [m].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<[f64; 3]>,
    /// Node-pairing tolerance [m]. When absent the mesher/planner chooses a
    /// default based on mesh element size.
    #[serde(
        default,
        alias = "tolerance_m",
        skip_serializing_if = "Option::is_none"
    )]
    pub tolerance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing_policy: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MeshPeriodicNodePairIR {
    pub pair_id: String,
    pub node_a: u32,
    pub node_b: u32,
}

impl MeshIR {
    /// Return the topology identity consumed by periodic certificate v6.
    pub fn topology_fingerprint_v6(&self) -> String {
        mesh_topology_fingerprint(self)
    }

    /// Return the language-neutral topology identity used by mixed certificates v3.
    pub fn mixed_topology_fingerprint_v3(&self) -> Result<String, String> {
        fem_mesh_topology_fingerprint_v3_with_geometry(
            &self.nodes,
            &self.cells,
            &self.element_markers,
            &self.facets,
            &self.boundary_markers,
            &self.periodic_boundary_pairs,
            &self.periodic_node_pairs,
            self.quadratic_geometry.as_ref(),
        )
    }

    /// Dispatch a mixed-certificate fingerprint without changing periodic v6 identity.
    pub fn mixed_topology_fingerprint_for_version(&self, version: &str) -> Result<String, String> {
        match version {
            "v2" => Ok(self.topology_fingerprint_v6()),
            "v3" => self.mixed_topology_fingerprint_v3(),
            other => Err(format!(
                "unsupported mixed topology fingerprint version {other}"
            )),
        }
    }

    /// Build the v6 mirrored-periodic certificate from explicit mesh topology.
    ///
    /// This is intentionally strict: a pair list without a complete translated
    /// face bijection, opposite outward normals, material-domain agreement, or
    /// closed multi-axis equivalence classes is not a certificate.
    pub fn periodic_mesh_certificate_v6(&self) -> Result<PeriodicMeshCertificateV6IR, Vec<String>> {
        self.mesh_certificate_v6_impl(false)
    }

    /// Identity v6 certificate for an isolated (non-periodic) airbox mesh used
    /// by the `open_airbox_k0` modal lane. It runs the same tet4/tri3,
    /// magnetic-prefix and marker checks as the periodic certificate but
    /// requires the absence of periodic metadata, so every equivalence class is
    /// a single node and all pair counts are zero.
    pub fn open_mesh_identity_certificate_v6(
        &self,
    ) -> Result<PeriodicMeshCertificateV6IR, Vec<String>> {
        if !self.periodic_boundary_pairs.is_empty() || !self.periodic_node_pairs.is_empty() {
            return Err(vec![
                "open-mesh identity certificate requires a mesh without periodic pair metadata"
                    .to_string(),
            ]);
        }
        self.mesh_certificate_v6_impl(true)
    }

    /// Identity counterpart of
    /// [`Self::periodic_mesh_certificate_v6_with_material_and_nodal_fields`]:
    /// without seams there is no coefficient residual to check, but the
    /// material realization fingerprint is bound in the same way.
    pub fn open_mesh_identity_certificate_v6_with_material_and_nodal_fields(
        &self,
        ms_element_field: Option<&[f64]>,
        a_element_field: Option<&[f64]>,
        ms_nodal_field: Option<&[f64]>,
        a_nodal_field: Option<&[f64]>,
    ) -> Result<PeriodicMeshCertificateV6IR, Vec<String>> {
        let mut certificate = self.open_mesh_identity_certificate_v6()?;
        certificate.material_realization_fingerprint = material_realization_fingerprint_with_nodal(
            ms_element_field,
            a_element_field,
            ms_nodal_field,
            a_nodal_field,
        );
        certificate.max_material_residual = 0.0;
        Ok(certificate)
    }

    fn mesh_certificate_v6_impl(
        &self,
        allow_identity: bool,
    ) -> Result<PeriodicMeshCertificateV6IR, Vec<String>> {
        let mut errors = Vec::new();
        let boundary_faces = if !allow_identity {
            match self.require_tri3_boundary_faces() {
                Ok(faces) => faces,
                Err(error) => {
                    errors.push(format!("periodic v6 certification is tri3-only: {error}"));
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        if allow_identity {
            if self.cells.types.is_empty() || self.element_markers.len() != self.cells.types.len() {
                errors.push(
                    "open identity v6 certification requires non-empty cells and matching element_markers"
                        .to_string(),
                );
            }
        } else if let Err(error) = self.require_tet4_elements() {
            errors.push(format!("periodic v6 certification is tet4-only: {error}"));
        }
        if !allow_identity && self.periodic_boundary_pairs.is_empty() {
            errors.push("periodic v6 certificate requires boundary pair metadata".to_string());
        }
        if !allow_identity && self.periodic_node_pairs.is_empty() {
            errors.push("periodic v6 certificate requires node pair metadata".to_string());
        }

        let topology_fingerprint = self.topology_fingerprint_v6();
        let element_markers_by_face = mesh_face_element_markers(self);
        let mut axis_pairs = Vec::new();
        let mut global_translation_residual = 0.0_f64;
        let mut global_orientation_residual = 0.0_f64;
        let mut global_normal_mismatch = 0.0_f64;
        let mut boundary_topology_match = true;
        let mut material_region_match = true;

        for boundary_pair in &self.periodic_boundary_pairs {
            let Some(translation) = boundary_pair.translation else {
                errors.push(format!(
                    "periodic v6 pair '{}' is missing an explicit translation",
                    boundary_pair.pair_id
                ));
                continue;
            };
            let tolerance = boundary_pair.tolerance.unwrap_or(1.0e-9).max(0.0);
            let source_faces = boundary_faces
                .iter()
                .zip(self.boundary_markers.iter())
                .enumerate()
                .filter_map(|(index, (face, marker))| {
                    (*marker == boundary_pair.marker_a).then_some((index, *face))
                })
                .collect::<Vec<_>>();
            let destination_faces = boundary_faces
                .iter()
                .zip(self.boundary_markers.iter())
                .enumerate()
                .filter_map(|(index, (face, marker))| {
                    (*marker == boundary_pair.marker_b).then_some((index, *face))
                })
                .collect::<Vec<_>>();
            let source_face_nodes = source_faces
                .iter()
                .flat_map(|(_, face)| face.iter().copied())
                .collect::<BTreeSet<_>>();
            let destination_face_nodes = destination_faces
                .iter()
                .flat_map(|(_, face)| face.iter().copied())
                .collect::<BTreeSet<_>>();
            // A single axis may be represented by several disjoint surface
            // pairs after OCC fragmentation. Scope the shared pair-id node
            // list to this marker pair before checking its bijection.
            let node_pairs = self
                .periodic_node_pairs
                .iter()
                .filter(|pair| {
                    pair.pair_id == boundary_pair.pair_id
                        && source_face_nodes.contains(&pair.node_a)
                        && destination_face_nodes.contains(&pair.node_b)
                })
                .collect::<Vec<_>>();
            let mut sources = BTreeSet::new();
            let mut destinations = BTreeSet::new();
            let mut translation_residual = 0.0_f64;
            for pair in &node_pairs {
                if !sources.insert(pair.node_a) || !destinations.insert(pair.node_b) {
                    errors.push(format!(
                        "periodic v6 pair '{}' does not form a node bijection",
                        boundary_pair.pair_id
                    ));
                }
                let (Some(src), Some(dst)) = (
                    self.nodes.get(pair.node_a as usize),
                    self.nodes.get(pair.node_b as usize),
                ) else {
                    errors.push(format!(
                        "periodic v6 pair '{}' references an invalid node",
                        boundary_pair.pair_id
                    ));
                    continue;
                };
                let residual = euclidean_residual(
                    [dst[0] - src[0], dst[1] - src[1], dst[2] - src[2]],
                    translation,
                );
                translation_residual = translation_residual.max(residual);
            }
            if node_pairs.is_empty() || sources.len() != destinations.len() {
                errors.push(format!(
                    "periodic v6 pair '{}' has incomplete node bijection",
                    boundary_pair.pair_id
                ));
            }
            if translation_residual > tolerance {
                errors.push(format!(
                    "periodic v6 pair '{}' translation residual {translation_residual:.3e} exceeds tolerance {tolerance:.3e}",
                    boundary_pair.pair_id
                ));
            }

            if sources != source_face_nodes || destinations != destination_face_nodes {
                errors.push(format!(
                    "periodic v6 pair '{}' node bijection does not cover exactly the paired boundary faces",
                    boundary_pair.pair_id
                ));
            }
            let mut face_topology_match =
                !source_faces.is_empty() && source_faces.len() == destination_faces.len();
            let mut axis_normal_mismatch = 0.0_f64;
            let mut axis_orientation_residual = 0.0_f64;
            let mut axis_material_match = true;
            let mut used_destination_faces = BTreeSet::new();
            let mut axis_face_pairs = Vec::new();
            let node_map = node_pairs
                .iter()
                .map(|pair| (pair.node_a, pair.node_b))
                .collect::<BTreeMap<_, _>>();
            for (source_face_index, source_face) in &source_faces {
                let destination_index = source_face
                    .iter()
                    .map(|node| node_map.get(node).copied())
                    .collect::<Option<Vec<_>>>()
                    .and_then(|nodes| <[u32; 3]>::try_from(nodes).ok())
                    .map(sorted_face)
                    .and_then(|expected| {
                        destination_faces.iter().enumerate().find_map(
                            |(index, (_, destination_face))| {
                                (!used_destination_faces.contains(&index)
                                    && sorted_face(*destination_face) == expected)
                                    .then_some(index)
                            },
                        )
                    });
                let Some(destination_index) = destination_index else {
                    face_topology_match = false;
                    continue;
                };
                used_destination_faces.insert(destination_index);
                let (destination_face_index, destination_face) =
                    destination_faces[destination_index];
                let source_normal = triangle_normal(self, *source_face);
                let destination_normal = triangle_normal(self, destination_face);
                let normal_dot = normalized_dot(source_normal, destination_normal);
                let normal_mismatch = (normal_dot + 1.0).abs();
                axis_normal_mismatch = axis_normal_mismatch.max(normal_mismatch);
                let area_residual_m2 = (triangle_area(self, *source_face)
                    - triangle_area(self, destination_face))
                .abs();
                axis_orientation_residual = axis_orientation_residual.max(area_residual_m2);
                if normal_dot > -1.0 + 1.0e-8 {
                    face_topology_match = false;
                }
                let source_regions = element_markers_by_face
                    .get(&sorted_face(*source_face))
                    .cloned()
                    .unwrap_or_default();
                let destination_regions = element_markers_by_face
                    .get(&sorted_face(destination_face))
                    .cloned()
                    .unwrap_or_default();
                if source_regions != destination_regions {
                    axis_material_match = false;
                }
                let vertex_pairs = source_face
                    .iter()
                    .filter_map(|node_a| node_map.get(node_a).map(|node_b| [*node_a, *node_b]))
                    .collect::<Vec<_>>();
                let face_translation_residual = vertex_pairs
                    .iter()
                    .filter_map(|[node_a, node_b]| {
                        self.nodes
                            .get(*node_a as usize)
                            .zip(self.nodes.get(*node_b as usize))
                            .map(|(src, dst)| {
                                euclidean_residual(
                                    [dst[0] - src[0], dst[1] - src[1], dst[2] - src[2]],
                                    translation,
                                )
                            })
                    })
                    .fold(0.0_f64, f64::max);
                if vertex_pairs.len() != source_face.len()
                    || vertex_pairs
                        .iter()
                        .map(|pair| pair[1])
                        .collect::<BTreeSet<_>>()
                        != destination_face.iter().copied().collect::<BTreeSet<_>>()
                {
                    face_topology_match = false;
                    errors.push(format!(
                        "periodic v6 pair '{}' face {} to {} lacks an explicit vertex bijection",
                        boundary_pair.pair_id, source_face_index, destination_face_index
                    ));
                }
                axis_face_pairs.push(PeriodicFacePairCertificateV6IR {
                    face_a: *source_face_index as u64,
                    face_b: destination_face_index as u64,
                    vertex_pairs,
                    translation_residual_max_m: face_translation_residual,
                    area_residual_m2,
                    normal_dot,
                    source_marker: boundary_pair.marker_a,
                    destination_marker: boundary_pair.marker_b,
                    source_element_markers: source_regions.iter().copied().collect(),
                    destination_element_markers: destination_regions.iter().copied().collect(),
                });
            }
            if used_destination_faces.len() != destination_faces.len() {
                face_topology_match = false;
            }
            if !face_topology_match {
                errors.push(format!(
                    "periodic v6 pair '{}' face topology/orientation is not a bijection",
                    boundary_pair.pair_id
                ));
            }
            if !axis_material_match {
                errors.push(format!(
                    "periodic v6 pair '{}' has mismatched material regions on seam faces",
                    boundary_pair.pair_id
                ));
            }
            boundary_topology_match &= face_topology_match;
            material_region_match &= axis_material_match;
            global_translation_residual = global_translation_residual.max(translation_residual);
            global_orientation_residual =
                global_orientation_residual.max(axis_orientation_residual);
            global_normal_mismatch = global_normal_mismatch.max(axis_normal_mismatch);
            axis_pairs.push(PeriodicAxisCertificateV6IR {
                pair_id: boundary_pair.pair_id.clone(),
                axis: boundary_pair.axis_hint.clone(),
                node_pair_count: node_pairs.len() as u64,
                face_pair_count: axis_face_pairs.len() as u64,
                face_pairs: axis_face_pairs,
                translation_residual_max_m: translation_residual,
                orientation_residual_max: axis_orientation_residual,
                normal_mismatch_max: axis_normal_mismatch,
                boundary_topology_match: face_topology_match,
                material_region_match: axis_material_match,
            });
        }

        let (classes, class_errors) = periodic_equivalence_classes(self);
        errors.extend(class_errors);
        let magnetic_node_count = if self.cells.types.len() == self.element_markers.len() {
            let mut magnetic_mask = vec![false; self.nodes.len()];
            for (cell_idx, marker) in self.element_markers.iter().enumerate() {
                if *marker != 0 {
                    if let Some(cell_nodes) = self.cells.item_nodes(cell_idx) {
                        for node in cell_nodes {
                            if let Some(value) = magnetic_mask.get_mut(*node as usize) {
                                *value = true;
                            }
                        }
                    }
                }
            }
            let prefix = magnetic_mask.iter().take_while(|value| **value).count();
            if magnetic_mask[prefix..].iter().any(|value| *value) {
                errors.push(
                    "periodic v6 magnetic nodes do not form an exact leading prefix"
                        .to_string(),
                );
            }
            if prefix == 0 && !self.nodes.is_empty() {
                self.nodes.len()
            } else {
                prefix
            }
        } else {
            self.nodes.len()
        };
        let (magnetic_classes, magnetic_class_errors) =
            periodic_equivalence_classes_with_node_limit(self, magnetic_node_count);
        errors.extend(magnetic_class_errors);
        let edge_corner_audit = audit_edge_corner_closure(self, &mut errors);
        let scalar_class_count = classes.iter().filter(|class| class.len() > 1).count() as u64;
        let scalar_pair_count = classes
            .iter()
            .map(|class| class.len().saturating_sub(1) as u64)
            .sum::<u64>();
        let magnetic_class_count = magnetic_classes
            .iter()
            .filter(|class| class.len() > 1)
            .count() as u64;
        let magnetic_pair_count = magnetic_classes
            .iter()
            .map(|class| class.len().saturating_sub(1) as u64)
            .sum::<u64>();
        let scalar_class_hash = format!(
            "sha256:{:x}",
            Sha256::digest(serde_json::to_vec(&classes).unwrap_or_default())
        );
        let magnetic_class_hash = format!(
            "sha256:{:x}",
            Sha256::digest(serde_json::to_vec(&magnetic_classes).unwrap_or_default())
        );
        if errors.is_empty() {
            Ok(PeriodicMeshCertificateV6IR {
                schema_version: "periodic_mesh_certificate.v6".to_string(),
                certificate_status: "accepted".to_string(),
                topology_fingerprint,
                axis_pairs,
                magnetic_class_count,
                magnetic_pair_count,
                scalar_class_count,
                scalar_pair_count,
                magnetic_equivalence_classes_sha256: magnetic_class_hash,
                scalar_equivalence_classes_sha256: scalar_class_hash,
                translation_residual_max_m: global_translation_residual,
                orientation_residual_max: global_orientation_residual,
                normal_mismatch_max: global_normal_mismatch,
                boundary_topology_match,
                fe_order_match: true,
                material_region_match,
                corner_edge_cycle_unique: edge_corner_audit.valid,
                edge_class_count: edge_corner_audit.edge_class_count,
                corner_class_count: edge_corner_audit.corner_class_count,
                max_commutation_residual_m: edge_corner_audit.max_commutation_residual_m,
                m0_seam_mismatch_max: 0.0,
                h_demag0_seam_mismatch_max: 0.0,
                marker_map_fingerprint: marker_map_fingerprint(self),
                material_realization_fingerprint: material_realization_fingerprint(None, None),
                region_class_count: scalar_class_count,
                max_material_residual: 0.0,
            })
        } else {
            Err(errors)
        }
    }

    /// Extend the structural v6 certificate with the realized element-DG0
    /// material lane used by conformal FEM regions.  The base certificate is
    /// still the sole PBC certificate; this method only adds its material
    /// evidence and rejects a seam before solver allocation when coefficients
    /// disagree across a paired face.
    pub fn periodic_mesh_certificate_v6_with_material_fields(
        &self,
        ms_element_field: Option<&[f64]>,
        a_element_field: Option<&[f64]>,
    ) -> Result<PeriodicMeshCertificateV6IR, Vec<String>> {
        self.periodic_mesh_certificate_v6_with_material_and_nodal_fields(
            ms_element_field,
            a_element_field,
            None,
            None,
        )
    }

    /// Extend the v6 certificate with both element-DG0 and nodal-P1 material
    /// realizations. Every published nodal coefficient must agree across the
    /// explicit periodic node bijection before a seam can be accepted.
    pub fn periodic_mesh_certificate_v6_with_material_and_nodal_fields(
        &self,
        ms_element_field: Option<&[f64]>,
        a_element_field: Option<&[f64]>,
        ms_nodal_field: Option<&[f64]>,
        a_nodal_field: Option<&[f64]>,
    ) -> Result<PeriodicMeshCertificateV6IR, Vec<String>> {
        let mut certificate = self.periodic_mesh_certificate_v6()?;
        let element_residual =
            seam_material_residual(self, &certificate, ms_element_field, a_element_field)?;
        let nodal_residual =
            seam_nodal_material_residual(self, &certificate, ms_nodal_field, a_nodal_field)?;
        let residual = element_residual.max(nodal_residual);
        if residual > 1.0e-12 {
            return Err(vec![format!(
                "periodic material certificate seam coefficient residual {residual:.3e} exceeds tolerance 1.000e-12"
            )]);
        }
        certificate.material_realization_fingerprint = material_realization_fingerprint_with_nodal(
            ms_element_field,
            a_element_field,
            ms_nodal_field,
            a_nodal_field,
        );
        certificate.max_material_residual = residual;
        Ok(certificate)
    }

    /// Bind the certificate to the canonical authored region/owner identity.
    /// Marker numbers alone are not sufficient: a remesh that reuses numeric
    /// markers for a different owner or region must produce a different seam
    /// identity. The caller supplies the serialized ProblemIR region list.
    pub fn periodic_certificate_with_region_identity<T: Serialize>(
        mut certificate: PeriodicMeshCertificateV6IR,
        region_identity: &T,
    ) -> PeriodicMeshCertificateV6IR {
        let payload = serde_json::json!({
            "marker_map_fingerprint": certificate.marker_map_fingerprint,
            "region_identity": region_identity,
        });
        let encoded = serde_json::to_vec(&payload).unwrap_or_default();
        certificate.marker_map_fingerprint = format!("sha256:{:x}", Sha256::digest(encoded));
        certificate.region_class_count = serde_json::to_value(region_identity)
            .ok()
            .and_then(|value| value.as_array().map(|items| items.len() as u64))
            .unwrap_or(certificate.region_class_count);
        certificate
    }

    /// Certify semantic boundary roles from volume adjacency.
    ///
    /// Marker values are treated as opaque IDs.  The outer air-box role is
    /// assigned only to faces that are topological exterior faces of an air
    /// element; an air/magnetic two-sided face is an interface.  This makes a
    /// marker usable for a boundary condition only after completeness and
    /// disjointness have been proven.
    pub fn certify_airbox_boundary_roles(&self) -> Result<Vec<BoundaryRoleIR>, Vec<String>> {
        let has_air = self.element_markers.iter().any(|marker| *marker == 0);
        if !has_air {
            return Ok(Vec::new());
        }
        let elements = self.require_tet4_elements().map_err(|error| {
            vec![format!(
                "airbox boundary-role certification is tet4-only: {error}"
            )]
        })?;
        let boundary_faces = self.require_tri3_boundary_faces().map_err(|error| {
            vec![format!(
                "airbox boundary-role certification is tri3-only: {error}"
            )]
        })?;

        type FaceKey = [u32; 3];
        let mut topology: BTreeMap<FaceKey, Vec<bool>> = BTreeMap::new();
        for (index, element) in elements.iter().enumerate() {
            let marker = self.element_markers.get(index).copied().unwrap_or(1);
            let is_air = marker == 0;
            let faces = [
                [element[0], element[1], element[2]],
                [element[0], element[1], element[3]],
                [element[0], element[2], element[3]],
                [element[1], element[2], element[3]],
            ];
            for mut face in faces {
                face.sort_unstable();
                topology.entry(face).or_default().push(is_air);
            }
        }

        let mut physical: BTreeMap<FaceKey, Vec<u32>> = BTreeMap::new();
        for (index, face) in boundary_faces.iter().enumerate() {
            let mut key = *face;
            key.sort_unstable();
            let marker = self.boundary_markers.get(index).copied().unwrap_or(0);
            physical.entry(key).or_default().push(marker);
        }
        let periodic_markers = self
            .periodic_boundary_pairs
            .iter()
            .flat_map(|pair| [pair.marker_a, pair.marker_b])
            .collect::<BTreeSet<_>>();

        let mut errors = Vec::new();
        let mut expected_outer = BTreeSet::new();
        let mut expected_interface = BTreeSet::new();
        let mut expected_magnetic = BTreeSet::new();
        for (face, adjacent) in &topology {
            match adjacent.as_slice() {
                [is_air] if *is_air => {
                    expected_outer.insert(*face);
                }
                [is_air] if !*is_air => {
                    expected_magnetic.insert(*face);
                }
                [first, second] if first != second => {
                    expected_interface.insert(*face);
                }
                _ => {}
            }
        }

        for face in &expected_outer {
            if !physical.contains_key(face) {
                errors.push(format!(
                    "airbox Gamma_out is incomplete: outer air face {:?} has no boundary marker",
                    face
                ));
            }
        }
        for face in &expected_interface {
            if !physical.contains_key(face) {
                errors.push(format!(
                    "magnetic-air interface is incomplete: interface face {:?} has no boundary marker",
                    face
                ));
            }
        }
        for face in &expected_magnetic {
            if !physical.contains_key(face) {
                errors.push(format!(
                    "magnetic boundary is incomplete: exterior magnetic face {:?} has no boundary marker",
                    face
                ));
            }
        }
        // Periodic airbox seams are topological exterior faces, but they are
        // not open Gamma_out boundaries. Their dedicated seam markers are
        // certified by periodic_mesh_certificate_v6 instead of the single
        // open-boundary Gamma_out role.
        expected_outer.retain(|face| {
            !physical.get(face).is_some_and(|markers| {
                markers
                    .iter()
                    .all(|marker| periodic_markers.contains(marker))
            })
        });

        let mut marker_roles: BTreeMap<(u32, BoundaryRole), u64> = BTreeMap::new();
        for (face, markers) in &physical {
            let Some(adjacent) = topology.get(face) else {
                errors.push(format!(
                    "boundary face {:?} is not present in tetrahedral topology",
                    face
                ));
                continue;
            };
            let role = match adjacent.as_slice() {
                [is_air] if *is_air => BoundaryRole::GammaOut,
                [is_air] if !*is_air => BoundaryRole::MagneticBoundary,
                [first, second] if first != second => BoundaryRole::MagneticAirInterface,
                _ => {
                    errors.push(format!(
                        "boundary face {:?} has ambiguous tetrahedral adjacency",
                        face
                    ));
                    continue;
                }
            };
            let Some(first_marker) = markers.first().copied() else {
                continue;
            };
            if role == BoundaryRole::GammaOut
                && !periodic_markers.is_empty()
                && markers
                    .iter()
                    .all(|marker| periodic_markers.contains(marker))
            {
                continue;
            }
            if markers.len() != 1 {
                errors.push(format!(
                    "boundary face {:?} is listed {} times in physical boundary groups",
                    face,
                    markers.len()
                ));
            }
            if markers.iter().any(|marker| *marker != first_marker) {
                errors.push(format!(
                    "boundary face {:?} has conflicting physical markers {:?}",
                    face, markers
                ));
            }
            if first_marker == 0 {
                errors.push(format!(
                    "boundary face {:?} uses reserved marker 0 for {:?}",
                    face, role
                ));
            }
            *marker_roles.entry((first_marker, role)).or_default() += 1;
        }

        let outer_markers = marker_roles
            .keys()
            .filter_map(|(marker, role)| (*role == BoundaryRole::GammaOut).then_some(*marker))
            .collect::<BTreeSet<_>>();
        if outer_markers.len() != 1 {
            errors.push(format!(
                "airbox Gamma_out must have exactly one certified marker, found {:?}",
                outer_markers
            ));
        }
        for marker in &outer_markers {
            if marker_roles
                .keys()
                .any(|(other, role)| other == marker && *role != BoundaryRole::GammaOut)
            {
                errors.push(format!(
                    "airbox Gamma_out marker {} is shared with another boundary role",
                    marker
                ));
            }
        }
        let mut roles_by_marker: BTreeMap<u32, BTreeSet<BoundaryRole>> = BTreeMap::new();
        for (marker, role) in marker_roles.keys() {
            roles_by_marker.entry(*marker).or_default().insert(*role);
        }
        for (marker, roles) in roles_by_marker {
            if roles.len() > 1 {
                errors.push(format!(
                    "boundary marker {} is shared across roles {:?}",
                    marker, roles
                ));
            }
        }
        if expected_outer.is_empty() {
            errors.push("airbox mesh must expose at least one Gamma_out face".to_string());
        }

        if errors.is_empty() {
            Ok(marker_roles
                .into_iter()
                .map(|((marker, role), face_count)| BoundaryRoleIR {
                    marker,
                    role,
                    face_count,
                })
                .collect())
        } else {
            Err(errors)
        }
    }

    /// Return the stable SHA-256 identity of the certified boundary-role set.
    pub fn airbox_boundary_certificate_sha256(&self) -> Result<String, Vec<String>> {
        let roles = self.certify_airbox_boundary_roles()?;
        let payload = serde_json::to_vec(&roles).map_err(|error| {
            vec![format!(
                "failed to serialize boundary-role certificate: {error}"
            )]
        })?;
        let digest = Sha256::digest(payload);
        Ok(format!("sha256:{digest:x}"))
    }

    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();

        if self.mesh_name.trim().is_empty() {
            errors.push("mesh_name must not be empty".to_string());
        }
        if self.nodes.is_empty() {
            errors.push("mesh.nodes must not be empty".to_string());
        }
        if self.cells.is_empty() {
            errors.push("mesh.cells must not be empty".to_string());
        }
        if self.element_markers.len() != self.cells.len() {
            errors.push("mesh.element_markers length must match mesh.cells length".to_string());
        }
        if self.boundary_markers.len() != self.facets.len() {
            errors.push("mesh.boundary_markers length must match mesh.facets length".to_string());
        }

        let node_count = self.nodes.len() as u32;
        validate_cell_connectivity(&self.cells, node_count, &mut errors);
        validate_facet_connectivity(&self.facets, node_count, &mut errors);
        let has_mixed_cells = self
            .cells
            .types
            .iter()
            .any(|cell_type| *cell_type != FemCellTypeIR::Tet4);
        if has_mixed_cells
            && (!self.periodic_boundary_pairs.is_empty()
                || !self.periodic_node_pairs.is_empty()
                || self
                    .facets
                    .roles
                    .iter()
                    .any(|role| *role == FemFacetRoleIR::PeriodicSeam))
        {
            errors.push(
                "mixed topology with periodic pairs or periodic_seam facets is not qualified; use tet4 or remove periodic topology"
                    .to_string(),
            );
        }

        if let Err(error) = self.validate_quadratic_geometry() {
            errors.push(error);
        }

        let mut periodic_pair_ids = BTreeSet::new();
        let mut periodic_pair_translations = BTreeMap::new();
        for (index, pair) in self.periodic_boundary_pairs.iter().enumerate() {
            if pair.pair_id.trim().is_empty() {
                errors.push(format!(
                    "mesh periodic boundary pair {index} must have a non-empty pair_id"
                ));
            }
            periodic_pair_ids.insert(pair.pair_id.clone());
            if let Some(previous) =
                periodic_pair_translations.insert(pair.pair_id.clone(), pair.translation)
            {
                if previous != pair.translation {
                    errors.push(format!(
                        "mesh periodic boundary pair id '{}' has inconsistent translations",
                        pair.pair_id
                    ));
                }
            }
        }

        for (index, pair) in self.periodic_node_pairs.iter().enumerate() {
            if pair.pair_id.trim().is_empty() {
                errors.push(format!(
                    "mesh periodic node pair {index} must have a non-empty pair_id"
                ));
            }
            if !periodic_pair_ids.contains(&pair.pair_id) {
                errors.push(format!(
                    "mesh periodic node pair {index} references unknown pair_id '{}'",
                    pair.pair_id
                ));
            }
            if pair.node_a >= node_count || pair.node_b >= node_count {
                errors.push(format!(
                    "mesh periodic node pair {index} contains invalid node index"
                ));
            }
            if pair.node_a == pair.node_b {
                errors.push(format!(
                    "mesh periodic node pair {index} must connect two distinct nodes"
                ));
            }
        }
        let mut source_nodes = BTreeSet::new();
        let mut destination_nodes = BTreeSet::new();
        for (index, pair) in self.periodic_node_pairs.iter().enumerate() {
            if !source_nodes.insert((pair.pair_id.clone(), pair.node_a)) {
                errors.push(format!(
                    "mesh periodic node pair {index} duplicates source node {} for pair_id '{}'",
                    pair.node_a, pair.pair_id
                ));
            }
            if !destination_nodes.insert((pair.pair_id.clone(), pair.node_b)) {
                errors.push(format!(
                    "mesh periodic node pair {index} duplicates destination node {} for pair_id '{}'",
                    pair.node_b, pair.pair_id
                ));
            }
            if pair.node_a >= node_count || pair.node_b >= node_count {
                continue;
            }
            let Some(boundary_pair) = self
                .periodic_boundary_pairs
                .iter()
                .find(|boundary_pair| boundary_pair.pair_id == pair.pair_id)
            else {
                continue;
            };
            let Some(translation) = boundary_pair.translation else {
                continue;
            };
            let src = self.nodes[pair.node_a as usize];
            let dst = self.nodes[pair.node_b as usize];
            let residual = [
                dst[0] - src[0] - translation[0],
                dst[1] - src[1] - translation[1],
                dst[2] - src[2] - translation[2],
            ];
            let residual_norm =
                (residual[0] * residual[0] + residual[1] * residual[1] + residual[2] * residual[2])
                    .sqrt();
            let tolerance = boundary_pair.tolerance.unwrap_or(1e-9).max(0.0);
            if residual_norm > tolerance {
                errors.push(format!(
                    "mesh periodic node pair {index} residual {residual_norm:.3e} m exceeds tolerance {tolerance:.3e} m for pair_id '{}'",
                    pair.pair_id
                ));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    pub fn validate_strict(&self, policy: &MeshValidationPolicy) -> Result<(), Vec<String>> {
        let mut errors = self.validate().err().unwrap_or_default();

        let geometry_samples = self.cells.iter().filter_map(|cell| {
            if cell.nodes.len() != cell.cell_type.arity() {
                return None;
            }
            let coordinates = cell
                .nodes
                .iter()
                .map(|node| self.nodes.get(*node as usize).copied())
                .collect::<Option<Vec<_>>>()?;
            Some((
                cell.global_ordinal,
                cell.cell_type,
                cell_jacobian_determinants(cell.cell_type, &coordinates),
            ))
        });
        let geometry_errors =
            validate_mesh_geometry_from_jacobian_samples(&self.nodes, geometry_samples, policy)
                .err()
                .unwrap_or_default();
        errors.extend(geometry_errors.node_errors);
        if self.element_markers.len() != self.cells.len() {
            errors.push("mesh.element_markers must cover every FEM cell".to_string());
        }
        errors.extend(geometry_errors.cell_errors);

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// Validate a mesh at the boundary of an executable pipeline.
///
/// Production callers must use this entry point instead of the structural
/// [`MeshIR::validate`] check.  Strict validation rejects non-finite nodes,
/// duplicate element nodes, degenerate tetrahedra, and (by default) inverted
/// tetrahedra before the mesh can reach a planner or native ABI.
pub fn validate_mesh_for_execution(mesh: &MeshIR) -> Result<(), Vec<String>> {
    mesh.validate()?;
    mesh.validate_strict(&MeshValidationPolicy::default())
}

fn validate_cell_connectivity(
    cells: &FemConnectivityIR,
    node_count: u32,
    errors: &mut Vec<String>,
) {
    if !cells.mesh_parts.is_empty() && cells.mesh_parts.len() != cells.types.len() {
        errors.push(
            "mesh.cells.mesh_parts must be empty for legacy meshes or match mesh.cells.types length"
                .to_string(),
        );
    }
    if cells.global_ordinals.len() != cells.types.len() {
        errors.push(
            "mesh.cells.global_ordinals length must match mesh.cells.types length".to_string(),
        );
    }
    if cells
        .global_ordinals
        .iter()
        .copied()
        .collect::<BTreeSet<_>>()
        .len()
        != cells.global_ordinals.len()
    {
        errors.push("mesh.cells.global_ordinals must be unique".to_string());
    }
    validate_offsets(
        "cell",
        cells.types.len(),
        &cells.offsets,
        cells.nodes.len(),
        errors,
    );
    for (index, cell_type) in cells.types.iter().copied().enumerate() {
        validate_item_nodes(
            "cell",
            index,
            cell_type.arity(),
            cells.item_nodes(index),
            node_count,
            errors,
        );
    }
}

fn validate_facet_connectivity(
    facets: &FemFacetConnectivityIR,
    node_count: u32,
    errors: &mut Vec<String>,
) {
    if facets.global_ordinals.len() != facets.types.len() {
        errors.push(
            "mesh.facets.global_ordinals length must match mesh.facets.types length".to_string(),
        );
    }
    if facets
        .global_ordinals
        .iter()
        .copied()
        .collect::<BTreeSet<_>>()
        .len()
        != facets.global_ordinals.len()
    {
        errors.push("mesh.facets.global_ordinals must be unique".to_string());
    }
    validate_offsets(
        "facet",
        facets.types.len(),
        &facets.offsets,
        facets.nodes.len(),
        errors,
    );
    if facets.roles.len() != facets.types.len() {
        errors.push("mesh.facets.roles length must match mesh.facets.types length".to_string());
    }
    for (index, facet_type) in facets.types.iter().copied().enumerate() {
        validate_item_nodes(
            "facet",
            index,
            facet_type.arity(),
            facets.item_nodes(index),
            node_count,
            errors,
        );
    }
}

fn validate_offsets(
    kind: &str,
    item_count: usize,
    offsets: &[u32],
    connectivity_len: usize,
    errors: &mut Vec<String>,
) {
    if offsets.len() != item_count + 1 {
        errors.push(format!(
            "mesh.{kind}s.offsets length must equal {kind} count + 1"
        ));
        return;
    }
    if offsets.first().copied() != Some(0) {
        errors.push(format!("mesh.{kind}s.offsets must start at 0"));
    }
    if offsets.windows(2).any(|pair| pair[1] < pair[0]) {
        errors.push(format!("mesh.{kind}s.offsets must be monotone"));
    }
    if offsets.last().copied().map(|value| value as usize) != Some(connectivity_len) {
        errors.push(format!(
            "mesh.{kind}s.offsets must end at mesh.{kind}s.nodes length"
        ));
    }
}

fn validate_item_nodes(
    kind: &str,
    index: usize,
    expected_arity: usize,
    nodes: Option<&[u32]>,
    node_count: u32,
    errors: &mut Vec<String>,
) {
    let Some(nodes) = nodes else {
        errors.push(format!("mesh {kind} {index} has invalid CSR range"));
        return;
    };
    if nodes.len() != expected_arity {
        errors.push(format!(
            "mesh {kind} {index} has wrong arity {}; expected {expected_arity}",
            nodes.len()
        ));
    }
    if nodes.iter().any(|node| *node >= node_count) {
        errors.push(format!("mesh {kind} {index} contains invalid node index"));
    }
    if nodes.iter().copied().collect::<BTreeSet<_>>().len() != nodes.len() {
        errors.push(format!(
            "mesh {kind} {index} contains duplicate node indices"
        ));
    }
}

fn determinant3(matrix: [[f64; 3]; 3]) -> f64 {
    matrix[0][0] * (matrix[1][1] * matrix[2][2] - matrix[1][2] * matrix[2][1])
        - matrix[0][1] * (matrix[1][0] * matrix[2][2] - matrix[1][2] * matrix[2][0])
        + matrix[0][2] * (matrix[1][0] * matrix[2][1] - matrix[1][1] * matrix[2][0])
}

fn mapped_jacobian_determinant(coordinates: &[[f64; 3]], derivatives: &[[f64; 3]]) -> f64 {
    determinant3(mapped_jacobian(coordinates, derivatives))
}

fn mapped_jacobian(coordinates: &[[f64; 3]], derivatives: &[[f64; 3]]) -> [[f64; 3]; 3] {
    let mut jacobian = [[0.0; 3]; 3];
    for (coordinate, derivative) in coordinates.iter().zip(derivatives) {
        for physical_axis in 0..3 {
            for reference_axis in 0..3 {
                jacobian[physical_axis][reference_axis] +=
                    coordinate[physical_axis] * derivative[reference_axis];
            }
        }
    }
    jacobian
}

fn mapped_jacobian_scaled_jacobian(coordinates: &[[f64; 3]], derivatives: &[[f64; 3]]) -> f64 {
    let jacobian = mapped_jacobian(coordinates, derivatives);
    let denominator = (0..3)
        .map(|reference_axis| {
            (0..3)
                .map(|physical_axis| jacobian[physical_axis][reference_axis].powi(2))
                .sum::<f64>()
                .sqrt()
        })
        .product::<f64>();
    if denominator == 0.0 {
        0.0
    } else {
        determinant3(jacobian).abs() / denominator
    }
}

pub fn cell_jacobian_determinants(
    cell_type: FemCellTypeIR,
    coordinates: &[[f64; 3]],
) -> Vec<f64> {
    let q = 1.0 / 3.0_f64.sqrt();
    match cell_type {
        FemCellTypeIR::Tet4 => vec![determinant3([
            [
                coordinates[1][0] - coordinates[0][0],
                coordinates[2][0] - coordinates[0][0],
                coordinates[3][0] - coordinates[0][0],
            ],
            [
                coordinates[1][1] - coordinates[0][1],
                coordinates[2][1] - coordinates[0][1],
                coordinates[3][1] - coordinates[0][1],
            ],
            [
                coordinates[1][2] - coordinates[0][2],
                coordinates[2][2] - coordinates[0][2],
                coordinates[3][2] - coordinates[0][2],
            ],
        ])],
        FemCellTypeIR::Prism6 => [
            (1.0 / 6.0, 1.0 / 6.0, -q),
            (2.0 / 3.0, 1.0 / 6.0, -q),
            (1.0 / 6.0, 2.0 / 3.0, -q),
            (1.0 / 6.0, 1.0 / 6.0, q),
            (2.0 / 3.0, 1.0 / 6.0, q),
            (1.0 / 6.0, 2.0 / 3.0, q),
        ]
        .into_iter()
        .map(|(r, s, t)| {
            let derivatives = [
                [-(1.0 - t) / 2.0, -(1.0 - t) / 2.0, -(1.0 - r - s) / 2.0],
                [(1.0 - t) / 2.0, 0.0, -r / 2.0],
                [0.0, (1.0 - t) / 2.0, -s / 2.0],
                [-(1.0 + t) / 2.0, -(1.0 + t) / 2.0, (1.0 - r - s) / 2.0],
                [(1.0 + t) / 2.0, 0.0, r / 2.0],
                [0.0, (1.0 + t) / 2.0, s / 2.0],
            ];
            mapped_jacobian_determinant(coordinates, &derivatives)
        })
        .collect(),
        FemCellTypeIR::Pyramid5 => {
            let qt = 10.0_f64.sqrt() / 15.0;
            [
                (-q, -q, 1.0 / 3.0 - qt),
                (q, -q, 1.0 / 3.0 - qt),
                (-q, q, 1.0 / 3.0 - qt),
                (q, q, 1.0 / 3.0 - qt),
                (-q, -q, 1.0 / 3.0 + qt),
                (q, -q, 1.0 / 3.0 + qt),
                (-q, q, 1.0 / 3.0 + qt),
                (q, q, 1.0 / 3.0 + qt),
            ]
            .into_iter()
            .map(|(r, s, t)| {
                let derivatives = [
                    [
                        -(1.0 - s) * (1.0 - t) / 4.0,
                        -(1.0 - r) * (1.0 - t) / 4.0,
                        -(1.0 - r) * (1.0 - s) / 4.0,
                    ],
                    [
                        (1.0 - s) * (1.0 - t) / 4.0,
                        -(1.0 + r) * (1.0 - t) / 4.0,
                        -(1.0 + r) * (1.0 - s) / 4.0,
                    ],
                    [
                        (1.0 + s) * (1.0 - t) / 4.0,
                        (1.0 + r) * (1.0 - t) / 4.0,
                        -(1.0 + r) * (1.0 + s) / 4.0,
                    ],
                    [
                        -(1.0 + s) * (1.0 - t) / 4.0,
                        (1.0 - r) * (1.0 - t) / 4.0,
                        -(1.0 - r) * (1.0 + s) / 4.0,
                    ],
                    [0.0, 0.0, 1.0],
                ];
                mapped_jacobian_determinant(coordinates, &derivatives)
            })
            .collect()
        }
        FemCellTypeIR::Hex8 => {
            let signs = [
                [-1.0, -1.0, -1.0],
                [1.0, -1.0, -1.0],
                [1.0, 1.0, -1.0],
                [-1.0, 1.0, -1.0],
                [-1.0, -1.0, 1.0],
                [1.0, -1.0, 1.0],
                [1.0, 1.0, 1.0],
                [-1.0, 1.0, 1.0],
            ];
            [-q, q]
                .into_iter()
                .flat_map(|r| {
                    [-q, q]
                        .into_iter()
                        .flat_map(move |s| [-q, q].into_iter().map(move |t| (r, s, t)))
                })
                .map(|(r, s, t)| {
                    let derivatives = signs.map(|sign| {
                        [
                            sign[0] * (1.0 + sign[1] * s) * (1.0 + sign[2] * t) / 8.0,
                            sign[1] * (1.0 + sign[0] * r) * (1.0 + sign[2] * t) / 8.0,
                            sign[2] * (1.0 + sign[0] * r) * (1.0 + sign[1] * s) / 8.0,
                        ]
                    });
                    mapped_jacobian_determinant(coordinates, &derivatives)
                })
                .collect()
        }
    }
}

/// Return the normalized mapped-Jacobian samples used by the mixed-topology
/// quality certificate. Non-tetrahedral cells are evaluated in their native
/// isoparametric topology rather than decomposed into substitute tetrahedra.
pub fn cell_scaled_jacobians(
    cell_type: FemCellTypeIR,
    coordinates: &[[f64; 3]],
) -> Vec<f64> {
    let q = 1.0 / 3.0_f64.sqrt();
    match cell_type {
        FemCellTypeIR::Tet4 => {
            let derivatives = [
                [-1.0, -1.0, -1.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ];
            vec![mapped_jacobian_scaled_jacobian(coordinates, &derivatives)]
        }
        FemCellTypeIR::Prism6 => [
            (1.0 / 6.0, 1.0 / 6.0, -q),
            (2.0 / 3.0, 1.0 / 6.0, -q),
            (1.0 / 6.0, 2.0 / 3.0, -q),
            (1.0 / 6.0, 1.0 / 6.0, q),
            (2.0 / 3.0, 1.0 / 6.0, q),
            (1.0 / 6.0, 2.0 / 3.0, q),
        ]
        .into_iter()
        .map(|(r, s, t)| {
            let derivatives = [
                [-(1.0 - t) / 2.0, -(1.0 - t) / 2.0, -(1.0 - r - s) / 2.0],
                [(1.0 - t) / 2.0, 0.0, -r / 2.0],
                [0.0, (1.0 - t) / 2.0, -s / 2.0],
                [-(1.0 + t) / 2.0, -(1.0 + t) / 2.0, (1.0 - r - s) / 2.0],
                [(1.0 + t) / 2.0, 0.0, r / 2.0],
                [0.0, (1.0 + t) / 2.0, s / 2.0],
            ];
            mapped_jacobian_scaled_jacobian(coordinates, &derivatives)
        })
        .collect(),
        FemCellTypeIR::Pyramid5 => {
            let qt = 10.0_f64.sqrt() / 15.0;
            [
                (-q, -q, 1.0 / 3.0 - qt),
                (q, -q, 1.0 / 3.0 - qt),
                (-q, q, 1.0 / 3.0 - qt),
                (q, q, 1.0 / 3.0 - qt),
                (-q, -q, 1.0 / 3.0 + qt),
                (q, -q, 1.0 / 3.0 + qt),
                (-q, q, 1.0 / 3.0 + qt),
                (q, q, 1.0 / 3.0 + qt),
            ]
            .into_iter()
            .map(|(r, s, t)| {
                let derivatives = [
                    [
                        -(1.0 - s) * (1.0 - t) / 4.0,
                        -(1.0 - r) * (1.0 - t) / 4.0,
                        -(1.0 - r) * (1.0 - s) / 4.0,
                    ],
                    [
                        (1.0 - s) * (1.0 - t) / 4.0,
                        -(1.0 + r) * (1.0 - t) / 4.0,
                        -(1.0 + r) * (1.0 - s) / 4.0,
                    ],
                    [
                        (1.0 + s) * (1.0 - t) / 4.0,
                        (1.0 + r) * (1.0 - t) / 4.0,
                        -(1.0 + r) * (1.0 + s) / 4.0,
                    ],
                    [
                        -(1.0 + s) * (1.0 - t) / 4.0,
                        (1.0 - r) * (1.0 - t) / 4.0,
                        -(1.0 - r) * (1.0 + s) / 4.0,
                    ],
                    [0.0, 0.0, 1.0],
                ];
                mapped_jacobian_scaled_jacobian(coordinates, &derivatives)
            })
            .collect()
        }
        FemCellTypeIR::Hex8 => {
            let signs = [
                [-1.0, -1.0, -1.0],
                [1.0, -1.0, -1.0],
                [1.0, 1.0, -1.0],
                [-1.0, 1.0, -1.0],
                [-1.0, -1.0, 1.0],
                [1.0, -1.0, 1.0],
                [1.0, 1.0, 1.0],
                [-1.0, 1.0, 1.0],
            ];
            [-q, q]
                .into_iter()
                .flat_map(|r| {
                    [-q, q]
                        .into_iter()
                        .flat_map(move |s| [-q, q].into_iter().map(move |t| (r, s, t)))
                })
                .map(|(r, s, t)| {
                    let derivatives = signs.map(|sign| {
                        [
                            sign[0] * (1.0 + sign[1] * s) * (1.0 + sign[2] * t) / 8.0,
                            sign[1] * (1.0 + sign[0] * r) * (1.0 + sign[2] * t) / 8.0,
                            sign[2] * (1.0 + sign[0] * r) * (1.0 + sign[1] * s) / 8.0,
                        ]
                    });
                    mapped_jacobian_scaled_jacobian(coordinates, &derivatives)
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod mesh_validation_tests {
    use super::*;

    fn topology_fingerprint_v3_cross_language_fixture() -> MeshIR {
        let mut nodes = vec![
            [0.0, -0.0, 1.0e-7],
            [1.0e-5, 3.0e-9, 1.0e20],
            [f64::from_bits(0x3fd5_5555_5555_5555), 1.0, 2.0],
        ];
        nodes.extend((3..23).map(|index| [f64::from(index), 0.0, 0.0]));
        MeshIR {
            quadratic_geometry: None,
            mesh_name: "excluded-name".to_string(),
            nodes,
            cells: FemConnectivityIR {
                types: vec![
                    FemCellTypeIR::Tet4,
                    FemCellTypeIR::Prism6,
                    FemCellTypeIR::Pyramid5,
                    FemCellTypeIR::Hex8,
                ],
                offsets: vec![0, 4, 10, 15, 23],
                nodes: (0..23).collect(),
                global_ordinals: vec![9, 8, 7, 6],
                mesh_parts: vec![
                    FemCellMeshPartIR::Magnetic,
                    FemCellMeshPartIR::TransitionAir,
                    FemCellMeshPartIR::FarAir,
                    FemCellMeshPartIR::Magnetic,
                ],
            },
            element_markers: vec![1, 0, 0, 4],
            facets: FemFacetConnectivityIR {
                types: vec![
                    FemFacetTypeIR::Tri3,
                    FemFacetTypeIR::Quad4,
                    FemFacetTypeIR::Tri3,
                ],
                roles: vec![
                    FemFacetRoleIR::Exterior,
                    FemFacetRoleIR::MaterialInterface,
                    FemFacetRoleIR::PeriodicSeam,
                ],
                offsets: vec![0, 3, 7, 10],
                nodes: (0..10).collect(),
                global_ordinals: vec![3, 2, 1],
            },
            boundary_markers: vec![2, 3, 4],
            periodic_boundary_pairs: vec![
                MeshPeriodicBoundaryPairIR {
                    pair_id: String::new(),
                    source_marker: None,
                    destination_marker: Some(String::new()),
                    marker_a: 2,
                    marker_b: 3,
                    translation: Some([1.0e-7, -0.0, 1.0e20]),
                    tolerance: Some(3.0e-9),
                    axis_hint: Some("é".to_string()),
                    orientation: Some("prefix".to_string()),
                    pairing_policy: Some("prefix-long".to_string()),
                },
                MeshPeriodicBoundaryPairIR {
                    pair_id: "é".to_string(),
                    source_marker: Some("a".to_string()),
                    destination_marker: Some("ab".to_string()),
                    marker_a: 4,
                    marker_b: 5,
                    translation: None,
                    tolerance: None,
                    axis_hint: Some(String::new()),
                    orientation: None,
                    pairing_policy: Some(String::new()),
                },
            ],
            periodic_node_pairs: vec![
                MeshPeriodicNodePairIR {
                    pair_id: String::new(),
                    node_a: 0,
                    node_b: 1,
                },
                MeshPeriodicNodePairIR {
                    pair_id: "é".to_string(),
                    node_a: 2,
                    node_b: 3,
                },
            ],
            per_domain_quality: HashMap::new(),
        }
    }

    #[test]
    fn topology_fingerprint_v3_matches_frozen_python_si_fixture() {
        let mesh = topology_fingerprint_v3_cross_language_fixture();
        assert_eq!(
            mesh.mixed_topology_fingerprint_v3().unwrap(),
            "sha256:5728d7f6f11efc6f3d4ce4c5b098e3ea76866fd49a31088cf6692652d22c0ff6"
        );
    }

    #[test]
    fn topology_fingerprint_v3_rejects_nonfinite_and_preserves_signed_zero() {
        let mesh = topology_fingerprint_v3_cross_language_fixture();
        let baseline = mesh.mixed_topology_fingerprint_v3().unwrap();
        let mut positive_zero = mesh.clone();
        positive_zero.nodes[0][1] = 0.0;
        assert_ne!(
            positive_zero.mixed_topology_fingerprint_v3().unwrap(),
            baseline
        );
        let mut nonfinite = mesh;
        nonfinite.periodic_boundary_pairs[0].tolerance = Some(f64::INFINITY);
        assert!(nonfinite.mixed_topology_fingerprint_v3().is_err());
    }

    #[test]
    fn connectivity_round_trip_preserves_mesh_parts_and_rejects_unknown_parts() {
        let payload = serde_json::json!({
            "types": ["tet4"],
            "offsets": [0, 4],
            "nodes": [0, 1, 2, 3],
            "global_ordinals": [0],
            "mesh_parts": ["magnetic"]
        });
        let connectivity: FemConnectivityIR = serde_json::from_value(payload).unwrap();
        assert_eq!(
            serde_json::to_value(&connectivity).unwrap()["mesh_parts"],
            serde_json::json!(["magnetic"])
        );

        let unknown = serde_json::json!({
            "types": ["tet4"],
            "offsets": [0, 4],
            "nodes": [0, 1, 2, 3],
            "global_ordinals": [0],
            "mesh_parts": ["unknown_part"]
        });
        assert!(serde_json::from_value::<FemConnectivityIR>(unknown).is_err());
    }

    #[test]
    fn mesh_parts_have_exact_cell_count_and_participate_in_the_fingerprint() {
        let mut mesh = certified_airbox_mesh();
        let mut payload = serde_json::to_value(&mesh).unwrap();
        payload["cells"]["mesh_parts"] = serde_json::json!(["magnetic"]);
        mesh = serde_json::from_value(payload).unwrap();
        assert!(mesh.validate().is_err());

        let mut magnetic = certified_airbox_mesh();
        let mut magnetic_payload = serde_json::to_value(&magnetic).unwrap();
        magnetic_payload["cells"]["mesh_parts"] = serde_json::json!(["magnetic", "far_air"]);
        magnetic = serde_json::from_value(magnetic_payload).unwrap();
        let mut transition = magnetic.clone();
        let mut transition_payload = serde_json::to_value(&transition).unwrap();
        transition_payload["cells"]["mesh_parts"] =
            serde_json::json!(["transition_air", "far_air"]);
        transition = serde_json::from_value(transition_payload).unwrap();
        assert_ne!(
            magnetic.topology_fingerprint_v6(),
            transition.topology_fingerprint_v6()
        );
    }

    #[test]
    fn topology_fingerprint_matches_the_exact_python_v2_encoding() {
        let mesh: MeshIR = serde_json::from_value(serde_json::json!({
            "mesh_name": "python-parity",
            "nodes": [
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0]
            ],
            "cells": {
                "types": ["tet4"],
                "offsets": [0, 4],
                "nodes": [0, 1, 2, 3],
                "global_ordinals": [0],
                "mesh_parts": ["magnetic"]
            },
            "element_markers": [1],
            "facets": {
                "types": [],
                "roles": [],
                "offsets": [0],
                "nodes": [],
                "global_ordinals": []
            },
            "boundary_markers": [],
            "periodic_boundary_pairs": [],
            "periodic_node_pairs": [],
            "per_domain_quality": {}
        }))
        .unwrap();

        assert_eq!(
            mesh.topology_fingerprint_v6(),
            "sha256:2071f6b9a2bf468fc82296f34744b07475315a5f0d26c5b06e52b54064f474e2"
        );
    }

    #[test]
    fn topology_fingerprint_uses_the_exact_v2_domain() {
        let mesh = certified_airbox_mesh();
        assert_eq!(
            mesh.topology_fingerprint_v6(),
            "sha256:bd80117b87596ab52cb86956c1dca2eb3fd2c07d5a912602884e3a1334586d67"
        );
    }

    #[test]
    fn mixed_cells_use_complete_order_two_jacobian_rules() {
        let cases = [
            (
                FemCellTypeIR::Prism6,
                vec![
                    [1.0, 1.0, -1.0],
                    [1.0, 0.0, -1.0],
                    [0.0, 1.0, -1.0],
                    [0.0, 0.0, 1.0],
                    [1.0, 0.0, 1.0],
                    [0.0, 1.0, 1.0],
                ],
                6,
            ),
            (
                FemCellTypeIR::Pyramid5,
                vec![
                    [-1.0, 0.0, 2.0],
                    [1.0, -1.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [-1.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                8,
            ),
            (
                FemCellTypeIR::Hex8,
                vec![
                    [-1.0, -1.0, -1.0],
                    [-1.0, 0.0, 0.0],
                    [1.0, 1.0, -1.0],
                    [-1.0, 1.0, -1.0],
                    [-1.0, -1.0, 1.0],
                    [1.0, -1.0, 1.0],
                    [1.0, 1.0, 1.0],
                    [-1.0, 1.0, 1.0],
                ],
                8,
            ),
        ];
        for (cell_type, coordinates, expected_count) in cases {
            let determinants = cell_jacobian_determinants(cell_type, &coordinates);
            assert_eq!(determinants.len(), expected_count, "{cell_type:?}");
            assert!(
                determinants.iter().any(|determinant| *determinant < 0.0),
                "locally inverted {cell_type:?} must be detected"
            );
        }
    }

    #[test]
    fn strict_validation_never_panics_for_malformed_cell_arity() {
        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "malformed".to_string(),
            nodes: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            cells: FemConnectivityIR {
                types: vec![FemCellTypeIR::Tet4],
                offsets: vec![0, 3],
                nodes: vec![0, 1, 2],
                global_ordinals: vec![73],
                mesh_parts: Vec::new(),
            },
            element_markers: vec![1],
            facets: FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: HashMap::new(),
        };
        let result = std::panic::catch_unwind(|| mesh.validate_strict(&Default::default()));
        assert!(result.is_ok(), "strict validation must report, never panic");
        assert!(result.unwrap().is_err());
    }

    fn certified_airbox_mesh() -> MeshIR {
        MeshIR {
            quadratic_geometry: None,
            mesh_name: "certified-airbox".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 2.0],
            ],
            cells: FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [1, 3, 2, 4]]),
            element_markers: vec![1, 0],
            facets: FemFacetConnectivityIR::from_tri3(vec![
                [0, 1, 2],
                [0, 1, 3],
                [0, 2, 3],
                [1, 2, 4],
                [1, 3, 4],
                [2, 3, 4],
                [1, 2, 3],
            ]),
            boundary_markers: vec![99, 98, 97, 7, 7, 7, 10],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: HashMap::new(),
        }
    }

    #[test]
    fn airbox_roles_are_topology_derived_not_max_marker() {
        let roles = certified_airbox_mesh()
            .certify_airbox_boundary_roles()
            .expect("complete airbox should certify");
        assert!(roles.iter().any(|entry| {
            entry.role == BoundaryRole::GammaOut && entry.marker == 7 && entry.face_count == 3
        }));
    }

    #[test]
    fn airbox_roles_preserve_full_u32_outer_marker() {
        let mut mesh = certified_airbox_mesh();
        for marker in &mut mesh.boundary_markers {
            if *marker == 7 { *marker = u32::MAX; }
        }
        let roles = mesh.certify_airbox_boundary_roles().unwrap();
        assert!(roles.iter().any(|entry|
            entry.role == BoundaryRole::GammaOut && entry.marker == u32::MAX && entry.face_count == 3));
        let value = serde_json::to_value(&roles).unwrap();
        let roundtrip: Vec<BoundaryRoleIR> = serde_json::from_value(value).unwrap();
        assert_eq!(roundtrip, roles);
        assert!(serde_json::from_value::<BoundaryRoleIR>(serde_json::json!({
            "marker": -1, "role": "gamma_out", "face_count": 3
        })).is_err());
    }

    #[test]
    fn airbox_roles_reject_incomplete_outer_boundary() {
        let mut mesh = certified_airbox_mesh();
        let mut faces = mesh.require_tri3_boundary_faces().unwrap();
        faces.remove(5);
        mesh.facets = FemFacetConnectivityIR::from_tri3(faces);
        mesh.boundary_markers.remove(5);
        let errors = mesh
            .certify_airbox_boundary_roles()
            .expect_err("missing outer face must fail certification");
        assert!(errors
            .iter()
            .any(|error| error.contains("Gamma_out is incomplete")));
    }

    #[test]
    fn airbox_roles_reject_marker_shared_with_interface() {
        let mut mesh = certified_airbox_mesh();
        mesh.boundary_markers[6] = 7;
        let errors = mesh
            .certify_airbox_boundary_roles()
            .expect_err("shared Gamma_out/interface marker must fail certification");
        assert!(errors
            .iter()
            .any(|error| error.contains("shared with another boundary role")));
    }

    fn base_mesh(elements: Vec<[u32; 4]>) -> MeshIR {
        MeshIR {
            quadratic_geometry: None,
            mesh_name: "unit".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            element_markers: vec![1; elements.len()],
            cells: FemConnectivityIR::from_tet4(elements),
            facets: FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: HashMap::new(),
        }
    }

    #[test]
    fn validate_strict_rejects_duplicate_nodes() {
        let mesh = base_mesh(vec![[0, 1, 1, 3]]);

        let errors = mesh
            .validate_strict(&MeshValidationPolicy::default())
            .expect_err("duplicate nodes must fail strict validation");

        assert!(errors
            .iter()
            .any(|error| error.contains("duplicate node indices")));
    }

    #[test]
    fn validate_strict_rejects_zero_volume_tetra() {
        let mut mesh = base_mesh(vec![[0, 1, 2, 3]]);
        mesh.nodes[3] = [2.0, 2.0, 0.0];

        let errors = mesh
            .validate_strict(&MeshValidationPolicy::default())
            .expect_err("zero-volume tetra must fail strict validation");

        assert!(errors
            .iter()
            .any(|error| error.contains("degenerate tetra volume")));
    }

    fn mirrored_periodic_mesh() -> MeshIR {
        MeshIR {
            quadratic_geometry: None,
            mesh_name: "mirrored-periodic".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [1.0, 0.0, 1.0],
            ],
            cells: FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [3, 5, 4, 0]]),
            element_markers: vec![1, 1],
            facets: FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [3, 5, 4]]),
            boundary_markers: vec![10, 11],
            periodic_boundary_pairs: vec![MeshPeriodicBoundaryPairIR {
                pair_id: "x_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 10,
                marker_b: 11,
                translation: Some([1.0, 0.0, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("x".to_string()),
                orientation: None,
                pairing_policy: None,
            }],
            periodic_node_pairs: vec![
                MeshPeriodicNodePairIR {
                    pair_id: "x_faces".to_string(),
                    node_a: 0,
                    node_b: 3,
                },
                MeshPeriodicNodePairIR {
                    pair_id: "x_faces".to_string(),
                    node_a: 1,
                    node_b: 4,
                },
                MeshPeriodicNodePairIR {
                    pair_id: "x_faces".to_string(),
                    node_a: 2,
                    node_b: 5,
                },
            ],
            per_domain_quality: HashMap::new(),
        }
    }

    fn two_axis_periodic_nodes() -> MeshIR {
        MeshIR {
            quadratic_geometry: None,
            mesh_name: "two-axis-periodic".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 1.0, 1.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [1.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
            ],
            cells: FemConnectivityIR::empty(),
            element_markers: Vec::new(),
            facets: FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: vec![
                MeshPeriodicBoundaryPairIR {
                    pair_id: "x_faces".to_string(),
                    source_marker: None,
                    destination_marker: None,
                    marker_a: 10,
                    marker_b: 11,
                    translation: Some([1.0, 0.0, 0.0]),
                    tolerance: Some(1.0e-12),
                    axis_hint: Some("x".to_string()),
                    orientation: None,
                    pairing_policy: None,
                },
                MeshPeriodicBoundaryPairIR {
                    pair_id: "y_faces".to_string(),
                    source_marker: None,
                    destination_marker: None,
                    marker_a: 12,
                    marker_b: 13,
                    translation: Some([0.0, 1.0, 0.0]),
                    tolerance: Some(1.0e-12),
                    axis_hint: Some("y".to_string()),
                    orientation: None,
                    pairing_policy: None,
                },
            ],
            periodic_node_pairs: vec![
                MeshPeriodicNodePairIR {
                    pair_id: "x_faces".to_string(),
                    node_a: 0,
                    node_b: 4,
                },
                MeshPeriodicNodePairIR {
                    pair_id: "x_faces".to_string(),
                    node_a: 1,
                    node_b: 5,
                },
                MeshPeriodicNodePairIR {
                    pair_id: "x_faces".to_string(),
                    node_a: 2,
                    node_b: 6,
                },
                MeshPeriodicNodePairIR {
                    pair_id: "x_faces".to_string(),
                    node_a: 3,
                    node_b: 7,
                },
                MeshPeriodicNodePairIR {
                    pair_id: "y_faces".to_string(),
                    node_a: 0,
                    node_b: 1,
                },
                MeshPeriodicNodePairIR {
                    pair_id: "y_faces".to_string(),
                    node_a: 2,
                    node_b: 3,
                },
                MeshPeriodicNodePairIR {
                    pair_id: "y_faces".to_string(),
                    node_a: 4,
                    node_b: 5,
                },
                MeshPeriodicNodePairIR {
                    pair_id: "y_faces".to_string(),
                    node_a: 6,
                    node_b: 7,
                },
            ],
            per_domain_quality: HashMap::new(),
        }
    }

    fn three_axis_periodic_nodes() -> MeshIR {
        let mut mesh = two_axis_periodic_nodes();
        mesh.periodic_boundary_pairs
            .push(MeshPeriodicBoundaryPairIR {
                pair_id: "z_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 14,
                marker_b: 15,
                translation: Some([0.0, 0.0, 1.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("z".to_string()),
                orientation: None,
                pairing_policy: None,
            });
        mesh.periodic_node_pairs.extend([
            MeshPeriodicNodePairIR {
                pair_id: "z_faces".to_string(),
                node_a: 0,
                node_b: 2,
            },
            MeshPeriodicNodePairIR {
                pair_id: "z_faces".to_string(),
                node_a: 1,
                node_b: 3,
            },
            MeshPeriodicNodePairIR {
                pair_id: "z_faces".to_string(),
                node_a: 4,
                node_b: 6,
            },
            MeshPeriodicNodePairIR {
                pair_id: "z_faces".to_string(),
                node_a: 5,
                node_b: 7,
            },
        ]);
        mesh
    }

    #[test]
    fn periodic_edge_corner_closure_is_order_independent() {
        let mesh = two_axis_periodic_nodes();
        let mut first_errors = Vec::new();
        assert!(audit_edge_corner_closure(&mesh, &mut first_errors).valid);
        assert!(first_errors.is_empty());

        let mut permuted = mesh.clone();
        permuted.periodic_node_pairs.reverse();
        let mut permuted_errors = Vec::new();
        assert!(audit_edge_corner_closure(&permuted, &mut permuted_errors).valid);
        assert_eq!(permuted_errors, first_errors);
    }

    #[test]
    fn periodic_edge_corner_closure_rejects_missing_diagonal_mapping() {
        let mut mesh = two_axis_periodic_nodes();
        mesh.periodic_node_pairs
            .retain(|pair| !(pair.pair_id == "y_faces" && pair.node_a == 4));
        let mut errors = Vec::new();
        assert!(!audit_edge_corner_closure(&mesh, &mut errors).valid);
        assert!(errors
            .iter()
            .any(|error| { error.contains("edge/corner closure is incomplete") }));
    }

    #[test]
    fn periodic_edge_corner_closure_reports_three_axis_corner_classes() {
        let mesh = three_axis_periodic_nodes();
        let mut errors = Vec::new();
        let audit = audit_edge_corner_closure(&mesh, &mut errors);
        assert!(audit.valid, "unexpected closure errors: {errors:?}");
        assert_eq!(audit.edge_class_count, 0);
        assert_eq!(audit.corner_class_count, 8);
        assert_eq!(audit.max_commutation_residual_m, 0.0);
    }

    #[test]
    fn periodic_certificate_v6_accepts_mirrored_faces_and_hashes_topology() {
        let certificate = mirrored_periodic_mesh()
            .periodic_mesh_certificate_v6()
            .expect("mirrored periodic faces should certify");
        assert_eq!(certificate.schema_version, "periodic_mesh_certificate.v6");
        assert_eq!(certificate.axis_pairs.len(), 1);
        assert_eq!(certificate.axis_pairs[0].node_pair_count, 3);
        assert_eq!(certificate.axis_pairs[0].face_pair_count, 1);
        assert_eq!(certificate.edge_class_count, 0);
        assert_eq!(certificate.corner_class_count, 0);
        assert_eq!(certificate.max_commutation_residual_m, 0.0);
        assert!(certificate.boundary_topology_match);
        assert!(certificate.corner_edge_cycle_unique);
        assert!(certificate.topology_fingerprint.starts_with("sha256:"));
        assert!(certificate.marker_map_fingerprint.starts_with("sha256:"));
        assert!(certificate
            .material_realization_fingerprint
            .starts_with("sha256:"));
        assert_eq!(certificate.max_material_residual, 0.0);
    }

    #[test]
    fn periodic_certificate_v6_separates_magnetic_prefix_from_global_scalar_classes() {
        let mut mesh = mirrored_periodic_mesh();
        let node_offset = mesh.nodes.len() as u32;
        mesh.nodes.extend([
            [0.0, 2.0, 0.0],
            [0.0, 3.0, 0.0],
            [0.0, 2.0, 1.0],
            [1.0, 2.0, 0.0],
            [1.0, 3.0, 0.0],
            [1.0, 2.0, 1.0],
        ]);
        mesh.set_tet4_cells(vec![
            [0, 1, 2, 3],
            [3, 5, 4, 0],
            [6, 7, 8, 9],
            [9, 11, 10, 6],
        ]);
        mesh.element_markers = vec![1, 1, 0, 0];
        mesh.extend_tri3_facets(vec![
            [node_offset, node_offset + 1, node_offset + 2],
            [node_offset + 3, node_offset + 5, node_offset + 4],
        ])
        .unwrap();
        mesh.boundary_markers.extend([20, 21]);
        mesh.periodic_boundary_pairs
            .push(MeshPeriodicBoundaryPairIR {
                pair_id: "air_x_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 20,
                marker_b: 21,
                translation: Some([1.0, 0.0, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("x".to_string()),
                orientation: None,
                pairing_policy: None,
            });
        mesh.periodic_node_pairs.extend([
            MeshPeriodicNodePairIR {
                pair_id: "air_x_faces".to_string(),
                node_a: node_offset,
                node_b: node_offset + 3,
            },
            MeshPeriodicNodePairIR {
                pair_id: "air_x_faces".to_string(),
                node_a: node_offset + 1,
                node_b: node_offset + 4,
            },
            MeshPeriodicNodePairIR {
                pair_id: "air_x_faces".to_string(),
                node_a: node_offset + 2,
                node_b: node_offset + 5,
            },
        ]);

        let certificate = mesh.periodic_mesh_certificate_v6().unwrap();
        assert_eq!(certificate.magnetic_class_count, 3);
        assert_eq!(certificate.magnetic_pair_count, 3);
        assert_eq!(certificate.scalar_class_count, 6);
        assert_eq!(certificate.scalar_pair_count, 6);
        assert_ne!(
            certificate.magnetic_equivalence_classes_sha256,
            certificate.scalar_equivalence_classes_sha256
        );
    }

    #[test]
    fn periodic_certificate_v6_scopes_fragmented_faces_with_shared_axis_pair_id() {
        let mut mesh = mirrored_periodic_mesh();
        mesh.nodes.extend([
            [0.0, 2.0, 0.0],
            [0.0, 2.0, 1.0],
            [0.0, 3.0, 0.0],
            [1.0, 2.0, 0.0],
            [1.0, 2.0, 1.0],
            [1.0, 3.0, 0.0],
        ]);
        let mut faces = mesh.require_tri3_boundary_faces().unwrap();
        faces.extend([[6, 8, 7], [9, 10, 11]]);
        mesh.facets = FemFacetConnectivityIR::from_tri3(faces);
        mesh.boundary_markers.extend([12, 13]);
        mesh.periodic_boundary_pairs
            .push(MeshPeriodicBoundaryPairIR {
                pair_id: "x_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 12,
                marker_b: 13,
                translation: Some([1.0, 0.0, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("x".to_string()),
                orientation: None,
                pairing_policy: None,
            });
        mesh.periodic_node_pairs.extend([
            MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 6,
                node_b: 9,
            },
            MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 7,
                node_b: 10,
            },
            MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 8,
                node_b: 11,
            },
        ]);

        let certificate = mesh
            .periodic_mesh_certificate_v6()
            .expect("fragmented faces sharing an axis pair id should certify independently");
        assert_eq!(certificate.axis_pairs.len(), 2);
        assert_eq!(certificate.axis_pairs[0].node_pair_count, 3);
        assert_eq!(certificate.axis_pairs[1].node_pair_count, 3);
    }

    #[test]
    fn periodic_region_material_certificate_rejects_dg0_seam_mismatch() {
        let mesh = mirrored_periodic_mesh();
        let errors = mesh
            .periodic_mesh_certificate_v6_with_material_fields(
                Some(&[800_000.0, 801_000.0]),
                Some(&[13.0e-12, 13.0e-12]),
            )
            .expect_err("DG0 Ms mismatch must fail mirrored seam certification");
        assert!(errors
            .iter()
            .any(|error| error.contains("coefficient residual")));
    }

    #[test]
    fn periodic_region_material_certificate_records_realized_dg0_hashes() {
        let mesh = mirrored_periodic_mesh();
        let certificate = mesh
            .periodic_mesh_certificate_v6_with_material_fields(
                Some(&[800_000.0, 800_000.0]),
                Some(&[13.0e-12, 13.0e-12]),
            )
            .expect("equal DG0 material values must certify");
        assert!(certificate
            .material_realization_fingerprint
            .starts_with("sha256:"));
        assert_eq!(certificate.max_material_residual, 0.0);
    }

    #[test]
    fn periodic_region_material_certificate_rejects_nodal_seam_mismatch() {
        let mesh = mirrored_periodic_mesh();
        let errors = mesh
            .periodic_mesh_certificate_v6_with_material_and_nodal_fields(
                None,
                None,
                Some(&[
                    800_000.0, 800_000.0, 800_000.0, 801_000.0, 800_000.0, 800_000.0,
                ]),
                None,
            )
            .expect_err("nodal Ms mismatch must fail mirrored seam certification");
        assert!(errors
            .iter()
            .any(|error| error.contains("coefficient residual")));
    }

    #[test]
    fn periodic_region_material_certificate_records_nodal_material_hashes() {
        let mesh = mirrored_periodic_mesh();
        let certificate = mesh
            .periodic_mesh_certificate_v6_with_material_and_nodal_fields(
                None,
                None,
                Some(&[800_000.0; 6]),
                Some(&[13.0e-12; 6]),
            )
            .expect("equal nodal material values must certify");
        assert!(certificate
            .material_realization_fingerprint
            .starts_with("sha256:"));
        assert_eq!(certificate.max_material_residual, 0.0);
    }

    #[test]
    fn periodic_certificate_binds_authored_region_identity() {
        let mesh = mirrored_periodic_mesh();
        let certificate = mesh
            .periodic_mesh_certificate_v6()
            .expect("structural certificate should certify");
        let first = MeshIR::periodic_certificate_with_region_identity(
            certificate.clone(),
            &serde_json::json!([{"owner": "magnet", "region": "core", "marker": 1}]),
        );
        let second = MeshIR::periodic_certificate_with_region_identity(
            certificate,
            &serde_json::json!([{"owner": "magnet", "region": "shell", "marker": 1}]),
        );
        assert_ne!(first.marker_map_fingerprint, second.marker_map_fingerprint);
        assert_eq!(first.region_class_count, 1);
    }

    #[test]
    fn periodic_certificate_v6_rejects_non_bijective_face_mapping() {
        let mut mesh = mirrored_periodic_mesh();
        mesh.periodic_node_pairs[2].node_b = 4;
        let errors = mesh
            .periodic_mesh_certificate_v6()
            .expect_err("duplicate destination node must fail certificate");
        assert!(errors.iter().any(|error| error.contains("bijection")));
    }

    #[test]
    fn periodic_certificate_v6_rejects_mismatched_face_topology() {
        let mut mesh = mirrored_periodic_mesh();
        let mut faces = mesh.require_tri3_boundary_faces().unwrap();
        faces[1] = [3, 4, 5];
        mesh.facets = FemFacetConnectivityIR::from_tri3(faces);
        let errors = mesh
            .periodic_mesh_certificate_v6()
            .expect_err("wrong destination face orientation/topology must fail");
        assert!(errors
            .iter()
            .any(|error| error.contains("face topology") || error.contains("normal")));
    }

    #[test]
    fn periodic_certificate_v6_rejects_unpaired_boundary_face_node() {
        let mut mesh = mirrored_periodic_mesh();
        let mut faces = mesh.require_tri3_boundary_faces().unwrap();
        faces[0] = [0, 1, 3];
        mesh.facets = FemFacetConnectivityIR::from_tri3(faces);
        let errors = mesh
            .periodic_mesh_certificate_v6()
            .expect_err("every periodic boundary node must be represented by a pair");
        assert!(errors
            .iter()
            .any(|error| { error.contains("does not cover exactly the paired boundary faces") }));
    }

    fn mesh_quality_fixture(n_elements: u32) -> MeshQualityIR {
        let value = n_elements as f64;
        MeshQualityIR {
            n_elements,
            sicn_min: 0.1,
            sicn_max: 0.9,
            sicn_mean: 0.5,
            sicn_p5: 0.2,
            sicn_histogram: vec![n_elements],
            gamma_min: 0.15,
            gamma_mean: 0.6,
            gamma_histogram: vec![n_elements],
            volume_min: value,
            volume_max: value + 1.0,
            volume_mean: value + 0.5,
            volume_std: 0.25,
            avg_quality: 0.5,
        }
    }

    fn execution_plan_with_domain_quality(single_domain: bool) -> crate::ExecutionPlanIR {
        let mut fem = crate::FemPlanIR::default();
        fem.mesh_name = "quality-mesh".to_string();
        fem.mesh.mesh_name = "quality-mesh".to_string();
        fem.mesh
            .per_domain_quality
            .insert(0, mesh_quality_fixture(208));
        if !single_domain {
            fem.mesh
                .per_domain_quality
                .insert(1, mesh_quality_fixture(86));
        }

        crate::ExecutionPlanIR {
            common: crate::CommonPlanMeta {
                ir_version: "0.3.0".to_string(),
                requested_backend: crate::BackendTarget::Fem,
                resolved_backend: crate::BackendTarget::Fem,
                execution_mode: crate::ExecutionMode::Strict,
                material_field_plans: Vec::new(),
            },
            backend_plan: crate::BackendPlanIR::Fem(fem),
            output_plan: crate::OutputPlanIR {
                outputs: Vec::new(),
            },
            provenance: crate::ProvenancePlanIR::default(),
        }
    }

    #[test]
    fn mesh_quality_serialization_is_numeric_ordered_and_repeatable() {
        let base = MeshIR::default();
        let base_json = serde_json::to_string(&base).unwrap();
        let quality = mesh_quality_fixture(208);
        let quality_json = serde_json::to_string(&quality).unwrap();
        let expected = format!(
            "{},\"per_domain_quality\":{{\"1\":{},\"2\":{},\"10\":{}}}}}",
            &base_json[..base_json.len() - 1], quality_json, quality_json, quality_json,
        );
        for keys in [[10, 2, 1], [1, 2, 10]] {
            for _ in 0..64 {
                let mut mesh = base.clone();
                for key in keys {
                    mesh.per_domain_quality.insert(key, quality.clone());
                }
                let bytes = serde_json::to_vec(&mesh).unwrap();
                assert_eq!(bytes, expected.as_bytes());
                let decoded: MeshIR = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(serde_json::to_vec(&decoded).unwrap(), bytes);
                assert_eq!(decoded, mesh);
            }
        }
    }

    #[test]
    fn mesh_quality_serialization_preserves_empty_and_single_domain_bytes() {
        let mut mesh = MeshIR::default();
        let empty = serde_json::to_string(&mesh).unwrap();
        assert!(!empty.contains("per_domain_quality"));
        let quality = mesh_quality_fixture(208);
        let expected = format!(
            "{},\"per_domain_quality\":{{\"0\":{}}}}}",
            &empty[..empty.len() - 1], serde_json::to_string(&quality).unwrap(),
        );
        mesh.per_domain_quality.insert(0, quality);
        assert_eq!(serde_json::to_string(&mesh).unwrap(), expected);
    }

    #[test]
    fn mesh_quality_serialization_retains_topology_and_quality_changes() {
        let mut mesh = base_mesh(vec![[0, 1, 2, 3]]);
        mesh.per_domain_quality.insert(0, mesh_quality_fixture(208));
        mesh.per_domain_quality.insert(1, mesh_quality_fixture(86));
        let original = serde_json::to_vec(&mesh).unwrap();
        let mut moved = mesh.clone();
        moved.nodes[0][0] += 1.0;
        assert_ne!(serde_json::to_vec(&moved).unwrap(), original);
        let mut changed_quality = mesh;
        changed_quality.per_domain_quality.get_mut(&1).unwrap().n_elements += 1;
        assert_ne!(serde_json::to_vec(&changed_quality).unwrap(), original);
    }

    #[test]
    fn execution_plan_domain_quality_round_trips_through_json_text_and_value() {
        let expected = execution_plan_with_domain_quality(false);
        let encoded = serde_json::to_string(&expected).expect("execution plan serializes");

        let from_text =
            serde_json::from_str::<crate::ExecutionPlanIR>(&encoded).expect(
                "serialized execution plan must deserialize through the tagged backend plan",
            );
        assert_eq!(from_text, expected);

        let value = serde_json::to_value(&expected).expect("execution plan becomes JSON value");
        let from_value =
            serde_json::from_value::<crate::ExecutionPlanIR>(value).expect(
                "JSON value execution plan must deserialize through the tagged backend plan",
            );
        assert_eq!(from_value, expected);
    }

    #[test]
    fn execution_plan_domain_quality_rejects_invalid_and_noncanonical_keys() {
        let expected = execution_plan_with_domain_quality(true);
        let quality = serde_json::to_value(mesh_quality_fixture(208)).unwrap();

        for key in ["not-a-number", "4294967296", "00"] {
            let mut value = serde_json::to_value(&expected).unwrap();
            let mut quality_map = serde_json::Map::new();
            quality_map.insert(key.to_string(), quality.clone());
            value["backend_plan"]["mesh"]["per_domain_quality"] =
                serde_json::Value::Object(quality_map);

            let error = serde_json::from_value::<crate::ExecutionPlanIR>(value)
                .expect_err("invalid per-domain quality key must fail closed");
            assert!(
                error.to_string().contains("per_domain_quality key"),
                "unexpected error for key {key}: {error}"
            );
        }
    }

    #[test]
    fn execution_plan_domain_quality_rejects_duplicate_numeric_keys() {
        let expected = execution_plan_with_domain_quality(true);
        let quality = serde_json::to_string(&mesh_quality_fixture(208)).unwrap();
        let encoded = serde_json::to_string(&expected).unwrap();
        let single = format!("\"per_domain_quality\":{{\"0\":{quality}}}");
        let duplicate = format!(
            "\"per_domain_quality\":{{\"0\":{quality},\"0\":{quality}}}"
        );
        assert!(
            encoded.contains(&single),
            "single quality fixture must have a stable serialized anchor"
        );

        let duplicate = encoded.replacen(&single, &duplicate, 1);
        let error = serde_json::from_str::<crate::ExecutionPlanIR>(&duplicate)
            .expect_err("duplicate numeric quality keys must fail closed");
        assert!(
            error
                .to_string()
                .contains("duplicate per_domain_quality numeric key"),
            "unexpected duplicate-key error: {error}"
        );
    }

    #[test]
    fn validate_strict_rejects_inverted_tetra() {
        let mesh = base_mesh(vec![[0, 1, 3, 2]]);

        let errors = mesh
            .validate_strict(&MeshValidationPolicy::default())
            .expect_err("inverted tetra must fail strict validation");

        assert!(errors
            .iter()
            .any(|error| error.contains("negative tetra orientation")));
    }
}
