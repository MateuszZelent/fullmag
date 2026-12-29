//! ExchangeLlgProblem struct definition, constructors, and public API dispatch.

use crate::fdm::cpu::state::FdmCpuStateLayout;
#[cfg(feature = "parallel")]
use crate::fdm::cpu::soa_par::SOA_PAR_CHUNK;
use crate::{
    CellSize, EffectiveFieldObservables, EffectiveFieldTerms, EngineError, EngineErrorCode,
    EvaluationRequest, ExchangeLlgState, ExchangeLlgStateSoA, FdmBoundaryPolicy, FdmDemagBoundary,
    FftWorkspace, FrozenSpinsState, GridShape, IntegratorBuffers, LlgConfig, MaterialParameters,
    RegionalFieldDriveTerm, ResolvedFdmPeriodicWorkspace, Result, StepReport, TimeIntegrator,
    Vector3,
};
use crate::fdm::shared::terms::{FieldTime, SlonczewskiTimeExpression, TimeEvaluationSide};
use crate::fdm::shared::types::{
    LlbConfig, ProjectionPolicy, VdwExchangeConfig, VdwExchangeMonotonicity,
};
use sha2::Digest;
use std::sync::atomic::{AtomicU64, Ordering};

/// Execute a full FDM CPU time step inside a Rayon worker thread when running
/// multi-threaded so inner parallel field/integrator loops schedule via the
/// worker-local deque instead of injecting dozens of cold jobs per step into
/// the global crossbeam `Injector` queue (which allocates a 1520 B block every
/// 31 injections).
#[cfg(feature = "parallel")]
#[inline]
fn run_in_rayon_worker<R: Send>(cell_count: usize, f: impl FnOnce() -> R + Send) -> R {
    if cell_count <= SOA_PAR_CHUNK
        || rayon::current_thread_index().is_some()
        || rayon::current_num_threads() <= 1
    {
        f()
    } else {
        rayon::join(f, || ()).0
    }
}

#[cfg(not(feature = "parallel"))]
#[inline]
fn run_in_rayon_worker<R>(_: usize, f: impl FnOnce() -> R) -> R {
    f()
}

/// Cut-cell volume fraction and symmetric face apertures for conservative T0+ DMI.
#[derive(Debug, Clone, PartialEq)]
pub struct DmiCutCellGeometry {
    pub volume_fraction: Vec<f64>,
    pub face_link_xp: Vec<f64>,
    pub face_link_xm: Vec<f64>,
    pub face_link_yp: Vec<f64>,
    pub face_link_ym: Vec<f64>,
    pub face_link_zp: Vec<f64>,
    pub face_link_zm: Vec<f64>,
}

#[derive(Debug)]
pub struct ExchangeLlgProblem {
    pub grid: GridShape,
    pub cell_size: CellSize,
    pub material: MaterialParameters,
    pub dynamics: LlgConfig,
    pub terms: EffectiveFieldTerms,
    pub active_mask: Option<Vec<bool>>,
    /// Captured hard constraint for the active execution stage.
    pub frozen_spins: Option<FrozenSpinsState>,
    /// Per-axis periodic / open boundary policy for exchange and DMI stencils.
    pub boundary_policy: FdmBoundaryPolicy,
    /// Resolved demagnetization boundary realization.  Runtime construction
    /// must consume this value rather than infer demag semantics from local
    /// periodic stencil flags.
    pub demag_boundary: FdmDemagBoundary,
    /// Per-axis image counts for truncated-images periodic demag.
    /// Only used when `boundary_policy` has periodic axes.
    pub demag_image_counts: [u32; 3],
    /// Planner-resolved periodic workspace contract consumed by CPU FFT
    /// allocation. A mismatch is rejected before allocating buffers.
    pub resolved_periodic_workspace: Option<ResolvedFdmPeriodicWorkspace>,
    /// Temperature in Kelvin for Brown thermal field (sLLG). 0 = no thermal noise.
    pub temperature: f64,
    /// Current timestep used for thermal σ computation (set by runner before stepping).
    pub thermal_dt: f64,
    /// Global seed for counter-based thermal RNG (B7 reproducibility).
    /// Set once at problem construction; the combination
    /// `(thermal_seed, step_index, cell_index)` uniquely determines the
    /// thermal noise, regardless of thread count or decomposition.
    pub thermal_seed: u64,
    /// Monotonically increasing step counter for the thermal RNG.
    /// Incremented by each accepted step.
    thermal_step_counter: AtomicU64,
    /// Per-attempt thermal timestep override. Zero means that the public
    /// `thermal_dt` value is used. This execution-local value is not part of
    /// the authored problem contract.
    thermal_dt_override_bits: AtomicU64,
    pub ms_field: Option<Vec<f64>>,
    pub a_field: Option<Vec<f64>>,
    pub alpha_field: Option<Vec<f64>>,
    pub ku1_field: Option<Vec<f64>>,
    pub ku2_field: Option<Vec<f64>>,
    pub anisotropy_axis_field: Option<Vec<Vector3>>,
    /// Uniform unit interface normal for interfacial DMI (defaults to `+z` when `None`).
    pub dmi_interface_normal: Option<Vector3>,
    /// Per-cell interfacial DMI vector field `d_i = D_i * n_hat_i` [J/m²].
    /// Supersedes scalar `terms.interfacial_dmi` + `dmi_interface_normal` when set.
    pub dmi_vector_field: Option<Vec<Vector3>>,
    /// Optional cut-cell volume fraction and face apertures for conservative T0+ DMI.
    pub dmi_cut_cell: Option<std::sync::Arc<DmiCutCellGeometry>>,
    /// Per-connection exchange coefficients (note 0104,
    /// `material-fdm-connection-coefficient`). `None` keeps the per-cell
    /// harmonic stencil built from `a_field`.
    pub exchange_faces: Option<std::sync::Arc<crate::ExchangeFaces>>,
    /// Canonical regional field drives, separate from legacy per-node fields.
    pub regional_field_drives: Vec<RegionalFieldDriveTerm>,
    // Execution-local. The runner refreshes the next physical event for
    // every attempt. It is not part of the authored model or checkpoint.
    next_mechanical_event_s: Option<f64>,
    /// Optional scalar multiplier for the canonical Slonczewski current,
    /// evaluated at every physical RK stage time.
    slonczewski_time_expression: Option<SlonczewskiTimeExpression>,
    /// Resolved static external H_ext profile [A/m], kept separate from the
    /// legacy Oersted/antenna per-node buffer for observable provenance.
    pub static_external_field: Option<Vec<Vector3>>,
    /// Allow `Ms_i == 0.0` on active paramagnetic cells (Task 4, physics note 1070).
    /// When true, `Ms_i == 0.0` active cells yield exact `H_eff = 0`, `dm/dt = 0`, zero NaN/Inf.
    pub allow_zero_ms: bool,
    /// Optional 18-neighbor conservative curvilinear vdW anisotropic exchange tensor
    /// (`eq-vdw-fdm-18neighbor-stencil`, physics note 1070).
    pub vdw_exchange: Option<std::sync::Arc<VdwExchangeConfig>>,
    /// Optional singularity-free Brillouin-Landau LLB dynamics in R^3
    /// (`eq-vdw-llb-pde-decomposition`, physics note 1070).
    pub llb: Option<std::sync::Arc<LlbConfig>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepEndpointPolicy {
    Ordinary,
    HardPhysicalEndpoint,
}

impl ExchangeLlgProblem {
    pub fn new(
        grid: GridShape,
        cell_size: CellSize,
        material: MaterialParameters,
        dynamics: LlgConfig,
    ) -> Self {
        Self::with_terms(
            grid,
            cell_size,
            material,
            dynamics,
            EffectiveFieldTerms::default(),
        )
    }

    pub fn with_terms(
        grid: GridShape,
        cell_size: CellSize,
        material: MaterialParameters,
        dynamics: LlgConfig,
        terms: EffectiveFieldTerms,
    ) -> Self {
        Self::with_terms_and_mask(grid, cell_size, material, dynamics, terms, None)
            .expect("unmasked problem construction should be infallible")
    }

    pub fn with_terms_and_mask(
        grid: GridShape,
        cell_size: CellSize,
        material: MaterialParameters,
        dynamics: LlgConfig,
        terms: EffectiveFieldTerms,
        active_mask: Option<Vec<bool>>,
    ) -> Result<Self> {
        if let Some(mask) = active_mask.as_ref() {
            if mask.len() != grid.cell_count() {
                return Err(EngineError::new(format!(
                    "active_mask length {} does not match grid cell count {}",
                    mask.len(),
                    grid.cell_count()
                )));
            }
        }
        if let Some(sot) = terms.sot.as_ref() {
            if let Some(mask) = sot.active_mask.as_ref() {
                if mask.len() != grid.cell_count() {
                    return Err(EngineError::new(format!(
                        "prescribed SOT active_mask length {} does not match grid cell count {}",
                        mask.len(),
                        grid.cell_count()
                    )));
                }
            }
            if sot.envelope.as_ref().is_some_and(|envelope| {
                !matches!(envelope, fullmag_ir::TimeEnvelopeIR::Constant { .. })
            }) {
                return Err(EngineError::new(
                    "prescribed SOT non-constant envelope requires_stage_time_execution",
                ));
            }
        }
        if let Some(slonczewski) = terms.slonczewski_stt.as_ref() {
            if let Some(mask) = slonczewski.active_mask.as_ref() {
                if mask.len() != grid.cell_count() {
                    return Err(EngineError::new(format!(
                        "Slonczewski active_mask length {} does not match grid cell count {}",
                        mask.len(),
                        grid.cell_count()
                    )));
                }
            }
        }
        Ok(Self {
            grid,
            cell_size,
            material,
            dynamics,
            terms,
            active_mask,
            frozen_spins: None,
            boundary_policy: FdmBoundaryPolicy::default(),
            demag_boundary: FdmDemagBoundary::Open,
            demag_image_counts: [10, 10, 10],
            resolved_periodic_workspace: None,
            temperature: 0.0,
            thermal_dt: 1e-13,
            thermal_seed: 42,
            thermal_step_counter: AtomicU64::new(0),
            thermal_dt_override_bits: AtomicU64::new(0),
            ms_field: None,
            a_field: None,
            alpha_field: None,
            ku1_field: None,
            ku2_field: None,
            anisotropy_axis_field: None,
            dmi_interface_normal: None,
            dmi_vector_field: None,
            dmi_cut_cell: None,
            exchange_faces: None,
            regional_field_drives: Vec::new(),
            next_mechanical_event_s: None,
            slonczewski_time_expression: None,
            static_external_field: None,
            allow_zero_ms: false,
            vdw_exchange: None,
            llb: None,
        })
    }

