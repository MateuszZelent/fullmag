use fullmag_fdm_demag::{
    ActiveMaskIdentity, CommonTransformLayout, ConvolutionMode, FdmLayerDescriptor, GridGeometry,
    KernelAdmissionModel, KernelCatalogSpec, KernelMemoryAccounting, KernelPrecision,
    TensorRepresentation, TransferKind,
};
use fullmag_ir::{
    AxisBoundary, BackendPlanIR, BackendTarget, CommonPlanMeta, ConstraintActivationIR,
    DiscretizationHintsIR, EnergyTermIR, ExchangeBoundaryCondition, ExchangeCouplingModeIR,
    ExecutionPlanIR, ExecutionPrecision, FdmDemagPeriodicityIR, FdmEigenPlanIR, FdmFftPlanIR,
    FdmFrequencyResponsePlanIR, FdmGridCertificateIR, FdmLayerPlanIR, FdmMaterialIR,
    FdmMultilayerPlanIR, FdmMultilayerSummaryIR, FdmPlanIR, FdmPrecisionPolicyIR,
    FrozenReferencePolicyIR, GeometryEntryIR, GridDimensions, InitialMagnetizationIR,
    IntegratorChoice, OutputPlanIR, ProblemIR, ProvenancePlanIR, RegionFrameIR, RegionShapeIR,
    RelaxationAlgorithmIR, SeedPolicy, SelectionMembershipPolicyIR, StudyIR, ThermalSeedConfig,
    TimeDependenceIR, IR_VERSION,
};
use std::collections::{BTreeMap, BTreeSet};

use crate::antenna_zeeman::{has_prescribed_zeeman_mask_source, resolve_prescribed_zeeman_masks};
use crate::current_transport::{
    resolve_current_transports, resolve_fdm_gpu_charge_transports_with_active_graph,
    CurrentTransportExecutableLane,
};
use crate::error::PlanError;
use crate::geometry::{
    cell_for_magnet, checked_fdm_grid_cost, extract_multilayer_geometry, fdm_default_cell,
    ir_to_shape, shape_local_bounds, validate_realized_grid, voxelize_shape, GeometryShape,
    LoweredBody, FDM_GRID_ESTIMATED_BYTES_PER_CELL,
};
use crate::magnetization_textures::TextureSamplePoint;
use crate::magnetization_textures_v2::sample_preset_texture_versioned_with_bounds;
use crate::mesh::{
    set_texture_sample_region_positions, shape_texture_region_center_in_object_space,
};
use crate::oersted::{resolve_fdm_oersted_term, ResolvedOerstedTerm};
use crate::region_conflict::{resolve_region_conflict, RegionConflictCandidate};
use crate::region_textures::sample_region_initial_on_mask_with_bounds;
use crate::selection::geometry::{
    contains_point, geometry_entry_bounds, normalize_axis, object_region_bounds_in_object_space,
    AffineTransform3,
};
use crate::selection::{
    compile_fdm_frozen_spins, compile_fdm_points_frozen_spins, FdmFrozenSpinsDomain,
    FrozenSpinsCompileRequest, ResolvedFrozenSpinsReference, SelectionDofMembership,
};
use crate::spin_torque::{
    resolve_legacy_spin_torque, resolve_sot_fields, SpinTorqueExecutableLane,
};
use crate::util::{
    active_stage_id, generate_random_unit_vectors, runtime_device_request, runtime_requests_cuda,
    GRID_TOLERANCE, MU0,
};

use crate::validate::{
    planned_study_controls, validate_eigen_outputs, validate_executable_outputs,
    validate_executable_outputs_with_mtj, validate_frequency_response_outputs,
    validate_grid_asset_cell_size,
};
use crate::{BoundaryMembership, GeometryPredicate};

fn resolve_precision_policy(problem: &ProblemIR) -> Result<FdmPrecisionPolicyIR, PlanError> {
    let policy = problem
        .backend_policy
        .fdm_precision_policy
        .clone()
        .unwrap_or_else(|| {
            FdmPrecisionPolicyIR::resolve(problem.backend_policy.execution_precision)
        });
    policy
        .validate_for(problem.backend_policy.execution_precision)
        .map_err(|reason| PlanError {
            reasons: vec![format!(
                "FDM precision policy is not a qualified realization: {reason}"
            )],
        })?;
    Ok(policy)
}

fn plan_fdm_fft(
    problem: &ProblemIR,
    enable_demag: bool,
    errors: &mut Vec<String>,
) -> Option<FdmFftPlanIR> {
    let policy = problem
        .backend_policy
        .discretization_hints
        .as_ref()
        .and_then(|hints| hints.fdm.as_ref())
        .and_then(|fdm| fdm.demag.as_ref());
    if let Some(policy) = policy {
        if let Err(reasons) = policy.validate() {
            errors.extend(reasons);
        }
    }
    let requested = policy
        .map(|policy| policy.fft_backend.as_str())
        .unwrap_or("auto");

    if !enable_demag {
        if requested != "auto" {
            errors.push(format!(
                "fdm.demag.fft_backend='{requested}' requires an active demag interaction"
            ));
        }
        return None;
    }

    match requested {
        "fftw" | "mkl" => errors.push(format!(
            "fdm.demag.fft_backend='{requested}' is not available in this build; qualified FDM FFT backends are rustfft on CPU and cufft on CUDA"
        )),
        "rustfft" if matches!(runtime_device_request(problem), Some("cuda" | "gpu")) => {
            errors.push(
                "fdm.demag.fft_backend='rustfft' is incompatible with an explicit CUDA device request"
                    .to_string(),
            );
        }
        "cufft" if matches!(runtime_device_request(problem), Some("cpu")) => {
            errors.push(
                "fdm.demag.fft_backend='cufft' is incompatible with an explicit CPU device request"
                    .to_string(),
            );
        }
        _ => {}
    }

    Some(FdmFftPlanIR {
        requested_backend: requested.to_string(),
    })
}

/// Calculate the full host tensor payload required by the multilayer ABI v2.
///
/// ABI v2 materializes one six-component `complex<f64>` tensor for every
/// ordered layer pair. `estimated_unique_kernels` remains reuse telemetry and
/// must not be used as an allocation estimate.
pub fn checked_multilayer_pair_kernel_footprint(
    common_cells: [u32; 3],
    layer_count: usize,
) -> Result<u64, PlanError> {
    let requested_counts = format!(
        "[{},{},{}]",
        common_cells[0], common_cells[1], common_cells[2]
    );
    let padded_cells = common_cells.into_iter().try_fold(1_u64, |acc, cells| {
        let cells = u64::try_from(cells).map_err(|_| PlanError {
            reasons: vec![format!(
                "multilayer_convolution padded cell conversion failed: requested_counts={requested_counts}"
            )],
        })?;
        let padded_axis = cells.checked_mul(2).ok_or_else(|| PlanError {
            reasons: vec![format!(
                "multilayer_convolution padded cell count overflow: requested_counts={requested_counts}"
            )],
        })?;
        acc.checked_mul(padded_axis).ok_or_else(|| PlanError {
            reasons: vec![format!(
                "multilayer_convolution padded cell count overflow: requested_counts={requested_counts}"
            )],
        })
    })?;
    let layer_count_u64 = u64::try_from(layer_count).map_err(|_| PlanError {
        reasons: vec![format!(
            "multilayer_convolution layer count conversion failed: layer_count={layer_count}"
        )],
    })?;
    let pair_kernel_count = layer_count_u64
        .checked_mul(layer_count_u64)
        .ok_or_else(|| PlanError {
            reasons: vec![format!(
                "multilayer_convolution pair kernel count overflow: layer_count={layer_count}"
            )],
        })?;
    let abi_v2_pair_limit = u64::try_from(u32::MAX).map_err(|_| PlanError {
        reasons: vec!["multilayer_convolution ABI v2 pair limit conversion failed".to_string()],
    })?;
    if pair_kernel_count > abi_v2_pair_limit {
        return Err(PlanError {
            reasons: vec![format!(
                "multilayer_convolution pair kernel count exceeds ABI v2 u32 limit: layer_count={layer_count} pair_kernel_count={pair_kernel_count} max_pair_kernel_count={abi_v2_pair_limit}"
            )],
        });
    }
    padded_cells
        .checked_mul(6)
        .and_then(|bytes| bytes.checked_mul(16))
        .and_then(|bytes| bytes.checked_mul(pair_kernel_count))
        .ok_or_else(|| PlanError {
            reasons: vec![format!(
                "multilayer_convolution kernel payload byte overflow: requested_counts={requested_counts} layer_count={layer_count}"
            )],
        })
}

/// Shared planner/runtime resolution of the canonical multilayer kernel catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedMultilayerKernelMemory {
    pub catalog: KernelCatalogSpec,
    pub accounting: KernelMemoryAccounting,
    pub common_grid_bytes: u64,
    pub native_grid_bytes: u64,
    pub aggregate_bytes: u64,
}

pub fn checked_multilayer_aggregate_memory_bytes(
    common_grid_bytes: u64,
    native_grid_bytes: u64,
    kernel_bytes: u64,
) -> Result<u64, PlanError> {
    let aggregate_bytes = common_grid_bytes
        .checked_add(native_grid_bytes)
        .and_then(|bytes| bytes.checked_add(kernel_bytes))
        .ok_or_else(|| PlanError {
            reasons: vec![
                "multilayer_convolution aggregate memory overflow before allocation".to_string(),
            ],
        })?;
    if aggregate_bytes > crate::FDM_GRID_MAX_BYTES {
        return Err(PlanError {
            reasons: vec![format!(
                "multilayer_convolution aggregate memory budget exceeded: common_grid_bytes={common_grid_bytes} native_grid_bytes={native_grid_bytes} kernel_bytes={kernel_bytes} estimated_bytes={aggregate_bytes} max_bytes={}",
                crate::FDM_GRID_MAX_BYTES
            )],
        });
    }
    Ok(aggregate_bytes)
}

pub fn resolve_multilayer_kernel_memory(
    mode: &str,
    common_cells: [u32; 3],
    layers: &[FdmLayerPlanIR],
    precision: ExecutionPrecision,
    demag_enabled: bool,
    admission_model: KernelAdmissionModel,
) -> Result<ResolvedMultilayerKernelMemory, PlanError> {
    let mode = match mode {
        "two_d_stack" => ConvolutionMode::TwoDStack,
        "three_d" => ConvolutionMode::ThreeD,
        other => {
            return Err(PlanError {
                reasons: vec![format!(
                    "unsupported multilayer kernel catalog mode '{other}'"
                )],
            });
        }
    };
    let common_cells = common_cells.map(|value| value as usize);
    if common_cells.contains(&0) || (mode == ConvolutionMode::TwoDStack && common_cells[2] != 1) {
        return Err(PlanError {
            reasons: vec![format!(
                "invalid multilayer kernel catalog common grid {common_cells:?} for mode {mode:?}"
            )],
        });
    }
    let mut fft_shape = [0_usize; 3];
    for axis in 0..3 {
        fft_shape[axis] = common_cells[axis].checked_mul(2).ok_or_else(|| PlanError {
            reasons: vec!["multilayer kernel FFT shape overflow".to_string()],
        })?;
    }
    if mode == ConvolutionMode::TwoDStack {
        fft_shape[2] = 1;
    }
    let fft_samples = fft_shape.into_iter().try_fold(1_usize, |product, value| {
        product.checked_mul(value).ok_or_else(|| PlanError {
            reasons: vec!["multilayer kernel FFT normalization overflow".to_string()],
        })
    })?;
    let layout = CommonTransformLayout::for_pair(
        common_cells,
        common_cells,
        mode,
        [0; 3],
        [0; 3],
        [0; 3],
        common_cells,
        fft_shape,
        1.0 / fft_samples as f64,
    )
    .map_err(|error| PlanError {
        reasons: vec![format!(
            "invalid multilayer kernel transform layout: {error}"
        )],
    })?;
    let descriptors = layers
        .iter()
        .map(|layer| {
            let native = GridGeometry::new(
                layer.native_origin,
                layer.native_grid.map(|value| value as usize),
                layer.native_cell_size,
            )?;
            let scratch = GridGeometry::new(
                layer.convolution_origin,
                layer.convolution_grid.map(|value| value as usize),
                layer.convolution_cell_size,
            )?;
            let active_mask = layer
                .native_active_mask
                .as_deref()
                .map(ActiveMaskIdentity::from_mask)
                .unwrap_or_else(ActiveMaskIdentity::all_active);
            let transfer = match layer.transfer_kind.as_str() {
                "identity" => TransferKind::Identity,
                "push_pull" => TransferKind::PushPull,
                other => {
                    return Err(fullmag_fdm_demag::DescriptorError::Invalid(format!(
                        "layer '{}' has unsupported transfer_kind '{other}'",
                        layer.layer_id
                    )));
                }
            };
            FdmLayerDescriptor::new(
                layer.layer_id.clone(),
                layer.object_id.clone(),
                native,
                scratch,
                mode,
                active_mask,
                transfer,
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| PlanError {
            reasons: vec![format!(
                "invalid multilayer kernel layer descriptor: {error}"
            )],
        })?;
    let kernel_precision = match precision {
        ExecutionPrecision::Single => KernelPrecision::F32,
        ExecutionPrecision::Double => KernelPrecision::F64,
    };
    let catalog = KernelCatalogSpec::build_for_layers_with_layout(
        &descriptors,
        &layout,
        TensorRepresentation::FullComplex,
        kernel_precision,
    )
    .map_err(|error| PlanError {
        reasons: vec![format!("invalid multilayer kernel catalog: {error}")],
    })?;
    let accounting = KernelMemoryAccounting::for_catalog(
        &catalog,
        &layout,
        common_cells,
        demag_enabled,
        admission_model,
    )
    .map_err(|error| PlanError {
        reasons: vec![format!(
            "invalid multilayer kernel memory accounting: {error}"
        )],
    })?;
    let common_grid_bytes = checked_fdm_grid_cost(
        common_cells.map(|value| value as u32),
        FDM_GRID_ESTIMATED_BYTES_PER_CELL,
    )?
    .estimated_bytes;
    let native_grid_bytes = layers.iter().try_fold(0_u64, |bytes, layer| {
        let layer_bytes =
            checked_fdm_grid_cost(layer.native_grid, FDM_GRID_ESTIMATED_BYTES_PER_CELL)?
                .estimated_bytes;
        bytes.checked_add(layer_bytes).ok_or_else(|| PlanError {
            reasons: vec![
                "multilayer_convolution native-grid aggregate memory overflow".to_string(),
            ],
        })
    })?;
    let aggregate_bytes = checked_multilayer_aggregate_memory_bytes(
        common_grid_bytes,
        native_grid_bytes,
        accounting.admission_bytes,
    )
    .map_err(|error| PlanError {
        reasons: error
            .reasons
            .into_iter()
            .map(|reason| {
                format!(
                    "admission_model={} {reason}",
                    accounting.admission_model.as_str()
                )
            })
            .collect(),
    })?;
    let catalog = if admission_model == KernelAdmissionModel::CudaNativeSingleGrid {
        KernelCatalogSpec {
            keys: Vec::new(),
            pair_bindings: Vec::new(),
        }
    } else {
        catalog
    };
    Ok(ResolvedMultilayerKernelMemory {
        catalog,
        accounting,
        common_grid_bytes,
        native_grid_bytes,
        aggregate_bytes,
    })
}

fn grid_sample_points(
    grid_cells: [u32; 3],
    cell_size: [f64; 3],
    origin: [f64; 3],
    owner_translation: [f64; 3],
    active_mask: Option<&Vec<bool>>,
) -> Vec<TextureSamplePoint> {
    let nx = grid_cells[0] as usize;
    let ny = grid_cells[1] as usize;
    let nz = grid_cells[2] as usize;
    let capacity = checked_fdm_grid_cost(grid_cells, FDM_GRID_ESTIMATED_BYTES_PER_CELL)
        .ok()
        .and_then(|cost| usize::try_from(cost.cells).ok())
        .unwrap_or(0);
    let mut points = Vec::with_capacity(capacity);
    assert!(
        owner_translation
            .iter()
            .all(|component| component.is_finite()),
        "validated FDM owner translation must contain only finite components"
    );
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let idx = x + nx * (y + ny * z);
                let world =
                    resolved_fdm_cell_center([x as u32, y as u32, z as u32], cell_size, origin);
                let object = std::array::from_fn(|axis| world[axis] - owner_translation[axis]);
                points.push(TextureSamplePoint {
                    position_world: world,
                    position_object: object,
                    position_region: None,
                    active: active_mask.map(|mask| mask[idx]).unwrap_or(true),
                });
            }
        }
    }
    points
}

fn fdm_material_sampling(
    cell_size: [f64; 3],
    active_mask: Option<&[bool]>,
) -> crate::material::MaterialSampling<'_> {
    let minimum_positive_cell_size = cell_size
        .into_iter()
        .filter(|value| value.is_finite() && *value > 0.0)
        .fold(f64::INFINITY, f64::min);
    crate::material::MaterialSampling::Cells {
        spacing: minimum_positive_cell_size,
        active_mask,
    }
}

/// Validate the exchange stiffness used by the rotated-interfacial-DMI
/// natural boundary condition.  A zero Aex is legal in the bulk, but the
/// boundary stencil is only well-defined when every active cell touching an
/// open or active-mask boundary has a strictly positive resolved Aex.
fn validate_rotated_dmi_boundary_exchange_stiffness(
    problem: &ProblemIR,
    grid_cells: [u32; 3],
    active_mask: Option<&[bool]>,
    aex_field: Option<&[f64]>,
    uniform_aex: f64,
) -> Result<(), String> {
    let dimensions = [
        usize::try_from(grid_cells[0]).map_err(|_| {
            format!(
                "RotatedInterfacialDmi cannot validate boundary Aex for grid {:?}: cell count is not addressable",
                grid_cells
            )
        })?,
        usize::try_from(grid_cells[1]).map_err(|_| {
            format!(
                "RotatedInterfacialDmi cannot validate boundary Aex for grid {:?}: cell count is not addressable",
                grid_cells
            )
        })?,
        usize::try_from(grid_cells[2]).map_err(|_| {
            format!(
                "RotatedInterfacialDmi cannot validate boundary Aex for grid {:?}: cell count is not addressable",
                grid_cells
            )
        })?,
    ];
    let [nx, ny, nz] = dimensions;
    let Some(cell_count) = nx.checked_mul(ny).and_then(|count| count.checked_mul(nz)) else {
        return Err(format!(
            "RotatedInterfacialDmi cannot validate boundary Aex for grid {:?}: cell count overflows the host index type",
            grid_cells
        ));
    };
    if cell_count == 0 {
        return Err(format!(
            "RotatedInterfacialDmi cannot validate boundary Aex for empty grid {:?}",
            grid_cells
        ));
    }
    if let Some(mask) = active_mask {
        if mask.len() != cell_count {
            return Err(format!(
                "RotatedInterfacialDmi boundary Aex validation received active mask length {}, expected {}",
                mask.len(),
                cell_count
            ));
        }
    }
    if let Some(field) = aex_field {
        if field.len() != cell_count {
            return Err(format!(
                "RotatedInterfacialDmi boundary Aex validation received resolved Aex field length {}, expected {}",
                field.len(),
                cell_count
            ));
        }
    }

    let periodic_axes = problem
        .pbc
        .as_ref()
        .map(|pbc| std::array::from_fn(|axis| matches!(pbc.axes[axis], AxisBoundary::Periodic)))
        .unwrap_or([false; 3]);
    let strides = [1, nx, nx * ny];
    let dimensions = [nx, ny, nz];

    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let coordinates = [x, y, z];
                let index = x + nx * (y + ny * z);
                if active_mask.is_some_and(|mask| !mask[index]) {
                    continue;
                }

                let mut touches_boundary = false;
                // The rotated-interfacial-DMI natural boundary term is defined
                // on the film-plane (x/y) faces.  An open z face is the film
                // surface, not an in-plane exchange stencil boundary, so it
                // must not force a positive Aex value for this check.
                for axis in 0..2 {
                    let coordinate = coordinates[axis];
                    let dimension = dimensions[axis];
                    let stride = strides[axis];

                    if coordinate == 0 {
                        if periodic_axes[axis] {
                            let neighbor = index + (dimension - 1) * stride;
                            if active_mask.is_some_and(|mask| !mask[neighbor]) {
                                touches_boundary = true;
                            }
                        } else {
                            touches_boundary = true;
                        }
                    } else if active_mask.is_some_and(|mask| !mask[index - stride]) {
                        touches_boundary = true;
                    }

                    if coordinate + 1 == dimension {
                        if periodic_axes[axis] {
                            let neighbor = index - (dimension - 1) * stride;
                            if active_mask.is_some_and(|mask| !mask[neighbor]) {
                                touches_boundary = true;
                            }
                        } else {
                            touches_boundary = true;
                        }
                    } else if active_mask.is_some_and(|mask| !mask[index + stride]) {
                        touches_boundary = true;
                    }
                }

                if touches_boundary {
                    let aex = aex_field.map(|field| field[index]).unwrap_or(uniform_aex);
                    if !(aex.is_finite() && aex > 0.0) {
                        return Err(format!(
                            "RotatedInterfacialDmi with open or active-mask boundaries requires strictly positive resolved Aex on every active boundary cell; found resolved Aex={aex:.6e} at cell [{x}, {y}, {z}]"
                        ));
                    }
                }
            }
        }
    }

    Ok(())
}

pub(crate) fn resolved_fdm_cell_centers(
    grid_cells: [u32; 3],
    cell_size: [f64; 3],
    origin: [f64; 3],
) -> Vec<[f64; 3]> {
    let mut points = Vec::with_capacity(grid_cells.into_iter().fold(1_usize, |product, count| {
        product.saturating_mul(count as usize)
    }));
    for z in 0..grid_cells[2] {
        for y in 0..grid_cells[1] {
            for x in 0..grid_cells[0] {
                points.push(resolved_fdm_cell_center([x, y, z], cell_size, origin));
            }
        }
    }
    points
}

fn resolved_fdm_cell_center(index: [u32; 3], cell_size: [f64; 3], origin: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|axis| origin[axis] + (f64::from(index[axis]) + 0.5) * cell_size[axis])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BodyOverlap {
    Disjoint,
    Overlapping,
    Indeterminate,
}

fn positive_interval_overlap(left: (f64, f64), right: (f64, f64)) -> bool {
    left.0 < right.1 && right.0 < left.1
}

fn native_bounds_overlap(left: &LoweredBody, right: &LoweredBody) -> bool {
    (0..3).all(|axis| {
        positive_interval_overlap(
            (
                left.native_origin[axis],
                left.native_origin[axis] + left.bounding_size[axis],
            ),
            (
                right.native_origin[axis],
                right.native_origin[axis] + right.bounding_size[axis],
            ),
        )
    })
}

fn is_z_axis(axis: [f64; 3]) -> bool {
    axis[0].abs() <= 64.0 * f64::EPSILON
        && axis[1].abs() <= 64.0 * f64::EPSILON
        && (axis[2].abs() - 1.0).abs() <= 64.0 * f64::EPSILON
}

fn squared_distance_to_interval(value: f64, interval: (f64, f64)) -> f64 {
    if value < interval.0 {
        (interval.0 - value).powi(2)
    } else if value > interval.1 {
        (value - interval.1).powi(2)
    } else {
        0.0
    }
}

fn rectangle_circle_overlap(
    rectangle_center: [f64; 3],
    rectangle_size: [f64; 3],
    circle_center: [f64; 3],
    radius: f64,
) -> bool {
    let dx = squared_distance_to_interval(
        circle_center[0],
        (
            rectangle_center[0] - rectangle_size[0] * 0.5,
            rectangle_center[0] + rectangle_size[0] * 0.5,
        ),
    );
    let dy = squared_distance_to_interval(
        circle_center[1],
        (
            rectangle_center[1] - rectangle_size[1] * 0.5,
            rectangle_center[1] + rectangle_size[1] * 0.5,
        ),
    );
    dx + dy < radius * radius
}

fn multilayer_body_overlap(left: &LoweredBody, right: &LoweredBody) -> BodyOverlap {
    if !native_bounds_overlap(left, right) {
        return BodyOverlap::Disjoint;
    }
    let left_shape = &left.overlap_geometry.shape;
    let right_shape = &right.overlap_geometry.shape;
    let left_center = left.overlap_geometry.translation;
    let right_center = right.overlap_geometry.translation;
    match (left_shape, right_shape) {
        (GeometryShape::Box { size: left_size }, GeometryShape::Box { size: right_size }) => {
            let overlaps = (0..3).all(|axis| {
                positive_interval_overlap(
                    (
                        left_center[axis] - left_size[axis] * 0.5,
                        left_center[axis] + left_size[axis] * 0.5,
                    ),
                    (
                        right_center[axis] - right_size[axis] * 0.5,
                        right_center[axis] + right_size[axis] * 0.5,
                    ),
                )
            });
            if overlaps {
                BodyOverlap::Overlapping
            } else {
                BodyOverlap::Disjoint
            }
        }
        (
            GeometryShape::Sphere {
                radius: left_radius,
            },
            GeometryShape::Sphere {
                radius: right_radius,
            },
        ) => {
            let squared_distance = (0..3)
                .map(|axis| (left_center[axis] - right_center[axis]).powi(2))
                .sum::<f64>();
            if squared_distance < (left_radius + right_radius).powi(2) {
                BodyOverlap::Overlapping
            } else {
                BodyOverlap::Disjoint
            }
        }
        (GeometryShape::Box { size }, GeometryShape::Sphere { radius })
        | (GeometryShape::Sphere { radius }, GeometryShape::Box { size }) => {
            let (box_center, sphere_center) = if matches!(left_shape, GeometryShape::Box { .. }) {
                (left_center, right_center)
            } else {
                (right_center, left_center)
            };
            let squared_distance = (0..3)
                .map(|axis| {
                    squared_distance_to_interval(
                        sphere_center[axis],
                        (
                            box_center[axis] - size[axis] * 0.5,
                            box_center[axis] + size[axis] * 0.5,
                        ),
                    )
                })
                .sum::<f64>();
            if squared_distance < radius.powi(2) {
                BodyOverlap::Overlapping
            } else {
                BodyOverlap::Disjoint
            }
        }
        (
            GeometryShape::Cylinder {
                radius: left_radius,
                height: left_height,
                axis: left_axis,
            },
            GeometryShape::Cylinder {
                radius: right_radius,
                height: right_height,
                axis: right_axis,
            },
        ) if is_z_axis(*left_axis) && is_z_axis(*right_axis) => {
            if !positive_interval_overlap(
                (
                    left_center[2] - left_height * 0.5,
                    left_center[2] + left_height * 0.5,
                ),
                (
                    right_center[2] - right_height * 0.5,
                    right_center[2] + right_height * 0.5,
                ),
            ) {
                return BodyOverlap::Disjoint;
            }
            let squared_xy_distance = (left_center[0] - right_center[0]).powi(2)
                + (left_center[1] - right_center[1]).powi(2);
            if squared_xy_distance < (left_radius + right_radius).powi(2) {
                BodyOverlap::Overlapping
            } else {
                BodyOverlap::Disjoint
            }
        }
        (
            GeometryShape::Box { size },
            GeometryShape::Cylinder {
                radius,
                height,
                axis,
            },
        )
        | (
            GeometryShape::Cylinder {
                radius,
                height,
                axis,
            },
            GeometryShape::Box { size },
        ) if is_z_axis(*axis) => {
            let (box_center, cylinder_center) = if matches!(left_shape, GeometryShape::Box { .. }) {
                (left_center, right_center)
            } else {
                (right_center, left_center)
            };
            let z_overlaps = positive_interval_overlap(
                (box_center[2] - size[2] * 0.5, box_center[2] + size[2] * 0.5),
                (
                    cylinder_center[2] - height * 0.5,
                    cylinder_center[2] + height * 0.5,
                ),
            );
            if z_overlaps && rectangle_circle_overlap(box_center, *size, cylinder_center, *radius) {
                BodyOverlap::Overlapping
            } else {
                BodyOverlap::Disjoint
            }
        }
        (
            GeometryShape::Sphere {
                radius: sphere_radius,
            },
            GeometryShape::Cylinder {
                radius,
                height,
                axis,
            },
        )
        | (
            GeometryShape::Cylinder {
                radius,
                height,
                axis,
            },
            GeometryShape::Sphere {
                radius: sphere_radius,
            },
        ) if is_z_axis(*axis) => {
            let (sphere_center, cylinder_center) =
                if matches!(left_shape, GeometryShape::Sphere { .. }) {
                    (left_center, right_center)
                } else {
                    (right_center, left_center)
                };
            let radial_distance = ((sphere_center[0] - cylinder_center[0]).powi(2)
                + (sphere_center[1] - cylinder_center[1]).powi(2))
            .sqrt()
                - radius;
            let axial_distance = (sphere_center[2] - cylinder_center[2]).abs() - height * 0.5;
            let squared_distance =
                radial_distance.max(0.0).powi(2) + axial_distance.max(0.0).powi(2);
            if squared_distance < sphere_radius.powi(2) {
                BodyOverlap::Overlapping
            } else {
                BodyOverlap::Disjoint
            }
        }
        _ => BodyOverlap::Indeterminate,
    }
}

fn resolve_static_external_field_map(
    problem: &ProblemIR,
    n_cells: usize,
) -> Result<Option<Vec<[f64; 3]>>, PlanError> {
    let Some((id, field_b_t)) = problem.energy_terms.iter().find_map(|term| match term {
        EnergyTermIR::StaticFieldMap { id, field_b_t } => Some((id.as_str(), field_b_t)),
        _ => None,
    }) else {
        return Ok(None);
    };
    if problem
        .energy_terms
        .iter()
        .filter(|term| matches!(term, EnergyTermIR::StaticFieldMap { .. }))
        .count()
        != 1
    {
        return Err(PlanError {
            reasons: vec![
                "FDM supports exactly one static_field_map term per resolved single-grid plan"
                    .to_string(),
            ],
        });
    }
    if field_b_t.len() != n_cells {
        return Err(PlanError {
            reasons: vec![format!(
                "static_field_map '{id}' length mismatch on resolved FDM grid: expected {n_cells} cells, actual {}",
                field_b_t.len()
            )],
        });
    }
    let field_h_apm = field_b_t
        .iter()
        .map(|value| [value[0] / MU0, value[1] / MU0, value[2] / MU0])
        .collect::<Vec<_>>();
    if field_h_apm
        .iter()
        .any(|value| value.iter().any(|component| !component.is_finite()))
    {
        return Err(PlanError {
            reasons: vec![format!(
                "static_field_map '{id}' produces a non-finite H_ext map after B/μ0 conversion"
            )],
        });
    }
    Ok(Some(field_h_apm))
}

/// Restrict a precomputed geometry asset to the smallest Cartesian grid that
/// contains its active support.  A study-universe asset may intentionally be
/// expanded to the full target-only Airbox; that grid is not the native
/// magnetization grid used by the multilayer convolution planner.
fn crop_fdm_asset_to_active_support(
    asset: &fullmag_ir::FdmGridAssetIR,
    errors: &mut Vec<String>,
) -> Option<([f64; 3], Vec<bool>, [u32; 3], [f64; 3])> {
    let [nx, ny, nz] = asset.cells;
    let expected = (nx as usize)
        .checked_mul(ny as usize)
        .and_then(|value| value.checked_mul(nz as usize));
    if expected != Some(asset.active_mask.len()) {
        errors.push(format!(
            "fdm multilayer asset '{}' active_mask length {} does not match cells {:?}",
            asset.geometry_name,
            asset.active_mask.len(),
            asset.cells
        ));
        return None;
    }

    let mut min_xyz = [nx, ny, nz];
    let mut max_xyz = [0_u32; 3];
    let mut found_active = false;
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let index = x as usize + nx as usize * (y as usize + ny as usize * z as usize);
                if !asset.active_mask[index] {
                    continue;
                }
                found_active = true;
                min_xyz[0] = min_xyz[0].min(x);
                min_xyz[1] = min_xyz[1].min(y);
                min_xyz[2] = min_xyz[2].min(z);
                max_xyz[0] = max_xyz[0].max(x);
                max_xyz[1] = max_xyz[1].max(y);
                max_xyz[2] = max_xyz[2].max(z);
            }
        }
    }
    if !found_active {
        errors.push(format!(
            "fdm multilayer asset '{}' has no active cells",
            asset.geometry_name
        ));
        return None;
    }

    let cells = [
        max_xyz[0] - min_xyz[0] + 1,
        max_xyz[1] - min_xyz[1] + 1,
        max_xyz[2] - min_xyz[2] + 1,
    ];
    let mut active_mask = vec![false; cells[0] as usize * cells[1] as usize * cells[2] as usize];
    for z in min_xyz[2]..=max_xyz[2] {
        for y in min_xyz[1]..=max_xyz[1] {
            for x in min_xyz[0]..=max_xyz[0] {
                let source_index =
                    x as usize + nx as usize * (y as usize + ny as usize * z as usize);
                let target_x = x - min_xyz[0];
                let target_y = y - min_xyz[1];
                let target_z = z - min_xyz[2];
                let target_index = target_x as usize
                    + cells[0] as usize
                        * (target_y as usize + cells[1] as usize * target_z as usize);
                active_mask[target_index] = asset.active_mask[source_index];
            }
        }
    }

    let origin = std::array::from_fn(|axis| {
        asset.origin[axis] + min_xyz[axis] as f64 * asset.cell_size[axis]
    });
    let bounding_size = std::array::from_fn(|axis| cells[axis] as f64 * asset.cell_size[axis]);
    Some((bounding_size, active_mask, cells, origin))
}

fn materialize_object_region_mask(
    problem: &ProblemIR,
    owner_names: &[&str],
    grid_cells: [u32; 3],
    cell_size: [f64; 3],
    origin: [f64; 3],
    owner_translation: [f64; 3],
    active_mask: Option<&Vec<bool>>,
    errors: &mut Vec<String>,
) -> (Vec<u32>, BTreeMap<String, u32>) {
    let n_cells = match checked_fdm_grid_cost(grid_cells, FDM_GRID_ESTIMATED_BYTES_PER_CELL) {
        Ok(cost) => match usize::try_from(cost.cells) {
            Ok(cells) => cells,
            Err(_) => {
                errors.push(format!(
                    "fdm_grid_cell_count_not_addressable: cells={} requested_counts={:?}",
                    cost.cells, grid_cells
                ));
                return (Vec::new(), BTreeMap::new());
            }
        },
        Err(error) => {
            errors.extend(error.reasons);
            return (Vec::new(), BTreeMap::new());
        }
    };
    let mut mask = vec![0u32; n_cells];
    let mut regions = problem
        .object_regions
        .iter()
        .filter(|region| region.enabled && owner_names.contains(&region.owner_object.as_str()))
        .collect::<Vec<_>>();
    regions.sort_by_key(|region| (region.priority, region.region_id.as_str()));

    let mut region_ids = BTreeMap::new();
    if u32::try_from(regions.len()).map_or(true, |count| count >= u32::MAX) {
        errors.push(format!(
            "fdm_region_index_space_exhausted: requested_region_count={}",
            regions.len()
        ));
        return (mask, region_ids);
    }
    let points = grid_sample_points(
        grid_cells,
        cell_size,
        origin,
        owner_translation,
        active_mask,
    );
    let mut assigned_counts = vec![0usize; regions.len()];
    let owner_transform = AffineTransform3 {
        translation_m: owner_translation,
        ..AffineTransform3::identity()
    };
    let predicates = regions
        .iter()
        .map(|region| {
            GeometryPredicate::from_object_region(
                region,
                owner_transform,
                BoundaryMembership::inclusive(),
            )
            .map_err(|error| {
                errors.push(format!("object_region '{}': {error}", region.region_id));
            })
            .ok()
        })
        .collect::<Vec<_>>();
    for (index, region) in regions.iter().enumerate() {
        let region_index = (index + 1) as u32;
        region_ids.insert(region.region_id.clone(), region_index);
    }
    for (flat_index, point) in points.iter().enumerate() {
        if !point.active {
            continue;
        }
        let mut matches = Vec::new();
        for (index, region) in regions.iter().enumerate() {
            let Some(predicate) = &predicates[index] else {
                continue;
            };
            match region_predicate_contains(predicate, point.position_world) {
                Ok(true) => matches.push(index),
                Ok(false) => {}
                Err(error) => errors.push(format!("object_region '{}': {error}", region.region_id)),
            }
        }
        if matches.is_empty() {
            continue;
        }
        let candidates = matches
            .iter()
            .map(|index| RegionConflictCandidate {
                region_id: regions[*index].region_id.clone(),
                priority: regions[*index].priority,
                policy: fullmag_ir::RegionConflictPolicyIR::Error,
            })
            .collect::<Vec<_>>();
        let resolution = match resolve_region_conflict(&candidates) {
            Ok(resolution) => resolution,
            Err(message) => {
                errors.push(message);
                continue;
            }
        };
        let winner = matches
            .iter()
            .copied()
            .find(|index| regions[*index].region_id == resolution.winner_region_id)
            .expect("resolver winner must be one of the candidates");
        mask[flat_index] = (winner + 1) as u32;
        for index in matches {
            assigned_counts[index] += 1;
        }
    }
    for (index, region) in regions.iter().enumerate() {
        if assigned_counts[index] == 0 {
            errors.push(format!(
                "object_region '{}' did not cover any active FDM cells",
                region.region_id
            ));
        }
    }

    (mask, region_ids)
}

