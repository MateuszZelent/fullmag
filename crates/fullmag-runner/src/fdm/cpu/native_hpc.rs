//! Explicit ADR-0032 Native CPU HPC FDM Realization (`fdm_cpu_native_hpc`).
//!
//! Strictly separated from `reference.rs` (`fdm_cpu_reference`) per
//! `docs/adr/0032-fdm-cpu-authority-and-runtime-selection.md`:
//!   - Default `device="cpu"` NEVER silently rewrites to this lane.
//!   - Activated ONLY by explicit request (`FULLMAG_FDM_EXECUTION=fdm_cpu_native_hpc`,
//!     `runtime_metadata.fdm_cpu_realization == "fdm_cpu_native_hpc"`, or
//!     `FULLMAG_MPI_BATCH=1` multi-rank MPI batch execution on CPU).
//!   - Executes mechanical quasistatic & elastodynamics workloads natively in C++17
//!     (`backends/fdm/cpu/elastodynamics/`):
//!       * AVX-512F/DQ 64x8x8 brick-blocked staggered Virieux stencils (guarded by
//!         runtime CPUID dispatch with algebraically identical portable fallback),
//!       * OpenMP NUMA First-Touch + deterministic Kahan-Babuska block-tree reductions
//!         guaranteeing `OMP_NUM_THREADS=1` vs `4` parity `< 1e-15`,
//!       * Intel oneMKL PARDISO (`Fullmag::MklGnuThread`, strictly GNU `libgomp.so`,
//!         ZERO `libiomp5.so`) for In-Core (`mkl_pardiso_incore`) & NVMe OOC
//!         (`mkl_pardiso_ooc`) with exact multi-component 3-2-1 RBM pinning,
//!       * OpenMPI 2D column decomposition `(Px x Py x 1)` with halo width `g in {1, 2}`
//!         and simultaneous 8-neighbor non-blocking exchange overlapped with interior
//!         computation.
//!   - Enforces External Audit §3 P0.1 save-list invariance by construction
//!     (readback via non-mutating `fullmag_fdm_cpu_hpc_copy_mech_field_f64_v1`) and
//!     fails closed for unsupported features (live callbacks, terminal replay,
//!     single precision, `Lebedev4Grid`, `Abm3`, `ImplicitHht`).

use std::time::Instant;

use fullmag_ir::{
    AxisBoundary, ExecutionPrecision, FdmElastodynamicsPlanIR, FdmMechanicalLayoutIR,
    FdmMechanicalModeIR, FdmMultilayerPlanIR, FdmPlanIR, IntegratorChoice, OutputIR,
    RelaxationAlgorithmIR, StageCompletionIR,
};

use crate::artifact_pipeline::{ArtifactPipelineSender, ArtifactRecorder};
use crate::relaxation::{
    llg_overdamped_uses_pure_damping, resolve_stage_completion, RelaxationCompletionMetrics,
    RelaxationEnergyPlateauWindow, RelaxationTorqueConfirmation,
};
use crate::types::{
    ExecutedRun, ExecutionProvenance, FdmCpuNativeHpcProvenance, FieldSnapshot, LiveStepConsumer,
    RunError, RunResult, RunStatus, StepAction, StepStats, StepUpdate,
};

/// Reject interfaces that the native mechanical multilayer path cannot apply.
pub(crate) fn validate_native_multilayer_interfaces(plan: &FdmMultilayerPlanIR) -> Result<(), RunError> {
    let unsupported = if !plan.interlayer_couplings.is_empty() {
        Some("interlayer_couplings")
    } else if !plan.exchange_bias_interfaces.is_empty() {
        Some("exchange_bias_interfaces")
    } else if !plan.interfacial_anisotropies.is_empty() {
        Some("interfacial_anisotropies")
    } else if plan.mtj_transport.is_some() {
        Some("mtj_transport")
    } else if plan.mtj_circuit.is_some() {
        Some("mtj_circuit")
    } else {
        None
    };
    if let Some(feature) = unsupported {
        return Err(RunError {
            message: format!(
                "UnsupportedCapability(\"fdm_cpu_native_hpc_multilayer_interfaces_unsupported\"): {feature} is not wired for mechanical multilayer execution; use fdm_cpu_reference"
            ),
        });
    }
    Ok(())
}

#[cfg(any(feature = "cuda", feature = "fdm-native-cpu"))]
mod native_impl {
    use super::*;
    use crate::schedules::{mechanical_stage_end, next_coupled_step, reduced_mechanical_step, FieldScheduleClock};
    use std::ffi::{CStr, CString};

    use fullmag_engine::fdm::cpu::elastodynamics::absorbers_and_drives::{
        compile_time_envelope, CompiledAcousticDrive, CompiledTimeEnvelope,
    };
    use fullmag_engine::fdm::cpu::elastodynamics::staggered_grid::CellMagneticAnisotropy;
    use fullmag_engine::{
        dot, normalized, scale, sub, AxisBoundary as EngineAxisBoundary, CellSize,
        CubicAnisotropyConfig, EffectiveFieldTerms, ExchangeLlgProblem, ExchangeLlgState,
        FdmBoundaryPolicy, FdmCpuElastodynamicsEngine, FftWorkspace, GridShape, LlgConfig,
        MaterialParameters, MechanicalEnergySummary, MultilayerMagneticMapping,
        SingleGridMagneticMapping, TimeIntegrator, UniaxialAnisotropyConfig, Vector3, MU0,
    };
    use fullmag_fdm_sys as ffi;
    use fullmag_ir::{
        parse_mechanical_surface_spec, AnisotropyReferenceIR, ElectricBoundaryConditionIR,
        FdmMechanicalSolverKindIR, MagnetostrictionLawIR, MechanicalBoundaryConditionIR,
        MechanicalDampingIR, TimeEnvelopeExtrapolationIR, TimeEnvelopeIR,
        TimeEnvelopeInterpolationIR,
    };

    const BC_KIND_LYSMER_KUHLEMEYER: u32 = 7;
    const BC_KIND_PRESCRIBED_DISP: u32 = 8;

    #[allow(dead_code)]
    #[derive(Debug, Clone, serde::Deserialize)]
    struct NativeRuntimeInfoJson {
        resolved_realization: String,
        resolved_linear_solver: String,
        simd_isa: String,
        avx512_supported: bool,
        brick_tile: [u32; 3],
        omp_max_threads: u32,
        proc_maps_has_libgomp: bool,
        proc_maps_has_libiomp5: bool,
        mkl_mtype: i64,
        mkl_ooc_mode: i64,
        mkl_iparm_23: i64,
        mkl_iparm_24: i64,
        mkl_iparm_59: i64,
        mkl_csr_storage: String,
        n_dof: u32,
        rbm_modes: u32,
        mpi_world_size: i32,
        mpi_rank: i32,
        mpi_grid: [i32; 3],
        mpi_halo_width: i32,
    }

    #[allow(dead_code)]
    #[derive(Debug, Clone, serde::Deserialize)]
    struct NativeMpiParityJson {
        mpi_ranks: i32,
        mpi_grid: [i32; 3],
        halo_width: i32,
        global_n_dof: u64,
        sum_owned_dofs: u64,
        global_active_cells: u64,
        sum_owned_cells: u64,
        min_interior_cells_per_rank: u64,
        min_theta_c_interface: f64,
        rel_u_diff: f64,
        rel_v_diff: f64,
        rel_e_el_diff: f64,
        rel_e_kin_diff: f64,
        rel_e_mel_diff: f64,
        rel_residual_diff: f64,
        rel_force_balance_diff: f64,
    }

    /// Owned backing storage for `fullmag_fdm_piezo_desc_v1` FFI marshaling (shared across
    /// CPU Native HPC, CUDA GPU, and 3D Harmonic Balance spectral lanes).
    pub(crate) struct PackedPiezoFfi {
        materials: Vec<ffi::fullmag_fdm_piezo_material_v1>,
        electric_bcs: Vec<ffi::fullmag_fdm_electric_bc_desc_v1>,
        env_times_s: Vec<f64>,
        env_values: Vec<f64>,
        floating_electrode_count: u32,
        gauss_solver_policy: u32,
        gauss_rel_tol: f64,
        gauss_abs_tol: f64,
    }