    /// Carry the scheduler's absolute event through the derivative and the
    /// accepted-state calculation. A shorter adaptive retry keeps its own end.
    pub fn set_next_mechanical_event(&mut self, time_s: Option<f64>) {
        self.next_mechanical_event_s = time_s;
    }

    pub(crate) fn step_end_time(&self, start: f64, dt: f64) -> f64 {
        match self.next_mechanical_event_s {
            Some(edge) if edge > start && edge - start == dt => edge,
            _ => start + dt,
        }
    }

    /// Attach a compiled dimensionless multiplier to the canonical CPP STT.
    /// The runner calls this only after the planner has admitted the matching
    /// FP64 single-grid FDM RK45 lane.
    pub fn set_slonczewski_time_expression(
        &mut self,
        expression: &fullmag_ir::TimeExpressionIR,
    ) -> Result<()> {
        if self.terms.slonczewski_stt.is_none() {
            return Err(crate::EngineError::with_code(
                crate::EngineErrorCode::InvalidInput,
                "Slonczewski time expression requires an active Slonczewski STT term",
            ));
        }
        self.slonczewski_time_expression = Some(SlonczewskiTimeExpression::compile(expression)?);
        Ok(())
    }

    pub(crate) fn slonczewski_current_multiplier_at_time(
        &self,
        time_seconds: f64,
        side: TimeEvaluationSide,
    ) -> Result<f64> {
        match &self.slonczewski_time_expression {
            Some(expression) => expression.evaluate(time_seconds, side),
            None => Ok(1.0),
        }
    }