/// Lower the authored top-level frozen-spin constraints onto the resolved FDM
/// cell-center domain.  The runtime captures the actual magnetization at stage
/// activation; the plan-time initial state is used only as a deterministic
/// overlap reference while the activation reference is still deferred.
fn resolve_fdm_frozen_spins(
    problem: &ProblemIR,
    magnet: &fullmag_ir::MagnetIR,
    geometry: &GeometryEntryIR,
    grid_cells: [u32; 3],
    cell_size: [f64; 3],
    origin: [f64; 3],
    top_level_translation: [f64; 3],
    active_mask: Option<&[bool]>,
    initial_magnetization: &[[f64; 3]],
    grid_certificate: &FdmGridCertificateIR,
) -> Result<Option<fullmag_ir::ResolvedFrozenSpinsPlanIR>, PlanError> {
    let active_stage = active_stage_id(problem);
    let constraints: Vec<_> = problem
        .magnetization_constraints
        .iter()
        .filter_map(|constraint| {
            let frozen = constraint.frozen_spins();
            if !frozen.enabled || !frozen_spins_active_in_stage(frozen, active_stage) {
                return None;
            }
            Some(frozen.clone())
        })
        .collect();
    if constraints.is_empty() {
        return Ok(None);
    }

    let mut errors = Vec::new();
    for constraint in &constraints {
        if !matches!(
            constraint.reference,
            FrozenReferencePolicyIR::CaptureCurrentAtActivation {}
        ) {
            errors.push(format!(
                "frozen_spins_fdm_reference_policy_unsupported: constraint '{}' uses {:?}; FDM CPU currently supports only capture_current_at_activation",
                constraint.id, constraint.reference
            ));
        }
        if !matches!(
            constraint.membership,
            SelectionMembershipPolicyIR::Static {}
        ) {
            errors.push(format!(
                "frozen_spins_fdm_membership_policy_unsupported: constraint '{}' requires {:?}; FDM CPU currently supports only static geometry membership",
                constraint.id, constraint.membership
            ));
        }
        if fullmag_ir::selection_is_state_dependent(&constraint.selector, &problem.selections) {
            errors.push(format!(
                "frozen_spins_fdm_state_dependent_selection_unsupported: constraint '{}' requires an activation snapshot before FDM lowering",
                constraint.id
            ));
        }
    }
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let expected_cells = usize::try_from(
        checked_fdm_grid_cost(grid_cells, FDM_GRID_ESTIMATED_BYTES_PER_CELL)
            .map_err(|error| PlanError {
                reasons: error.reasons,
            })?
            .cells,
    )
    .map_err(|_| PlanError {
        reasons: vec![format!(
            "frozen_spins_fdm_domain_size_mismatch: resolved grid cell count does not fit usize for {:?}",
            grid_cells
        )],
    })?;
    if initial_magnetization.len() != expected_cells {
        return Err(PlanError {
            reasons: vec![format!(
                "frozen_spins_fdm_reference_size_mismatch: initial magnetization has {} cells, resolved grid has {}",
                initial_magnetization.len(),
                expected_cells
            )],
        });
    }
    let all_active = vec![true; expected_cells];
    let resolved_active_mask = active_mask.unwrap_or(&all_active);
    if resolved_active_mask.len() != expected_cells {
        return Err(PlanError {
            reasons: vec![format!(
                "frozen_spins_fdm_domain_size_mismatch: active mask has {} cells, resolved grid has {}",
                resolved_active_mask.len(),
                expected_cells
            )],
        });
    }

    let points = resolved_fdm_cell_centers(grid_cells, cell_size, origin);
    let mut object_aliases = BTreeSet::new();
    object_aliases.insert(magnet.name.clone());
    object_aliases.insert(geometry.name().to_string());
    if let Some(object_id) = magnet.object_id.as_ref() {
        object_aliases.insert(object_id.clone());
    }
    let object_aliases: Vec<_> = object_aliases.into_iter().collect();
    let object_transform = AffineTransform3 {
        translation_m: top_level_translation,
        ..AffineTransform3::identity()
    };
    let region_predicates: Vec<_> = problem
        .object_regions
        .iter()
        .filter(|region| {
            region.enabled
                && object_aliases
                    .iter()
                    .any(|object| object == &region.owner_object)
        })
        .map(|region| {
            GeometryPredicate::from_object_region(
                region,
                object_transform,
                BoundaryMembership::inclusive(),
            )
            .map(|predicate| (region, predicate))
            .map_err(|error| PlanError {
                reasons: vec![format!(
                    "frozen_spins_fdm_region_predicate_invalid: region '{}': {error}",
                    region.region_id
                )],
            })
        })
        .collect::<Result<_, _>>()?;

    let mut memberships = vec![SelectionDofMembership::default(); expected_cells];
    for (index, membership) in memberships.iter_mut().enumerate() {
        if resolved_active_mask[index] {
            membership.object_ids = object_aliases.clone();
        }
        for (region, predicate) in &region_predicates {
            if contains_point(predicate, points[index]).map_err(|error| PlanError {
                reasons: vec![format!(
                    "frozen_spins_fdm_region_membership_failed: region '{}': {error}",
                    region.region_id
                )],
            })? {
                membership
                    .region_ids
                    .push((region.owner_object.clone(), region.region_id.clone()));
            }
        }
    }

    let known_entities = fullmag_ir::SelectionValidationContext::new(
        object_aliases.clone(),
        problem
            .object_regions
            .iter()
            .map(|region| (region.owner_object.clone(), region.region_id.clone())),
    );
    let mut object_transforms = BTreeMap::new();
    for object_id in &object_aliases {
        object_transforms.insert(object_id.clone(), object_transform);
    }
    let source_state_revision =
        crate::util::frozen_spins_source_state_revision(problem).map_err(|reason| PlanError {
            reasons: vec![reason],
        })?;
    let references: Vec<_> = constraints
        .iter()
        .map(|constraint| ResolvedFrozenSpinsReference {
            constraint_id: constraint.id.as_str(),
            values: initial_magnetization,
            source_state_revision,
            topology_fingerprint: &grid_certificate.grid_fingerprint,
        })
        .collect();
    let request = FrozenSpinsCompileRequest {
        constraints: &constraints,
        selections: &problem.selections,
        activation_stage_id: active_stage,
        object_transforms: &object_transforms,
        known_entities: &known_entities,
        state_snapshot: None,
        resolved_references: &references,
        expected_source_state_revision: source_state_revision,
        expected_grid_or_mesh_fingerprint: &grid_certificate.grid_fingerprint,
    };
    compile_fdm_frozen_spins(
        &FdmFrozenSpinsDomain {
            origin_m: origin,
            counts: grid_cells,
            cell_m: cell_size,
            active_mask: resolved_active_mask,
            memberships: &memberships,
            grid_fingerprint: &grid_certificate.grid_fingerprint,
        },
        &request,
    )
    .map(Some)
    .map_err(|error| PlanError {
        reasons: vec![format!("frozen_spins_fdm_lowering_failed: {error}")],
    })
}

fn frozen_spins_active_in_stage(
    constraint: &fullmag_ir::FrozenSpinsIR,
    active_stage: Option<&str>,
) -> bool {
    match &constraint.activation {
        ConstraintActivationIR::AllStages {} => true,
        ConstraintActivationIR::StageIds { stage_ids } => {
            active_stage.is_some_and(|stage| stage_ids.iter().any(|id| id == stage))
        }
    }
}

fn resolve_fdm_multilayer_frozen_spins(
    problem: &ProblemIR,
    layers: &[FdmLayerPlanIR],
    topology_fingerprint: &str,
) -> Result<Option<fullmag_ir::ResolvedFrozenSpinsPlanIR>, PlanError> {
    let active_stage = active_stage_id(problem);
    let constraints: Vec<_> = problem
        .magnetization_constraints
        .iter()
        .filter_map(|constraint| {
            let frozen = constraint.frozen_spins();
            (frozen.enabled && frozen_spins_active_in_stage(frozen, active_stage))
                .then(|| frozen.clone())
        })
        .collect();
    if constraints.is_empty() {
        return Ok(None);
    }
    let mut errors = Vec::new();
    for constraint in &constraints {
        if !matches!(
            constraint.reference,
            FrozenReferencePolicyIR::CaptureCurrentAtActivation {}
        ) {
            errors.push(format!(
                "frozen_spins_fdm_multilayer_reference_policy_unsupported: constraint '{}' requires capture_current_at_activation",
                constraint.id
            ));
        }
        if !matches!(
            constraint.membership,
            SelectionMembershipPolicyIR::Static {}
        ) {
            errors.push(format!(
                "frozen_spins_fdm_multilayer_membership_policy_unsupported: constraint '{}' requires static membership",
                constraint.id
            ));
        }
        if fullmag_ir::selection_is_state_dependent(&constraint.selector, &problem.selections) {
            errors.push(format!(
                "frozen_spins_fdm_multilayer_state_dependent_selection_unsupported: constraint '{}' requires an activation snapshot",
                constraint.id
            ));
        }
    }
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let geometry_by_name: BTreeMap<&str, &GeometryEntryIR> = problem
        .geometry
        .entries
        .iter()
        .map(|entry| (entry.name(), entry))
        .collect();
    let region_to_geometry: BTreeMap<&str, &str> = problem
        .regions
        .iter()
        .map(|region| (region.name.as_str(), region.geometry.as_str()))
        .collect();
    let magnet_by_name: BTreeMap<&str, &fullmag_ir::MagnetIR> = problem
        .magnets
        .iter()
        .map(|magnet| (magnet.name.as_str(), magnet))
        .collect();

    let mut points = Vec::new();
    let mut active_mask = Vec::new();
    let mut memberships = Vec::new();
    let mut initial_magnetization = Vec::new();
    let mut object_ids = BTreeSet::new();
    let mut object_transforms = BTreeMap::new();
    for layer in layers {
        let layer_points = resolved_fdm_cell_centers(
            layer.native_grid,
            layer.native_cell_size,
            layer.native_origin,
        );
        let layer_active = layer
            .native_active_mask
            .clone()
            .unwrap_or_else(|| vec![true; layer_points.len()]);
        if layer_active.len() != layer_points.len()
            || layer.initial_magnetization.len() != layer_points.len()
        {
            return Err(PlanError {
                reasons: vec![format!(
                    "frozen_spins_fdm_multilayer_domain_size_mismatch: layer '{}' has inconsistent native payload lengths",
                    layer.layer_id
                )],
            });
        }
        let magnet = magnet_by_name.get(layer.magnet_name.as_str()).copied();
        let geometry_name =
            magnet.and_then(|magnet| region_to_geometry.get(magnet.region.as_str()).copied());
        let translation = geometry_name
            .and_then(|name| geometry_by_name.get(name).copied())
            .map(top_level_geometry_translation)
            .unwrap_or([0.0; 3]);
        let aliases = [
            Some(layer.magnet_name.as_str()),
            Some(layer.object_id.as_str()),
            Some(layer.layer_id.as_str()),
            geometry_name,
        ];
        for alias in aliases.into_iter().flatten() {
            object_ids.insert(alias.to_string());
            object_transforms.insert(
                alias.to_string(),
                AffineTransform3 {
                    translation_m: translation,
                    ..AffineTransform3::identity()
                },
            );
        }
        let legend: BTreeMap<u32, (String, String)> = layer
            .native_region_legend
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|entry| {
                (
                    entry.numeric_id,
                    (entry.object_id.clone(), entry.region_id.clone()),
                )
            })
            .collect();
        for index in 0..layer_points.len() {
            let mut membership = SelectionDofMembership::default();
            if layer_active[index] {
                membership.object_ids = aliases.into_iter().flatten().map(str::to_string).collect();
            }
            if let Some(region_numeric_id) = layer
                .native_region_mask
                .as_deref()
                .and_then(|mask| mask.get(index))
            {
                if let Some(region) = legend.get(region_numeric_id) {
                    membership.region_ids.push(region.clone());
                }
            }
            memberships.push(membership);
        }
        points.extend(layer_points);
        active_mask.extend(layer_active);
        initial_magnetization.extend_from_slice(&layer.initial_magnetization);
    }

    let known_entities = fullmag_ir::SelectionValidationContext::new(
        object_ids,
        problem
            .object_regions
            .iter()
            .map(|region| (region.owner_object.clone(), region.region_id.clone())),
    );
    let source_state_revision =
        crate::util::frozen_spins_source_state_revision(problem).map_err(|reason| PlanError {
            reasons: vec![reason],
        })?;
    let references: Vec<_> = constraints
        .iter()
        .map(|constraint| ResolvedFrozenSpinsReference {
            constraint_id: constraint.id.as_str(),
            values: &initial_magnetization,
            source_state_revision,
            topology_fingerprint,
        })
        .collect();
    let request = FrozenSpinsCompileRequest {
        constraints: &constraints,
        selections: &problem.selections,
        activation_stage_id: active_stage,
        object_transforms: &object_transforms,
        known_entities: &known_entities,
        state_snapshot: None,
        resolved_references: &references,
        expected_source_state_revision: source_state_revision,
        expected_grid_or_mesh_fingerprint: topology_fingerprint,
    };
    compile_fdm_points_frozen_spins(
        &points,
        &active_mask,
        &memberships,
        topology_fingerprint,
        &request,
    )
    .map(Some)
    .map_err(|error| PlanError {
        reasons: vec![format!(
            "frozen_spins_fdm_multilayer_lowering_failed: {error}"
        )],
    })
}

fn region_predicate_contains(
    predicate: &GeometryPredicate,
    world_point: [f64; 3],
) -> Result<bool, crate::SelectionError> {
    contains_point(predicate, world_point)
}

#[cfg(test)]
pub(crate) fn object_region_membership_for_points(
    region: &fullmag_ir::ObjectRegionIR,
    object_transform: AffineTransform3,
    points: &[[f64; 3]],
) -> Result<Vec<bool>, crate::SelectionError> {
    let predicate = GeometryPredicate::from_object_region(
        region,
        object_transform,
        BoundaryMembership::inclusive(),
    )?;
    points
        .iter()
        .map(|point| region_predicate_contains(&predicate, *point))
        .collect()
}

fn materialize_prescribed_sot_target_mask(
    problem: &ProblemIR,
    target: &fullmag_ir::RegionRefIR,
    owner_names: &[&str],
    region_mask: &[u32],
    region_index_by_id: &BTreeMap<String, u32>,
    active_mask: Option<&[bool]>,
) -> Result<Vec<bool>, PlanError> {
    if !owner_names.contains(&target.object_id.as_str()) {
        return Err(PlanError {
            reasons: vec![format!(
                "prescribed_sot target object_id '{}' is not the resolved single-grid FDM magnetic object",
                target.object_id
            )],
        });
    }

    let selected_region = if let Some(region_id) = target.region_id.as_deref() {
        let region = problem
            .object_regions
            .iter()
            .find(|region| region.enabled && region.region_id == region_id)
            .ok_or_else(|| PlanError {
                reasons: vec![format!(
                    "prescribed_sot target region_id '{region_id}' is not an enabled object region"
                )],
            })?;
        if region.owner_object != target.object_id {
            return Err(PlanError {
                reasons: vec![format!(
                    "prescribed_sot target region_id '{region_id}' belongs to object '{}' rather than '{}'",
                    region.owner_object, target.object_id
                )],
            });
        }
        Some(*region_index_by_id.get(region_id).ok_or_else(|| PlanError {
            reasons: vec![format!(
                "prescribed_sot target region_id '{region_id}' was not materialized in the FDM region mask"
            )],
        })?)
    } else {
        None
    };

    let mask = region_mask
        .iter()
        .enumerate()
        .map(|(index, region)| {
            active_mask.is_none_or(|active| active[index])
                && selected_region.is_none_or(|selected| *region == selected)
        })
        .collect::<Vec<_>>();
    if !mask.iter().any(|selected| *selected) {
        return Err(PlanError {
            reasons: vec!["prescribed_sot target does not select any active FDM cells".to_string()],
        });
    }
    Ok(mask)
}

fn fdm_owner_names<'a>(magnet: &'a fullmag_ir::MagnetIR, geometry_name: &'a str) -> Vec<&'a str> {
    let mut names = vec![magnet.name.as_str(), geometry_name];
    if let Some(object_id) = magnet.object_id.as_deref() {
        if !names.contains(&object_id) {
            names.push(object_id);
        }
    }
    names
}

fn build_fdm_region_legend(
    problem: &ProblemIR,
    owner_names: &[&str],
    region_index_by_id: &BTreeMap<String, u32>,
) -> Vec<fullmag_ir::FdmRegionLegendEntryIR> {
    let mut regions = problem
        .object_regions
        .iter()
        .filter(|region| region.enabled && owner_names.contains(&region.owner_object.as_str()))
        .collect::<Vec<_>>();
    regions.sort_by_key(|region| (region.priority, region.region_id.as_str()));
    regions
        .into_iter()
        .filter_map(|region| {
            region_index_by_id
                .get(&region.region_id)
                .copied()
                .map(|numeric_id| fullmag_ir::FdmRegionLegendEntryIR {
                    numeric_id,
                    object_id: region.owner_object.clone(),
                    region_id: region.region_id.clone(),
                    priority: region.priority,
                })
        })
        .collect()
}

fn materialize_region_exchange_couplings(
    problem: &ProblemIR,
    region_index_by_id: &BTreeMap<String, u32>,
    errors: &mut Vec<String>,
) -> Vec<fullmag_ir::FdmExchangePairRuleIR> {
    use fullmag_ir::FdmExchangePairModeIR;

    let mut rules = Vec::new();
    for coupling in problem.couplings.iter().filter(|coupling| coupling.enabled) {
        let (
            fullmag_ir::CouplingEndpointIR::Region {
                region_id: source_id,
                ..
            },
            fullmag_ir::CouplingEndpointIR::Region {
                region_id: target_id,
                ..
            },
            fullmag_ir::CouplingParametersIR::Exchange {
                mode,
                scale,
                inter_exchange,
            },
        ) = (&coupling.source, &coupling.target, &coupling.parameters)
        else {
            continue;
        };
        let Some(&source_index) = region_index_by_id.get(source_id) else {
            errors.push(format!(
                "coupling '{}' references object_region '{}' that was not materialized in the FDM region mask",
                coupling.coupling_id, source_id
            ));
            continue;
        };
        let Some(&target_index) = region_index_by_id.get(target_id) else {
            errors.push(format!(
                "coupling '{}' references object_region '{}' that was not materialized in the FDM region mask",
                coupling.coupling_id, target_id
            ));
            continue;
        };
        let mode = match mode {
            ExchangeCouplingModeIR::Explicit => {
                let Some(value) = inter_exchange else {
                    errors.push(format!(
                        "coupling '{}' uses explicit exchange mode but does not provide inter_exchange",
                        coupling.coupling_id
                    ));
                    continue;
                };
                FdmExchangePairModeIR::Explicit {
                    exchange_stiffness: *value,
                }
            }
            ExchangeCouplingModeIR::Disabled => FdmExchangePairModeIR::Disabled,
            ExchangeCouplingModeIR::HarmonicMean => {
                let scale = scale.unwrap_or(1.0);
                // The unscaled harmonic mean is already the default rule.
                if scale == 1.0 {
                    continue;
                }
                FdmExchangePairModeIR::HarmonicScale { scale }
            }
        };
        rules.push(fullmag_ir::FdmExchangePairRuleIR {
            region_i: source_index,
            region_j: target_index,
            mode,
        });
    }
    if let Err(error) = fullmag_ir::validate_fdm_exchange_pair_rules(&rules) {
        errors.push(error);
    }
    rules
}

fn apply_region_texture_overrides(
    problem: &ProblemIR,
    owner_names: &[&str],
    region_index_by_id: &BTreeMap<String, u32>,
    region_mask: &[u32],
    grid_cells: [u32; 3],
    cell_size: [f64; 3],
    origin: [f64; 3],
    owner_translation: [f64; 3],
    active_mask: Option<&Vec<bool>>,
    initial_magnetization: &mut [[f64; 3]],
    errors: &mut Vec<String>,
) {
    let mut regions = problem
        .object_regions
        .iter()
        .filter(|region| {
            region.enabled
                && region.texture_override.is_some()
                && owner_names.contains(&region.owner_object.as_str())
        })
        .collect::<Vec<_>>();
    regions.sort_by_key(|region| (region.priority, region.region_id.as_str()));
    if regions.is_empty() {
        return;
    }

    let points = grid_sample_points(
        grid_cells,
        cell_size,
        origin,
        owner_translation,
        active_mask,
    );
    let object_transform = AffineTransform3 {
        translation_m: owner_translation,
        ..AffineTransform3::identity()
    };
    let object_bounds_local = problem
        .geometry
        .entries
        .iter()
        .find(|geom| owner_names.contains(&geom.name()))
        .and_then(|geom| geometry_entry_bounds(geom).ok())
        .map(|(min_w, max_w)| {
            (
                [
                    min_w[0] - owner_translation[0],
                    min_w[1] - owner_translation[1],
                    min_w[2] - owner_translation[2],
                ],
                [
                    max_w[0] - owner_translation[0],
                    max_w[1] - owner_translation[1],
                    max_w[2] - owner_translation[2],
                ],
            )
        })
        .unwrap_or_else(|| {
            let min_l = [
                origin[0] - owner_translation[0],
                origin[1] - owner_translation[1],
                origin[2] - owner_translation[2],
            ];
            let max_l = [
                min_l[0] + grid_cells[0] as f64 * cell_size[0],
                min_l[1] + grid_cells[1] as f64 * cell_size[1],
                min_l[2] + grid_cells[2] as f64 * cell_size[2],
            ];
            (min_l, max_l)
        });
    for region in regions {
        let Some(&region_index) = region_index_by_id.get(&region.region_id) else {
            errors.push(format!(
                "object_region '{}' has texture_override but was not materialized in the FDM region mask for owners [{}]",
                region.region_id,
                owner_names.join(", ")
            ));
            continue;
        };
        let Some(texture_override) = region.texture_override.as_ref() else {
            continue;
        };
        let selected = region_mask
            .iter()
            .enumerate()
            .map(|(index, numeric_region)| {
                *numeric_region == region_index
                    && active_mask.map(|mask| mask[index]).unwrap_or(true)
            })
            .collect::<Vec<_>>();
        if !selected.iter().any(|selected| *selected) {
            continue;
        }
        let region_bounds_object = object_region_bounds_in_object_space(
            region,
            object_transform,
            Some(object_bounds_local),
        )
        .ok();
        let values = match sample_region_initial_on_mask_with_bounds(
            &format!("object_region '{}' FDM texture_override", region.region_id),
            &texture_override.initial_magnetization,
            &points,
            &selected,
            region_bounds_object,
        ) {
            Ok(values) => values,
            Err(message) => {
                errors.push(message);
                continue;
            }
        };
        for (index, selected) in selected.iter().copied().enumerate() {
            if selected {
                initial_magnetization[index] = values[index];
            }
        }
    }
}

fn sample_shape_mask(
    shape: &GeometryShape,
    grid_cells: [u32; 3],
    cell_size: [f64; 3],
    origin: [f64; 3],
) -> Result<Vec<bool>, crate::SelectionError> {
    let [nx, ny, nz] = grid_cells.map(|value| value as usize);
    let mut mask = vec![false; nx * ny * nz];
    let predicate = shape.compile()?;
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let point = [
                    origin[0] + (x as f64 + 0.5) * cell_size[0],
                    origin[1] + (y as f64 + 0.5) * cell_size[1],
                    origin[2] + (z as f64 + 0.5) * cell_size[2],
                ];
                mask[x + nx * (y + ny * z)] = predicate.contains(point)?;
            }
        }
    }
    Ok(mask)
}

#[derive(Default)]
struct TransportGridRefs {
    charge_domains: Vec<fullmag_ir::RegionRefIR>,
    regions: BTreeMap<(String, String), fullmag_ir::RegionRefIR>,
    object_ids: BTreeSet<String>,
}

impl TransportGridRefs {
    fn add_region(&mut self, region: &fullmag_ir::RegionRefIR) {
        self.object_ids.insert(region.object_id.clone());
        if let Some(region_id) = &region.region_id {
            self.regions.insert(
                (region.object_id.clone(), region_id.clone()),
                region.clone(),
            );
        }
    }

    fn add_surface(&mut self, surface: &fullmag_ir::SurfaceRefIR) {
        self.object_ids.insert(surface.object_id.clone());
    }
}

fn active_transport_grid_refs(
    problem: &ProblemIR,
    active_graph: &crate::spin_transport::ActiveTransportGraph,
) -> Result<TransportGridRefs, PlanError> {
    let mut refs = TransportGridRefs::default();

    for spin in &problem.spin_transport_modules {
        if !active_graph.spin_module_ids.contains(&spin.id) {
            continue;
        }
        for region in &spin.domain {
            refs.add_region(region);
        }
        for assignment in &spin.materials {
            refs.add_region(&assignment.region);
        }
        for interface in &spin.interfaces {
            match interface {
                fullmag_ir::SpinInterfaceIR::Transparent { side_a, side_b, .. } => {
                    refs.add_region(side_a);
                    refs.add_region(side_b);
                }
                fullmag_ir::SpinInterfaceIR::MixingConductance {
                    normal_side,
                    ferromagnet_side,
                    ..
                } => {
                    refs.add_region(normal_side);
                    refs.add_region(ferromagnet_side);
                }
            }
        }
        for boundary in &spin.boundaries {
            match boundary {
                fullmag_ir::SpinBoundaryIR::SpinInsulating { surfaces, .. }
                | fullmag_ir::SpinBoundaryIR::HomogeneousSpinPotentialGradient { surfaces, .. }
                | fullmag_ir::SpinBoundaryIR::SpinSink { surfaces, .. }
                | fullmag_ir::SpinBoundaryIR::SpecifiedSpinPotential { surfaces, .. }
                | fullmag_ir::SpinBoundaryIR::SpecifiedSpinFlux { surfaces, .. } => {
                    for surface in surfaces {
                        refs.add_surface(surface);
                    }
                }
                fullmag_ir::SpinBoundaryIR::PeriodicSpin {
                    minus_surface,
                    plus_surface,
                    ..
                } => {
                    refs.add_surface(minus_surface);
                    refs.add_surface(plus_surface);
                }
            }
        }
    }

    for current in &problem.current_modules {
        let fullmag_ir::CurrentModuleIR::CurrentTransport {
            name,
            definition: Some(definition),
            ..
        } = current
        else {
            continue;
        };
        if !active_graph.coupled_current_source_ids.contains(name) {
            continue;
        }
        for region in &definition.domain {
            refs.charge_domains.push(region.clone());
            refs.add_region(region);
        }
        for assignment in &definition.materials {
            refs.add_region(&assignment.region);
        }
        for boundary in &definition.boundaries {
            for surface in boundary.surfaces() {
                refs.add_surface(surface);
            }
        }
        if let Some(fullmag_ir::StructuredCurrentClosureIR::ClosedGeometry {
            source_cuts, ..
        }) = &definition.structured_current_closure
        {
            for cut in source_cuts {
                refs.add_region(&cut.region);
            }
        }
    }

    for torque in &problem.spin_torque_modules {
        let fullmag_ir::SpinTorqueModuleIR::DriftDiffusionSpinTorque {
            id,
            solve_id,
            target,
            ..
        } = torque
        else {
            continue;
        };
        if !active_graph.spin_module_ids.contains(solve_id)
            || !active_graph.torque_module_ids.contains(id)
        {
            continue;
        }
        refs.add_region(target);
    }

    Ok(refs)
}

fn region_shape_bounds(shape: &RegionShapeIR) -> Result<([f64; 3], [f64; 3]), String> {
    match shape {
        RegionShapeIR::Box { size, center } => Ok((
            std::array::from_fn(|axis| center[axis] - size[axis] * 0.5),
            std::array::from_fn(|axis| center[axis] + size[axis] * 0.5),
        )),
        RegionShapeIR::Sphere { radius, center } => Ok((
            std::array::from_fn(|axis| center[axis] - radius),
            std::array::from_fn(|axis| center[axis] + radius),
        )),
        RegionShapeIR::Cylinder {
            radius,
            height,
            center,
            axis,
        } => {
            let unit = normalize_axis(*axis).map_err(|error| error.to_string())?;
            let half_height = height * 0.5;
            let extents: [f64; 3] = std::array::from_fn(|index| {
                half_height * unit[index].abs()
                    + radius * (1.0 - unit[index] * unit[index]).max(0.0).sqrt()
            });
            Ok((
                std::array::from_fn(|index| center[index] - extents[index]),
                std::array::from_fn(|index| center[index] + extents[index]),
            ))
        }
        RegionShapeIR::Csg { expression } => {
            geometry_entry_bounds(expression).map_err(|error| error.to_string())
        }
    }
}

#[cfg(test)]
mod region_shape_bounds_tests {
    use super::*;

    fn translated_box(name: &str, size: [f64; 3], by: [f64; 3]) -> GeometryEntryIR {
        GeometryEntryIR::Translate {
            name: name.to_string(),
            base: Box::new(GeometryEntryIR::Box {
                name: format!("{name}-base"),
                size,
            }),
            by,
        }
    }

    #[test]
    fn csg_region_bounds_are_conservative_for_union_intersection_and_difference() {
        let union = RegionShapeIR::Csg {
            expression: Box::new(GeometryEntryIR::Union {
                name: "union".to_string(),
                a: Box::new(translated_box("left", [2.0; 3], [0.0; 3])),
                b: Box::new(translated_box("right", [2.0; 3], [3.0, 0.0, 0.0])),
            }),
        };
        assert_eq!(
            region_shape_bounds(&union).unwrap(),
            ([-1.0; 3], [4.0, 1.0, 1.0])
        );

        let intersection = RegionShapeIR::Csg {
            expression: Box::new(GeometryEntryIR::Intersection {
                name: "intersection".to_string(),
                a: Box::new(translated_box("left", [4.0; 3], [0.0; 3])),
                b: Box::new(translated_box("right", [4.0; 3], [1.0, 0.0, 0.0])),
            }),
        };
        assert_eq!(
            region_shape_bounds(&intersection).unwrap(),
            ([-1.0, -2.0, -2.0], [2.0, 2.0, 2.0])
        );

        let difference = RegionShapeIR::Csg {
            expression: Box::new(GeometryEntryIR::Difference {
                name: "difference".to_string(),
                base: Box::new(translated_box("base", [4.0; 3], [1.0, 0.0, 0.0])),
                tool: Box::new(GeometryEntryIR::Sphere {
                    name: "tool".to_string(),
                    radius: 1.0,
                }),
            }),
        };
        assert_eq!(
            region_shape_bounds(&difference).unwrap(),
            ([-1.0, -2.0, -2.0], [3.0, 2.0, 2.0])
        );
    }
}

pub(crate) fn top_level_geometry_translation(entry: &GeometryEntryIR) -> [f64; 3] {
    match entry {
        GeometryEntryIR::Translate { base, by, .. } => {
            let nested = top_level_geometry_translation(base);
            std::array::from_fn(|axis| nested[axis] + by[axis])
        }
        _ => [0.0; 3],
    }
}

fn transport_common_grid(
    problem: &ProblemIR,
    magnet: &fullmag_ir::MagnetIR,
    magnetic_geometry: &GeometryEntryIR,
    magnetic_shape: &GeometryShape,
    cell_size: [f64; 3],
    active_graph: &crate::spin_transport::ActiveTransportGraph,
) -> Result<
    (
        [f64; 3],
        Vec<bool>,
        [u32; 3],
        [f64; 3],
        BTreeMap<String, Vec<bool>>,
        BTreeMap<(String, String), Vec<bool>>,
    ),
    PlanError,