    impl PackedPiezoFfi {
        pub(crate) fn as_ffi(&self) -> ffi::fullmag_fdm_piezo_desc_v1 {
            ffi::fullmag_fdm_piezo_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_PIEZOELECTRIC_ABI_V1,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_piezo_desc_v1>() as u32,
                material_count: self.materials.len() as u32,
                electric_bc_count: self.electric_bcs.len() as u32,
                floating_electrode_count: self.floating_electrode_count,
                gauss_solver_policy: self.gauss_solver_policy,
                gauss_rel_tol: self.gauss_rel_tol,
                gauss_abs_tol: self.gauss_abs_tol,
                materials: if self.materials.is_empty() {
                    std::ptr::null()
                } else {
                    self.materials.as_ptr()
                },
                electric_bcs: if self.electric_bcs.is_empty() {
                    std::ptr::null()
                } else {
                    self.electric_bcs.as_ptr()
                },
                env_times_s: if self.env_times_s.is_empty() {
                    std::ptr::null()
                } else {
                    self.env_times_s.as_ptr()
                },
                env_values: if self.env_values.is_empty() {
                    std::ptr::null()
                } else {
                    self.env_values.as_ptr()
                },
                env_table_len: self.env_times_s.len() as u64,
            }
        }
    }

    fn encode_piezo_envelope(
        env_opt: Option<&TimeEnvelopeIR>,
        tbl_t: &mut Vec<f64>,
        tbl_v: &mut Vec<f64>,
    ) -> Result<(u32, u32, u32, u32, [f64; 4]), RunError> {
        let Some(env_ir) = env_opt else {
            return Ok((0, 0, 0, 0, [0.0; 4]));
        };
        let compiled = compile_time_envelope(env_ir).map_err(|e| RunError {
            message: format!("compiling piezoelectric electric BC time envelope failed: {e}"),
        })?;
        let mut kind = 0u32;
        let mut table_offset = 0u32;
        let mut table_count = 0u32;
        let mut interp_extrap = 0u32;
        let mut params = [0.0_f64; 4];
        match compiled {
            CompiledTimeEnvelope::Inline(TimeEnvelopeIR::Constant { value }) => {
                kind = 1;
                params[0] = value;
            }
            CompiledTimeEnvelope::Inline(TimeEnvelopeIR::Sinusoidal {
                amplitude,
                frequency_hz,
                phase_rad,
                offset,
            }) => {
                kind = 2;
                params = [amplitude, frequency_hz, phase_rad, offset];
            }
            CompiledTimeEnvelope::Inline(TimeEnvelopeIR::Pulse {
                amplitude,
                t_on_s,
                t_off_s,
            }) => {
                kind = 3;
                params = [amplitude, t_on_s, t_off_s, 0.0];
            }
            CompiledTimeEnvelope::Inline(TimeEnvelopeIR::PiecewiseLinear { points }) => {
                kind = 4;
                table_offset = tbl_t.len() as u32;
                table_count = points.len() as u32;
                for pt in points {
                    tbl_t.push(pt.time_s);
                    tbl_v.push(pt.value);
                }
            }
            CompiledTimeEnvelope::Inline(TimeEnvelopeIR::Sinc {
                amplitude,
                center_s,
                bandwidth_hz,
                offset,
            }) => {
                kind = 5;
                params = [amplitude, center_s, bandwidth_hz, offset];
            }
            CompiledTimeEnvelope::Inline(TimeEnvelopeIR::Tabulated { .. }) => {
                kind = 0;
            }
            CompiledTimeEnvelope::Tabulated {
                points,
                interpolation,
                extrapolation,
            } => {
                kind = 6;
                let interp_mode: u32 = match interpolation {
                    TimeEnvelopeInterpolationIR::Linear => 0,
                    TimeEnvelopeInterpolationIR::Previous => 1,
                };
                let extrap_mode: u32 = match extrapolation {
                    TimeEnvelopeExtrapolationIR::Zero => 0,
                    TimeEnvelopeExtrapolationIR::Hold => 1,
                    TimeEnvelopeExtrapolationIR::Error => 2,
                };
                interp_extrap = (extrap_mode << 16) | (interp_mode & 0xFFFF);
                table_offset = tbl_t.len() as u32;
                table_count = points.len() as u32;
                for (t, v) in points {
                    tbl_t.push(t);
                    tbl_v.push(v);
                }
            }
        }
        Ok((kind, table_offset, table_count, interp_extrap, params))
    }

    pub(crate) fn pack_piezo_ffi_desc(
        elasto: &FdmElastodynamicsPlanIR,
    ) -> Result<PackedPiezoFfi, RunError> {
        let mut materials = Vec::with_capacity(elasto.materials_voigt_lab.len());
        for row in &elasto.materials_voigt_lab {
            if let Some(pz) = row.piezoelectric.as_ref() {
                let mut e_flat = [0.0_f64; 18];
                for r in 0..3 {
                    for c in 0..6 {
                        e_flat[r * 6 + c] = pz.e_voigt_lab_c_per_m2[r][c];
                    }
                }
                materials.push(ffi::fullmag_fdm_piezo_material_v1 {
                    piezo_active: 1,
                    reserved0: 0,
                    e_voigt_lab_c_m2: e_flat,
                    epsilon_s_lab_upper: pz.epsilon_s_lab_upper_f_per_m,
                    free_charge_density_c_m3: pz.free_charge_density_c_per_m3,
                });
            } else {
                materials.push(ffi::fullmag_fdm_piezo_material_v1 {
                    piezo_active: 0,
                    reserved0: 0,
                    e_voigt_lab_c_m2: [0.0; 18],
                    epsilon_s_lab_upper: [0.0; 6],
                    free_charge_density_c_m3: 0.0,
                });
            }
        }

        let mut electric_bcs = Vec::with_capacity(elasto.electric_bcs.len());
        let mut env_times_s = Vec::<f64>::new();
        let mut env_values = Vec::<f64>::new();
        let mut max_float_count = elasto.floating_electrode_count;

        for bc_plan in &elasto.electric_bcs {
            let (owner_opt, selector) =
                parse_mechanical_surface_spec(&bc_plan.surface).map_err(|e| RunError {
                    message: format!("invalid electric BC surface '{}': {e}", bc_plan.surface),
                })?;
            let mut face_mask = 0u32;
            for (slot, &on) in selector.faces.iter().enumerate() {
                if on {
                    face_mask |= 1u32 << slot;
                }
            }
            let mat_id_zero_based: u32 = if let Some(mid) = bc_plan.material_id {
                if mid >= 1 {
                    (mid - 1) as u32
                } else {
                    u32::MAX
                }
            } else if let Some(oid) = bc_plan.object_id.as_deref().or(owner_opt) {
                elasto
                    .materials_voigt_lab
                    .iter()
                    .find(|m| m.object_id == oid || m.geometry_name == oid)
                    .map_or(u32::MAX, |m| m.material_id.saturating_sub(1) as u32)
            } else {
                u32::MAX
            };

            let mut desc = ffi::fullmag_fdm_electric_bc_desc_v1 {
                kind: ffi::FULLMAG_FDM_ELECTRIC_BC_OPEN_CIRCUIT,
                face_mask,
                material_id: mat_id_zero_based,
                electrode_index: bc_plan.electrode_index.unwrap_or(0),
                finger_pairs: 0,
                bipolar: 0,
                env_kind: 0,
                env_table_offset: 0,
                env_table_count: 0,
                env_interp_extrap: 0,
                voltage_v: 0.0,
                voltage_phasor_re_im: [0.0, 0.0],
                total_charge_c: 0.0,
                center_m: [0.0; 3],
                direction_unit: [1.0, 0.0, 0.0],
                pitch_m: 0.0,
                metallization_ratio: 0.5,
                aperture_m: 0.0,
                frequency_hz: 0.0,
                phase_rad: 0.0,
                env_params: [0.0; 4],
            };

            match &bc_plan.bc {
                ElectricBoundaryConditionIR::OpenCircuit { .. } => {
                    desc.kind = ffi::FULLMAG_FDM_ELECTRIC_BC_OPEN_CIRCUIT;
                }
                ElectricBoundaryConditionIR::Grounded { .. } => {
                    desc.kind = ffi::FULLMAG_FDM_ELECTRIC_BC_GROUNDED;
                }
                ElectricBoundaryConditionIR::DirichletPotential {
                    voltage_v,
                    voltage_phasor_v,
                    envelope,
                    ..
                } => {
                    desc.kind = ffi::FULLMAG_FDM_ELECTRIC_BC_DIRICHLET_POTENTIAL;
                    desc.voltage_v = *voltage_v;
                    desc.voltage_phasor_re_im = voltage_phasor_v.unwrap_or([*voltage_v, 0.0]);
                    let (ek, off, cnt, ie, params) = encode_piezo_envelope(
                        envelope.as_ref(),
                        &mut env_times_s,
                        &mut env_values,
                    )?;
                    desc.env_kind = ek;
                    desc.env_table_offset = off;
                    desc.env_table_count = cnt;
                    desc.env_interp_extrap = ie;
                    desc.env_params = params;
                }
                ElectricBoundaryConditionIR::FloatingElectrode {
                    total_charge_c, ..
                } => {
                    desc.kind = ffi::FULLMAG_FDM_ELECTRIC_BC_FLOATING_ELECTRODE;
                    desc.total_charge_c = *total_charge_c;
                    max_float_count = max_float_count.max(desc.electrode_index.saturating_add(1));
                }
                ElectricBoundaryConditionIR::IdtVoltageDrive {
                    center_m,
                    direction,
                    pitch_m,
                    finger_pairs,
                    metallization_ratio,
                    aperture_m,
                    voltage_amplitude_v,
                    voltage_phasor_v,
                    frequency_hz,
                    phase_rad,
                    bipolar,
                    envelope,
                    ..
                } => {
                    desc.kind = ffi::FULLMAG_FDM_ELECTRIC_BC_IDT_VOLTAGE;
                    desc.center_m = *center_m;
                    let dn = (direction[0] * direction[0]
                        + direction[1] * direction[1]
                        + direction[2] * direction[2])
                        .sqrt();
                    desc.direction_unit = if dn > 1.0e-30 {
                        [direction[0] / dn, direction[1] / dn, direction[2] / dn]
                    } else {
                        [1.0, 0.0, 0.0]
                    };
                    desc.pitch_m = *pitch_m;
                    desc.finger_pairs = *finger_pairs;
                    desc.metallization_ratio = *metallization_ratio;
                    desc.aperture_m = *aperture_m;
                    desc.voltage_v = *voltage_amplitude_v;
                    desc.voltage_phasor_re_im = voltage_phasor_v.unwrap_or([
                        voltage_amplitude_v * phase_rad.cos(),
                        voltage_amplitude_v * phase_rad.sin(),
                    ]);
                    desc.frequency_hz = *frequency_hz;
                    desc.phase_rad = *phase_rad;
                    desc.bipolar = u32::from(*bipolar);
                    let (ek, off, cnt, ie, params) = encode_piezo_envelope(
                        envelope.as_ref(),
                        &mut env_times_s,
                        &mut env_values,
                    )?;
                    desc.env_kind = ek;
                    desc.env_table_offset = off;
                    desc.env_table_count = cnt;
                    desc.env_interp_extrap = ie;
                    desc.env_params = params;
                }
            }
            electric_bcs.push(desc);
        }

        let gauss_solver_policy = match elasto.requested_linear_solver {
            FdmMechanicalSolverKindIR::DirectCudssMkl => ffi::FULLMAG_FDM_PIEZO_GAUSS_SOLVER_DIRECT,
            FdmMechanicalSolverKindIR::GeometricMg
            | FdmMechanicalSolverKindIR::SpectralZThomasPcg => {
                ffi::FULLMAG_FDM_PIEZO_GAUSS_SOLVER_PCG
            }
            _ => ffi::FULLMAG_FDM_PIEZO_GAUSS_SOLVER_AUTO,
        };
        let gauss_rel_tol = elasto
            .picard_tolerance
            .map_or(1.0e-12, |t| t.clamp(1.0e-15, 1.0e-12));

        Ok(PackedPiezoFfi {
            materials,
            electric_bcs,
            env_times_s,
            env_values,
            floating_electrode_count: max_float_count,
            gauss_solver_policy,
            gauss_rel_tol,
            gauss_abs_tol: 1.0e-15,
        })
    }

    pub(super) struct NativeCpuHpcHandle {
        raw: *mut ffi::fullmag_fdm_cpu_hpc_backend,
        n_cells: usize,
        dt_mech_s: f64,
        has_any_barnett: bool,
        has_piezoelectricity: bool,
    }

    impl Drop for NativeCpuHpcHandle {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe {
                    ffi::fullmag_fdm_cpu_hpc_backend_destroy_v1(self.raw);
                }
                self.raw = std::ptr::null_mut();
            }
        }
    }

    pub(super) fn with_elastodynamics_ffi_descs_impl<R, F>(
        elasto: &FdmElastodynamicsPlanIR,
        single_plan: Option<&FdmPlanIR>,
        ml_plan: Option<&FdmMultilayerPlanIR>,
        cb: F,
    ) -> Result<R, RunError>
    where
        F: FnOnce(
            &ffi::fullmag_fdm_elastodynamics_desc_v1,
            &ffi::fullmag_fdm_elastodynamics_ext_desc_v1,
            FdmCpuElastodynamicsEngine,
        ) -> Result<R, RunError>,
    {
            crate::fdm::ensure_native_thermal_stresses(elasto)?;
            if elasto.layout == FdmMechanicalLayoutIR::Lebedev4Grid {
                return Err(RunError {
                    message: "UnsupportedCapability(\"fdm_cpu_native_hpc_lebedev4_unsupported\"): Lebedev4Grid mechanical layout is not supported on fdm_cpu_native_hpc".to_string(),
                });
            }
            if elasto.mode == FdmMechanicalModeIR::ImplicitHht {
                return Err(RunError {
                    message: "UnsupportedCapability(\"fdm_cpu_native_hpc_implicit_hht_unsupported\"): ImplicitHht is not enabled on fdm_cpu_native_hpc; use Quasistatic, VerletSubcycled, or ImexZHevi".to_string(),
                });
            }
            let periodic_axes = if let Some(sp) = single_plan {
                match sp.periodicity.as_ref() {
                    Some(p) => [p.is_periodic(0), p.is_periodic(1), p.is_periodic(2)],
                    None => [false, false, false],
                }
            } else if let Some(mp) = ml_plan {
                match mp.periodicity.as_ref() {
                    Some(p) => [p.is_periodic(0), p.is_periodic(1), p.is_periodic(2)],
                    None => [false, false, false],
                }
            } else {
                [false, false, false]
            };

            // Setup-time topology/ABL/drive compiler matching Task 7 & Task 8 bit-for-bit.
            let engine = FdmCpuElastodynamicsEngine::new(elasto, periodic_axes).map_err(|err| {
                RunError {
                    message: format!("fdm_cpu_native_hpc setup topology build failed: {err}"),
                }
            })?;

            let n_cells = engine.grid.cell_count();
            let n_mats = elasto.materials_voigt_lab.len();

            let (single_ani_default, single_ms_default) = if let Some(sp) = single_plan {
                let cubic_rot = match (
                    sp.material.cubic_anisotropy_axis1,
                    sp.material.cubic_anisotropy_axis2,
                ) {
                    (Some(a1), Some(a2)) => CellMagneticAnisotropy::rotation_from_two_axes(a1, a2),
                    _ => CellMagneticAnisotropy::identity_axes(),
                };
                (
                    CellMagneticAnisotropy {
                        ms: sp.material.saturation_magnetisation,
                        ku1: sp.material.uniaxial_anisotropy_ku1.unwrap_or(0.0),
                        anis_u: sp.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
                        kc1: sp.material.cubic_anisotropy_kc1.unwrap_or(0.0),
                        cubic_rot,
                    },
                    sp.material.saturation_magnetisation,
                )
            } else {
                (CellMagneticAnisotropy::default(), 0.0)
            };

            let mut abi_mats = Vec::with_capacity(n_mats);
            let mut mat_ms = Vec::with_capacity(n_mats);
            let mut mat_beta_k = Vec::with_capacity(n_mats);
            let mut mat_alpha_z = Vec::with_capacity(n_mats);
            let mut mat_alpha_kv_z = Vec::with_capacity(n_mats);
            let mut mat_delta_kc1_ms = Vec::with_capacity(n_mats);
            let mut mat_theta_c = Vec::with_capacity(n_mats);
            let mut mat_crystal_rot = Vec::with_capacity(9 * n_mats);
            let mut mat_mel_law_kind = Vec::with_capacity(n_mats);
            let mut mat_b3 = Vec::with_capacity(n_mats);
            let mut mat_b4 = Vec::with_capacity(n_mats);
            let mut mat_iso_b = Vec::with_capacity(n_mats);
            let mut mat_include_rotation = Vec::with_capacity(n_mats);
            let mut mat_is_ferromagnet = Vec::with_capacity(n_mats);
            let mut mat_aniso_ref_stress_free = Vec::with_capacity(n_mats);
            let mut mat_thermal_bath = Vec::with_capacity(n_mats);
            let mut mat_ku1 = Vec::with_capacity(n_mats);
            let mut mat_ku2 = Vec::with_capacity(n_mats);
            let mut mat_u_axis = Vec::with_capacity(3 * n_mats);
            let mut mat_kc1 = Vec::with_capacity(n_mats);
            let mut mat_kc2 = Vec::with_capacity(n_mats);
            let mut mat_kc3 = Vec::with_capacity(n_mats);
            let mut mat_c1 = Vec::with_capacity(3 * n_mats);
            let mut mat_c2 = Vec::with_capacity(3 * n_mats);
            let mut mat_c3 = Vec::with_capacity(3 * n_mats);
            let mut mat_has_uniaxial = Vec::with_capacity(n_mats);
            let mut mat_has_cubic = Vec::with_capacity(n_mats);

            for (idx, row) in elasto.materials_voigt_lab.iter().enumerate() {
                let ed = &engine.grid.materials[idx];
                let mut eta_upper = [0.0_f64; 21];
                let mut k = 0usize;
                for i in 0..6 {
                    for j in i..6 {
                        eta_upper[k] = ed.eta_lab[i][j];
                        k += 1;
                    }
                }
                let beta_k = match &row.damping {
                    MechanicalDampingIR::Rayleigh { beta_r_s, .. } => *beta_r_s,
                    _ => 0.0,
                };
                let (mel_kind, b_mel_sym, b3, b4) = match &row.magnetostriction_law {
                    None => (0u8, [0.0_f64; 6], 0.0, 0.0),
                    Some(MagnetostrictionLawIR::Cubic { b1, b2, .. }) => {
                        (1u8, [*b1, *b2, 0.0, 0.0, 0.0, 0.0], 0.0, 0.0)
                    }
                    Some(MagnetostrictionLawIR::Isotropic { lambda_s, .. }) => {
                        (2u8, [*lambda_s, 0.0, 0.0, 0.0, 0.0, 0.0], 0.0, 0.0)
                    }
                    Some(MagnetostrictionLawIR::Hexagonal {
                        b1_pa,
                        b2_pa,
                        b3_pa,
                        b4_pa,
                        ..
                    }) => (3u8, [*b1_pa, *b2_pa, *b3_pa, *b4_pa, 0.0, 0.0], *b3_pa, *b4_pa),
                };
                let mut rot_flat = [0.0_f64; 9];
                for r in 0..3 {
                    for c in 0..3 {
                        rot_flat[3 * r + c] = row.crystal_rotation_so3[r][c];
                    }
                }
                abi_mats.push(ffi::fullmag_fdm_elastic_material_v1 {
                    density_kg_m3: row.density_kg_m3,
                    c_voigt_upper_pa: row.stiffness_voigt_lab_upper_pa,
                    eta_voigt_upper_pas: eta_upper,
                    rayleigh_gamma_inv_s: ed.rayleigh_mass_damping,
                    b_mel_sym_pa: b_mel_sym,
                    crystal_rot_row_major: rot_flat,
                    symmetry_class: 0,
                    reserved0: 0,
                });

                let (ms_val, ani_val) = if let Some(mp) = ml_plan {
                    let matched = mp.layers.iter().find(|layer| {
                        layer.object_id == row.object_id || layer.magnet_name == row.geometry_name
                    });
                    if let Some(layer) = matched {
                        let cubic_rot = match (
                            layer.material.cubic_anisotropy_axis1,
                            layer.material.cubic_anisotropy_axis2,
                        ) {
                            (Some(a1), Some(a2)) => {
                                CellMagneticAnisotropy::rotation_from_two_axes(a1, a2)
                            }
                            _ => CellMagneticAnisotropy::identity_axes(),
                        };
                        (
                            layer.material.saturation_magnetisation,
                            CellMagneticAnisotropy {
                                ms: layer.material.saturation_magnetisation,
                                ku1: layer.material.uniaxial_anisotropy_ku1.unwrap_or(0.0),
                                anis_u: layer.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
                                kc1: layer.material.cubic_anisotropy_kc1.unwrap_or(0.0),
                                cubic_rot,
                            },
                        )
                    } else {
                        (0.0, CellMagneticAnisotropy::default())
                    }
                } else if row.is_ferromagnet {
                    (single_ms_default, single_ani_default)
                } else {
                    (0.0, CellMagneticAnisotropy::default())
                };

                mat_ms.push(ms_val);
                mat_beta_k.push(beta_k);
                mat_alpha_z.push(row.alpha_z.max(1.0));
                mat_alpha_kv_z.push(row.alpha_kv_z.max(2.0));
                // Planner (fdm.rs) already folded delta_kc1_ms_j_m3 into cubic_anisotropy_kc1
                // for stress_free ferromagnets; pass 0.0 here (matching spectral.rs) to prevent 2x double-counting.
                mat_delta_kc1_ms.push(0.0);
                mat_theta_c.push(row.theta_c);
                mat_crystal_rot.extend_from_slice(&rot_flat);
                mat_mel_law_kind.push(mel_kind);
                mat_b3.push(b3);
                mat_b4.push(b4);
                mat_iso_b.push(ed.iso_b_pa);
                mat_include_rotation.push(if row.include_lattice_rotation { 1 } else { 0 });
                let stationary = elasto.stationary_magnetic_materials.contains(&row.material_id);
                mat_is_ferromagnet.push(if !row.is_ferromagnet { 0 } else if stationary {
                    1 | ffi::FULLMAG_FDM_MAGNETIC_MATERIAL_STATIONARY
                } else { 1 });
                mat_aniso_ref_stress_free.push(
                    if row.anisotropy_reference == AnisotropyReferenceIR::StressFree {
                        1
                    } else {
                        0
                    },
                );
                mat_thermal_bath.push(if row.thermal_bath_enabled { 1 } else { 0 });
                mat_ku1.push(ani_val.ku1);
                mat_ku2.push(0.0);
                mat_u_axis.extend_from_slice(&ani_val.anis_u);
                mat_kc1.push(ani_val.kc1);
                mat_kc2.push(0.0);
                mat_kc3.push(0.0);
                mat_c1.extend_from_slice(&[
                    ani_val.cubic_rot[0][0],
                    ani_val.cubic_rot[1][0],
                    ani_val.cubic_rot[2][0],
                ]);
                mat_c2.extend_from_slice(&[
                    ani_val.cubic_rot[0][1],
                    ani_val.cubic_rot[1][1],
                    ani_val.cubic_rot[2][1],
                ]);
                mat_c3.extend_from_slice(&[
                    ani_val.cubic_rot[0][2],
                    ani_val.cubic_rot[1][2],
                    ani_val.cubic_rot[2][2],
                ]);
                mat_has_uniaxial.push(if ani_val.ku1.abs() > 0.0 { 1 } else { 0 });
                mat_has_cubic.push(if ani_val.kc1.abs() > 0.0 { 1 } else { 0 });
            }

            let domain_mask: Vec<u8> = elasto
                .material_id_mask
                .iter()
                .map(|&m| if m > 0 { 1u8 } else { 0u8 })
                .collect();
            let material_id_u8: Vec<u8> = elasto
                .material_id_mask
                .iter()
                .map(|&m| m.min(255) as u8)
                .collect();

            let mut abi_bcs = Vec::new();
            let mut bc_kind_override = Vec::new();
            let mut bc_pml_width_m = Vec::new();
            let mut bc_vec_values = Vec::new();
            let mut bc_impedance_vals = Vec::new();
            let mut bc_faces_mask = Vec::new();
            let mut bc_owner_material_id = Vec::new();

            let resolve_owner_mat = |owner_obj_id: Option<&str>, owner_prefix: Option<&str>| -> u32 {
                if let Some(oid) = owner_obj_id {
                    if let Some(m) = elasto
                        .materials_voigt_lab
                        .iter()
                        .find(|m| m.object_id == oid || m.geometry_name == oid)
                    {
                        return m.material_id as u32;
                    }
                }
                if let Some(pref) = owner_prefix {
                    if let Some(m) = elasto
                        .materials_voigt_lab
                        .iter()
                        .find(|m| m.object_id == pref || m.geometry_name == pref)
                    {
                        return m.material_id as u32;
                    }
                }
                0
            };

            for bc_plan in &elasto.boundary_conditions {
                match &bc_plan.bc {
                    MechanicalBoundaryConditionIR::Periodic { .. } => {}
                    MechanicalBoundaryConditionIR::AdeCfsPml {
                        faces,
                        width_m,
                        target_reflection,
                        f0_hz,
                    } => {
                        for token in faces {
                            let (prefix, selector) = parse_mechanical_surface_spec(token)
                                .map_err(|error| RunError { message: error })?;
                            let owner = resolve_owner_mat(bc_plan.object_id.as_deref(), prefix);
                            let fmask = selector.faces.map(u8::from);
                            let first_face = fmask.iter().position(|&enabled| enabled != 0).unwrap_or(0) as u32;
                            abi_bcs.push(ffi::fullmag_fdm_mech_bc_desc_v1 {
                                face_id: first_face,
                                kind: ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_ADE_CFS_PML,
                                absorber_cells: 0,
                                drive_expr_id: 0,
                                target_reflection: *target_reflection,
                                cfs_f0_hz: *f0_hz,
                                prescribed_value: [0.0; 3],
                            });
                            bc_kind_override.push(
                                ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_ADE_CFS_PML as u32,
                            );
                            bc_pml_width_m.push(*width_m);
                            bc_vec_values.extend_from_slice(&[0.0, 0.0, 0.0]);
                            bc_impedance_vals.extend_from_slice(&[0.0, 0.0]);
                            bc_faces_mask.extend_from_slice(&fmask);
                            bc_owner_material_id.push(owner);
                        }
                    }
                    other => {
                        let (surface_str, abi_kind, override_kind, vec3) = match other {
                            MechanicalBoundaryConditionIR::TractionFree { surface } => (
                                surface.as_str(),
                                ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_TRACTION_FREE,
                                ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_TRACTION_FREE
                                    as u32,
                                [0.0; 3],
                            ),
                            MechanicalBoundaryConditionIR::Clamped { surface } => (
                                surface.as_str(),
                                ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_CLAMPED,
                                ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_CLAMPED as u32,
                                [0.0; 3],
                            ),
                            MechanicalBoundaryConditionIR::PrescribedDisplacement {
                                surface,
                                u,
                            } => (
                                surface.as_str(),
                                ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_CLAMPED,
                                BC_KIND_PRESCRIBED_DISP,
                                *u,
                            ),
                            MechanicalBoundaryConditionIR::PrescribedTraction { surface, t } => (
                                surface.as_str(),
                                ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_TRACTION_DRIVE,
                                ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_TRACTION_DRIVE
                                    as u32,
                                *t,
                            ),
                            MechanicalBoundaryConditionIR::RollerSymmetry { surface } => (
                                surface.as_str(),
                                ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_ROLLER_SYM,
                                ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_ROLLER_SYM
                                    as u32,
                                [0.0; 3],
                            ),
                            MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface } => (
                                surface.as_str(),
                                ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_TRACTION_FREE,
                                BC_KIND_LYSMER_KUHLEMEYER,
                                [0.0; 3],
                            ),
                            MechanicalBoundaryConditionIR::Periodic { .. }
                            | MechanicalBoundaryConditionIR::AdeCfsPml { .. } => unreachable!(),
                        };
                        let (owner_prefix, sel) = parse_mechanical_surface_spec(surface_str)
                            .map_err(|msg| RunError { message: msg })?;
                        let mut fmask = [0u8; 6];
                        let mut first_face = 0u32;
                        let mut found = false;
                        for f in 0..6 {
                            if sel.faces[f] || sel.all_exterior {
                                fmask[f] = 1;
                                if !found {
                                    first_face = f as u32;
                                    found = true;
                                }
                            }
                        }
                        let owner = resolve_owner_mat(bc_plan.object_id.as_deref(), owner_prefix);
                        abi_bcs.push(ffi::fullmag_fdm_mech_bc_desc_v1 {
                            face_id: first_face,
                            kind: abi_kind,
                            absorber_cells: 0,
                            drive_expr_id: 0,
                            target_reflection: 0.0,
                            cfs_f0_hz: 0.0,
                            prescribed_value: vec3,
                        });
                        bc_kind_override.push(override_kind);
                        bc_pml_width_m.push(0.0);
                        bc_vec_values.extend_from_slice(&vec3);
                        bc_impedance_vals.extend_from_slice(&[0.0, 0.0]);
                        bc_faces_mask.extend_from_slice(&fmask);
                        bc_owner_material_id.push(owner);
                    }
                }
            }

            let [static_face_force_x, static_face_force_y, static_face_force_z] =
                crate::fdm::native_face_body_forces(&engine.grid);
            let has_static_body_force = static_face_force_x.iter().any(|&v| v != 0.0)
                || static_face_force_y.iter().any(|&v| v != 0.0)
                || static_face_force_z.iter().any(|&v| v != 0.0);

            let has_static_cell_stress =
                engine.grid.prescribed_stress_load.iter().any(|&v| v != 0.0);
            let mut static_cell_stress_voigt = Vec::new();
            if has_static_cell_stress {
                static_cell_stress_voigt.resize(6 * n_cells, 0.0);
                for c in 0..n_cells {
                    if engine.grid.material_id_mask[c] > 0 {
                        for comp in 0..6 {
                            static_cell_stress_voigt[6 * c + comp] =
                                -engine.grid.prescribed_stress_load[comp];
                        }
                    }
                }
            }

            // Compile acoustic drives (matching Task 8 binding identically)
            let mut drive_meta = Vec::<ffi::fullmag_fdm_drive_meta_v1>::new();
            let mut drive_table_t = Vec::<f64>::new();
            let mut drive_table_v = Vec::<f64>::new();
            let mut drive_face_entries = Vec::<ffi::fullmag_fdm_drive_face_entry_v1>::new();
            let mut drive_ghost_entries = Vec::<ffi::fullmag_fdm_drive_ghost_entry_v1>::new();
            let mut drive_cell_entries = Vec::<ffi::fullmag_fdm_drive_cell_entry_v1>::new();

            let encode_envelope = |env: Option<&CompiledTimeEnvelope>,
                                   meta: &mut ffi::fullmag_fdm_drive_meta_v1,
                                   tbl_t: &mut Vec<f64>,
                                   tbl_v: &mut Vec<f64>| {
                let Some(e) = env else {
                    meta.env_kind = 0;
                    return;
                };
                match e {
                    CompiledTimeEnvelope::Inline(TimeEnvelopeIR::Constant { value }) => {
                        meta.env_kind = 1;
                        meta.env_p0 = *value;
                    }
                    CompiledTimeEnvelope::Inline(TimeEnvelopeIR::Sinusoidal {
                        amplitude,
                        frequency_hz,
                        phase_rad,
                        offset,
                    }) => {
                        meta.env_kind = 2;
                        meta.env_p0 = *amplitude;
                        meta.env_p1 = *frequency_hz;
                        meta.env_p2 = *phase_rad;
                        meta.env_p3 = *offset;
                    }
                    CompiledTimeEnvelope::Inline(TimeEnvelopeIR::Pulse {
                        amplitude,
                        t_on_s,
                        t_off_s,
                    }) => {
                        meta.env_kind = 3;
                        meta.env_p0 = *amplitude;
                        meta.env_p1 = *t_on_s;
                        meta.env_p2 = *t_off_s;
                    }
                    CompiledTimeEnvelope::Inline(TimeEnvelopeIR::PiecewiseLinear { points }) => {
                        meta.env_kind = 4;
                        meta.table_offset = tbl_t.len() as u32;
                        meta.table_count = points.len() as u32;
                        for pt in points {
                            tbl_t.push(pt.time_s);
                            tbl_v.push(pt.value);
                        }
                    }
                    CompiledTimeEnvelope::Inline(TimeEnvelopeIR::Sinc {
                        amplitude,
                        center_s,
                        bandwidth_hz,
                        offset,
                    }) => {
                        meta.env_kind = 5;
                        meta.env_p0 = *amplitude;
                        meta.env_p1 = *center_s;
                        meta.env_p2 = *bandwidth_hz;
                        meta.env_p3 = *offset;
                    }
                    CompiledTimeEnvelope::Inline(TimeEnvelopeIR::Tabulated { .. }) => {
                        meta.env_kind = 0;
                    }
                    CompiledTimeEnvelope::Tabulated {
                        points,
                        interpolation,
                        extrapolation,
                    } => {
                        meta.env_kind = 6;
                        meta.interp_mode = match interpolation {
                            TimeEnvelopeInterpolationIR::Linear => 0,
                            TimeEnvelopeInterpolationIR::Previous => 1,
                        };
                        meta.extrap_mode = match extrapolation {
                            TimeEnvelopeExtrapolationIR::Zero => 0,
                            TimeEnvelopeExtrapolationIR::Hold => 1,
                            TimeEnvelopeExtrapolationIR::Error => 2,
                        };
                        meta.table_offset = tbl_t.len() as u32;
                        meta.table_count = points.len() as u32;
                        for &(t, v) in points {
                            tbl_t.push(t);
                            tbl_v.push(v);
                        }
                    }
                }
            };

            for (d_idx, drv) in engine.drives.drives.iter().enumerate() {
                let d_id = d_idx as u32;
                let mut meta = ffi::fullmag_fdm_drive_meta_v1 {
                    kind: 0,
                    env_kind: 0,
                    interp_mode: 0,
                    extrap_mode: 0,
                    frequency_hz: 0.0,
                    phase_rad: 0.0,
                    t0_s: 0.0,
                    tau_rise_s: 0.0,
                    tau_cool_s: 0.0,
                    env_p0: 0.0,
                    env_p1: 0.0,
                    env_p2: 0.0,
                    env_p3: 0.0,
                    table_offset: 0,
                    table_count: 0,
                };
                match drv {
                    CompiledAcousticDrive::Idt {
                        frequency_hz,
                        phase_rad,
                        envelope,
                        face_forces,
                        ghost_tractions,
                    } => {
                        meta.kind = 0;
                        meta.frequency_hz = *frequency_hz;
                        meta.phase_rad = *phase_rad;
                        encode_envelope(
                            envelope.as_ref(),
                            &mut meta,
                            &mut drive_table_t,
                            &mut drive_table_v,
                        );
                        for &(axis, face_idx, f_n) in face_forces {
                            drive_face_entries.push(ffi::fullmag_fdm_drive_face_entry_v1 {
                                axis,
                                pad0: 0,
                                pad1: 0,
                                drive_idx: d_id,
                                face_idx: face_idx as u32,
                                pad2: 0,
                                re_force_n: f_n,
                                im_force_n: 0.0,
                            });
                        }
                        for &(ghost_idx, tp, tq) in ghost_tractions {
                            drive_ghost_entries.push(ffi::fullmag_fdm_drive_ghost_entry_v1 {
                                drive_idx: d_id,
                                ghost_idx: ghost_idx as u32,
                                re_tp: tp,
                                im_tp: 0.0,
                                re_tq: tq,
                                im_tq: 0.0,
                            });
                        }
                    }
                    CompiledAcousticDrive::ThomsenLaser {
                        t0_s,
                        tau_rise_s,
                        tau_cool_s,
                        cell_stresses,
                    } => {
                        meta.kind = 1;
                        meta.t0_s = *t0_s;
                        meta.tau_rise_s = *tau_rise_s;
                        meta.tau_cool_s = *tau_cool_s;
                        for &(cell_idx, peak_iso_stress_pa) in cell_stresses {
                            drive_cell_entries.push(ffi::fullmag_fdm_drive_cell_entry_v1 {
                                drive_idx: d_id,
                                cell_idx: cell_idx as u32,
                                peak_iso_stress_pa,
                            });
                        }
                    }
                    CompiledAcousticDrive::Harmonic {
                        face_forces,
                        ghost_tractions,
                    } => {
                        meta.kind = 2;
                        meta.frequency_hz = 0.0;
                        for &(axis, face_idx, re_f, im_f) in face_forces {
                            drive_face_entries.push(ffi::fullmag_fdm_drive_face_entry_v1 {
                                axis,
                                pad0: 0,
                                pad1: 0,
                                drive_idx: d_id,
                                face_idx: face_idx as u32,
                                pad2: 0,
                                re_force_n: re_f,
                                im_force_n: im_f,
                            });
                        }
                        for &(ghost_idx, re_tp, im_tp, re_tq, im_tq) in ghost_tractions {
                            drive_ghost_entries.push(ffi::fullmag_fdm_drive_ghost_entry_v1 {
                                drive_idx: d_id,
                                ghost_idx: ghost_idx as u32,
                                re_tp,
                                im_tp,
                                re_tq,
                                im_tq,
                            });
                        }
                    }
                }
                drive_meta.push(meta);
            }

            let abi_mode = match elasto.mode {
                FdmMechanicalModeIR::PrescribedStrain => {
                    ffi::fullmag_fdm_mech_mode::FULLMAG_FDM_MECH_MODE_PRESCRIBED
                }
                FdmMechanicalModeIR::Quasistatic => {
                    ffi::fullmag_fdm_mech_mode::FULLMAG_FDM_MECH_MODE_QUASISTATIC
                }
                FdmMechanicalModeIR::VerletSubcycled => {
                    ffi::fullmag_fdm_mech_mode::FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC
                }
                FdmMechanicalModeIR::ImexZHevi => {
                    ffi::fullmag_fdm_mech_mode::FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI
                }
                FdmMechanicalModeIR::ImplicitHht => {
                    ffi::fullmag_fdm_mech_mode::FULLMAG_FDM_MECH_MODE_IMPLICIT_HHT
                }
            };
            let abi_layout = match elasto.layout {
                FdmMechanicalLayoutIR::Virieux3d | FdmMechanicalLayoutIR::VirieuxSplitAnis => {
                    ffi::fullmag_fdm_mech_layout::FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS
                }
                FdmMechanicalLayoutIR::Lebedev4Grid => {
                    ffi::fullmag_fdm_mech_layout::FULLMAG_FDM_MECH_LAYOUT_LEBEDEV_4GRID
                }
                FdmMechanicalLayoutIR::PlaneStress2D => {
                    ffi::fullmag_fdm_mech_layout::FULLMAG_FDM_MECH_LAYOUT_PLANE_STRESS_2D
                }
            };
            let effective_solver_kind = if elasto.use_mixed_up_incompressible
                && elasto.requested_linear_solver == FdmMechanicalSolverKindIR::Auto
            {
                elasto.resolved_linear_solver
            } else {
                elasto.requested_linear_solver
            };
            let abi_solver = match effective_solver_kind {
                FdmMechanicalSolverKindIR::DirectCudssMkl => {
                    ffi::fullmag_fdm_mech_linear_solver::FULLMAG_FDM_LINEAR_SOLVER_DIRECT_CUDSS_MKL
                }
                FdmMechanicalSolverKindIR::SpectralZThomasPcg => {
                    ffi::fullmag_fdm_mech_linear_solver::FULLMAG_FDM_LINEAR_SOLVER_SPECTRAL_Z_PCG
                }
                FdmMechanicalSolverKindIR::GeometricMg => {
                    ffi::fullmag_fdm_mech_linear_solver::FULLMAG_FDM_LINEAR_SOLVER_GEOMETRIC_MG
                }
                FdmMechanicalSolverKindIR::Auto | FdmMechanicalSolverKindIR::ExplicitOnly => {
                    ffi::fullmag_fdm_mech_linear_solver::FULLMAG_FDM_LINEAR_SOLVER_AUTO
                }
            };

            let linear_tol = elasto.picard_tolerance.unwrap_or(1.0e-12);
            let linear_max_iter = elasto.max_picard_iterations.unwrap_or(2000).max(500);

            let desc = ffi::fullmag_fdm_elastodynamics_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_ABI_V1,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_elastodynamics_desc_v1>() as u32,
                mode: abi_mode,
                layout: abi_layout,
                linear_solver: abi_solver,
                mech_grid: ffi::fullmag_fdm_grid_desc {
                    nx: elasto.mech_grid.cells[0],
                    ny: elasto.mech_grid.cells[1],
                    nz: elasto.mech_grid.cells[2],
                    dx: elasto.mech_cell_m[0],
                    dy: elasto.mech_cell_m[1],
                    dz: elasto.mech_cell_m[2],
                },
                mag_subgrid_offset: elasto.mag_subgrid_offset,
                include_rotational_mel: if elasto.include_lattice_rotation
                    || elasto
                        .materials_voigt_lab
                        .iter()
                        .any(|m| m.include_lattice_rotation)
                {
                    1
                } else {
                    0
                },
                hht_alpha: elasto.hht_alpha,
                cfl_safety: elasto.cfl_safety,
                linear_tol,
                adaptive_u_atol_m: 1.0e-18,
                adaptive_u_rtol: 1.0e-6,
                thermal_temperature_k: elasto.thermal_temperature_k,
                thermal_rng_seed: elasto.thermal_rng_seed,
                linear_max_iter,
                material_count: abi_mats.len() as u32,
                materials: abi_mats.as_ptr(),
                domain_mask: domain_mask.as_ptr(),
                material_id: material_id_u8.as_ptr(),
                cell_count: n_cells as u64,
                boundary_conditions: if abi_bcs.is_empty() {
                    std::ptr::null()
                } else {
                    abi_bcs.as_ptr()
                },
                boundary_condition_count: abi_bcs.len() as u32,
                acoustic_drive_count: 0,
                acoustic_drives: std::ptr::null(),
            };

            let abl_x_ptr = if engine.abl.has_any {
                engine.abl.face_x.as_ptr()
            } else {
                std::ptr::null()
            };
            let abl_y_ptr = if engine.abl.has_any {
                engine.abl.face_y.as_ptr()
            } else {
                std::ptr::null()
            };
            let abl_z_ptr = if engine.abl.has_any {
                engine.abl.face_z.as_ptr()
            } else {
                std::ptr::null()
            };

            let ext = ffi::fullmag_fdm_elastodynamics_ext_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_ABI_V1,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_elastodynamics_ext_desc_v1>()
                    as u32,
                mech_origin_m: elasto.mech_origin_m,
                mag_subgrid_offset: elasto.mag_subgrid_offset,
                solver_override: abi_solver as u32,
                dt_mech_s: engine.effective_substep_dt(),
                periodic_override: [
                    if engine.grid.periodic[0] { 1 } else { 0 },
                    if engine.grid.periodic[1] { 1 } else { 0 },
                    if engine.grid.periodic[2] { 1 } else { 0 },
                ],
                has_periodic_override: 1,
                plane_stress_2d: if elasto.layout == FdmMechanicalLayoutIR::PlaneStress2D {
                    1
                } else {
                    0
                },
                include_rotation: desc.include_rotational_mel as u8,
                thermal_bath: if engine.thermal.enabled { 1 } else { 0 },
                pad0: 0,
                temperature_k: elasto.thermal_temperature_k,
                thermal_seed: elasto.thermal_rng_seed,
                material_id_u16: elasto.material_id_mask.as_ptr(),
                theta_cell_override: engine.grid.theta_cell.as_ptr(),
                mat_ms: mat_ms.as_ptr(),
                mat_beta_k: mat_beta_k.as_ptr(),
                mat_alpha_z: mat_alpha_z.as_ptr(),
                mat_alpha_kv_z: mat_alpha_kv_z.as_ptr(),
                mat_delta_kc1_ms: mat_delta_kc1_ms.as_ptr(),
                mat_theta_c: mat_theta_c.as_ptr(),
                mat_crystal_rot: mat_crystal_rot.as_ptr(),
                mat_mel_law_kind: mat_mel_law_kind.as_ptr(),
                mat_b3: mat_b3.as_ptr(),
                mat_b4: mat_b4.as_ptr(),
                mat_iso_b: mat_iso_b.as_ptr(),
                mat_include_rotation: mat_include_rotation.as_ptr(),
                mat_is_ferromagnet: mat_is_ferromagnet.as_ptr(),
                mat_aniso_ref_stress_free: mat_aniso_ref_stress_free.as_ptr(),
                mat_thermal_bath: mat_thermal_bath.as_ptr(),
                mat_ku1: mat_ku1.as_ptr(),
                mat_ku2: mat_ku2.as_ptr(),
                mat_u_axis: mat_u_axis.as_ptr(),
                mat_kc1: mat_kc1.as_ptr(),
                mat_kc2: mat_kc2.as_ptr(),
                mat_kc3: mat_kc3.as_ptr(),
                mat_c1: mat_c1.as_ptr(),
                mat_c2: mat_c2.as_ptr(),
                mat_c3: mat_c3.as_ptr(),
                mat_has_uniaxial: mat_has_uniaxial.as_ptr(),
                mat_has_cubic: mat_has_cubic.as_ptr(),
                bc_kind_override: if bc_kind_override.is_empty() {
                    std::ptr::null()
                } else {
                    bc_kind_override.as_ptr()
                },
                bc_pml_width_m: if bc_pml_width_m.is_empty() {
                    std::ptr::null()
                } else {
                    bc_pml_width_m.as_ptr()
                },
                bc_vec_values: if bc_vec_values.is_empty() {
                    std::ptr::null()
                } else {
                    bc_vec_values.as_ptr()
                },
                bc_impedance_vals: if bc_impedance_vals.is_empty() {
                    std::ptr::null()
                } else {
                    bc_impedance_vals.as_ptr()
                },
                bc_faces_mask: if bc_faces_mask.is_empty() {
                    std::ptr::null()
                } else {
                    bc_faces_mask.as_ptr()
                },
                bc_owner_material_id: if bc_owner_material_id.is_empty() {
                    std::ptr::null()
                } else {
                    bc_owner_material_id.as_ptr()
                },
                abl_face_x: abl_x_ptr,
                abl_face_y: abl_y_ptr,
                abl_face_z: abl_z_ptr,
                static_cell_stress_voigt: if has_static_cell_stress {
                    static_cell_stress_voigt.as_ptr()
                } else {
                    std::ptr::null()
                },
                static_face_force_x: if has_static_body_force {
                    static_face_force_x.as_ptr()
                } else {
                    std::ptr::null()
                },
                static_face_force_y: if has_static_body_force {
                    static_face_force_y.as_ptr()
                } else {
                    std::ptr::null()
                },
                static_face_force_z: if has_static_body_force {
                    static_face_force_z.as_ptr()
                } else {
                    std::ptr::null()
                },
                push_entry_count: 0,
                pull_layer_count: 0,
                push_offsets: std::ptr::null(),
                push_layer_idx: std::ptr::null(),
                push_mag_cell: std::ptr::null(),
                push_weights: std::ptr::null(),
                pull_offsets: std::ptr::null(),
                pull_mech_cell: std::ptr::null(),
                pull_weights: std::ptr::null(),
                pull_layer_cell_counts: std::ptr::null(),
                drive_meta_count: drive_meta.len() as u32,
                drive_table_count: drive_table_t.len() as u32,
                drive_face_count: drive_face_entries.len() as u32,
                drive_ghost_count: drive_ghost_entries.len() as u32,
                drive_cell_count: drive_cell_entries.len() as u32,
                pad1: 0,
                drive_meta: if drive_meta.is_empty() {
                    std::ptr::null()
                } else {
                    drive_meta.as_ptr()
                },
                drive_table_t: if drive_table_t.is_empty() {
                    std::ptr::null()
                } else {
                    drive_table_t.as_ptr()
                },
                drive_table_v: if drive_table_v.is_empty() {
                    std::ptr::null()
                } else {
                    drive_table_v.as_ptr()
                },
                drive_face_entries: if drive_face_entries.is_empty() {
                    std::ptr::null()
                } else {
                    drive_face_entries.as_ptr()
                },
                drive_ghost_entries: if drive_ghost_entries.is_empty() {
                    std::ptr::null()
                } else {
                    drive_ghost_entries.as_ptr()
                },
                drive_cell_entries: if drive_cell_entries.is_empty() {
                    std::ptr::null()
                } else {
                    drive_cell_entries.as_ptr()
                },
            };

            cb(&desc, &ext, engine)
    }

    impl NativeCpuHpcHandle {
        fn create(
            elasto: &FdmElastodynamicsPlanIR,
            single_plan: Option<&FdmPlanIR>,
            ml_plan: Option<&FdmMultilayerPlanIR>,
        ) -> Result<(Self, FdmCpuElastodynamicsEngine, NativeRuntimeInfoJson), RunError> {
            with_elastodynamics_ffi_descs_impl(elasto, single_plan, ml_plan, |desc, ext, engine| {
                let n_cells = engine.grid.cell_count();
                let mut raw: *mut ffi::fullmag_fdm_cpu_hpc_backend = std::ptr::null_mut();
                let map = crate::fdm::magnetic_quadrature::MagneticQuadrature::mapping(&engine.grid, ml_plan)?;
                let quadrature = crate::fdm::magnetic_quadrature::MagneticQuadrature::new(
                    &engine.grid, elasto.mag_subgrid_offset, single_plan, map.as_ref(),
                )?;
                let extended = quadrature.descriptor(*ext);
                let rc = unsafe {
                    ffi::fullmag_fdm_cpu_hpc_backend_create_ext_v1(desc, &extended.base, &mut raw)
                };
                if rc != ffi::FULLMAG_FDM_OK || raw.is_null() {
                    return Err(RunError {
                        message: format!(
                            "fullmag_fdm_cpu_hpc_backend_create_ext_v1 failed with rc={rc}"
                        ),
                    });
                }
                let has_any_barnett = elasto
                    .materials_voigt_lab
                    .iter()
                    .any(|m| m.is_ferromagnet && m.include_barnett_gyromagnetic);
                let handle = Self {
                    raw,
                    n_cells,
                    dt_mech_s: engine.effective_substep_dt(),
                    has_any_barnett,
                    has_piezoelectricity: elasto.has_piezoelectricity,
                };
                let any_v21 = elasto.use_mixed_up_incompressible
                    || has_any_barnett
                    || elasto
                        .materials_voigt_lab
                        .iter()
                        .any(|m| m.include_shape_rotation);
                if any_v21 {
                    let n_mats = elasto.materials_voigt_lab.len();
                    let plan_gamma0 = single_plan
                        .map(|sp| sp.gyromagnetic_ratio)
                        .or_else(|| ml_plan.map(|mp| mp.gyromagnetic_ratio))
                        .unwrap_or(2.2127615e5);
                    let single_alpha = single_plan.map_or(0.0, |sp| sp.material.damping);
                    let mut mat_include_barnett = Vec::with_capacity(n_mats);
                    let mut mat_include_shape = Vec::with_capacity(n_mats);
                    let mut mat_shape_normal_xyz = Vec::with_capacity(3 * n_mats);
                    let mut mat_gamma0 = Vec::with_capacity(n_mats);
                    let mut mat_alpha = Vec::with_capacity(n_mats);
                    for row in &elasto.materials_voigt_lab {
                        let alpha_val = if let Some(mp) = ml_plan {
                            mp.layers
                                .iter()
                                .find(|l| {
                                    l.object_id == row.object_id
                                        || l.magnet_name == row.geometry_name
                                })
                                .map_or(0.0, |l| l.material.damping)
                        } else if row.is_ferromagnet {
                            single_alpha
                        } else {
                            0.0
                        };
                        mat_include_barnett.push(u8::from(row.include_barnett_gyromagnetic));
                        mat_include_shape.push(u8::from(row.include_shape_rotation));
                        mat_shape_normal_xyz.extend_from_slice(&row.shape_normal);
                        mat_gamma0.push(if row.is_ferromagnet { plan_gamma0 } else { 0.0 });
                        mat_alpha.push(alpha_val);
                    }
                    let v21_desc = ffi::fullmag_fdm_elastodynamics_v21_physics_desc_v1 {
                        abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1,
                        struct_size: std::mem::size_of::<
                            ffi::fullmag_fdm_elastodynamics_v21_physics_desc_v1,
                        >() as u32,
                        material_count: n_mats as u32,
                        use_mixed_up_incompressible: u32::from(elasto.use_mixed_up_incompressible),
                        mat_include_barnett_gyromagnetic: if mat_include_barnett.is_empty() {
                            std::ptr::null()
                        } else {
                            mat_include_barnett.as_ptr()
                        },
                        mat_include_shape_rotation: if mat_include_shape.is_empty() {
                            std::ptr::null()
                        } else {
                            mat_include_shape.as_ptr()
                        },
                        mat_shape_normal_xyz: if mat_shape_normal_xyz.is_empty() {
                            std::ptr::null()
                        } else {
                            mat_shape_normal_xyz.as_ptr()
                        },
                        mat_gamma0_m_a_s: if mat_gamma0.is_empty() {
                            std::ptr::null()
                        } else {
                            mat_gamma0.as_ptr()
                        },
                        mat_alpha_llg: if mat_alpha.is_empty() {
                            std::ptr::null()
                        } else {
                            mat_alpha.as_ptr()
                        },
                    };
                    let rc_v21 = unsafe {
                        ffi::fullmag_fdm_cpu_hpc_set_v21_physics_v1(handle.raw, &v21_desc)
                    };
                    if rc_v21 != ffi::FULLMAG_FDM_OK {
                        return Err(RunError {
                            message: format!(
                                "fullmag_fdm_cpu_hpc_set_v21_physics_v1 failed with rc={rc_v21}"
                            ),
                        });
                    }
                }
                let any_v22 = elasto.kinematics == fullmag_ir::ElasticKinematicsIR::GreenLagrange
                    || !elasto.mechanical_interfaces.is_empty();
                if any_v22 {
                    let mat_kinematics: Vec<u32> = elasto
                        .materials_voigt_lab
                        .iter()
                        .map(|row| match row.kinematics {
                            fullmag_ir::ElasticKinematicsIR::SmallStrain => {
                                ffi::FULLMAG_FDM_KINEMATICS_SMALL_STRAIN
                            }
                            fullmag_ir::ElasticKinematicsIR::GreenLagrange => {
                                ffi::FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE
                            }
                        })
                        .collect();
                    let mat_constitutive: Vec<u32> = elasto
                        .materials_voigt_lab
                        .iter()
                        .map(|row| match row.constitutive_model {
                            fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff => {
                                ffi::FULLMAG_FDM_CONSTITUTIVE_SVK
                            }
                            fullmag_ir::FiniteStrainConstitutiveModelIR::NeoHookean => {
                                ffi::FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN
                            }
                        })
                        .collect();
                    let iface_descs: Vec<ffi::fullmag_fdm_schoenberg_interface_v1> = elasto
                        .mechanical_interfaces
                        .iter()
                        .map(|iface| ffi::fullmag_fdm_schoenberg_interface_v1 {
                            material_id_a: u32::from(iface.material_id_a),
                            material_id_b: u32::from(iface.material_id_b),
                            axis: u32::from(iface.fdm_axis.unwrap_or(2)),
                            reserved0: 0,
                            normal_lab: iface.normal_lab,
                            tangent1_lab: iface.tangent1_lab,
                            tangent2_lab: iface.tangent2_lab,
                            k_principal_pa_per_m: iface.k_principal_pa_per_m,
                            d_principal_pa_s_per_m: iface.d_principal_pa_s_per_m,
                            k_lab_upper6_pa_per_m: iface.k_lab_upper6_pa_per_m,
                            d_lab_upper6_pa_s_per_m: iface.d_lab_upper6_pa_s_per_m,
                        })
                        .collect();
                    let nl = elasto.nonlinear_solver.clone().unwrap_or_default();
                    let v22_desc = ffi::fullmag_fdm_elastodynamics_v22_desc_v1 {
                        abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1,
                        struct_size: std::mem::size_of::<
                            ffi::fullmag_fdm_elastodynamics_v22_desc_v1,
                        >() as u32,
                        kinematics: match elasto.kinematics {
                            fullmag_ir::ElasticKinematicsIR::SmallStrain => {
                                ffi::FULLMAG_FDM_KINEMATICS_SMALL_STRAIN
                            }
                            fullmag_ir::ElasticKinematicsIR::GreenLagrange => {
                                ffi::FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE
                            }
                        },
                        newton_max_iterations: nl.newton_max_iterations,
                        load_steps: nl.load_steps,
                        material_count: elasto.materials_voigt_lab.len() as u32,
                        newton_rtol: nl.newton_rtol,
                        newton_atol: nl.newton_atol,
                        mat_kinematics: if mat_kinematics.is_empty() {
                            std::ptr::null()
                        } else {
                            mat_kinematics.as_ptr()
                        },
                        mat_constitutive_model: if mat_constitutive.is_empty() {
                            std::ptr::null()
                        } else {
                            mat_constitutive.as_ptr()
                        },
                        interfaces: if iface_descs.is_empty() {
                            std::ptr::null()
                        } else {
                            iface_descs.as_ptr()
                        },
                        interface_count: iface_descs.len() as u64,
                    };
                    let rc_v22 =
                        unsafe { ffi::fullmag_fdm_cpu_hpc_set_v22_v1(handle.raw, &v22_desc) };
                    if rc_v22 != ffi::FULLMAG_FDM_OK {
                        return Err(RunError {
                            message: format!(
                                "fullmag_fdm_cpu_hpc_set_v22_v1 failed with rc={rc_v22}"
                            ),
                        });
                    }
                }
                if elasto.has_piezoelectricity {
                    let packed = pack_piezo_ffi_desc(elasto)?;
                    let piezo_desc = packed.as_ffi();
                    let rc_pz = unsafe {
                        ffi::fullmag_fdm_cpu_hpc_set_piezo_v1(handle.raw, &piezo_desc)
                    };
                    if rc_pz != ffi::FULLMAG_FDM_OK {
                        return Err(RunError {
                            message: format!(
                                "fullmag_fdm_cpu_hpc_set_piezo_v1 failed with rc={rc_pz}"
                            ),
                        });
                    }
                }
                let info = handle.runtime_info()?;
                if info.proc_maps_has_libiomp5 {
                    return Err(RunError {
                        message: "fdm_cpu_native_hpc_omp_hygiene_violation: Intel libiomp5.so detected in /proc/self/maps (strictly forbidden; must link GNU libgomp.so via Fullmag::MklGnuThread)".to_string(),
                    });
                }
                Ok((handle, engine, info))
            })
        }

        fn runtime_info(&self) -> Result<NativeRuntimeInfoJson, RunError> {
            let mut buf = vec![0u8; 16384];
            let rc = unsafe {
                ffi::fullmag_fdm_cpu_hpc_get_runtime_info_v1(
                    self.raw,
                    buf.as_mut_ptr() as *mut std::os::raw::c_char,
                    buf.len() as u64,
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("fullmag_fdm_cpu_hpc_get_runtime_info_v1 failed: rc={rc}"),
                });
            }
            let cstr = unsafe { CStr::from_ptr(buf.as_ptr() as *const std::os::raw::c_char) };
            let txt = cstr.to_string_lossy();
            serde_json::from_str(&txt).map_err(|e| RunError {
                message: format!("parsing fdm_cpu_native_hpc runtime info JSON failed: {e}: {txt}"),
            })
        }

        fn quasistatic_load_potential_j(&self) -> Result<f64, RunError> {
            let mut value = 0.0;
            let rc = unsafe {
                ffi::fullmag_fdm_cpu_hpc_quasistatic_load_potential_j_v1(self.raw, &mut value)
            };
            if rc != ffi::FULLMAG_FDM_OK || !value.is_finite() {
                return Err(RunError {
                    message: format!("fdm_cpu_native_hpc load-potential read failed: rc={rc}"),
                });
            }
            Ok(value)
        }

        fn solve_quasistatic(&mut self, m_mech: &[[f64; 3]], time_s: f64) -> Result<f64, RunError> {
            let flat = flatten_vec3_slice(m_mech);
            let mut rel_res = 0.0_f64;
            let mut error = std::ptr::null();
            let rc = unsafe {
                ffi::fullmag_fdm_cpu_hpc_solve_quasistatic_at_v2(
                    self.raw,
                    flat.as_ptr(),
                    time_s,
                    &mut rel_res,
                    &mut error,
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                let detail = if error.is_null() {
                    String::new()
                } else {
                    // The workspace owns this string until the handle is reused.
                    format!(": {}", unsafe { CStr::from_ptr(error) }.to_string_lossy())
                };
                return Err(RunError {
                    message: format!("fdm_cpu_native_hpc quasistatic MKL PARDISO solve failed: rc={rc}{detail}"),
                });
            }
            Ok(rel_res)
        }

        fn set_dm_dt(&mut self, dm_dt_mech: Option<&[[f64; 3]]>) -> Result<(), RunError> {
            let flat = dm_dt_mech
                .filter(|s| !s.is_empty())
                .map(flatten_vec3_slice);
            let (ptr, len) = match flat.as_ref() {
                Some(f) => (f.as_ptr(), f.len() as u64),
                None => (std::ptr::null(), 0u64),
            };
            let rc = unsafe { ffi::fullmag_fdm_cpu_hpc_set_dm_dt_v1(self.raw, ptr, len) };
            drop(flat);
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("fdm_cpu_native_hpc set_dm_dt failed: rc={rc}"),
                });
            }
            Ok(())
        }

        fn copy_omega_lat_dot(&self) -> Result<Vec<[f64; 3]>, RunError> {
            let mut vals = vec![0.0_f64; 3 * self.n_cells];
            let rc = unsafe {
                ffi::fullmag_fdm_cpu_hpc_copy_mech_field_f64_v1(
                    self.raw,
                    ffi::FULLMAG_FDM_MECH_FIELD_OMEGA_LAT_DOT,
                    vals.as_mut_ptr(),
                    vals.len() as u64,
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("fdm_cpu_native_hpc copy omega_lat_dot failed: rc={rc}"),
                });
            }
            Ok(vals.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
        }

        fn advance_stage(
            &mut self,
            t_start_s: f64,
            dt_stage_s: f64,
            m_start: &[[f64; 3]],
            m_end: &[[f64; 3]],
        ) -> Result<(), RunError> {
            let f0 = flatten_vec3_slice(m_start);
            let f1 = flatten_vec3_slice(m_end);
            let rc = unsafe {
                ffi::fullmag_fdm_cpu_hpc_advance_stage_v1(
                    self.raw,
                    t_start_s,
                    dt_stage_s,
                    f0.as_ptr(),
                    f1.as_ptr(),
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("fdm_cpu_native_hpc advance_stage failed: rc={rc}"),
                });
            }
            Ok(())
        }

        fn advance_hermite(
            &mut self,
            t_start_s: f64,
            h_step_s: f64,
            m0: &[[f64; 3]],
            h_dm0: &[[f64; 3]],
            m1: &[[f64; 3]],
            h_dm1: &[[f64; 3]],
            atol_u: f64,
            rtol_u: f64,
        ) -> Result<f64, RunError> {
            let fm0 = flatten_vec3_slice(m0);
            let fd0 = flatten_vec3_slice(h_dm0);
            let fm1 = flatten_vec3_slice(m1);
            let fd1 = flatten_vec3_slice(h_dm1);
            let mut eta_u = 0.0_f64;
            let rc = unsafe {
                ffi::fullmag_fdm_cpu_hpc_advance_hermite_v1(
                    self.raw,
                    t_start_s,
                    h_step_s,
                    fm0.as_ptr(),
                    fd0.as_ptr(),
                    fm1.as_ptr(),
                    fd1.as_ptr(),
                    atol_u,
                    rtol_u,
                    &mut eta_u,
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("fdm_cpu_native_hpc advance_hermite failed: rc={rc}"),
                });
            }
            Ok(eta_u)
        }

        #[allow(clippy::too_many_arguments)]
        fn advance_hermite_stages(
            &mut self,
            t_start_s: f64,
            h_step_s: f64,
            stage_nodes: &[f64],
            m0: &[[f64; 3]],
            h_dm0: &[[f64; 3]],
            m1: &[[f64; 3]],
            h_dm1: &[[f64; 3]],
            atol_u: f64,
            rtol_u: f64,
        ) -> Result<f64, RunError> {
            let fm0 = flatten_vec3_slice(m0);
            let fd0 = flatten_vec3_slice(h_dm0);
            let fm1 = flatten_vec3_slice(m1);
            let fd1 = flatten_vec3_slice(h_dm1);
            let mut eta_u = 0.0_f64;
            let rc = unsafe {
                ffi::fullmag_fdm_cpu_hpc_advance_hermite_stages_v1(
                    self.raw,
                    t_start_s,
                    h_step_s,
                    stage_nodes.as_ptr(),
                    stage_nodes.len() as u32,
                    fm0.as_ptr(),
                    fd0.as_ptr(),
                    fm1.as_ptr(),
                    fd1.as_ptr(),
                    atol_u,
                    rtol_u,
                    &mut eta_u,
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("fdm_cpu_native_hpc advance_hermite_stages failed: rc={rc}"),
                });
            }
            Ok(eta_u)
        }

        fn eval_h_mel_and_energies(
            &mut self,
            m_mech: &[[f64; 3]],
            time_s: f64,
        ) -> Result<(Vec<[f64; 3]>, MechanicalEnergySummary), RunError> {
            let flat_m = flatten_vec3_slice(m_mech);
            let mut h_flat = vec![0.0_f64; 3 * m_mech.len()];
            let mut e_el = 0.0_f64;
            let mut e_kin = 0.0_f64;
            let mut e_mel = 0.0_f64;
            let mut res_norm = 0.0_f64;
            let mut max_u = 0.0_f64;
            let mut max_e = 0.0_f64;
            let rc = unsafe {
                ffi::fullmag_fdm_cpu_hpc_eval_h_mel_and_energies_v1(
                    self.raw,
                    flat_m.as_ptr(),
                    time_s,
                    h_flat.as_mut_ptr(),
                    &mut e_el,
                    &mut e_kin,
                    &mut e_mel,
                    &mut res_norm,
                    &mut max_u,
                    &mut max_e,
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("fdm_cpu_native_hpc eval_h_mel_and_energies failed: rc={rc}"),
                });
            }
            let (e_elec, h_piezo, gauss_residual_norm, max_abs_phi_e_v) =
                if self.has_piezoelectricity {
                    let pz = self.get_piezo_scalars()?;
                    (
                        pz.e_elec_j,
                        pz.h_piezo_j,
                        pz.gauss_residual_norm,
                        pz.max_abs_phi_e_v,
                    )
                } else {
                    (0.0, 0.0, 0.0, 0.0)
                };
            let h_vec = h_flat.chunks_exact(3).map(|h| [h[0], h[1], h[2]]).collect();
            Ok((
                h_vec,
                MechanicalEnergySummary {
                    e_el,
                    e_mel,
                    e_kin_el: e_kin,
                    elastic_residual_norm: res_norm,
                    e_elec,
                    h_piezo,
                    gauss_residual_norm,
                    max_abs_phi_e_v,
                },
            ))
        }

        fn get_piezo_scalars(&self) -> Result<ffi::fullmag_fdm_piezo_scalars_v1, RunError> {
            let mut scalars = ffi::fullmag_fdm_piezo_scalars_v1::default();
            let rc = unsafe {
                ffi::fullmag_fdm_cpu_hpc_get_piezo_scalars_v1(self.raw, &mut scalars)
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("fullmag_fdm_cpu_hpc_get_piezo_scalars_v1 failed: rc={rc}"),
                });
            }
            Ok(scalars)
        }

        fn snapshot_save(&mut self) -> Result<(), RunError> {
            let rc = unsafe { ffi::fullmag_fdm_cpu_hpc_snapshot_save_v1(self.raw) };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("fdm_cpu_native_hpc snapshot_save failed: rc={rc}"),
                });
            }
            Ok(())
        }

        fn snapshot_restore(&mut self) -> Result<(), RunError> {
            let rc = unsafe { ffi::fullmag_fdm_cpu_hpc_snapshot_restore_v1(self.raw) };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("fdm_cpu_native_hpc snapshot_restore failed: rc={rc}"),
                });
            }
            Ok(())
        }

        fn copy_mech_field(
            &self,
            name: &str,
            h_mel_mag: Option<&[[f64; 3]]>,
            step: u64,
            time: f64,
            solver_dt: f64,
        ) -> Result<FieldSnapshot, RunError> {
            let rev = step.saturating_add(1);
            if name == "H_mel" {
                let values = h_mel_mag.ok_or_else(|| RunError {
                    message: "H_mel snapshot requested without magnetic-grid H_mel buffer"
                        .to_string(),
                })?;
                return Ok(FieldSnapshot {
                    name: "H_mel".to_string(),
                    step,
                    time,
                    solver_dt,
                    component_count: 3,
                    component_order: "xyz".to_string(),
                    location: "sample".to_string(),
                    scope: "full".to_string(),
                    revision: rev,
                    values: FieldSnapshot::flatten_vec3(values.to_vec()),
                });
            }
            let (field_id, comps, order) = match name {
                "u" => (ffi::FULLMAG_FDM_MECH_FIELD_U, 3usize, "xyz"),
                "u_dot" => (ffi::FULLMAG_FDM_MECH_FIELD_U_DOT, 3usize, "xyz"),
                "eps" => (ffi::FULLMAG_FDM_MECH_FIELD_EPS, 6usize, "xx,yy,zz,yz,xz,xy"),
                "sigma" => (ffi::FULLMAG_FDM_MECH_FIELD_SIGMA, 6usize, "xx,yy,zz,yz,xz,xy"),
                "eden_el" => (ffi::FULLMAG_FDM_MECH_FIELD_EDEN_EL, 1usize, "scalar"),
                "eden_mel" => (ffi::FULLMAG_FDM_MECH_FIELD_EDEN_MEL, 1usize, "scalar"),
                "eden_kin_el" => (ffi::FULLMAG_FDM_MECH_FIELD_EDEN_KIN_EL, 1usize, "scalar"),
                "omega_rot" => (ffi::FULLMAG_FDM_MECH_FIELD_OMEGA_ROT, 3usize, "yz,xz,xy"),
                "sigma_rot" => (ffi::FULLMAG_FDM_MECH_FIELD_SIGMA_ROT, 3usize, "yz,xz,xy"),
                "omega_lat_dot" => (ffi::FULLMAG_FDM_MECH_FIELD_OMEGA_LAT_DOT, 3usize, "xyz"),
                "sigma_edh" => (ffi::FULLMAG_FDM_MECH_FIELD_SIGMA_EDH, 3usize, "yz,xz,xy"),
                "pressure" => (ffi::FULLMAG_FDM_MECH_FIELD_PRESSURE, 1usize, "scalar"),
                "gl_strain" => (ffi::FULLMAG_FDM_MECH_FIELD_GL_STRAIN, 6usize, "xx,yy,zz,yz,xz,xy"),
                "pk2_stress" => (ffi::FULLMAG_FDM_MECH_FIELD_PK2_STRESS, 6usize, "xx,yy,zz,yz,xz,xy"),
                "pk1_stress" => (ffi::FULLMAG_FDM_MECH_FIELD_PK1_STRESS, 9usize, "xx,xy,xz,yx,yy,yz,zx,zy,zz"),
                "phi_e" => (ffi::FULLMAG_FDM_MECH_FIELD_PHI_E, 1usize, "scalar"),
                "e_field" => (ffi::FULLMAG_FDM_MECH_FIELD_E_FIELD, 3usize, "xyz"),
                "d_field" => (ffi::FULLMAG_FDM_MECH_FIELD_D_FIELD, 3usize, "xyz"),
                other => {
                    return Err(RunError {
                        message: format!("unsupported mechanical field snapshot '{other}'"),
                    });
                }
            };
            let mut vals = vec![0.0_f64; comps * self.n_cells];
            let rc = unsafe {
                ffi::fullmag_fdm_cpu_hpc_copy_mech_field_f64_v1(
                    self.raw,
                    field_id,
                    vals.as_mut_ptr(),
                    vals.len() as u64,
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("copy_mech_field '{name}' failed: rc={rc}"),
                });
            }
            if name == "gl_strain" {
                super::super::elastodynamics_driver::convert_fdm_gl_strain_to_tensor(&mut vals)?;
            }
            Ok(FieldSnapshot {
                name: name.to_string(),
                step,
                time,
                solver_dt,
                component_count: comps as u8,
                component_order: order.to_string(),
                location: "cell".to_string(),
                scope: "mech_grid".to_string(),
                revision: rev,
                values: vals,
            })
        }

        #[allow(dead_code)]
        fn run_mpi_parity_check(
            &self,
            m_mech: &[[f64; 3]],
            n_steps: u32,
        ) -> Result<NativeMpiParityJson, RunError> {
            let flat_m = flatten_vec3_slice(m_mech);
            let mut buf = vec![0u8; 16384];
            let rc = unsafe {
                ffi::fullmag_fdm_cpu_hpc_run_mpi_parity_check_v1(
                    self.raw,
                    flat_m.as_ptr(),
                    n_steps,
                    0.5 * self.dt_mech_s,
                    buf.as_mut_ptr() as *mut std::os::raw::c_char,
                    buf.len() as u64,
                )
            };
            let cstr = unsafe { CStr::from_ptr(buf.as_ptr() as *const std::os::raw::c_char) };
            let txt = cstr.to_string_lossy();
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("fdm_cpu_native_hpc MPI parity check failed (rc={rc}): {txt}"),
                });
            }
            serde_json::from_str(&txt).map_err(|e| RunError {
                message: format!("parsing MPI parity check JSON failed: {e}: {txt}"),
            })
        }
    }

    fn flatten_vec3_slice(v: &[[f64; 3]]) -> Vec<f64> {
        let mut out = Vec::with_capacity(3 * v.len());
        for a in v {
            out.push(a[0]);
            out.push(a[1]);
            out.push(a[2]);
        }
        out
    }

    fn map_h_mel_mech_to_mag(
        mech_grid: &fullmag_engine::fdm::cpu::elastodynamics::staggered_grid::StaggeredVirieuxGrid,
        mapping: &SingleGridMagneticMapping,
        h_mel_mech: &[[f64; 3]],
    ) -> Vec<[f64; 3]> {
        let [mnx, mny, mnz] = mapping.mag_cells;
        let [ox, oy, oz] = mapping.mag_subgrid_offset;
        let mut h_mag = vec![[0.0_f64; 3]; mnx * mny * mnz];
        for iz in 0..mnz {
            for iy in 0..mny {
                for ix in 0..mnx {
                    let mag_idx = iz * mny * mnx + iy * mnx + ix;
                    if mapping
                        .active_mask
                        .as_ref()
                        .is_some_and(|mask| !mask.get(mag_idx).copied().unwrap_or(false))
                    {
                        continue;
                    }
                    let (gx, gy, gz) = (ix + ox, iy + oy, iz + oz);
                    if gx < mech_grid.nx && gy < mech_grid.ny && gz < mech_grid.nz {
                        h_mag[mag_idx] = h_mel_mech[mech_grid.cell_idx(gx, gy, gz)];
                    }
                }
            }
        }
        h_mag
    }

    fn gather_magnetic_samples(
        mapping: &MultilayerMagneticMapping,
        layers: &[&[[f64; 3]]],
    ) -> Vec<[f64; 3]> {
        mapping.table.cell_overlaps.iter().flatten()
            .map(|ov| layers[ov.layer][ov.native_idx])
            .collect()
    }

    fn pull_ml_h_mel_to_layers(
        mapping: &MultilayerMagneticMapping,
        fields: &[[f64; 3]],
    ) -> Vec<Vec<[f64; 3]>> {
        let mut out: Vec<_> = mapping.layer_cells.iter()
            .map(|&[nx, ny, nz]| vec![[0.0; 3]; nx * ny * nz])
            .collect();
        for (ov, h) in mapping.table.cell_overlaps.iter().flatten().zip(fields) {
            let weight = ov.overlap_vol / mapping.table.layer_native_volumes[ov.layer];
            let dst = &mut out[ov.layer][ov.native_idx];
            for j in 0..3 {
                dst[j] += weight * h[j];
            }
        }
        out
    }

    fn map_barnett_omega_mech_to_mag(
        mech_grid: &fullmag_engine::fdm::cpu::elastodynamics::staggered_grid::StaggeredVirieuxGrid,
        mapping: &SingleGridMagneticMapping,
        omega_mech: &[[f64; 3]],
    ) -> Vec<[f64; 3]> {
        let [mnx, mny, mnz] = mapping.mag_cells;
        let [ox, oy, oz] = mapping.mag_subgrid_offset;
        let mut omega_mag = vec![[0.0_f64; 3]; mnx * mny * mnz];
        for iz in 0..mnz {
            for iy in 0..mny {
                for ix in 0..mnx {
                    let mag_idx = iz * mny * mnx + iy * mnx + ix;
                    if mapping
                        .active_mask
                        .as_ref()
                        .is_some_and(|mask| !mask.get(mag_idx).copied().unwrap_or(false))
                    {
                        continue;
                    }
                    let (gx, gy, gz) = (ix + ox, iy + oy, iz + oz);
                    if gx < mech_grid.nx && gy < mech_grid.ny && gz < mech_grid.nz {
                        let c = mech_grid.cell_idx(gx, gy, gz);
                        let mid = mech_grid.material_id_mask[c];
                        if mid > 0 {
                            let mat = &mech_grid.materials[mid as usize - 1];
                            if mat.is_ferromagnet && mat.include_barnett_gyromagnetic {
                                omega_mag[mag_idx] = omega_mech[c];
                            }
                        }
                    }
                }
            }
        }
        omega_mag
    }

    fn pull_ml_barnett_omega_to_layers(
        mech_grid: &fullmag_engine::fdm::cpu::elastodynamics::staggered_grid::StaggeredVirieuxGrid,
        mapping: &MultilayerMagneticMapping,
        omega_mech: &[[f64; 3]],
    ) -> Vec<Vec<[f64; 3]>> {
        let mut out: Vec<_> = mapping
            .layer_cells
            .iter()
            .map(|&[nx, ny, nz]| vec![[0.0; 3]; nx * ny * nz])
            .collect();
        for (c_mech, overlaps) in mapping.table.cell_overlaps.iter().enumerate() {
            let mid = mech_grid.material_id_mask[c_mech];
            if mid == 0 {
                continue;
            }
            let mat = &mech_grid.materials[mid as usize - 1];
            if !mat.is_ferromagnet || !mat.include_barnett_gyromagnetic {
                continue;
            }
            let w_c = omega_mech[c_mech];
            for ov in overlaps {
                let weight = ov.overlap_vol / mapping.table.layer_native_volumes[ov.layer];
                let dst = &mut out[ov.layer][ov.native_idx];
                dst[0] += weight * w_c[0];
                dst[1] += weight * w_c[1];
                dst[2] += weight * w_c[2];
            }
        }
        out
    }

    fn add_barnett_torque_to_rhs(
        problem: &ExchangeLlgProblem,
        m: &[Vector3],
        omega_mag: &[[f64; 3]],
        rhs: &mut [Vector3],
    ) -> f64 {
        let mut max_rhs = 0.0_f64;
        for i in 0..m.len() {
            let active = problem
                .active_mask
                .as_ref()
                .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
            let frozen = problem.frozen_spins().is_some_and(|fs| fs.is_frozen(i));
            if !active || frozen {
                rhs[i] = [0.0; 3];
                continue;
            }
            let alpha = problem.alpha_at(i);
            if alpha > 0.0 {
                let tau = FdmCpuElastodynamicsEngine::eval_barnett_torque(
                    m[i],
                    omega_mag[i],
                    alpha,
                );
                rhs[i][0] += tau[0];
                rhs[i][1] += tau[1];
                rhs[i][2] += tau[2];
            }
            let dm = rhs[i];
            max_rhs = max_rhs.max((dm[0] * dm[0] + dm[1] * dm[1] + dm[2] * dm[2]).sqrt());
        }
        max_rhs
    }

    #[derive(Debug, Clone)]
    struct FieldSched {
        name: String,
        every_seconds: f64,
        next_time: f64,
        last_sampled_step: Option<u64>,
    }

    fn collect_field_schedules(outputs: &[OutputIR], start_time_s: f64) -> Vec<FieldSched> {
        let mut out = Vec::new();
        for o in outputs {
            let (name, every) = match o {
                OutputIR::Field {
                    name,
                    every_seconds,
                }
                | OutputIR::FieldResolvedAuto {
                    name,
                    every_seconds,
                    ..
                } => (name, *every_seconds),
                OutputIR::Snapshot {
                    field,
                    every_seconds,
                    ..
                } => (field, *every_seconds),
                _ => continue,
            };
            if !out.iter().any(|s: &FieldSched| s.name == *name) {
                out.push(FieldSched {
                    name: name.clone(),
                    every_seconds: every.max(0.0),
                    next_time: start_time_s,
                    last_sampled_step: None,
                });
            }
        }
        out
    }

    fn compute_llg_rhs(
        problem: &ExchangeLlgProblem,
        m: &[Vector3],
        h_eff: &[Vector3],
        pure_damping: bool,
    ) -> (Vec<Vector3>, f64) {
        let gamma = problem.dynamics.gyromagnetic_ratio;
        let mut rhs = vec![[0.0_f64; 3]; m.len()];
        let mut max_rhs = 0.0_f64;
        for i in 0..m.len() {
            let active = problem
                .active_mask
                .as_ref()
                .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
            let frozen = problem.frozen_spins().is_some_and(|fs| fs.is_frozen(i));
            if !active || frozen {
                continue;
            }
            let mi = m[i];
            let hi = h_eff[i];
            let alpha = problem.alpha_at(i);
            let pre = -gamma / (1.0 + alpha * alpha);
            let mxh = [
                mi[1] * hi[2] - mi[2] * hi[1],
                mi[2] * hi[0] - mi[0] * hi[2],
                mi[0] * hi[1] - mi[1] * hi[0],
            ];
            let mxmxh = [
                mi[1] * mxh[2] - mi[2] * mxh[1],
                mi[2] * mxh[0] - mi[0] * mxh[2],
                mi[0] * mxh[1] - mi[1] * mxh[0],
            ];
            let dm = if pure_damping {
                [
                    pre * alpha * mxmxh[0],
                    pre * alpha * mxmxh[1],
                    pre * alpha * mxmxh[2],
                ]
            } else {
                [
                    pre * (mxh[0] + alpha * mxmxh[0]),
                    pre * (mxh[1] + alpha * mxmxh[1]),
                    pre * (mxh[2] + alpha * mxmxh[2]),
                ]
            };
            rhs[i] = dm;
            max_rhs = max_rhs.max((dm[0] * dm[0] + dm[1] * dm[1] + dm[2] * dm[2]).sqrt());
        }
        (rhs, max_rhs)
    }

    fn normalize_active_spins(problem: &ExchangeLlgProblem, m: &mut [Vector3]) {
        for (i, mi) in m.iter_mut().enumerate() {
            let active = problem
                .active_mask
                .as_ref()
                .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
            if !active {
                *mi = [0.0; 3];
                continue;
            }
            if let Some(fs) = problem.frozen_spins() {
                if fs.is_frozen(i) {
                    if let Some(ref_m) = fs.reference().get(i).copied() {
                        *mi = ref_m;
                        continue;
                    }
                }
            }
            let n = (mi[0] * mi[0] + mi[1] * mi[1] + mi[2] * mi[2]).sqrt();
            if n > 1.0e-30 {
                mi[0] /= n;
                mi[1] /= n;
                mi[2] /= n;
            }
        }
    }

    fn mean_magnetization(problem: &ExchangeLlgProblem, m: &[Vector3]) -> [f64; 3] {
        let mut sum = [0.0_f64; 3];
        let mut cnt = 0usize;
        for (i, mi) in m.iter().enumerate() {
            let active = problem
                .active_mask
                .as_ref()
                .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
            if active {
                sum[0] += mi[0];
                sum[1] += mi[1];
                sum[2] += mi[2];
                cnt += 1;
            }
        }
        if cnt == 0 {
            [0.0; 3]
        } else {
            let inv = 1.0 / cnt as f64;
            [sum[0] * inv, sum[1] * inv, sum[2] * inv]
        }
    }

    fn build_hpc_provenance(
        info: &NativeRuntimeInfoJson,
        mpi_parity: Option<&NativeMpiParityJson>,
        is_direct_min: bool,
        relax: Option<&fullmag_ir::RelaxationControlIR>,
        integrator: Option<IntegratorChoice>,
        pure_damping: bool,
    ) -> ExecutionProvenance {
        let mut prov = ExecutionProvenance {
            execution_engine: "fdm_cpu_native_hpc".to_string(),
            precision: "double".to_string(),
            fft_backend: Some("rustfft".to_string()),
            resolved_realization: Some("fdm_cpu_native_hpc".to_string()),
            resolved_linear_solver: Some(info.resolved_linear_solver.clone()),
            fdm_cpu_native_hpc: Some(FdmCpuNativeHpcProvenance {
                simd_isa: info.simd_isa.clone(),
                avx512_supported: info.avx512_supported,
                brick_tile: info.brick_tile,
                omp_max_threads: info.omp_max_threads,
                proc_maps_has_libgomp: info.proc_maps_has_libgomp,
                proc_maps_has_libiomp5: info.proc_maps_has_libiomp5,
                mkl_mtype: info.mkl_mtype,
                mkl_ooc_mode: info.mkl_ooc_mode,
                mkl_iparm_23: info.mkl_iparm_23,
                mkl_iparm_24: info.mkl_iparm_24,
                mkl_iparm_59: info.mkl_iparm_59,
                mkl_csr_storage: info.mkl_csr_storage.clone(),
                n_dof: info.n_dof,
                rbm_modes: info.rbm_modes,
                mpi_world_size: info.mpi_world_size,
                mpi_rank: info.mpi_rank,
                mpi_grid: info.mpi_grid,
                mpi_halo_width: info.mpi_halo_width,
                mpi_parity_rel_u_diff: mpi_parity.map(|p| p.rel_u_diff),
                mpi_parity_rel_e_el_diff: mpi_parity.map(|p| p.rel_e_el_diff),
            }),
            llg_mode: Some(if pure_damping {
                "pure_damping".to_string()
            } else {
                "precessional".to_string()
            }),
            ..ExecutionProvenance::default()
        };
        if let Some(ig) = integrator {
            let s = format!("{ig:?}").to_lowercase();
            prov.requested_integrator = Some(s.clone());
            prov.resolved_integrator = Some(s);
        }
        if is_direct_min {
            if let Some(ctrl) = relax {
                let algo = ctrl.algorithm.as_str().to_string();
                prov.requested_energy_minimizer = Some(algo.clone());
                prov.resolved_energy_minimizer = Some(algo);
                prov.energy_minimizer_realization =
                    Some("fdm_cpu_native_hpc_direct_minimizer".to_string());
            }
        }
        prov
    }

    pub(super) fn run_probe_json(case_name: &str) -> Result<String, RunError> {
        let c_case = CString::new(case_name).map_err(|e| RunError {
            message: format!("invalid probe case name: {e}"),
        })?;
        let mut buf = vec![0u8; 65536];
        let rc = unsafe {
            ffi::fullmag_fdm_cpu_hpc_probe_v1(
                c_case.as_ptr(),
                buf.as_mut_ptr() as *mut std::os::raw::c_char,
                buf.len() as u64,
            )
        };
        let cstr = unsafe { CStr::from_ptr(buf.as_ptr() as *const std::os::raw::c_char) };
        let txt = cstr.to_string_lossy().into_owned();
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(RunError {
                message: format!("fullmag_fdm_cpu_hpc_probe_v1('{case_name}') failed (rc={rc}): {txt}"),
            });
        }
        Ok(txt)
    }

    fn pull_magnetic_density_to_layers(
        handle: &NativeCpuHpcHandle, mapping: &MultilayerMagneticMapping,
    ) -> Result<Vec<Vec<f64>>, RunError> {
        let count = mapping.table.cell_overlaps.iter().map(Vec::len).sum();
        let mut density = vec![0.0; count];
        if count > 0 {
            let rc = unsafe { ffi::fullmag_fdm_cpu_hpc_copy_mech_field_f64_v1(handle.raw,
                ffi::FULLMAG_FDM_MECH_FIELD_EDEN_MEL_SAMPLE, density.as_mut_ptr(), count as u64) };
            if rc != ffi::FULLMAG_FDM_OK { return Err(RunError {
                message: format!("native HPC magnetic-sample energy readback failed (rc={rc})"),
            }); }
        }
        let mut out: Vec<_> = mapping.layer_cells.iter().map(|&[nx,ny,nz]| vec![0.; nx*ny*nz]).collect();
        for (ov, e) in mapping.table.cell_overlaps.iter().flatten().zip(density) {
            out[ov.layer][ov.native_idx] += ov.overlap_vol / mapping.table.layer_native_volumes[ov.layer] * e;
        }
        Ok(out)
    }

    fn lin_comb_m(base: &[[f64; 3]], h: f64, terms: &[(&[[f64; 3]], f64)], out: &mut Vec<[f64; 3]>) {
        out.resize(base.len(), [0.0; 3]);
        out.copy_from_slice(base);
        for &(k, w) in terms {
            if w == 0.0 {
                continue;
            }
            let s = h * w;
            for (dst, kv) in out.iter_mut().zip(k.iter()) {
                dst[0] += s * kv[0];
                dst[1] += s * kv[1];
                dst[2] += s * kv[2];
            }
        }
    }

    fn normalize_active_m_flat(m: &mut [[f64; 3]], active_mask: Option<&[bool]>) {
        for (i, v) in m.iter_mut().enumerate() {
            if active_mask.is_some_and(|mask| !mask.get(i).copied().unwrap_or(false)) {
                *v = [0.0; 3];
                continue;
            }
            let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            if n > 1.0e-30 {
                v[0] /= n;
                v[1] /= n;
                v[2] /= n;
            }
        }
    }

    fn max_spin_rotation_rad(
        m_old: &[[f64; 3]],
        m_new: &[[f64; 3]],
        active_mask: Option<&[bool]>,
    ) -> f64 {
        let mut max_ang = 0.0_f64;
        for (i, (a, b)) in m_old.iter().zip(m_new.iter()).enumerate() {
            if active_mask.is_some_and(|mask| !mask.get(i).copied().unwrap_or(false)) {
                continue;
            }
            let na = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            let nb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
            if na <= 1.0e-30 || nb <= 1.0e-30 {
                continue;
            }
            let d = ((a[0] * b[0] + a[1] * b[1] + a[2] * b[2]) / (na * nb)).clamp(-1.0, 1.0);
            max_ang = max_ang.max(d.acos());
        }
        max_ang
    }

    #[derive(Debug, Clone, Copy)]
    struct HpcAdaptiveStepConfig {
        atol_m: f64,
        rtol_m: f64,
        atol_u: f64,
        rtol_u: f64,
        renormalize_final_m: bool,
        force_accept: bool,
    }

    #[derive(Debug, Clone, Copy)]
    struct HpcAdaptiveStepOutcome {
        accepted: bool,
        eta_m: f64,
        eta_u: f64,
        eta_total: f64,
        fsal_reused: bool,
        rhs_evals: usize,
        max_spin_rotation_rad: f64,
    }

    /// Stage-synchronized Dormand–Prince 5(4) (`RK45`) + Cubic Hermite multirate step
    /// matching `fullmag_engine::fdm::cpu::elastodynamics::step_dp45_hermite_coupled` 1-to-1!
    #[allow(clippy::too_many_arguments)]
    fn step_dp45_hermite_hpc<FMap, FRhs>(
        handle: &mut NativeCpuHpcHandle,
        is_quasistatic: bool,
        m: &mut [[f64; 3]],
        active_mask: Option<&[bool]>,
        fsal_k1: &mut Option<Vec<[f64; 3]>>,
        t_s: f64,
        h: f64,
        cfg: HpcAdaptiveStepConfig,
        mut map_to_mech: FMap,
        mut eval_llg_rhs: FRhs,
    ) -> Result<HpcAdaptiveStepOutcome, RunError>
    where
        FMap: FnMut(&[[f64; 3]], &mut Vec<[f64; 3]>),
        FRhs: FnMut(&mut NativeCpuHpcHandle, &[[f64; 3]], f64, &mut [[f64; 3]]) -> Result<(), RunError>,
    {
        const C: [f64; 7] = [0.0, 1.0 / 5.0, 3.0 / 10.0, 4.0 / 5.0, 8.0 / 9.0, 1.0, 1.0];
        const A21: f64 = 1.0 / 5.0;
        const A3: [f64; 2] = [3.0 / 40.0, 9.0 / 40.0];
        const A4: [f64; 3] = [44.0 / 45.0, -56.0 / 15.0, 32.0 / 9.0];
        const A5: [f64; 4] = [
            19372.0 / 6561.0,
            -25360.0 / 2187.0,
            64448.0 / 6561.0,
            -212.0 / 729.0,
        ];
        const A6: [f64; 5] = [
            9017.0 / 3168.0,
            -355.0 / 33.0,
            46732.0 / 5247.0,
            49.0 / 176.0,
            -5103.0 / 18656.0,
        ];
        const B: [f64; 6] = [
            35.0 / 384.0,
            0.0,
            500.0 / 1113.0,
            125.0 / 192.0,
            -2187.0 / 6784.0,
            11.0 / 84.0,
        ];
        const E: [f64; 7] = [
            71.0 / 57600.0,
            0.0,
            -71.0 / 16695.0,
            71.0 / 1920.0,
            -17253.0 / 339200.0,
            22.0 / 525.0,
            -1.0 / 40.0,
        ];

        let n = m.len();
        let mut rhs_evals = 0usize;
        let (k1, fsal_reused) = if let Some(cached) = fsal_k1.take().filter(|v| v.len() == n) {
            (cached, true)
        } else {
            let mut k = vec![[0.0; 3]; n];
            eval_llg_rhs(handle, m, t_s, &mut k)?;
            rhs_evals += 1;
            (k, false)
        };

        handle.snapshot_save()?;
        let mut m_stage = vec![[0.0; 3]; n];
        let mut m_a = vec![[0.0; 3]; n];
        let mut m_b = vec![[0.0; 3]; n];
        let mut m_mech_a = Vec::new();
        let mut m_mech_b = Vec::new();
        let mut dm_mech = Vec::new();

        macro_rules! advance_stage {
            ($th0:expr, $th1:expr, $m_cur:expr) => {{
                if is_quasistatic {
                    map_to_mech($m_cur, &mut m_mech_a);
                    handle.solve_quasistatic(&m_mech_a, t_s + $th1 * h)?;
                } else {
                    lin_comb_m(m, h, &[(&k1, $th0)], &mut m_a);
                    lin_comb_m(m, h, &[(&k1, $th1)], &mut m_b);
                    map_to_mech(&m_a, &mut m_mech_a);
                    map_to_mech(&m_b, &mut m_mech_b);
                    if handle.has_any_barnett {
                        map_to_mech(&k1, &mut dm_mech);
                        handle.set_dm_dt(Some(&dm_mech))?;
                    }
                    handle.advance_stage(t_s + $th0 * h, ($th1 - $th0) * h, &m_mech_a, &m_mech_b)?;
                    if handle.has_any_barnett {
                        handle.set_dm_dt(None)?;
                    }
                }
            }};
        }

        // Stage 2 at c2
        lin_comb_m(m, h, &[(&k1, A21)], &mut m_stage);
        advance_stage!(C[0], C[1], &m_stage);
        let mut k2 = vec![[0.0; 3]; n];
        eval_llg_rhs(handle, &m_stage, t_s + C[1] * h, &mut k2)?;
        rhs_evals += 1;

        // Stage 3 at c3
        lin_comb_m(m, h, &[(&k1, A3[0]), (&k2, A3[1])], &mut m_stage);
        advance_stage!(C[1], C[2], &m_stage);
        let mut k3 = vec![[0.0; 3]; n];
        eval_llg_rhs(handle, &m_stage, t_s + C[2] * h, &mut k3)?;
        rhs_evals += 1;

        // Stage 4 at c4
        lin_comb_m(m, h, &[(&k1, A4[0]), (&k2, A4[1]), (&k3, A4[2])], &mut m_stage);
        advance_stage!(C[2], C[3], &m_stage);
        let mut k4 = vec![[0.0; 3]; n];
        eval_llg_rhs(handle, &m_stage, t_s + C[3] * h, &mut k4)?;
        rhs_evals += 1;

        // Stage 5 at c5
        lin_comb_m(
            m,
            h,
            &[(&k1, A5[0]), (&k2, A5[1]), (&k3, A5[2]), (&k4, A5[3])],
            &mut m_stage,
        );
        advance_stage!(C[3], C[4], &m_stage);
        let mut k5 = vec![[0.0; 3]; n];
        eval_llg_rhs(handle, &m_stage, t_s + C[4] * h, &mut k5)?;
        rhs_evals += 1;

        // Stage 6 at c6 = 1
        let mut m6 = vec![[0.0; 3]; n];
        lin_comb_m(
            m,
            h,
            &[
                (&k1, A6[0]),
                (&k2, A6[1]),
                (&k3, A6[2]),
                (&k4, A6[3]),
                (&k5, A6[4]),
            ],
            &mut m6,
        );
        advance_stage!(C[4], C[5], &m6);
        let mut k6 = vec![[0.0; 3]; n];
        eval_llg_rhs(handle, &m6, t_s + C[5] * h, &mut k6)?;
        rhs_evals += 1;

        // 5th-order candidate m_next
        let mut m_next = vec![[0.0; 3]; n];
        lin_comb_m(
            m,
            h,
            &[
                (&k1, B[0]),
                (&k2, B[1]),
                (&k3, B[2]),
                (&k4, B[3]),
                (&k5, B[4]),
                (&k6, B[5]),
            ],
            &mut m_next,
        );
        if cfg.renormalize_final_m {
            normalize_active_m_flat(&mut m_next, active_mask);
        }

        // Stage-aligned Cubic Hermite Corrector BEFORE FSAL Stage K_7
        let eta_u = if is_quasistatic {
            map_to_mech(&m_next, &mut m_mech_a);
            handle.solve_quasistatic(&m_mech_a, t_s + h)?;
            0.0
        } else {
            let h_dm0: Vec<[f64; 3]> = k1.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect();
            let h_dm1: Vec<[f64; 3]> = k6.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect();
            let (mut m0_m, mut d0_m, mut m6_m, mut d1_m) =
                (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            map_to_mech(m, &mut m0_m);
            map_to_mech(&h_dm0, &mut d0_m);
            map_to_mech(&m6, &mut m6_m);
            map_to_mech(&h_dm1, &mut d1_m);
            handle.advance_hermite_stages(
                t_s,
                h,
                &C[..6],
                &m0_m,
                &d0_m,
                &m6_m,
                &d1_m,
                cfg.atol_u,
                cfg.rtol_u,
            )?
        };

        // FSAL Stage K_7 evaluated at (m_next, mech_corr, t_s + h)
        let mut k7 = vec![[0.0; 3]; n];
        eval_llg_rhs(handle, &m_next, t_s + h, &mut k7)?;
        rhs_evals += 1;

        let mut eta_m = 0.0_f64;
        for i in 0..n {
            if active_mask.is_some_and(|mask| !mask.get(i).copied().unwrap_or(false)) {
                continue;
            }
            for a in 0..3 {
                let err = h
                    * (E[0] * k1[i][a]
                        + E[2] * k3[i][a]
                        + E[3] * k4[i][a]
                        + E[4] * k5[i][a]
                        + E[5] * k6[i][a]
                        + E[6] * k7[i][a]);
                let scale = cfg.atol_m + cfg.rtol_m * m[i][a].abs().max(m_next[i][a].abs());
                eta_m = eta_m.max(err.abs() / scale.max(1.0e-30));
            }
        }

        let eta_total = eta_m.max(eta_u);
        let max_rot = max_spin_rotation_rad(m, &m_next, active_mask);
        let accepted = cfg.force_accept || (eta_total.is_finite() && eta_total <= 1.0);

        if accepted {
            if !is_quasistatic && handle.has_any_barnett {
                map_to_mech(&k7, &mut dm_mech);
                handle.set_dm_dt(Some(&dm_mech))?;
            }
            m.copy_from_slice(&m_next);
            *fsal_k1 = Some(k7);
        } else {
            handle.snapshot_restore()?;
            *fsal_k1 = Some(k1);
        }

        Ok(HpcAdaptiveStepOutcome {
            accepted,
            eta_m,
            eta_u,
            eta_total,
            fsal_reused,
            rhs_evals,
            max_spin_rotation_rad: max_rot,
        })
    }

    /// Stage-synchronized Bogacki–Shampine 3(2) (`RK23`) + Cubic Hermite multirate step
    /// matching `fullmag_engine::fdm::cpu::elastodynamics::step_rk23_hermite_coupled` 1-to-1!
    #[allow(clippy::too_many_arguments)]
    fn step_rk23_hermite_hpc<FMap, FRhs>(
        handle: &mut NativeCpuHpcHandle,
        is_quasistatic: bool,
        m: &mut [[f64; 3]],
        active_mask: Option<&[bool]>,
        fsal_k1: &mut Option<Vec<[f64; 3]>>,
        t_s: f64,
        h: f64,
        cfg: HpcAdaptiveStepConfig,
        mut map_to_mech: FMap,
        mut eval_llg_rhs: FRhs,
    ) -> Result<HpcAdaptiveStepOutcome, RunError>
    where
        FMap: FnMut(&[[f64; 3]], &mut Vec<[f64; 3]>),
        FRhs: FnMut(&mut NativeCpuHpcHandle, &[[f64; 3]], f64, &mut [[f64; 3]]) -> Result<(), RunError>,
    {
        const C: [f64; 4] = [0.0, 0.5, 0.75, 1.0];
        const B: [f64; 3] = [2.0 / 9.0, 1.0 / 3.0, 4.0 / 9.0];
        const E: [f64; 4] = [-5.0 / 72.0, 1.0 / 12.0, 1.0 / 9.0, -1.0 / 8.0];

        let n = m.len();
        let mut rhs_evals = 0usize;
        let (k1, fsal_reused) = if let Some(cached) = fsal_k1.take().filter(|v| v.len() == n) {
            (cached, true)
        } else {
            let mut k = vec![[0.0; 3]; n];
            eval_llg_rhs(handle, m, t_s, &mut k)?;
            rhs_evals += 1;
            (k, false)
        };

        handle.snapshot_save()?;
        let mut m_stage = vec![[0.0; 3]; n];
        let mut m_a = vec![[0.0; 3]; n];
        let mut m_b = vec![[0.0; 3]; n];
        let mut m_mech_a = Vec::new();
        let mut m_mech_b = Vec::new();
        let mut dm_mech = Vec::new();

        macro_rules! advance_stage {
            ($th0:expr, $th1:expr, $m_cur:expr) => {{
                if is_quasistatic {
                    map_to_mech($m_cur, &mut m_mech_a);
                    handle.solve_quasistatic(&m_mech_a, t_s + $th1 * h)?;
                } else {
                    lin_comb_m(m, h, &[(&k1, $th0)], &mut m_a);
                    lin_comb_m(m, h, &[(&k1, $th1)], &mut m_b);
                    map_to_mech(&m_a, &mut m_mech_a);
                    map_to_mech(&m_b, &mut m_mech_b);
                    if handle.has_any_barnett {
                        map_to_mech(&k1, &mut dm_mech);
                        handle.set_dm_dt(Some(&dm_mech))?;
                    }
                    handle.advance_stage(t_s + $th0 * h, ($th1 - $th0) * h, &m_mech_a, &m_mech_b)?;
                    if handle.has_any_barnett {
                        handle.set_dm_dt(None)?;
                    }
                }
            }};
        }

        // Stage 2 at c2 = 1/2
        lin_comb_m(m, h, &[(&k1, 0.5)], &mut m_stage);
        advance_stage!(C[0], C[1], &m_stage);
        let mut k2 = vec![[0.0; 3]; n];
        eval_llg_rhs(handle, &m_stage, t_s + C[1] * h, &mut k2)?;
        rhs_evals += 1;

        // Stage 3 at c3 = 3/4
        lin_comb_m(m, h, &[(&k2, 0.75)], &mut m_stage);
        advance_stage!(C[1], C[2], &m_stage);
        let mut k3 = vec![[0.0; 3]; n];
        eval_llg_rhs(handle, &m_stage, t_s + C[2] * h, &mut k3)?;
        rhs_evals += 1;

        // Assemble 3rd-order candidate m_next
        let mut m_next = vec![[0.0; 3]; n];
        lin_comb_m(m, h, &[(&k1, B[0]), (&k2, B[1]), (&k3, B[2])], &mut m_next);
        if cfg.renormalize_final_m {
            normalize_active_m_flat(&mut m_next, active_mask);
        }

        // Stage-aligned Cubic Hermite Corrector BEFORE FSAL Stage K_4
        let eta_u = if is_quasistatic {
            map_to_mech(&m_next, &mut m_mech_a);
            handle.solve_quasistatic(&m_mech_a, t_s + h)?;
            0.0
        } else {
            advance_stage!(C[2], C[3], &m_next);
            let mut k_end_pred = vec![[0.0; 3]; n];
            eval_llg_rhs(handle, &m_next, t_s + h, &mut k_end_pred)?;
            rhs_evals += 1;
            let h_dm0: Vec<[f64; 3]> = k1.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect();
            let h_dm1: Vec<[f64; 3]> = k_end_pred
                .iter()
                .map(|v| [h * v[0], h * v[1], h * v[2]])
                .collect();
            let (mut m0_m, mut d0_m, mut m1_m, mut d1_m) =
                (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            map_to_mech(m, &mut m0_m);
            map_to_mech(&h_dm0, &mut d0_m);
            map_to_mech(&m_next, &mut m1_m);
            map_to_mech(&h_dm1, &mut d1_m);
            handle.advance_hermite_stages(
                t_s,
                h,
                &C,
                &m0_m,
                &d0_m,
                &m1_m,
                &d1_m,
                cfg.atol_u,
                cfg.rtol_u,
            )?
        };

        // FSAL Stage K_4 evaluated at (m_next, mech_corr, t_s + h)
        let mut k4 = vec![[0.0; 3]; n];
        eval_llg_rhs(handle, &m_next, t_s + h, &mut k4)?;
        rhs_evals += 1;

        let mut eta_m = 0.0_f64;
        for i in 0..n {
            if active_mask.is_some_and(|mask| !mask.get(i).copied().unwrap_or(false)) {
                continue;
            }
            for a in 0..3 {
                let err = h
                    * (E[0] * k1[i][a]
                        + E[1] * k2[i][a]
                        + E[2] * k3[i][a]
                        + E[3] * k4[i][a]);
                let scale = cfg.atol_m + cfg.rtol_m * m[i][a].abs().max(m_next[i][a].abs());
                eta_m = eta_m.max(err.abs() / scale.max(1.0e-30));
            }
        }

        let eta_total = eta_m.max(eta_u);
        let max_rot = max_spin_rotation_rad(m, &m_next, active_mask);
        let accepted = cfg.force_accept || (eta_total.is_finite() && eta_total <= 1.0);

        if accepted {
            m.copy_from_slice(&m_next);
            *fsal_k1 = Some(k4);
        } else {
            handle.snapshot_restore()?;
            *fsal_k1 = Some(k1);
        }

        Ok(HpcAdaptiveStepOutcome {
            accepted,
            eta_m,
            eta_u,
            eta_total,
            fsal_reused,
            rhs_evals,
            max_spin_rotation_rad: max_rot,
        })
    }

    fn check_step_budget(accepted: u64) -> Result<(), RunError> {
        if accepted >= 10_000_000 {
            return Err(RunError {
                message: format!("fdm_cpu_native_hpc reached {accepted} steps before the stage ended"),
            });
        }
        Ok(())
    }

    /// Execute a single-grid `FdmPlanIR` on the explicit ADR-0032 `fdm_cpu_native_hpc` lane.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_single_grid<'a>(
        plan: &FdmPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        live: Option<LiveStepConsumer<'a>>,
        artifact_writer: Option<ArtifactPipelineSender>,
        terminal: Option<crate::constraints::FdmTerminalContext<'a>>,
    ) -> Result<ExecutedRun, RunError> {
        if live.is_some() || terminal.is_some() {
            return Err(RunError {
                message: "UnsupportedCapability(\"fdm_cpu_native_hpc_live_or_terminal_unsupported\"): fdm_cpu_native_hpc does not support live preview/callbacks or terminal replay".to_string(),
            });
        }
        if plan.precision != ExecutionPrecision::Double {
            return Err(RunError {
                message: "UnsupportedCapability(\"fdm_cpu_native_hpc_precision_unsupported\"): fdm_cpu_native_hpc requires double precision".to_string(),
            });
        }
        let elasto_plan = plan
            .elastodynamics
            .as_ref()
            .filter(|e| e.mode != FdmMechanicalModeIR::PrescribedStrain)
            .ok_or_else(|| RunError {
                message: "UnsupportedCapability(\"fdm_cpu_native_hpc_requires_bidirectional_mechanics\"): fdm_cpu_native_hpc requires active bidirectional elastodynamics/quasistatic mechanics plan".to_string(),
            })?;

        let (problem, mut state) = super::super::reference::build_snapshot_problem_and_state(plan)?;
        let (mut handle, setup_engine, runtime_info) =
            NativeCpuHpcHandle::create(elasto_plan, Some(plan), None)?;
        let is_direct_min = plan.relaxation.as_ref().is_some_and(|c| {
            matches!(
                c.algorithm,
                RelaxationAlgorithmIR::ProjectedGradientBb | RelaxationAlgorithmIR::NonlinearCg
            )
        });
        let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
        let initial_provenance = build_hpc_provenance(
            &runtime_info,
            None,
            is_direct_min,
            plan.relaxation.as_ref(),
            plan.integrator,
            pure_damping_relax,
        );
        let rank0_writer = if runtime_info.mpi_world_size > 1 && runtime_info.mpi_rank != 0 {
            None
        } else {
            artifact_writer
        };
        let mut artifacts = if let Some(writer) = rank0_writer {
            ArtifactRecorder::streaming(initial_provenance, writer)
        } else {
            ArtifactRecorder::in_memory(initial_provenance)
        };
        let mapping = SingleGridMagneticMapping::from_fdm_plan(
            plan,
            &setup_engine.grid,
            elasto_plan.mag_subgrid_offset,
        );
        let mut ws = problem.try_create_workspace().map_err(|error| RunError {
            message: error.to_string(),
        })?;
        let initial_magnetization = state.magnetization().to_vec();
        let mut m = initial_magnetization.clone();
        let start_time = state.time_seconds;
        let mut field_schedules = collect_field_schedules(outputs, start_time);
        artifacts.start_field_schedule(start_time, FieldScheduleClock::Mechanics(start_time))?;
        let mut steps: Vec<StepStats> = Vec::new();
        let mut step_count = 0u64;
        let mut mechanical_grid = crate::schedules::MechanicalGrid::default();
        let mut last_dt = 0.0_f64;

        let eval_coupled = |m_eval: &[Vector3],
                            field_time: fullmag_engine::fdm::FieldTime,
                            ws_in: &mut FftWorkspace,
                            hnd: &mut NativeCpuHpcHandle|
         -> Result<
            (
                fullmag_engine::EffectiveFieldObservables,
                Vec<Vector3>,
                MechanicalEnergySummary,
            ),
            RunError,
        > {
            let t_s = field_time.seconds;
            let mut obs = problem.observe_vectors_with_workspace(m_eval, ws_in, field_time);
            let mut m_mech = Vec::new();
            mapping.map_aos_to_mech(&setup_engine.grid, m_eval, &mut m_mech);
            let (h_mel_mech, mech_sum) = hnd.eval_h_mel_and_energies(&m_mech, t_s)?;
            let h_mel_mag = map_h_mel_mech_to_mag(&setup_engine.grid, &mapping, &h_mel_mech);
            let mut max_h = 0.0_f64;
            let mut max_t = 0.0_f64;
            for i in 0..obs.effective_field.len() {
                let active = problem
                    .active_mask
                    .as_ref()
                    .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
                if !active {
                    continue;
                }
                obs.effective_field[i][0] += h_mel_mag[i][0];
                obs.effective_field[i][1] += h_mel_mag[i][1];
                obs.effective_field[i][2] += h_mel_mag[i][2];
                let h = obs.effective_field[i];
                max_h = max_h.max((h[0] * h[0] + h[1] * h[1] + h[2] * h[2]).sqrt());
                if !problem.frozen_spins().is_some_and(|fs| fs.is_frozen(i)) {
                    let mi = m_eval[i];
                    let cx = mi[1] * h[2] - mi[2] * h[1];
                    let cy = mi[2] * h[0] - mi[0] * h[2];
                    let cz = mi[0] * h[1] - mi[1] * h[0];
                    max_t = max_t.max((cx * cx + cy * cy + cz * cz).sqrt());
                }
            }
            obs.max_effective_field_amplitude = max_h;
            obs.max_torque_Apm = max_t;
            obs.max_torque_all_Apm = max_t;
            Ok((obs, h_mel_mag, mech_sum))
        };

        let rotated_only = super::super::elastodynamics_driver::has_rotated_only_dmi(&problem);
        let make_stats = |step: u64,
                          time: f64,
                          dt: f64,
                          wall_ns: u64,
                          m_cur: &[Vector3],
                          obs: &fullmag_engine::EffectiveFieldObservables,
                          mech: MechanicalEnergySummary,
                          max_dm_dt: f64|
         -> StepStats {
            let mm = mean_magnetization(&problem, m_cur);
            let (e_dmi, e_rotated_dmi) =
                crate::types::split_rotated_only_dmi_energy(rotated_only, obs.dmi_energy_joules);
            StepStats {
                step,
                time,
                dt,
                mx: mm[0],
                my: mm[1],
                mz: mm[2],
                e_ex: obs.exchange_energy_joules,
                e_demag: obs.demag_energy_joules,
                e_ext: obs.external_energy_joules,
                e_ani: obs.anisotropy_energy_joules,
                e_dmi,
                e_rotated_dmi,
                e_mel: mech.e_mel,
                e_el: mech.e_el,
                e_kin_el: mech.e_kin_el,
                e_elec: mech.e_elec,
                h_piezo: mech.h_piezo,
                e_total: obs.total_energy_joules
                    + if elasto_plan.has_piezoelectricity {
                        mech.h_piezo
                    } else {
                        mech.e_el
                    }
                    + mech.e_mel
                    + mech.e_kin_el,
                elastic_residual_norm: mech.elastic_residual_norm,
                gauss_residual_norm: mech.gauss_residual_norm,
                max_dm_dt,
                max_rhs_norm_per_s: max_dm_dt,
                max_rhs_all_norm_per_s: max_dm_dt,
                max_h_eff: obs.max_effective_field_amplitude,
                max_h_demag: obs.max_demag_field_amplitude,
                max_torque_Apm: obs.max_torque_Apm,
                max_torque_all_Apm: obs.max_torque_all_Apm,
                max_torque_T: obs.max_torque_Apm * MU0,
                wall_time_ns: wall_ns,
                ..StepStats::default()
            }
        };

        // Strictly non-mutating snapshot recorder (Audit P0.1 save-list invariance!)
        let record_snapshots = |names: &[String],
                                m_cur: &[Vector3],
                                step: u64,
                                time: f64,
                                solver_dt: f64,
                                ws_in: &mut FftWorkspace,
                                hnd: &mut NativeCpuHpcHandle,
                                art: &mut ArtifactRecorder|
         -> Result<(), RunError> {
            if names.is_empty() {
                return Ok(());
            }
            let (obs, h_mel_mag, _) = eval_coupled(m_cur, time.into(), ws_in, hnd)?;
            let mut eden_mel_mag = vec![0.0_f64; m_cur.len()];
            if names.iter().any(|n| n == "eden_total") {
                let eden_snap =
                    hnd.copy_mech_field("eden_mel", None, step, time, solver_dt)?;
                let [mnx, mny, mnz] = mapping.mag_cells;
                let [ox, oy, oz] = mapping.mag_subgrid_offset;
                for iz in 0..mnz {
                    for iy in 0..mny {
                        for ix in 0..mnx {
                            let mag_idx = iz * mny * mnx + iy * mnx + ix;
                            let (gx, gy, gz) = (ix + ox, iy + oy, iz + oz);
                            if gx < setup_engine.grid.nx
                                && gy < setup_engine.grid.ny
                                && gz < setup_engine.grid.nz
                            {
                                eden_mel_mag[mag_idx] =
                                    eden_snap.values[setup_engine.grid.cell_idx(gx, gy, gz)];
                            }
                        }
                    }
                }
            }
            let mut tmp_state = problem.new_state(m_cur.to_vec()).map_err(|e| RunError {
                message: format!("snapshot magnetic state: {e}"),
            })?;
            tmp_state.time_seconds = time;
            for name in names {
                if super::super::elastodynamics_driver::is_mechanical_field_name(name) {
                    let snap =
                        hnd.copy_mech_field(name, Some(&h_mel_mag), step, time, solver_dt)?;
                    art.record_field_snapshot(snap)?;
                } else {
                    let snap = super::super::reference::materialize_coupled_magnetic_field_snapshot(
                        &problem,
                        &tmp_state,
                        Some(&obs),
                        &h_mel_mag,
                        &eden_mel_mag,
                        name,
                        step,
                        time,
                        solver_dt,
                        step.saturating_add(1),
                    )?;
                    art.record_field_snapshot(snap)?;
                }
            }
            Ok(())
        };

        if !is_direct_min && elasto_plan.mode == FdmMechanicalModeIR::Quasistatic {
            let mut m_mech = Vec::new();
            mapping.map_aos_to_mech(&setup_engine.grid, &m, &mut m_mech);
            handle.solve_quasistatic(&m_mech, start_time)?;
        }

        let completion: StageCompletionIR;
        if is_direct_min {
            let control = plan.relaxation.as_ref().expect("direct min");
            let use_ncg = control.algorithm == RelaxationAlgorithmIR::NonlinearCg;
            let wall_start = Instant::now();

            let eval_red = |m_ev: &[Vector3],
                            ws_in: &mut FftWorkspace,
                            hnd: &mut NativeCpuHpcHandle|
             -> Result<
                (
                    f64,
                    Vec<Vector3>,
                    fullmag_engine::EffectiveFieldObservables,
                    MechanicalEnergySummary,
                ),
                RunError,
            > {
                let mut m_mech = Vec::new();
                mapping.map_aos_to_mech(&setup_engine.grid, m_ev, &mut m_mech);
                hnd.solve_quasistatic(&m_mech, start_time)?;
                let (obs, _, me) = eval_coupled(m_ev, start_time.into(), ws_in, hnd)?;
                let e_red = super::super::quasistatic_objective::reduced_quasistatic_energy(
                    obs.total_energy_joules,
                    me,
                    elasto_plan.has_piezoelectricity,
                    hnd.quasistatic_load_potential_j()?,
                );
                                let heff = obs.effective_field.clone();
                Ok((e_red, heff, obs, me))
            };
            let tangent_grad = |m_c: &[Vector3], h_e: &[Vector3]| -> Vec<Vector3> {
                let mut g = vec![[0.0; 3]; m_c.len()];
                for i in 0..m_c.len() {
                    let active = problem
                        .active_mask
                        .as_ref()
                        .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
                    if !active || problem.frozen_spins().is_some_and(|fs| fs.is_frozen(i)) {
                        continue;
                    }
                    let mh = dot(m_c[i], h_e[i]);
                    g[i] = sub(scale(m_c[i], mh), h_e[i]);
                }
                g
            };

            let (mut e_cur, h_init, mut obs_cur, mut mech_cur) =
                eval_red(&m, &mut ws, &mut handle)?;
            let mut g_cur = tangent_grad(&m, &h_init);
            let mut d_cur: Vec<Vector3> = g_cur.iter().map(|g| [-g[0], -g[1], -g[2]]).collect();
            let mut step_size = 1.0 / obs_cur.max_effective_field_amplitude.max(1.0);
            let mut energy_window = RelaxationEnergyPlateauWindow::default();
            loop {
                let stats = make_stats(
                    step_count,
                    state.time_seconds,
                    0.0,
                    wall_start.elapsed().as_nanos() as u64,
                    &m,
                    &obs_cur,
                    mech_cur,
                    0.0,
                );
                let (due, end) = super::super::elastodynamics_driver::record_relaxation_state(
                    control,
                    &mut energy_window,
                    &mut artifacts,
                    &mut steps,
                    stats,
                    e_cur,
                    field_schedules.iter().map(|s| s.name.as_str()),
                )?;
                record_snapshots(
                    &due,
                    &m,
                    step_count,
                    state.time_seconds,
                    0.0,
                    &mut ws,
                    &mut handle,
                    &mut artifacts,
                )?;
                if let Some(done) = end {
                    completion = done;
                    break;
                }

                let mut accepted = false;
                let mut alpha = step_size;
                let mut m_trial = vec![[0.0; 3]; m.len()];
                let mut dir_deriv: f64 = g_cur
                    .iter()
                    .zip(&d_cur)
                    .enumerate()
                    .map(|(i, (gi, di))| {
                        MU0 * problem.ms_at(i) * problem.cell_size.volume() * dot(*gi, *di)
                    })
                    .sum();
                if use_ncg && dir_deriv >= 0.0 {
                    for i in 0..d_cur.len() {
                        d_cur[i] = [-g_cur[i][0], -g_cur[i][1], -g_cur[i][2]];
                    }
                    dir_deriv = g_cur
                        .iter()
                        .enumerate()
                        .map(|(i, gi)| {
                            -MU0 * problem.ms_at(i) * problem.cell_size.volume() * dot(*gi, *gi)
                        })
                        .sum();
                }
                if !dir_deriv.is_finite() || dir_deriv >= -1.0e-300 {
                    return Err(RunError {
                        message: format!(
                            "coupled FDM relaxation has no descent direction at step {step_count} before meeting its stop criteria"
                        ),
                    });
                }
                handle.snapshot_save()?;
                for _bt in 0..25 {
                    for i in 0..m.len() {
                        let active = problem
                            .active_mask
                            .as_ref()
                            .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
                        if !active {
                            m_trial[i] = [0.0; 3];
                            continue;
                        }
                        let tr = [
                            m[i][0] + alpha * d_cur[i][0],
                            m[i][1] + alpha * d_cur[i][1],
                            m[i][2] + alpha * d_cur[i][2],
                        ];
                        m_trial[i] = normalized(tr).unwrap_or(m[i]);
                    }
                    normalize_active_spins(&problem, &mut m_trial);
                    let (e_trial, h_trial, obs_trial, mech_trial) =
                        eval_red(&m_trial, &mut ws, &mut handle)?;
                    if super::super::quasistatic_objective::armijo_accepts(e_cur, e_trial, alpha, dir_deriv) {
                        let g_trial = tangent_grad(&m_trial, &h_trial);
                        if use_ncg {
                            // True Riemannian Polak-Ribiere+ (PR+) conjugate gradient with tangent-space transport:
                            let mut g_old_sq = 0.0;
                            let mut pr_num = 0.0;
                            let mut ss = 0.0;
                            let mut sy = 0.0;
                            for i in 0..m.len() {
                                let s_i = sub(m_trial[i], m[i]);
                                let y_i = sub(g_trial[i], g_cur[i]);
                                ss += dot(s_i, s_i);
                                sy += dot(s_i, y_i);
                                g_old_sq += dot(g_cur[i], g_cur[i]);
                                // Transport g_cur[i] to T_{m_trial[i]} S^2
                                let proj_g = dot(g_cur[i], m_trial[i]);
                                let g_prev_t = sub(g_cur[i], scale(m_trial[i], proj_g));
                                let dg = sub(g_trial[i], g_prev_t);
                                pr_num += dot(g_trial[i], dg);
                            }
                            let beta_pr = if g_old_sq > 1.0e-30 && (step_count + 1) % 50 != 0 {
                                (pr_num / g_old_sq).max(0.0).min(10.0)
                            } else {
                                0.0
                            };
                            let mut d_next = vec![[0.0; 3]; m.len()];
                            for i in 0..m.len() {
                                let proj_d = dot(d_cur[i], m_trial[i]);
                                let d_t = sub(d_cur[i], scale(m_trial[i], proj_d));
                                d_next[i] = [
                                    -g_trial[i][0] + beta_pr * d_t[0],
                                    -g_trial[i][1] + beta_pr * d_t[1],
                                    -g_trial[i][2] + beta_pr * d_t[2],
                                ];
                            }
                            d_cur = d_next;
                            step_size = if sy > 1.0e-30 && ss > 0.0 {
                                (ss / sy).clamp(1.0e-15, 1.0e3)
                            } else {
                                (alpha * 1.5).clamp(1.0e-15, 1.0e3)
                            };
                        } else {
                            let (mut ss, mut sy) = (0.0, 0.0);
                            for i in 0..m.len() {
                                let s_i = sub(m_trial[i], m[i]);
                                let y_i = sub(g_trial[i], g_cur[i]);
                                ss += dot(s_i, s_i);
                                sy += dot(s_i, y_i);
                            }
                            step_size = if sy > 1.0e-30 && ss > 0.0 {
                                (ss / sy).clamp(1.0e-15, 1.0e3)
                            } else {
                                alpha
                            };
                            d_cur = g_trial.iter().map(|g| [-g[0], -g[1], -g[2]]).collect();
                        }
                        m = m_trial;
                        e_cur = e_trial;
                        obs_cur = obs_trial;
                        mech_cur = mech_trial;
                        g_cur = g_trial;
                        step_count += 1;
                        accepted = true;
                        break;
                    }
                    handle.snapshot_restore()?;
                    alpha *= 0.5;
                }
                if !accepted {
                    return Err(RunError {
                        message: format!(
                            "coupled FDM {:?} failed Armijo line search after 25 trials at step {step_count}, potential {e_cur:e} J",
                            control.algorithm
                        ),
                    });
                }
            }
            state.set_magnetization(m.clone()).map_err(|e| RunError {
                message: format!("updating relaxed magnetization: {e}"),
            })?;
        } else {
            // Coupled time-domain integration (Heun, RK4, RK23+Hermite, DP45+Hermite)
            let integrator = plan.integrator.unwrap_or(IntegratorChoice::Heun);
            if integrator == IntegratorChoice::Abm3 {
                return Err(RunError {
                    message: "IntegratorChoice::Abm3 is not supported for fdm_cpu_native_hpc; select Rk45, Rk23, Rk4, or Heun".to_string(),
                });
            }
            let timestep_policy = crate::resolve_timestep_policy(
                plan.integrator,
                plan.fixed_timestep,
                plan.adaptive_timestep.as_ref(),
                crate::types::TimestepExecutionLane::fdm_cpu(),
            )?;
            let mut dt = timestep_policy.initial_dt();
            let target_end = mechanical_stage_end(start_time, until_seconds, plan.relaxation.is_some())?;
            let is_quasistatic = elasto_plan.mode == FdmMechanicalModeIR::Quasistatic;
            let compute_single_rhs =
                |hnd: &NativeCpuHpcHandle,
                 m_in: &[Vector3],
                 h_eff: &[Vector3],
                 field_time: fullmag_engine::fdm::FieldTime|
                 -> Result<(Vec<Vector3>, f64), RunError> {
                    let (mut rhs, mut max_rhs) =
                        compute_llg_rhs(&problem, m_in, h_eff, pure_damping_relax);
                    if !pure_damping_relax {
                        if let Some(max) = problem
                            .add_coupled_direct_torques(m_in, field_time, &mut rhs)
                            .map_err(|e| RunError { message: e.to_string() })?
                        {
                            max_rhs = max;
                        }
                    }
                    if hnd.has_any_barnett && !is_quasistatic && !pure_damping_relax {
                        let omega_mech = hnd.copy_omega_lat_dot()?;
                        let omega_mag = map_barnett_omega_mech_to_mag(
                            &setup_engine.grid,
                            &mapping,
                            &omega_mech,
                        );
                        max_rhs = add_barnett_torque_to_rhs(&problem, m_in, &omega_mag, &mut rhs);
                    }
                    Ok((rhs, max_rhs))
                };

            let (init_obs, _, init_mech) =
                eval_coupled(&m, state.time_seconds.into(), &mut ws, &mut handle)?;
            let (_, init_dm) = compute_single_rhs(
                &handle, &m, &init_obs.effective_field,
                state.time_seconds.into(),
            )?;
            let init_stats =
                make_stats(0, state.time_seconds, 0.0, 0, &m, &init_obs, init_mech, init_dm);
            artifacts.record_scalar(&init_stats)?;
            steps.push(init_stats);

            let mut due0 = Vec::new();
            for sched in &mut field_schedules {
                if FieldScheduleClock::Mechanics(start_time).advance_autosave_if_due(
                    &mut sched.next_time, sched.every_seconds, state.time_seconds,
                ) {
                    due0.push(sched.name.clone());
                    sched.last_sampled_step = Some(0);
                }
            }
            record_snapshots(
                &due0,
                &m,
                0,
                state.time_seconds,
                0.0,
                &mut ws,
                &mut handle,
                &mut artifacts,
            )?;

            let mut m_mech_a = Vec::new();
            let mut m_mech_b = Vec::new();
            let mut dm_mech = Vec::new();
            let mut step_sync = |hnd: &mut NativeCpuHpcHandle,
                                 t0: f64,
                                 dt_s: f64,
                                 m0: &[Vector3],
                                 m1: &[Vector3],
                                 dm_dt_opt: Option<&[Vector3]>|
             -> Result<(), RunError> {
                mapping.map_aos_to_mech(&setup_engine.grid, m0, &mut m_mech_a);
                mapping.map_aos_to_mech(&setup_engine.grid, m1, &mut m_mech_b);
                if is_quasistatic {
                    hnd.solve_quasistatic(&m_mech_b, t0 + dt_s)?;
                } else {
                    if hnd.has_any_barnett {
                        if let Some(dm_dt) = dm_dt_opt {
                            mapping.map_aos_to_mech(&setup_engine.grid, dm_dt, &mut dm_mech);
                            hnd.set_dm_dt(Some(&dm_mech))?;
                        } else {
                            hnd.set_dm_dt(None)?;
                        }
                    }
                    hnd.advance_stage(t0, dt_s, &m_mech_a, &m_mech_b)?;
                    if hnd.has_any_barnett {
                        hnd.set_dm_dt(None)?;
                    }
                }
                Ok(())
            };

            let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
            let mut torque_confirmation = RelaxationTorqueConfirmation::default();
            let mut completion_metrics = RelaxationCompletionMetrics::default();
            let mut fsal_k1: Option<Vec<Vector3>> = None;

            let mut drive_events = crate::time_events::build_resolved_stage_event_schedule_with_origin(
                &plan.field_drives,
                &plan.solved_antenna_drive_bases,
                start_time,
                plan.time_stage.waveform_origin_time_s(),
                target_end,
                &[],
                0.0,
            );
            crate::time_events::extend_absolute_time_expression_events(
                &mut drive_events,
                plan.slonczewski_time_expression.as_ref(),
                start_time,
                target_end,
            );
            while let Some((mut h, mut next_time, boundary)) =
                drive_events.next_coupled_interval(plan, state.time_seconds, target_end, dt)?
            {
                check_step_budget(step_count)?;
                let t0 = state.time_seconds;
                let wall_t = Instant::now();
                let mut step_rejected_attempts = 0u32;
                let mut step_rhs_evals = 0u32;
                let mut step_fsal_reused = false;
                let mut step_error_estimate: Option<f64> = None;
                let mut step_dt_suggested: Option<f64> = None;

                match integrator {
                    IntegratorChoice::Heun => {
                        if !is_quasistatic {
                            handle.snapshot_save()?;
                        }
                        let (obs1, _, _) = eval_coupled(&m, t0.into(), &mut ws, &mut handle)?;
                        let (k1, _) = compute_single_rhs(
                            &handle, &m, &obs1.effective_field,
                            fullmag_engine::fdm::FieldTime::outgoing(t0),
                        )?;
                        let mut m_pred: Vec<Vector3> = m
                            .iter()
                            .zip(&k1)
                            .map(|(mi, ki)| [mi[0] + h * ki[0], mi[1] + h * ki[1], mi[2] + h * ki[2]])
                            .collect();
                        normalize_active_spins(&problem, &mut m_pred);
                        step_sync(&mut handle, t0, h, &m, &m_pred, Some(&k1))?;
                        let (obs2, _, _) = eval_coupled(
                            &m_pred, fullmag_engine::fdm::FieldTime::incoming(next_time), &mut ws, &mut handle,
                        )?;
                        let (k2, _) = compute_single_rhs(
                            &handle, &m_pred, &obs2.effective_field,
                            fullmag_engine::fdm::FieldTime::incoming(next_time),
                        )?;
                        let mut m_next: Vec<Vector3> = (0..m.len())
                            .map(|i| {
                                [
                                    m[i][0] + 0.5 * h * (k1[i][0] + k2[i][0]),
                                    m[i][1] + 0.5 * h * (k1[i][1] + k2[i][1]),
                                    m[i][2] + 0.5 * h * (k1[i][2] + k2[i][2]),
                                ]
                            })
                            .collect();
                        normalize_active_spins(&problem, &mut m_next);
                        if is_quasistatic {
                            let mut mm = Vec::new();
                            mapping.map_aos_to_mech(&setup_engine.grid, &m_next, &mut mm);
                            handle.solve_quasistatic(&mm, t0 + h)?;
                        } else {
                            let m_diff: f64 = m_next
                                .iter()
                                .zip(&m_pred)
                                .map(|(a, b)| {
                                    (a[0] - b[0]).powi(2)
                                        + (a[1] - b[1]).powi(2)
                                        + (a[2] - b[2]).powi(2)
                                })
                                .sum::<f64>()
                                .sqrt();
                            if m_diff > 1.0e-12 {
                                let h_dm0: Vec<Vector3> =
                                    k1.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect();
                                let h_dm1: Vec<Vector3> =
                                    k2.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect();
                                let (mut mm0, mut md0, mut mm1, mut md1) =
                                    (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                                mapping.map_aos_to_mech(&setup_engine.grid, &m, &mut mm0);
                                mapping.map_aos_to_mech(&setup_engine.grid, &h_dm0, &mut md0);
                                mapping.map_aos_to_mech(&setup_engine.grid, &m_next, &mut mm1);
                                mapping.map_aos_to_mech(&setup_engine.grid, &h_dm1, &mut md1);
                                let _ = handle.advance_hermite(
                                    t0, h, &mm0, &md0, &mm1, &md1, 1.0e-18, 1.0e-6,
                                )?;
                            }
                        }
                        m = m_next;
                        step_rhs_evals = 2;
                    }
                    IntegratorChoice::Rk4 => {
                        if !is_quasistatic {
                            handle.snapshot_save()?;
                        }
                        let (obs1, _, _) = eval_coupled(&m, t0.into(), &mut ws, &mut handle)?;
                        let (k1, _) = compute_single_rhs(
                            &handle, &m, &obs1.effective_field,
                            fullmag_engine::fdm::FieldTime::outgoing(t0),
                        )?;
                        let mut m2: Vec<Vector3> = m
                            .iter()
                            .zip(&k1)
                            .map(|(mi, ki)| {
                                [
                                    mi[0] + 0.5 * h * ki[0],
                                    mi[1] + 0.5 * h * ki[1],
                                    mi[2] + 0.5 * h * ki[2],
                                ]
                            })
                            .collect();
                        normalize_active_spins(&problem, &mut m2);
                        step_sync(&mut handle, t0, 0.5 * h, &m, &m2, Some(&k1))?;
                        let (obs2, _, _) = eval_coupled(&m2, (t0 + 0.5 * h).into(), &mut ws, &mut handle)?;
                        let (k2, _) = compute_single_rhs(
                            &handle, &m2, &obs2.effective_field,
                            (t0 + 0.5 * h).into(),
                        )?;
                        let mut m3: Vec<Vector3> = m
                            .iter()
                            .zip(&k2)
                            .map(|(mi, ki)| {
                                [
                                    mi[0] + 0.5 * h * ki[0],
                                    mi[1] + 0.5 * h * ki[1],
                                    mi[2] + 0.5 * h * ki[2],
                                ]
                            })
                            .collect();
                        normalize_active_spins(&problem, &mut m3);
                        let (obs3, _, _) = eval_coupled(&m3, (t0 + 0.5 * h).into(), &mut ws, &mut handle)?;
                        let (k3, _) = compute_single_rhs(
                            &handle, &m3, &obs3.effective_field,
                            (t0 + 0.5 * h).into(),
                        )?;
                        let mut m4: Vec<Vector3> = m
                            .iter()
                            .zip(&k3)
                            .map(|(mi, ki)| {
                                [mi[0] + h * ki[0], mi[1] + h * ki[1], mi[2] + h * ki[2]]
                            })
                            .collect();
                        normalize_active_spins(&problem, &mut m4);
                        step_sync(&mut handle, t0 + 0.5 * h, 0.5 * h, &m3, &m4, Some(&k3))?;
                        let (obs4, _, _) = eval_coupled(
                            &m4, fullmag_engine::fdm::FieldTime::incoming(next_time), &mut ws, &mut handle,
                        )?;
                        let (k4, _) = compute_single_rhs(
                            &handle, &m4, &obs4.effective_field,
                            fullmag_engine::fdm::FieldTime::incoming(next_time),
                        )?;
                        let mut m_next: Vec<Vector3> = (0..m.len())
                            .map(|i| {
                                [
                                    m[i][0]
                                        + (h / 6.0)
                                            * (k1[i][0]
                                                + 2.0 * k2[i][0]
                                                + 2.0 * k3[i][0]
                                                + k4[i][0]),
                                    m[i][1]
                                        + (h / 6.0)
                                            * (k1[i][1]
                                                + 2.0 * k2[i][1]
                                                + 2.0 * k3[i][1]
                                                + k4[i][1]),
                                    m[i][2]
                                        + (h / 6.0)
                                            * (k1[i][2]
                                                + 2.0 * k2[i][2]
                                                + 2.0 * k3[i][2]
                                                + k4[i][2]),
                                ]
                            })
                            .collect();
                        normalize_active_spins(&problem, &mut m_next);
                        if is_quasistatic {
                            let mut mm = Vec::new();
                            mapping.map_aos_to_mech(&setup_engine.grid, &m_next, &mut mm);
                            handle.solve_quasistatic(&mm, t0 + h)?;
                        } else {
                            let h_dm0: Vec<Vector3> =
                                k1.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect();
                            let h_dm1: Vec<Vector3> =
                                k4.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect();
                            let (mut mm0, mut md0, mut mm1, mut md1) =
                                (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                            mapping.map_aos_to_mech(&setup_engine.grid, &m, &mut mm0);
                            mapping.map_aos_to_mech(&setup_engine.grid, &h_dm0, &mut md0);
                            mapping.map_aos_to_mech(&setup_engine.grid, &m_next, &mut mm1);
                            mapping.map_aos_to_mech(&setup_engine.grid, &h_dm1, &mut md1);
                            let _ = handle.advance_hermite(
                                t0, h, &mm0, &md0, &mm1, &md1, 1.0e-18, 1.0e-6,
                            )?;
                        }
                        m = m_next;
                        step_rhs_evals = 4;
                    }
                    IntegratorChoice::Rk45 | IntegratorChoice::Rk23 => {
                        // REAL stage-synchronized DP45 (RK45) / Bogacki-Shampine 3(2) (RK23)
                        // + Cubic Hermite multirate with adaptive eta = max(eta_m, eta_u),
                        // transactional snapshot_save/snapshot_restore rollback, and FSAL reuse!
                        let is_rk45 = integrator == IntegratorChoice::Rk45;
                        let order_exp = if is_rk45 { 1.0 / 5.0 } else { 1.0 / 3.0 };
                        let adaptive_opt = plan.adaptive_timestep.as_ref();
                        let active_mask_ref = problem.active_mask.as_deref();
                        let max_retries = if adaptive_opt.is_some() { 64usize } else { 1usize };

                        let mut dt_try = h;
                        let mut accepted_step = false;
                        for _ in 0..max_retries {
                            let cfg = match adaptive_opt {
                                Some(ad) => HpcAdaptiveStepConfig {
                                    atol_m: ad.atol.max(1.0e-15),
                                    rtol_m: ad.rtol.max(0.0),
                                    atol_u: 1.0e-18,
                                    rtol_u: ad.rtol.max(ad.atol).max(1.0e-12),
                                    renormalize_final_m: true,
                                    force_accept: false,
                                },
                                None => HpcAdaptiveStepConfig {
                                    atol_m: 1.0e-6,
                                    rtol_m: 1.0e-6,
                                    atol_u: 1.0e-18,
                                    rtol_u: 1.0e-6,
                                    renormalize_final_m: true,
                                    force_accept: true,
                                },
                            };
                            let m_snapshot_for_rot = m.clone();
                            let fsal_snapshot_for_rot = fsal_k1.clone();

                            let map_fn = |m_in: &[[f64; 3]], out: &mut Vec<[f64; 3]>| {
                                mapping.map_aos_to_mech(&setup_engine.grid, m_in, out);
                            };
                            let rhs_fn = |hnd: &mut NativeCpuHpcHandle,
                                          m_in: &[[f64; 3]],
                                          t_eval: f64,
                                          dm_out: &mut [[f64; 3]]|
                             -> Result<(), RunError> {
                                let field_time = crate::time_events::coupled_trial_field_time(
                                    t_eval, t0, dt_try, next_time,
                                );
                                let (obs_s, _, _) = eval_coupled(m_in, field_time, &mut ws, hnd)?;
                                let (rhs_v, _) =
                                    compute_single_rhs(hnd, m_in, &obs_s.effective_field, field_time)?;
                                dm_out.copy_from_slice(&rhs_v);
                                Ok(())
                            };

                            let outcome = if is_rk45 {
                                step_dp45_hermite_hpc(
                                    &mut handle,
                                    is_quasistatic,
                                    &mut m,
                                    active_mask_ref,
                                    &mut fsal_k1,
                                    t0,
                                    dt_try,
                                    cfg,
                                    map_fn,
                                    rhs_fn,
                                )?
                            } else {
                                step_rk23_hermite_hpc(
                                    &mut handle,
                                    is_quasistatic,
                                    &mut m,
                                    active_mask_ref,
                                    &mut fsal_k1,
                                    t0,
                                    dt_try,
                                    cfg,
                                    map_fn,
                                    rhs_fn,
                                )?
                            };

                            step_rhs_evals =
                                step_rhs_evals.saturating_add(outcome.rhs_evals as u32);
                            step_fsal_reused |= outcome.fsal_reused;
                            step_error_estimate = Some(outcome.eta_total);

                            let spin_rot_exceeded = adaptive_opt
                                .and_then(|ad| ad.max_spin_rotation)
                                .is_some_and(|lim| outcome.max_spin_rotation_rad > lim);

                            if outcome.accepted && !spin_rot_exceeded {
                                h = dt_try;
                                if let Some(ad) = adaptive_opt {
                                    let safety = ad.safety.clamp(0.1, 0.99);
                                    let growth = if ad.growth_limit <= 0.0 {
                                        5.0
                                    } else {
                                        ad.growth_limit
                                    };
                                    let shrink = ad.shrink_limit.clamp(0.05, 0.95);
                                    let dt_max = ad.dt_max.unwrap_or(f64::INFINITY);
                                    let fac = if outcome.eta_total <= 1.0e-16 {
                                        growth
                                    } else {
                                        (safety * outcome.eta_total.powf(-order_exp))
                                            .clamp(shrink, growth)
                                    };
                                    let dt_next = (dt_try * fac).clamp(ad.dt_min, dt_max);
                                    step_dt_suggested = Some(dt_next);
                                    dt = dt_next;
                                }
                                accepted_step = true;
                                break;
                            }

                            if outcome.accepted && spin_rot_exceeded {
                                m = m_snapshot_for_rot;
                                handle.snapshot_restore()?;
                                fsal_k1 = fsal_snapshot_for_rot;
                            }
                            step_rejected_attempts = step_rejected_attempts.saturating_add(1);
                            let Some(ad) = adaptive_opt else {
                                break;
                            };
                            let safety = ad.safety.clamp(0.1, 0.99);
                            let shrink = ad.shrink_limit.clamp(0.05, 0.95);
                            let fac = if outcome.eta_total.is_finite() && outcome.eta_total > 1.0 {
                                (safety * outcome.eta_total.powf(-order_exp)).clamp(shrink, 0.5)
                            } else {
                                shrink.min(0.5)
                            };
                            let next_try = (dt_try * fac).max(ad.dt_min);
                            (dt_try, next_time) = reduced_mechanical_step(t0, dt_try, next_try)?;
                        }
                        if !accepted_step {
                            return Err(RunError {
                                message: format!(
                                    "fdm_cpu_native_hpc adaptive {:?} failed to accept step after {max_retries} attempts at t={t0:.3e}",
                                    integrator
                                ),
                            });
                        }
                    }
                    IntegratorChoice::Abm3 => unreachable!(),
                }

                state.time_seconds = if plan.adaptive_timestep.is_none() {
                    mechanical_grid.advance(t0, h, next_time, boundary)
                } else {
                    next_time
                };
                if state.time_seconds == boundary {
                    fsal_k1 = None;
                }
                step_count += 1;
                last_dt = h;
                let wall_ns = wall_t.elapsed().as_nanos() as u64;
                let (obs_n, _, mech_n) =
                    eval_coupled(&m, state.time_seconds.into(), &mut ws, &mut handle)?;
                let (_, dm_n) = compute_single_rhs(
                    &handle, &m, &obs_n.effective_field,
                    state.time_seconds.into(),
                )?;
                let mut stats_n = make_stats(
                    step_count,
                    state.time_seconds,
                    h,
                    wall_ns,
                    &m,
                    &obs_n,
                    mech_n,
                    dm_n,
                );
                stats_n.rejected_attempts = step_rejected_attempts;
                stats_n.rhs_evals = step_rhs_evals;
                stats_n.fsal_reused = step_fsal_reused;
                stats_n.error_estimate = step_error_estimate;
                stats_n.dt_suggested = step_dt_suggested;
                artifacts.record_scalar(&stats_n)?;
                steps.push(stats_n.clone());

                let mut due = Vec::new();
                for sched in &mut field_schedules {
                    if FieldScheduleClock::Mechanics(start_time).advance_autosave_if_due(
                        &mut sched.next_time, sched.every_seconds, state.time_seconds,
                    ) {
                        due.push(sched.name.clone());
                        sched.last_sampled_step = Some(step_count);
                    }
                }
                record_snapshots(
                    &due,
                    &m,
                    step_count,
                    state.time_seconds,
                    h,
                    &mut ws,
                    &mut handle,
                    &mut artifacts,
                )?;

                // Honor RelaxationControlIR (torque threshold, plateau, max_steps) truthfully!
                let energy_plateau_range = energy_plateau.record(stats_n.e_total);
                let stop_for_relax = plan.relaxation.as_ref().is_some_and(|control| {
                    stats_n.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                        || torque_confirmation.observe_stats(
                            control,
                            &stats_n,
                            energy_plateau_range,
                            plan.gyromagnetic_ratio,
                            plan.material.damping,
                            pure_damping_relax,
                        )
                });
                completion_metrics = RelaxationCompletionMetrics {
                    max_torque_apm: Some(stats_n.max_torque_Apm),
                    torque_confirmed: torque_confirmation.confirmed(),
                    accepted_energy_plateau_range_j: energy_plateau_range,
                    steps: stats_n.step,
                    relaxation_time_s: Some(stats_n.time - start_time),
                    numerical_stagnation: false,
                };
                if stop_for_relax {
                    break;
                }
            }

            // Flush any unsampled requested fields at final step
            let unsampled: Vec<String> = field_schedules
                .iter()
                .filter(|s| s.last_sampled_step != Some(step_count))
                .map(|s| s.name.clone())
                .collect();
            record_snapshots(
                &unsampled,
                &m,
                step_count,
                state.time_seconds,
                last_dt,
                &mut ws,
                &mut handle,
                &mut artifacts,
            )?;

            state.set_magnetization(m.clone()).map_err(|e| RunError {
                message: format!("updating final magnetization: {e}"),
            })?;
            completion = resolve_stage_completion(
                RunStatus::Completed,
                plan.relaxation.as_ref(),
                completion_metrics,
            );
        }

        let mut provenance = build_hpc_provenance(
            &runtime_info,
            None,
            is_direct_min,
            plan.relaxation.as_ref(),
            plan.integrator,
            pure_damping_relax,
        );
        if elasto_plan.has_piezoelectricity {
            let pz = handle.get_piezo_scalars()?;
            if let Some(piezo_tel) = super::super::elastodynamics_driver::build_fdm_piezo_telemetry(
                elasto_plan,
                pz.e_elec_j,
                pz.h_piezo_j,
                pz.gauss_residual_norm,
                pz.max_abs_phi_e_v,
            ) {
                provenance.piezoelectric_telemetry = Some(piezo_tel.clone());
                let mut rec_prov = artifacts.provenance_snapshot();
                rec_prov.piezoelectric_telemetry = Some(piezo_tel);
                artifacts.replace_provenance_synchronously(rec_prov)?;
            }
        }
        let (field_snapshots, field_snapshot_count, _recorded_prov) = artifacts.finish();
        let _ = last_dt;
        Ok(ExecutedRun {
            result: RunResult {
                status: RunStatus::Completed,
                steps,
                final_magnetization: m,
                completion: Some(completion),
            },
            initial_magnetization,
            field_snapshots,
            field_snapshot_count,
            auxiliary_artifacts: Vec::new(),
            provenance,
        })
    }

    /// Execute a multilayer `FdmMultilayerPlanIR` on the explicit ADR-0032 `fdm_cpu_native_hpc` lane
    /// (supports two-body multi-component RBM quasistatic AND 4-rank MPI heterogeneous rotated-crystal studies!).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_multilayer<'a>(
        plan: &FdmMultilayerPlanIR,
        until_seconds: f64,
        outputs: &[OutputIR],
        live: Option<(
            &'a [u32; 3],
            crate::LiveFieldCadence,
            Option<&'a serde_json::Value>,
            &'a mut dyn FnMut(StepUpdate) -> StepAction,
        )>,
        artifact_writer: Option<ArtifactPipelineSender>,
    ) -> Result<ExecutedRun, RunError> {
        validate_native_multilayer_interfaces(plan)?;
        if live.is_some() {
            return Err(RunError {
                message: "UnsupportedCapability(\"fdm_cpu_native_hpc_live_unsupported\"): fdm_cpu_native_hpc multilayer does not support live preview/callbacks".to_string(),
            });
        }
        if plan.precision != ExecutionPrecision::Double {
            return Err(RunError {
                message: "UnsupportedCapability(\"fdm_cpu_native_hpc_precision_unsupported\"): fdm_cpu_native_hpc requires double precision".to_string(),
            });
        }
        if plan.integrator == IntegratorChoice::Abm3 {
            return Err(RunError {
                message: "IntegratorChoice::Abm3 is not supported for fdm_cpu_native_hpc multilayer".to_string(),
            });
        }
        if plan.relaxation.as_ref().is_some_and(|c| {
            matches!(
                c.algorithm,
                RelaxationAlgorithmIR::ProjectedGradientBb | RelaxationAlgorithmIR::NonlinearCg
            )
        }) {
            return Err(RunError {
                message: "bidirectional multilayer fdm_cpu_native_hpc does not support direct PG-BB minimization yet; use LLG overdamped relaxation or single-grid PG-BB".to_string(),
            });
        }
        if plan.enable_demag {
            return Err(RunError {
                message: "UnsupportedCapability(\"fdm_cpu_native_hpc_multilayer_demag_unsupported\"): multilayer demag convolution is not wired on fdm_cpu_native_hpc; use fdm_cpu_reference or single-grid fdm_cpu_native_hpc".to_string(),
            });
        }
        if plan.frozen_spins.is_some() {
            return Err(RunError {
                message: "UnsupportedCapability(\"frozen_spins_fdm_multilayer_cpu_native_hpc_unsupported\"): multilayer frozen_spins constraint is not supported on fdm_cpu_native_hpc; use fdm_cpu_reference or single-grid fdm_cpu_native_hpc".to_string(),
            });
        }
        if plan.field_refresh.is_some() {
            return Err(RunError {
                message: "UnsupportedCapability(\"fdm_cpu_native_hpc_multilayer_field_refresh_unsupported\"): multilayer field_refresh policy is not supported on fdm_cpu_native_hpc".to_string(),
            });
        }
        if plan.tier2_spin_transport.is_some() {
            return Err(RunError {
                message: "UnsupportedCapability(\"fdm_cpu_native_hpc_tier2_spin_transport_unsupported\"): multilayer Tier-2 spin transport is not supported on fdm_cpu_native_hpc; use fdm_cpu_reference or cuda_fdm".to_string(),
            });
        }
        if let Some(layer) = plan
            .layers
            .iter()
            .find(|layer| layer.transfer_kind == "unsupported")
        {
            return Err(RunError {
                message: format!(
                    "FDM multilayer runtime refuses unsupported transfer_kind='unsupported' for layer_id='{}' magnet_name='{}' before context or kernel allocation",
                    layer.layer_id, layer.magnet_name
                ),
            });
        }
        let elasto_plan = plan
            .elastodynamics
            .as_ref()
            .filter(|e| e.mode != FdmMechanicalModeIR::PrescribedStrain)
            .ok_or_else(|| RunError {
                message: "UnsupportedCapability(\"fdm_cpu_native_hpc_requires_bidirectional_mechanics\"): fdm_cpu_native_hpc requires active bidirectional elastodynamics/quasistatic plan".to_string(),
            })?;

        let (mut handle, setup_engine, runtime_info) =
            NativeCpuHpcHandle::create(elasto_plan, None, Some(plan))?;
        let mapping = MultilayerMagneticMapping::from_multilayer_plan(plan, &setup_engine.grid)
            .map_err(|e| RunError {
                message: format!("building multilayer magnetic overlap mapping: {e}"),
            })?;

        let pure_damping_relax = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
        let engine_integrator = match plan.integrator {
            IntegratorChoice::Heun => TimeIntegrator::Heun,
            IntegratorChoice::Rk4 => TimeIntegrator::RK4,
            IntegratorChoice::Rk23 => TimeIntegrator::RK23,
            IntegratorChoice::Rk45 => TimeIntegrator::RK45,
            IntegratorChoice::Abm3 => TimeIntegrator::ABM3,
        };

        let mut layer_problems = Vec::with_capacity(plan.layers.len());
        let mut layer_workspaces = Vec::with_capacity(plan.layers.len());
        let mut layer_ms: Vec<Vec<Vector3>> = Vec::with_capacity(plan.layers.len());

        for layer in &plan.layers {
            let grid = GridShape::new(
                layer.native_grid[0] as usize,
                layer.native_grid[1] as usize,
                layer.native_grid[2] as usize,
            )
            .map_err(|e| RunError {
                message: format!("layer '{}' grid: {e}", layer.magnet_name),
            })?;
            let cell_size = CellSize::new(
                layer.native_cell_size[0],
                layer.native_cell_size[1],
                layer.native_cell_size[2],
            )
            .map_err(|e| RunError {
                message: format!("layer '{}' cell size: {e}", layer.magnet_name),
            })?;
            let mat = MaterialParameters::new(
                layer.material.saturation_magnetisation,
                layer.material.exchange_stiffness,
                layer.material.damping,
            )
            .map_err(|e| RunError {
                message: format!("layer '{}' material: {e}", layer.magnet_name),
            })?;
            let dyn_cfg = LlgConfig::new(plan.gyromagnetic_ratio, engine_integrator)
                .map_err(|e| RunError {
                    message: format!("layer '{}' LLG: {e}", layer.magnet_name),
                })?
                .with_precession_enabled(!pure_damping_relax);
            let mut prob = ExchangeLlgProblem::with_terms_and_mask(
                grid,
                cell_size,
                mat,
                dyn_cfg,
                EffectiveFieldTerms {
                    exchange: plan.enable_exchange,
                    demag: false,
                    external_field: plan.external_field,
                    per_node_field: None,
                    magnetoelastic: None,
                    uniaxial_anisotropy: (layer.material.uniaxial_anisotropy_ku1.is_some()
                        || layer.material.uniaxial_anisotropy_ku2.is_some()
                        || layer.material.ku1_field.is_some()
                        || layer.material.ku2_field.is_some())
                    .then(|| UniaxialAnisotropyConfig {
                        ku1: layer.material.uniaxial_anisotropy_ku1.unwrap_or(0.0),
                        ku2: layer.material.uniaxial_anisotropy_ku2.unwrap_or(0.0),
                        axis: layer.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
                    }),
                    cubic_anisotropy: layer
                        .material
                        .cubic_anisotropy_kc1
                        .or(layer.material.cubic_anisotropy_kc2)
                        .or(layer.material.cubic_anisotropy_kc3)
                        .map(|_| CubicAnisotropyConfig {
                            kc1: layer.material.cubic_anisotropy_kc1.unwrap_or(0.0),
                            kc2: layer.material.cubic_anisotropy_kc2.unwrap_or(0.0),
                            kc3: layer.material.cubic_anisotropy_kc3.unwrap_or(0.0),
                            axis1: layer
                                .material
                                .cubic_anisotropy_axis1
                                .unwrap_or([1.0, 0.0, 0.0]),
                            axis2: layer
                                .material
                                .cubic_anisotropy_axis2
                                .unwrap_or([0.0, 1.0, 0.0]),
                        }),
                    interfacial_dmi: plan.interfacial_dmi,
                    rotated_interfacial_dmi: layer
                        .rotated_interfacial_dmi
                        .or(plan.rotated_interfacial_dmi),
                    bulk_dmi: plan.bulk_dmi,
                    zhang_li_stt: None,
                    slonczewski_stt: None,
                    sot: None,
                    oersted_cylinder: None,
                },
                layer.native_active_mask.clone(),
            )
            .map_err(|e| RunError {
                message: format!("layer '{}' problem: {e}", layer.magnet_name),
            })?;
            let exchange_operator = crate::fdm::exchange_operator::build_layer_exchange_operator(
                layer,
                plan.common_cells,
                plan.periodicity.as_ref(),
                plan.enable_exchange,
            )?;
            prob = prob
                .with_spatial_fields(
                    layer.material.ms_field.clone(),
                    layer.material.a_field.clone(),
                    layer.material.alpha_field.clone(),
                )
                .and_then(|prob| {
                    prob.with_anisotropy_fields(
                        layer.material.ku1_field.clone(),
                        layer.material.ku2_field.clone(),
                        layer.material.anisotropy_axis_field.clone(),
                    )
                })
                .and_then(|prob| {
                    prob.with_dmi_fields(
                        plan.dmi_interface_normal,
                        layer.material.dmi_vector_field.clone(),
                    )
                })
                .and_then(|prob| prob.with_exchange_operator(exchange_operator))
                .map_err(|e| RunError {
                    message: format!(
                        "spatial material fields for layer '{}' magnet '{}': {e}",
                        layer.layer_id, layer.magnet_name
                    ),
                })?;
            if let Some(pbc) = plan.periodicity.as_ref() {
                let map_axis = |a: &AxisBoundary| match a {
                    AxisBoundary::Periodic => EngineAxisBoundary::Periodic,
                    AxisBoundary::Open => EngineAxisBoundary::Open,
                };
                prob.boundary_policy = FdmBoundaryPolicy {
                    x: map_axis(&pbc.axes[0]),
                    y: map_axis(&pbc.axes[1]),
                    z: map_axis(&pbc.axes[2]),
                };
            }
            let ws_l = prob.try_create_workspace().map_err(|error| RunError {
                message: error.to_string(),
            })?;
            let mut m_l = layer.initial_magnetization.clone();
            normalize_active_spins(&prob, &mut m_l);
            layer_problems.push(prob);
            layer_workspaces.push(ws_l);
            layer_ms.push(m_l);
        }

        let flatten_all_m = |ms: &[Vec<Vector3>]| -> Vec<Vector3> {
            let mut flat = Vec::new();
            for v in ms {
                flat.extend_from_slice(v);
            }
            flat
        };
        let initial_magnetization = flatten_all_m(&layer_ms);
        let start_time = 0.0_f64;
        let mut cur_time = start_time;
        let target_end = mechanical_stage_end(start_time, until_seconds, plan.relaxation.is_some())?;
        let initial_provenance = build_hpc_provenance(
            &runtime_info,
            None,
            false,
            plan.relaxation.as_ref(),
            Some(plan.integrator),
            pure_damping_relax,
        );
        let rank0_writer = if runtime_info.mpi_world_size > 1 && runtime_info.mpi_rank != 0 {
            None
        } else {
            artifact_writer
        };
        let mut artifacts = if let Some(writer) = rank0_writer {
            ArtifactRecorder::streaming(initial_provenance, writer)
        } else {
            ArtifactRecorder::in_memory(initial_provenance)
        };
        let mut field_schedules = collect_field_schedules(outputs, start_time);
        artifacts.start_field_schedule(start_time, FieldScheduleClock::Mechanics(start_time))?;
        let mut steps: Vec<StepStats> = Vec::new();
        let mut step_count = 0u64;
        let mut mechanical_grid = crate::schedules::MechanicalGrid::default();
        let mut last_dt = 0.0_f64;

        if elasto_plan.mode == FdmMechanicalModeIR::Quasistatic {
            let refs: Vec<&[[f64; 3]]> = layer_ms.iter().map(|v| v.as_slice()).collect();
            let m_mech = gather_magnetic_samples(&mapping, &refs);
            handle.solve_quasistatic(&m_mech, cur_time)?;
        }

        let eval_ml_coupled = |ms: &[Vec<Vector3>],
                               t_s: f64,
                               l_ws: &mut [FftWorkspace],
                               hnd: &mut NativeCpuHpcHandle|
         -> Result<
            (
                Vec<Vec<Vector3>>,
                Vec<Vec<Vector3>>,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
                f64,
                MechanicalEnergySummary,
            ),
            RunError,
        > {
            let refs: Vec<&[[f64; 3]]> = ms.iter().map(|v| v.as_slice()).collect();
            let m_mech = gather_magnetic_samples(&mapping, &refs);
            let (h_mel_mech, mech_sum) = hnd.eval_h_mel_and_energies(&m_mech, t_s)?;
            let h_mel_layers = pull_ml_h_mel_to_layers(&mapping, &h_mel_mech);

            let mut h_eff_layers = Vec::with_capacity(ms.len());
            let (mut e_ex, mut e_ext, mut e_ani, mut e_dmi, mut e_mag_tot) =
                (0.0, 0.0, 0.0, 0.0, 0.0);
            let (mut max_h, mut max_t) = (0.0_f64, 0.0_f64);
            for l in 0..ms.len() {
                let mut obs =
                    layer_problems[l].observe_vectors_with_workspace(&ms[l], &mut l_ws[l], t_s);
                for i in 0..obs.effective_field.len() {
                    let active = layer_problems[l]
                        .active_mask
                        .as_ref()
                        .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
                    if !active {
                        continue;
                    }
                    obs.effective_field[i][0] += h_mel_layers[l][i][0];
                    obs.effective_field[i][1] += h_mel_layers[l][i][1];
                    obs.effective_field[i][2] += h_mel_layers[l][i][2];
                    let h = obs.effective_field[i];
                    max_h = max_h.max((h[0] * h[0] + h[1] * h[1] + h[2] * h[2]).sqrt());
                    let mi = ms[l][i];
                    let cx = mi[1] * h[2] - mi[2] * h[1];
                    let cy = mi[2] * h[0] - mi[0] * h[2];
                    let cz = mi[0] * h[1] - mi[1] * h[0];
                    max_t = max_t.max((cx * cx + cy * cy + cz * cz).sqrt());
                }
                e_ex += obs.exchange_energy_joules;
                e_ext += obs.external_energy_joules;
                e_ani += obs.anisotropy_energy_joules;
                e_dmi += obs.dmi_energy_joules;
                e_mag_tot += obs.total_energy_joules;
                h_eff_layers.push(obs.effective_field);
            }
            Ok((
                h_eff_layers,
                h_mel_layers,
                e_ex,
                e_ext,
                e_ani,
                e_dmi,
                e_mag_tot,
                max_h,
                max_t,
                mech_sum,
            ))
        };

        let mean_ml_m = |ms: &[Vec<Vector3>]| -> [f64; 3] {
            let mut s = [0.0; 3];
            let mut cnt = 0usize;
            for l in 0..ms.len() {
                for (i, mi) in ms[l].iter().enumerate() {
                    let act = layer_problems[l]
                        .active_mask
                        .as_ref()
                        .is_none_or(|mask| mask.get(i).copied().unwrap_or(false));
                    if act {
                        s[0] += mi[0];
                        s[1] += mi[1];
                        s[2] += mi[2];
                        cnt += 1;
                    }
                }
            }
            if cnt == 0 {
                [0.0; 3]
            } else {
                let inv = 1.0 / cnt as f64;
                [s[0] * inv, s[1] * inv, s[2] * inv]
            }
        };

        let record_ml_snaps = |names: &[String],
                               ms: &[Vec<Vector3>],
                               step: u64,
                               time: f64,
                               solver_dt: f64,
                               l_ws: &mut [FftWorkspace],
                               hnd: &mut NativeCpuHpcHandle,
                               art: &mut ArtifactRecorder|
         -> Result<(), RunError> {
            if names.is_empty() {
                return Ok(());
            }
            let (_, h_mel_layers, _, _, _, _, _, _, _, _) = eval_ml_coupled(ms, time, l_ws, hnd)?;
            let flat_h_mel: Vec<[f64; 3]> =
                h_mel_layers.iter().flat_map(|v| v.iter().copied()).collect();
            let needs_eden_mel = names.iter().any(|n| n == "eden_total" || n == "eden_mel");
            let eden_mel_layers: Vec<Vec<f64>> = if needs_eden_mel {
                pull_magnetic_density_to_layers(hnd, &mapping)?
            } else {
                ms.iter().map(|v| vec![0.0_f64; v.len()]).collect()
            };
            for name in names {
                if super::super::elastodynamics_driver::is_mechanical_field_name(name) {
                    let snap =
                        hnd.copy_mech_field(name, Some(&flat_h_mel), step, time, solver_dt)?;
                    art.record_field_snapshot(snap)?;
                } else {
                    // Materialize every advertised magnetic observable per layer in canonical
                    // native-layer order, failing closed on any unrecognized/unsupported field!
                    let mut combined_values = Vec::new();
                    let mut template: Option<FieldSnapshot> = None;
                    for l in 0..ms.len() {
                        let mut tmp_state =
                            layer_problems[l]
                                .new_state(ms[l].clone())
                                .map_err(|e| RunError {
                                    message: format!("multilayer snapshot state layer {l}: {e}"),
                                })?;
                        tmp_state.time_seconds = time;
                        let snap_l =
                            super::super::reference::materialize_coupled_magnetic_field_snapshot(
                                &layer_problems[l],
                                &tmp_state,
                                None,
                                &h_mel_layers[l],
                                &eden_mel_layers[l],
                                name,
                                step,
                                time,
                                solver_dt,
                                step.saturating_add(1),
                            )?;
                        combined_values.extend_from_slice(&snap_l.values);
                        if template.is_none() {
                            template = Some(snap_l);
                        }
                    }
                    let mut snap = template.ok_or_else(|| RunError {
                        message: format!(
                            "multilayer fdm_cpu_native_hpc cannot materialize field '{name}' with zero layers"
                        ),
                    })?;
                    snap.values = combined_values;
                    art.record_field_snapshot(snap)?;
                }
            }
            Ok(())
        };

        let timestep_policy = crate::resolve_timestep_policy(
            Some(plan.integrator),
            plan.fixed_timestep,
            None,
            crate::types::TimestepExecutionLane::fdm_cpu(),
        )?;
        let dt = timestep_policy.initial_dt();

        let is_quasistatic = elasto_plan.mode == FdmMechanicalModeIR::Quasistatic;
        let compute_ml_rhs = |hnd: &NativeCpuHpcHandle,
                              ms_in: &[Vec<Vector3>],
                              he_in: &[Vec<Vector3>]|
         -> Result<(Vec<Vec<Vector3>>, f64), RunError> {
            let mut rhs_layers = Vec::with_capacity(ms_in.len());
            let mut max_rhs = 0.0_f64;
            for l in 0..ms_in.len() {
                let (rl, r) =
                    compute_llg_rhs(&layer_problems[l], &ms_in[l], &he_in[l], pure_damping_relax);
                rhs_layers.push(rl);
                max_rhs = max_rhs.max(r);
            }
            if hnd.has_any_barnett && !is_quasistatic && !pure_damping_relax {
                let omega_mech = hnd.copy_omega_lat_dot()?;
                let omega_layers =
                    pull_ml_barnett_omega_to_layers(&setup_engine.grid, &mapping, &omega_mech);
                max_rhs = 0.0;
                for l in 0..ms_in.len() {
                    let r = add_barnett_torque_to_rhs(
                        &layer_problems[l],
                        &ms_in[l],
                        &omega_layers[l],
                        &mut rhs_layers[l],
                    );
                    max_rhs = max_rhs.max(r);
                }
            }
            Ok((rhs_layers, max_rhs))
        };

        // Step 0 record
        let (h0, _, e_ex0, e_ext0, e_ani0, e_dmi0, e_mag0, max_h0, max_t0, mech0) =
            eval_ml_coupled(&layer_ms, cur_time, &mut layer_workspaces, &mut handle)?;
        let (_, dm0) = compute_ml_rhs(&handle, &layer_ms, &h0)?;
        let mm0 = mean_ml_m(&layer_ms);
        // A legal multilayer plan cannot mix rotated and conventional DMI. Layer-scoped
        // rotated DMI contributes zero from all layers outside that scope.
        let rotated_only = layer_problems.iter().any(super::super::elastodynamics_driver::has_rotated_only_dmi);
        let (e_dmi, e_rotated_dmi) = crate::types::split_rotated_only_dmi_energy(rotated_only, e_dmi0);
        let init_stats = StepStats {
            step: 0,
            time: cur_time,
            dt: 0.0,
            mx: mm0[0],
            my: mm0[1],
            mz: mm0[2],
            e_ex: e_ex0,
            e_ext: e_ext0,
            e_ani: e_ani0,
            e_dmi,
            e_rotated_dmi,
            e_mel: mech0.e_mel,
            e_el: mech0.e_el,
            e_kin_el: mech0.e_kin_el,
            e_elec: mech0.e_elec,
            h_piezo: mech0.h_piezo,
            e_total: e_mag0
                + if elasto_plan.has_piezoelectricity {
                    mech0.h_piezo
                } else {
                    mech0.e_el
                }
                + mech0.e_mel
                + mech0.e_kin_el,
            elastic_residual_norm: mech0.elastic_residual_norm,
            gauss_residual_norm: mech0.gauss_residual_norm,
            max_dm_dt: dm0,
            max_rhs_norm_per_s: dm0,
            max_rhs_all_norm_per_s: dm0,
            max_h_eff: max_h0,
            max_torque_Apm: max_t0,
            max_torque_all_Apm: max_t0,
            max_torque_T: max_t0 * MU0,
            ..StepStats::default()
        };
        artifacts.record_scalar(&init_stats)?;
        steps.push(init_stats);

        let mut due0 = Vec::new();
        for sched in &mut field_schedules {
            if FieldScheduleClock::Mechanics(start_time).advance_autosave_if_due(
                &mut sched.next_time, sched.every_seconds, cur_time,
            ) {
                due0.push(sched.name.clone());
                sched.last_sampled_step = Some(0);
            }
        }
        record_ml_snaps(
            &due0,
            &layer_ms,
            0,
            cur_time,
            0.0,
            &mut layer_workspaces,
            &mut handle,
            &mut artifacts,
        )?;

        let sync_ml = |hnd: &mut NativeCpuHpcHandle,
                       t0: f64,
                       dt_s: f64,
                       ms0: &[Vec<Vector3>],
                       ms1: &[Vec<Vector3>],
                       dm_dt_opt: Option<&[Vec<Vector3>]>|
         -> Result<(), RunError> {
            let r0: Vec<&[[f64; 3]]> = ms0.iter().map(|v| v.as_slice()).collect();
            let r1: Vec<&[[f64; 3]]> = ms1.iter().map(|v| v.as_slice()).collect();
            let mm0 = gather_magnetic_samples(&mapping, &r0);
            let mm1 = gather_magnetic_samples(&mapping, &r1);
            if is_quasistatic {
                hnd.solve_quasistatic(&mm1, t0 + dt_s)?;
            } else {
                if hnd.has_any_barnett {
                    if let Some(dm_dt) = dm_dt_opt {
                        let r_dm: Vec<&[[f64; 3]]> = dm_dt.iter().map(|v| v.as_slice()).collect();
                        let dm_samples = gather_magnetic_samples(&mapping, &r_dm);
                        hnd.set_dm_dt(Some(&dm_samples))?;
                    } else {
                        hnd.set_dm_dt(None)?;
                    }
                }
                hnd.advance_stage(t0, dt_s, &mm0, &mm1)?;
                if hnd.has_any_barnett {
                    hnd.set_dm_dt(None)?;
                }
            }
            Ok(())
        };

        let layer_offsets: Vec<usize> = {
            let mut offs = Vec::with_capacity(layer_ms.len() + 1);
            let mut acc = 0usize;
            offs.push(0);
            for v in &layer_ms {
                acc += v.len();
                offs.push(acc);
            }
            offs
        };
        let flat_active_mask: Vec<bool> = {
            let mut mask = Vec::with_capacity(*layer_offsets.last().unwrap_or(&0));
            for (l, prob) in layer_problems.iter().enumerate() {
                let len = layer_ms[l].len();
                if let Some(am) = prob.active_mask.as_ref() {
                    for i in 0..len {
                        mask.push(am.get(i).copied().unwrap_or(false));
                    }
                } else {
                    mask.resize(mask.len() + len, true);
                }
            }
            mask
        };
        let avg_damping = if plan.layers.is_empty() {
            0.0
        } else {
            plan.layers.iter().map(|l| l.material.damping).sum::<f64>() / plan.layers.len() as f64
        };
        let mut energy_plateau = RelaxationEnergyPlateauWindow::default();
        let mut torque_confirmation = RelaxationTorqueConfirmation::default();
        let mut completion_metrics = RelaxationCompletionMetrics::default();
        let mut fsal_k1: Option<Vec<Vector3>> = None;

        while let Some((h, next_time)) = next_coupled_step(cur_time, target_end, dt)? {
            check_step_budget(step_count)?;
            let t0 = cur_time;
            let wall_t = Instant::now();
            let mut step_rhs_evals = 0u32;
            let mut step_fsal_reused = false;
            let mut step_error_estimate: Option<f64> = None;

            match plan.integrator {
                IntegratorChoice::Heun => {
                    if !is_quasistatic {
                        handle.snapshot_save()?;
                    }
                    let (he1, _, _, _, _, _, _, _, _, _) =
                        eval_ml_coupled(&layer_ms, t0, &mut layer_workspaces, &mut handle)?;
                    let (k1, _) = compute_ml_rhs(&handle, &layer_ms, &he1)?;
                    let mut m_pred = layer_ms.clone();
                    for l in 0..layer_ms.len() {
                        for i in 0..m_pred[l].len() {
                            m_pred[l][i] = [
                                layer_ms[l][i][0] + h * k1[l][i][0],
                                layer_ms[l][i][1] + h * k1[l][i][1],
                                layer_ms[l][i][2] + h * k1[l][i][2],
                            ];
                        }
                        normalize_active_spins(&layer_problems[l], &mut m_pred[l]);
                    }
                    sync_ml(&mut handle, t0, h, &layer_ms, &m_pred, Some(&k1))?;
                    let (he2, _, _, _, _, _, _, _, _, _) =
                        eval_ml_coupled(&m_pred, t0 + h, &mut layer_workspaces, &mut handle)?;
                    let (k2_all, _) = compute_ml_rhs(&handle, &m_pred, &he2)?;
                    let mut m_next = layer_ms.clone();
                    for l in 0..layer_ms.len() {
                        let k2 = &k2_all[l];
                        for i in 0..m_next[l].len() {
                            m_next[l][i] = [
                                layer_ms[l][i][0] + 0.5 * h * (k1[l][i][0] + k2[i][0]),
                                layer_ms[l][i][1] + 0.5 * h * (k1[l][i][1] + k2[i][1]),
                                layer_ms[l][i][2] + 0.5 * h * (k1[l][i][2] + k2[i][2]),
                            ];
                        }
                        normalize_active_spins(&layer_problems[l], &mut m_next[l]);
                    }
                    if is_quasistatic {
                        let r: Vec<&[[f64; 3]]> = m_next.iter().map(|v| v.as_slice()).collect();
                        let mm = gather_magnetic_samples(&mapping, &r);
                        handle.solve_quasistatic(&mm, t0 + h)?;
                    } else {
                        // Mandatory Cubic Hermite corrector replay to m_next matching multilayer_reference.rs!
                        let h_dm0: Vec<Vec<Vector3>> = k1
                            .iter()
                            .map(|kl| kl.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect())
                            .collect();
                        let h_dm1: Vec<Vec<Vector3>> = k2_all
                            .iter()
                            .map(|kl| kl.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect())
                            .collect();
                        let r0: Vec<&[[f64; 3]]> = layer_ms.iter().map(|v| v.as_slice()).collect();
                        let rd0: Vec<&[[f64; 3]]> = h_dm0.iter().map(|v| v.as_slice()).collect();
                        let r1: Vec<&[[f64; 3]]> = m_next.iter().map(|v| v.as_slice()).collect();
                        let rd1: Vec<&[[f64; 3]]> = h_dm1.iter().map(|v| v.as_slice()).collect();
                        let mm0 = gather_magnetic_samples(&mapping, &r0);
                        let md0 = gather_magnetic_samples(&mapping, &rd0);
                        let mm1 = gather_magnetic_samples(&mapping, &r1);
                        let md1 = gather_magnetic_samples(&mapping, &rd1);
                        let _ = handle.advance_hermite(
                            t0, h, &mm0, &md0, &mm1, &md1, 1.0e-18, 1.0e-6,
                        )?;
                    }
                    layer_ms = m_next;
                    step_rhs_evals = 2;
                }
                IntegratorChoice::Rk4 => {
                    if !is_quasistatic {
                        handle.snapshot_save()?;
                    }
                    let (he1, _, _, _, _, _, _, _, _, _) =
                        eval_ml_coupled(&layer_ms, t0, &mut layer_workspaces, &mut handle)?;
                    let (k1, _) = compute_ml_rhs(&handle, &layer_ms, &he1)?;
                    let mut m2 = layer_ms.clone();
                    for l in 0..layer_ms.len() {
                        for i in 0..m2[l].len() {
                            m2[l][i] = [
                                layer_ms[l][i][0] + 0.5 * h * k1[l][i][0],
                                layer_ms[l][i][1] + 0.5 * h * k1[l][i][1],
                                layer_ms[l][i][2] + 0.5 * h * k1[l][i][2],
                            ];
                        }
                        normalize_active_spins(&layer_problems[l], &mut m2[l]);
                    }
                    sync_ml(&mut handle, t0, 0.5 * h, &layer_ms, &m2, Some(&k1))?;
                    let (he2, _, _, _, _, _, _, _, _, _) =
                        eval_ml_coupled(&m2, t0 + 0.5 * h, &mut layer_workspaces, &mut handle)?;
                    let (k2, _) = compute_ml_rhs(&handle, &m2, &he2)?;
                    let mut m3 = layer_ms.clone();
                    for l in 0..layer_ms.len() {
                        let kl = &k2[l];
                        for i in 0..m3[l].len() {
                            m3[l][i] = [
                                layer_ms[l][i][0] + 0.5 * h * kl[i][0],
                                layer_ms[l][i][1] + 0.5 * h * kl[i][1],
                                layer_ms[l][i][2] + 0.5 * h * kl[i][2],
                            ];
                        }
                        normalize_active_spins(&layer_problems[l], &mut m3[l]);
                    }
                    if is_quasistatic {
                        let r: Vec<&[[f64; 3]]> = m3.iter().map(|v| v.as_slice()).collect();
                        let mm = gather_magnetic_samples(&mapping, &r);
                        handle.solve_quasistatic(&mm, t0 + 0.5 * h)?;
                    }
                    let (he3, _, _, _, _, _, _, _, _, _) =
                        eval_ml_coupled(&m3, t0 + 0.5 * h, &mut layer_workspaces, &mut handle)?;
                    let (k3, _) = compute_ml_rhs(&handle, &m3, &he3)?;
                    let mut m4 = layer_ms.clone();
                    for l in 0..layer_ms.len() {
                        let kl = &k3[l];
                        for i in 0..m4[l].len() {
                            m4[l][i] = [
                                layer_ms[l][i][0] + h * kl[i][0],
                                layer_ms[l][i][1] + h * kl[i][1],
                                layer_ms[l][i][2] + h * kl[i][2],
                            ];
                        }
                        normalize_active_spins(&layer_problems[l], &mut m4[l]);
                    }
                    sync_ml(&mut handle, t0 + 0.5 * h, 0.5 * h, &m3, &m4, Some(&k3))?;
                    let (he4, _, _, _, _, _, _, _, _, _) =
                        eval_ml_coupled(&m4, t0 + h, &mut layer_workspaces, &mut handle)?;
                    let (k4_all, _) = compute_ml_rhs(&handle, &m4, &he4)?;
                    let mut m_next = layer_ms.clone();
                    for l in 0..layer_ms.len() {
                        let k4 = &k4_all[l];
                        for i in 0..m_next[l].len() {
                            m_next[l][i] = [
                                layer_ms[l][i][0]
                                    + (h / 6.0)
                                        * (k1[l][i][0]
                                            + 2.0 * k2[l][i][0]
                                            + 2.0 * k3[l][i][0]
                                            + k4[i][0]),
                                layer_ms[l][i][1]
                                    + (h / 6.0)
                                        * (k1[l][i][1]
                                            + 2.0 * k2[l][i][1]
                                            + 2.0 * k3[l][i][1]
                                            + k4[i][1]),
                                layer_ms[l][i][2]
                                    + (h / 6.0)
                                        * (k1[l][i][2]
                                            + 2.0 * k2[l][i][2]
                                            + 2.0 * k3[l][i][2]
                                            + k4[i][2]),
                            ];
                        }
                        normalize_active_spins(&layer_problems[l], &mut m_next[l]);
                    }
                    if is_quasistatic {
                        let r: Vec<&[[f64; 3]]> = m_next.iter().map(|v| v.as_slice()).collect();
                        let mm = gather_magnetic_samples(&mapping, &r);
                        handle.solve_quasistatic(&mm, t0 + h)?;
                    } else {
                        // Mandatory Cubic Hermite corrector replay to m_next matching multilayer_reference.rs!
                        let h_dm0: Vec<Vec<Vector3>> = k1
                            .iter()
                            .map(|kl| kl.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect())
                            .collect();
                        let h_dm1: Vec<Vec<Vector3>> = k4_all
                            .iter()
                            .map(|kl| kl.iter().map(|v| [h * v[0], h * v[1], h * v[2]]).collect())
                            .collect();
                        let r0: Vec<&[[f64; 3]]> = layer_ms.iter().map(|v| v.as_slice()).collect();
                        let rd0: Vec<&[[f64; 3]]> = h_dm0.iter().map(|v| v.as_slice()).collect();
                        let r1: Vec<&[[f64; 3]]> = m_next.iter().map(|v| v.as_slice()).collect();
                        let rd1: Vec<&[[f64; 3]]> = h_dm1.iter().map(|v| v.as_slice()).collect();
                        let mm0 = gather_magnetic_samples(&mapping, &r0);
                        let md0 = gather_magnetic_samples(&mapping, &rd0);
                        let mm1 = gather_magnetic_samples(&mapping, &r1);
                        let md1 = gather_magnetic_samples(&mapping, &rd1);
                        let _ = handle.advance_hermite(
                            t0, h, &mm0, &md0, &mm1, &md1, 1.0e-18, 1.0e-6,
                        )?;
                    }
                    layer_ms = m_next;
                    step_rhs_evals = 4;
                }
                IntegratorChoice::Rk45 | IntegratorChoice::Rk23 => {
                    let is_rk45 = plan.integrator == IntegratorChoice::Rk45;
                    let mut m_flat = flatten_all_m(&layer_ms);
                    let cfg = HpcAdaptiveStepConfig {
                        atol_m: 1.0e-6,
                        rtol_m: 1.0e-6,
                        atol_u: 1.0e-18,
                        rtol_u: 1.0e-6,
                        renormalize_final_m: true,
                        force_accept: true,
                    };
                    let map_fn = |flat: &[[f64; 3]], out: &mut Vec<[f64; 3]>| {
                        let refs: Vec<&[[f64; 3]]> = (0..layer_ms.len())
                            .map(|l| &flat[layer_offsets[l]..layer_offsets[l + 1]])
                            .collect();
                        *out = gather_magnetic_samples(&mapping, &refs);
                    };
                    let rhs_fn = |hnd: &mut NativeCpuHpcHandle,
                                  flat: &[[f64; 3]],
                                  t_eval: f64,
                                  dm_out: &mut [[f64; 3]]|
                     -> Result<(), RunError> {
                        let split: Vec<Vec<Vector3>> = (0..layer_ms.len())
                            .map(|l| flat[layer_offsets[l]..layer_offsets[l + 1]].to_vec())
                            .collect();
                        let (he, _, _, _, _, _, _, _, _, _) =
                            eval_ml_coupled(&split, t_eval, &mut layer_workspaces, hnd)?;
                        let (k_layers, _) = compute_ml_rhs(hnd, &split, &he)?;
                        for l in 0..split.len() {
                            dm_out[layer_offsets[l]..layer_offsets[l + 1]]
                                .copy_from_slice(&k_layers[l]);
                        }
                        Ok(())
                    };
                    let outcome = if is_rk45 {
                        step_dp45_hermite_hpc(
                            &mut handle,
                            is_quasistatic,
                            &mut m_flat,
                            Some(&flat_active_mask),
                            &mut fsal_k1,
                            t0,
                            h,
                            cfg,
                            map_fn,
                            rhs_fn,
                        )?
                    } else {
                        step_rk23_hermite_hpc(
                            &mut handle,
                            is_quasistatic,
                            &mut m_flat,
                            Some(&flat_active_mask),
                            &mut fsal_k1,
                            t0,
                            h,
                            cfg,
                            map_fn,
                            rhs_fn,
                        )?
                    };
                    for l in 0..layer_ms.len() {
                        layer_ms[l].copy_from_slice(&m_flat[layer_offsets[l]..layer_offsets[l + 1]]);
                    }
                    step_rhs_evals = outcome.rhs_evals as u32;
                    step_fsal_reused = outcome.fsal_reused;
                    step_error_estimate = Some(outcome.eta_total);
                }
                IntegratorChoice::Abm3 => unreachable!(),
            }

            cur_time = mechanical_grid.advance(t0, h, next_time, target_end);
            step_count += 1;
            last_dt = h;
            let wall_ns = wall_t.elapsed().as_nanos() as u64;
            let (hn, _, e_ex, e_ext, e_ani, e_dmi, e_mag, max_h, max_t, mech_n) =
                eval_ml_coupled(&layer_ms, cur_time, &mut layer_workspaces, &mut handle)?;
            let (_, dm_n) = compute_ml_rhs(&handle, &layer_ms, &hn)?;
            let mm = mean_ml_m(&layer_ms);
            let (e_dmi, e_rotated_dmi) = crate::types::split_rotated_only_dmi_energy(rotated_only, e_dmi);
            let st = StepStats {
                step: step_count,
                time: cur_time,
                dt: h,
                mx: mm[0],
                my: mm[1],
                mz: mm[2],
                e_ex,
                e_ext,
                e_ani,
                e_dmi,
                e_rotated_dmi,
                e_mel: mech_n.e_mel,
                e_el: mech_n.e_el,
                e_kin_el: mech_n.e_kin_el,
                e_elec: mech_n.e_elec,
                h_piezo: mech_n.h_piezo,
                e_total: e_mag
                    + if elasto_plan.has_piezoelectricity {
                        mech_n.h_piezo
                    } else {
                        mech_n.e_el
                    }
                    + mech_n.e_mel
                    + mech_n.e_kin_el,
                elastic_residual_norm: mech_n.elastic_residual_norm,
                gauss_residual_norm: mech_n.gauss_residual_norm,
                max_dm_dt: dm_n,
                max_rhs_norm_per_s: dm_n,
                max_rhs_all_norm_per_s: dm_n,
                max_h_eff: max_h,
                max_torque_Apm: max_t,
                max_torque_all_Apm: max_t,
                max_torque_T: max_t * MU0,
                rhs_evals: step_rhs_evals,
                fsal_reused: step_fsal_reused,
                error_estimate: step_error_estimate,
                wall_time_ns: wall_ns,
                ..StepStats::default()
            };
            artifacts.record_scalar(&st)?;
            steps.push(st.clone());

            let mut due = Vec::new();
            for sched in &mut field_schedules {
                if FieldScheduleClock::Mechanics(start_time).advance_autosave_if_due(
                    &mut sched.next_time, sched.every_seconds, cur_time,
                ) {
                    due.push(sched.name.clone());
                    sched.last_sampled_step = Some(step_count);
                }
            }
            record_ml_snaps(
                &due,
                &layer_ms,
                step_count,
                cur_time,
                h,
                &mut layer_workspaces,
                &mut handle,
                &mut artifacts,
            )?;

            // Honor RelaxationControlIR (torque threshold, plateau, max_steps) truthfully!
            let energy_plateau_range = energy_plateau.record(st.e_total);
            let stop_for_relax = plan.relaxation.as_ref().is_some_and(|control| {
                st.step >= control.stop.max_steps.unwrap_or(u64::MAX)
                    || torque_confirmation.observe_stats(
                        control,
                        &st,
                        energy_plateau_range,
                        plan.gyromagnetic_ratio,
                        avg_damping,
                        pure_damping_relax,
                    )
            });
            completion_metrics = RelaxationCompletionMetrics {
                max_torque_apm: Some(st.max_torque_Apm),
                torque_confirmed: torque_confirmation.confirmed(),
                accepted_energy_plateau_range_j: energy_plateau_range,
                steps: st.step,
                relaxation_time_s: Some(st.time - start_time),
                numerical_stagnation: false,
            };
            if stop_for_relax {
                break;
            }
        }

        let unsampled: Vec<String> = field_schedules
            .iter()
            .filter(|s| s.last_sampled_step != Some(step_count))
            .map(|s| s.name.clone())
            .collect();
        record_ml_snaps(
            &unsampled,
            &layer_ms,
            step_count,
            cur_time,
            last_dt,
            &mut layer_workspaces,
            &mut handle,
            &mut artifacts,
        )?;

        let mut provenance = build_hpc_provenance(
            &runtime_info,
            None,
            false,
            plan.relaxation.as_ref(),
            Some(plan.integrator),
            pure_damping_relax,
        );
        if elasto_plan.has_piezoelectricity {
            let pz = handle.get_piezo_scalars()?;
            if let Some(piezo_tel) = super::super::elastodynamics_driver::build_fdm_piezo_telemetry(
                elasto_plan,
                pz.e_elec_j,
                pz.h_piezo_j,
                pz.gauss_residual_norm,
                pz.max_abs_phi_e_v,
            ) {
                provenance.piezoelectric_telemetry = Some(piezo_tel.clone());
                let mut rec_prov = artifacts.provenance_snapshot();
                rec_prov.piezoelectric_telemetry = Some(piezo_tel);
                artifacts.replace_provenance_synchronously(rec_prov)?;
            }
        }
        let (field_snapshots, field_snapshot_count, _recorded_prov) = artifacts.finish();
        let _ = last_dt;
        let completion = resolve_stage_completion(
            RunStatus::Completed,
            plan.relaxation.as_ref(),
            completion_metrics,
        );
        Ok(ExecutedRun {
            result: RunResult {
                status: RunStatus::Completed,
                steps,
                final_magnetization: flatten_all_m(&layer_ms),
                completion: Some(completion),
            },
            initial_magnetization,
            field_snapshots,
            field_snapshot_count,
            auxiliary_artifacts: Vec::new(),
            provenance,
        })
    }
}

pub(crate) fn run_cpu_hpc_probe_json(case_name: &str) -> Result<String, RunError> {
    #[cfg(any(feature = "cuda", feature = "fdm-native-cpu"))]
    {
        native_impl::run_probe_json(case_name)
    }
    #[cfg(not(any(feature = "cuda", feature = "fdm-native-cpu")))]
    {
        let _ = case_name;
        Err(RunError {
            message: "UnsupportedCapability(\"fdm_cpu_native_hpc_unavailable\"): fullmag-runner was built without native FDM library (enable cuda or fdm-native-cpu feature)".to_string(),
        })
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_native_hpc_fdm<'a>(
    plan: &FdmPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<LiveStepConsumer<'a>>,
    artifact_writer: Option<ArtifactPipelineSender>,
    terminal: Option<crate::constraints::FdmTerminalContext<'a>>,
) -> Result<ExecutedRun, RunError> {
    #[cfg(any(feature = "cuda", feature = "fdm-native-cpu"))]
    {
        native_impl::execute_single_grid(plan, until_seconds, outputs, live, artifact_writer, terminal)
    }
    #[cfg(not(any(feature = "cuda", feature = "fdm-native-cpu")))]
    {
        let _ = (plan, until_seconds, outputs, live, artifact_writer, terminal);
        Err(RunError {
            message: "UnsupportedCapability(\"fdm_cpu_native_hpc_unavailable\"): fullmag-runner was built without native FDM library".to_string(),
        })
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_native_hpc_fdm_multilayer<'a>(
    plan: &FdmMultilayerPlanIR,
    until_seconds: f64,
    outputs: &[OutputIR],
    live: Option<(
        &'a [u32; 3],
        crate::LiveFieldCadence,
        Option<&'a serde_json::Value>,
        &'a mut dyn FnMut(StepUpdate) -> StepAction,
    )>,
    artifact_writer: Option<ArtifactPipelineSender>,
) -> Result<ExecutedRun, RunError> {
    #[cfg(any(feature = "cuda", feature = "fdm-native-cpu"))]
    {
        native_impl::execute_multilayer(plan, until_seconds, outputs, live, artifact_writer)
    }
    #[cfg(not(any(feature = "cuda", feature = "fdm-native-cpu")))]
    {
        let _ = (plan, until_seconds, outputs, live, artifact_writer);
        Err(RunError {
            message: "UnsupportedCapability(\"fdm_cpu_native_hpc_unavailable\"): fullmag-runner was built without native FDM library".to_string(),
        })
    }
}

#[cfg(any(feature = "cuda", feature = "fdm-native-cpu"))]
pub(crate) use native_impl::{pack_piezo_ffi_desc, PackedPiezoFfi};

#[cfg(any(feature = "cuda", feature = "fdm-native-cpu"))]
pub(crate) fn with_elastodynamics_ffi_descs<R, F>(
    elasto: &FdmElastodynamicsPlanIR,
    single_plan: Option<&FdmPlanIR>,
    cb: F,
) -> Result<R, RunError>
where
    F: FnOnce(
        &fullmag_fdm_sys::fullmag_fdm_elastodynamics_desc_v1,
        &fullmag_fdm_sys::fullmag_fdm_elastodynamics_ext_desc_v1,
        fullmag_engine::FdmCpuElastodynamicsEngine,
    ) -> Result<R, RunError>,
{
    native_impl::with_elastodynamics_ffi_descs_impl(elasto, single_plan, None, cb)
}