    /// Add spin torques to a coupled solver's field-derived LLG rate in 1/s.
    /// Return the updated maximum only when the rate has changed.
    pub fn add_coupled_direct_torques(
        &self,
        magnetization: &[Vector3],
        time: FieldTime,
        rhs: &mut [Vector3],
    ) -> Result<Option<f64>> {
        if self.terms.zhang_li_stt.is_none()
            && self.terms.slonczewski_stt.is_none()
            && self.terms.sot.is_none()
        {
            return Ok(None);
        }
        if magnetization.len() != self.grid.cell_count() || rhs.len() != magnetization.len() {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "coupled spin torques require one magnetization and rate per cell",
            ));
        }
        let multiplier = self.slonczewski_current_multiplier_at_time(time.seconds, time.side)?;
        self.direct_torques_add_into_with_slonczewski_multiplier(magnetization, rhs, multiplier);
        if let Some(frozen) = self.frozen_spins() {
            frozen.mask_final_rhs(rhs);
        }
        Ok(Some(crate::vector::max_norm(rhs)))
    }

    pub(crate) fn has_slonczewski_time_expression(&self) -> bool {
        self.slonczewski_time_expression.is_some()
    }

    pub fn regional_drive_field_at_time(&self, evaluation_time_s: f64) -> Vec<Vector3> {
        let mut field = vec![[0.0; 3]; self.grid.cell_count()];
        for drive in self
            .regional_field_drives
            .iter()
            .filter(|drive| drive.enabled)
        {
            let multiplier = drive.multiplier_at(evaluation_time_s);
            for (total, basis) in field.iter_mut().zip(&drive.basis_field) {
                total[0] += multiplier * basis[0];
                total[1] += multiplier * basis[1];
                total[2] += multiplier * basis[2];
            }
        }
        field
    }

    pub fn new_state(&self, magnetization: Vec<Vector3>) -> Result<ExchangeLlgState> {
        let mut state = ExchangeLlgState::new(self.grid, magnetization)?;
        if let Some(mask) = self.active_mask.as_ref() {
            for (index, is_active) in mask.iter().enumerate() {
                if !is_active {
                    state.magnetization[index] = [0.0, 0.0, 0.0];
                }
            }
        }
        Ok(state)
    }

    pub fn uniform_state(&self, value: Vector3) -> Result<ExchangeLlgState> {
        ExchangeLlgState::uniform(self.grid, value)
    }

    pub fn capture_frozen_spins_at_activation(
        &mut self,
        plan: &fullmag_ir::ResolvedFrozenSpinsPlanIR,
        state: &mut ExchangeLlgState,
    ) -> Result<()> {
        self.ensure_state_matches_grid(state)?;
        let frozen_spins = match self.frozen_spins.as_ref() {
            Some(previous) => FrozenSpinsState::reactivate_at_activation(
                previous,
                plan,
                self.active_mask.as_deref(),
                state.magnetization(),
            )?,
            None => FrozenSpinsState::capture_at_activation(
                plan,
                self.active_mask.as_deref(),
                state.magnetization(),
            )?,
        };
        // An explicit activation captures a new reference even when the mask
        // is unchanged. Every cached history was derived from the previous
        // constrained state and must therefore be discarded atomically.
        state.invalidate_fsal();
        state.reset_abm_history();
        self.frozen_spins = Some(frozen_spins);
        Ok(())
    }

    pub fn frozen_spins(&self) -> Option<&FrozenSpinsState> {
        self.frozen_spins.as_ref()
    }

    /// Apply the stage-scoped active constraint set without recapturing the
    /// reference of constraints that remain continuously active.
    pub fn transition_frozen_spins_at_stage_boundary(
        &mut self,
        plan: Option<&fullmag_ir::ResolvedFrozenSpinsPlanIR>,
        state: &mut ExchangeLlgState,
    ) -> Result<()> {
        self.ensure_state_matches_grid(state)?;
        let next = match (self.frozen_spins.as_ref(), plan) {
            (None, None) => return Ok(()),
            (None, Some(plan)) => FrozenSpinsState::capture_at_activation(
                plan,
                self.active_mask.as_deref(),
                state.magnetization(),
            )?,
            (Some(previous), Some(plan)) => FrozenSpinsState::transition_at_activation(
                previous,
                plan,
                self.active_mask.as_deref(),
                state.magnetization(),
            )?,
            (Some(previous), None) => FrozenSpinsState::deactivate_at_stage_boundary(previous)?,
        };
        if self
            .frozen_spins
            .as_ref()
            .is_none_or(|current| !current.same_constraint_values(&next))
        {
            state.invalidate_fsal();
            state.reset_abm_history();
        }
        self.frozen_spins = Some(next);
        Ok(())
    }

    /// Install a constraint restored from a durable checkpoint without
    /// re-evaluating the authored selector. The caller must validate the
    /// checkpoint against the resolved plan before passing the state here.
    pub fn restore_frozen_spins_checkpoint(
        &mut self,
        frozen_spins: FrozenSpinsState,
        state: &mut ExchangeLlgState,
    ) -> Result<()> {
        self.ensure_state_matches_grid(state)?;
        if frozen_spins.len() != self.grid.cell_count() {
            return Err(EngineError::new(
                "frozen_spins_checkpoint_grid_size_mismatch",
            ));
        }
        if let Some(active_mask) = self.active_mask.as_deref() {
            if let Some(index) = frozen_spins
                .mask()
                .iter()
                .zip(active_mask)
                .position(|(frozen, active)| *frozen && !*active)
            {
                return Err(EngineError::new(format!(
                    "frozen_spins_checkpoint_outside_active_domain: index {index}"
                )));
            }
        }
        frozen_spins.restore_reference(state.magnetization_mut());
        state.invalidate_fsal();
        state.reset_abm_history();
        self.frozen_spins = Some(frozen_spins);
        Ok(())
    }

    pub(crate) fn restore_frozen_reference(&self, candidate: &mut [Vector3]) {
        if let Some(frozen) = &self.frozen_spins {
            frozen.restore_reference(candidate);
        }
    }

    /// Build a reusable FFT workspace matching this problem's grid.
    pub fn create_workspace(&self) -> FftWorkspace {
        self.try_create_workspace()
            .unwrap_or_else(|error| panic!("{error}"))
    }

    /// Build the workspace and report invalid geometry or periodic workspace metadata.
    pub fn try_create_workspace(&self) -> Result<FftWorkspace> {
        if self.grid.nz == 1
            && !self.boundary_policy.has_any_periodic()
            && self.demag_boundary == FdmDemagBoundary::Open
        {
            return FftWorkspace::try_new_open_single_layer(
                self.grid.nx,
                self.grid.ny,
                self.cell_size.dx,
                self.cell_size.dy,
                self.cell_size.dz,
            )
            .map_err(|reason| {
                EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!("FDM FFT workspace rejected: {reason}"),
                )
            });
        }

        match self.demag_boundary {
            FdmDemagBoundary::PeriodicTruncatedImages { image_counts }
                if self.boundary_policy.has_any_periodic() =>
            {
                let workspace = if let Some(resolved) = self.resolved_periodic_workspace.as_ref() {
                    FftWorkspace::try_new_with_boundary_and_resolution(
                        self.grid.nx,
                        self.grid.ny,
                        self.grid.nz,
                        self.cell_size.dx,
                        self.cell_size.dy,
                        self.cell_size.dz,
                        &self.boundary_policy,
                        image_counts,
                        resolved,
                    )
                } else {
                    FftWorkspace::try_new_with_boundary(
                        self.grid.nx,
                        self.grid.ny,
                        self.grid.nz,
                        self.cell_size.dx,
                        self.cell_size.dy,
                        self.cell_size.dz,
                        &self.boundary_policy,
                        image_counts,
                    )
                };
                workspace.map_err(|reason| {
                    EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!("FDM periodic FFT workspace rejected: {reason}"),
                    )
                })
            }
            _ => FftWorkspace::try_new(
                self.grid.nx,
                self.grid.ny,
                self.grid.nz,
                self.cell_size.dx,
                self.cell_size.dy,
                self.cell_size.dz,
            )
            .map_err(|reason| {
                EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!("FDM FFT workspace rejected: {reason}"),
                )
            }),
        }
    }

    pub fn set_resolved_periodic_workspace(
        &mut self,
        resolved: Option<ResolvedFdmPeriodicWorkspace>,
    ) {
        self.resolved_periodic_workspace = resolved;
    }

    pub fn exchange_field(&self, state: &ExchangeLlgState) -> Result<Vec<Vector3>> {
        self.ensure_state_matches_grid(state)?;
        Ok(if self.terms.exchange {
            self.exchange_field_from_vectors(state.magnetization())
        } else {
            zero_vectors(self.grid.cell_count())
        })
    }

    pub fn demag_field(&self, state: &ExchangeLlgState) -> Result<Vec<Vector3>> {
        self.ensure_state_matches_grid(state)?;
        Ok(if self.terms.demag {
            self.demag_field_from_vectors(state.magnetization())?
        } else {
            zero_vectors(self.grid.cell_count())
        })
    }

    /// Full-domain stray field for observability. Unlike [`Self::demag_field`],
    /// this preserves values in inactive FDM cells while leaving the solver
    /// field and its active-cell mask unchanged.
    pub fn observable_demag_field(&self, state: &ExchangeLlgState) -> Result<Vec<Vector3>> {
        self.ensure_state_matches_grid(state)?;
        Ok(if self.terms.demag {
            self.observable_demag_field_from_vectors(state.magnetization())?
        } else {
            zero_vectors(self.grid.cell_count())
        })
    }

    /// Full-domain stray field using a workspace created for this problem.
    /// Observation callers may retain it across accepted states; it must not
    /// be shared concurrently with an integrator evaluation.
    pub fn observable_demag_field_with_workspace(
        &self,
        state: &ExchangeLlgState,
        ws: &mut FftWorkspace,
    ) -> Result<Vec<Vector3>> {
        self.ensure_state_matches_grid(state)?;
        Ok(if self.terms.demag {
            self.observable_demag_field_from_vectors_ws(state.magnetization(), ws)
        } else {
            zero_vectors(self.grid.cell_count())
        })
    }

    pub fn external_field(&self, state: &ExchangeLlgState) -> Result<Vec<Vector3>> {
        self.ensure_state_matches_grid(state)?;
        Ok(self.external_field_vectors())
    }

    pub fn effective_field(&self, state: &ExchangeLlgState) -> Result<Vec<Vector3>> {
        self.ensure_state_matches_grid(state)?;
        let mut ws = self.try_create_workspace()?;
        Ok(self.effective_field_from_vectors_ws_at_time(
            state.magnetization(),
            &mut ws,
            state.time_seconds,
        ))
    }

    pub fn observable_effective_field(&self, state: &ExchangeLlgState) -> Result<Vec<Vector3>> {
        self.ensure_state_matches_grid(state)?;
        if self.terms.demag {
            let mut ws = self.try_create_workspace()?;
            self.observable_effective_field_with_workspace(state, &mut ws)
        } else {
            Ok(self.observable_effective_field_from_vectors_opt_ws_at_time(
                state.magnetization(),
                None,
                state.time_seconds,
            ))
        }
    }

    /// Evaluate the current observable field without rebuilding FFT plans or
    /// Newell spectra. The workspace must have this problem's geometry/policy.
    pub fn observable_effective_field_with_workspace(
        &self,
        state: &ExchangeLlgState,
        ws: &mut FftWorkspace,
    ) -> Result<Vec<Vector3>> {
        self.ensure_state_matches_grid(state)?;
        Ok(self.observable_effective_field_from_vectors_ws_at_time(
            state.magnetization(),
            ws,
            state.time_seconds,
        ))
    }

    pub fn dmi_field(&self, state: &ExchangeLlgState) -> Result<Vec<Vector3>> {
        self.ensure_state_matches_grid(state)?;
        let interfacial = self.interfacial_dmi_field(state.magnetization());
        let rotated = self.rotated_interfacial_dmi_field(state.magnetization());
        let bulk = self.bulk_dmi_field(state.magnetization());
        Ok(interfacial
            .iter()
            .zip(rotated.iter())
            .zip(bulk.iter())
            .map(|((interfacial, rotated), bulk)| {
                crate::add(crate::add(*interfacial, *rotated), *bulk)
            })
            .collect())
    }

    pub fn llg_rhs(&self, state: &ExchangeLlgState) -> Result<Vec<Vector3>> {
        self.ensure_state_matches_grid(state)?;
        let mut ws = self.try_create_workspace()?;
        Ok(self.llg_rhs_from_vectors_ws(state.magnetization(), &mut ws))
    }

    pub fn exchange_energy(&self, state: &ExchangeLlgState) -> Result<f64> {
        self.ensure_state_matches_grid(state)?;
        Ok(if self.terms.exchange {
            self.exchange_energy_from_vectors(state.magnetization())
        } else {
            0.0
        })
    }

    pub fn exchange_energy_density(&self, state: &ExchangeLlgState) -> Result<Vec<f64>> {
        self.ensure_state_matches_grid(state)?;
        if !self.terms.exchange {
            return Ok(vec![0.0; self.grid.cell_count()]);
        }
        let field = self.exchange_field_from_vectors(state.magnetization());
        Ok(self.exchange_energy_density_from_field(state.magnetization(), &field))
    }

    pub fn demag_energy_density(&self, state: &ExchangeLlgState) -> Result<Vec<f64>> {
        self.ensure_state_matches_grid(state)?;
        if !self.terms.demag {
            return Ok(vec![0.0; self.grid.cell_count()]);
        }
        let mut ws = self.try_create_workspace()?;
        let field = self.demag_field_from_vectors_ws(state.magnetization(), &mut ws);
        Ok(self.demag_energy_density_from_fields(state.magnetization(), &field))
    }

    pub fn external_energy_density(&self, state: &ExchangeLlgState) -> Result<Vec<f64>> {
        self.ensure_state_matches_grid(state)?;
        if !self.has_external_zeeman_source()
            && !self.regional_field_drives.iter().any(|drive| drive.enabled)
        {
            return Ok(vec![0.0; self.grid.cell_count()]);
        }
        let mut field = self.external_zeeman_field_vectors_at_time(state.time_seconds);
        self.regional_field_drives_add_into_at_time(&mut field, state.time_seconds);
        Ok(self.external_energy_density_from_fields(state.magnetization(), &field))
    }

    pub fn magnetoelastic_energy_density(&self, state: &ExchangeLlgState) -> Result<Vec<f64>> {
        self.ensure_state_matches_grid(state)?;
        Ok(self.magnetoelastic_energy_density_from_vectors(state.magnetization()))
    }

    pub fn anisotropy_energy_density(&self, state: &ExchangeLlgState) -> Result<Vec<f64>> {
        self.ensure_state_matches_grid(state)?;
        Ok(self.anisotropy_energy_density_from_vectors(state.magnetization()))
    }

    pub fn dmi_energy_density(&self, state: &ExchangeLlgState) -> Result<Vec<f64>> {
        self.ensure_state_matches_grid(state)?;
        Ok(self.dmi_energy_density_from_vectors(state.magnetization()))
    }

    pub fn total_energy_density(&self, state: &ExchangeLlgState) -> Result<Vec<f64>> {
        self.total_energy_density_with_observed_fields(state, None)
    }

    /// Use the exchange and demagnetizing fields already observed at this accepted state.
    pub fn total_energy_density_with_observed_fields(
        &self,
        state: &ExchangeLlgState,
        observed: Option<(&[Vector3], &[Vector3])>,
    ) -> Result<Vec<f64>> {
        self.ensure_state_matches_grid(state)?;
        let (mut total, demag) = if let Some((exchange, demag)) = observed {
            let m = state.magnetization();
            if exchange.len() != m.len() || demag.len() != m.len() {
                return Err(EngineError::new("observed energy fields must match the magnetic grid"));
            }
            (
                self.exchange_energy_density_from_field(m, exchange),
                self.demag_energy_density_from_fields(m, demag),
            )
        } else {
            (self.exchange_energy_density(state)?, self.demag_energy_density(state)?)
        };
        let mut add_density = |density: Vec<f64>| {
            for (accum, value) in total.iter_mut().zip(density) {
                *accum += value;
            }
        };
        add_density(demag);
        add_density(self.external_energy_density(state)?);
        add_density(self.magnetoelastic_energy_density(state)?);
        add_density(self.anisotropy_energy_density(state)?);
        add_density(self.dmi_energy_density(state)?);
        Ok(total)
    }

    pub fn observe(&self, state: &ExchangeLlgState) -> Result<EffectiveFieldObservables> {
        self.ensure_state_matches_grid(state)?;
        if self.terms.demag {
            let mut ws = self.try_create_workspace()?;
            Ok(self.observe_vectors_ws_at_time(state.magnetization(), &mut ws, state.time_seconds))
        } else {
            Ok(self.observe_vectors_opt_ws_at_time(
                state.magnetization(),
                None,
                state.time_seconds,
            ))
        }
    }

    /// Observe all effective magnetic fields and energies for an arbitrary
    /// magnetization slice at `time_seconds`, reusing a pre-allocated FFT workspace.
    pub fn observe_vectors_with_workspace(
        &self,
        magnetization: &[Vector3],
        ws: &mut FftWorkspace,
        time_seconds: impl Into<FieldTime>,
    ) -> EffectiveFieldObservables {
        self.observe_vectors_ws_at_time(magnetization, ws, time_seconds)
    }

    /// Single step using a disposable FFT workspace.
    #[deprecated(
        since = "0.1.0",
        note = "creates workspaces per call; use step_with_buffers() or SolverSession for repeated stepping"
    )]
    pub fn step(&self, state: &mut ExchangeLlgState, dt: f64) -> Result<StepReport> {
        let mut ws = self.try_create_workspace()?;
        self.step_with_workspace(state, dt, &mut ws)
    }

    /// Step with a pre-built FFT workspace.
    ///
    /// This allocates temporary integrator buffers per call. Use
    /// [`Self::step_with_buffers`] for repeated stepping.
    pub fn step_with_workspace(
        &self,
        state: &mut ExchangeLlgState,
        dt: f64,
        ws: &mut FftWorkspace,
    ) -> Result<StepReport> {
        let mut bufs = self.create_integrator_buffers();
        self.step_with_buffers(state, dt, ws, &mut bufs)
    }

    /// Create preallocated integrator buffers sized for this problem's grid.
    pub fn create_integrator_buffers(&self) -> IntegratorBuffers {
        IntegratorBuffers::new(self.grid.cell_count())
    }

    /// Step with both a pre-built FFT workspace **and** preallocated integrator
    /// buffers.  This is the most efficient entry point.
    pub fn step_with_buffers(
        &self,
        state: &mut ExchangeLlgState,
        dt: f64,
        ws: &mut FftWorkspace,
        bufs: &mut IntegratorBuffers,
    ) -> Result<StepReport> {
        self.step_with_buffers_evaluation(state, dt, ws, bufs, EvaluationRequest::Full)
    }

    /// Step with both a pre-built FFT workspace and preallocated integrator
    /// buffers, choosing how much step-end telemetry to compute.
    pub fn step_with_buffers_evaluation(
        &self,
        state: &mut ExchangeLlgState,
        dt: f64,
        ws: &mut FftWorkspace,
        bufs: &mut IntegratorBuffers,
        evaluation: EvaluationRequest,
    ) -> Result<StepReport> {
        self.step_with_buffers_evaluation_policy(
            state,
            dt,
            ws,
            bufs,
            evaluation,
            StepEndpointPolicy::Ordinary,
        )
    }

    /// Execute the final, sub-`dt_min` RK45 interval to the exact physical
    /// endpoint supplied by the CPU reference runner. This is an internal
    /// runtime seam, not a second public timestep policy.
    #[doc(hidden)]
    pub fn step_rk45_to_hard_endpoint_with_buffers_evaluation(
        &self,
        state: &mut ExchangeLlgState,
        endpoint_time_s: f64,
        ws: &mut FftWorkspace,
        bufs: &mut IntegratorBuffers,
        evaluation: EvaluationRequest,
    ) -> Result<StepReport> {
        let dt = self.rk45_hard_endpoint_interval(state.time_seconds, endpoint_time_s)?;
        self.step_with_buffers_evaluation_policy(
            state,
            dt,
            ws,
            bufs,
            evaluation,
            StepEndpointPolicy::HardPhysicalEndpoint,
        )
    }

    fn rk45_hard_endpoint_interval(
        &self,
        current_time_s: f64,
        endpoint_time_s: f64,
    ) -> Result<f64> {
        if self.dynamics.integrator != TimeIntegrator::RK45 || !self.dynamics.adaptive_enabled {
            return Err(EngineError::with_code(
                EngineErrorCode::CapabilityUnavailable,
                "hard-endpoint subminimum stepping is available only for adaptive RK45",
            ));
        }
        let dt = endpoint_time_s - current_time_s;
        if !current_time_s.is_finite()
            || !endpoint_time_s.is_finite()
            || !dt.is_finite()
            || dt <= 0.0
            || dt >= self.dynamics.adaptive.dt_min
            || self.step_end_time(current_time_s, dt) != endpoint_time_s
        {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidTimestep,
                "hard-endpoint RK45 interval must be positive, representable, and shorter than dt_min",
            ));
        }
        Ok(dt)
    }

    /// There is no representable intermediate time between adjacent floats.
    /// A shorter retry cannot commit the full event's timestamp.
    pub(crate) fn check_event_clock(&self, start: f64, dt: f64) -> Result<()> {
        if let Some(edge) = self.next_mechanical_event_s {
            if edge.is_finite() && start.next_up() == edge && dt < edge - start {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidTimestep,
                    "attempt shorter than the last representable interval to a physical event",
                ));
            }
        }
        Ok(())
    }

    fn check_step_bounds(&self, dt: f64, policy: StepEndpointPolicy) -> Result<()> {
        if self.temperature > 0.0 && self.thermal_step() == u64::MAX {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "thermal_interval_exhausted",
            ));
        }
        if policy == StepEndpointPolicy::Ordinary
            && self.dynamics.integrator == TimeIntegrator::RK23
            && self.dynamics.adaptive_enabled
            && dt < self.dynamics.adaptive.dt_min
        {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidTimestep,
                "adaptive RK23 interval is shorter than dt_min; cannot reach the requested boundary without exceeding it",
            ));
        }
        Ok(())
    }

    fn step_with_buffers_evaluation_policy(
        &self,
        state: &mut ExchangeLlgState,
        dt: f64,
        ws: &mut FftWorkspace,
        bufs: &mut IntegratorBuffers,
        evaluation: EvaluationRequest,
        endpoint_policy: StepEndpointPolicy,
    ) -> Result<StepReport> {
        self.ensure_state_matches_grid(state)?;
        if !dt.is_finite() || dt <= 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidTimestep,
                "dt must be finite and positive",
            ));
        }
        self.check_step_bounds(dt, endpoint_policy)?;
        self.check_event_clock(state.time_seconds, dt)?;
        bufs.select_layout(if self.soa_fast_path_supported() {
            FdmCpuStateLayout::Soa
        } else {
            FdmCpuStateLayout::Aos
        })?;
        bufs.begin_adaptive_step();
        self.set_thermal_dt_for_attempt(dt);

        let result = run_in_rayon_worker(self.grid.cell_count(), || {
            if self.llb.is_some() {
                if endpoint_policy != StepEndpointPolicy::Ordinary {
                    return Err(EngineError::with_code(
                        EngineErrorCode::CapabilityUnavailable,
                        "hard-endpoint subminimum stepping is unavailable under LLB dynamics",
                    ));
                }
                if self.dynamics.integrator != TimeIntegrator::Heun {
                    return Err(EngineError::with_code(
                        EngineErrorCode::CapabilityUnavailable,
                        "LLB dynamics requires TimeIntegrator::Heun",
                    ));
                }
                return self.llb_heun_step_buf(state, dt, ws, bufs, evaluation);
            }
            match endpoint_policy {
                StepEndpointPolicy::HardPhysicalEndpoint => match self.dynamics.integrator {
                    TimeIntegrator::RK45 if self.soa_fast_path_supported() => {
                        self.rk45_step_soa_buf_at_hard_endpoint(state, dt, ws, bufs, evaluation)
                    }
                    TimeIntegrator::RK45 => {
                        self.rk45_step_buf_at_hard_endpoint(state, dt, ws, bufs, evaluation)
                    }
                    _ => Err(EngineError::with_code(
                        EngineErrorCode::CapabilityUnavailable,
                        "hard-endpoint subminimum stepping requires adaptive RK45",
                    )),
                },
                StepEndpointPolicy::Ordinary => match self.dynamics.integrator {
                    TimeIntegrator::Heun if self.soa_fast_path_supported() => {
                        self.heun_step_soa_buf(state, dt, ws, bufs, evaluation)
                    }
                    TimeIntegrator::Heun => self.heun_step_buf(state, dt, ws, bufs, evaluation),
                    TimeIntegrator::RK4 if self.soa_fast_path_supported() => {
                        self.rk4_step_soa_buf(state, dt, ws, bufs, evaluation)
                    }
                    TimeIntegrator::RK4 => self.rk4_step_buf(state, dt, ws, bufs, evaluation),
                    TimeIntegrator::RK23 if self.soa_fast_path_supported() => {
                        self.rk23_step_soa_buf(state, dt, ws, bufs, evaluation)
                    }
                    TimeIntegrator::RK23 => self.rk23_step_buf(state, dt, ws, bufs, evaluation),
                    TimeIntegrator::RK45 if self.soa_fast_path_supported() => {
                        self.rk45_step_soa_buf(state, dt, ws, bufs, evaluation)
                    }
                    TimeIntegrator::RK45 => self.rk45_step_buf(state, dt, ws, bufs, evaluation),
                    TimeIntegrator::ABM3 if self.soa_fast_path_supported() => {
                        self.abm3_step_soa_buf(state, dt, ws, bufs, evaluation)
                    }
                    TimeIntegrator::ABM3 => self.abm3_step_buf(state, dt, ws, bufs, evaluation),
                },
            }
        });
        self.clear_thermal_dt_for_attempt();
        if result.is_ok() {
            self.restore_frozen_reference(&mut state.magnetization);
            self.advance_thermal_step();
        }
        result
    }

    /// Step a persistent SoA state with a pre-built FFT workspace and
    /// preallocated integrator buffers.
    ///
    /// This entry point is intentionally limited to the supported CPU SoA
    /// fast-path terms; unsupported problems should continue through the
    /// AoS-compatible API until their SoA field/RHS implementations exist.
    pub fn step_soa_with_buffers_evaluation(
        &self,
        state: &mut ExchangeLlgStateSoA,
        dt: f64,
        ws: &mut FftWorkspace,
        bufs: &mut IntegratorBuffers,
        evaluation: EvaluationRequest,
    ) -> Result<StepReport> {
        self.step_soa_with_buffers_evaluation_policy(
            state,
            dt,
            ws,
            bufs,
            evaluation,
            StepEndpointPolicy::Ordinary,
        )
    }

    /// Persistent-SoA counterpart of
    /// [`step_rk45_to_hard_endpoint_with_buffers_evaluation`].
    #[doc(hidden)]
    pub fn step_rk45_soa_to_hard_endpoint_with_buffers_evaluation(
        &self,
        state: &mut ExchangeLlgStateSoA,
        endpoint_time_s: f64,
        ws: &mut FftWorkspace,
        bufs: &mut IntegratorBuffers,
        evaluation: EvaluationRequest,
    ) -> Result<StepReport> {
        let dt = self.rk45_hard_endpoint_interval(state.time_seconds, endpoint_time_s)?;
        self.step_soa_with_buffers_evaluation_policy(
            state,
            dt,
            ws,
            bufs,
            evaluation,
            StepEndpointPolicy::HardPhysicalEndpoint,
        )
    }

    fn step_soa_with_buffers_evaluation_policy(
        &self,
        state: &mut ExchangeLlgStateSoA,
        dt: f64,
        ws: &mut FftWorkspace,
        bufs: &mut IntegratorBuffers,
        evaluation: EvaluationRequest,
        endpoint_policy: StepEndpointPolicy,
    ) -> Result<StepReport> {
        self.ensure_soa_state_matches_grid(state)?;
        if !dt.is_finite() || dt <= 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidTimestep,
                "dt must be finite and positive",
            ));
        }
        self.check_step_bounds(dt, endpoint_policy)?;
        self.check_event_clock(state.time_seconds, dt)?;
        if !self.soa_fast_path_supported() {
            let reason = self
                .soa_fast_path_rejection_reason()
                .unwrap_or("capability_matrix_rejected");
            return Err(EngineError::with_code(
                EngineErrorCode::CapabilityUnavailable,
                format!("CPU SoA fast path unavailable: {reason}"),
            ));
        }
        bufs.select_layout(FdmCpuStateLayout::Soa)?;
        bufs.begin_adaptive_step();
        self.set_thermal_dt_for_attempt(dt);

        let result = run_in_rayon_worker(self.grid.cell_count(), || match endpoint_policy {
            StepEndpointPolicy::HardPhysicalEndpoint => match self.dynamics.integrator {
                TimeIntegrator::RK45 => {
                    self.rk45_step_soa_state_buf_at_hard_endpoint(state, dt, ws, bufs, evaluation)
                }
                _ => Err(EngineError::with_code(
                    EngineErrorCode::CapabilityUnavailable,
                    "hard-endpoint subminimum stepping requires adaptive RK45",
                )),
            },
            StepEndpointPolicy::Ordinary => match self.dynamics.integrator {
                TimeIntegrator::Heun => {
                    self.heun_step_soa_state_buf(state, dt, ws, bufs, evaluation)
                }
                TimeIntegrator::RK4 => self.rk4_step_soa_state_buf(state, dt, ws, bufs, evaluation),
                TimeIntegrator::RK23 => {
                    self.rk23_step_soa_state_buf(state, dt, ws, bufs, evaluation)
                }
                TimeIntegrator::RK45 => {
                    self.rk45_step_soa_state_buf(state, dt, ws, bufs, evaluation)
                }
                TimeIntegrator::ABM3 => {
                    self.abm3_step_soa_state_buf(state, dt, ws, bufs, evaluation)
                }
            },
        });
        self.clear_thermal_dt_for_attempt();
        if result.is_ok() {
            self.advance_thermal_step();
        }
        result
    }

    pub(crate) fn ensure_state_matches_grid(&self, state: &ExchangeLlgState) -> Result<()> {
        if state.grid != self.grid {
            return Err(EngineError::new(
                "state grid does not match the problem grid shape",
            ));
        }
        Ok(())
    }

    pub(crate) fn ensure_soa_state_matches_grid(&self, state: &ExchangeLlgStateSoA) -> Result<()> {
        if state.grid != self.grid || state.cell_count() != self.grid.cell_count() {
            return Err(EngineError::new(
                "SoA state grid does not match the problem grid shape",
            ));
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn is_active(&self, flat_index: usize) -> bool {
        self.active_mask
            .as_ref()
            .map(|mask| mask[flat_index])
            .unwrap_or(true)
    }

    /// True iff `flat_index` is both geometrically active and carries positive
    /// saturation magnetization (`Ms_i > 0.0`). Active cells with `Ms_i == 0.0`
    /// represent paramagnetic regions under thermodynamic Callen-Callen scaling
    /// and yield zero effective field and zero `dm/dt` without division by zero.
    #[inline]
    pub(crate) fn is_magnetic_cell(&self, flat_index: usize) -> bool {
        self.is_active(flat_index) && self.ms_at(flat_index) > 0.0
    }

    /// Enable or disable zero-`Ms` paramagnetic cell masking on active cells.
    /// Call before `with_spatial_fields` when `ms_field` contains `0.0` entries
    /// on active cells.
    pub fn with_allow_zero_ms(mut self, allow: bool) -> Self {
        self.allow_zero_ms = allow;
        self
    }

    /// Attach or clear curvilinear 18-neighbor van der Waals anisotropic exchange
    /// tensor configuration (`eq-vdw-fdm-18neighbor-stencil`, physics note 1070).
    pub fn with_vdw_exchange(mut self, config: Option<VdwExchangeConfig>) -> Result<Self> {
        let Some(cfg) = config else {
            self.vdw_exchange = None;
            return Ok(self);
        };
        let n = self.grid.cell_count();
        if let Some(a_perp) = cfg.a_perp_scalar {
            if !a_perp.is_finite() || a_perp < 0.0 {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    "vdw_exchange.a_perp_scalar must be finite and >= 0",
                ));
            }
        }
        if let Some(ref field) = cfg.a_perp_field {
            if field.len() != n {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!(
                        "vdw_exchange.a_perp_field length {} does not match grid cell count {n}",
                        field.len()
                    ),
                ));
            }
            if field.iter().any(|&v| !v.is_finite() || v < 0.0) {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    "vdw_exchange.a_perp_field contains non-finite or negative values",
                ));
            }
        }
        let normal_uniform = if let Some(u) = cfg.normal_uniform {
            if u.iter().any(|c| !c.is_finite()) {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    "vdw_exchange.normal_uniform contains non-finite components",
                ));
            }
            let len = crate::vector::norm(u);
            if len <= 1.0e-12 {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    "vdw_exchange.normal_uniform has near-zero norm",
                ));
            }
            Some(crate::vector::scale(u, 1.0 / len))
        } else {
            None
        };
        let normal_field = if let Some(field) = cfg.normal_field {
            if field.len() != n {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!(
                        "vdw_exchange.normal_field length {} does not match grid cell count {n}",
                        field.len()
                    ),
                ));
            }
            let mut normalized = Vec::with_capacity(n);
            for (index, u) in field.into_iter().enumerate() {
                if u.iter().any(|c| !c.is_finite()) {
                    return Err(EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        "vdw_exchange.normal_field contains non-finite components",
                    ));
                }
                let len = crate::vector::norm(u);
                if len <= 1.0e-12 {
                    if self.is_active(index) {
                        return Err(EngineError::with_code(
                            EngineErrorCode::InvalidInput,
                            format!(
                                "vdw_exchange.normal_field has near-zero norm on active cell {index}"
                            ),
                        ));
                    }
                    normalized.push([0.0, 0.0, 1.0]);
                } else {
                    normalized.push(crate::vector::scale(u, 1.0 / len));
                }
            }
            Some(normalized)
        } else {
            None
        };
        self.vdw_exchange = Some(std::sync::Arc::new(VdwExchangeConfig {
            a_perp_scalar: cfg.a_perp_scalar,
            a_perp_field: cfg.a_perp_field,
            normal_uniform,
            normal_field,
        }));
        Ok(self)
    }

    /// Attach or clear singularity-free Brillouin-Landau LLB dynamics in R^3.
    pub fn with_llb(mut self, config: Option<LlbConfig>) -> Result<Self> {
        let Some(cfg) = config else {
            self.llb = None;
            return Ok(self);
        };
        if !cfg.temperature_k.is_finite() || cfg.temperature_k < 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "llb.temperature_k must be finite and >= 0",
            ));
        }
        if !cfg.spin_s.is_finite() || cfg.spin_s <= 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "llb.spin_s must be finite and > 0",
            ));
        }
        if !cfg.lambda_damp.is_finite() || cfg.lambda_damp <= 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "llb.lambda_damp must be finite and > 0",
            ));
        }
        if !cfg.mu_at.is_finite() || cfg.mu_at <= 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "llb.mu_at must be finite and > 0",
            ));
        }
        if !cfg.curie_temperature_k.is_finite() || cfg.curie_temperature_k <= 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "llb.curie_temperature_k must be finite and > 0",
            ));
        }
        if !cfg.m_reg.is_finite() || cfg.m_reg <= 0.0 {
            return Err(EngineError::with_code(
                EngineErrorCode::InvalidInput,
                "llb.m_reg must be finite and > 0",
            ));
        }
        if let Some(ref tc_field) = cfg.curie_temperature_field {
            let n = self.grid.cell_count();
            if tc_field.len() != n {
                return Err(EngineError::with_code(
                    EngineErrorCode::InvalidInput,
                    format!(
                        "llb.curie_temperature_field length {} does not match grid cell count {n}",
                        tc_field.len()
                    ),
                ));
            }
            for (index, &tc) in tc_field.iter().enumerate() {
                if !tc.is_finite() || tc < 0.0 || (self.is_active(index) && tc <= 0.0) {
                    return Err(EngineError::with_code(
                        EngineErrorCode::InvalidInput,
                        format!(
                            "llb.curie_temperature_field must be finite and > 0 on active cell {index}"
                        ),
                    ));
                }
            }
        }
        self.dynamics.projection_policy = ProjectionPolicy::Unprojected;
        self.llb = Some(std::sync::Arc::new(cfg));
        Ok(self)
    }

    /// Construct an unprojected R^3 state matching this problem's grid and active mask.
    /// Active cells preserve arbitrary `|m| >= 0` (including `|m| = 0` at `T >= Tc`).
    pub fn unprojected_state(&self, mut magnetization: Vec<Vector3>) -> Result<ExchangeLlgState> {
        if magnetization.len() != self.grid.cell_count() {
            return Err(EngineError::new(format!(
                "magnetization length {} does not match grid cell count {}",
                magnetization.len(),
                self.grid.cell_count()
            )));
        }
        for (index, m) in magnetization.iter_mut().enumerate() {
            if !self.is_active(index) {
                *m = [0.0, 0.0, 0.0];
            }
        }
        ExchangeLlgState::new_unprojected(self.grid, magnetization)
    }

    /// Explicitly advance one LLB Heun step in R^3.
    pub fn step_llb(
        &self,
        state: &mut ExchangeLlgState,
        dt: f64,
        ws: &mut FftWorkspace,
        bufs: &mut IntegratorBuffers,
        evaluation: EvaluationRequest,
    ) -> Result<StepReport> {
        if self.llb.is_none() {
            return Err(EngineError::with_code(
                EngineErrorCode::CapabilityUnavailable,
                "step_llb requires LlbConfig attached via with_llb",
            ));
        }
        self.step_with_buffers_evaluation_policy(
            state,
            dt,
            ws,
            bufs,
            evaluation,
            StepEndpointPolicy::Ordinary,
        )
    }

    #[inline]
    pub fn vdw_a_perp_at(&self, i: usize) -> f64 {
        let a_par = self.a_at(i);
        match self.vdw_exchange.as_deref() {
            Some(cfg) => cfg
                .a_perp_field
                .as_ref()
                .map(|field| field[i])
                .or(cfg.a_perp_scalar)
                .unwrap_or(a_par),
            None => a_par,
        }
    }

    #[inline]
    pub fn vdw_normal_at(&self, i: usize) -> Vector3 {
        if let Some(cfg) = self.vdw_exchange.as_deref() {
            if let Some(ref field) = cfg.normal_field {
                return field[i];
            }
            if let Some(u) = cfg.normal_uniform {
                return u;
            }
        }
        if let Some(ref field) = self.anisotropy_axis_field {
            return field[i];
        }
        if let Some(u) = self.dmi_interface_normal {
            return u;
        }
        self.anisotropy_axis_at(i)
    }

    /// Compute local 3x3 symmetric vdW exchange tensor `A_ab = A_par (delta_ab - n_a n_b) + A_perp n_a n_b`.
    #[inline]
    pub fn vdw_exchange_tensor_at(&self, i: usize) -> [[f64; 3]; 3] {
        let a_par = self.a_at(i);
        let a_perp = self.vdw_a_perp_at(i);
        let n = self.vdw_normal_at(i);
        let diff = a_perp - a_par;
        [
            [
                a_par + diff * n[0] * n[0],
                diff * n[0] * n[1],
                diff * n[0] * n[2],
            ],
            [
                diff * n[1] * n[0],
                a_par + diff * n[1] * n[1],
                diff * n[1] * n[2],
            ],
            [
                diff * n[2] * n[0],
                diff * n[2] * n[1],
                a_par + diff * n[2] * n[2],
            ],
        ]
    }

    /// Compute the discrete axial-weight monotonicity diagnostic for the active
    /// 18-neighbor vdW exchange stencil (`eq-vdw-fdm-18neighbor-stencil`).
    pub fn vdw_exchange_monotonicity(&self) -> Option<VdwExchangeMonotonicity> {
        self.vdw_exchange.as_ref()?;
        let deltas = [self.cell_size.dx, self.cell_size.dy, self.cell_size.dz];
        let mut min_margin = f64::INFINITY;
        let mut visited_any = false;
        for i in 0..self.grid.cell_count() {
            if !self.is_active(i) {
                continue;
            }
            visited_any = true;
            let a_ten = self.vdw_exchange_tensor_at(i);
            for axis in 0..3 {
                let mut margin = a_ten[axis][axis];
                for other in 0..3 {
                    if other != axis {
                        margin -= a_ten[axis][other].abs() * (deltas[axis] / deltas[other]);
                    }
                }
                if margin < min_margin {
                    min_margin = margin;
                }
            }
        }
        let min_axial_margin = if visited_any { min_margin } else { 0.0 };
        Some(VdwExchangeMonotonicity {
            min_axial_margin,
            monotonic_all_nonnegative: min_axial_margin >= -1.0e-18,
        })
    }

    #[inline]
    pub fn llb_tc_at(&self, i: usize) -> f64 {
        match self.llb.as_deref() {
            Some(cfg) => cfg
                .curie_temperature_field
                .as_ref()
                .map_or(cfg.curie_temperature_k, |field| field[i]),
            None => 0.0,
        }
    }

    /// Read the current thermal step counter.
    pub fn thermal_step(&self) -> u64 {
        self.thermal_step_counter.load(Ordering::Relaxed)
    }

    /// Restore the accepted counter-based thermal RNG position from an exact
    /// compatible checkpoint before resuming execution.
    pub fn restore_thermal_step(&self, step: u64) {
        self.thermal_step_counter.store(step, Ordering::Relaxed);
    }

    /// Advance the thermal step counter by one (call after each accepted step).
    pub fn advance_thermal_step(&self) {
        self.thermal_step_counter.fetch_add(1, Ordering::Relaxed);
    }

    /// Select the Brown thermal timestep used for subsequent RHS evaluations
    /// while preserving `thermal_dt == 0.0` outside active time steps.
    pub fn set_thermal_dt(&self, dt: f64) {
        self.set_thermal_dt_for_attempt(dt);
    }

    /// Clear any temporary Brown thermal timestep override after a step.
    pub fn clear_thermal_dt(&self) {
        self.clear_thermal_dt_for_attempt();
    }

    /// Select the timestep used by Brown thermal-field evaluations for the
    /// current integrator attempt. Adaptive retries replace this value before
    /// evaluating their stages, while the counter/seed remain unchanged.
    pub(crate) fn set_thermal_dt_for_attempt(&self, dt: f64) {
        let bits = (dt.is_finite() && dt > 0.0)
            .then_some(dt.to_bits())
            .unwrap_or(0);
        self.thermal_dt_override_bits.store(bits, Ordering::Relaxed);
    }

    /// Clear the attempt-local thermal timestep override after a public step
    /// returns. Observation APIs then use the authored `thermal_dt` again.
    pub(crate) fn clear_thermal_dt_for_attempt(&self) {
        self.thermal_dt_override_bits.store(0, Ordering::Relaxed);
    }

    pub(crate) fn thermal_dt_for_evaluation(&self) -> f64 {
        let bits = self.thermal_dt_override_bits.load(Ordering::Relaxed);
        if bits == 0 {
            self.thermal_dt
        } else {
            f64::from_bits(bits)
        }
    }

    pub fn with_spatial_fields(
        mut self,
        ms_field: Option<Vec<f64>>,
        a_field: Option<Vec<f64>>,
        alpha_field: Option<Vec<f64>>,
    ) -> Result<Self> {
        let n = self.grid.cell_count();
        if let Some(ref field) = ms_field {
            if field.len() != n {
                return Err(EngineError::new(format!(
                    "ms_field length {} does not match grid cell count {}",
                    field.len(),
                    n
                )));
            }
            if field.iter().any(|&v| !v.is_finite() || v < 0.0) {
                return Err(EngineError::new(
                    "ms_field contains non-finite or negative values".to_string(),
                ));
            }
            if !self.allow_zero_ms
                && field
                    .iter()
                    .enumerate()
                    .any(|(index, &value)| value == 0.0 && self.is_active(index))
            {
                return Err(EngineError::new(
                    "ms_field contains zero on an active cell".to_string(),
                ));
            }
        }
        if let Some(ref field) = a_field {
            if field.len() != n {
                return Err(EngineError::new(format!(
                    "a_field length {} does not match grid cell count {}",
                    field.len(),
                    n
                )));
            }
            if field.iter().any(|&v| !v.is_finite() || v < 0.0) {
                return Err(EngineError::new(
                    "a_field contains non-finite or negative values".to_string(),
                ));
            }
        }
        if let Some(ref field) = alpha_field {
            if field.len() != n {
                return Err(EngineError::new(format!(
                    "alpha_field length {} does not match grid cell count {}",
                    field.len(),
                    n
                )));
            }
            if field.iter().any(|&v| !v.is_finite() || v < 0.0) {
                return Err(EngineError::new(
                    "alpha_field contains non-finite or negative values".to_string(),
                ));
            }
        }
        self.ms_field = ms_field;
        self.a_field = a_field;
        self.alpha_field = alpha_field;
        Ok(self)
    }

    pub fn with_anisotropy_fields(
        mut self,
        ku1_field: Option<Vec<f64>>,
        ku2_field: Option<Vec<f64>>,
        anisotropy_axis_field: Option<Vec<Vector3>>,
    ) -> Result<Self> {
        let n = self.grid.cell_count();
        if let Some(ref field) = ku1_field {
            if field.len() != n {
                return Err(EngineError::new(format!(
                    "ku1_field length {} does not match grid cell count {}",
                    field.len(),
                    n
                )));
            }
            if field.iter().any(|&v| !v.is_finite()) {
                return Err(EngineError::new(
                    "ku1_field contains non-finite values".to_string(),
                ));
            }
        }
        if let Some(ref field) = ku2_field {
            if field.len() != n {
                return Err(EngineError::new(format!(
                    "ku2_field length {} does not match grid cell count {}",
                    field.len(),
                    n
                )));
            }
            if field.iter().any(|&v| !v.is_finite()) {
                return Err(EngineError::new(
                    "ku2_field contains non-finite values".to_string(),
                ));
            }
        }
        let normalized_axis_field = if let Some(field) = anisotropy_axis_field {
            if field.len() != n {
                return Err(EngineError::new(format!(
                    "anisotropy_axis_field length {} does not match grid cell count {}",
                    field.len(),
                    n
                )));
            }
            let mut normalized = Vec::with_capacity(n);
            for (index, axis) in field.into_iter().enumerate() {
                if axis.iter().any(|&v| !v.is_finite()) {
                    return Err(EngineError::new(
                        "anisotropy_axis_field contains non-finite components".to_string(),
                    ));
                }
                let norm_val = crate::vector::norm(axis);
                if norm_val <= 1.0e-12 {
                    if self.is_active(index) {
                        return Err(EngineError::new(format!(
                            "anisotropy_axis_field contains zero-norm axis on active cell {index}"
                        )));
                    }
                    normalized.push([0.0, 0.0, 1.0]);
                } else {
                    normalized.push(crate::vector::scale(axis, 1.0 / norm_val));
                }
            }
            Some(normalized)
        } else {
            None
        };
        self.ku1_field = ku1_field;
        self.ku2_field = ku2_field;
        self.anisotropy_axis_field = normalized_axis_field;
        Ok(self)
    }

    /// Attach uniform interface normal and/or per-cell DMI vector field
    /// `d_i = D_i * n_hat_i` [J/m²] for curvilinear Bond-Moriya interfacial DMI.
    pub fn with_dmi_fields(
        mut self,
        dmi_interface_normal: Option<Vector3>,
        dmi_vector_field: Option<Vec<Vector3>>,
    ) -> Result<Self> {
        let normalized_normal = if let Some(normal) = dmi_interface_normal {
            if normal.iter().any(|v| !v.is_finite()) {
                return Err(EngineError::new(
                    "dmi_interface_normal contains non-finite components",
                ));
            }
            let norm_val = crate::vector::norm(normal);
            if norm_val <= 1.0e-12 {
                return Err(EngineError::new(
                    "degenerate_normal_field: dmi_interface_normal has near-zero norm",
                ));
            }
            Some(crate::vector::scale(normal, 1.0 / norm_val))
        } else {
            None
        };
        if let Some(ref field) = dmi_vector_field {
            let n = self.grid.cell_count();
            if field.len() != n {
                return Err(EngineError::new(format!(
                    "dmi_vector_field length {} does not match grid cell count {}",
                    field.len(),
                    n
                )));
            }
            if field
                .iter()
                .any(|v| v.iter().any(|component| !component.is_finite()))
            {
                return Err(EngineError::new(
                    "dmi_vector_field contains non-finite components",
                ));
            }
        }
        self.dmi_interface_normal = normalized_normal;
        self.dmi_vector_field = dmi_vector_field;
        Ok(self)
    }

    /// Attach cut-cell volume fraction and face apertures for conservative T0+ DMI.
    pub fn with_dmi_cut_cell_geometry(
        mut self,
        geometry: Option<DmiCutCellGeometry>,
    ) -> Result<Self> {
        if let Some(ref cc) = geometry {
            let n = self.grid.cell_count();
            for (name, buf) in [
                ("volume_fraction", &cc.volume_fraction),
                ("face_link_xp", &cc.face_link_xp),
                ("face_link_xm", &cc.face_link_xm),
                ("face_link_yp", &cc.face_link_yp),
                ("face_link_ym", &cc.face_link_ym),
                ("face_link_zp", &cc.face_link_zp),
                ("face_link_zm", &cc.face_link_zm),
            ] {
                if buf.len() != n {
                    return Err(EngineError::new(format!(
                        "dmi_cut_cell.{name} length {} does not match grid cell count {n}",
                        buf.len()
                    )));
                }
                if buf.iter().any(|v| !v.is_finite() || *v < 0.0 || *v > 1.0 + 1e-12) {
                    return Err(EngineError::new(format!(
                        "dmi_cut_cell.{name} contains out-of-range or non-finite values"
                    )));
                }
            }
        }
        self.dmi_cut_cell = geometry.map(std::sync::Arc::new);
        Ok(self)
    }

    #[inline]
    pub fn has_interfacial_dmi(&self) -> bool {
        self.dmi_vector_field.is_some()
            || self.terms.interfacial_dmi.is_some_and(|d| d.abs() > 0.0)
    }

    #[inline]
    pub fn uses_curvilinear_interfacial_dmi(&self) -> bool {
        self.dmi_vector_field.is_some()
            || self.dmi_cut_cell.is_some()
            || self.dmi_interface_normal.is_some_and(|n| {
                n[0].abs() > 1e-12 || n[1].abs() > 1e-12 || (n[2] - 1.0).abs() > 1e-12
            })
    }

    #[inline]
    pub fn interfacial_dmi_vector_at(&self, i: usize) -> Vector3 {
        if let Some(field) = self.dmi_vector_field.as_ref() {
            field[i]
        } else {
            let d = self.terms.interfacial_dmi.unwrap_or(0.0);
            let n = self.dmi_interface_normal.unwrap_or([0.0, 0.0, 1.0]);
            [d * n[0], d * n[1], d * n[2]]
        }
    }

    /// Attach the realized exchange operator. `Uniform` keeps the scalar
    /// stencil; `Faces` replaces the per-cell harmonic stencil.
    pub fn with_exchange_operator(mut self, operator: crate::ExchangeOperator) -> Result<Self> {
        self.exchange_faces = match operator {
            crate::ExchangeOperator::Uniform => None,
            crate::ExchangeOperator::Faces(faces) => {
                let cells = self.grid.cell_count();
                if [&faces.x_plus, &faces.y_plus, &faces.z_plus]
                    .iter()
                    .any(|values| values.len() != cells)
                {
                    return Err(EngineError::new(format!(
                        "exchange face coefficients must have {cells} entries per axis"
                    )));
                }
                Some(std::sync::Arc::new(faces))
            }
        };
        Ok(self)
    }

    pub fn with_static_external_field(
        mut self,
        static_external_field: Option<Vec<Vector3>>,
    ) -> Result<Self> {
        if let Some(field) = static_external_field.as_ref() {
            if field.len() != self.grid.cell_count() {
                return Err(EngineError::new(format!(
                    "static external field length {} does not match grid cell count {}",
                    field.len(),
                    self.grid.cell_count()
                )));
            }
            if field
                .iter()
                .any(|value| value.iter().any(|component| !component.is_finite()))
            {
                return Err(EngineError::new(
                    "static external field contains non-finite values",
                ));
            }
        }
        self.static_external_field = static_external_field;
        Ok(self)
    }

    pub fn ms_at(&self, i: usize) -> f64 {
        self.ms_field
            .as_ref()
            .map(|values| values[i])
            .unwrap_or(self.material.saturation_magnetisation)
    }

    pub fn a_at(&self, i: usize) -> f64 {
        self.a_field
            .as_ref()
            .map(|values| values[i])
            .unwrap_or(self.material.exchange_stiffness)
    }

    pub fn alpha_at(&self, i: usize) -> f64 {
        self.alpha_field
            .as_ref()
            .map(|values| values[i])
            .unwrap_or(self.material.damping)
    }

    #[inline]
    pub fn has_uniaxial_anisotropy(&self) -> bool {
        self.terms.uniaxial_anisotropy.is_some()
            || self.ku1_field.is_some()
            || self.ku2_field.is_some()
    }

    #[inline]
    pub fn has_spatial_uniaxial_anisotropy(&self) -> bool {
        self.ku1_field.is_some()
            || self.ku2_field.is_some()
            || self.anisotropy_axis_field.is_some()
    }

    #[inline]
    pub fn ku1_at(&self, i: usize) -> f64 {
        self.ku1_field.as_ref().map_or_else(
            || {
                self.terms
                    .uniaxial_anisotropy
                    .as_ref()
                    .map_or(0.0, |uni| uni.ku1)
            },
            |values| values[i],
        )
    }

    #[inline]
    pub fn ku2_at(&self, i: usize) -> f64 {
        self.ku2_field.as_ref().map_or_else(
            || {
                self.terms
                    .uniaxial_anisotropy
                    .as_ref()
                    .map_or(0.0, |uni| uni.ku2)
            },
            |values| values[i],
        )
    }

    #[inline]
    pub fn anisotropy_axis_at(&self, i: usize) -> Vector3 {
        if let Some(axes) = self.anisotropy_axis_field.as_ref() {
            axes[i]
        } else if let Some(ref uni) = self.terms.uniaxial_anisotropy {
            let n = crate::vector::norm(uni.axis).max(1e-30);
            crate::vector::scale(uni.axis, 1.0 / n)
        } else {
            [0.0, 0.0, 1.0]
        }
    }

    pub fn set_demag_boundary(&mut self, boundary: FdmDemagBoundary) {
        self.demag_boundary = boundary;
    }

    /// Return a digest of the authoritative FDM state and accepted thermal
    /// interval. The digest is intended for checkpoint/fault-injection tests;
    /// it includes integrator memory, not only magnetization and time.
    pub fn transactional_state_digest(&self, state: &ExchangeLlgState) -> Result<String> {
        self.ensure_state_matches_grid(state)?;
        let mut hasher = sha2::Sha256::new();
        hasher.update(b"fullmag.fdm.transactional-state.v1\0");
        hasher.update(state.transactional_state_digest().as_bytes());
        hasher.update(self.thermal_seed.to_le_bytes());
        hasher.update(self.thermal_step().to_le_bytes());
        hasher.update(self.thermal_dt.to_bits().to_le_bytes());
        Ok(format!("sha256:{:x}", hasher.finalize()))
    }
}