> {
    let mut transport_refs = active_transport_grid_refs(problem, active_graph)?;
    transport_refs.object_ids.insert(magnet.name.clone());
    let geometry_by_name = problem
        .geometry
        .entries
        .iter()
        .map(|entry| (entry.name(), entry))
        .collect::<BTreeMap<_, _>>();
    let region_to_geometry = problem
        .regions
        .iter()
        .map(|region| (region.name.as_str(), region.geometry.as_str()))
        .collect::<BTreeMap<_, _>>();
    let mut object_to_geometry = BTreeMap::<String, String>::new();
    for object_id in &transport_refs.object_ids {
        let mut candidates = BTreeSet::new();
        if geometry_by_name.contains_key(object_id.as_str()) {
            candidates.insert(object_id.as_str());
        }
        if let Some(geometry_id) = region_to_geometry.get(object_id.as_str()) {
            candidates.insert(*geometry_id);
        }
        for candidate in problem
            .magnets
            .iter()
            .filter(|candidate| candidate.name == *object_id)
        {
            let geometry_id = region_to_geometry
                .get(candidate.region.as_str())
                .ok_or_else(|| PlanError {
                    reasons: vec![format!(
                        "magnet '{}' region '{}' has no FDM geometry binding",
                        candidate.name, candidate.region
                    )],
                })?;
            candidates.insert(*geometry_id);
        }
        if candidates.len() > 1 {
            return Err(PlanError {
                reasons: vec![format!(
                    "ambiguous FDM object-to-geometry mapping for '{}': {}",
                    object_id,
                    candidates.into_iter().collect::<Vec<_>>().join(", ")
                )],
            });
        }
        if let Some(geometry_id) = candidates.into_iter().next() {
            object_to_geometry.insert(object_id.clone(), geometry_id.to_string());
        }
    }
    let resolve_geometry = |object_id: &str| {
        object_to_geometry
            .get(object_id)
            .and_then(|name| geometry_by_name.get(name.as_str()).copied())
    };

    let resolve_object_region = |region: &fullmag_ir::RegionRefIR| {
        let region_id = region.region_id.as_deref()?;
        problem.object_regions.iter().find(|candidate| {
            candidate.enabled
                && candidate.owner_object == region.object_id
                && candidate.region_id == region_id
        })
    };

    let mut bounds_min = [f64::INFINITY; 3];
    let mut bounds_max = [f64::NEG_INFINITY; 3];
    for region in &transport_refs.charge_domains {
        let geometry = resolve_geometry(&region.object_id).ok_or_else(|| PlanError {
            reasons: vec![format!(
                "charge transport domain object '{}' has no FDM geometry binding",
                region.object_id
            )],
        })?;
        let object_shape = ir_to_shape(geometry).map_err(|reason| PlanError {
            reasons: vec![reason],
        })?;
        let (object_lower, object_upper) =
            shape_local_bounds(&object_shape).ok_or_else(|| PlanError {
                reasons: vec![format!(
                    "charge transport geometry '{}' has no analytic FDM bounds",
                    geometry.name()
                )],
            })?;
        let (lower, upper) = if region.region_id.is_some() {
            let object_region = resolve_object_region(region).ok_or_else(|| PlanError {
                reasons: vec![format!(
                    "charge transport domain region '{}:{}' is not an enabled object region",
                    region.object_id,
                    region.region_id.as_deref().unwrap_or_default()
                )],
            })?;
            let (mut lower, mut upper) =
                region_shape_bounds(&object_region.shape).map_err(|reason| PlanError {
                    reasons: vec![format!(
                        "object_region '{}': {reason}",
                        object_region.region_id
                    )],
                })?;
            if object_region.frame == RegionFrameIR::Object {
                let translation = top_level_geometry_translation(geometry);
                for axis in 0..3 {
                    lower[axis] += translation[axis];
                    upper[axis] += translation[axis];
                }
            }
            for axis in 0..3 {
                lower[axis] = lower[axis].max(object_lower[axis]);
                upper[axis] = upper[axis].min(object_upper[axis]);
            }
            if (0..3).any(|axis| upper[axis] <= lower[axis]) {
                return Err(PlanError {
                    reasons: vec![format!(
                        "charge transport domain region '{}:{}' does not intersect its owner geometry",
                        region.object_id, object_region.region_id
                    )],
                });
            }
            (lower, upper)
        } else {
            (object_lower, object_upper)
        };
        for axis in 0..3 {
            bounds_min[axis] = bounds_min[axis].min(lower[axis]);
            bounds_max[axis] = bounds_max[axis].max(upper[axis]);
        }
    }
    if transport_refs.charge_domains.is_empty() {
        return Err(PlanError {
            reasons: vec!["charge transport domain must not be empty".to_string()],
        });
    }

    let (magnetic_min, magnetic_max) =
        shape_local_bounds(magnetic_shape).ok_or_else(|| PlanError {
            reasons: vec![format!(
                "magnetic geometry '{}' has no analytic FDM bounds",
                magnetic_geometry.name()
            )],
        })?;
    if (0..3).any(|axis| {
        magnetic_min[axis] < bounds_min[axis] - GRID_TOLERANCE * cell_size[axis]
            || magnetic_max[axis] > bounds_max[axis] + GRID_TOLERANCE * cell_size[axis]
    }) {
        return Err(PlanError {
            reasons: vec![
                "magnetic domain must be a subset of the authored transport charge domain"
                    .to_string(),
            ],
        });
    }

    let bounding_size = std::array::from_fn(|axis| bounds_max[axis] - bounds_min[axis]);
    let mut grid_cells = [0_u32; 3];
    for axis in 0..3 {
        let cells = bounding_size[axis] / cell_size[axis];
        let rounded = cells.round();
        if !cells.is_finite()
            || rounded < 1.0
            || (cells - rounded).abs() > GRID_TOLERANCE
            || rounded > u32::MAX as f64
        {
            return Err(PlanError {
                reasons: vec![format!(
                    "transport domain extent on axis {axis} is not aligned to the requested FDM cell size"
                )],
            });
        }
        grid_cells[axis] = rounded as u32;
    }
    checked_fdm_grid_cost(grid_cells, FDM_GRID_ESTIMATED_BYTES_PER_CELL)?;

    let magnetic_mask = sample_shape_mask(magnetic_shape, grid_cells, cell_size, bounds_min)
        .map_err(|error| PlanError {
            reasons: vec![error.to_string()],
        })?;
    if !magnetic_mask.iter().any(|active| *active) {
        return Err(PlanError {
            reasons: vec!["magnetic domain selects no cells on the transport grid".to_string()],
        });
    }
    let mut object_masks = BTreeMap::new();
    for object_id in &transport_refs.object_ids {
        let entry = resolve_geometry(object_id).ok_or_else(|| PlanError {
            reasons: vec![format!(
                "transport object '{}' has no FDM geometry binding",
                object_id
            )],
        })?;
        let shape = ir_to_shape(entry).map_err(|reason| PlanError {
            reasons: vec![reason],
        })?;
        object_masks.insert(
            object_id.clone(),
            sample_shape_mask(&shape, grid_cells, cell_size, bounds_min).map_err(|error| {
                PlanError {
                    reasons: vec![format!("geometry '{}': {error}", entry.name())],
                }
            })?,
        );
    }
    object_masks.insert(magnet.name.clone(), magnetic_mask.clone());

    let mut region_masks = BTreeMap::new();
    for ((object_id, region_id), region_ref) in &transport_refs.regions {
        let object_region = resolve_object_region(region_ref).ok_or_else(|| PlanError {
            reasons: vec![format!(
                "transport region '{}:{}' is not an enabled object region",
                object_id, region_id
            )],
        })?;
        let geometry = resolve_geometry(object_id).ok_or_else(|| PlanError {
            reasons: vec![format!(
                "transport region owner '{}' has no FDM geometry binding",
                object_id
            )],
        })?;
        let translation = top_level_geometry_translation(geometry);
        let predicate = GeometryPredicate::from_object_region(
            object_region,
            AffineTransform3 {
                translation_m: translation,
                ..AffineTransform3::identity()
            },
            BoundaryMembership::inclusive(),
        )
        .map_err(|error| PlanError {
            reasons: vec![format!(
                "object_region '{}': {error}",
                object_region.region_id
            )],
        })?;
        let object_mask = object_masks.get(object_id).expect("reachable object mask");
        let [nx, ny, nz] = grid_cells.map(|value| value as usize);
        let mut mask = vec![false; nx * ny * nz];
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let cell = x + nx * (y + ny * z);
                    if !object_mask[cell] {
                        continue;
                    }
                    let world = [
                        bounds_min[0] + (x as f64 + 0.5) * cell_size[0],
                        bounds_min[1] + (y as f64 + 0.5) * cell_size[1],
                        bounds_min[2] + (z as f64 + 0.5) * cell_size[2],
                    ];
                    mask[cell] = region_predicate_contains(&predicate, world).map_err(|error| {
                        PlanError {
                            reasons: vec![format!(
                                "object_region '{}': {error}",
                                object_region.region_id
                            )],
                        }
                    })?;
                }
            }
        }
        if !mask.iter().any(|selected| *selected) {
            return Err(PlanError {
                reasons: vec![format!(
                    "transport region '{}:{}' selects no cells on the common grid",
                    object_id, region_id
                )],
            });
        }
        region_masks.insert((object_id.clone(), region_id.clone()), mask);
    }

    Ok((
        bounding_size,
        magnetic_mask,
        grid_cells,
        bounds_min,
        object_masks,
        region_masks,
    ))
}

/// Match the scalar local terms instantiated by the FDM runtime. Only a
/// material used by a magnet can provide an interaction for this problem.
fn has_referenced_material_anisotropy(problem: &ProblemIR) -> bool {
    let nonzero_finite = |coefficients: &[Option<f64>]| {
        coefficients.iter().flatten().all(|value| value.is_finite())
            && coefficients.iter().flatten().any(|value| *value != 0.0)
    };
    let unit_axis = |axis: [f64; 3]| {
        let squared_norm = axis.iter().map(|value| value * value).sum::<f64>();
        if !squared_norm.is_finite() || squared_norm <= 0.0 {
            return None;
        }
        normalize_axis(axis).ok()
    };
    problem.magnets.iter().any(|magnet| {
        let Some(material) = problem
            .materials
            .iter()
            .find(|item| item.name == magnet.material)
        else {
            return false;
        };
        let has_uniaxial = material.uniaxial_anisotropy.is_some()
            && nonzero_finite(&[
                material.uniaxial_anisotropy,
                material.uniaxial_anisotropy_k2,
            ])
            && unit_axis(material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0])).is_some();
        let has_cubic = nonzero_finite(&[
            material.cubic_anisotropy_kc1,
            material.cubic_anisotropy_kc2,
            material.cubic_anisotropy_kc3,
        ]) && match (
            unit_axis(material.cubic_anisotropy_axis1.unwrap_or([1.0, 0.0, 0.0])),
            unit_axis(material.cubic_anisotropy_axis2.unwrap_or([0.0, 1.0, 0.0])),
        ) {
            (Some(first), Some(second)) => {
                let cross = [
                    first[1] * second[2] - first[2] * second[1],
                    first[2] * second[0] - first[0] * second[2],
                    first[0] * second[1] - first[1] * second[0],
                ];
                cross.iter().map(|value| value * value).sum::<f64>() > 0.0
            }
            _ => false,
        };
        has_uniaxial || has_cubic
    })
}

/// Resolve a study-level rDMI term onto one complete magnetic object.
/// An explicit zero preserves the exclusion rather than inheriting global D.
fn object_rotated_dmi(d: f64, object_ids: Option<&[String]>, magnet: &fullmag_ir::MagnetIR) -> f64 {
    let id = magnet.object_id.as_deref().unwrap_or(magnet.name.as_str());
    if object_ids.is_none_or(|ids| ids.iter().any(|candidate| candidate == id)) { d } else { 0.0 }
}

fn resolve_multilayer_material_dmi_scalar(
    problem: &ProblemIR,
    parameter: &str,
    material_value: impl Fn(&fullmag_ir::MaterialIR) -> Option<f64>,
    errors: &mut Vec<String>,
) -> Option<f64> {
    let mut first_effective: Option<(&str, f64)> = None;
    let mut first_authored = None;

    for magnet in &problem.magnets {
        let Some(material) = problem
            .materials
            .iter()
            .find(|candidate| candidate.name == magnet.material)
        else {
            // Missing materials are reported by body lowering below. Do not
            // create a second error from this scalar-only comparison.
            continue;
        };

        let authored = material_value(material);
        if first_authored.is_none() {
            first_authored = authored;
        }
        let effective = authored.unwrap_or(0.0);
        if let Some((first_body, first_value)) = first_effective {
            // There is one D scalar in FdmMultilayerPlanIR. Compare the
            // effective physical coefficients exactly; missing means zero.
            if first_value != effective {
                errors.push(format!(
                    "multilayer FDM cannot lower material-owned {parameter} to one scalar: body '{first_body}' resolves to {first_value} while body '{}' resolves to {effective}; add an explicit energy term to override the material values",
                    magnet.name
                ));
                return None;
            }
        } else {
            first_effective = Some((magnet.name.as_str(), effective));
        }
    }

    // Preserve an authored scalar zero as Some(0), while treating a missing
    // value as the physical zero only for cross-body compatibility checks.
    first_authored
}

struct MembraneSpinGrid<'a> {
    dims: [u32; 3],
    origin: [f64; 3],
    pitch: [f64; 3],
    active: Option<&'a [bool]>,
    ms: f64,
    ms_field: Option<&'a [f64]>,
    single_grid: bool,
}

// Transpose the native-to-mechanical overlap along one coordinate. The strict
// overlap threshold and the nearest periodic images are those used by the
// reference overlap quadrature. Widening the candidate bounds by one also
// includes floating-point slivers at otherwise coincident interfaces.
fn membrane_axis_cells(native_n: usize, native_origin: f64, native_h: f64, mech_n: usize,
    mech_origin: f64, mech_h: f64, periodic: bool) -> Vec<Vec<usize>> {
    let span = mech_n as f64 * mech_h;
    let shifts: &[f64] = if periodic { &[-span, 0.0, span] } else { &[0.0] };
    (0..native_n).map(|k| {
        let lo = native_origin + k as f64 * native_h;
        let hi = lo + native_h;
        let mut overlaps = Vec::new();
        for &shift in shifts {
            let start = (((lo + shift - mech_origin) / mech_h).floor() as isize - 1).max(0) as usize;
            let end = (((hi + shift - mech_origin) / mech_h).ceil() as isize + 1).max(0) as usize;
            for i in start..end.min(mech_n) {
                let mlo = mech_origin + i as f64 * mech_h;
                let mhi = mlo + mech_h;
                let overlap: f64 = shifts.iter().map(|&s| (mhi.min(hi+s) - mlo.max(lo+s)).max(0.0)).sum();
                if overlap > 1e-30 * mech_h { overlaps.push(i); }
            }
        }
        overlaps.sort_unstable();
        overlaps.dedup();
        overlaps
    }).collect()
}

// A frozen native layer can share a mechanical cell with an evolving layer.
fn validate_membrane_plan<'a>(
    mechanics: &mut Option<fullmag_ir::FdmElastodynamicsPlanIR>,
    grids: impl IntoIterator<Item = MembraneSpinGrid<'a>>,
    frozen: Option<&[bool]>,
    periodic: [bool;3],
) -> Result<(), PlanError> {
    use fullmag_ir::{FdmMechanicalLayoutIR, FdmMechanicalModeIR, MechanicalDampingIR};
    let Some(p) = mechanics.as_mut() else { return Ok(()); };
    if p.layout != FdmMechanicalLayoutIR::PlaneStress2D ||
        matches!(p.mode, FdmMechanicalModeIR::Quasistatic | FdmMechanicalModeIR::PrescribedStrain) {
        return Ok(());
    }
    let check_spins = p.materials_voigt_lab.iter().any(|row| {
        row.is_ferromagnet && row.magnetostriction_law.is_some() && match row.damping {
            MechanicalDampingIR::KelvinVoigt { .. } | MechanicalDampingIR::Combined { .. } => true,
            MechanicalDampingIR::Rayleigh { beta_r_s, .. } => beta_r_s > 0.0,
            _ => false,
        }
    });
    if check_spins {
        let mut mobile = vec![false; p.materials_voigt_lab.len() + 1];
        let md = p.mech_grid.cells.map(|n| n as usize);
        let mut offset = 0usize;
        for grid in grids {
            let dims = grid.dims.map(|n| n as usize);
            let count: usize = dims.iter().product();
            let overlaps: Option<[Vec<Vec<usize>>; 3]> = (!grid.single_grid).then(|| {
                std::array::from_fn(|a| membrane_axis_cells(dims[a], grid.origin[a], grid.pitch[a],
                    md[a], p.mech_origin_m[a], p.mech_cell_m[a], periodic[a]))
            });
            let shift = p.mag_subgrid_offset.map(|i| i as usize);
            for cell in 0..count {
                if grid.active.is_some_and(|mask| !mask[cell]) || frozen.is_some_and(|mask| mask[offset + cell])
                    || grid.ms_field.map_or(grid.ms, |ms| ms[cell]) <= 0.0 { continue; }
                let x = cell % dims[0];
                let y = (cell / dims[0]) % dims[1];
                let z = cell / (dims[0] * dims[1]);
                let mut mark = |x, y, z| {
                    let c: usize = (z * md[1] + y) * md[0] + x;
                    if let Some(flag) = mobile.get_mut(p.material_id_mask[c] as usize) { *flag = true; }
                };
                if let Some(axis) = &overlaps {
                    for &mz in &axis[2][z] {
                        for &my in &axis[1][y] {
                            for &mx in &axis[0][x] { mark(mx, my, mz); }
                        }
                    }
                } else if x+shift[0] < md[0] && y+shift[1] < md[1] && z+shift[2] < md[2] {
                    mark(x+shift[0], y+shift[1], z+shift[2]);
                }
            }
            offset += count;
        }
        p.stationary_magnetic_materials = p.materials_voigt_lab.iter()
            .filter(|m| m.is_ferromagnet && !mobile[m.material_id as usize])
            .map(|m| m.material_id).collect();
    }
    p.validate_plane_stress_viscosity().map_err(|why| PlanError { reasons: vec![why] })
}

fn plan_fdm_elastic_only(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
) -> Result<ExecutionPlanIR, PlanError> {
    let mut errors = Vec::new();
    let cell_size = match &problem.backend_policy.discretization_hints {
        Some(DiscretizationHintsIR { fdm: Some(fdm), .. }) => match fdm_default_cell(fdm) {
            Ok(cell) => cell,
            Err(reason) => {
                errors.push(reason);
                [1e-9, 1e-9, 1e-9]
            }
        },
        _ => {
            errors.push(
                "FDM discretization hints (cell size) are required for elastic_only execution"
                    .to_string(),
            );
            [1e-9, 1e-9, 1e-9]
        }
    };
    if cell_size.iter().any(|&v| !v.is_finite() || v <= 0.0) {
        errors.push("FDM cell_size components must be finite and positive".to_string());
    }
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double
        && !runtime_requests_cuda(problem)
    {
        errors.push(
            "execution_precision='single' requires a CUDA device; the CPU reference runner supports only 'double'"
                .to_string(),
        );
    }
    validate_executable_outputs(
        &problem.study.sampling().outputs,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        crate::validate::MechanicalOutputMode::bidirectional(problem),
        false,
        false,
        false,
        false,
        &mut errors,
    );
    let controls = planned_study_controls(problem, resolved_backend, &mut errors);
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let mechanics_lowering = crate::mechanics::lower_fdm_mechanics(
        problem,
        [0.0, 0.0, 0.0],
        [0, 0, 0],
        cell_size,
        controls.fixed_timestep,
        false,
    )?;
    let Some(elasto) = mechanics_lowering.elastodynamics else {
        return Err(PlanError {
            reasons: vec![
                "fdm_elastic_only_missing_elastodynamics: failed to lower FdmElastodynamicsPlanIR"
                    .to_string(),
            ],
        });
    };
    elasto.validate_plane_stress_viscosity().map_err(|why| PlanError { reasons: vec![why] })?;

    let grid_cells = elasto.mech_grid.cells;
    let native_origin = elasto.mech_origin_m;
    let grid_cost = checked_fdm_grid_cost(grid_cells, FDM_GRID_ESTIMATED_BYTES_PER_CELL)?;
    let active_mask = elasto
        .has_air_voids
        .then(|| elasto.material_id_mask.iter().map(|&id| id > 0).collect::<Vec<bool>>());
    let active_count = elasto.material_id_mask.iter().filter(|&&id| id > 0).count() as u64;
    let region_mask: Vec<u32> = elasto.material_id_mask.iter().map(|&id| id as u32).collect();
    let grid_object_ids: Vec<String> = elasto
        .materials_voigt_lab
        .iter()
        .map(|m| m.object_id.clone())
        .collect();
    let grid_legend: Vec<fullmag_ir::FdmRegionLegendEntryIR> = elasto
        .materials_voigt_lab
        .iter()
        .enumerate()
        .map(|(idx, m)| fullmag_ir::FdmRegionLegendEntryIR {
            numeric_id: (idx + 1) as u32,
            object_id: m.object_id.clone(),
            region_id: m.geometry_name.clone(),
            priority: idx as i32,
        })
        .collect();
    let grid_certificate = FdmGridCertificateIR::new_with_masks(
        native_origin,
        grid_cells,
        cell_size,
        active_count,
        grid_cost.estimated_bytes,
        active_mask.as_deref(),
        &region_mask,
    )
    .map_err(|message| PlanError {
        reasons: vec![format!("invalid resolved FDM grid certificate: {message}")],
    })?
    .with_object_ids(grid_object_ids)
    .with_region_legend(grid_legend);

    let time_stage = crate::util::time_stage_context(problem)?;
    let realized_size = [
        grid_cells[0] as f64 * cell_size[0],
        grid_cells[1] as f64 * cell_size[1],
        grid_cells[2] as f64 * cell_size[2],
    ];
    let projection_policy = problem
        .backend_policy
        .discretization_hints
        .as_ref()
        .and_then(|hints| hints.fdm.as_ref())
        .and_then(|hints| hints.projection_policy)
        .unwrap_or_default();
    let fdm_plan = FdmPlanIR {
        origin_m: native_origin,
        grid: GridDimensions { cells: grid_cells },
        cell_size,
        grid_certificate: Some(grid_certificate),
        region_mask,
        active_mask,
        frozen_spins: None,
        spin_transport_plans: Vec::new(),
        fdm_gpu_charge_transports: Vec::new(),
        initial_magnetization: Vec::new(),
        material: FdmMaterialIR {
            name: "elastic_only".to_string(),
            saturation_magnetisation: 0.0,
            exchange_stiffness: 0.0,
            exchange_stiffness_perp: None,
            damping: 0.0,
            ms_field: None,
            a_field: None,
            a_perp_field: None,
            alpha_field: None,
            ku1_field: None,
            ku2_field: None,
            anisotropy_axis_field: None,
            exchange_normal_field: None,
            dmi_vector_field: None,
            curie_temperature: None,
            curie_temperature_field: None,
            exchange_face_x_plus: None,
            exchange_face_y_plus: None,
            exchange_face_z_plus: None,
            uniaxial_anisotropy_ku1: None,
            uniaxial_anisotropy_ku2: None,
            anisotropy_axis: None,
            cubic_anisotropy_kc1: None,
            cubic_anisotropy_kc2: None,
            cubic_anisotropy_kc3: None,
            cubic_anisotropy_axis1: None,
            cubic_anisotropy_axis2: None,
        },
        enable_exchange: false,
        enable_demag: false,
        fft: None,
        external_field: None,
        static_external_field_xyz: None,
        antenna_zeeman_masks: Vec::new(),
        field_drives: Vec::new(),
        regional_field_drive_bases: Vec::new(),
        mask_field_term_bases: Vec::new(),
        solved_antenna_drive_bases: Vec::new(),
        time_stage,
        inter_region_exchange: Vec::new(),
        region_owner: Vec::new(),
        gyromagnetic_ratio: 0.0,
        precision: problem.backend_policy.execution_precision,
        precision_policy: resolve_precision_policy(problem)?,
        exchange_bc: ExchangeBoundaryCondition::Neumann,
        periodicity: problem.pbc.clone(),
        resolved_periodic_images: None,
        integrator: controls.integrator,
        projection_policy: Some(projection_policy),
        fixed_timestep: controls.fixed_timestep,
        adaptive_timestep: controls.adaptive_timestep,
        field_refresh: controls.field_refresh,
        relaxation: controls.relaxation,
        boundary_correction: None,
        boundary_phi_floor: None,
        boundary_delta_min: None,
        boundary_geometry: None,
        current_density: None,
        stt_degree: None,
        stt_beta: None,
        zhang_li_formula_version: None,
        zhang_li_operator_version: None,
        zhang_li_target: None,
        zhang_li_lande_g: None,
        stt_spin_polarization: None,
        stt_lambda: None,
        stt_epsilon_prime: None,
        stt_thickness: None,
        stt_fixed_layer_position: None,
        slonczewski_formula_version: None,
        slonczewski_stack_normal: None,
        slonczewski_target: None,
        slonczewski_active_mask: None,
        slonczewski_time_expression: None,
        has_oersted_cylinder: false,
        oersted_current: None,
        oersted_radius: None,
        oersted_center: None,
        oersted_axis: None,
        oersted_field_xyz: None,
        oersted_time_dep_kind: 0,
        oersted_time_dep_freq: 0.0,
        oersted_time_dep_phase: 0.0,
        oersted_time_dep_offset: 0.0,
        oersted_time_dep_t_on: 0.0,
        oersted_time_dep_t_off: 0.0,
        oersted_realization: None,
        temperature: None,
        thermal_seed_config: None,
        interfacial_dmi: None,
        dmi_interface_normal: None,
        rotated_interfacial_dmi: None,
        bulk_dmi: None,
        dind_field: None,
        dbulk_field: None,
        mel_b1: None,
        mel_b2: None,
        mel_uniform_strain: None,
        elastodynamics: Some(elasto),
        voronoi_realizations: Vec::new(),
        allow_zero_ms: false,
        llb: None,
        vdw_exchange_monotonicity: None,
        sot_current_density: None,
        sot_xi_dl: None,
        sot_xi_fl: None,
        sot_sigma: None,
        sot_thickness: None,
        sot_formula_version: None,
        sot_target: None,
        sot_active_mask: None,
        sot_envelope: None,
        sot_drive: None,
    };

    let study_note = if fdm_plan.relaxation.is_some() {
        "study: elastic_only quasistatic relaxation".to_string()
    } else {
        "study: elastic_only elastodynamics time_evolution".to_string()
    };

    Ok(ExecutionPlanIR {
        common: CommonPlanMeta {
            ir_version: IR_VERSION.to_string(),
            requested_backend: problem.backend_policy.requested_backend,
            resolved_backend,
            execution_mode: problem.validation_profile.execution_mode,
            material_field_plans: Vec::new(),
        },
        backend_plan: BackendPlanIR::Fdm(fdm_plan),
        output_plan: OutputPlanIR {
            outputs: crate::sampling::runtime_outputs(problem),
        },
        provenance: ProvenancePlanIR {
            notes: vec![
                "Pure-phonon elastic_only FDM planner (0 magnets)".to_string(),
                format!(
                    "realized mechanical grid: {}x{}x{} cells ([{:.6e}, {:.6e}, {:.6e}] m)",
                    grid_cells[0],
                    grid_cells[1],
                    grid_cells[2],
                    realized_size[0],
                    realized_size[1],
                    realized_size[2]
                ),
                study_note,
            ],
            ..Default::default()
        },
    })
}