fn zero_vectors(len: usize) -> Vec<Vector3> {
    vec![[0.0; 3]; len]
}

impl Clone for ExchangeLlgProblem {
    fn clone(&self) -> Self {
        Self {
            grid: self.grid,
            cell_size: self.cell_size,
            material: self.material,
            dynamics: self.dynamics.clone(),
            terms: self.terms.clone(),
            active_mask: self.active_mask.clone(),
            frozen_spins: self.frozen_spins.clone(),
            boundary_policy: self.boundary_policy,
            demag_boundary: self.demag_boundary,
            demag_image_counts: self.demag_image_counts,
            resolved_periodic_workspace: self.resolved_periodic_workspace,
            temperature: self.temperature,
            thermal_dt: self.thermal_dt,
            thermal_seed: self.thermal_seed,
            thermal_step_counter: AtomicU64::new(self.thermal_step_counter.load(Ordering::Relaxed)),
            thermal_dt_override_bits: AtomicU64::new(0),
            ms_field: self.ms_field.clone(),
            a_field: self.a_field.clone(),
            alpha_field: self.alpha_field.clone(),
            ku1_field: self.ku1_field.clone(),
            ku2_field: self.ku2_field.clone(),
            anisotropy_axis_field: self.anisotropy_axis_field.clone(),
            dmi_interface_normal: self.dmi_interface_normal,
            dmi_vector_field: self.dmi_vector_field.clone(),
            dmi_cut_cell: self.dmi_cut_cell.clone(),
            exchange_faces: self.exchange_faces.clone(),
            regional_field_drives: self.regional_field_drives.clone(),
            next_mechanical_event_s: self.next_mechanical_event_s,
            slonczewski_time_expression: self.slonczewski_time_expression.clone(),
            static_external_field: self.static_external_field.clone(),
            allow_zero_ms: self.allow_zero_ms,
            vdw_exchange: self.vdw_exchange.clone(),
            llb: self.llb.clone(),
        }
    }
}

impl PartialEq for ExchangeLlgProblem {
    fn eq(&self, other: &Self) -> bool {
        self.grid == other.grid
            && self.cell_size == other.cell_size
            && self.material == other.material
            && self.dynamics == other.dynamics
            && self.terms == other.terms
            && self.active_mask == other.active_mask
            && self.frozen_spins == other.frozen_spins
            && self.boundary_policy == other.boundary_policy
            && self.demag_boundary == other.demag_boundary
            && self.temperature == other.temperature
            && self.thermal_dt == other.thermal_dt
            && self.thermal_seed == other.thermal_seed
            && self.ms_field == other.ms_field
            && self.a_field == other.a_field
            && self.alpha_field == other.alpha_field
            && self.ku1_field == other.ku1_field
            && self.ku2_field == other.ku2_field
            && self.anisotropy_axis_field == other.anisotropy_axis_field
            && self.exchange_faces == other.exchange_faces
            && self.regional_field_drives == other.regional_field_drives
            && self.static_external_field == other.static_external_field
            && self.allow_zero_ms == other.allow_zero_ms
            && self.vdw_exchange == other.vdw_exchange
            && self.llb == other.llb
    }
}

#[cfg(test)]
mod single_layer_workspace_tests {
    use super::*;
    use crate::{TimeIntegrator, VectorFieldSoA};