pub(crate) fn plan_fdm(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
) -> Result<ExecutionPlanIR, PlanError> {
    if problem.is_elastic_only() {
        return plan_fdm_elastic_only(problem, resolved_backend);
    }
    let mut errors = Vec::new();
    let active_transport_graph =
        crate::spin_transport::resolve_active_transport_graph(problem)?;
    crate::mtj::validate_mtj_problem_legality(problem, resolved_backend, false)?;

    let first_material = problem.magnets.first().and_then(|magnet| {
        problem
            .materials
            .iter()
            .find(|candidate| candidate.name == magnet.material)
    });
    let material_interfacial_dmi = first_material.and_then(|material| material.interfacial_dmi);
    let material_bulk_dmi = first_material.and_then(|material| material.bulk_dmi);

    let mut enable_exchange = false;
    let mut enable_demag = false;
    let mut has_interfacial_dmi = material_interfacial_dmi.is_some();
    let mut has_bulk_dmi = material_bulk_dmi.is_some();
    let mut has_rotated_interfacial_dmi = false;
    let mut has_nonzero_rotated_interfacial_dmi = false;
    let mut has_magnetoelastic = false;
    let mut external_field = None;
    let mut has_thermal_noise = false;
    let mut thermal_temperature = problem.temperature;
    let mut thermal_seed_config = problem
        .temperature
        .filter(|temperature| *temperature > 0.0)
        .map(|_| ThermalSeedConfig {
            runtime_stream: None,
            policy: SeedPolicy::SystemEntropy,
            seed: None,
        });
    let enable_oersted = problem.energy_terms.iter().any(|term| {
        matches!(
            term,
            EnergyTermIR::OerstedCylinder { .. } | EnergyTermIR::OerstedField { .. }
        )
    });
    let has_static_field_map = problem
        .energy_terms
        .iter()
        .any(|term| matches!(term, EnergyTermIR::StaticFieldMap { .. }));
    let has_dipolar_tip_field = problem
        .energy_terms
        .iter()
        .any(|term| matches!(term, EnergyTermIR::DipolarTipField { .. }));
    for term in &problem.energy_terms {
        match term {
            EnergyTermIR::Exchange => {
                if enable_exchange {
                    errors.push("Exchange is declared more than once".to_string());
                }
                enable_exchange = true;
            }
            EnergyTermIR::Demag { .. } => {
                if enable_demag {
                    errors.push("Demag is declared more than once".to_string());
                }
                enable_demag = true;
            }
            EnergyTermIR::Zeeman { b } => {
                if external_field.is_some() {
                    errors.push("Zeeman is declared more than once".to_string());
                }
                external_field = Some([b[0] / MU0, b[1] / MU0, b[2] / MU0]);
            }
            EnergyTermIR::StaticFieldMap { .. } | EnergyTermIR::DipolarTipField { .. } => {}
            // Terms handled in the post-plan mapping loop below:
            EnergyTermIR::OerstedCylinder { .. } | EnergyTermIR::OerstedField { .. } => {}
            EnergyTermIR::InterfacialDmi {
                interface_normal,
                interface_normal_field,
                ..
            } => {
                has_interfacial_dmi = true;
                if let Some(normal) = interface_normal {
                    if let Err(err) = crate::surface_normal::normalize_nondegenerate_normal(
                        *normal,
                        1.0,
                        "InterfacialDmi.interface_normal",
                    ) {
                        errors.push(err);
                    }
                }
                if interface_normal.is_some() && interface_normal_field.is_some() {
                    errors.push(
                        "InterfacialDmi cannot specify both interface_normal and interface_normal_field"
                            .to_string(),
                    );
                }
            }
            EnergyTermIR::BulkDmi { .. } => {
                has_bulk_dmi = true;
            }
            EnergyTermIR::RotatedInterfacialDmi { d, object_ids } => {
                has_rotated_interfacial_dmi = true;
                has_nonzero_rotated_interfacial_dmi |= problem.magnets.first()
                    .is_some_and(|magnet| object_rotated_dmi(*d, object_ids.as_deref(), magnet) != 0.0);
            }
            EnergyTermIR::ThermalNoise { temperature, seed } => {
                if has_thermal_noise {
                    errors.push("ThermalNoise is declared more than once".to_string());
                }
                has_thermal_noise = true;
                if let Some(problem_temperature) = thermal_temperature {
                    if (problem_temperature - *temperature).abs() > 1.0e-6 {
                        errors.push(
                            "ThermalNoise temperature disagrees with Problem temperature"
                                .to_string(),
                        );
                    }
                }
                thermal_temperature = Some(*temperature);
                if *seed == Some(0) {
                    errors.push(
                        "ThermalNoise seed must be positive; use system entropy for an unspecified seed"
                            .to_string(),
                    );
                }
                thermal_seed_config = Some(ThermalSeedConfig {
                    runtime_stream: None,
                    policy: if seed.is_some() {
                        SeedPolicy::Fixed
                    } else {
                        SeedPolicy::SystemEntropy
                    },
                    seed: *seed,
                });
            }
            EnergyTermIR::Magnetoelastic { .. } => {
                has_magnetoelastic = true;
            }
        }
    }
    if runtime_requests_cuda(problem) {
        for term in &problem.energy_terms {
            let EnergyTermIR::OerstedCylinder {
                axis,
                time_dependence,
                ..
            } = term
            else {
                continue;
            };
            if *axis != [0.0, 0.0, 1.0] {
                errors.push(
                    "FDM CUDA OerstedCylinder supports only the canonical +z axis until the native arbitrary-axis geometry kernel is qualified"
                        .to_string(),
                );
            }
            if !matches!(time_dependence, None | Some(TimeDependenceIR::Constant)) {
                errors.push(
                    "FDM CUDA time-dependent OerstedCylinder is not executable until every RK stage receives its own source time; use Constant or device='cpu'"
                        .to_string(),
                );
            }
        }
    }
    reject_fdm_spatial_material_fields(problem, "FDM", &mut errors);
    let boundary_correction = problem
        .backend_policy
        .discretization_hints
        .as_ref()
        .and_then(|hints| hints.fdm.as_ref())
        .and_then(|fdm| fdm.boundary_correction.as_deref());
    if problem.backend_policy.execution_precision == ExecutionPrecision::Single
        && runtime_requests_cuda(problem)
        && boundary_correction.is_some_and(|value| value != "none")
    {
        errors.push(format!(
            "FDM execution_precision='single' with CUDA and boundary_correction='{correction}' is capability-gated until FP32 sub-cell field/energy parity is qualified; use execution_precision='double' or boundary_correction='none'",
            correction = boundary_correction.unwrap_or("?"),
        ));
    }
    let has_any_mechanics = has_magnetoelastic || crate::mechanics::problem_has_v2_mechanics(problem);
    if !(enable_exchange
        || enable_demag
        || external_field.is_some()
        || has_static_field_map
        || has_dipolar_tip_field
        || has_rotated_interfacial_dmi
        || has_any_mechanics
        || has_referenced_material_anisotropy(problem))
    {
        errors.push(
        "the current executable FDM path requires Exchange, Demag, Zeeman, StaticFieldMap, RotatedInterfacialDmi, or nonzero anisotropy in a referenced material"
                .to_string(),
        );
    }
    let has_open_magnetic_boundary = problem.pbc.as_ref().is_none_or(|pbc| {
        pbc.axes
            .iter()
            .any(|axis| matches!(axis, AxisBoundary::Open))
    });
    if has_nonzero_rotated_interfacial_dmi && has_open_magnetic_boundary && !enable_exchange {
        errors.push(
            "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition"
                .to_string(),
        );
    }
    if has_rotated_interfacial_dmi && (has_bulk_dmi || has_interfacial_dmi) {
        errors.push(
            "RotatedInterfacialDmi cannot be combined with InterfacialDmi or BulkDmi until independent native field and energy channels are implemented"
                .to_string(),
        );
    }
    if let Some(pbc) = problem.pbc.as_ref() {
        if let Err(reason) = pbc.resolve_demag_boundary(enable_demag) {
            errors.push(reason);
        }
        if problem.backend_policy.execution_precision == ExecutionPrecision::Single
            && runtime_requests_cuda(problem)
            && pbc.has_any_periodic()
        {
            errors.push(
                "FDM execution_precision='single' with CUDA and periodic axes is capability-gated until FP32 seam exchange parity is qualified; use execution_precision='double'"
                    .to_string(),
            );
        }
        let boundary_correction = problem
            .backend_policy
            .discretization_hints
            .as_ref()
            .and_then(|hints| hints.fdm.as_ref())
            .and_then(|fdm| fdm.boundary_correction.as_deref());
        if pbc.has_any_periodic()
            && boundary_correction.is_some_and(|value| value != "none" && value != "volume")
        {
            errors.push(format!(
                "FDM boundary_correction='{correction}' with periodic axes is capability-gated; use boundary_correction='volume' (T0) or 'none'",
                correction = boundary_correction.unwrap_or("?"),
            ));
        }
    }

    if problem.magnets.len() != 1 {
        errors.push(format!(
            "Phase 1 supports exactly one magnet, found {}",
            problem.magnets.len()
        ));
    }
    let region_to_geometry: BTreeMap<&str, &str> = problem
        .regions
        .iter()
        .map(|region| (region.name.as_str(), region.geometry.as_str()))
        .collect();
    let geometry_by_name: BTreeMap<&str, &GeometryEntryIR> = problem
        .geometry
        .entries
        .iter()
        .map(|entry| (entry.name(), entry))
        .collect();
    let Some(magnet) = problem.magnets.first() else {
        return Err(PlanError { reasons: errors });
    };
    let Some(geometry_name) = region_to_geometry.get(magnet.region.as_str()).copied() else {
        errors.push(format!(
            "magnet '{}' references region '{}' with no geometry binding",
            magnet.name, magnet.region
        ));
        return Err(PlanError { reasons: errors });
    };
    let Some(geometry) = geometry_by_name.get(geometry_name).copied() else {
        errors.push(format!(
            "magnet '{}' references geometry '{}' which is missing from geometry.entries",
            magnet.name, geometry_name
        ));
        return Err(PlanError { reasons: errors });
    };
    let shape = match ir_to_shape(geometry) {
        Ok(shape) => shape,
        Err(e) => {
            errors.push(e);
            return Err(PlanError { reasons: errors });
        }
    };
    // Geometry assets carry a Cartesian/world-space origin.  A top-level
    // Translate is already materialized by the Python asset pipeline; it is
    // only used below when sampling the object's local texture coordinates.
    let top_level_translation = match extract_multilayer_geometry(geometry) {
        Ok(placed) => placed.translation,
        Err(e) => {
            errors.push(e);
            return Err(PlanError { reasons: errors });
        }
    };

    let cell_size = match &problem.backend_policy.discretization_hints {
        Some(DiscretizationHintsIR { fdm: Some(fdm), .. }) => {
            match cell_for_magnet(fdm, magnet.name.as_str()) {
                Ok(cell) => cell,
                Err(reason) => {
                    errors.push(reason);
                    [1e-9, 1e-9, 1e-9]
                }
            }
        }
        _ => {
            errors.push(
                "FDM discretization hints (cell size) are required for Phase 1 execution"
                    .to_string(),
            );
            [1e-9, 1e-9, 1e-9]
        }
    };

    validate_executable_outputs_with_mtj(
        &problem.study.sampling().outputs,
        enable_exchange,
        enable_demag,
        external_field.is_some() || has_static_field_map,
        enable_oersted,
        has_interfacial_dmi,
        has_bulk_dmi,
        has_rotated_interfacial_dmi,
        has_rotated_interfacial_dmi,
        false,
        has_any_mechanics && !problem.study.disables_mechanics(),
        crate::validate::MechanicalOutputMode::for_problem(problem, resolved_backend),
        problem
            .energy_terms
            .iter()
            .any(|term| matches!(term, EnergyTermIR::ThermalNoise { .. })),
        has_prescribed_zeeman_mask_source(problem),
        !problem.field_drives.is_empty() || !problem.mask_field_drives.is_empty(),
        // Transport field outputs are study-level declarations.  A stage may
        // deliberately disable the complete charge->spin->torque pipeline
        // (for example during zero-current relaxation), so validation must
        // still accept the declarations for later active stages.
        !problem.spin_transport_modules.is_empty(),
        false,
        false,
        !problem.magnets.is_empty(),
        &mut errors,
    );
    if problem.study.sampling().outputs.iter().any(|output| {
        matches!(
            output,
            fullmag_ir::OutputIR::Field { name, .. }
                | fullmag_ir::OutputIR::FieldAuto { name, .. }
                | fullmag_ir::OutputIR::FieldResolvedAuto { name, .. }
                if name == "H_therm"
        ) || matches!(output, fullmag_ir::OutputIR::Snapshot { field, .. } if field == "H_therm")
    }) {
        errors.push(
            "FDM field output 'H_therm' is not materialized by the current CPU or CUDA observables; request H_eff or remove H_therm"
                .to_string(),
        );
    }
    if runtime_requests_cuda(problem)
        && problem.study.sampling().outputs.iter().any(|output| {
            matches!(
                output,
                fullmag_ir::OutputIR::Field { name, .. }
                    | fullmag_ir::OutputIR::FieldAuto { name, .. }
                    | fullmag_ir::OutputIR::FieldResolvedAuto { name, .. }
                    if name == "H_dmi"
            ) || matches!(output, fullmag_ir::OutputIR::Snapshot { field, .. } if field == "H_dmi")
        })
    {
        errors.push(
            "FDM CUDA field output 'H_dmi' is not materialized by the native observables; request device='cpu' or remove H_dmi"
                .to_string(),
        );
    }
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double
        && !runtime_requests_cuda(problem)
    {
        errors.push(
            "execution_precision='single' requires a CUDA device; the CPU reference runner supports only 'double'"
                .to_string(),
        );
    }

    let provided_grid_asset = problem.geometry_assets.as_ref().and_then(|assets| {
        assets
            .fdm_grid_assets
            .iter()
            .find(|asset| asset.geometry_name == geometry.name())
    });

    let (
        mut bounding_size,
        mut active_mask,
        mut grid_cells,
        mut native_origin,
        mut used_precomputed_asset,
    ) = if let Some(asset) = provided_grid_asset {
        validate_grid_asset_cell_size(asset, cell_size, &mut errors);
        let origin = asset.origin;
        (
            [
                asset.cells[0] as f64 * asset.cell_size[0],
                asset.cells[1] as f64 * asset.cell_size[1],
                asset.cells[2] as f64 * asset.cell_size[2],
            ],
            Some(asset.active_mask.clone()),
            asset.cells,
            origin,
            true,
        )
    } else {
        let (bounding_size, active_mask, grid_cells, origin) =
            voxelize_shape(&shape, cell_size, &mut errors);
        (bounding_size, active_mask, grid_cells, origin, false)
    };
    if has_nonzero_rotated_interfacial_dmi
        && !enable_exchange
        && active_mask
            .as_deref()
            .is_some_and(|mask| mask.iter().any(|active| !active))
    {
        errors.push(
            "RotatedInterfacialDmi with an active-mask material boundary requires Exchange for the coupled natural boundary condition"
                .to_string(),
        );
    }

    let mut transport_object_masks = BTreeMap::new();
    let mut transport_region_masks = BTreeMap::new();
    if !active_transport_graph.spin_module_ids.is_empty() {
        let resolved = transport_common_grid(
            problem,
            magnet,
            geometry,
            &shape,
            cell_size,
            &active_transport_graph,
        )?;
        if let Some(asset) = provided_grid_asset {
            // Transport still derives every mask on the analytic charge domain.
            // A precomputed magnetic grid can witness continuity across a
            // staged current only if it describes exactly that same domain.
            let matches_grid = asset.cells == resolved.2
                && (0..3).all(|axis| {
                    let tolerance = GRID_TOLERANCE * cell_size[axis];
                    (asset.origin[axis] - resolved.3[axis]).abs() <= tolerance
                        && (asset.cell_size[axis] - cell_size[axis]).abs() <= tolerance
                })
                && asset.active_mask == resolved.1;
            if !matches_grid {
                return Err(PlanError {
                    reasons: vec![format!(
                        "FDM transport precomputed magnetic grid '{}' differs from the analytic common grid",
                        asset.geometry_name
                    )],
                });
            }
        }
        bounding_size = resolved.0;
        active_mask = Some(resolved.1);
        grid_cells = resolved.2;
        native_origin = resolved.3;
        transport_object_masks = resolved.4;
        transport_region_masks = resolved.5;
        used_precomputed_asset = false;
    }

    if !used_precomputed_asset {
        validate_realized_grid(
            "geometry",
            bounding_size,
            grid_cells,
            cell_size,
            &mut errors,
        );
    }

    let resolved_periodic_images = match problem.pbc.as_ref() {
        Some(pbc) => match pbc
            .resolve_periodic_images(grid_cells, problem.backend_policy.execution_precision)
        {
            Ok(resolved) => resolved,
            Err(reason) => {
                errors.push(reason);
                None
            }
        },
        None => None,
    };

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let current_transports =
        resolve_current_transports(problem, CurrentTransportExecutableLane::Fdm)?;
    let spin_torque =
        resolve_legacy_spin_torque(problem, SpinTorqueExecutableLane::Fdm, &current_transports)?;
    let sot = resolve_sot_fields(problem, &current_transports, false)?;

    let magnet = &problem.magnets[0];
    let material = problem
        .materials
        .iter()
        .find(|m| m.name == magnet.material)
        .expect("validation should have caught missing material");

    let grid_cost = checked_fdm_grid_cost(grid_cells, FDM_GRID_ESTIMATED_BYTES_PER_CELL)?;
    let n_cells = usize::try_from(grid_cost.cells).map_err(|_| PlanError {
        reasons: vec![format!(
            "fdm_grid_cell_count_not_addressable: cells={} requested_counts={:?}",
            grid_cost.cells, grid_cells
        )],
    })?;
    let static_external_field_xyz = resolve_static_external_field_map(problem, n_cells)?;
    if static_external_field_xyz.is_some() && enable_oersted {
        return Err(PlanError {
            reasons: vec![
                "StaticFieldMap cannot be combined with an Oersted energy term in the current native FDM lane; use one resolved per-cell field source at a time"
                    .to_string(),
            ],
        });
    }
    let mut initial_magnetization = match &magnet.initial_magnetization {
        Some(InitialMagnetizationIR::Uniform { value }) => {
            if let Some(ref mask) = active_mask {
                mask.iter()
                    .map(|&active| if active { *value } else { [0.0, 0.0, 0.0] })
                    .collect()
            } else {
                vec![*value; n_cells]
            }
        }
        Some(InitialMagnetizationIR::RandomSeeded { seed }) => {
            let mut vectors = generate_random_unit_vectors(*seed, n_cells);
            if let Some(ref mask) = active_mask {
                for (index, active) in mask.iter().enumerate() {
                    if !active {
                        vectors[index] = [0.0, 0.0, 0.0];
                    }
                }
            }
            vectors
        }
        Some(InitialMagnetizationIR::SampledField { values }) => {
            if values.len() != n_cells {
                return Err(PlanError {
                    reasons: vec![format!(
                        "magnet '{}' sampled field length mismatch on resolved FDM grid: expected {}, actual {}",
                        magnet.name,
                        n_cells,
                        values.len()
                    )],
                });
            }
            values.clone()
        }
        Some(InitialMagnetizationIR::PresetTexture {
            preset_kind,
            preset_params,
            mapping,
            texture_transform,
            preset_version,
        }) => {
            eprintln!(
                "[fullmag-plan][mag-texture] sampling preset '{}' for FDM magnet '{}' (cells={} active={}) mapping=({}/{}/{}) T=[{:+.3e},{:+.3e},{:+.3e}]m S=[{:+.3e},{:+.3e},{:+.3e}]",
                preset_kind,
                magnet.name,
                n_cells,
                active_mask
                    .as_ref()
                    .map(|mask| mask.iter().filter(|active| **active).count())
                    .unwrap_or(n_cells),
                mapping.space,
                mapping.projection,
                mapping.clamp_mode,
                texture_transform.translation[0],
                texture_transform.translation[1],
                texture_transform.translation[2],
                texture_transform.scale[0],
                texture_transform.scale[1],
                texture_transform.scale[2],
            );
            let mut points = grid_sample_points(
                grid_cells,
                cell_size,
                native_origin,
                top_level_translation,
                active_mask.as_ref(),
            );
            if mapping.space.eq_ignore_ascii_case("region") {
                set_texture_sample_region_positions(
                    &mut points,
                    shape_texture_region_center_in_object_space(&shape, top_level_translation),
                );
            }
            let target_bounds_extent = shape_local_bounds(&shape)
                .map(|(min_b, max_b)| {
                    [
                        (max_b[0] - min_b[0]).max(1.0e-12),
                        (max_b[1] - min_b[1]).max(1.0e-12),
                        (max_b[2] - min_b[2]).max(1.0e-12),
                    ]
                })
                .or_else(|| {
                    Some([
                        (grid_cells[0] as f64 * cell_size[0]).max(1.0e-12),
                        (grid_cells[1] as f64 * cell_size[1]).max(1.0e-12),
                        (grid_cells[2] as f64 * cell_size[2]).max(1.0e-12),
                    ])
                });
            match sample_preset_texture_versioned_with_bounds(
                preset_kind,
                *preset_version,
                &preset_params,
                mapping,
                texture_transform,
                &points,
                target_bounds_extent,
            ) {
                Ok(values) => values,
                Err(message) => {
                    return Err(PlanError {
                        reasons: vec![format!("magnet '{}': {}", magnet.name, message)],
                    });
                }
            }
        }
        None => {
            if let Some(ref mask) = active_mask {
                mask.iter()
                    .map(|&active| {
                        if active {
                            [1.0, 0.0, 0.0]
                        } else {
                            [0.0, 0.0, 0.0]
                        }
                    })
                    .collect()
            } else {
                vec![[1.0, 0.0, 0.0]; n_cells]
            }
        }
    };

    let controls = planned_study_controls(problem, resolved_backend, &mut errors);
    let requested_integrator = controls.requested_integrator;
    let integrator = controls.integrator;
    if spin_torque.slonczewski_time_expression.is_some() {
        if integrator != Some(IntegratorChoice::Rk45) {
            errors.push(
                "Slonczewski time_expression requires the resolved FDM RK45 integrator".into(),
            );
        }
    }
    if !problem.field_drives.is_empty() && integrator == Some(IntegratorChoice::Abm3) {
        errors.push(
            "RegionalFieldDrive is not executable with ABM3 because the multistep history has no qualified discontinuity/event restart contract; use heun, rk4, rk23, or rk45"
                .to_string(),
        );
    }
    if integrator == Some(IntegratorChoice::Abm3)
        && (has_thermal_noise || thermal_temperature.unwrap_or(0.0) > 0.0)
    {
        errors.push(
            "ABM3 is not executable with Brown thermal noise because the fixed-step multistep history has no qualified stochastic replay contract; use fixed-step Heun"
                .to_string(),
        );
    }
    let fixed_timestep = controls.fixed_timestep;
    let gyromagnetic_ratio = controls.gyromagnetic_ratio;
    let relaxation = controls.relaxation;
    let adaptive_timestep = controls.adaptive_timestep;
    let field_refresh = controls.field_refresh;
    let projection_policy = problem
        .backend_policy
        .discretization_hints
        .as_ref()
        .and_then(|hints| hints.fdm.as_ref())
        .and_then(|hints| hints.projection_policy)
        .unwrap_or_default();
    let fft = plan_fdm_fft(problem, enable_demag, &mut errors);
    if adaptive_timestep.is_some()
        && (has_thermal_noise || thermal_temperature.unwrap_or(0.0) > 0.0)
    {
        errors.push(
            "adaptive_timestep with Brown thermal noise is not executable until the accepted-step SDE replay contract is qualified; use fixed-step Heun"
                .to_string(),
        );
    }
    if adaptive_timestep.is_some()
        && runtime_requests_cuda(problem)
        && !active_transport_graph.spin_module_ids.is_empty()
    {
        errors.push(
            "adaptive_cuda_fdm_spin_transport_unsupported: device-side RK23/RK45 retry cannot bind the current host-owned spin-transport transaction; use a fixed timestep or device='cpu'"
                .to_string(),
        );
    }
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let active_count = active_mask
        .as_ref()
        .map(|mask| mask.iter().filter(|&&active| active).count())
        .unwrap_or(n_cells);
    if active_count == 0 {
        return Err(PlanError {
            reasons: vec![format!(
                "fdm_empty_active_mask: geometry '{}' produced 0 active cells on grid {:?} (cell_size={:?}); check CSG subtraction/intersection or refine cell_size",
                geometry.name(),
                grid_cells,
                cell_size
            )],
        });
    }
    let owner_names = fdm_owner_names(magnet, geometry.name());
    let (region_mask, region_index_by_id) = materialize_object_region_mask(
        problem,
        &owner_names,
        grid_cells,
        cell_size,
        native_origin,
        top_level_translation,
        active_mask.as_ref(),
        &mut errors,
    );
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }
    let sot_active_mask = sot
        .target
        .as_ref()
        .map(|target| {
            materialize_prescribed_sot_target_mask(
                problem,
                target,
                &owner_names,
                &region_mask,
                &region_index_by_id,
                active_mask.as_deref(),
            )
        })
        .transpose()?;
    let slonczewski_active_mask = spin_torque
        .slonczewski_target
        .as_ref()
        .map(|target| {
            materialize_prescribed_sot_target_mask(
                problem,
                target,
                &owner_names,
                &region_mask,
                &region_index_by_id,
                active_mask.as_deref(),
            )
        })
        .transpose()?;
    apply_region_texture_overrides(
        problem,
        &owner_names,
        &region_index_by_id,
        &region_mask,
        grid_cells,
        cell_size,
        native_origin,
        top_level_translation,
        active_mask.as_ref(),
        &mut initial_magnetization,
        &mut errors,
    );
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }
    let inter_region_exchange =
        materialize_region_exchange_couplings(problem, &region_index_by_id, &mut errors);
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let sample_points = grid_sample_points(
        grid_cells,
        cell_size,
        native_origin,
        top_level_translation,
        active_mask.as_ref(),
    );
    let point_coords: Vec<[f64; 3]> = sample_points.iter().map(|p| p.position_world).collect();
    let material_sampling = fdm_material_sampling(cell_size, active_mask.as_deref());
    let antenna_zeeman_masks =
        resolve_prescribed_zeeman_masks(problem, &point_coords, active_mask.as_deref())?;

    // Resolve Ms field
    let ms_field_resolved = crate::material::resolve_spatial_parameter_for_owners(
        problem,
        magnet.name.as_str(),
        &owner_names,
        fullmag_ir::MaterialParameterNameIR::Ms,
        material.saturation_magnetisation,
        &point_coords,
        material_sampling,
        top_level_translation,
    );
    let mut ms_field_opt = match ms_field_resolved {
        Ok(v) => {
            let is_uniform = v
                .iter()
                .all(|&val| (val - material.saturation_magnetisation).abs() <= 1e-12);
            if is_uniform {
                None
            } else {
                Some(v)
            }
        }
        Err(e) => {
            errors.push(e);
            return Err(PlanError { reasons: errors });
        }
    };

    // Resolve Aex field
    let aex_field_resolved = crate::material::resolve_spatial_parameter_for_owners(
        problem,
        magnet.name.as_str(),
        &owner_names,
        fullmag_ir::MaterialParameterNameIR::Aex,
        material.exchange_stiffness,
        &point_coords,
        material_sampling,
        top_level_translation,
    );
    let mut aex_field_opt = match aex_field_resolved {
        Ok(v) => {
            if has_nonzero_rotated_interfacial_dmi {
                if let Err(reason) = validate_rotated_dmi_boundary_exchange_stiffness(
                    problem,
                    grid_cells,
                    active_mask.as_deref(),
                    Some(v.as_slice()),
                    material.exchange_stiffness,
                ) {
                    errors.push(reason);
                }
            }
            let is_uniform = v.iter().all(|value| {
                let scale = value
                    .abs()
                    .max(material.exchange_stiffness.abs())
                    .max(f64::MIN_POSITIVE);
                (*value - material.exchange_stiffness).abs() <= 64.0 * f64::EPSILON * scale
            });
            if is_uniform {
                None
            } else {
                Some(v)
            }
        }
        Err(e) => {
            errors.push(e);
            return Err(PlanError { reasons: errors });
        }
    };
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    // Resolve alpha field
    let alpha_field_resolved = crate::material::resolve_spatial_parameter_for_owners(
        problem,
        magnet.name.as_str(),
        &owner_names,
        fullmag_ir::MaterialParameterNameIR::Alpha,
        material.damping,
        &point_coords,
        material_sampling,
        top_level_translation,
    );
    let alpha_field_opt = match alpha_field_resolved {
        Ok(v) => {
            let is_uniform = v.iter().all(|&val| (val - material.damping).abs() <= 1e-12);
            if is_uniform {
                None
            } else {
                Some(v)
            }
        }
        Err(e) => {
            errors.push(e);
            return Err(PlanError { reasons: errors });
        }
    };

    let has_param_override = |param: fullmag_ir::MaterialParameterNameIR| {
        problem.object_regions.iter().any(|r| {
            r.enabled
                && owner_names.contains(&r.owner_object.as_str())
                && r.material_overrides.iter().any(|o| o.parameter == param)
        }) || problem.material_parameter_fields.iter().any(|f| {
            owner_names.contains(&f.owner_object.as_str())
                && f.parameter == param
                && f.region_id.as_deref().is_none_or(|rid| {
                    problem.object_regions.iter().any(|r| r.enabled && r.region_id == rid)
                })
        })
    };
    if let Some(direct) = material.ku_field.as_ref() {
        if direct.len() != n_cells || direct.iter().any(|v| !v.is_finite()) {
            errors.push(format!(
                "material '{}' ku_field length/values invalid for {}x{}x{} grid ({} cells)",
                material.name, grid_cells[0], grid_cells[1], grid_cells[2], n_cells
            ));
            return Err(PlanError { reasons: errors });
        }
    }
    if let Some(direct) = material.ku2_field.as_ref() {
        if direct.len() != n_cells || direct.iter().any(|v| !v.is_finite()) {
            errors.push(format!(
                "material '{}' ku2_field length/values invalid for {}x{}x{} grid ({} cells)",
                material.name, grid_cells[0], grid_cells[1], grid_cells[2], n_cells
            ));
            return Err(PlanError { reasons: errors });
        }
    }
    let mut ku1_field_opt = if has_param_override(fullmag_ir::MaterialParameterNameIR::Ku1) {
        let base_ku1 = material.uniaxial_anisotropy.unwrap_or(0.0);
        let v = crate::material::resolve_spatial_parameter_for_owners(
            problem,
            magnet.name.as_str(),
            &owner_names,
            fullmag_ir::MaterialParameterNameIR::Ku1,
            base_ku1,
            &point_coords,
            material_sampling,
            top_level_translation,
        )
        .map_err(|e| PlanError { reasons: vec![e] })?;
        let is_uniform = v.iter().all(|value| {
            let scale = value.abs().max(base_ku1.abs()).max(f64::MIN_POSITIVE);
            (*value - base_ku1).abs() <= 64.0 * f64::EPSILON * scale
        });
        if is_uniform { None } else { Some(v) }
    } else {
        material.ku_field.clone()
    };
    let mut ku2_field_opt = if has_param_override(fullmag_ir::MaterialParameterNameIR::Ku2) {
        let base_ku2 = material.uniaxial_anisotropy_k2.unwrap_or(0.0);
        let v = crate::material::resolve_spatial_parameter_for_owners(
            problem,
            magnet.name.as_str(),
            &owner_names,
            fullmag_ir::MaterialParameterNameIR::Ku2,
            base_ku2,
            &point_coords,
            material_sampling,
            top_level_translation,
        )
        .map_err(|e| PlanError { reasons: vec![e] })?;
        let is_uniform = v.iter().all(|value| {
            let scale = value.abs().max(base_ku2.abs()).max(f64::MIN_POSITIVE);
            (*value - base_ku2).abs() <= 64.0 * f64::EPSILON * scale
        });
        if is_uniform { None } else { Some(v) }
    } else {
        material.ku2_field.clone()
    };
    let a_perp_has_override = has_param_override(fullmag_ir::MaterialParameterNameIR::AexPerp);
    let mut exchange_stiffness_perp = material.exchange_stiffness_perp;
    let mut a_perp_field_opt = if a_perp_has_override {
        let base_a_perp = material
            .exchange_stiffness_perp
            .unwrap_or(material.exchange_stiffness);
        let v = crate::material::resolve_spatial_parameter_for_owners(
            problem,
            magnet.name.as_str(),
            &owner_names,
            fullmag_ir::MaterialParameterNameIR::AexPerp,
            base_a_perp,
            &point_coords,
            material_sampling,
            top_level_translation,
        )
        .map_err(|e| PlanError { reasons: vec![e] })?;
        exchange_stiffness_perp = Some(v[0]);
        let is_uniform = v.iter().all(|value| {
            let scale = value.abs().max(v[0].abs()).max(f64::MIN_POSITIVE);
            (*value - v[0]).abs() <= 64.0 * f64::EPSILON * scale
        });
        if is_uniform { None } else { Some(v) }
    } else if let Some(ref pre) = material.a_perp_field {
        if pre.len() != n_cells || pre.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err(PlanError {
                reasons: vec![format!(
                    "material '{}' a_perp_field length/values invalid for {}x{}x{} grid ({} cells)",
                    material.name, grid_cells[0], grid_cells[1], grid_cells[2], n_cells
                )],
            });
        }
        exchange_stiffness_perp.get_or_insert(pre[0]);
        Some(pre.clone())
    } else {
        None
    };
    let tc_has_override = has_param_override(fullmag_ir::MaterialParameterNameIR::Tc);
    let mut curie_temperature = material.curie_temperature.or_else(|| {
        problem
            .thermodynamics
            .as_ref()
            .and_then(|t| t.scaling.as_ref().map(|s| s.tc0_k))
    });
    let tc_field_opt = if tc_has_override {
        let base_tc = curie_temperature.unwrap_or(61.0);
        let v = crate::material::resolve_spatial_parameter_for_owners(
            problem,
            magnet.name.as_str(),
            &owner_names,
            fullmag_ir::MaterialParameterNameIR::Tc,
            base_tc,
            &point_coords,
            material_sampling,
            top_level_translation,
        )
        .map_err(|e| PlanError { reasons: vec![e] })?;
        curie_temperature = Some(v[0]);
        let is_uniform = v.iter().all(|value| {
            let scale = value.abs().max(v[0].abs()).max(f64::MIN_POSITIVE);
            (*value - v[0]).abs() <= 64.0 * f64::EPSILON * scale
        });
        if is_uniform { None } else { Some(v) }
    } else if let Some(ref pre) = material.curie_temperature_field {
        if pre.len() != n_cells || pre.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return Err(PlanError {
                reasons: vec![format!(
                    "material '{}' curie_temperature_field length/values invalid for {}x{}x{} grid ({} cells)",
                    material.name, grid_cells[0], grid_cells[1], grid_cells[2], n_cells
                )],
            });
        }
        curie_temperature.get_or_insert(pre[0]);
        Some(pre.clone())
    } else {
        None
    };
    let dind_has_override = has_param_override(fullmag_ir::MaterialParameterNameIR::Dind);
    let mut dind_cell_values_opt: Option<Vec<f64>> = if dind_has_override {
        let base_dind = problem
            .energy_terms
            .iter()
            .find_map(|t| match t {
                EnergyTermIR::InterfacialDmi { d, .. } => Some(*d),
                _ => None,
            })
            .or(material.interfacial_dmi)
            .unwrap_or(0.0);
        let v = crate::material::resolve_spatial_parameter_for_owners(
            problem,
            magnet.name.as_str(),
            &owner_names,
            fullmag_ir::MaterialParameterNameIR::Dind,
            base_dind,
            &point_coords,
            material_sampling,
            top_level_translation,
        )
        .map_err(|e| PlanError { reasons: vec![e] })?;
        Some(v)
    } else if let Some(ref pre) = material.dind_field {
        if pre.len() != n_cells || pre.iter().any(|v| !v.is_finite()) {
            return Err(PlanError {
                reasons: vec![format!(
                    "material '{}' dind_field length/values invalid for {}x{}x{} grid ({} cells)",
                    material.name, grid_cells[0], grid_cells[1], grid_cells[2], n_cells
                )],
            });
        }
        Some(pre.clone())
    } else {
        None
    };
    let base_axis = match material.anisotropy_axis {
        Some(axis) => {
            let norm_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
            if !axis.iter().all(|c| c.is_finite()) || norm_sq <= 1e-30 {
                return Err(PlanError {
                    reasons: vec![format!(
                        "material '{}' anisotropy_axis must be finite and non-zero",
                        material.name
                    )],
                });
            }
            let inv = norm_sq.sqrt().recip();
            [axis[0] * inv, axis[1] * inv, axis[2] * inv]
        }
        None => [0.0, 0.0, 1.0],
    };
    let normal_context = crate::surface_normal::SurfaceNormalContext::FdmGrid {
        grid_cells,
        cell_size,
        active_mask: active_mask.as_deref(),
    };
    let mut axis_resolved = crate::material::resolve_spatial_vector_parameter_for_owners_with_context(
        problem,
        &owner_names,
        fullmag_ir::MaterialParameterNameIR::AnisotropyAxis,
        base_axis,
        &point_coords,
        material_sampling,
        top_level_translation,
        &std::collections::BTreeSet::new(),
        normal_context,
    )
    .map_err(|e| PlanError { reasons: vec![e] })?;

    let mut voronoi_realizations = Vec::new();
    let mut exchange_faces_opt: Option<(Vec<f64>, Vec<f64>, Vec<f64>)> = None;
    if let Some(spec) = problem
        .voronoi_fields
        .iter()
        .find(|v| owner_names.contains(&v.object_id.as_str()))
    {
        let base_ms = ms_field_opt
            .as_deref()
            .map(|v| v.to_vec())
            .unwrap_or_else(|| vec![material.saturation_magnetisation; n_cells]);
        let syn = crate::voronoi::synthesize_voronoi_points(
            spec,
            &point_coords,
            active_mask.as_deref(),
            &base_ms,
            &axis_resolved,
        )
        .map_err(|e| PlanError { reasons: vec![e] })?;
        ms_field_opt = Some(syn.ms_values);
        ku1_field_opt = Some(syn.ku1_values);
        axis_resolved = syn.axis_values;
        if (spec.gb_exchange_scale - 1.0).abs() > 1e-12 {
            let base_a = aex_field_opt
                .as_deref()
                .map(|v| v.to_vec())
                .unwrap_or_else(|| vec![material.exchange_stiffness; n_cells]);
            let periodic_flags = [
                problem.pbc.as_ref().is_some_and(|p| p.is_periodic(0)),
                problem.pbc.as_ref().is_some_and(|p| p.is_periodic(1)),
                problem.pbc.as_ref().is_some_and(|p| p.is_periodic(2)),
            ];
            exchange_faces_opt = Some(crate::voronoi::build_fdm_exchange_faces(
                grid_cells,
                &base_a,
                &syn.grain_ids,
                active_mask.as_deref(),
                periodic_flags,
                spec.gb_exchange_scale,
            ));
        }
        voronoi_realizations.push(syn.provenance);
    }
    let anisotropy_axis_differs = axis_resolved.iter().enumerate().any(|(idx, a)| {
        active_mask.as_deref().is_none_or(|mask| mask[idx])
            && ((a[0] - base_axis[0]).abs() > 1e-12
                || (a[1] - base_axis[1]).abs() > 1e-12
                || (a[2] - base_axis[2]).abs() > 1e-12)
    });
    let anisotropy_axis_field_opt = anisotropy_axis_differs.then_some(axis_resolved);
    let (exchange_face_x_plus, exchange_face_y_plus, exchange_face_z_plus) = match exchange_faces_opt
    {
        Some((fx, fy, fz)) => (Some(fx), Some(fy), Some(fz)),
        None => (None, None, None),
    };
    let resolved_anisotropy_axis = material.anisotropy_axis.or_else(|| {
        (ku1_field_opt.is_some() || ku2_field_opt.is_some() || anisotropy_axis_field_opt.is_some())
            .then_some(base_axis)
    });

    let material_field_plans = crate::material::build_material_field_plans_for_owners(
        problem,
        magnet.object_id.as_deref().unwrap_or(&magnet.name),
        &owner_names,
        fullmag_ir::MaterialFieldLocationIR::Cell,
    );

    let geometry_label = match &shape {
        GeometryShape::Box { .. } if used_precomputed_asset => format!(
            "Box geometry used precomputed FDM grid asset: {}x{}x{} cells",
            grid_cells[0], grid_cells[1], grid_cells[2]
        ),
        GeometryShape::Box { .. } => format!(
            "Box geometry lowered to {}x{}x{} grid",
            grid_cells[0], grid_cells[1], grid_cells[2]
        ),
        GeometryShape::Cylinder { radius, .. } if used_precomputed_asset => format!(
            "Cylinder (r={:.3e}) used precomputed FDM grid asset: {}x{}x{} cells, {}/{} active cells",
            radius, grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Cylinder { radius, .. } => format!(
            "Cylinder (r={:.3e}) voxelized to {}x{}x{} grid, {}/{} active cells",
            radius, grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Sphere { radius } => format!(
            "Sphere (r={:.3e}) voxelized to {}x{}x{} grid, {}/{} active cells",
            radius, grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Ellipsoid { radii } => format!(
            "Ellipsoid (radii=[{:.3e}, {:.3e}, {:.3e}]) voxelized to {}x{}x{} grid, {}/{} active cells",
            radii[0], radii[1], radii[2], grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Ellipse { radii, height } => format!(
            "Ellipse (radii=[{:.3e}, {:.3e}], h={:.3e}) voxelized to {}x{}x{} grid, {}/{} active cells",
            radii[0], radii[1], height, grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Cone {
            radius_bottom,
            radius_top,
            height,
            ..
        } => format!(
            "Cone (r0={:.3e}, r1={:.3e}, h={:.3e}) voxelized to {}x{}x{} grid, {}/{} active cells",
            radius_bottom, radius_top, height, grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Torus {
            major_radius,
            minor_radius,
            ..
        } => format!(
            "Torus (R={:.3e}, r={:.3e}) voxelized to {}x{}x{} grid, {}/{} active cells",
            major_radius, minor_radius, grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::PolygonPrism {
            vertices_xy,
            thickness,
        } => format!(
            "PolygonPrism (n={}, t={:.3e}) voxelized to {}x{}x{} grid, {}/{} active cells",
            vertices_xy.len(), thickness, grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::SinWaveguide {
            period, amplitude, ..
        } => format!(
            "SinWaveguide (period={:.3e}, amplitude={:.3e}) voxelized to {}x{}x{} grid, {}/{} active cells",
            period, amplitude, grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::ArchWaveguide { arch_height, .. } => format!(
            "ArchWaveguide (arch_height={:.3e}) voxelized to {}x{}x{} grid, {}/{} active cells",
            arch_height, grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::WrinkleShell { thickness, .. } => format!(
            "WrinkleShell (thickness={:.3e}) voxelized to {}x{}x{} grid, {}/{} active cells",
            thickness, grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Woodpile(_) => "Woodpile requires FEM and cannot supply an FDM grid".into(),
        GeometryShape::Imported { format, .. } => format!(
            "Imported geometry ({format}) used precomputed FDM grid asset: {}x{}x{} cells, {}/{} active cells",
            grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Difference { .. } => format!(
            "CSG Difference voxelized to {}x{}x{} grid, {}/{} active cells",
            grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Union { .. } => format!(
            "CSG Union voxelized to {}x{}x{} grid, {}/{} active cells",
            grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Intersection { .. } => format!(
            "CSG Intersection voxelized to {}x{}x{} grid, {}/{} active cells",
            grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Translate { .. } => format!(
            "Translated geometry voxelized to {}x{}x{} grid, {}/{} active cells",
            grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Transform { .. } => format!(
            "Transformed geometry voxelized to {}x{}x{} grid, {}/{} active cells",
            grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::SlicePlane { .. } => format!(
            "Sliced geometry voxelized to {}x{}x{} grid, {}/{} active cells",
            grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Xor { .. } => format!(
            "CSG Xor voxelized to {}x{}x{} grid, {}/{} active cells",
            grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
        GeometryShape::Array3D { .. } => format!(
            "Array3D lattice voxelized to {}x{}x{} grid, {}/{} active cells",
            grid_cells[0], grid_cells[1], grid_cells[2], active_count, n_cells
        ),
    };

    let realized_size = [
        grid_cells[0] as f64 * cell_size[0],
        grid_cells[1] as f64 * cell_size[1],
        grid_cells[2] as f64 * cell_size[2],
    ];
    let mut grid_legend = build_fdm_region_legend(problem, &owner_names, &region_index_by_id);
    let grid_object_ids = if transport_object_masks.is_empty() {
        let object_id = magnet.object_id.as_deref().unwrap_or(&magnet.name);
        for entry in &mut grid_legend {
            entry.object_id = object_id.to_string();
        }
        vec![object_id.to_string()]
    } else {
        transport_object_masks.keys().cloned().collect()
    };
    let grid_certificate = FdmGridCertificateIR::new_with_masks(
        native_origin,
        grid_cells,
        cell_size,
        active_count as u64,
        grid_cost.estimated_bytes,
        active_mask.as_deref(),
        &region_mask,
    )
    .map_err(|message| PlanError {
        reasons: vec![format!("invalid resolved FDM grid certificate: {message}")],
    })?
    .with_object_ids(grid_object_ids)
    .with_magnetic_object_id(magnet.object_id.clone().unwrap_or_else(|| magnet.name.clone()))
    .with_region_legend(grid_legend);
    let frozen_spins = resolve_fdm_frozen_spins(
        problem,
        magnet,
        geometry,
        grid_cells,
        cell_size,
        native_origin,
        top_level_translation,
        active_mask.as_deref(),
        &initial_magnetization,
        &grid_certificate,
    )?;
    let active_field_drives: Vec<_> = problem
        .field_drives
        .iter()
        .filter(|drive| crate::util::field_drive_is_active(drive, problem))
        .cloned()
        .collect();
    let regional_field_drive_bases =
        crate::regional_field_drive::resolve_fdm_regional_field_drives(
            &active_field_drives,
            &point_coords,
            active_mask.as_deref(),
            &region_mask,
            Some(&grid_certificate),
            cell_size,
            &problem.geometry.entries,
        )?;
    let time_stage = crate::util::time_stage_context(problem)?;
    let mut mask_field_term_bases = crate::mask_field::resolve_fdm_mask_field_terms(
        problem,
        &crate::mask_field::FdmMaskFieldDomain {
            cell_centres_m: &point_coords,
            active_mask: active_mask.as_deref(),
            region_mask: &region_mask,
            region_legend: &grid_certificate.region_legend,
            target_aliases: &owner_names,
            object_translation_m: top_level_translation,
            stage_start_time_s: time_stage.start_time_s,
        },
    )?;
    if has_dipolar_tip_field {
        let periodic_periods = std::array::from_fn(|ax| {
            problem
                .pbc
                .as_ref()
                .is_some_and(|p| p.is_periodic(ax))
                .then_some(grid_cells[ax] as f64 * cell_size[ax])
        });
        let tip_bases = crate::material::resolve_dipolar_tip_field_bases(
            problem,
            &point_coords,
            active_mask.as_deref(),
            periodic_periods,
            &[],
        )
        .map_err(|e| PlanError { reasons: vec![e] })?;
        mask_field_term_bases.extend(tip_bases);
    }

    // Level 4A thermodynamic Callen-Callen / Kuz'min rescaling (skip when Level 4B LLB evolves |m|).
    let allow_zero_ms = problem.allows_zero_ms();
    let llb = crate::material::resolve_llb_plan(
        problem,
        curie_temperature,
        tc_field_opt.clone(),
        problem.backend_policy.execution_precision,
    )
    .map_err(|e| PlanError { reasons: vec![e] })?;
    let mut scaled_ku1_scalar = material.uniaxial_anisotropy;
    let mut scaled_ku2_scalar = material.uniaxial_anisotropy_k2;
    if llb.is_none() {
        if let Some(law) = problem
            .thermodynamics
            .as_ref()
            .and_then(|t| t.scaling.as_ref())
        {
            let temp_k = crate::material::resolve_thermodynamic_temperature_k(problem, law)
                .map_err(|e| PlanError { reasons: vec![e] })?;
            let mut ms_vec = ms_field_opt
                .take()
                .unwrap_or_else(|| vec![material.saturation_magnetisation; n_cells]);
            let mut a_vec = aex_field_opt
                .take()
                .unwrap_or_else(|| vec![material.exchange_stiffness; n_cells]);
            let mut a_perp_vec = if exchange_stiffness_perp.is_some() || a_perp_field_opt.is_some()
            {
                Some(a_perp_field_opt.take().unwrap_or_else(|| {
                    vec![
                        exchange_stiffness_perp.unwrap_or(material.exchange_stiffness);
                        n_cells
                    ]
                }))
            } else {
                None
            };
            let mut ku1_vec = if ku1_field_opt.is_some() || material.uniaxial_anisotropy.is_some() {
                Some(
                    ku1_field_opt
                        .take()
                        .unwrap_or_else(|| vec![material.uniaxial_anisotropy.unwrap_or(0.0); n_cells]),
                )
            } else {
                None
            };
            let mut ku2_vec =
                if ku2_field_opt.is_some() || material.uniaxial_anisotropy_k2.is_some() {
                    Some(ku2_field_opt.take().unwrap_or_else(|| {
                        vec![material.uniaxial_anisotropy_k2.unwrap_or(0.0); n_cells]
                    }))
                } else {
                    None
                };
            let term_dind = problem.energy_terms.iter().find_map(|t| match t {
                EnergyTermIR::InterfacialDmi { d, .. } => Some(*d),
                _ => None,
            });
            let mut dind_vec =
                if dind_cell_values_opt.is_some() || term_dind.is_some() || material.interfacial_dmi.is_some() {
                    Some(dind_cell_values_opt.take().unwrap_or_else(|| {
                        vec![term_dind.or(material.interfacial_dmi).unwrap_or(0.0); n_cells]
                    }))
                } else {
                    None
                };
            for idx in 0..n_cells {
                let tc_i = tc_field_opt
                    .as_ref()
                    .map(|v| v[idx])
                    .or(curie_temperature)
                    .unwrap_or(law.tc0_k);
                let me = crate::material::evaluate_kuzmin_me(
                    temp_k / tc_i,
                    law.kuzmin_s,
                    law.kuzmin_beta,
                );
                ms_vec[idx] *= me;
                a_vec[idx] *= me.powf(law.nu_a);
                if let Some(ref mut ap) = a_perp_vec {
                    ap[idx] *= me.powf(law.nu_a);
                }
                if let Some(ref mut k1) = ku1_vec {
                    k1[idx] *= me.powf(law.nu_k);
                }
                if let Some(ref mut k2) = ku2_vec {
                    k2[idx] *= me.powf(law.nu_k);
                }
                if let Some(ref mut dv) = dind_vec {
                    dv[idx] *= me.powf(law.nu_d);
                }
            }
            ms_field_opt = Some(ms_vec);
            aex_field_opt = Some(a_vec);
            if let Some(ap) = a_perp_vec {
                exchange_stiffness_perp = Some(ap[0]);
                a_perp_field_opt = Some(ap);
            }
            if let Some(k1) = ku1_vec {
                scaled_ku1_scalar = Some(k1[0]);
                ku1_field_opt = Some(k1);
            }
            if let Some(k2) = ku2_vec {
                scaled_ku2_scalar = Some(k2[0]);
                ku2_field_opt = Some(k2);
            }
            if let Some(dv) = dind_vec {
                dind_cell_values_opt = Some(dv);
            }
        }
    }
    let resolved_projection_policy = if llb.is_some() {
        fullmag_ir::FdmProjectionPolicyIR::Unprojected
    } else {
        projection_policy
    };
    let vdw_exchange_active = exchange_stiffness_perp.is_some() || a_perp_field_opt.is_some();
    // The free-face bulk curl and exchange use the same missing bonds
    // (physics note 0710, FDM free faces). Check the resolved material and mask.
    if has_bulk_dmi && has_open_magnetic_boundary {
        let uniform_exchange = enable_exchange
            && material.exchange_stiffness.is_finite()
            && material.exchange_stiffness > 0.0
            && aex_field_opt.is_none()
            && exchange_face_x_plus.is_none()
            && !vdw_exchange_active;
        let full_grid = !allow_zero_ms
            && active_mask
                .as_ref()
                .is_none_or(|mask| mask.iter().all(|&active| active))
            && boundary_correction.is_none_or(|mode| mode == "none");
        if !uniform_exchange
            || !full_grid
            || problem.backend_policy.execution_precision != ExecutionPrecision::Double
        {
            return Err(PlanError {
                reasons: vec![
                    "BulkDmi with free faces requires double precision, positive uniform isotropic Exchange and a fully magnetic single grid without subcell correction"
                        .to_string(),
                ],
            });
        }
    }
    if (vdw_exchange_active || allow_zero_ms || dind_cell_values_opt.is_some())
        && problem.backend_policy.execution_precision != ExecutionPrecision::Double
    {
        return Err(PlanError {
            reasons: vec![
                "fdm_vdw_thermo_dind_requires_fp64: spatial Dind, vdW anisotropic exchange (A_perp), and paramagnetic zero-Ms masking require execution_precision='double'"
                    .to_string(),
            ],
        });
    }
    let exchange_normal_field = if vdw_exchange_active {
        anisotropy_axis_field_opt.clone()
    } else {
        None
    };
    let vdw_exchange_monotonicity = if vdw_exchange_active {
        let a_par_diag = aex_field_opt
            .as_deref()
            .map(|v| v.to_vec())
            .unwrap_or_else(|| vec![material.exchange_stiffness; n_cells]);
        let a_perp_diag = a_perp_field_opt
            .as_deref()
            .map(|v| v.to_vec())
            .unwrap_or_else(|| {
                vec![
                    exchange_stiffness_perp.unwrap_or(material.exchange_stiffness);
                    n_cells
                ]
            });
        let normals_diag = exchange_normal_field
            .as_deref()
            .map(|v| v.to_vec())
            .unwrap_or_else(|| vec![resolved_anisotropy_axis.unwrap_or(base_axis); n_cells]);
        Some(crate::material::compute_fdm_vdw_monotonicity(
            &a_par_diag,
            &a_perp_diag,
            &normals_diag,
            cell_size,
            active_mask.as_deref(),
        ))
    } else {
        None
    };

    let mut resolved_ms_for_transport = ms_field_opt
        .clone()
        .unwrap_or_else(|| vec![material.saturation_magnetisation; n_cells]);
    if let Some(magnetic_mask) = active_mask.as_deref() {
        for (ms, magnetic) in resolved_ms_for_transport.iter_mut().zip(magnetic_mask) {
            if !magnetic {
                *ms = 0.0;
            }
        }
    }
    let spin_transport_context = crate::spin_transport::FdmSpinTransportResolutionContext {
        owner_names: &owner_names,
        object_masks_by_id: (!transport_object_masks.is_empty()).then_some(&transport_object_masks),
        region_masks_by_ref: (!transport_region_masks.is_empty())
            .then_some(&transport_region_masks),
        grid_cells,
        origin_m: native_origin,
        cell_size_m: cell_size,
        active_mask: active_mask.as_deref(),
        region_mask: &region_mask,
        region_index_by_id: &region_index_by_id,
        initial_magnetization: &initial_magnetization,
        saturation_magnetization_apm: &resolved_ms_for_transport,
        gamma0_m_per_a_s: gyromagnetic_ratio,
    };
    let spin_transport_plans = crate::spin_transport::resolve_spin_transport_with_active_graph(
        problem,
        resolved_backend,
        &spin_transport_context,
        &active_transport_graph,
    )?;
    if spin_torque.slonczewski_time_expression.is_some() && !spin_transport_plans.is_empty() {
        return Err(PlanError {
            reasons: vec![
                "Slonczewski time_expression does not support coupled spin/charge transport".into(),
            ],
        });
    }
    let fdm_gpu_charge_transports = resolve_fdm_gpu_charge_transports_with_active_graph(
        problem,
        resolved_backend,
        &spin_transport_context,
        &active_transport_graph,
    )?;
    if spin_torque.slonczewski_time_expression.is_some()
        && !fdm_gpu_charge_transports.is_empty()
    {
        return Err(PlanError {
            reasons: vec![
                "Slonczewski time_expression does not support coupled spin/charge transport".into(),
            ],
        });
    }

    let mechanics_lowering = crate::mechanics::lower_fdm_mechanics(
        problem,
        native_origin,
        grid_cells,
        cell_size,
        fixed_timestep,
        false,
    )?;
    let magnet_delta_kc1 = magnet
        .object_id
        .as_deref()
        .and_then(|oid| mechanics_lowering.delta_kc1_by_object.get(oid).copied())
        .or_else(|| {
            mechanics_lowering
                .delta_kc1_by_object
                .get(magnet.name.as_str())
                .copied()
        })
        .or_else(|| {
            mechanics_lowering
                .delta_kc1_by_object
                .get(geometry_name)
                .copied()
        })
        .unwrap_or(0.0);
    let resolved_cubic_kc1 = if magnet_delta_kc1 != 0.0 {
        Some(material.cubic_anisotropy_kc1.unwrap_or(0.0) + magnet_delta_kc1)
    } else {
        material.cubic_anisotropy_kc1
    };
    let propagated_cubic_axes = magnet
        .object_id
        .as_deref()
        .and_then(|oid| mechanics_lowering.cubic_axes_by_object.get(oid).copied())
        .or_else(|| {
            mechanics_lowering
                .cubic_axes_by_object
                .get(magnet.name.as_str())
                .copied()
        })
        .or_else(|| {
            mechanics_lowering
                .cubic_axes_by_object
                .get(geometry_name)
                .copied()
        });
    let resolved_cubic_axis1 = material
        .cubic_anisotropy_axis1
        .or_else(|| propagated_cubic_axes.map(|axes| axes[0]));
    let resolved_cubic_axis2 = material
        .cubic_anisotropy_axis2
        .or_else(|| propagated_cubic_axes.map(|axes| axes[1]));

    let mut fdm_plan = FdmPlanIR {
        origin_m: native_origin,
        grid: GridDimensions { cells: grid_cells },
        cell_size,
        grid_certificate: Some(grid_certificate),
        region_mask,
        active_mask: active_mask.clone(),
        frozen_spins,
        spin_transport_plans,
        fdm_gpu_charge_transports,
        initial_magnetization,
        material: FdmMaterialIR {
            name: material.name.clone(),
            saturation_magnetisation: material.saturation_magnetisation,
            exchange_stiffness: material.exchange_stiffness,
            exchange_stiffness_perp,
            damping: material.damping,
            ms_field: ms_field_opt,
            a_field: aex_field_opt,
            a_perp_field: a_perp_field_opt,
            alpha_field: alpha_field_opt,
            ku1_field: ku1_field_opt,
            ku2_field: ku2_field_opt,
            anisotropy_axis_field: anisotropy_axis_field_opt,
            exchange_normal_field,
            dmi_vector_field: None,
            curie_temperature,
            curie_temperature_field: tc_field_opt,
            exchange_face_x_plus,
            exchange_face_y_plus,
            exchange_face_z_plus,
            uniaxial_anisotropy_ku1: scaled_ku1_scalar,
            uniaxial_anisotropy_ku2: scaled_ku2_scalar,
            anisotropy_axis: resolved_anisotropy_axis,
            cubic_anisotropy_kc1: resolved_cubic_kc1,
            cubic_anisotropy_kc2: material.cubic_anisotropy_kc2,
            cubic_anisotropy_kc3: material.cubic_anisotropy_kc3,
            cubic_anisotropy_axis1: resolved_cubic_axis1,
            cubic_anisotropy_axis2: resolved_cubic_axis2,
        },
        enable_exchange,
        enable_demag,
        fft,
        external_field,
        static_external_field_xyz,
        antenna_zeeman_masks,
        field_drives: active_field_drives,
        regional_field_drive_bases,
        mask_field_term_bases,
        solved_antenna_drive_bases: Vec::new(),
        time_stage,
        inter_region_exchange,
        region_owner: Vec::new(),
        gyromagnetic_ratio,
        precision: problem.backend_policy.execution_precision,
        precision_policy: resolve_precision_policy(problem)?,
        exchange_bc: ExchangeBoundaryCondition::Neumann,
        periodicity: problem.pbc.clone(),
        resolved_periodic_images,
        integrator,
        projection_policy: Some(resolved_projection_policy),
        fixed_timestep,
        adaptive_timestep,
        field_refresh,
        relaxation,
        boundary_correction: problem
            .backend_policy
            .discretization_hints
            .as_ref()
            .and_then(|h| h.fdm.as_ref())
            .and_then(|fdm| fdm.boundary_correction.clone()),
        boundary_phi_floor: problem
            .backend_policy
            .discretization_hints
            .as_ref()
            .and_then(|h| h.fdm.as_ref())
            .and_then(|fdm| fdm.boundary_phi_floor),
        boundary_delta_min: problem
            .backend_policy
            .discretization_hints
            .as_ref()
            .and_then(|h| h.fdm.as_ref())
            .and_then(|fdm| fdm.boundary_delta_min),
        boundary_geometry: None,
        current_density: spin_torque.current_density,
        stt_degree: spin_torque.stt_degree,
        stt_beta: spin_torque.stt_beta,
        zhang_li_formula_version: spin_torque.zhang_li_formula_version.clone(),
        zhang_li_operator_version: spin_torque.zhang_li_operator_version.clone(),
        zhang_li_target: spin_torque.zhang_li_target.clone(),
        zhang_li_lande_g: spin_torque.zhang_li_lande_g,
        stt_spin_polarization: spin_torque.stt_spin_polarization,
        stt_lambda: spin_torque.stt_lambda,
        stt_epsilon_prime: spin_torque.stt_epsilon_prime,
        stt_thickness: spin_torque.stt_thickness,
        stt_fixed_layer_position: spin_torque.stt_fixed_layer_position.clone(),
        slonczewski_formula_version: spin_torque.slonczewski_formula_version.clone(),
        slonczewski_stack_normal: spin_torque.slonczewski_stack_normal,
        slonczewski_target: spin_torque.slonczewski_target.clone(),
        slonczewski_active_mask,
        slonczewski_time_expression: spin_torque.slonczewski_time_expression.clone(),
        has_oersted_cylinder: false,
        oersted_current: None,
        oersted_radius: None,
        oersted_center: None,
        oersted_axis: None,
        oersted_field_xyz: None,
        oersted_time_dep_kind: 0,
        oersted_time_dep_freq: 0.0,
        oersted_time_dep_phase: 0.0,
        oersted_time_dep_offset: 0.0,
        oersted_time_dep_t_on: 0.0,
        oersted_time_dep_t_off: 0.0,
        oersted_realization: None,
        temperature: thermal_temperature,
        thermal_seed_config,
        interfacial_dmi: None,
        dmi_interface_normal: None,
        rotated_interfacial_dmi: None,
        bulk_dmi: None,
        dind_field: None,
        dbulk_field: None,
        mel_b1: mechanics_lowering.legacy_mel_b1,
        mel_b2: mechanics_lowering.legacy_mel_b2,
        mel_uniform_strain: mechanics_lowering.legacy_mel_uniform_strain,
        elastodynamics: mechanics_lowering.elastodynamics,
        voronoi_realizations,
        allow_zero_ms,
        llb,
        vdw_exchange_monotonicity,
        sot_current_density: sot.current_density,
        sot_xi_dl: sot.xi_dl,
        sot_xi_fl: sot.xi_fl,
        sot_sigma: sot.sigma,
        sot_thickness: sot.thickness,
        sot_formula_version: sot.formula_version.map(str::to_string),
        sot_target: sot.target,
        sot_active_mask,
        sot_envelope: sot.envelope,
        sot_drive: sot.drive,
    };
    let grid = MembraneSpinGrid { single_grid: true, dims: fdm_plan.grid.cells, origin: fdm_plan.origin_m,
        pitch: fdm_plan.cell_size, active: fdm_plan.active_mask.as_deref(),
        ms: fdm_plan.material.saturation_magnetisation, ms_field: fdm_plan.material.ms_field.as_deref() };
    validate_membrane_plan(&mut fdm_plan.elastodynamics, [grid],
        fdm_plan.frozen_spins.as_ref().map(|f| f.frozen_mask.as_slice()),
        std::array::from_fn(|a| fdm_plan.periodicity.as_ref().is_some_and(|p| p.is_periodic(a))))?;

    let mut requested_dmi_normal: Option<[f64; 3]> = None;
    let mut requested_dmi_normal_field: Option<&fullmag_ir::MaterialParameterFieldIR> = None;
    for (term_index, term) in problem.energy_terms.iter().enumerate() {
        if let Some(oersted) = resolve_fdm_oersted_term(
            problem,
            term_index,
            term,
            &current_transports,
            grid_cells,
            cell_size,
            active_mask.as_deref(),
        )? {
            match oersted {
                ResolvedOerstedTerm::Cylinder(oersted) => {
                    fdm_plan.has_oersted_cylinder = true;
                    fdm_plan.oersted_current = Some(oersted.current);
                    fdm_plan.oersted_radius = Some(oersted.radius);
                    fdm_plan.oersted_center = Some(oersted.center);
                    fdm_plan.oersted_axis = Some(oersted.axis);
                    fdm_plan.oersted_realization =
                        Some(fullmag_ir::OerstedRealization::InfiniteCylinder);
                    if let Some(td) = &oersted.time_dependence {
                        fdm_plan.has_oersted_cylinder = true;
                        match td {
                            TimeDependenceIR::Constant => {
                                fdm_plan.oersted_time_dep_kind = 0;
                            }
                            TimeDependenceIR::Sinusoidal {
                                frequency_hz,
                                phase_rad,
                                offset,
                            } => {
                                fdm_plan.oersted_time_dep_kind = 1;
                                fdm_plan.oersted_time_dep_freq = *frequency_hz;
                                fdm_plan.oersted_time_dep_phase = *phase_rad;
                                fdm_plan.oersted_time_dep_offset = *offset;
                            }
                            TimeDependenceIR::Pulse { t_on, t_off } => {
                                fdm_plan.oersted_time_dep_kind = 2;
                                fdm_plan.oersted_time_dep_t_on = *t_on;
                                fdm_plan.oersted_time_dep_t_off = *t_off;
                            }
                            TimeDependenceIR::PiecewiseLinear { .. }
                            | TimeDependenceIR::SincPulse { .. } => {
                                return Err(PlanError {
                                    reasons: vec![
                                        "Oersted time dependence supports only 'Constant', 'Sinusoidal', or 'Pulse' on the FDM backend; use prescribed_zeeman_mask antenna sources for sinc-pulse spin-wave drives"
                                            .to_string(),
                                    ],
                                });
                            }
                        }
                    }
                }
                ResolvedOerstedTerm::Field(field) => {
                    fdm_plan.oersted_field_xyz = Some(
                        field
                            .field_xyz
                            .chunks_exact(3)
                            .map(|chunk| [chunk[0], chunk[1], chunk[2]])
                            .collect(),
                    );
                    fdm_plan.oersted_realization =
                        Some(fullmag_ir::OerstedRealization::BiotSavartMidpoint);
                }
                ResolvedOerstedTerm::SolvedCurrent { .. } => {
                    // FDM transport owns the stage-consistent current solve;
                    // its workflow derives H_oe from the same charge field.
                    fdm_plan.oersted_realization =
                        Some(fullmag_ir::OerstedRealization::BiotSavartMidpoint);
                }
            }
            continue;
        }

        match term {
            EnergyTermIR::InterfacialDmi {
                d,
                interface_normal,
                interface_normal_field,
            } => {
                fdm_plan.interfacial_dmi = Some(*d);
                if let Some(normal) = interface_normal {
                    requested_dmi_normal = Some(*normal);
                }
                if let Some(field) = interface_normal_field {
                    requested_dmi_normal_field = Some(field);
                }
            }
            EnergyTermIR::BulkDmi { d } => {
                fdm_plan.bulk_dmi = Some(*d);
            }
            EnergyTermIR::RotatedInterfacialDmi { d, object_ids } => {
                fdm_plan.rotated_interfacial_dmi = Some(object_rotated_dmi(*d, object_ids.as_deref(), magnet));
            }
            _ => {}
        }
    }

    // Explicit energy terms have already populated these fields and win over
    // material-owned scalars, including explicit zero coefficients.
    if fdm_plan.interfacial_dmi.is_none() {
        fdm_plan.interfacial_dmi = material_interfacial_dmi;
    }
    if fdm_plan.bulk_dmi.is_none() {
        fdm_plan.bulk_dmi = material_bulk_dmi;
    }

    // Resolve uniform or spatially varying curvilinear interfacial DMI vector field.
    let has_dmi_normal_assignment = problem.material_parameter_fields.iter().any(|assignment| {
        owner_names.contains(&assignment.owner_object.as_str())
            && assignment.parameter == fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal
    }) || problem.object_regions.iter().any(|region| {
        region.enabled
            && owner_names.contains(&region.owner_object.as_str())
            && region.material_overrides.iter().any(|ov| {
                ov.parameter == fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal
            })
    });
    if let Some(ref dind_vals) = dind_cell_values_opt {
        if fdm_plan.interfacial_dmi.is_none() {
            fdm_plan.interfacial_dmi = Some(dind_vals[0]);
        }
    }
    if let Some(d_val) = fdm_plan.interfacial_dmi {
        let base_dmi_normal = match requested_dmi_normal {
            Some(raw) => crate::surface_normal::normalize_nondegenerate_normal(
                raw,
                1.0,
                "InterfacialDmi.interface_normal",
            )
            .map_err(|e| PlanError { reasons: vec![e] })?,
            None => [0.0, 0.0, 1.0],
        };
        fdm_plan.dmi_interface_normal = Some(base_dmi_normal);
        let needs_vector_field = requested_dmi_normal_field.is_some()
            || has_dmi_normal_assignment
            || dind_cell_values_opt.is_some();
        if needs_vector_field {
            let normals = if let Some(field) = requested_dmi_normal_field {
                crate::material::resolve_single_vector_field_for_owners(
                    problem,
                    &owner_names,
                    fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal,
                    field,
                    &point_coords,
                    top_level_translation,
                    normal_context,
                )
                .map_err(|e| PlanError { reasons: vec![e] })?
            } else if has_dmi_normal_assignment {
                crate::material::resolve_spatial_vector_parameter_for_owners_with_context(
                    problem,
                    &owner_names,
                    fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal,
                    base_dmi_normal,
                    &point_coords,
                    material_sampling,
                    top_level_translation,
                    &std::collections::BTreeSet::new(),
                    normal_context,
                )
                .map_err(|e| PlanError { reasons: vec![e] })?
            } else {
                vec![base_dmi_normal; n_cells]
            };
            let d_field = normals
                .iter()
                .enumerate()
                .map(|(idx, n)| {
                    if fdm_plan
                        .active_mask
                        .as_deref()
                        .is_some_and(|mask| !mask[idx])
                    {
                        [0.0, 0.0, 0.0]
                    } else {
                        let d_local = dind_cell_values_opt
                            .as_ref()
                            .map_or(d_val, |vals| vals[idx]);
                        [d_local * n[0], d_local * n[1], d_local * n[2]]
                    }
                })
                .collect::<Vec<_>>();
            fdm_plan.material.dmi_vector_field = Some(d_field);
            if vdw_exchange_active && fdm_plan.material.exchange_normal_field.is_none() {
                fdm_plan.material.exchange_normal_field = Some(normals);
                let a_par_diag = fdm_plan
                    .material
                    .a_field
                    .as_deref()
                    .map(|v| v.to_vec())
                    .unwrap_or_else(|| vec![fdm_plan.material.exchange_stiffness; n_cells]);
                let a_perp_diag = fdm_plan
                    .material
                    .a_perp_field
                    .as_deref()
                    .map(|v| v.to_vec())
                    .unwrap_or_else(|| {
                        vec![
                            fdm_plan
                                .material
                                .exchange_stiffness_perp
                                .unwrap_or(fdm_plan.material.exchange_stiffness);
                            n_cells
                        ]
                    });
                fdm_plan.vdw_exchange_monotonicity = Some(
                    crate::material::compute_fdm_vdw_monotonicity(
                        &a_par_diag,
                        &a_perp_diag,
                        fdm_plan
                            .material
                            .exchange_normal_field
                            .as_deref()
                            .expect("just populated"),
                        cell_size,
                        fdm_plan.active_mask.as_deref(),
                    ),
                );
            }
        }
    }

    if fdm_plan.boundary_correction.is_some()
        && fdm_plan.boundary_correction.as_deref() != Some("none")
    {
        let compute_delta = fdm_plan.boundary_correction.as_deref() == Some("full");
        let local_sdf: Option<Box<dyn Fn(f64, f64, f64) -> f64>> =
            crate::surface_normal::build_curved_sdf_for_shape(&shape);

        if let Some(local_sdf) = local_sdf {
            let origin = native_origin;
            let sdf = move |x: f64, y: f64, z: f64| {
                local_sdf(x + origin[0], y + origin[1], z + origin[2])
            };
            let periodic_flags = [
                problem.pbc.as_ref().is_some_and(|p| p.is_periodic(0)),
                problem.pbc.as_ref().is_some_and(|p| p.is_periodic(1)),
                problem.pbc.as_ref().is_some_and(|p| p.is_periodic(2)),
            ];
            let mut bg = crate::boundary_geometry::compute_boundary_geometry_periodic(
                &sdf,
                grid_cells[0],
                grid_cells[1],
                grid_cells[2],
                cell_size[0],
                cell_size[1],
                cell_size[2],
                compute_delta,
                periodic_flags,
            );
            // Enforce vacuum isolation against active_mask as well so active
            // boundary spins never couple to masked-out vacuum cells, while
            // preserving periodic seam coupling along periodic PBC axes.
            if let Some(mask) = fdm_plan.active_mask.as_deref() {
                let nx_u = grid_cells[0] as usize;
                let ny_u = grid_cells[1] as usize;
                let nz_u = grid_cells[2] as usize;
                let cell_idx_3d = |x: usize, y: usize, z: usize| x + nx_u * (y + ny_u * z);
                for iz in 0..nz_u {
                    for iy in 0..ny_u {
                        for ix in 0..nx_u {
                            let idx = cell_idx_3d(ix, iy, iz);
                            if !mask[idx] {
                                bg.face_link_xp[idx] = 0.0;
                                bg.face_link_xm[idx] = 0.0;
                                bg.face_link_yp[idx] = 0.0;
                                bg.face_link_ym[idx] = 0.0;
                                bg.face_link_zp[idx] = 0.0;
                                bg.face_link_zm[idx] = 0.0;
                                continue;
                            }
                            let xm_ok = if ix > 0 {
                                mask[cell_idx_3d(ix - 1, iy, iz)]
                            } else if periodic_flags[0] {
                                mask[cell_idx_3d(nx_u - 1, iy, iz)]
                            } else {
                                false
                            };
                            if !xm_ok {
                                bg.face_link_xm[idx] = 0.0;
                            }
                            let xp_ok = if ix + 1 < nx_u {
                                mask[cell_idx_3d(ix + 1, iy, iz)]
                            } else if periodic_flags[0] {
                                mask[cell_idx_3d(0, iy, iz)]
                            } else {
                                false
                            };
                            if !xp_ok {
                                bg.face_link_xp[idx] = 0.0;
                            }
                            let ym_ok = if iy > 0 {
                                mask[cell_idx_3d(ix, iy - 1, iz)]
                            } else if periodic_flags[1] {
                                mask[cell_idx_3d(ix, ny_u - 1, iz)]
                            } else {
                                false
                            };
                            if !ym_ok {
                                bg.face_link_ym[idx] = 0.0;
                            }
                            let yp_ok = if iy + 1 < ny_u {
                                mask[cell_idx_3d(ix, iy + 1, iz)]
                            } else if periodic_flags[1] {
                                mask[cell_idx_3d(ix, 0, iz)]
                            } else {
                                false
                            };
                            if !yp_ok {
                                bg.face_link_yp[idx] = 0.0;
                            }
                            let zm_ok = if iz > 0 {
                                mask[cell_idx_3d(ix, iy, iz - 1)]
                            } else if periodic_flags[2] {
                                mask[cell_idx_3d(ix, iy, nz_u - 1)]
                            } else {
                                false
                            };
                            if !zm_ok {
                                bg.face_link_zm[idx] = 0.0;
                            }
                            let zp_ok = if iz + 1 < nz_u {
                                mask[cell_idx_3d(ix, iy, iz + 1)]
                            } else if periodic_flags[2] {
                                mask[cell_idx_3d(ix, iy, 0)]
                            } else {
                                false
                            };
                            if !zp_ok {
                                bg.face_link_zp[idx] = 0.0;
                            }
                        }
                    }
                }
            }
            fdm_plan.boundary_geometry = Some(bg);
        } else {
            return Err(PlanError {
                reasons: vec![format!(
                    "boundary_correction='{}' requires a supported SDF, but geometry shape {:?} \
                     does not have a supported SDF; supported shapes are Cylinder, Sphere, Ellipsoid, \
                     Cone, Torus, SinWaveguide, ArchWaveguide, WrinkleShell, and CSG combinations thereof",
                    fdm_plan.boundary_correction.as_deref().unwrap_or("?"),
                    shape,
                )],
            });
        }
    }

    if runtime_requests_cuda(problem) {
        if let Some(reason) = fdm_plan.cuda_heterogeneous_material_error() {
            return Err(PlanError {
                reasons: vec![reason],
            });
        }
    }

    let study_note = if let Some(control) = fdm_plan.relaxation.as_ref() {
        format!(
            "study: relaxation algorithm={} torque_tolerance={} energy_tolerance={} max_steps={}",
            control.algorithm.as_str(),
            control
                .stop
                .torque_tolerance_apm
                .map(|value| format!("{value:.6e}"))
                .unwrap_or_else(|| "none".to_string()),
            control
                .stop
                .energy_tolerance_j
                .map(|value| format!("{value:.6e}"))
                .unwrap_or_else(|| "none".to_string()),
            control
                .stop
                .max_steps
                .map(|value| value.to_string())
                .unwrap_or_else(|| "none".to_string())
        )
    } else {
        "study: time_evolution".to_string()
    };

    Ok(ExecutionPlanIR {
        common: CommonPlanMeta {
            ir_version: IR_VERSION.to_string(),
            requested_backend: problem.backend_policy.requested_backend,
            resolved_backend,
            execution_mode: problem.validation_profile.execution_mode,
            material_field_plans,
        },
        backend_plan: BackendPlanIR::Fdm(fdm_plan),
        output_plan: OutputPlanIR {
            outputs: crate::sampling::runtime_outputs(problem),
        },
        provenance: ProvenancePlanIR {
            notes: vec![
                "Phase 1 reference FDM planner".to_string(),
                geometry_label,
                format!(
                    "realized grid size: [{:.6e}, {:.6e}, {:.6e}] m",
                    realized_size[0], realized_size[1], realized_size[2]
                ),
                format!(
                    "active terms: exchange={}, demag={}, zeeman={}",
                    enable_exchange,
                    enable_demag,
                    external_field.is_some()
                ),
                study_note,
            ],
            integrator_resolution: requested_integrator.map(|requested_integrator| {
                fullmag_ir::IntegratorResolutionProvenanceIR {
                    requested_integrator: Some(requested_integrator),
                    resolved_integrator: integrator,
                }
            }),
            ..Default::default()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(index: usize) -> fullmag_ir::ObjectRegionIR {
        fullmag_ir::ObjectRegionIR {
            region_id: format!("strip:r{index}"),
            owner_object: "strip".to_string(),
            name: format!("r{index}"),
            shape: fullmag_ir::RegionShapeIR::Box {
                size: [1.0e-6; 3],
                center: [0.0; 3],
            },
            frame: fullmag_ir::RegionFrameIR::Object,
            enabled: true,
            priority: index as i32,
            mesh_policy: None,
            material_overrides: Vec::new(),
            texture_override: None,
            realization_policy: fullmag_ir::RegionRealizationPolicyIR::Inherit,
            material_transition: None,
        }
    }

    #[test]
    fn fdm_region_mask_accepts_1000_regions() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.object_regions = (0..1000).map(region).collect();
        let mut errors = Vec::new();
        let active_mask = vec![true];
        let (mask, ids) = materialize_object_region_mask(
            &problem,
            &["strip"],
            [1, 1, 1],
            [1.0e-9; 3],
            [0.0; 3],
            [0.0; 3],
            Some(&active_mask),
            &mut errors,
        );
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(ids.len(), 1000);
        assert_eq!(mask, vec![1000]);
    }

    #[test]
    fn fdm_object_region_uses_inverse_owner_translation_for_membership() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        let mut translated_region = region(0);
        translated_region.shape = fullmag_ir::RegionShapeIR::Box {
            size: [2.0e-6; 3],
            center: [0.0; 3],
        };
        problem.object_regions = vec![translated_region];
        let mut errors = Vec::new();
        let active_mask = vec![true];
        let (mask, _) = materialize_object_region_mask(
            &problem,
            &["strip"],
            [1, 1, 1],
            [1.0e-6; 3],
            [1.0e-6; 3],
            [1.0e-6; 3],
            Some(&active_mask),
            &mut errors,
        );
        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(
            mask,
            vec![1],
            "translated owner must be sampled in object coordinates"
        );
    }

    #[test]
    fn fdm_region_textures_are_owner_scoped_and_independent() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        let mut left = region(0);
        left.region_id = "strip:left".to_string();
        left.owner_object = "strip".to_string();
        left.priority = 1;
        left.texture_override = Some(fullmag_ir::RegionTextureOverrideIR {
            initial_magnetization: InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            },
        });
        let mut right = region(1);
        right.region_id = "strip:right".to_string();
        right.owner_object = "strip".to_string();
        right.priority = 2;
        right.texture_override = Some(fullmag_ir::RegionTextureOverrideIR {
            initial_magnetization: InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            },
        });
        let mut foreign = region(2);
        foreign.region_id = "other:foreign".to_string();
        foreign.owner_object = "other".to_string();
        foreign.texture_override = Some(fullmag_ir::RegionTextureOverrideIR {
            initial_magnetization: InitialMagnetizationIR::Uniform {
                value: [0.0, 0.0, -1.0],
            },
        });
        problem.object_regions = vec![left, right, foreign];

        let region_index_by_id = BTreeMap::from([
            ("strip:left".to_string(), 1),
            ("strip:right".to_string(), 2),
        ]);
        let region_mask = vec![1, 2, 0];
        let mut initial = vec![[0.0, 0.0, 1.0]; 3];
        let mut errors = Vec::new();
        apply_region_texture_overrides(
            &problem,
            &["strip"],
            &region_index_by_id,
            &region_mask,
            [3, 1, 1],
            [1.0; 3],
            [-1.5, -0.5, -0.5],
            [0.0; 3],
            None,
            &mut initial,
            &mut errors,
        );

        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert_eq!(initial[0], [1.0, 0.0, 0.0]);
        assert_eq!(initial[1], [0.0, 1.0, 0.0]);
        assert_eq!(initial[2], [0.0, 0.0, 1.0]);
    }

    #[test]
    fn fdm_translated_region_texture_is_clipped_to_the_winning_region() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        let mut clipped = region(0);
        clipped.region_id = "strip:clipped".to_string();
        clipped.owner_object = "strip".to_string();
        clipped.texture_override = Some(fullmag_ir::RegionTextureOverrideIR {
            initial_magnetization: InitialMagnetizationIR::PresetTexture {
                preset_kind: "vortex".to_string(),
                preset_params: BTreeMap::from([
                    ("core_radius".to_string(), serde_json::json!(0.25)),
                    ("core_polarity".to_string(), serde_json::json!(1)),
                    ("circulation".to_string(), serde_json::json!(1)),
                    ("plane".to_string(), serde_json::json!("xy")),
                ]),
                mapping: fullmag_ir::TextureMappingIR::default(),
                texture_transform: fullmag_ir::TextureTransform3DIR {
                    translation: [1.0, 0.0, 0.0],
                    ..fullmag_ir::TextureTransform3DIR::default()
                },
                preset_version: 2,
            },
        });
        problem.object_regions = vec![clipped];

        let region_index_by_id = BTreeMap::from([("strip:clipped".to_string(), 1)]);
        let region_mask = vec![1, 0, 0];
        let mut initial = vec![[1.0, 0.0, 0.0]; 3];
        let mut errors = Vec::new();
        apply_region_texture_overrides(
            &problem,
            &["strip"],
            &region_index_by_id,
            &region_mask,
            [3, 1, 1],
            [1.0; 3],
            [0.5, -0.5, -0.5],
            [0.0; 3],
            None,
            &mut initial,
            &mut errors,
        );

        assert!(errors.is_empty(), "unexpected errors: {errors:?}");
        assert!((initial[0][2] - 1.0).abs() < 1.0e-12);
        assert_eq!(initial[1], [1.0, 0.0, 0.0]);
        assert_eq!(initial[2], [1.0, 0.0, 0.0]);
    }

    #[test]
    fn prescribed_sot_region_target_materializes_cell_mask() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.object_regions = vec![region(0)];
        let target = fullmag_ir::RegionRefIR {
            object_id: "strip".to_string(),
            region_id: Some("strip:r0".to_string()),
        };
        let active_mask = vec![true, true, false];
        let region_mask = vec![1, 0, 0];
        let region_ids = BTreeMap::from([("strip:r0".to_string(), 1)]);

        let mask = materialize_prescribed_sot_target_mask(
            &problem,
            &target,
            &["strip"],
            &region_mask,
            &region_ids,
            Some(&active_mask),
        )
        .expect("valid region target must materialize");

        assert_eq!(mask, vec![true, false, false]);
    }
}

fn reject_fdm_spatial_material_fields(problem: &ProblemIR, lane: &str, errors: &mut Vec<String>) {
    let mut seen_materials = BTreeSet::new();
    for magnet in &problem.magnets {
        let Some(material) = problem
            .materials
            .iter()
            .find(|material| material.name == magnet.material)
        else {
            continue;
        };
        if !seen_materials.insert(material.name.as_str()) {
            continue;
        }
        let fields = fdm_spatial_material_field_names(
            material,
            problem.backend_policy.execution_precision == ExecutionPrecision::Double && lane == "FDM",
        );
        if fields.is_empty() {
            continue;
        }
        errors.push(format!(
            "per-cell material fields ({}) on material '{}' are not executable in the current {lane} path; FDM planning currently carries uniform material constants only",
            fields.join(", "),
            material.name
        ));
    }
}

fn fdm_spatial_material_field_names(
    material: &fullmag_ir::MaterialIR,
    allow_fp64_dind_field: bool,
) -> Vec<&'static str> {
    let mut fields = Vec::new();
    if material.kc1_field.is_some() {
        fields.push("kc1_field");
    }
    if material.kc2_field.is_some() {
        fields.push("kc2_field");
    }
    if material.kc3_field.is_some() {
        fields.push("kc3_field");
    }
    if material.dind_field.is_some() && !allow_fp64_dind_field {
        fields.push("dind_field");
    }
    if material.dbulk_field.is_some() {
        fields.push("dbulk_field");
    }
    fields
}

fn fdm_supports_interfacial_dmi_normal(normal: [f64; 3]) -> bool {
    let norm_sq = normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2];
    if !norm_sq.is_finite() || norm_sq <= 1e-30 {
        return false;
    }
    let inv_norm = norm_sq.sqrt().recip();
    normal[0].abs() * inv_norm <= 1e-12
        && normal[1].abs() * inv_norm <= 1e-12
        && (normal[2] * inv_norm - 1.0).abs() <= 1e-12
}

pub const FDM_CUDA_MULTILAYER_TWO_D_STACK_UNQUALIFIED: &str =
    "fdm_cuda_multilayer_two_d_stack_unqualified";
pub const FDM_CUDA_MULTILAYER_PUSH_PULL_UNQUALIFIED: &str =
    "fdm_cuda_multilayer_push_pull_unqualified";
pub const FDM_CUDA_MULTILAYER_HETEROGENEOUS_NATIVE_HZ_UNQUALIFIED: &str =
    "fdm_cuda_multilayer_heterogeneous_native_hz_unqualified";
pub const FDM_CUDA_MULTILAYER_XY_OFFSET_UNQUALIFIED: &str =
    "fdm_cuda_multilayer_xy_offset_unqualified";
pub const FDM_CUDA_MULTILAYER_MATERIAL_FIELD_UNQUALIFIED: &str =
    "fdm_cuda_multilayer_material_field_unqualified";

/// Present cellwise material field names on one multilayer layer plan.
pub fn fdm_layer_spatial_material_field_names(layer: &FdmLayerPlanIR) -> Vec<&'static str> {
    [
        ("ms_field", layer.material.ms_field.is_some()),
        ("a_field", layer.material.a_field.is_some()),
        ("alpha_field", layer.material.alpha_field.is_some()),
        ("ku1_field", layer.material.ku1_field.is_some()),
        ("ku2_field", layer.material.ku2_field.is_some()),
        (
            "anisotropy_axis_field",
            layer.material.anisotropy_axis_field.is_some(),
        ),
        ("dmi_vector_field", layer.material.dmi_vector_field.is_some()),
        (
            "exchange_face_x_plus",
            layer.material.exchange_face_x_plus.is_some(),
        ),
        (
            "exchange_face_y_plus",
            layer.material.exchange_face_y_plus.is_some(),
        ),
        (
            "exchange_face_z_plus",
            layer.material.exchange_face_z_plus.is_some(),
        ),
    ]
    .into_iter()
    .filter_map(|(field, present)| present.then_some(field))
    .collect()
}

/// Whether a multilayer layer plan carries any cellwise material field.
pub fn fdm_layer_has_spatial_material_fields(layer: &FdmLayerPlanIR) -> bool {
    !fdm_layer_spatial_material_field_names(layer).is_empty()
}

/// Return fail-closed diagnostics for cellwise material payloads on FP32
/// multilayer CUDA runs. FP64 (`ExecutionPrecision::Double`) realizes these
/// spatial fields natively in M3.2b and returns no error.
pub fn fdm_multilayer_cuda_material_field_errors(
    precision: ExecutionPrecision,
    layers: &[FdmLayerPlanIR],
) -> Vec<String> {
    if precision == ExecutionPrecision::Double {
        return Vec::new();
    }
    layers
        .iter()
        .filter_map(|layer| {
            let fields = fdm_layer_spatial_material_field_names(layer);
            (!fields.is_empty()).then(|| {
                format!(
                    "{FDM_CUDA_MULTILAYER_MATERIAL_FIELD_UNQUALIFIED}: forced CUDA multilayer execution cannot consume cellwise material field(s) [{}] in single precision for layer '{}' object '{}'; use double precision or device='cpu'",
                    fields.join(", "),
                    layer.layer_id,
                    layer.object_id
                )
            })
        })
        .collect()
}

/// Whether native voxels can be embedded exactly into a centered common grid.
///
/// This is a same-cell insertion/crop, not interpolation: XY offsets are
/// integral and centered, and Z starts at the layer's own scratch origin.
/// The shifted pair kernel carries the physical displacement between layers.
/// Generic overlap/resampling remains outside this CUDA contract.
pub fn fdm_multilayer_cuda_aligned_embedding_eligible(layers: &[FdmLayerPlanIR]) -> bool {
    let Some(first) = layers.first() else { return false; };
    let common = first.convolution_grid;
    let cell = first.convolution_cell_size;
    if common.iter().any(|&n| n == 0)
        || cell.iter().any(|v| !v.is_finite() || *v <= 0.0)
    { return false; }
    layers.iter().all(|layer| {
        if layer.convolution_grid != common
            || layer.convolution_cell_size != cell
            || layer.native_cell_size != cell
            || !matches!(layer.transfer_kind.as_str(), "identity" | "push_pull")
            || layer.native_grid.iter().zip(common).any(|(&n, c)| n == 0 || n > c)
            || layer.native_origin.iter().chain(layer.convolution_origin.iter())
                .any(|v| !v.is_finite())
        { return false; }
        for axis in 0..3 {
            let difference = common[axis] - layer.native_grid[axis];
            if axis < 2 && difference % 2 != 0 { return false; }
            let offset = if axis < 2 { (difference / 2) as f64 } else { 0.0 };
            let actual = (layer.native_origin[axis] - layer.convolution_origin[axis]) / cell[axis];
            // Only accommodate arithmetic roundoff in resolved grid origins.
            // The bound is dimensionless and scales with the coordinate ULP,
            // not with an arbitrary physical geometry tolerance.
            let scale = (layer.native_origin[axis] / cell[axis]).abs()
                .max((layer.convolution_origin[axis] / cell[axis]).abs())
                .max(common[axis] as f64).max(1.0);
            if !actual.is_finite() || !scale.is_finite()
                || (actual - offset).abs() > 64.0 * f64::EPSILON * scale { return false; }
            if axis < 2 && (layer.convolution_origin[axis] - first.convolution_origin[axis]).abs()
                > 64.0 * f64::EPSILON * scale * cell[axis]
            { return false; }
            if layer.transfer_kind == "identity" &&
                (layer.native_grid[axis] != common[axis] || actual != 0.0)
            { return false; }
        }
        true
    })
}

/// Shared geometry and operator checks for FP64 multilayer PG-BB.
fn fdm_multilayer_projected_bb_geometry_error(plan: &FdmMultilayerPlanIR) -> Option<String> {
    let algorithm_ok = plan.relaxation.as_ref()
        .is_some_and(|control| control.algorithm == RelaxationAlgorithmIR::ProjectedGradientBb);
    let reference = plan.layers.first();
    let identity = !plan.layers.is_empty() && plan.layers.iter().all(|layer|
        layer.transfer_kind == "identity" && layer.native_grid == layer.convolution_grid
        && layer.native_cell_size == layer.convolution_cell_size);
    let geometry = identity || fdm_multilayer_cuda_aligned_embedding_eligible(&plan.layers);
    let common = reference.is_some_and(|first| first.convolution_grid == plan.common_cells
        && plan.layers.iter().all(|layer| layer.convolution_grid == plan.common_cells
            && layer.native_cell_size == first.native_cell_size
            && layer.convolution_cell_size == first.native_cell_size));
    let masks_ok = plan.layers.iter().all(|layer| layer.native_active_mask.as_ref()
        .is_none_or(|mask| mask.len() == layer.initial_magnetization.len()));
    let uniform_ms = plan.layers.iter().all(|layer| layer.material.ms_field.as_ref().is_none_or(|values|
        values.len() == layer.initial_magnetization.len() && values.iter().enumerate().all(|(index, value)|
            layer.native_active_mask.as_ref().is_some_and(|mask| mask.get(index).copied() == Some(false))
                || *value == layer.material.saturation_magnetisation)));
    if plan
        .tier2_spin_transport
        .as_ref()
        .and_then(|t| t.fdm_multilayer_tier2.as_ref())
        .is_some_and(|t| t.apply_torque_in_rk)
    {
        return Some(
            "mtj_relaxation_nonconservative_stt_forbidden: projected_gradient_bb relaxation forbids non-conservative Tier-2 spin-transport torque"
                .to_string(),
        );
    }
    // In a two-film IEC calculation the native engines evaluate the same
    // conservative surface gradient even when there is no demag operator.
    // Permit only a one-to-one open grid and a single resolved interface.
    let isolated_iec = !plan.enable_demag
        && identity
        && plan.layers.len() == 2
        && plan.interlayer_couplings.len() == 1
        && !plan.periodicity.as_ref().is_some_and(|p| p.has_any_periodic())
        && matches!(plan.mode.as_str(), "two_d_stack" | "three_d")
        && plan.planner_summary.resolved_mode == plan.mode;
    let coupled_3d = plan.enable_demag && plan.mode == "three_d"
        && plan.planner_summary.resolved_mode == "three_d";
    if !algorithm_ok || !(coupled_3d || isolated_iec)
        || plan.precision != fullmag_ir::ExecutionPrecision::Double
        || plan.frozen_spins.is_some() || !geometry || !common || !uniform_ms || !masks_ok
        || !fdm_multilayer_cuda_containment_reason_codes(plan.enable_demag, &plan.mode, &plan.layers).is_empty()
    {
        Some("fdm_multilayer_projected_gradient_bb_contract: PG-BB requires FP64 with three_d coupled demag or an isolated pair on identical open IEC grids, equal native/convolution cell sizes, identity or centered aligned native grids, uniform Ms within each object, and no frozen spins; no device/precision/LLG fallback".into())
    } else { None }
}

/// CPU multilayer PG-BB uses the open-boundary pair kernels.
pub fn fdm_multilayer_projected_bb_error(plan: &FdmMultilayerPlanIR) -> Option<String> {
    if plan.periodicity.as_ref().is_some_and(|policy| policy.has_any_periodic()) {
        return Some("CPU multilayer PG-BB requires open boundaries".into());
    }
    fdm_multilayer_projected_bb_geometry_error(plan)
}

fn is_multilayer_xy_periodic(policy: &fullmag_ir::FdmPeriodicityIR) -> bool {
    policy.axes == [AxisBoundary::Periodic, AxisBoundary::Periodic, AxisBoundary::Open]
        && policy.demag == FdmDemagPeriodicityIR::TruncatedImages
}

/// CUDA PG-BB also accepts exact integer-cell embeddings in an XY lattice.
pub fn fdm_multilayer_cuda_projected_bb_error(plan: &FdmMultilayerPlanIR) -> Option<String> {
    if let Some(policy) = plan.periodicity.as_ref().filter(|policy| policy.has_any_periodic()) {
        if !is_multilayer_xy_periodic(policy)
            || plan.resolved_periodic_images.is_none()
            || !fdm_multilayer_cuda_aligned_embedding_eligible(&plan.layers)
        {
            return Some("CUDA multilayer PG-BB periodicity requires truncated images in XY, open Z and centered aligned grids".into());
        }
    }
    fdm_multilayer_projected_bb_geometry_error(plan)
}

/// Narrow execution contract for the new exact embedding lane. Identity plans
/// retain their existing supported integrators and precisions.
pub fn fdm_multilayer_cuda_aligned_embedding_error(plan: &FdmMultilayerPlanIR) -> Option<String> {
    if plan.relaxation.as_ref().is_some_and(|control| control.algorithm == RelaxationAlgorithmIR::ProjectedGradientBb) {
        return fdm_multilayer_cuda_projected_bb_error(plan);
    }
    if plan.periodicity.as_ref().is_some_and(|policy| policy.has_any_periodic()) {
        return Some("CUDA multilayer periodic axes require PG-BB".into());
    }
    if !plan.enable_demag || !plan.layers.iter().any(|l| l.transfer_kind == "push_pull") {
        return None;
    }
    let common_conv_ok = plan.layers.first().is_some_and(|first| {
        first.convolution_grid == plan.common_cells
            && plan.layers.iter().all(|l| {
                l.convolution_grid == plan.common_cells
                    && l.convolution_cell_size == first.convolution_cell_size
                    && l.native_origin
                        .iter()
                        .chain(l.convolution_origin.iter())
                        .all(|v| v.is_finite())
                    && l.native_cell_size
                        .iter()
                        .all(|v| v.is_finite() && *v > 0.0)
            })
    });
    let mode_ok = matches!(plan.mode.as_str(), "three_d" | "two_d_stack")
        && plan.planner_summary.resolved_mode == plan.mode;
    if !common_conv_ok
        || !mode_ok
        || !matches!(
            plan.integrator,
            IntegratorChoice::Heun | IntegratorChoice::Rk4 | IntegratorChoice::Rk23
        )
        || !plan.fixed_timestep.is_some_and(|dt| dt.is_finite() && dt > 0.0)
        || plan.frozen_spins.is_some()
    {
        Some("fdm_cuda_multilayer_aligned_embedding_contract: CUDA multilayer volume-weighted transfer requires a common open-boundary convolution grid, resolved three_d/two_d_stack mode, fixed-step Heun/RK4/RK23, and no frozen spins".to_string())
    } else { None }
}

/// Return stable reason codes for multilayer operator classes which the
/// current CUDA runner cannot execute with the canonical CPU semantics.
pub fn fdm_multilayer_cuda_containment_reason_codes(
    enable_demag: bool,
    mode: &str,
    layers: &[FdmLayerPlanIR],
) -> Vec<&'static str> {
    if !enable_demag {
        return Vec::new();
    }
    let mut reasons = Vec::new();
    if !matches!(mode, "three_d" | "two_d_stack") {
        reasons.push(FDM_CUDA_MULTILAYER_TWO_D_STACK_UNQUALIFIED);
    }
    if mode == "two_d_stack"
        && layers
            .iter()
            .any(|layer| layer.native_grid[2] != 1 || layer.convolution_grid[2] != 1)
    {
        reasons.push(FDM_CUDA_MULTILAYER_TWO_D_STACK_UNQUALIFIED);
    }
    if layers.iter().any(|layer| {
        !matches!(layer.transfer_kind.as_str(), "identity" | "push_pull")
            || layer.native_grid.contains(&0)
            || layer.convolution_grid.contains(&0)
    }) {
        reasons.push(FDM_CUDA_MULTILAYER_PUSH_PULL_UNQUALIFIED);
    }
    reasons
}

fn fdm_xy_face_contact(
    offset: [usize; 3],
    end: [usize; 3],
    other_offset: [usize; 3],
    other_end: [usize; 3],
) -> bool {
    let positive_overlap = |axis| offset[axis] < other_end[axis] && other_offset[axis] < end[axis];
    let x_face = (end[0] == other_offset[0] || other_end[0] == offset[0])
        && positive_overlap(1)
        && positive_overlap(2);
    let y_face = (end[1] == other_offset[1] || other_end[1] == offset[1])
        && positive_overlap(0)
        && positive_overlap(2);
    x_face || y_face
}

pub fn fdm_multilayer_cuda_native_single_grid_eligible(layers: &[FdmLayerPlanIR]) -> bool {
    fdm_multilayer_cuda_native_single_grid_eligible_with_body_local_dmi(layers, false)
}

pub fn fdm_multilayer_cuda_native_single_grid_eligible_with_body_local_dmi(
    layers: &[FdmLayerPlanIR],
    has_body_local_dmi: bool,
) -> bool {
    let Some(first_layer) = layers.first() else {
        return false;
    };
    // Native CUDA v2 currently carries identity-grid descriptors only.  A
    // planner-resolved push/pull transfer (including a lateral offset or a
    // different native extent) must stay on the staged/assisted path rather
    // than being mistaken for the single-grid lane.
    if layers
        .iter()
        .any(|layer| layer.transfer_kind.as_str() != "identity")
    {
        return false;
    }
    let reference_material = &first_layer.material;
    let reference_cell_size = first_layer.native_cell_size;
    if layers.iter().any(|layer| {
        layer.material != *reference_material
            || layer.native_cell_size != reference_cell_size
            || layer.rotated_interfacial_dmi != first_layer.rotated_interfacial_dmi
            || fdm_layer_has_spatial_material_fields(layer)
    }) {
        return false;
    }

    let mut min_origin = first_layer.native_origin;
    let mut max_extent = [
        first_layer.native_origin[0] + first_layer.native_grid[0] as f64 * reference_cell_size[0],
        first_layer.native_origin[1] + first_layer.native_grid[1] as f64 * reference_cell_size[1],
        first_layer.native_origin[2] + first_layer.native_grid[2] as f64 * reference_cell_size[2],
    ];
    for layer in layers.iter().skip(1) {
        for axis in 0..3 {
            min_origin[axis] = min_origin[axis].min(layer.native_origin[axis]);
            max_extent[axis] = max_extent[axis].max(
                layer.native_origin[axis]
                    + layer.native_grid[axis] as f64 * reference_cell_size[axis],
            );
        }
    }

    let mut global_grid = [0usize; 3];
    for axis in 0..3 {
        let cells = (max_extent[axis] - min_origin[axis]) / reference_cell_size[axis];
        let rounded = cells.round();
        if (cells - rounded).abs() > 1e-6 || rounded < 1.0 {
            return false;
        }
        global_grid[axis] = rounded as usize;
    }
    let global_grid_u32 = match global_grid
        .iter()
        .copied()
        .map(u32::try_from)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(values) if values.len() == 3 => [values[0], values[1], values[2]],
        _ => return false,
    };
    if checked_fdm_grid_cost(global_grid_u32, FDM_GRID_ESTIMATED_BYTES_PER_CELL).is_err() {
        return false;
    }
    // Eligibility is resolved before aggregate admission. Keep this check
    // allocation-free so a large candidate cannot materialize a global mask
    // before the common/native/kernel memory budget has been accepted.
    let mut occupied_boxes: Vec<([usize; 3], [usize; 3])> = Vec::with_capacity(layers.len());

    for layer in layers {
        let native_grid = [
            layer.native_grid[0] as usize,
            layer.native_grid[1] as usize,
            layer.native_grid[2] as usize,
        ];
        let mut offset = [0usize; 3];
        for axis in 0..3 {
            let offset_cells =
                (layer.native_origin[axis] - min_origin[axis]) / reference_cell_size[axis];
            let rounded = offset_cells.round();
            if (offset_cells - rounded).abs() > 1e-6 || rounded < 0.0 {
                return false;
            }
            offset[axis] = rounded as usize;
        }
        let mut end = [0usize; 3];
        for axis in 0..3 {
            let Some(value) = offset[axis].checked_add(native_grid[axis]) else {
                return false;
            };
            if value > global_grid[axis] {
                return false;
            }
            end[axis] = value;
        }
        if occupied_boxes.iter().any(|(other_offset, other_end)| {
            let overlaps =
                (0..3).all(|axis| offset[axis] < other_end[axis] && other_offset[axis] < end[axis]);
            let dmi_would_cross_body_boundary =
                has_body_local_dmi && fdm_xy_face_contact(offset, end, *other_offset, *other_end);
            overlaps || dmi_would_cross_body_boundary
        }) {
            return false;
        }
        occupied_boxes.push((offset, end));
    }

    true
}

pub(crate) fn plan_fdm_multilayer(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
) -> Result<ExecutionPlanIR, PlanError> {
    let mut errors = Vec::new();
    let active_transport_graph =
        crate::spin_transport::resolve_active_transport_graph(problem)?;
    crate::mtj::validate_mtj_problem_legality(problem, resolved_backend, true)?;

    let fdm_hints = match &problem.backend_policy.discretization_hints {
        Some(DiscretizationHintsIR { fdm: Some(fdm), .. }) => fdm,
        _ => {
            return Err(PlanError {
                reasons: vec![
                    "FDM discretization hints are required for the public multilayer FDM path"
                        .to_string(),
                ],
            });
        }
    };
    if !matches!(
        fdm_hints.boundary_correction.as_deref(),
        None | Some("none")
    ) || fdm_hints.boundary_phi_floor.is_some()
        || fdm_hints.boundary_delta_min.is_some()
    {
        return Err(PlanError {
            reasons: vec![
                "multilayer FDM boundary intent is not representable by FdmMultilayerPlanIR; use boundary_correction='none' or omit it, and omit boundary_phi_floor and boundary_delta_min"
                    .to_string(),
            ],
        });
    }
    let demag_hints = fdm_hints.demag.as_ref();
    let requested_strategy = demag_hints
        .map(|policy| policy.strategy.as_str())
        .unwrap_or("auto");
    if requested_strategy == "single_grid" {
        errors.push(
            "multi-body FDM currently supports only the multilayer_convolution strategy; 'single_grid' for multiple magnets is not yet executable"
                .to_string(),
        );
    }
    let has_elastic_thermal_bath = crate::mechanics::problem_has_elastic_thermal_bath(problem);
    let mut thermal_temperature = problem.temperature;
    let mut has_thermal_noise = false;
    let mut thermal_seed_config: Option<ThermalSeedConfig> = None;
    if problem.couplings.iter().any(|coupling| {
        coupling.enabled
            && !(coupling.kind == fullmag_ir::CouplingKindIR::InterlayerExchange
                && coupling.parameters.is_iec())
    }) {
        errors.push(
            "active non-interlayer_exchange coupling is not executable in the current multilayer FDM path; planner refuses to emit a partial plan without the runner coupling realization"
                .to_string(),
        );
    }
    reject_fdm_spatial_material_fields(problem, "multilayer FDM", &mut errors);
    let tier2_spin_transport_active =
        crate::spin_transport::is_fdm_multilayer_tier2_request(problem);
    let tier2_drift_diffusion_torque_only = tier2_spin_transport_active
        && active_transport_graph.has_active_torque_modules
        && crate::spin_transport::has_only_tier2_drift_diffusion_torque_modules(
            problem,
            &active_transport_graph,
        );
    let mtj_transport_active =
        crate::mtj::has_mtj_m1_2_fdm_transport(problem) && !tier2_spin_transport_active;
    let mtj_interface_cpp_only = mtj_transport_active
        && active_transport_graph.has_active_torque_modules
        && crate::spin_torque::has_only_mtj_interface_cpp_spin_torque_modules(problem)?;
    if !active_transport_graph.spin_module_ids.is_empty() && !tier2_spin_transport_active {
        errors.push(
            "multilayer FDM requires Tier-2 operator_version='fdm_charge_spin_multilayer_fv.v1'; legacy single-grid spin transport modules cannot execute across layers"
                .to_string(),
        );
    }
    if problem.current_density.is_some()
        || problem.stt_degree.is_some()
        || problem.stt_beta.is_some()
        || problem.stt_spin_polarization.is_some()
        || problem.stt_lambda.is_some()
        || problem.stt_epsilon_prime.is_some()
        || problem.stt_thickness.is_some()
        || problem.stt_fixed_layer_position.is_some()
        || (active_transport_graph.has_active_torque_modules
            && !mtj_interface_cpp_only
            && !tier2_drift_diffusion_torque_only)
    {
        errors.push(
            "spin_torque is not executable in the current public multilayer FDM path; staged CPU/GPU multilayer RHS coverage is not implemented yet"
                .to_string(),
        );
    }

    let mut enable_exchange = false;
    let mut enable_demag = false;
    let mut external_field = None;
    let mut interfacial_dmi = None;
    let mut interfacial_dmi_normal: Option<[f64; 3]> = None;
    let mut interfacial_dmi_normal_field: Option<&fullmag_ir::MaterialParameterFieldIR> = None;
    let mut rotated_interfacial_dmi = None;
    let mut rotated_dmi_object_ids: Option<&[String]> = None;
    let mut bulk_dmi = None;
    let mut has_magnetoelastic = false;
    for term in &problem.energy_terms {
        match term {
            fullmag_ir::EnergyTermIR::Exchange => {
                if enable_exchange {
                    errors.push("Exchange is declared more than once".to_string());
                }
                enable_exchange = true;
            }
            fullmag_ir::EnergyTermIR::Demag { .. } => {
                if enable_demag {
                    errors.push("Demag is declared more than once".to_string());
                }
                enable_demag = true;
            }
            fullmag_ir::EnergyTermIR::Zeeman { b } => {
                if external_field.is_some() {
                    errors.push("Zeeman is declared more than once".to_string());
                }
                external_field = Some([b[0] / MU0, b[1] / MU0, b[2] / MU0]);
            }
            fullmag_ir::EnergyTermIR::StaticFieldMap { .. } => {
                errors.push(
                    "StaticFieldMap is not executable in the current public multilayer FDM path; use a qualified single-grid FDM plan"
                        .to_string(),
                );
            }
            fullmag_ir::EnergyTermIR::DipolarTipField { .. } => {
                errors.push(
                    "DipolarTipField is not executable in the current public multilayer FDM path; use a qualified single-grid FDM or FEM plan"
                        .to_string(),
                );
            }
            fullmag_ir::EnergyTermIR::InterfacialDmi {
                d,
                interface_normal,
                interface_normal_field,
            } => {
                if interfacial_dmi.is_some() {
                    errors.push("InterfacialDmi is declared more than once".to_string());
                }
                if let Some(normal) = interface_normal {
                    match crate::surface_normal::normalize_nondegenerate_normal(
                        *normal,
                        1.0,
                        "InterfacialDmi.interface_normal",
                    ) {
                        Ok(unit) => interfacial_dmi_normal = Some(unit),
                        Err(err) => errors.push(err),
                    }
                }
                if let Some(field) = interface_normal_field {
                    interfacial_dmi_normal_field = Some(field);
                }
                interfacial_dmi = Some(*d);
            }
            fullmag_ir::EnergyTermIR::BulkDmi { d } => {
                if bulk_dmi.is_some() {
                    errors.push("BulkDmi is declared more than once".to_string());
                }
                bulk_dmi = Some(*d);
            }
            fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { d, object_ids } => {
                rotated_dmi_object_ids = object_ids.as_deref();
                if rotated_interfacial_dmi.replace(*d).is_some() {
                    errors.push("RotatedInterfacialDmi is declared more than once".to_string());
                }
            }
            fullmag_ir::EnergyTermIR::OerstedField {
                model: fullmag_ir::OerstedFieldModelIR::FromCurrentSolution,
                ..
            } if mtj_transport_active => {
                // Resolved into `FdmMultilayerPlanIR.mtj_transport.oersted`.
            }
            fullmag_ir::EnergyTermIR::OerstedCylinder { .. }
            | fullmag_ir::EnergyTermIR::OerstedField { .. } => {
                errors.push(
                    "Oersted is not executable in the current public multilayer FDM path; staged CPU/GPU multilayer RHS coverage is not implemented yet"
                        .to_string(),
                );
            }
            fullmag_ir::EnergyTermIR::Magnetoelastic { .. } => {
                has_magnetoelastic = true;
            }
            fullmag_ir::EnergyTermIR::ThermalNoise { temperature, seed } => {
                if has_thermal_noise {
                    errors.push("ThermalNoise is declared more than once".to_string());
                }
                has_thermal_noise = true;
                if let Some(problem_temperature) = thermal_temperature {
                    if (problem_temperature - *temperature).abs() > 1.0e-6 {
                        errors.push(
                            "ThermalNoise temperature disagrees with Problem temperature"
                                .to_string(),
                        );
                    }
                }
                thermal_temperature = Some(*temperature);
                if *seed == Some(0) {
                    errors.push(
                        "ThermalNoise seed must be positive; use system entropy for an unspecified seed"
                            .to_string(),
                    );
                }
                thermal_seed_config = Some(ThermalSeedConfig {
                    runtime_stream: None,
                    policy: if seed.is_some() {
                        SeedPolicy::Fixed
                    } else {
                        SeedPolicy::SystemEntropy
                    },
                    seed: *seed,
                });
            }
        }
    }
    if thermal_temperature.is_some_and(|t| t > 0.0) && thermal_seed_config.is_none() {
        thermal_seed_config = Some(ThermalSeedConfig {
            runtime_stream: None,
            policy: SeedPolicy::SystemEntropy,
            seed: None,
        });
    }
    let thermal_active = thermal_temperature.is_some_and(|t| t > 0.0) || has_thermal_noise;
    if interfacial_dmi.is_none() {
        interfacial_dmi = resolve_multilayer_material_dmi_scalar(
            problem,
            "interfacial_dmi",
            |material| material.interfacial_dmi,
            &mut errors,
        );
    }
    if bulk_dmi.is_none() {
        bulk_dmi = resolve_multilayer_material_dmi_scalar(
            problem,
            "bulk_dmi",
            |material| material.bulk_dmi,
            &mut errors,
        );
    }
    let fft = plan_fdm_fft(problem, enable_demag, &mut errors);
    if bulk_dmi.is_some() {
        errors.push(
            "BulkDmi requires a natural exchange+DMI free-surface boundary condition; the current executable multilayer FDM lane does not implement it. Use a qualified fully periodic single-grid FDM plan or remove BulkDmi."
                .to_string(),
        );
    }
    if rotated_interfacial_dmi.is_some_and(|d| d != 0.0) && !enable_exchange {
        errors.push(
            "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition"
                .to_string(),
        );
    }
    if rotated_interfacial_dmi.is_some() && (interfacial_dmi.is_some() || bulk_dmi.is_some()) {
        errors.push(
            "RotatedInterfacialDmi cannot be combined with InterfacialDmi or BulkDmi until independent native field and energy channels are implemented"
                .to_string(),
        );
    }
    if !problem.field_drives.is_empty() {
        errors.push(
            "RegionalFieldDrive is not executable in the current public multilayer FDM path because FdmMultilayerPlanIR does not retain field drives; remove the drive or use a qualified single-grid FDM plan"
                .to_string(),
        );
    }
    if !crate::mask_field::active_mask_field_drives(problem).is_empty() {
        errors.push(
            "mask_field_drive_unsupported_lane:fdm_multilayer: mask antennas are realized on a single FDM grid (one magnet) only"
                .to_string(),
        );
    }
    if let Some(pbc) = problem.pbc.as_ref() {
        if let Err(reason) = pbc.resolve_demag_boundary(enable_demag) {
            errors.push(reason);
        }
        if pbc.has_any_periodic()
            && (!runtime_requests_cuda(problem)
                || problem.backend_policy.execution_precision != ExecutionPrecision::Double
                || !is_multilayer_xy_periodic(pbc))
        {
            errors.push(
                "FDM multilayer periodic axes require CUDA double PG-BB with XY truncated-image demag and open Z"
                    .to_string(),
            );
        }
    }
    let has_any_mechanics =
        has_magnetoelastic || crate::mechanics::problem_has_v2_mechanics(problem);
    let mtj_oersted_active = mtj_transport_active
        && (crate::oersted::problem_has_mtj_oersted_field(problem)?
            || problem.external_circuits.iter().any(|circ| {
                circ.enabled
                    && (circ.topology == fullmag_ir::ExternalCircuitTopologyIR::SeriesRectenna
                        || circ.field_line_drive.is_some())
            }));
    if !(enable_exchange
        || enable_demag
        || external_field.is_some()
        || rotated_interfacial_dmi.is_some()
        || has_any_mechanics
        || has_referenced_material_anisotropy(problem)
        || crate::mtj::has_mtj_m1_fdm_interfaces(problem)
        || mtj_transport_active
        || tier2_spin_transport_active)
    {
        errors.push(
            "the current executable multilayer FDM path requires Exchange, Demag, Zeeman, RotatedInterfacialDmi, or nonzero anisotropy in a referenced material"
                .to_string(),
        );
    }
    let enable_mtj_electrical = problem.tunnel_barriers.iter().any(|tb| tb.enabled);
    let enable_spin_diode = enable_mtj_electrical
        && (problem
            .external_circuits
            .iter()
            .any(|circ| circ.enabled && circ.rf_power_dbm.is_some())
            || matches!(problem.study, fullmag_ir::StudyIR::RfFrequencySweep { .. }));
    let enable_vortex_core = !problem.magnets.is_empty();
    validate_executable_outputs_with_mtj(
        &problem.study.sampling().outputs,
        enable_exchange,
        enable_demag,
        external_field.is_some(),
        mtj_oersted_active
            || problem.energy_terms.iter().any(|term| {
                matches!(
                    term,
                    EnergyTermIR::OerstedCylinder { .. } | EnergyTermIR::OerstedField { .. }
                )
            }),
        interfacial_dmi.is_some(),
        bulk_dmi.is_some(),
        rotated_interfacial_dmi.is_some(),
        rotated_interfacial_dmi.is_some(),
        false,
        has_any_mechanics && !problem.study.disables_mechanics(),
        crate::validate::MechanicalOutputMode::for_problem(problem, resolved_backend),
        has_elastic_thermal_bath || has_thermal_noise,
        false,
        !problem.field_drives.is_empty(),
        // Keep transport output declarations legal across stages whose
        // pipeline is temporarily inactive; runtime scheduling filters those
        // quantities until a resolved transport session exists.
        !problem.spin_transport_modules.is_empty(),
        enable_mtj_electrical,
        enable_spin_diode,
        enable_vortex_core,
        &mut errors,
    );
    if let Some(table) = problem.study.sampling().table_autosave.as_ref() {
        for qty in &table.quantities {
            let q = qty.as_str();
            let is_mtj_elec = matches!(
                q,
                "mtj_resistance"
                    | "mtj_conductance"
                    | "mtj_voltage"
                    | "mtj_current"
                    | "mtj_tmr"
                    | "mtj_joule_power"
                    | "mtj_breakdown_ratio"
            );
            let is_spin_diode = matches!(
                q,
                "spin_diode_rectified_voltage"
                    | "spin_diode_in_phase"
                    | "spin_diode_quadrature"
                    | "spin_diode_sensitivity"
            );
            if is_mtj_elec && !enable_mtj_electrical {
                errors.push(format!(
                    "table_autosave quantity '{q}' requires an enabled TunnelBarrierInterface on multilayer FDM FP64"
                ));
            }
            if is_spin_diode && !enable_spin_diode {
                errors.push(format!(
                    "table_autosave quantity '{q}' requires an enabled TunnelBarrierInterface with an RF ExternalCircuit or RfFrequencySweep on multilayer FDM FP64"
                ));
            }
        }
    }
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double
        && !runtime_requests_cuda(problem)
    {
        errors.push(
            "execution_precision='single' requires a CUDA device; the CPU reference multilayer FDM runner supports only 'double'"
                .to_string(),
        );
    }

    let geometry_by_name: BTreeMap<&str, &GeometryEntryIR> = problem
        .geometry
        .entries
        .iter()
        .map(|entry| (entry.name(), entry))
        .collect();
    let region_to_geometry: BTreeMap<&str, &str> = problem
        .regions
        .iter()
        .map(|region| (region.name.as_str(), region.geometry.as_str()))
        .collect();

    let mut lowered_bodies = Vec::with_capacity(problem.magnets.len());
    let mut material_field_plans = Vec::new();
    let mut voronoi_realizations = Vec::new();
    for magnet in &problem.magnets {
        let Some(geometry_name) = region_to_geometry.get(magnet.region.as_str()).copied() else {
            errors.push(format!(
                "magnet '{}' references region '{}' with no geometry binding",
                magnet.name, magnet.region
            ));
            continue;
        };
        let Some(geometry_entry) = geometry_by_name.get(geometry_name).copied() else {
            errors.push(format!(
                "magnet '{}' references geometry '{}' which is missing from geometry.entries",
                magnet.name, geometry_name
            ));
            continue;
        };

        let placed = match extract_multilayer_geometry(geometry_entry) {
            Ok(placed) => placed,
            Err(message) => {
                errors.push(message);
                continue;
            }
        };

        let cell_size = match cell_for_magnet(fdm_hints, magnet.name.as_str()) {
            Ok(cell) => cell,
            Err(reason) => {
                errors.push(reason);
                continue;
            }
        };
        let provided_grid_asset = problem.geometry_assets.as_ref().and_then(|assets| {
            assets
                .fdm_grid_assets
                .iter()
                .find(|asset| asset.geometry_name == geometry_name)
        });

        let (bounding_size, active_mask, grid_cells, native_origin) =
            if let Some(asset) = provided_grid_asset {
                validate_grid_asset_cell_size(asset, cell_size, &mut errors);
                let Some((bbox, active_mask, grid_cells, origin)) =
                    crop_fdm_asset_to_active_support(asset, &mut errors)
                else {
                    continue;
                };
                (bbox, Some(active_mask), grid_cells, origin)
            } else {
                let (bbox, mask, cells, local_origin) =
                    voxelize_shape(&placed.shape, cell_size, &mut errors);
                if mask
                    .as_ref()
                    .is_some_and(|values| !values.iter().any(|&active| active))
                {
                    errors.push(format!(
                        "fdm_empty_active_mask: geometry '{}' produced 0 active cells on grid {:?} (cell_size={:?})",
                        geometry_name, cells, cell_size
                    ));
                }
                validate_realized_grid(
                    &format!("geometry '{}'", geometry_name),
                    bbox,
                    cells,
                    cell_size,
                    &mut errors,
                );
                let origin = [
                    placed.translation[0] + local_origin[0],
                    placed.translation[1] + local_origin[1],
                    placed.translation[2] + local_origin[2],
                ];
                (bbox, mask, cells, origin)
            };

        let Some(material) = problem
            .materials
            .iter()
            .find(|candidate| candidate.name == magnet.material)
        else {
            errors.push(format!(
                "magnet '{}' references missing material '{}'",
                magnet.name, magnet.material
            ));
            continue;
        };

        let grid_cost = match checked_fdm_grid_cost(grid_cells, FDM_GRID_ESTIMATED_BYTES_PER_CELL) {
            Ok(cost) => cost,
            Err(error) => {
                errors.extend(error.reasons);
                continue;
            }
        };
        let n_cells = match usize::try_from(grid_cost.cells) {
            Ok(cells) => cells,
            Err(_) => {
                errors.push(format!(
                    "fdm_grid_cell_count_not_addressable: cells={} requested_counts={:?}",
                    grid_cost.cells, grid_cells
                ));
                continue;
            }
        };
        let owner_names = fdm_owner_names(magnet, geometry_name);
        let (native_region_mask, region_index_by_id) = materialize_object_region_mask(
            problem,
            &owner_names,
            grid_cells,
            cell_size,
            native_origin,
            placed.translation,
            active_mask.as_ref(),
            &mut errors,
        );
        let native_region_legend =
            build_fdm_region_legend(problem, &owner_names, &region_index_by_id);
        let sample_points = grid_sample_points(
            grid_cells,
            cell_size,
            native_origin,
            placed.translation,
            active_mask.as_ref(),
        );
        let point_coords = sample_points
            .iter()
            .map(|point| point.position_world)
            .collect::<Vec<_>>();
        let material_sampling = fdm_material_sampling(cell_size, active_mask.as_deref());
        let resolve_material_field = |parameter, base_value, label: &str| {
            let values = crate::material::resolve_spatial_parameter_for_owners(
                problem,
                magnet.name.as_str(),
                &owner_names,
                parameter,
                base_value,
                &point_coords,
                material_sampling,
                placed.translation,
            )?;
            if values.len() != n_cells {
                return Err(format!(
                    "multilayer FDM resolved {label} field length {} does not match native cell count {n_cells}",
                    values.len()
                ));
            }
            let valid = values.iter().all(|value| {
                value.is_finite()
                    && match parameter {
                        fullmag_ir::MaterialParameterNameIR::Ms => *value > 0.0,
                        fullmag_ir::MaterialParameterNameIR::Aex
                        | fullmag_ir::MaterialParameterNameIR::Alpha => *value >= 0.0,
                        _ => true,
                    }
            });
            if !valid {
                return Err(format!(
                    "multilayer FDM resolved {label} field contains non-finite or physically invalid values"
                ));
            }
            let is_uniform = values.iter().all(|value| {
                let scale = value.abs().max(base_value.abs()).max(f64::MIN_POSITIVE);
                (*value - base_value).abs() <= 64.0 * f64::EPSILON * scale
            });
            Ok(if is_uniform { None } else { Some(values) })
        };
        let mut ms_field = match resolve_material_field(
            fullmag_ir::MaterialParameterNameIR::Ms,
            material.saturation_magnetisation,
            "Ms",
        ) {
            Ok(values) => values,
            Err(reason) => {
                errors.push(reason);
                None
            }
        };
        let a_field = match resolve_material_field(
            fullmag_ir::MaterialParameterNameIR::Aex,
            material.exchange_stiffness,
            "Aex",
        ) {
            Ok(values) => {
                if rotated_interfacial_dmi.is_some_and(|d| object_rotated_dmi(d, rotated_dmi_object_ids, magnet) != 0.0) {
                    if let Err(reason) = validate_rotated_dmi_boundary_exchange_stiffness(
                        problem,
                        grid_cells,
                        active_mask.as_deref(),
                        values.as_deref(),
                        material.exchange_stiffness,
                    ) {
                        errors.push(format!("multilayer FDM layer '{}': {reason}", magnet.name));
                    }
                }
                values
            }
            Err(reason) => {
                errors.push(reason);
                None
            }
        };
        let alpha_field = match resolve_material_field(
            fullmag_ir::MaterialParameterNameIR::Alpha,
            material.damping,
            "Alpha",
        ) {
            Ok(values) => values,
            Err(reason) => {
                errors.push(reason);
                None
            }
        };
        let has_param_override = |param: fullmag_ir::MaterialParameterNameIR| {
            problem.object_regions.iter().any(|r| {
                r.enabled
                    && owner_names.contains(&r.owner_object.as_str())
                    && r.material_overrides.iter().any(|o| o.parameter == param)
            }) || problem.material_parameter_fields.iter().any(|f| {
                owner_names.contains(&f.owner_object.as_str())
                    && f.parameter == param
                    && f.region_id.as_deref().is_none_or(|rid| {
                        problem.object_regions.iter().any(|r| r.enabled && r.region_id == rid)
                    })
            })
        };
        if let Some(direct) = material.ku_field.as_ref() {
            if direct.len() != n_cells || direct.iter().any(|v| !v.is_finite()) {
                errors.push(format!(
                    "multilayer FDM material '{}' ku_field length/values invalid for {}x{}x{} grid ({} cells)",
                    material.name, grid_cells[0], grid_cells[1], grid_cells[2], n_cells
                ));
            }
        }
        if let Some(direct) = material.ku2_field.as_ref() {
            if direct.len() != n_cells || direct.iter().any(|v| !v.is_finite()) {
                errors.push(format!(
                    "multilayer FDM material '{}' ku2_field length/values invalid for {}x{}x{} grid ({} cells)",
                    material.name, grid_cells[0], grid_cells[1], grid_cells[2], n_cells
                ));
            }
        }
        let mut ku1_field = if has_param_override(fullmag_ir::MaterialParameterNameIR::Ku1) {
            match resolve_material_field(
                fullmag_ir::MaterialParameterNameIR::Ku1,
                material.uniaxial_anisotropy.unwrap_or(0.0),
                "Ku1",
            ) {
                Ok(values) => values,
                Err(reason) => {
                    errors.push(reason);
                    None
                }
            }
        } else {
            material.ku_field.clone()
        };
        let ku2_field = if has_param_override(fullmag_ir::MaterialParameterNameIR::Ku2) {
            match resolve_material_field(
                fullmag_ir::MaterialParameterNameIR::Ku2,
                material.uniaxial_anisotropy_k2.unwrap_or(0.0),
                "Ku2",
            ) {
                Ok(values) => values,
                Err(reason) => {
                    errors.push(reason);
                    None
                }
            }
        } else {
            material.ku2_field.clone()
        };
        let base_axis = match material.anisotropy_axis {
            Some(axis) => {
                let norm_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
                if !axis.iter().all(|c| c.is_finite()) || norm_sq <= 1e-30 {
                    errors.push(format!(
                        "multilayer FDM material '{}' anisotropy_axis must be finite and non-zero",
                        material.name
                    ));
                    [0.0, 0.0, 1.0]
                } else {
                    let inv = norm_sq.sqrt().recip();
                    [axis[0] * inv, axis[1] * inv, axis[2] * inv]
                }
            }
            None => [0.0, 0.0, 1.0],
        };
        let layer_normal_context = crate::surface_normal::SurfaceNormalContext::FdmGrid {
            grid_cells,
            cell_size,
            active_mask: active_mask.as_deref(),
        };
        let mut axis_resolved =
            match crate::material::resolve_spatial_vector_parameter_for_owners_with_context(
                problem,
                &owner_names,
                fullmag_ir::MaterialParameterNameIR::AnisotropyAxis,
                base_axis,
                &point_coords,
                material_sampling,
                placed.translation,
                &std::collections::BTreeSet::new(),
                layer_normal_context,
            ) {
                Ok(values) => values,
                Err(reason) => {
                    errors.push(reason);
                    vec![base_axis; n_cells]
                }
            };
        let layer_has_dmi_normal_assignment =
            problem.material_parameter_fields.iter().any(|assignment| {
                owner_names.contains(&assignment.owner_object.as_str())
                    && assignment.parameter
                        == fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal
            }) || problem.object_regions.iter().any(|region| {
                region.enabled
                    && owner_names.contains(&region.owner_object.as_str())
                    && region.material_overrides.iter().any(|ov| {
                        ov.parameter == fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal
                    })
            });
        let layer_dmi_vector_field = if let Some(d_val) =
            interfacial_dmi.or(material.interfacial_dmi)
        {
            if interfacial_dmi_normal_field.is_some() || layer_has_dmi_normal_assignment {
                let normals_res = if let Some(field) = interfacial_dmi_normal_field {
                    crate::material::resolve_single_vector_field_for_owners(
                        problem,
                        &owner_names,
                        fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal,
                        field,
                        &point_coords,
                        placed.translation,
                        layer_normal_context,
                    )
                } else {
                    crate::material::resolve_spatial_vector_parameter_for_owners_with_context(
                        problem,
                        &owner_names,
                        fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal,
                        interfacial_dmi_normal.unwrap_or([0.0, 0.0, 1.0]),
                        &point_coords,
                        material_sampling,
                        placed.translation,
                        &std::collections::BTreeSet::new(),
                        layer_normal_context,
                    )
                };
                match normals_res {
                    Ok(normals) => Some(
                        normals
                            .iter()
                            .enumerate()
                            .map(|(idx, n)| {
                                if active_mask.as_deref().is_some_and(|m| !m[idx]) {
                                    [0.0, 0.0, 0.0]
                                } else {
                                    [d_val * n[0], d_val * n[1], d_val * n[2]]
                                }
                            })
                            .collect::<Vec<_>>(),
                    ),
                    Err(reason) => {
                        errors.push(reason);
                        None
                    }
                }
            } else {
                None
            }
        } else {
            None
        };
        let mut exchange_faces_opt: Option<(Vec<f64>, Vec<f64>, Vec<f64>)> = None;
        if let Some(spec) = problem
            .voronoi_fields
            .iter()
            .find(|v| owner_names.contains(&v.object_id.as_str()))
        {
            let base_ms = ms_field
                .as_deref()
                .map(|v| v.to_vec())
                .unwrap_or_else(|| vec![material.saturation_magnetisation; n_cells]);
            match crate::voronoi::synthesize_voronoi_points(
                spec,
                &point_coords,
                active_mask.as_deref(),
                &base_ms,
                &axis_resolved,
            ) {
                Ok(syn) => {
                    ms_field = Some(syn.ms_values);
                    ku1_field = Some(syn.ku1_values);
                    axis_resolved = syn.axis_values;
                    if (spec.gb_exchange_scale - 1.0).abs() > 1e-12 {
                        let base_a = a_field
                            .as_deref()
                            .map(|v| v.to_vec())
                            .unwrap_or_else(|| vec![material.exchange_stiffness; n_cells]);
                        let periodic_flags = [
                            problem.pbc.as_ref().is_some_and(|p| p.is_periodic(0)),
                            problem.pbc.as_ref().is_some_and(|p| p.is_periodic(1)),
                            false,
                        ];
                        exchange_faces_opt = Some(crate::voronoi::build_fdm_exchange_faces(
                            grid_cells,
                            &base_a,
                            &syn.grain_ids,
                            active_mask.as_deref(),
                            periodic_flags,
                            spec.gb_exchange_scale,
                        ));
                    }
                    voronoi_realizations.push(syn.provenance);
                }
                Err(reason) => errors.push(reason),
            }
        }
        let anisotropy_axis_differs = axis_resolved.iter().enumerate().any(|(idx, a)| {
            active_mask.as_deref().is_none_or(|mask| mask[idx])
                && ((a[0] - base_axis[0]).abs() > 1e-12
                    || (a[1] - base_axis[1]).abs() > 1e-12
                    || (a[2] - base_axis[2]).abs() > 1e-12)
        });
        let anisotropy_axis_field = anisotropy_axis_differs.then_some(axis_resolved);
        let (exchange_face_x_plus, exchange_face_y_plus, exchange_face_z_plus) =
            match exchange_faces_opt {
                Some((fx, fy, fz)) => (Some(fx), Some(fy), Some(fz)),
                None => (None, None, None),
            };
        let resolved_anisotropy_axis = material.anisotropy_axis.or_else(|| {
            (ku1_field.is_some() || ku2_field.is_some() || anisotropy_axis_field.is_some())
                .then_some(base_axis)
        });
        let mut initial_magnetization = match &magnet.initial_magnetization {
            Some(InitialMagnetizationIR::Uniform { value }) => {
                if let Some(ref mask) = active_mask {
                    mask.iter()
                        .map(|&active| if active { *value } else { [0.0, 0.0, 0.0] })
                        .collect()
                } else {
                    vec![*value; n_cells]
                }
            }
            Some(InitialMagnetizationIR::RandomSeeded { seed }) => {
                let mut vectors = generate_random_unit_vectors(*seed, n_cells);
                if let Some(ref mask) = active_mask {
                    for (index, active) in mask.iter().enumerate() {
                        if !active {
                            vectors[index] = [0.0, 0.0, 0.0];
                        }
                    }
                }
                vectors
            }
            Some(InitialMagnetizationIR::SampledField { values }) => {
                if values.len() != n_cells {
                    errors.push(format!(
                        "magnet '{}' sampled_field has {} vectors, but its realized native grid requires {} cells",
                        magnet.name,
                        values.len(),
                        n_cells
                    ));
                }
                values.clone()
            }
            Some(InitialMagnetizationIR::PresetTexture {
                preset_kind,
                preset_params,
                mapping,
                texture_transform,
                preset_version,
            }) => {
                let mut points = grid_sample_points(
                    grid_cells,
                    cell_size,
                    native_origin,
                    placed.translation,
                    active_mask.as_ref(),
                );
                if mapping.space.eq_ignore_ascii_case("region") {
                    set_texture_sample_region_positions(
                        &mut points,
                        shape_texture_region_center_in_object_space(
                            &placed.shape,
                            [0.0; 3],
                        ),
                    );
                }
                let target_bounds_extent = shape_local_bounds(&placed.shape)
                    .map(|(min_b, max_b)| {
                        [
                            (max_b[0] - min_b[0]).max(1.0e-12),
                            (max_b[1] - min_b[1]).max(1.0e-12),
                            (max_b[2] - min_b[2]).max(1.0e-12),
                        ]
                    })
                    .or_else(|| {
                        Some([
                            (grid_cells[0] as f64 * cell_size[0]).max(1.0e-12),
                            (grid_cells[1] as f64 * cell_size[1]).max(1.0e-12),
                            (grid_cells[2] as f64 * cell_size[2]).max(1.0e-12),
                        ])
                    });
                match sample_preset_texture_versioned_with_bounds(
                    preset_kind,
                    *preset_version,
                    &preset_params,
                    mapping,
                    texture_transform,
                    &points,
                    target_bounds_extent,
                ) {
                    Ok(values) => values,
                    Err(message) => {
                        errors.push(format!("magnet '{}': {}", magnet.name, message));
                        vec![[0.0, 0.0, 0.0]; n_cells]
                    }
                }
            }
            None => {
                if let Some(ref mask) = active_mask {
                    mask.iter()
                        .map(|&active| {
                            if active {
                                [1.0, 0.0, 0.0]
                            } else {
                                [0.0, 0.0, 0.0]
                            }
                        })
                        .collect()
                } else {
                    vec![[1.0, 0.0, 0.0]; n_cells]
                }
            }
        };

        apply_region_texture_overrides(
            problem,
            &owner_names,
            &region_index_by_id,
            &native_region_mask,
            grid_cells,
            cell_size,
            native_origin,
            placed.translation,
            active_mask.as_ref(),
            &mut initial_magnetization,
            &mut errors,
        );

        material_field_plans.extend(crate::material::build_material_field_plans_for_owners(
            problem,
            magnet.object_id.as_deref().unwrap_or(&magnet.name),
            &owner_names,
            fullmag_ir::MaterialFieldLocationIR::Cell,
        ));
        lowered_bodies.push(LoweredBody {
            magnet_name: magnet.name.clone(),
            overlap_geometry: placed,
            bounding_size,
            native_grid: grid_cells,
            native_cell_size: cell_size,
            native_origin,
            native_active_mask: active_mask,
            native_region_mask: Some(native_region_mask),
            native_region_legend: Some(native_region_legend),
            initial_magnetization,
            material: FdmMaterialIR {
                name: material.name.clone(),
                saturation_magnetisation: material.saturation_magnetisation,
                exchange_stiffness: material.exchange_stiffness,
                exchange_stiffness_perp: material.exchange_stiffness_perp,
                damping: material.damping,
                ms_field,
                a_field,
                a_perp_field: None,
                alpha_field,
                ku1_field,
                ku2_field,
                anisotropy_axis_field,
                exchange_normal_field: None,
                dmi_vector_field: layer_dmi_vector_field,
                curie_temperature: material.curie_temperature,
                curie_temperature_field: None,
                exchange_face_x_plus,
                exchange_face_y_plus,
                exchange_face_z_plus,
                uniaxial_anisotropy_ku1: material.uniaxial_anisotropy,
                uniaxial_anisotropy_ku2: material.uniaxial_anisotropy_k2,
                anisotropy_axis: resolved_anisotropy_axis,
                cubic_anisotropy_kc1: material.cubic_anisotropy_kc1,
                cubic_anisotropy_kc2: material.cubic_anisotropy_kc2,
                cubic_anisotropy_kc3: material.cubic_anisotropy_kc3,
                cubic_anisotropy_axis1: material.cubic_anisotropy_axis1,
                cubic_anisotropy_axis2: material.cubic_anisotropy_axis2,
            },
        });
    }

    if lowered_bodies.len() != problem.magnets.len() {
        if errors.is_empty() {
            errors.push(
                "failed to realize all magnets into multilayer bodies; see previous planner errors"
                    .to_string(),
            );
        }
        return Err(PlanError { reasons: errors });
    }

    // Native layers may have different lateral extents and centers.  Build a
    // common *computational* scratch envelope from the union of their native
    // XY bounds; it is not a physical mesh and does not erase each layer's
    // native origin.  The descriptor/runtime lane still decides whether the
    // resulting native-to-scratch transfer is executable.
    let mut common_xy_min = [f64::INFINITY; 2];
    let mut common_xy_max = [f64::NEG_INFINITY; 2];
    for body in &lowered_bodies {
        for axis in 0..2 {
            let upper = body.native_origin[axis] + body.bounding_size[axis];
            common_xy_min[axis] = common_xy_min[axis].min(body.native_origin[axis]);
            common_xy_max[axis] = common_xy_max[axis].max(upper);
        }
    }
    let common_xy_extent = [
        common_xy_max[0] - common_xy_min[0],
        common_xy_max[1] - common_xy_min[1],
    ];
    if common_xy_extent
        .iter()
        .any(|extent| !extent.is_finite() || *extent <= 0.0)
    {
        errors.push(
            "multilayer_convolution cannot resolve a finite, positive common XY scratch extent"
                .to_string(),
        );
    }

    for (index, left) in lowered_bodies.iter().enumerate() {
        for right in lowered_bodies.iter().skip(index + 1) {
            match multilayer_body_overlap(left, right) {
                BodyOverlap::Disjoint => {}
                BodyOverlap::Overlapping => {
                    errors.push(format!(
                    "multilayer_convolution does not allow overlapping bodies with positive XY/Z volume; '{}' overlaps '{}'",
                    left.magnet_name, right.magnet_name
                ));
                }
                BodyOverlap::Indeterminate => {
                    errors.push(format!(
                        "multilayer_convolution cannot safely classify overlap between '{}' and '{}'; CSG/imported geometry requires a dedicated exact overlap realization",
                        left.magnet_name, right.magnet_name
                    ));
                }
            }
        }
    }

    let requested_mode = demag_hints
        .map(|policy| policy.mode.clone())
        .unwrap_or_else(|| "auto".to_string());
    let native_z_cells = lowered_bodies
        .iter()
        .map(|body| body.native_grid[2])
        .collect::<Vec<_>>();
    let selected_mode = match demag_hints {
        Some(policy) => match policy.resolve_mode(&native_z_cells) {
            Ok(mode) => mode,
            Err(reasons) => {
                errors.extend(reasons);
                "three_d".to_string()
            }
        },
        None => {
            if native_z_cells.iter().all(|cells| *cells == 1) {
                "two_d_stack".to_string()
            } else {
                "three_d".to_string()
            }
        }
    };
    if selected_mode == "two_d_stack" && lowered_bodies.iter().any(|body| body.native_grid[2] != 1)
    {
        errors.push(
            "multilayer_convolution mode='two_d_stack' requires one native Z cell per layer or an explicit moment_preserving average; refusing to copy a native Z slice"
                .to_string(),
        );
    }

    let max_native_z_cells = lowered_bodies
        .iter()
        .map(|body| body.native_grid[2])
        .max()
        .unwrap_or(1);
    let max_native_z_size = lowered_bodies
        .iter()
        .map(|body| body.bounding_size[2])
        .fold(0.0_f64, f64::max);
    let common_cells = if let Some(policy) = demag_hints {
        if let Some(cells) = policy.common_cells {
            cells
        } else if let Some(cells_xy) = policy.common_cells_xy {
            [cells_xy[0], cells_xy[1], 1]
        } else if let Some(cell_size) = policy.common_cell_size {
            let extents = [common_xy_extent[0], common_xy_extent[1], max_native_z_size];
            let mut cells = [1_u32; 3];
            for axis in 0..3 {
                let ratio = extents[axis] / cell_size[axis];
                let rounded = ratio.round();
                if !ratio.is_finite()
                    || rounded < 1.0
                    || rounded > u32::MAX as f64
                    || (ratio - rounded).abs() > GRID_TOLERANCE * ratio.abs().max(1.0)
                {
                    let axis_name = ["x", "y", "z"][axis];
                    errors.push(format!(
                        "fdm.demag.common_cell_size[{axis_name}]={:.6e} m does not divide the common convolution extent {:.6e} m; strict mode does not round the grid",
                        cell_size[axis], extents[axis]
                    ));
                } else {
                    cells[axis] = rounded as u32;
                }
            }
            cells
        } else {
            match fdm_default_cell(fdm_hints) {
                Ok(base_cell) => [
                    (common_xy_extent[0] / base_cell[0]).round().max(1.0) as u32,
                    (common_xy_extent[1] / base_cell[1]).round().max(1.0) as u32,
                    if selected_mode == "two_d_stack" {
                        1
                    } else {
                        (max_native_z_size / base_cell[2]).round().max(1.0) as u32
                    },
                ],
                Err(reason) => {
                    errors.push(reason);
                    [
                        1,
                        1,
                        if selected_mode == "two_d_stack" {
                            1
                        } else {
                            max_native_z_cells.max(1)
                        },
                    ]
                }
            }
        }
    } else {
        match fdm_default_cell(fdm_hints) {
            Ok(base_cell) => [
                (common_xy_extent[0] / base_cell[0]).round().max(1.0) as u32,
                (common_xy_extent[1] / base_cell[1]).round().max(1.0) as u32,
                if selected_mode == "two_d_stack" {
                    1
                } else {
                    (max_native_z_size / base_cell[2]).round().max(1.0) as u32
                },
            ],
            Err(reason) => {
                errors.push(reason);
                [
                    1,
                    1,
                    if selected_mode == "two_d_stack" {
                        1
                    } else {
                        max_native_z_cells.max(1)
                    },
                ]
            }
        }
    };
    let convolution_cell_size = demag_hints
        .and_then(|policy| policy.common_cell_size)
        .unwrap_or_else(|| {
            let mut derived = [
                common_xy_extent[0] / common_cells[0] as f64,
                common_xy_extent[1] / common_cells[1] as f64,
                max_native_z_size / common_cells[2] as f64,
            ];
            if let Some(first) = lowered_bodies.first() {
                for axis in 0..3 {
                    let uniform = lowered_bodies
                        .iter()
                        .all(|body| body.native_cell_size[axis] == first.native_cell_size[axis]);
                    if uniform {
                        let native = first.native_cell_size[axis];
                        let tol = 64.0 * f64::EPSILON * native.abs().max(1.0e-30);
                        if (derived[axis] - native).abs() <= tol {
                            derived[axis] = native;
                        }
                    }
                }
            }
            derived
        });

    // Record the native-to-scratch placement that a descriptor-aware runtime
    // must use.  The current CPU/CUDA runners accept only a common scratch
    // shape/spacing and therefore remain fail-closed for any later runtime
    // path that cannot consume these non-zero windows.
    for body in &lowered_bodies {
        for axis in 0..2 {
            let offset_cells =
                (body.native_origin[axis] - common_xy_min[axis]) / convolution_cell_size[axis];
            let native_extent_cells = body.bounding_size[axis] / convolution_cell_size[axis];
            let upper_cells = offset_cells + native_extent_cells;
            if !offset_cells.is_finite()
                || !native_extent_cells.is_finite()
                || offset_cells < -GRID_TOLERANCE
                || upper_cells > common_cells[axis] as f64 + GRID_TOLERANCE
            {
                errors.push(format!(
                    "multilayer_convolution layer '{}' native {}-window does not fit the common scratch envelope: offset_cells={offset_cells:.6e} extent_cells={native_extent_cells:.6e} common_cells={}",
                    body.magnet_name,
                    ["x", "y"][axis],
                    common_cells[axis]
                ));
            }
        }
    }

    let common_grid_cost = checked_fdm_grid_cost(common_cells, FDM_GRID_ESTIMATED_BYTES_PER_CELL)?;

    let resolved_periodic_images = match problem.pbc.as_ref() {
        Some(pbc) => match pbc
            .resolve_periodic_images(common_cells, problem.backend_policy.execution_precision)
        {
            Ok(resolved) => resolved,
            Err(reason) => {
                errors.push(reason);
                None
            }
        },
        None => None,
    };

    let controls = planned_study_controls(problem, resolved_backend, &mut errors);
    let requested_integrator = controls.requested_integrator;
    let mut integrator = controls.integrator;
    let fixed_timestep = controls.fixed_timestep.or_else(|| match &problem.study {
        fullmag_ir::StudyIR::Hysteresis { settle_pipeline, .. } => {
            let extract_step_dt = |step: &fullmag_ir::SettleStepIR| match step {
                fullmag_ir::SettleStepIR::Relax { timestep_s, .. }
                | fullmag_ir::SettleStepIR::DynamicsSettle { timestep_s, .. } => {
                    timestep_s.filter(|dt| dt.is_finite() && *dt > 0.0)
                }
                fullmag_ir::SettleStepIR::Minimize { .. } => None,
            };
            let step_dt = settle_pipeline.as_ref().and_then(|pipeline| match pipeline {
                fullmag_ir::SettlePipelineIR::Sequence { steps } => {
                    steps.iter().find_map(extract_step_dt)
                }
                fullmag_ir::SettlePipelineIR::Tree { default, branches } => {
                    extract_step_dt(default)
                        .or_else(|| branches.iter().find_map(|branch| extract_step_dt(&branch.run)))
                }
            });
            Some(step_dt.unwrap_or(1.0e-12))
        }
        fullmag_ir::StudyIR::IvSweep { .. }
        | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
        | fullmag_ir::StudyIR::RfFrequencySweep { .. } => {
            let meta_dt = problem
                .problem_meta
                .runtime_metadata
                .get("mtj_sweep_dt_s")
                .and_then(|value| value.as_f64())
                .filter(|dt| dt.is_finite() && *dt > 0.0);
            Some(meta_dt.unwrap_or(1.0e-12))
        }
        _ => None,
    });
    let gyromagnetic_ratio = controls.gyromagnetic_ratio;
    let relaxation = controls.relaxation;
    let adaptive_timestep = controls.adaptive_timestep;
    let field_refresh = controls.field_refresh;
    let projected_bb = relaxation.as_ref()
        .is_some_and(|control| control.algorithm == RelaxationAlgorithmIR::ProjectedGradientBb);
    if relaxation.as_ref().is_some_and(|control| !matches!(control.algorithm,
        RelaxationAlgorithmIR::LlgOverdamped | RelaxationAlgorithmIR::ProjectedGradientBb))
    {
        errors.push("multilayer FDM supports llg_overdamped and the bounded FP64 three_d projected_gradient_bb lane; other direct minimizers remain unsupported".into());
    }

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let has_distinct_xy_geometry = lowered_bodies.iter().any(|body| {
        body.native_origin[0] != common_xy_min[0]
            || body.native_origin[1] != common_xy_min[1]
            || body.bounding_size[0] != common_xy_extent[0]
            || body.bounding_size[1] != common_xy_extent[1]
    });
    let common_origin = lowered_bodies
        .iter()
        .fold([f64::INFINITY; 3], |mut origin, body| {
            for axis in 0..3 {
                origin[axis] = origin[axis].min(body.native_origin[axis]);
            }
            origin
        });
    let layers = lowered_bodies
        .into_iter()
        .map(|body| {
            let layer_id = format!("layer:{}", body.magnet_name);
            let object_id = problem
                .magnets
                .iter()
                .find(|magnet| magnet.name == body.magnet_name)
                .and_then(|magnet| magnet.object_id.clone())
                .unwrap_or_else(|| body.magnet_name.clone());
            // Keep each layer's physical Z placement (the shifted kernel
            // convention is based on native/scratch Z origins), while sharing
            // the union-derived computational XY scratch origin.  A layer is
            // identity only when its native geometry is exactly that scratch
            // geometry; distinct extents/centers become explicit push/pull
            // transfers instead of being rejected or silently reinterpreted
            // as one physical mesh.
            let convolution_origin = [common_xy_min[0], common_xy_min[1], body.native_origin[2]];
            let native_matches_scratch = body.native_grid == common_cells
                && body.native_cell_size == convolution_cell_size
                && body.native_origin == convolution_origin;
            let layer_rotated_dmi = rotated_dmi_object_ids.map(|ids| {
                if ids.iter().any(|id| id == &object_id) { rotated_interfacial_dmi.unwrap_or(0.0) } else { 0.0 }
            });
            FdmLayerPlanIR {
                rotated_interfacial_dmi: layer_rotated_dmi,
                magnet_name: body.magnet_name,
                layer_id,
                object_id,
                native_grid: body.native_grid,
                native_cell_size: body.native_cell_size,
                native_origin: body.native_origin,
                native_active_mask: body.native_active_mask,
                native_region_mask: body.native_region_mask,
                native_region_legend: body.native_region_legend,
                initial_magnetization: body.initial_magnetization,
                material: body.material,
                convolution_grid: common_cells,
                convolution_cell_size,
                convolution_origin,
                transfer_kind: if native_matches_scratch {
                    "identity".to_string()
                } else {
                    "push_pull".to_string()
                },
            }
        })
        .collect::<Vec<_>>();
    let has_mtj_interfaces = crate::mtj::has_mtj_m1_fdm_interfaces(problem)
        || mtj_transport_active
        || tier2_spin_transport_active;
    let native_cuda_single_grid = runtime_requests_cuda(problem)
        && !projected_bb
        && !has_mtj_interfaces
        && requested_strategy == "auto"
        && integrator != Some(IntegratorChoice::Heun)
        && fdm_multilayer_cuda_native_single_grid_eligible_with_body_local_dmi(
            &layers,
            interfacial_dmi.is_some_and(|d| d != 0.0)
                || rotated_interfacial_dmi.is_some_and(|d| d != 0.0)
                || bulk_dmi.is_some_and(|d| d != 0.0),
        );
    let kernel_admission_model = if native_cuda_single_grid {
        KernelAdmissionModel::CudaNativeSingleGrid
    } else if runtime_requests_cuda(problem) {
        KernelAdmissionModel::CudaAbiV2PairPayload
    } else {
        KernelAdmissionModel::CpuFp64Catalog
    };
    let (estimated_pair_kernels, estimated_unique_kernels, estimated_kernel_bytes) =
        match resolve_multilayer_kernel_memory(
            &selected_mode,
            common_cells,
            &layers,
            problem.backend_policy.execution_precision,
            enable_demag,
            kernel_admission_model,
        ) {
            Ok(resolved) => {
                let pair_count =
                    u32::try_from(resolved.catalog.pair_bindings.len()).map_err(|_| PlanError {
                        reasons: vec![
                            "multilayer_convolution pair kernel telemetry exceeds u32".to_string()
                        ],
                    })?;
                let unique_count =
                    u32::try_from(resolved.catalog.keys.len()).map_err(|_| PlanError {
                        reasons: vec!["multilayer_convolution unique kernel telemetry exceeds u32"
                            .to_string()],
                    })?;
                if resolved.aggregate_bytes > crate::FDM_GRID_MAX_BYTES {
                    errors.push(format!(
                        "multilayer_convolution aggregate memory budget exceeded: admission_model={} estimated_bytes={} max_bytes={}",
                        resolved.accounting.admission_model.as_str(),
                        resolved.aggregate_bytes,
                        crate::FDM_GRID_MAX_BYTES
                    ));
                }
                (
                    pair_count,
                    unique_count,
                    resolved.accounting.admission_bytes,
                )
            }
            Err(error) => {
                errors.extend(error.reasons);
                (0, 0, 0)
            }
        };
    let multilayer_topology_tokens =
        fullmag_ir::fdm_multilayer_topology_tokens(&selected_mode, &layers);
    if runtime_requests_cuda(problem) {
        errors.extend(fdm_multilayer_cuda_material_field_errors(
            problem.backend_policy.execution_precision,
            &layers,
        ));
        if problem.backend_policy.execution_precision != ExecutionPrecision::Double
            && interfacial_dmi_normal
                .is_some_and(|normal| !fdm_supports_interfacial_dmi_normal(normal))
        {
            errors.push(
                "spatial_material_requires_fp64: non-+z InterfacialDmi.interface_normal on multilayer FDM CUDA requires double precision (FP64)"
                    .to_string(),
            );
        }
        errors.extend(
            fdm_multilayer_cuda_containment_reason_codes(enable_demag, &selected_mode, &layers)
                .into_iter()
                .map(|reason_code| {
                    format!(
                        "{reason_code}: forced CUDA multilayer execution is not qualified for this operator class; use device='cpu'"
                    )
                }),
        );
    }
    let requested_auto_integrator = problem
        .study
        .optional_dynamics()
        .is_some_and(|dynamics| dynamics.integrator() == "auto");
    if thermal_active && !has_elastic_thermal_bath && requested_auto_integrator {
        integrator = Some(IntegratorChoice::Heun);
    }
    let native_cuda_lane = runtime_requests_cuda(problem)
        && !projected_bb
        && !has_mtj_interfaces
        && !(thermal_active && !has_elastic_thermal_bath)
        && requested_strategy == "auto"
        && integrator != Some(IntegratorChoice::Heun)
        && fdm_multilayer_cuda_native_single_grid_eligible_with_body_local_dmi(
            &layers,
            interfacial_dmi.is_some_and(|d| d != 0.0)
                || rotated_interfacial_dmi.is_some_and(|d| d != 0.0)
                || bulk_dmi.is_some_and(|d| d != 0.0),
        );
    if !native_cuda_lane && requested_auto_integrator {
        integrator = Some(IntegratorChoice::Heun);
    }
    if thermal_active && !has_elastic_thermal_bath {
        let has_mtj_cuda_intent =
            runtime_requests_cuda(problem) && problem.tunnel_barriers.iter().any(|tb| tb.enabled);
        if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
            errors.push(
                "multilayer FDM Brown thermal noise requires double precision (FP64); FP32 stochastic sLLG is unsupported"
                    .to_string(),
            );
            if has_mtj_cuda_intent {
                errors.push(format!(
                    "{}: forced GPU multilayer MTJ thermal noise requires FP64 double precision",
                    crate::mtj::ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN
                ));
            }
        }
        if relaxation.is_some()
            || integrator != Some(IntegratorChoice::Heun)
            || adaptive_timestep.is_some()
        {
            errors.push(
                "multilayer FDM Brown thermal noise requires fixed-step Heun time evolution (Stratonovich sLLG); ABM3, RK4, RK23, RK45, adaptive_timestep, and Relaxation are unsupported"
                    .to_string(),
            );
            if has_mtj_cuda_intent {
                errors.push(format!(
                    "{}: forced GPU multilayer MTJ thermal noise requires fixed-step Heun",
                    crate::mtj::ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN
                ));
            }
        }
    }
    let staged_cpu_abm3 = !runtime_requests_cuda(problem)
        && integrator == Some(IntegratorChoice::Abm3)
        && !mtj_transport_active
        && !tier2_spin_transport_active;
    if !projected_bb && !native_cuda_lane
        && !staged_cpu_abm3
        && !matches!(
            integrator,
            Some(IntegratorChoice::Heun | IntegratorChoice::Rk4 | IntegratorChoice::Rk23)
        )
    {
        let lane = if runtime_requests_cuda(problem) {
            "staged CUDA"
        } else {
            "staged CPU"
        };
        errors.push(format!(
            "the {lane} multilayer FDM runner supports only fixed-step 'heun', 'rk4', and 'rk23' integrators; rk45 and abm3 require the native single-grid-compatible CUDA lane"
        ));
    }
    if adaptive_timestep.is_some() {
        errors.push(
            "the public multilayer FDM runner does not support adaptive_timestep on any CPU/CUDA lane"
                .to_string(),
        );
    }
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }
    let resolved_mtj = crate::mtj::resolve_fdm_multilayer_mtj_interfaces(problem, &layers)?;
    let tier2_spin_transport = crate::spin_transport::resolve_fdm_multilayer_tier2_spin_transport(
        problem,
        &layers,
        gyromagnetic_ratio,
        &active_transport_graph,
    )?;

    let grid_certificate = FdmGridCertificateIR::new_with_topology_tokens(
        common_origin,
        common_cells,
        convolution_cell_size,
        common_grid_cost.cells,
        common_grid_cost.estimated_bytes,
        None,
        &multilayer_topology_tokens,
    )
    .map_err(|message| PlanError {
        reasons: vec![format!(
            "invalid resolved multilayer FDM grid certificate: {message}"
        )],
    })?;
    let frozen_spins =
        resolve_fdm_multilayer_frozen_spins(problem, &layers, &grid_certificate.grid_fingerprint)?;

    let mut layers = layers;
    let mechanics_lowering = crate::mechanics::lower_fdm_mechanics(
        problem,
        common_origin,
        common_cells,
        convolution_cell_size,
        fixed_timestep,
        false,
    )?;
    for layer in &mut layers {
        let delta_kc1 = mechanics_lowering
            .delta_kc1_by_object
            .get(layer.object_id.as_str())
            .copied()
            .or_else(|| {
                mechanics_lowering
                    .delta_kc1_by_object
                    .get(layer.magnet_name.as_str())
                    .copied()
            })
            .unwrap_or(0.0);
        if delta_kc1 != 0.0 {
            layer.material.cubic_anisotropy_kc1 =
                Some(layer.material.cubic_anisotropy_kc1.unwrap_or(0.0) + delta_kc1);
            if let Some(axes) = mechanics_lowering
                .cubic_axes_by_object
                .get(layer.object_id.as_str())
                .copied()
                .or_else(|| {
                    mechanics_lowering
                        .cubic_axes_by_object
                        .get(layer.magnet_name.as_str())
                        .copied()
                })
            {
                if layer.material.cubic_anisotropy_axis1.is_none() {
                    layer.material.cubic_anisotropy_axis1 = Some(axes[0]);
                }
                if layer.material.cubic_anisotropy_axis2.is_none() {
                    layer.material.cubic_anisotropy_axis2 = Some(axes[1]);
                }
            }
        }
    }

    let mut plan = FdmMultilayerPlanIR {
        mode: selected_mode.clone(),
        common_cells,
        requested_common_cell_size: demag_hints.and_then(|hints| hints.common_cell_size),
        grid_certificate: Some(grid_certificate),
        layers,
        frozen_spins,
        enable_exchange,
        enable_demag,
        fft,
        external_field,
        interfacial_dmi,
        dmi_interface_normal: interfacial_dmi_normal,
        rotated_interfacial_dmi: if rotated_dmi_object_ids.is_some() { None } else { rotated_interfacial_dmi },
        bulk_dmi,
        gyromagnetic_ratio,
        precision: problem.backend_policy.execution_precision,
        precision_policy: resolve_precision_policy(problem)?,
        exchange_bc: ExchangeBoundaryCondition::Neumann,
        periodicity: problem.pbc.clone(),
        resolved_periodic_images,
        // Required legacy field; PG-BB does not execute a time integrator.
        integrator: integrator.unwrap_or(IntegratorChoice::Heun),
        fixed_timestep,
        field_refresh,
        relaxation,
        elastodynamics: mechanics_lowering.elastodynamics,
        interlayer_couplings: resolved_mtj.interlayer_couplings,
        exchange_bias_interfaces: resolved_mtj.exchange_bias_interfaces,
        interfacial_anisotropies: resolved_mtj.interfacial_anisotropies,
        mtj_transport: resolved_mtj.mtj_transport,
        mtj_circuit: resolved_mtj.mtj_circuit,
        tier2_spin_transport,
        voronoi_realizations,
        temperature: if has_elastic_thermal_bath {
            None
        } else {
            thermal_temperature
        },
        thermal_seed_config: if has_elastic_thermal_bath {
            None
        } else {
            thermal_seed_config
        },
        planner_summary: FdmMultilayerSummaryIR {
            requested_strategy: requested_strategy.to_string(),
            selected_strategy: "multilayer_convolution".to_string(),
            requested_mode,
            resolved_mode: selected_mode.clone(),
            eligibility: "eligible".to_string(),
            estimated_pair_kernels,
            estimated_unique_kernels,
            estimated_kernel_bytes,
            warnings: {
                let mut warnings = if has_distinct_xy_geometry {
                    vec![
                    "xy_geometry_uses_common_scratch_transfer; CUDA accepts only centered integer-cell insertion/crop under the bounded FP64 fixed-Heun contract".to_string(),
                    ]
                } else {
                    Vec::new()
                };
                if enable_demag
                    && kernel_admission_model == KernelAdmissionModel::CudaAbiV2PairPayload
                {
                    warnings.push(format!(
                        "cuda_abi_v2_l_squared_pair_payload: pair_kernels={} unique_catalog_kernels={} estimated_bytes={estimated_kernel_bytes}",
                        estimated_pair_kernels, estimated_unique_kernels
                    ));
                }
                warnings
            },
        },
    };
    let grids = plan.layers.iter().map(|l| MembraneSpinGrid { single_grid: false, dims: l.native_grid,
        origin: l.native_origin, pitch: l.native_cell_size, active: l.native_active_mask.as_deref(),
        ms: l.material.saturation_magnetisation, ms_field: l.material.ms_field.as_deref() });
    validate_membrane_plan(&mut plan.elastodynamics, grids,
        plan.frozen_spins.as_ref().map(|f| f.frozen_mask.as_slice()),
        std::array::from_fn(|a| plan.periodicity.as_ref().is_some_and(|p| p.is_periodic(a))))?;

    if runtime_requests_cuda(problem) {
        if let Some(message) = fdm_multilayer_cuda_aligned_embedding_error(&plan) {
            return Err(PlanError { reasons: vec![message] });
        }
    }

    if projected_bb && !runtime_requests_cuda(problem) {
        if let Some(reason) = fdm_multilayer_projected_bb_error(&plan) {
            return Err(PlanError { reasons: vec![reason] });
        }
    }

    let study_note = if let Some(control) = plan.relaxation.as_ref() {
        format!(
            "study: relaxation algorithm={} torque_tolerance={} energy_tolerance={} max_steps={}",
            control.algorithm.as_str(),
            control
                .stop
                .torque_tolerance_apm
                .map(|value| format!("{value:.6e}"))
                .unwrap_or_else(|| "none".to_string()),
            control
                .stop
                .energy_tolerance_j
                .map(|value| format!("{value:.6e}"))
                .unwrap_or_else(|| "none".to_string()),
            control
                .stop
                .max_steps
                .map(|value| value.to_string())
                .unwrap_or_else(|| "none".to_string())
        )
    } else {
        "study: time_evolution".to_string()
    };

    let mut provenance_notes = vec![
        "Phase 2 public multilayer FDM planner".to_string(),
        format!(
            "multibody demag strategy: requested={}, selected=multilayer_convolution",
            requested_strategy
        ),
        format!(
            "multilayer common grid: {}x{}x{}",
            common_cells[0], common_cells[1], common_cells[2]
        ),
        format!(
            "active terms: exchange={}, demag={}, zeeman={}",
            enable_exchange,
            enable_demag,
            external_field.is_some()
        ),
        study_note,
    ];
    if let Some(ref transport) = plan.mtj_transport {
        for identifier in &transport.provenance_identifiers {
            provenance_notes.push(format!("mtj:{identifier}"));
        }
    }

    Ok(ExecutionPlanIR {
        common: CommonPlanMeta {
            ir_version: IR_VERSION.to_string(),
            requested_backend: problem.backend_policy.requested_backend,
            resolved_backend,
            execution_mode: problem.validation_profile.execution_mode,
            material_field_plans,
        },
        backend_plan: BackendPlanIR::FdmMultilayer(plan),
        output_plan: OutputPlanIR {
            outputs: crate::sampling::runtime_outputs(problem),
        },
        provenance: ProvenancePlanIR {
            notes: provenance_notes,
            integrator_resolution: requested_integrator.map(|requested_integrator| {
                fullmag_ir::IntegratorResolutionProvenanceIR {
                    requested_integrator: Some(requested_integrator),
                    resolved_integrator: integrator,
                }
            }),
            ..Default::default()
        },
    })
}

fn build_base_fdm_for_coupled_spectral(
    problem: &ProblemIR,
    dynamics: &fullmag_ir::DynamicsIR,
    resolved_backend: BackendTarget,
) -> Result<(FdmPlanIR, Vec<fullmag_ir::MaterialFieldPlan>, fullmag_ir::FdmElastodynamicsPlanIR), PlanError> {
    if !crate::mechanics::problem_has_v2_mechanics(problem) {
        return Err(PlanError {
            reasons: vec![
                "fdm_coupled_spectral_requires_elasticity_modules: coupled FDM eigenmodes / frequency_response requires elasticity_modules"
                    .to_string(),
            ],
        });
    }
    let is_elastic_only = problem.is_elastic_only();
    let mut proxy = problem.clone();
    let mut proxy_dynamics = dynamics.clone();
    if proxy_dynamics.fixed_timestep().is_none() {
        *proxy_dynamics.fixed_timestep_mut() = Some(1e-13);
    }
    *proxy_dynamics.adaptive_timestep_mut() = None;
    if let fullmag_ir::DynamicsIR::Llg {
        ref mut mechanics, ..
    } = proxy_dynamics
    {
        *mechanics = None;
    }
    proxy.study = StudyIR::TimeEvolution {
        dynamics: proxy_dynamics,
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::Field {
                name: if is_elastic_only {
                    "u".to_string()
                } else {
                    "m".to_string()
                },
                every_seconds: 1e-12,
            }],
        },
        mechanics: is_elastic_only.then_some(fullmag_ir::MechanicsIR::QuasistaticElasticity {
            max_picard_iterations: 50,
            picard_tolerance: 1e-10,
        }),
    };
    if !is_elastic_only {
        proxy.elasticity_modules.clear();
        proxy.magnetoelastic_modules.clear();
        proxy.piezoelectric_modules.clear();
        proxy.electric_bcs.clear();
        proxy.acoustic_drives.clear();
        proxy.mechanical_interfaces.clear();
    }
    proxy.physics_graph = None;

    let base_exec = plan_fdm(&proxy, resolved_backend)?;
    let BackendPlanIR::Fdm(mut base_fdm) = base_exec.backend_plan else {
        return Err(PlanError {
            reasons: vec![
                "fdm_coupled_spectral_base_plan_error: coupled FDM spectral studies currently require single-grid FDM base lowering"
                    .to_string(),
            ],
        });
    };
    let (mag_origin_m, mag_cells) = if is_elastic_only {
        ([0.0, 0.0, 0.0], [0, 0, 0])
    } else {
        (base_fdm.origin_m, base_fdm.grid.cells)
    };
    let mechanics_lowering = crate::mechanics::lower_fdm_mechanics(
        problem,
        mag_origin_m,
        mag_cells,
        base_fdm.cell_size,
        base_fdm.fixed_timestep,
        true,
    )?;
    if let Some(magnet) = problem.magnets.first() {
        let delta_kc1 = magnet
            .object_id
            .as_deref()
            .and_then(|oid| mechanics_lowering.delta_kc1_by_object.get(oid).copied())
            .or_else(|| {
                mechanics_lowering
                    .delta_kc1_by_object
                    .get(magnet.name.as_str())
                    .copied()
            })
            .unwrap_or(0.0);
        if delta_kc1 != 0.0 {
            base_fdm.material.cubic_anisotropy_kc1 =
                Some(base_fdm.material.cubic_anisotropy_kc1.unwrap_or(0.0) + delta_kc1);
            if let Some(axes) = magnet
                .object_id
                .as_deref()
                .and_then(|oid| mechanics_lowering.cubic_axes_by_object.get(oid).copied())
                .or_else(|| {
                    mechanics_lowering
                        .cubic_axes_by_object
                        .get(magnet.name.as_str())
                        .copied()
                })
            {
                if base_fdm.material.cubic_anisotropy_axis1.is_none() {
                    base_fdm.material.cubic_anisotropy_axis1 = Some(axes[0]);
                }
                if base_fdm.material.cubic_anisotropy_axis2.is_none() {
                    base_fdm.material.cubic_anisotropy_axis2 = Some(axes[1]);
                }
            }
        }
    }
    let Some(elastodynamics) = mechanics_lowering.elastodynamics else {
        return Err(PlanError {
            reasons: vec![
                "fdm_coupled_spectral_missing_elastodynamics: failed to lower FdmElastodynamicsPlanIR"
                    .to_string(),
            ],
        });
    };
    if is_elastic_only {
        base_fdm.elastodynamics = Some(elastodynamics.clone());
    }
    Ok((base_fdm, base_exec.common.material_field_plans, elastodynamics))
}


pub(crate) fn plan_fdm_bloch_slab_eigen(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
) -> Result<ExecutionPlanIR, PlanError> {
    use fullmag_ir::{EigenDampingPolicyIR, EquilibriumSourceIR, KSamplingIR, OutputIR};

    let StudyIR::Eigenmodes {
        dynamics,
        operator,
        count,
        target,
        equilibrium,
        k_sampling,
        normalization,
        damping_policy,
        spin_wave_bc,
        magnetostatic_bc,
        mode_tracking,
        equilibrium_mechanics,
        mechanical_damping_policy,
        sampling,
        ..
    } = &problem.study
    else {
        unreachable!("plan_fdm_bloch_slab_eigen is only called for StudyIR::Eigenmodes");
    };

    let unsupported = |detail: &str| PlanError {
        reasons: vec![format!("fdm_bloch_slab_eigen: {detail}; fallback=none")],
    };
    if runtime_device_request(problem) != Some("cpu")
        || problem.backend_policy.execution_precision != ExecutionPrecision::Double
    {
        return Err(unsupported("select device='cpu' with double precision"));
    }
    if !matches!(equilibrium, EquilibriumSourceIR::Provided)
        || *damping_policy != EigenDampingPolicyIR::Ignore
        || !magnetostatic_bc.is_open()
        || !spin_wave_bc.boundary_pair_ids().is_empty()
    {
        return Err(unsupported(
            "requires a provided conservative equilibrium, an open magnetostatic boundary and the grid's periodic seams",
        ));
    }
    if mode_tracking.is_some()
        || equilibrium_mechanics.is_some()
        || mechanical_damping_policy.is_some()
        || crate::mechanics::problem_has_v2_mechanics(problem)
    {
        return Err(unsupported(
            "supports independent magnetic spectra in signed sectors without mechanical coupling",
        ));
    }
    if problem.magnets.len() != 1
        || !problem.energy_terms.iter().all(|term| {
            matches!(
                term,
                EnergyTermIR::Exchange | EnergyTermIR::Zeeman { .. } | EnergyTermIR::Demag { .. }
            )
        })
    {
        return Err(unsupported(
            "requires a single magnetic slab with uniform bias, exchange and optional demagnetization",
        ));
    }
    if !problem.pbc.as_ref().is_some_and(|pbc| {
        pbc.is_periodic(0)
            && pbc.is_periodic(1)
            && !pbc.is_periodic(2)
            && pbc.demag == FdmDemagPeriodicityIR::Open
    }) {
        return Err(unsupported(
            "requires periodic x/y, open z, and the open-space slab tensor",
        ));
    }
    let demag_terms = problem
        .energy_terms
        .iter()
        .filter(|term| matches!(term, EnergyTermIR::Demag { .. }))
        .count();
    let has_demag = demag_terms == 1;
    if operator.kind != fullmag_ir::EigenOperatorIR::Full2x2 {
        return Err(unsupported(
            "select operator='full_2x2' for the tangent pencil",
        ));
    }
    if demag_terms > 1 || has_demag != operator.include_demag {
        return Err(unsupported(
            "the spectral demagnetization setting must match the source slab interaction",
        ));
    }
    if sampling.outputs.iter().any(|output| {
        !matches!(
            output,
            OutputIR::EigenSpectrum {
                fourier_projection: None,
                ..
            }
        )
    }) {
        return Err(unsupported(
            "supports spectrum output without Fourier projection or mode field export",
        ));
    }
    let mut errors = Vec::new();
    validate_eigen_outputs(&sampling.outputs, k_sampling.as_ref(), false, &mut errors);
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }
    if k_sampling
        .as_ref()
        .is_some_and(|sampling| sampling.sample_count_hint() > 128)
    {
        return Err(unsupported(
            "the sampled wavevector path may contain at most 128 points",
        ));
    }

    // Reuse material and geometry rasterization. The slab solve owns exact
    // Bloch demagnetization and does not request the time-domain FFT kernel.
    let mut proxy = problem.clone();
    proxy
        .energy_terms
        .retain(|term| !matches!(term, EnergyTermIR::Demag { .. }));
    proxy.physics_graph = None;
    let gyromagnetic_ratio = dynamics.gyromagnetic_ratio();
    let dynamics = fullmag_ir::DynamicsIR::Llg {
        gyromagnetic_ratio,
        integrator: "heun".into(),
        fixed_timestep: Some(1e-13),
        adaptive_timestep: None,
        field_refresh: None,
        mechanics: None,
    };
    proxy.study = StudyIR::TimeEvolution {
        dynamics,
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Field {
                name: "m".into(),
                every_seconds: 1e-12,
            }],
        },
        mechanics: None,
    };
    let base_execution = plan_fdm(&proxy, resolved_backend)?;
    let BackendPlanIR::Fdm(mut base) = base_execution.backend_plan else {
        return Err(unsupported("requires one resolved FDM grid"));
    };
    let [nx, ny, nz] = base.grid.cells;
    if nx != 1 || ny != 1 || !(1..=128).contains(&nz) || *count == 0 || *count > nz {
        return Err(unsupported(
            "requires a 1 by 1 by Nz grid with 1..128 layers and count between 1 and Nz",
        ));
    }
    if base.has_anisotropy_or_dmi() {
        return Err(unsupported(
            "material anisotropy and Dzyaloshinskii–Moriya terms are unsupported",
        ));
    }
    if base
        .active_mask
        .as_ref()
        .is_some_and(|mask| mask.iter().any(|active| !active))
        || base.frozen_spins.is_some()
        || base.boundary_geometry.is_some()
        || !base.inter_region_exchange.is_empty()
        || !base.field_drives.is_empty()
        || !base.antenna_zeeman_masks.is_empty()
        || !base.spin_transport_plans.is_empty()
        || base.temperature.unwrap_or(0.0) > 0.0
        || base.current_density.is_some()
        || base.sot_current_density.is_some()
        || base.slonczewski_formula_version.is_some()
    {
        return Err(unsupported(
            "requires fully active cells with the slab's bulk exchange and demagnetization",
        ));
    }

    let [dx, dy, _] = base.cell_size;
    let k_valid = |k: &[f64; 3]| {
        k.iter().all(|component| component.is_finite())
            && k[2] == 0.0
            && (k[0] * dx).abs() <= std::f64::consts::PI
            && (k[1] * dy).abs() <= std::f64::consts::PI
    };
    let valid_path = match k_sampling {
        None => true,
        Some(KSamplingIR::Single { k_vector }) => k_valid(k_vector),
        Some(KSamplingIR::Path { points, .. }) => {
            points.iter().all(|point| k_valid(&point.k_vector))
        }
    };
    if !valid_path {
        return Err(unsupported(
            "wavevectors must lie in the in-plane first Brillouin zone of the cell",
        ));
    }

    base.enable_demag = has_demag;
    Ok(ExecutionPlanIR {
        common: base_execution.common,
        backend_plan: BackendPlanIR::FdmEigen(FdmEigenPlanIR {
            fdm_base: base,
            elastodynamics: None,
            operator: operator.clone(),
            count: *count,
            target: target.clone(),
            equilibrium: equilibrium.clone(),
            equilibrium_mechanics: None,
            k_sampling: k_sampling.clone(),
            normalization: *normalization,
            damping_policy: *damping_policy,
            mechanical_damping_policy: None,
            spin_wave_bc: spin_wave_bc.clone(),
            bdmm_interfaces: Vec::new(),
        }),
        output_plan: OutputPlanIR {
            outputs: crate::sampling::runtime_outputs(problem),
        },
        provenance: ProvenancePlanIR {
            notes: vec![
                "FDM CPU conservative Bloch slab using an open-space layered tensor".into(),
            ],
            ..Default::default()
        },
    })
}

pub(crate) fn plan_fdm_eigen(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
) -> Result<ExecutionPlanIR, PlanError> {
    let StudyIR::Eigenmodes {
        dynamics,
        operator,
        count,
        target,
        equilibrium,
        k_sampling,
        normalization,
        damping_policy,
        spin_wave_bc,
        equilibrium_mechanics,
        mechanical_damping_policy,
        sampling,
        ..
    } = &problem.study
    else {
        unreachable!("plan_fdm_eigen is only called for StudyIR::Eigenmodes");
    };

    crate::mechanics::validate_deferred_v2_1_flags_and_gpu(problem)?;
    if crate::mechanics::problem_uses_green_lagrange(problem) {
        return Err(PlanError {
            reasons: vec![
                "green_lagrange_spectral_unsupported_without_equilibrium_tangent: finite-strain green_lagrange kinematics is unsupported in linear spectral Eigenmodes without a certified equilibrium tangent linearization"
                    .to_string(),
            ],
        });
    }
    let eq_required = !problem.is_elastic_only() || !problem.mechanical_loads.is_empty();
    let certified_eq = crate::mechanics::validate_certified_equilibrium_mechanical_state(
        equilibrium_mechanics.as_ref(),
        problem.equilibrium_mechanical_state.as_ref(),
        eq_required,
    )?;

    let mut errors = Vec::new();
    validate_eigen_outputs(&sampling.outputs, k_sampling.as_ref(), false, &mut errors);
    let nonzero_kz = match k_sampling {
        Some(fullmag_ir::KSamplingIR::Single { k_vector }) => k_vector[2] != 0.0,
        Some(fullmag_ir::KSamplingIR::Path { points, .. }) => {
            points.iter().any(|point| point.k_vector[2] != 0.0)
        }
        None => false,
    };
    if nonzero_kz && !problem.pbc.as_ref().is_some_and(|pbc| pbc.is_periodic(2)) {
        errors.push("fdm_eigen_kz_requires_periodic_z: nonzero kz requires a periodic z stack".to_string());
    }
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let (fdm_base, material_field_plans, elastodynamics) =
        build_base_fdm_for_coupled_spectral(problem, dynamics, resolved_backend)?;

    Ok(ExecutionPlanIR {
        common: CommonPlanMeta {
            ir_version: IR_VERSION.to_string(),
            requested_backend: problem.backend_policy.requested_backend,
            resolved_backend,
            execution_mode: problem.validation_profile.execution_mode,
            material_field_plans,
        },
        backend_plan: BackendPlanIR::FdmEigen(FdmEigenPlanIR {
            fdm_base,
            elastodynamics: Some(elastodynamics),
            operator: operator.clone(),
            count: *count,
            target: target.clone(),
            equilibrium: equilibrium.clone(),
            equilibrium_mechanics: certified_eq,
            k_sampling: k_sampling.clone(),
            normalization: *normalization,
            damping_policy: *damping_policy,
            mechanical_damping_policy: *mechanical_damping_policy,
            spin_wave_bc: spin_wave_bc.clone(),
            bdmm_interfaces: Vec::new(),
        }),
        output_plan: OutputPlanIR {
            outputs: crate::sampling::runtime_outputs(problem),
        },
        provenance: ProvenancePlanIR {
            notes: vec![
                "FDM coupled magnon-phonon eigenmodes plan (coupled spectral execution active)"
                    .to_string(),
            ],
            ..Default::default()
        },
    })
}

pub(crate) fn plan_fdm_frequency_response(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
) -> Result<ExecutionPlanIR, PlanError> {
    let StudyIR::FrequencyResponse {
        dynamics,
        operator,
        equilibrium,
        k_sampling,
        normalization,
        damping_policy,
        spin_wave_bc,
        excitation,
        frequencies_hz,
        solver_policy,
        equilibrium_mechanics,
        mechanical_damping_policy,
        sampling,
        ..
    } = &problem.study
    else {
        unreachable!("plan_fdm_frequency_response is only called for StudyIR::FrequencyResponse");
    };

    if solver_policy.as_ref().is_some_and(|policy| {
        policy.preconditioner_workspace_bytes.is_some()
            || policy.preconditioner == Some(fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinPoissonFp32)
    }) {
        return Err(PlanError {
            reasons: vec!["The coupled FP32 factorization and its workspace limits require FEM CPU. fallback=none".into()],
        });
    }

    crate::mechanics::validate_deferred_v2_1_flags_and_gpu(problem)?;
    if crate::mechanics::problem_uses_green_lagrange(problem) {
        return Err(PlanError {
            reasons: vec![
                "green_lagrange_spectral_unsupported_without_equilibrium_tangent: finite-strain green_lagrange kinematics is unsupported in linear spectral FrequencyResponse without a certified equilibrium tangent linearization"
                    .to_string(),
            ],
        });
    }
    let certified_eq = crate::mechanics::validate_certified_equilibrium_mechanical_state(
        equilibrium_mechanics.as_ref(),
        problem.equilibrium_mechanical_state.as_ref(),
        false,
    )?;

    let mut errors = Vec::new();
    validate_frequency_response_outputs(&sampling.outputs, &mut errors);
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let (fdm_base, material_field_plans, elastodynamics) =
        build_base_fdm_for_coupled_spectral(problem, dynamics, resolved_backend)?;
    let acoustic_drives = elastodynamics.acoustic_drives.clone();

    Ok(ExecutionPlanIR {
        common: CommonPlanMeta {
            ir_version: IR_VERSION.to_string(),
            requested_backend: problem.backend_policy.requested_backend,
            resolved_backend,
            execution_mode: problem.validation_profile.execution_mode,
            material_field_plans,
        },
        backend_plan: BackendPlanIR::FdmFrequencyResponse(FdmFrequencyResponsePlanIR {
            fdm_base,
            elastodynamics: Some(elastodynamics),
            operator: operator.clone(),
            equilibrium: equilibrium.clone(),
            equilibrium_mechanics: certified_eq,
            k_sampling: k_sampling.clone(),
            normalization: *normalization,
            damping_policy: *damping_policy,
            mechanical_damping_policy: *mechanical_damping_policy,
            spin_wave_bc: spin_wave_bc.clone(),
            excitation: excitation.clone(),
            acoustic_drives,
            frequencies_hz: frequencies_hz.clone(),
            solver_policy: solver_policy.clone(),
        }),
        output_plan: OutputPlanIR {
            outputs: crate::sampling::runtime_outputs(problem),
        },
        provenance: ProvenancePlanIR {
            notes: vec![
                "FDM coupled magnon-phonon frequency-response plan (coupled spectral execution active)"
                    .to_string(),
            ],
            ..Default::default()
        },
    })
}

#[cfg(test)]
mod texture_object_space_tests {
    use super::*;

    #[test]
    fn grid_sample_points_uses_the_shared_object_frame_transform() {
        let points = grid_sample_points(
            [1, 1, 1],
            [2.0, 2.0, 2.0],
            [10.0, -4.0, 2.0],
            [11.0, -3.0, 3.0],
            None,
        );
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].position_world, [11.0, -3.0, 3.0]);
        assert_eq!(points[0].position_object, [0.0, 0.0, 0.0]);
    }
}