    fn make_problem(shape: [usize; 3], active_mask: Option<Vec<bool>>) -> ExchangeLlgProblem {
        let grid = GridShape::new(shape[0], shape[1], shape[2]).expect("valid grid");
        let cell_count = grid.cell_count();
        let terms = EffectiveFieldTerms {
            exchange: false,
            demag: true,
            ..Default::default()
        };
        let problem = ExchangeLlgProblem::with_terms_and_mask(
            grid,
            CellSize::new(1.3e-9, 2.1e-9, 5.7e-9).expect("valid cell size"),
            MaterialParameters::new(8.0e5, 1.3e-11, 0.2).expect("valid material"),
            LlgConfig::new(2.211e5, TimeIntegrator::Heun).expect("valid LLG config"),
            terms,
            active_mask,
        )
        .expect("valid problem");
        let ms_field = (0..cell_count)
            .map(|index| {
                if !problem.is_active(index) {
                    0.0
                } else {
                    6.8e5 + (index % 5) as f64 * 4.1e4
                }
            })
            .collect();
        problem
            .with_spatial_fields(Some(ms_field), None, None)
            .expect("valid heterogeneous Ms field")
    }

    fn magnetization(cell_count: usize) -> Vec<Vector3> {
        (0..cell_count)
            .map(|index| {
                let i = index as f64;
                [0.31 + 0.07 * i, -0.42 + 0.03 * i, 0.84 - 0.02 * i]
            })
            .collect()
    }

    fn assert_close(actual: f64, expected: f64, absolute_floor: f64, label: &str) {
        let tolerance = 1.0e-12 * actual.abs().max(expected.abs()) + absolute_floor;
        assert!(
            (actual - expected).abs() <= tolerance,
            "{label} differs: actual={actual:e}, expected={expected:e}, tolerance={tolerance:e}"
        );
    }

    fn assert_fields_close(actual: &[Vector3], expected: &[Vector3]) {
        assert_eq!(actual.len(), expected.len());
        for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            for component in 0..3 {
                assert_close(
                    actual[component],
                    expected[component],
                    1.0e-8,
                    &format!("field[{index}][{component}]"),
                );
            }
        }
    }

    #[test]
    fn open_single_layer_workspace_matches_legacy_aos_and_soa_oracle() {
        for (shape, mask) in [
            ([1, 1, 1], Some(vec![true])),
            ([3, 2, 1], Some(vec![true, true, false, true, true, true])),
        ] {
            let problem = make_problem(shape, mask);
            let state = magnetization(problem.grid.cell_count());
            let state_soa = VectorFieldSoA::from_aos(&state);

            let mut optimized_aos_ws = problem.create_workspace();
            let mut legacy_aos_ws = FftWorkspace::new(
                shape[0],
                shape[1],
                shape[2],
                problem.cell_size.dx,
                problem.cell_size.dy,
                problem.cell_size.dz,
            );
            assert_eq!(optimized_aos_ws.pz, 1);
            assert_eq!(legacy_aos_ws.pz, 2);

            let optimized_aos_energy =
                problem.total_energy_from_vectors_ws(&state, &mut optimized_aos_ws);
            let legacy_aos_energy =
                problem.total_energy_from_vectors_ws(&state, &mut legacy_aos_ws);
            assert_close(
                optimized_aos_energy,
                legacy_aos_energy,
                1.0e-30,
                "AoS demag energy",
            );
            let optimized_aos_field =
                problem.effective_field_from_vectors_ws(&state, &mut optimized_aos_ws);
            let legacy_aos_field =
                problem.effective_field_from_vectors_ws(&state, &mut legacy_aos_ws);
            assert_fields_close(&optimized_aos_field, &legacy_aos_field);

            let mut optimized_soa_ws = problem.create_workspace();
            let mut legacy_soa_ws = FftWorkspace::new(
                shape[0],
                shape[1],
                shape[2],
                problem.cell_size.dx,
                problem.cell_size.dy,
                problem.cell_size.dz,
            );
            let mut optimized_scratch = VectorFieldSoA::zeros(state.len());
            let mut legacy_scratch = VectorFieldSoA::zeros(state.len());
            let optimized_soa_energy = problem.total_energy_from_soa_ws(
                &state_soa,
                &mut optimized_soa_ws,
                &mut optimized_scratch,
            );
            let legacy_soa_energy = problem.total_energy_from_soa_ws(
                &state_soa,
                &mut legacy_soa_ws,
                &mut legacy_scratch,
            );
            assert_close(
                optimized_soa_energy,
                legacy_soa_energy,
                1.0e-30,
                "SoA demag energy",
            );
            let mut optimized_soa_field = VectorFieldSoA::zeros(state.len());
            let mut legacy_soa_field = VectorFieldSoA::zeros(state.len());
            problem.effective_field_into_soa_ws(
                &state_soa,
                &mut optimized_soa_ws,
                &mut optimized_soa_field,
            );
            problem.effective_field_into_soa_ws(
                &state_soa,
                &mut legacy_soa_ws,
                &mut legacy_soa_field,
            );
            assert_fields_close(
                &optimized_soa_field.gather_to_aos(),
                &legacy_soa_field.gather_to_aos(),
            );
        }
    }

    #[test]
    fn workspace_shape_respects_fdm_boundary_and_demag_modes() {
        let three_dimensional = make_problem([3, 2, 2], None);
        assert_eq!(three_dimensional.create_workspace().pz, 4);

        let mut periodic_x = make_problem([3, 2, 1], None);
        periodic_x.boundary_policy.x = crate::AxisBoundary::Periodic;
        periodic_x.demag_boundary = FdmDemagBoundary::PeriodicTruncatedImages {
            image_counts: [1, 0, 0],
        };
        let periodic_workspace = periodic_x.create_workspace();
        assert_eq!(
            [
                periodic_workspace.px,
                periodic_workspace.py,
                periodic_workspace.pz
            ],
            [3, 4, 1]
        );

        let mut periodic_xy = periodic_x;
        periodic_xy.boundary_policy.y = crate::AxisBoundary::Periodic;
        periodic_xy.demag_boundary = FdmDemagBoundary::PeriodicTruncatedImages {
            image_counts: [1, 1, 0],
        };
        let periodic_workspace = periodic_xy.create_workspace();
        assert_eq!(
            [
                periodic_workspace.px,
                periodic_workspace.py,
                periodic_workspace.pz
            ],
            [3, 2, 2]
        );

        let mut periodic_stencil_open_demag = make_problem([3, 2, 1], None);
        periodic_stencil_open_demag.boundary_policy.x = crate::AxisBoundary::Periodic;
        assert_eq!(periodic_stencil_open_demag.create_workspace().pz, 2);

        let mut non_open_demag = make_problem([3, 2, 1], None);
        non_open_demag.demag_boundary = FdmDemagBoundary::PeriodicTruncatedImages {
            image_counts: [1, 1, 1],
        };
        assert_eq!(non_open_demag.create_workspace().pz, 2);

        let default_workspace = FftWorkspace::new(3, 2, 1, 1.3e-9, 2.1e-9, 5.7e-9);
        assert_eq!(default_workspace.pz, 2);
        let default_spectra = crate::compute_newell_kernel_spectra(3, 2, 1, 1.3e-9, 2.1e-9, 5.7e-9);
        assert_eq!(default_spectra.pz, 2);
        let thin_film_spectra =
            crate::compute_newell_kernel_spectra_thin_film_2d(3, 2, 1.3e-9, 2.1e-9, 5.7e-9);
        assert_eq!(thin_film_spectra.pz, 1);
        assert_eq!(
            thin_film_spectra.n_xx.len(),
            2 * thin_film_spectra.px * thin_film_spectra.py
        );
    }
}
