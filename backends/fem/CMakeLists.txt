# ── FEM Backend ──
# Builds libfullmag_fem as a shared library.
# Current stage: canonical native FEM backend with CPU/MFEM production
# relaxation and gated CUDA runtime sources behind FULLMAG_ENABLE_CUDA.

option(FULLMAG_ENABLE_FEM_GPU "Build FEM GPU backend sources" ON)
option(FULLMAG_USE_MFEM_STACK "Build FEM backend against MFEM/libCEED/hypre" OFF)
option(FULLMAG_FEM_WITH_SLEPC "Build FEM frequency-domain dependency slice against PETSc/SLEPc" ON)
option(FULLMAG_ENABLE_NVTX "Enable phase-level FEM GPU NVTX ranges" OFF)
option(FULLMAG_FEM_REQUIRE_GPU "Fail configuration unless FEM GPU can be built" OFF)
option(FULLMAG_ENABLE_CUPTI_ACTIVITY_TRACE
    "Build optional CUPTI Activity API 28 tracing from an explicitly pinned profiler" ON)
include("${CMAKE_SOURCE_DIR}/cmake/RequireFemGpu.cmake")
fullmag_require_fem_gpu_configuration()

if(FULLMAG_ENABLE_CUDA AND FULLMAG_ENABLE_FEM_GPU AND NOT CMAKE_CUDA_ARCHITECTURES)
    message(FATAL_ERROR
        "FEM CUDA builds require a non-empty CMAKE_CUDA_ARCHITECTURES. "
        "Repo-managed recipes default it to 'native'; set "
        "FULLMAG_CUDA_ARCHITECTURES for a portable build matrix.")
endif()

option(FULLMAG_OET0_TSAN "Instrument the OE-T0 serial contract with ThreadSanitizer" OFF)

list(APPEND CMAKE_MODULE_PATH "${CMAKE_CURRENT_SOURCE_DIR}/cmake")
include(FullmagCudaDriverLibrary)

set(FEM_PUBLIC_HEADERS
    ${CMAKE_SOURCE_DIR}/include/fullmag_fem.h
    ${CMAKE_SOURCE_DIR}/include/fullmag_cuda_wait_mode.h
    ${CMAKE_SOURCE_DIR}/include/fullmag_fem_cuda_trace.h
    ${CMAKE_SOURCE_DIR}/include/fullmag_fem_mtj_interfaces.h
    ${CMAKE_SOURCE_DIR}/include/fullmag_fem_mtj_transport.h
    ${CMAKE_SOURCE_DIR}/include/fullmag_fem_mtj_eigen.h
    ${CMAKE_SOURCE_DIR}/include/fullmag_fem_nonlinear_orbit.h
    ${CMAKE_SOURCE_DIR}/include/fullmag_fem_nonlinear_gpu.h
    ${CMAKE_SOURCE_DIR}/include/fullmag_fem_driven_orbit.h
    ${CMAKE_SOURCE_DIR}/include/fullmag_fem_autonomous_orbit.h
    ${CMAKE_SOURCE_DIR}/include/fullmag_fem_floquet_hill.h
)

set(FEM_SOURCES
    gpu/cuda/runtime/cuda_activity_trace.cpp
    core/petsc_slepc_runtime.cpp
    core/fem_field_buffers.cpp
    core/fem_context_builder.cpp
    core/demag_linear_solve_validation.cpp
    core/demag_solver_policy.cpp
    core/fem_element_quadrature_material.cpp
    core/fem_elastic_material_bond.cpp
    core/fem_mechanical_mesh.cpp
    core/fem_mechanical_solver_policy.cpp
    core/fem_material_fields.cpp
    core/fem_material_runtime.cpp
    core/fem_mesh.cpp
    core/fem_quadratic_geometry.cpp
    core/fem_plan_fields.cpp
    core/fem_state.cpp
    cpu/mfem/transport/steady_transport_c_api.cpp
    cpu/mfem/transport/tunnel_barrier_robin_c_api.cpp
    cpu/mfem/transport/tunnel_barrier_robin.cpp
    cpu/mfem/transport/tier2_spin_transport_c_api.cpp
    cpu/mfem/transport/tier2_spin_transport.cpp
    cpu/mfem/transport/mtj_circuit_bridge.cpp
    ${FULLMAG_BACKENDS_ROOT}/fdm/core/circuit_network.cpp
    cpu/mfem/workflows/antenna_field_solve/frozen_surface_rt0.cpp
    cpu/mfem/workflows/antenna_field_solve/frozen_direct_rt0.cpp
    gpu/cuda/exchange/exchange_plan.cpp
    gpu/cuda/exchange/exchange_operator.cpp
    gpu/cuda/exchange/exchange_upload.cpp
    gpu/cuda/fields/field_buffer_memory.cpp
    gpu/cuda/fields/field_buffer_upload.cpp
    gpu/cuda/demag_poisson/hypre_stream_interop.cpp
    gpu/cuda/integrators/rk/rk_fsal_policy.cpp
    gpu/cuda/integrators/rk/rk_attempt_control_memory.cpp
    gpu/cuda/integrators/rk/rk_plan.cpp
    gpu/cuda/integrators/rk/adaptive_error_policy.cpp
    gpu/cuda/integrators/rk/rk_snapshot.cpp
    gpu/cuda/integrators/rk/rk_step_stats.cpp
    gpu/cuda/integrators/rk/rk_step_stats_publication.cpp
    gpu/cuda/integrators/rk/rk_workspace_memory.cpp
    gpu/cuda/interactions/dmi/dmi_csr_operator.cpp
    gpu/cuda/interactions/local_interaction_workspace_memory.cpp
    gpu/cuda/interactions/magnetoelastic/magnetoelastic_memory.cpp
    gpu/cuda/interactions/magnetoelastic/magnetoelastic_upload.cpp
    gpu/cuda/mesh/mesh_geometry_upload.cpp
    gpu/cuda/reductions/object_average.cpp
    gpu/cuda/reductions/reduction_workspace_memory.cpp
    gpu/cuda/relaxation/direct_energy_increment.cpp
    gpu/cuda/relaxation/nonlinear_cg.cpp
    gpu/cuda/relaxation/pgbb.cpp
    gpu/cuda/relaxation/bb_exchange_mass.cpp
    gpu/cuda/relaxation/gpu_relaxation_preconditioner.cpp
    gpu/cuda/relaxation/relaxation_memory.cpp
    gpu/cuda/state/device_memory.cpp
    gpu/cuda/state/gpu_state.cpp
    gpu/cuda/state/magnetization_memory.cpp
    gpu/cuda/state/magnetization_transfer.cpp
    gpu/cuda/state/runtime_coefficients_memory.cpp
    gpu/cuda/state/runtime_coefficients_upload.cpp
    gpu/cuda/transfer/component_transfer.cpp
    gpu/cuda/transfer/snapshot_pool.cpp
    gpu/cuda/transfer/transfer_audit.cpp
    cpu/mfem/interactions/anisotropy.cpp
    cpu/mfem/interactions/anisotropy_cubic.cpp
    cpu/mfem/interactions/anisotropy_uniaxial.cpp
    cpu/mfem/interactions/demag.cpp
    cpu/mfem/interactions/demag_fem_bem.cpp
    cpu/mfem/interactions/demag_fem_bem_boundary_values.cpp
    cpu/mfem/interactions/demag_fem_bem_energy.cpp
    cpu/mfem/interactions/demag_fem_bem_linear_solve.cpp
    cpu/mfem/interactions/demag_fem_bem_operator.cpp
    cpu/mfem/interactions/demag_fem_bem_potential.cpp
    cpu/mfem/interactions/demag_fem_bem_rhs.cpp
    cpu/mfem/interactions/demag_fem_bem_solve.cpp
    cpu/mfem/interactions/demag_fem_bem_surface.cpp
    cpu/mfem/interactions/demag_fem_bem_telemetry.cpp
    cpu/mfem/interactions/demag_fem_bem_workspace.cpp
    cpu/mfem/interactions/demag_poisson.cpp
    cpu/mfem/interactions/demag_poisson_boundary.cpp
    cpu/mfem/interactions/demag_poisson_cache.cpp
    cpu/mfem/interactions/demag_poisson_dependency.cpp
    cpu/mfem/interactions/demag_poisson_energy.cpp
    cpu/mfem/interactions/demag_poisson_error_bound.cpp
    cpu/mfem/interactions/demag_poisson_field.cpp
    cpu/mfem/interactions/demag_poisson_hypre.cpp
    cpu/mfem/interactions/demag_poisson_lifecycle.cpp
    cpu/mfem/interactions/demag_poisson_rf_blocks.cpp
    cpu/mfem/interactions/demag_poisson_periodic.cpp
    cpu/mfem/interactions/demag_poisson_tie.cpp
    cpu/mfem/interactions/demag_poisson_ready.cpp
    cpu/mfem/interactions/demag_poisson_recovery.cpp
    cpu/mfem/interactions/demag_poisson_rhs.cpp
    cpu/mfem/interactions/demag_poisson_solve.cpp
    cpu/mfem/interactions/demag_poisson_telemetry.cpp
    cpu/mfem/interactions/dmi.cpp
    cpu/mfem/interactions/dmi_bulk.cpp
    cpu/mfem/interactions/dmi_interfacial.cpp
    cpu/mfem/interactions/dmi_workspace.cpp
    cpu/mfem/interactions/effective_field.cpp
    cpu/mfem/interactions/exchange.cpp
    cpu/mfem/interactions/exchange_energy_difference.cpp
    cpu/mfem/interactions/exchange_fallback.cpp
    cpu/mfem/interactions/exchange_field.cpp
    cpu/mfem/interactions/exchange_legacy_gpu_upload.cpp
    cpu/mfem/interactions/exchange_mass_projection.cpp
    cpu/mfem/interactions/exchange_operator.cpp
    cpu/mfem/interactions/exchange_runtime.cpp
    cpu/mfem/interactions/frozen_spins.cpp
    cpu/mfem/interactions/interlayer_exchange.cpp
    cpu/mfem/interactions/interface_stt.cpp
    cpu/mfem/interactions/exchange_bias.cpp
    cpu/mfem/interactions/interfacial_anisotropy.cpp
    cpu/mfem/interactions/mtj_interfaces_c_api.cpp
    cpu/mfem/interactions/magnetoelastic.cpp
    cpu/mfem/interactions/magnetoelastic_field.cpp
    cpu/mfem/interactions/magnetoelastic_prescribed_strain.cpp
    cpu/mfem/mechanics/absorbers_drives_fdt.cpp
    cpu/mfem/mechanics/elastic_operators.cpp
    cpu/mfem/mechanics/piezo_operators.cpp
    cpu/mfem/mechanics/generalized_alpha_stepper.cpp
    cpu/mfem/mechanics/hypre_elastic_amg_solver.cpp
    cpu/mfem/mechanics/mechanics_runtime.cpp
    cpu/mfem/mechanics/mkl_pardiso_solver.cpp
    cpu/mfem/mechanics/mumps_elastic_solver.cpp
    cpu/mfem/mechanics/quasistatic_mechanics.cpp
    cpu/mfem/interactions/oersted.cpp
    cpu/mfem/interactions/transport_stage.cpp
    cpu/mfem/interactions/oersted_cylinder.cpp
    cpu/mfem/interactions/oersted_explicit.cpp
    cpu/mfem/interactions/stt.cpp
    cpu/mfem/interactions/stt_slonczewski.cpp
    cpu/mfem/interactions/stt_zhang_li.cpp
    cpu/mfem/interactions/sot.cpp
    cpu/mfem/interactions/thermal_brown.cpp
    cpu/mfem/interactions/thermal_brown_field.cpp
    cpu/mfem/interactions/thermal_brown_sampler.cpp
    cpu/mfem/interactions/thermal_brown_sigma.cpp
    cpu/mfem/interactions/zeeman.cpp
    cpu/mfem/interactions/zeeman_time_dependence.cpp
    cpu/mfem/interactions/zeeman_regional_field.cpp
    cpu/mfem/interactions/zeeman_energy.cpp
    cpu/mfem/interactions/zeeman_field.cpp
    cpu/mfem/interactions/zeeman_uniform_field.cpp
    cpu/mfem/integrators/adaptive_dt.cpp
    cpu/mfem/integrators/heun.cpp
    cpu/mfem/integrators/llb_integrator.cpp
    cpu/mfem/integrators/llg_rhs.cpp
    cpu/mfem/integrators/rk_explicit.cpp
    cpu/mfem/integrators/rk_explicit_step.cpp
    cpu/mfem/integrators/rk_step_failure_injection.cpp
    cpu/mfem/integrators/rk_step_transaction.cpp
    cpu/mfem/integrators/rk_stage_rhs.cpp
    cpu/mfem/integrators/rk4.cpp
    cpu/mfem/integrators/rk23.cpp
    cpu/mfem/integrators/rk45.cpp
    cpu/mfem/relaxation/direct_energy_increment.cpp
    cpu/mfem/relaxation/nonlinear_cg.cpp
    cpu/mfem/relaxation/projected_gradient_bb.cpp
    cpu/mfem/relaxation/relaxation_math.cpp
    cpu/mfem/relaxation/relaxation_step.cpp
    cpu/mfem/relaxation/tangent_plane_implicit.cpp
    cpu/mfem/runtime/aos_field.cpp
    cpu/mfem/runtime/availability.cpp
    cpu/mfem/runtime/backend_lifecycle.cpp
    cpu/mfem/runtime/backend_step.cpp
    cpu/mfem/runtime/cpu_threads.cpp
    cpu/mfem/runtime/element_parallel_policy.cpp
    cpu/mfem/runtime/hypre_host_policy.cpp
    cpu/mfem/runtime/eigen_dense.cpp
    cpu/mfem/runtime/field_refresh.cpp
    cpu/mfem/runtime/hysteresis_supervisor.cpp
    gpu/cuda/runtime/gpu_state_runtime.cpp
    gpu/cuda/runtime/execution_receipt.cpp
    gpu/cuda/runtime/performance_counters.cpp
    cpu/mfem/runtime/interrupt.cpp
    cpu/mfem/runtime/indexed_geometry.cpp
    cpu/mfem/runtime/mfem_context.cpp
    cpu/mfem/runtime/mfem_device.cpp
    cpu/mfem/runtime/runtime_build_info.cpp
    cpu/mfem/runtime/mfem_mesh_builder.cpp
    cpu/mfem/runtime/snapshot.cpp
    cpu/mfem/runtime/stage_completion.cpp
    cpu/mfem/runtime/state_io.cpp
    cpu/mfem/runtime/step_metrics.cpp
    cpu/frequency_domain/dense_poisson_airbox_eigen_oracle.cpp
    cpu/frequency_domain/floquet_bloch_scalar.cpp
    cpu/frequency_domain/floquet_airbox_operator.cpp
    cpu/frequency_domain/floquet_dynamic_demag_k.cpp
    cpu/frequency_domain/floquet_waveguide_demag_k.cpp
    cpu/frequency_domain/floquet_waveguide_cross_section.cpp
    cpu/frequency_domain/modal/floquet_modal_solver.cpp
    cpu/frequency_domain/modal/bdmm_continuation.cpp
    cpu/frequency_domain/operators/floquet_magnetic_operator.cpp
    cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp
    cpu/frequency_domain/operators/bernstein_exchange_rows.cpp
    cpu/frequency_domain/operators/bernstein_tangent_transfer.cpp
    cpu/frequency_domain/poisson_airbox_modal_eigen.cpp
    cpu/frequency_domain/poisson_airbox_schur_matshell.cpp
    cpu/frequency_domain/dense_driven_response.cpp
    cpu/frequency_domain/modal_response.cpp
    cpu/frequency_domain/engines/field_split/full_coupled_field_split_engine.cpp
    cpu/frequency_domain/engines/sparse_direct/assemble_real_split_csr.cpp
    src/frequency_domain/real_frequency_rotated_pencil.cpp
    cpu/frequency_domain/engines/sparse_direct/cpu_sparse_direct_engine.cpp
    cpu/frequency_domain/contour_interval_solver.cpp
    cpu/frequency_domain/contour_quadrature.cpp
    cpu/frequency_domain/mfem_driven_response_validation.cpp
    cpu/frequency_domain/mfem_dmi_operator.cpp
    cpu/frequency_domain/mfem_modal_operator_payload.cpp
    cpu/frequency_domain/production_cpu_modal_eigen.cpp
    cpu/frequency_domain/production_cpu_driven_response.cpp
    cpu/frequency_domain/bernstein_two_level.cpp
    cpu/frequency_domain/bernstein_poisson.cpp
    cpu/frequency_domain/operators/bernstein_mixed_cycle.cpp
    cpu/frequency_domain/operators/bernstein_poisson_ras.cpp
    cpu/frequency_domain/operators/bernstein_poisson_fp32.cpp
    cpu/lagrange_p2/abi.cpp
    cpu/lagrange_p2/operators.cpp
    cpu/lagrange_p2/lagrange_p2.cpp
    cpu/frequency_domain/slepc_modal_eigen.cpp
    cpu/frequency_domain/spectral_transform.cpp
    src/frequency_domain/conservative_orbit_abi.cpp
    src/frequency_domain/driven_orbit_abi.cpp
    src/frequency_domain/autonomous_orbit_abi.cpp
    src/frequency_domain/waveguide_orbit_abi.cpp
    src/frequency_domain/floquet_hill_abi.cpp
    gpu/cuda/demag_poisson/cudss_direct_solver.cpp
    gpu/cuda/demag_poisson/hypre_device_solver.cpp
    gpu/cuda/demag_poisson/hypre_pcg_graph_solver.cpp
    gpu/cuda/demag_poisson/hypre_residual_certification.cpp
    gpu/cuda/demag_poisson/hypre_validation_policy.cpp
    gpu/cuda/runtime/hypre_device_policy.cpp
    gpu/cuda/demag_poisson/operators.cpp
    gpu/cuda/demag_poisson/mixed_operator_assembly_csr.cpp
    gpu/cuda/demag_poisson/mixed_operator_assembly_maps.cpp
    gpu/cuda/demag_poisson/poisson.cpp
    gpu/cuda/demag_poisson/stage_compute.cpp
    gpu/cuda/demag_fem_bem/fem_bem.cpp
    cpu/frequency_domain/mfem_exchange_operator.cpp
    cpu/frequency_domain/mfem_linearized_operator.cpp
    cpu/frequency_domain/mfem_operator_context.cpp
    cpu/frequency_domain/mfem_tangent_space.cpp
    cpu/frequency_domain/mfem_zeeman_operator.cpp
    cpu/frequency_domain/mode_deduplication.cpp
    cpu/frequency_domain/mode_filter.cpp
    cpu/frequency_domain/window_partition.cpp
    src/frequency_domain/anisotropy_operator.cpp
    src/frequency_domain/canonical_digest.cpp
    src/frequency_domain/dense_full_coupled_oracle.cpp
    src/frequency_domain/driven_response_solver.cpp
    gpu/frequency_domain/driven_response_cudss.cpp
    cpu/mfem/interactions/demag_poisson_sparse_export.cpp
    src/frequency_domain/equilibrium_state.cpp
    src/frequency_domain/excitation.cpp
    src/frequency_domain/frequency_domain_contract.cpp
    src/frequency_domain/linearization_state.cpp
    src/frequency_domain/linearized_dynamic_pencil.cpp
    src/frequency_domain/mesh_symmetry_certificate.cpp
    src/frequency_domain/mode_kinematics.cpp
    src/frequency_domain/modal_eigen_solver.cpp
    src/frequency_domain/operator_contract.cpp
    src/frequency_domain/operator_terms.cpp
    src/frequency_domain/solver_progress.cpp
    src/frequency_domain/tangent_frame.cpp
    src/frequency_domain/zeeman_operator.cpp
    src/api.cpp
    src/context.cpp
    src/dmi_weak_residual.cpp
    src/error.cpp
    src/mesh_space_preparation.cpp
)

if(FULLMAG_USE_MFEM_STACK)
    if(WIN32 AND FULLMAG_FEM_WITH_SLEPC)
        include("${CMAKE_SOURCE_DIR}/cmake/FindFullmagWindowsModal.cmake")
        # Pin MPI before MFEM so MFEMConfig.cmake's find_dependency(MPI)
        # cannot silently replace the selected Windows provider.
        fullmag_find_windows_modal()
    endif()
    include("${CMAKE_SOURCE_DIR}/cmake/FindFullmagMfem.cmake")
    fullmag_find_mfem()
    find_package(Threads REQUIRED)
    if(MFEM_USE_OPENMP)
        find_package(OpenMP REQUIRED COMPONENTS CXX)
    endif()
    if(FULLMAG_FEM_WITH_SLEPC)
        if(WIN32)
            fullmag_validate_windows_modal()
        else()
            find_package(PETSc REQUIRED)
            find_package(SLEPc REQUIRED)
        endif()
    endif()

    list(APPEND FEM_SOURCES
        src/mfem_bridge.cpp
        cpu/frequency_domain/magnon_polaron/magnon_polaron_branch_tracking.cpp
        cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp
        cpu/frequency_domain/magnon_polaron/magnon_polaron_lowest.cpp
        cpu/frequency_domain/dispersive_nep/dispersive_nep.cpp
        cpu/mfem/common/sparse_linear_solver.cpp
        cpu/mfem/transport/steady_transport.cpp
        cpu/mfem/transport/affine_rt0_element.cpp
        cpu/mfem/workflows/antenna_field_solve/charge_trace_workspace.cpp
        cpu/mfem/workflows/antenna_field_solve/charge_current_response.cpp
        cpu/mfem/workflows/antenna_field_solve/charge_control_nullspace_rank.cpp
        cpu/mfem/workflows/antenna_field_solve/charge_terminal_current_constraints.cpp
        cpu/mfem/workflows/antenna_field_solve/accepted_terminal_charge_source.cpp
        cpu/mfem/workflows/antenna_field_solve/accepted_surface_rt0.cpp
        cpu/mfem/workflows/antenna_field_solve/surface_rt0_io.cpp
          cpu/mfem/workflows/antenna_field_solve/accepted_external_lead_source.cpp
        cpu/mfem/interactions/oersted/direct_tetra_quadrature.cpp
        cpu/mfem/interactions/oersted/surface_rt0.cpp
        cpu/mfem/interactions/oersted/vector_potential.cpp
    )
    if(FULLMAG_FEM_WITH_SLEPC)
        list(APPEND FEM_SOURCES
            cpu/frequency_domain/magnon_polaron/magnon_polaron_slepc.cpp
        )
    endif()

    # S11: CUDA fused kernels (LLG RHS, normalize, accumulate)
    if(FULLMAG_ENABLE_CUDA)
        enable_language(CUDA)
        find_package(CUDAToolkit REQUIRED)
        list(APPEND FEM_SOURCES
            gpu/cuda/constraints/frozen_spins.cu
            gpu/cuda/exchange/exchange_kernels.cu
            gpu/cuda/exchange/mapped_exchange.cpp
            gpu/cuda/fields/vector_field_kernels.cu
            gpu/cuda/frequency_domain/driven_response_gpu.cu
            gpu/cuda/frequency_domain/modal_krylov.cu
            gpu/cuda/integrators/llg/llg_rhs_kernels.cu
            gpu/cuda/integrators/rk/adaptive_error_kernels.cu
            gpu/cuda/integrators/rk/heun_stage_sequence.cu
            gpu/cuda/integrators/rk/rk_adaptive_decision_readback.cu
            gpu/cuda/integrators/rk/rk_adaptive_runtime.cu
            gpu/cuda/integrators/rk/rk_anisotropy_field.cu
            gpu/cuda/integrators/rk/rk_anisotropy_energy_reductions.cu
            gpu/cuda/integrators/rk/rk_attempt_loop.cu
            gpu/cuda/integrators/rk/rk_attempt_setup.cu
            gpu/cuda/integrators/rk/rk_attempt_control_kernels.cu
            gpu/cuda/integrators/rk/rk_bs23_accept_kernel.cu
            gpu/cuda/integrators/rk/rk_component_copy.cu
            gpu/cuda/integrators/rk/rk_demag_energy_reductions.cu
            gpu/cuda/integrators/rk/rk_demag_dispatch.cu
            gpu/cuda/integrators/rk/rk_direct_torques.cu
            gpu/cuda/integrators/rk/rk_dmi_fields.cu
            gpu/cuda/integrators/rk/rk_dmi_energy_reductions.cu
            gpu/cuda/integrators/rk/rk_dp54_accept_kernel.cu
            gpu/cuda/integrators/rk/rk_effective_field.cu
            gpu/cuda/integrators/rk/rk_error_norm_runtime.cu
            gpu/cuda/integrators/rk/rk_energy_reductions.cu
            gpu/cuda/integrators/rk/rk_exchange_energy_reductions.cu
            gpu/cuda/integrators/rk/rk_exchange_dispatch.cu
            gpu/cuda/integrators/rk/rk_external_energy_reductions.cu
            gpu/cuda/integrators/rk/rk_field_metric_reductions.cu
            gpu/cuda/integrators/rk/rk_heun_accept_kernel.cu
            gpu/cuda/integrators/rk/rk23_adaptive_k3.cu
            gpu/cuda/integrators/rk/rk23_stage_sequence.cu
            gpu/cuda/integrators/rk/rk4_stage_sequence.cu
            gpu/cuda/integrators/rk/rk45_stage_sequence.cu
            gpu/cuda/integrators/rk/rk_final_refresh.cu
            gpu/cuda/integrators/rk/rk_local_fields.cu
            gpu/cuda/integrators/rk/rk_llb_fp64.cu
            gpu/cuda/integrators/rk/rk_llg_rhs_dispatch.cu
            gpu/cuda/integrators/rk/rk_magnetization_reductions.cu
            gpu/cuda/integrators/rk/rk_magnetoelastic_field.cu
            gpu/cuda/integrators/rk/rk_magnetoelastic_energy_reductions.cu
            gpu/cuda/integrators/rk/rk_observable_reductions.cu
            gpu/cuda/integrators/rk/rk_oersted_field.cu
            gpu/cuda/integrators/rk/rk_rhs_runtime.cu
            gpu/cuda/integrators/rk/rk_rk4_accept_kernel.cu
            gpu/cuda/integrators/rk/rk_snapshot.cu
            gpu/cuda/integrators/rk/rk_slonczewski_torque.cu
            gpu/cuda/integrators/rk/rk_sot_torque.cu
            gpu/cuda/integrators/rk/rk_scalar_readback.cu
            gpu/cuda/integrators/rk/rk_stage_predictor_kernels.cu
            gpu/cuda/integrators/rk/rk_stage_schedule.cu
            gpu/cuda/integrators/rk/rk_step_preflight.cu
            gpu/cuda/integrators/rk/rk_step_transaction_device.cu
            gpu/cuda/integrators/rk/rk_step_stats.cu
            gpu/cuda/integrators/rk/rk_thermal_field.cu
            gpu/cuda/integrators/rk/rk_total_energy_reduction.cu
            gpu/cuda/integrators/rk/rk_zhang_li_torque.cu
            gpu/cuda/interactions/anisotropy/anisotropy_kernels.cu
            gpu/cuda/interactions/dmi/dmi_csr_kernels.cu
            gpu/cuda/interactions/dmi/dmi_kernels.cu
            gpu/cuda/interactions/magnetoelastic/magnetoelastic_kernels.cu
            gpu/cuda/interactions/mtj/interlayer_exchange_kernels.cu
            gpu/cuda/interactions/mtj/exchange_bias_kernels.cu
            gpu/cuda/interactions/mtj/interfacial_anisotropy_kernels.cu
            gpu/cuda/transport/mtj_circuit_gpu_bridge.cu
            gpu/cuda/transport/interface_stt_gpu.cu
            gpu/cuda/transport/tunnel_barrier_robin_gpu.cu
            gpu/cuda/transport/tier2_spin_transport_gpu.cu
            gpu/cuda/interactions/oersted/oersted_kernels.cu
            gpu/cuda/interactions/oersted/direct_tetra_farfield_kernels.cu
            gpu/cuda/interactions/oersted/vector_potential_gpu.cu
            gpu/cuda/interactions/stt/stt_kernels.cu
            gpu/cuda/interactions/sot/sot_kernels.cu
            gpu/cuda/interactions/thermal/thermal_kernels.cu
            gpu/cuda/interactions/zeeman/zeeman_kernels.cu
            gpu/cuda/interactions/zeeman/regional_field_kernels.cu
            gpu/cuda/kernels/supervisor_perturb.cu
            gpu/cuda/demag_poisson/demag_kernels.cu
            gpu/cuda/demag_poisson/demag_predictor.cu
            gpu/cuda/demag_poisson/hypre_pcg_graph_solver.cu
            gpu/cuda/demag_fem_bem/fem_bem_kernels.cu
            gpu/cuda/observables/observable_kernels.cu
            gpu/cuda/relaxation/pgbb_kernels.cu
            gpu/cuda/relaxation/bb_exchange_mass_kernels.cu
            gpu/cuda/reductions/object_average_kernels.cu
            gpu/cuda/reductions/reduction_kernels.cu
            gpu/cuda/transfer/transfer_kernels.cu
            gpu/cuda/integrators/rk/rk_step.cu
            gpu/cuda/mechanics/mechanical_state.cpp
            gpu/cuda/mechanics/cudss_elastic_solver.cpp
            gpu/cuda/mechanics/ceed_elastic_operator.cu
            gpu/cuda/mechanics/hypre_elastic_device_solver.cpp
            gpu/cuda/mechanics/mechanics_kernels.cu
            gpu/cuda/mechanics/rigid_body_projector.cu
        )
        if(FULLMAG_FEM_WITH_SLEPC)
            # The GPU modal lane calls PETSc/SLEPc directly.  Keep it out of
            # demag-only builds, whose contract intentionally disables the
            # PETSc/SLEPc dependency slice.
            list(APPEND FEM_SOURCES gpu/frequency_domain/modal_petsc_slepc.cpp)
        endif()
    endif()
endif()

# CUPTI stays separate from the solver's CUDA toolkit. API 24 can crash when a
# bounded collector refuses a buffer; do not fall back to CUDA::cupti from 12.6.
set(FULLMAG_CUPTI_ROOT "$ENV{FULLMAG_CUPTI_ROOT}" CACHE PATH
    "Private CUPTI API 28 prefix, independent of the CUDA solver toolkit")
set(FULLMAG_FEM_CUPTI_TRACE_SUPPORTED FALSE)
if(UNIX AND NOT APPLE AND FULLMAG_ENABLE_CUPTI_ACTIVITY_TRACE AND
   FULLMAG_ENABLE_CUDA AND FULLMAG_ENABLE_FEM_GPU AND FULLMAG_CUPTI_ROOT)
    # These are derived from the selected prefix, never independent overrides.
    # Clear previous configure results so a root change cannot retain old paths.
    unset(FULLMAG_CUPTI_INCLUDE_DIR CACHE)
    unset(FULLMAG_CUPTI_INCLUDE_DIR)
    unset(FULLMAG_CUPTI_LIBRARY CACHE)
    unset(FULLMAG_CUPTI_LIBRARY)
    find_path(FULLMAG_CUPTI_INCLUDE_DIR cupti_version.h
        PATHS "${FULLMAG_CUPTI_ROOT}/include" NO_DEFAULT_PATH REQUIRED)
    find_library(FULLMAG_CUPTI_LIBRARY cupti
        PATHS "${FULLMAG_CUPTI_ROOT}/lib" "${FULLMAG_CUPTI_ROOT}/lib64"
        NO_DEFAULT_PATH REQUIRED)
    get_filename_component(FULLMAG_CUPTI_LIBRARY_REALPATH "${FULLMAG_CUPTI_LIBRARY}" REALPATH)
    include(CheckCXXSourceCompiles)
    file(SHA256 "${FULLMAG_CUPTI_INCLUDE_DIR}/cupti_version.h" _fullmag_cupti_header_sha)
    set(_fullmag_cupti_api_check "FULLMAG_CUPTI_API_28_${_fullmag_cupti_header_sha}")
    set(_fullmag_saved_required_includes "${CMAKE_REQUIRED_INCLUDES}")
    set(CMAKE_REQUIRED_INCLUDES "${FULLMAG_CUPTI_INCLUDE_DIR}" "${CUDAToolkit_INCLUDE_DIRS}")
    check_cxx_source_compiles(
        "#include <cupti_version.h>\n#include <cupti_activity.h>\n#if !defined(CUPTI_API_VERSION) || CUPTI_API_VERSION != 28\n#error CUPTI Activity API 28 is required\n#endif\nint main() { CUpti_ActivityMemcpy6 a{}; CUpti_ActivitySynchronization2 b{}; CUpti_ActivityCudaEvent2 c{}; return int(a.copyCount + b.cudaEventSyncId + c.deviceTimestamp); }"
        ${_fullmag_cupti_api_check})
    set(CMAKE_REQUIRED_INCLUDES "${_fullmag_saved_required_includes}")
    unset(_fullmag_saved_required_includes)
    if(${_fullmag_cupti_api_check})
        set(FULLMAG_FEM_CUPTI_TRACE_SUPPORTED TRUE)
        find_package(Threads REQUIRED)
    else()
        message(FATAL_ERROR "The configured private CUPTI prefix is not compatible with Activity API 28")
    endif()
endif()

# A managed capsule is identified by content rather than preserved mtimes.
# Legacy managed-capsule builds keep this definition target-wide: changing it
# forces CMake to rebuild native objects without deleting caches, even when a
# later snapshot has older source timestamps. Direct Compose has an explicitly
# fresh source tree, so it scopes the identity definition to the metadata TU.
set(FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256 "" CACHE STRING
    "Managed source snapshot bound to the native FEM build")
if(NOT FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256 STREQUAL "")
    string(LENGTH "${FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256}" snapshot_digest_length)
    if(NOT snapshot_digest_length EQUAL 64 OR
       FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256 MATCHES "[^0-9a-f]")
        message(FATAL_ERROR "FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256 must be lowercase SHA-256")
    endif()
endif()
set(FULLMAG_DIRECT_COMPOSE "0" CACHE STRING
    "Use source-specific FEM provenance for direct Compose builds")
if(NOT FULLMAG_DIRECT_COMPOSE STREQUAL "0" AND
   NOT FULLMAG_DIRECT_COMPOSE STREQUAL "1")
    message(FATAL_ERROR "FULLMAG_DIRECT_COMPOSE must be 0 or 1")
endif()
function(fullmag_configure_runtime_source_snapshot target)
    if(FULLMAG_DIRECT_COMPOSE STREQUAL "1")
        # Keep the include directory stable; only the generated metadata header
        # changes when the direct-Compose source snapshot changes.
        set(generated_include_dir "${CMAKE_CURRENT_BINARY_DIR}/generated")
        file(MAKE_DIRECTORY "${generated_include_dir}")
        configure_file(
            "${CMAKE_CURRENT_SOURCE_DIR}/cpu/mfem/runtime/runtime_build_info_snapshot.hpp.in"
            "${generated_include_dir}/fullmag_fem_runtime_source_snapshot.hpp"
            @ONLY
        )
        set_property(
            SOURCE cpu/mfem/runtime/runtime_build_info.cpp
            APPEND PROPERTY INCLUDE_DIRECTORIES "${generated_include_dir}"
        )
    elseif(NOT FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256 STREQUAL "")
        # Legacy managed capsules intentionally keep the target-wide guard:
        # their source mtimes are not trusted for incremental native builds.
        target_compile_definitions(${target} PRIVATE
            FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256="${FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256}")
    endif()
endfunction()

add_library(fullmag_fem SHARED ${FEM_SOURCES})

if(FULLMAG_USE_MFEM_STACK AND FULLMAG_FEM_WITH_SLEPC AND
   FULLMAG_ENABLE_CUDA AND FULLMAG_ENABLE_FEM_GPU)
    target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_NONLINEAR_CUDA=1)
    target_sources(fullmag_fem PRIVATE
        gpu/frequency_domain/nonlinear/orbit_field.cpp
        gpu/frequency_domain/nonlinear/orbit_field_linear.cpp
        gpu/cuda/frequency_domain/nonlinear/orbit_field.cu
        gpu/cuda/frequency_domain/nonlinear/orbit_field_linear.cu
        gpu/cuda/frequency_domain/nonlinear/harmonic_balance.cu
        gpu/cuda/frequency_domain/nonlinear/driven_orbit.cu
        gpu/cuda/frequency_domain/nonlinear/autonomous_orbit.cu
        gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu
        gpu/cuda/frequency_domain/nonlinear/floquet_hill_operator.cu
        gpu/cuda/frequency_domain/nonlinear/floquet_hill_eigensolver.cu
    )
else()
    target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_NONLINEAR_CUDA=0)
endif()
fullmag_configure_runtime_source_snapshot(fullmag_fem)
target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_BUILD_SHARED=1)

option(FULLMAG_FEM_WITH_MKL
    "Enable Intel oneMKL PARDISO and Sparse BLAS (GNU OpenMP threading) in FEM" ON)

set(FULLMAG_CUDSS_ROOT "$ENV{FULLMAG_CUDSS_ROOT}" CACHE PATH
    "Private CUDA 12 cuDSS SDK for native FEM sparse direct solvers")
set(FULLMAG_FEM_CUDSS_SUPPORTED FALSE)
set(FULLMAG_FEM_CUDSS_SHIFT_SUPPORTED FALSE)
if(NOT APPLE AND FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA AND
   FULLMAG_ENABLE_FEM_GPU AND FULLMAG_CUDSS_ROOT)
    unset(FULLMAG_CUDSS_INCLUDE_DIR)
    unset(FULLMAG_CUDSS_INCLUDE_DIR CACHE)
    unset(FULLMAG_CUDSS_LIBRARY)
    unset(FULLMAG_CUDSS_LIBRARY CACHE)
    find_path(FULLMAG_CUDSS_INCLUDE_DIR cudss.h
        PATHS "${FULLMAG_CUDSS_ROOT}/include" NO_DEFAULT_PATH REQUIRED)
    find_library(FULLMAG_CUDSS_LIBRARY cudss
        PATHS "${FULLMAG_CUDSS_ROOT}/lib" NO_DEFAULT_PATH REQUIRED)
    target_sources(fullmag_fem PRIVATE
        gpu/cuda/demag_poisson/cudss_refinement.cu
        gpu/frequency_domain/driven_response_cudss_kernels.cu
    )
    # The augmented eigensolvers live in modal_petsc_slepc.cpp. The
    # magnon-polaron adapter also needs the SLEPc stack's LAPACK symbols.
    if(FULLMAG_FEM_WITH_SLEPC)
        target_sources(fullmag_fem PRIVATE
            gpu/frequency_domain/modal_cudss_shift.cpp
            gpu/frequency_domain/modal_cudss_device_graph.cpp
            gpu/frequency_domain/modal_augmented_ritz.cu
            gpu/frequency_domain/modal_augmented_window.cpp
            gpu/frequency_domain/modal_augmented_window_count.cpp
            gpu/frequency_domain/magnon_polaron/magnon_polaron_gpu_ritz.cu
        )
        target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_CUDSS_SHIFT_ENABLED=1)
        set(FULLMAG_FEM_CUDSS_SHIFT_SUPPORTED TRUE)
    endif()
    target_include_directories(fullmag_fem PRIVATE "${FULLMAG_CUDSS_INCLUDE_DIR}")
    target_link_libraries(fullmag_fem PRIVATE
        "${FULLMAG_CUDSS_LIBRARY}" CUDA::cublas CUDA::cusparse CUDA::cusolver
    )
    target_compile_definitions(fullmag_fem PRIVATE
        FULLMAG_FEM_CUDSS_ENABLED=1
        FULLMAG_FEM_CUDSS_POISSON_ENABLED=1
        FULLMAG_FEM_CUDSS_DRIVEN_ENABLED=1
    )
    set(FULLMAG_FEM_CUDSS_SUPPORTED TRUE)
else()
    target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_CUDSS_ENABLED=0)
endif()
if(FULLMAG_FEM_CUPTI_TRACE_SUPPORTED)
    target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_CUPTI_TRACE_ENABLED=1
        FULLMAG_FEM_CUPTI_LIBRARY_PATH="${FULLMAG_CUPTI_LIBRARY_REALPATH}")
    target_include_directories(fullmag_fem PRIVATE "${FULLMAG_CUPTI_INCLUDE_DIR}")
    target_link_libraries(fullmag_fem PRIVATE Threads::Threads ${CMAKE_DL_LIBS})
    message(STATUS "FEM CUPTI Activity trace enabled (private CUPTI API 28)")
else()
    message(STATUS "FEM CUPTI Activity trace unavailable; building explicit stub")
endif()

if(FULLMAG_ENABLE_NVTX)
    target_compile_definitions(fullmag_fem PRIVATE FULLMAG_ENABLE_NVTX=1)
else()
    target_compile_definitions(fullmag_fem PRIVATE FULLMAG_ENABLE_NVTX=0)
endif()

function(fullmag_private_string_define target macro value)
    string(REPLACE "\\" "\\\\" escaped "${value}")
    string(REPLACE "\"" "\\\"" escaped "${escaped}")
    target_compile_definitions(${target} PRIVATE ${macro}="${escaped}")
endfunction()

target_include_directories(fullmag_fem
    PUBLIC
        ${CMAKE_SOURCE_DIR}/include
    PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
        ${CMAKE_CURRENT_SOURCE_DIR}/include
)
set_source_files_properties(
    cpu/mfem/transport/mtj_circuit_bridge.cpp
    gpu/cuda/transport/mtj_circuit_gpu_bridge.cu
    ${FULLMAG_BACKENDS_ROOT}/fdm/core/circuit_network.cpp
    PROPERTIES
    INCLUDE_DIRECTORIES "${FULLMAG_BACKENDS_ROOT}/fdm/core;${FULLMAG_BACKENDS_ROOT}/fdm/include;${CMAKE_SOURCE_DIR}/include"
)

if(FULLMAG_USE_MFEM_STACK)
    # Serial MFEM does not transitively provide hypre for runtime build information.
    if(FULLMAG_FEM_HYPRE_ROOT)
        find_package(HYPRE CONFIG REQUIRED PATHS "${FULLMAG_FEM_HYPRE_ROOT}/lib/cmake/HYPRE" NO_DEFAULT_PATH)
        target_link_libraries(fullmag_fem PRIVATE HYPRE::HYPRE)
    endif()
    # DOC-ANCHOR: antenna-surface-gmp-dependency
    find_package(PkgConfig REQUIRED)
    pkg_check_modules(FULLMAG_SURFACE_ARITHMETIC REQUIRED IMPORTED_TARGET gmp "mpfr>=4.1")
    target_link_libraries(fullmag_fem PRIVATE PkgConfig::FULLMAG_SURFACE_ARITHMETIC)
    target_compile_definitions(fullmag_fem PUBLIC FULLMAG_HAS_MFEM_STACK=1)
    if(FULLMAG_ENABLE_CUDA)
        target_compile_definitions(fullmag_fem PUBLIC FULLMAG_HAS_CUDA_RUNTIME=1)
        target_compile_definitions(fullmag_fem PUBLIC FULLMAG_HAS_CUSOLVER=1)
        target_link_libraries(fullmag_fem PRIVATE CUDA::cudart CUDA::cusolver CUDA::cublas CUDA::cusparse CUDA::curand)
        find_path(FULLMAG_CEED_INCLUDE_DIR ceed.h
            HINTS "${CMAKE_PREFIX_PATH}" "/opt/fullmag-deps"
            PATH_SUFFIXES include)
        find_library(FULLMAG_CEED_LIBRARY ceed
            HINTS "${CMAKE_PREFIX_PATH}" "/opt/fullmag-deps"
            PATH_SUFFIXES lib lib64)
        if(FULLMAG_CEED_INCLUDE_DIR AND FULLMAG_CEED_LIBRARY)
            target_include_directories(fullmag_fem PRIVATE "${FULLMAG_CEED_INCLUDE_DIR}")
            target_link_libraries(fullmag_fem PRIVATE "${FULLMAG_CEED_LIBRARY}")
            target_compile_definitions(fullmag_fem PRIVATE FULLMAG_HAS_LIBCEED=1)
        else()
            target_compile_definitions(fullmag_fem PRIVATE FULLMAG_HAS_LIBCEED=0)
        endif()
    else()
        target_compile_definitions(fullmag_fem PUBLIC FULLMAG_HAS_CUDA_RUNTIME=0)
        target_compile_definitions(fullmag_fem PUBLIC FULLMAG_HAS_CUSOLVER=0)
        target_compile_definitions(fullmag_fem PRIVATE FULLMAG_HAS_LIBCEED=0)
    endif()
    if(TARGET MFEM::mfem)
        target_link_libraries(fullmag_fem PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fullmag_fem PRIVATE mfem)
    endif()
    target_link_libraries(fullmag_fem PRIVATE Threads::Threads ${CMAKE_DL_LIBS})
    if(MFEM_USE_OPENMP)
        target_link_libraries(fullmag_fem PRIVATE OpenMP::OpenMP_CXX)
    endif()
    if(MFEM_USE_MPI)
        if(NOT TARGET MPI::MPI_CXX)
            find_package(MPI REQUIRED COMPONENTS CXX)
        endif()
        target_link_libraries(fullmag_fem PRIVATE MPI::MPI_CXX)
        target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_HAS_MPI=1)

        # Task 12: ParMETIS (ncon = 3) + METIS 5 for multi-domain partitioning
        find_path(FULLMAG_PARMETIS_INCLUDE_DIR parmetis.h
            HINTS "/opt/fullmag-metis" "${CMAKE_PREFIX_PATH}" "/opt/fullmag-deps"
            PATH_SUFFIXES include)
        find_library(FULLMAG_PARMETIS_LIBRARY parmetis
            HINTS "/opt/fullmag-metis" "${CMAKE_PREFIX_PATH}" "/opt/fullmag-deps"
            PATH_SUFFIXES lib lib64)
        find_library(FULLMAG_METIS_LIBRARY metis
            HINTS "/opt/fullmag-metis" "${CMAKE_PREFIX_PATH}" "/opt/fullmag-deps"
            PATH_SUFFIXES lib lib64)
        if(FULLMAG_PARMETIS_INCLUDE_DIR AND FULLMAG_PARMETIS_LIBRARY AND FULLMAG_METIS_LIBRARY)
            target_include_directories(fullmag_fem PRIVATE "${FULLMAG_PARMETIS_INCLUDE_DIR}")
            target_link_libraries(fullmag_fem PRIVATE "${FULLMAG_PARMETIS_LIBRARY}" "${FULLMAG_METIS_LIBRARY}")
            target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_HAS_PARMETIS=1)
            message(STATUS "FEM ParMETIS (ncon=3) enabled: ${FULLMAG_PARMETIS_LIBRARY}")
        else()
            target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_HAS_PARMETIS=0)
            message(STATUS "FEM ParMETIS not found; distributed ncon=3 partitioning disabled")
        endif()

        # Task 12: Distributed MUMPS (dmumps_c) BLR & Exact Sylvester Inertia solver
        find_path(FULLMAG_MUMPS_INCLUDE_DIR dmumps_c.h
            HINTS "/opt/fullmag-deps" "${CMAKE_PREFIX_PATH}"
            PATH_SUFFIXES include)
        if(FULLMAG_MUMPS_INCLUDE_DIR AND FULLMAG_FEM_WITH_SLEPC)
            target_include_directories(fullmag_fem PRIVATE "${FULLMAG_MUMPS_INCLUDE_DIR}")
            target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_HAS_MUMPS=1)
            message(STATUS "FEM MUMPS (via PETSc/dmumps_c) enabled: ${FULLMAG_MUMPS_INCLUDE_DIR}")
        elseif(FULLMAG_MUMPS_INCLUDE_DIR)
            find_library(FULLMAG_DMUMPS_LIBRARY dmumps
                HINTS "/opt/fullmag-deps" "${CMAKE_PREFIX_PATH}"
                PATH_SUFFIXES lib lib64)
            find_library(FULLMAG_MUMPS_COMMON_LIBRARY mumps_common
                HINTS "/opt/fullmag-deps" "${CMAKE_PREFIX_PATH}"
                PATH_SUFFIXES lib lib64)
            find_library(FULLMAG_PORD_LIBRARY pord
                HINTS "/opt/fullmag-deps" "${CMAKE_PREFIX_PATH}"
                PATH_SUFFIXES lib lib64)
            if(FULLMAG_DMUMPS_LIBRARY AND FULLMAG_MUMPS_COMMON_LIBRARY)
                target_include_directories(fullmag_fem PRIVATE "${FULLMAG_MUMPS_INCLUDE_DIR}")
                target_link_libraries(fullmag_fem PRIVATE "${FULLMAG_DMUMPS_LIBRARY}" "${FULLMAG_MUMPS_COMMON_LIBRARY}")
                if(FULLMAG_PORD_LIBRARY)
                    target_link_libraries(fullmag_fem PRIVATE "${FULLMAG_PORD_LIBRARY}")
                endif()
                target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_HAS_MUMPS=1)
            else()
                target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_HAS_MUMPS=0)
            endif()
        else()
            target_compile_definitions(fullmag_fem PRIVATE FULLMAG_FEM_HAS_MUMPS=0)
        endif()
    else()
        target_compile_definitions(fullmag_fem PRIVATE
            FULLMAG_FEM_HAS_MPI=0
            FULLMAG_FEM_HAS_PARMETIS=0
            FULLMAG_FEM_HAS_MUMPS=0
        )
    endif()
    if(FULLMAG_FEM_WITH_MKL)
        include("${CMAKE_SOURCE_DIR}/cmake/FindFullmagMkl.cmake")
        fullmag_find_mkl()
        if(TARGET Fullmag::MklGnuThread)
            target_link_libraries(fullmag_fem PRIVATE Fullmag::MklGnuThread)
            target_compile_definitions(fullmag_fem PRIVATE
                FULLMAG_WITH_MKL=1
                FULLMAG_FEM_WITH_MKL=1
            )
        else()
            target_compile_definitions(fullmag_fem PRIVATE
                FULLMAG_WITH_MKL=0
                FULLMAG_FEM_WITH_MKL=0
            )
        endif()
    else()
        target_compile_definitions(fullmag_fem PRIVATE
            FULLMAG_WITH_MKL=0
            FULLMAG_FEM_WITH_MKL=0
        )
    endif()
    if(FULLMAG_FEM_WITH_SLEPC)
        target_compile_definitions(fullmag_fem PUBLIC FULLMAG_FEM_WITH_SLEPC=1)
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_PETSC_VERSION "${PETSc_VERSION}")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_SLEPC_VERSION "${SLEPc_VERSION}")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_PETSC_PKGCONFIG_DIR "${PETSc_PKGCONFIG_DIR}")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_SLEPC_PKGCONFIG_DIR "${SLEPc_PKGCONFIG_DIR}")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_PETSC_FIND_MODULE_FILE "${PETSc_FIND_MODULE_FILE}")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_SLEPC_FIND_MODULE_FILE "${SLEPc_FIND_MODULE_FILE}")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_PETSC_LIBRARY_PATH "${PETSc_LIBRARY}")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_SLEPC_LIBRARY_PATH "${SLEPc_LIBRARY}")
        target_sources(fullmag_fem PRIVATE
            cpu/frequency_domain/nonlinear/conservative_orbit.cpp
            cpu/frequency_domain/nonlinear/driven_orbit.cpp
            cpu/frequency_domain/nonlinear/autonomous_orbit.cpp
            cpu/frequency_domain/nonlinear/conservative_orbit_branch.cpp
            cpu/frequency_domain/nonlinear/fem_orbit_field.cpp
            cpu/frequency_domain/nonlinear/floquet_hill.cpp
            cpu/frequency_domain/nonlinear/waveguide_orbit_field.cpp
        )
        target_link_libraries(fullmag_fem PRIVATE PETSC::petsc SLEPC::slepc)
    else()
        target_compile_definitions(fullmag_fem PUBLIC FULLMAG_FEM_WITH_SLEPC=0)
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_PETSC_VERSION "")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_SLEPC_VERSION "")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_PETSC_PKGCONFIG_DIR "")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_SLEPC_PKGCONFIG_DIR "")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_PETSC_FIND_MODULE_FILE "")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_SLEPC_FIND_MODULE_FILE "")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_PETSC_LIBRARY_PATH "")
        fullmag_private_string_define(fullmag_fem FULLMAG_FEM_SLEPC_LIBRARY_PATH "")
    endif()
else()
    target_compile_definitions(fullmag_fem PUBLIC FULLMAG_HAS_MFEM_STACK=0)
    target_compile_definitions(fullmag_fem PUBLIC FULLMAG_HAS_CUDA_RUNTIME=0)
    target_compile_definitions(fullmag_fem PUBLIC FULLMAG_HAS_CUSOLVER=0)
    target_compile_definitions(fullmag_fem PUBLIC FULLMAG_FEM_WITH_SLEPC=0)
    fullmag_private_string_define(fullmag_fem FULLMAG_FEM_PETSC_VERSION "")
    fullmag_private_string_define(fullmag_fem FULLMAG_FEM_SLEPC_VERSION "")
    fullmag_private_string_define(fullmag_fem FULLMAG_FEM_PETSC_PKGCONFIG_DIR "")
    fullmag_private_string_define(fullmag_fem FULLMAG_FEM_SLEPC_PKGCONFIG_DIR "")
    fullmag_private_string_define(fullmag_fem FULLMAG_FEM_PETSC_FIND_MODULE_FILE "")
    fullmag_private_string_define(fullmag_fem FULLMAG_FEM_SLEPC_FIND_MODULE_FILE "")
    fullmag_private_string_define(fullmag_fem FULLMAG_FEM_PETSC_LIBRARY_PATH "")
    fullmag_private_string_define(fullmag_fem FULLMAG_FEM_SLEPC_LIBRARY_PATH "")
endif()

set_target_properties(fullmag_fem PROPERTIES
    VERSION 0.1.0
    SOVERSION 0
    PUBLIC_HEADER "${FEM_PUBLIC_HEADERS}"
)

# Record the exact target selected by this configure, including its SONAME links.
file(GENERATE OUTPUT "${CMAKE_CURRENT_BINARY_DIR}/fullmag-fem-library-path.txt"
    CONTENT "$<TARGET_FILE:fullmag_fem>\n")

# Transport is part of the shared library even in a package-only build.
if(FULLMAG_USE_MFEM_STACK)
    set(FULLMAG_OET0_PRODUCTION_SOURCES
        ${CMAKE_CURRENT_SOURCE_DIR}/cpu/mfem/transport/conservative_constraint_rank.cpp
        ${CMAKE_CURRENT_SOURCE_DIR}/cpu/mfem/transport/periodic_charge_potential.cpp
        ${CMAKE_CURRENT_SOURCE_DIR}/cpu/mfem/transport/conservative_current_view.cpp
    )
    set(FULLMAG_OET0_PRODUCTION_SOURCE_COUNT 0)
    foreach(FULLMAG_OET0_SOURCE IN LISTS FULLMAG_OET0_PRODUCTION_SOURCES)
        if(EXISTS "${FULLMAG_OET0_SOURCE}")
            math(EXPR FULLMAG_OET0_PRODUCTION_SOURCE_COUNT
                "${FULLMAG_OET0_PRODUCTION_SOURCE_COUNT} + 1")
        endif()
    endforeach()
    list(LENGTH FULLMAG_OET0_PRODUCTION_SOURCES
        FULLMAG_OET0_EXPECTED_SOURCE_COUNT)
    if(FULLMAG_OET0_PRODUCTION_SOURCE_COUNT GREATER 0 AND
            NOT FULLMAG_OET0_PRODUCTION_SOURCE_COUNT EQUAL
                FULLMAG_OET0_EXPECTED_SOURCE_COUNT)
        message(FATAL_ERROR
            "OE-T0 production source set is partial; rank, periodic potential, and current view must appear together")
    endif()
    if(FULLMAG_OET0_PRODUCTION_SOURCE_COUNT EQUAL
            FULLMAG_OET0_EXPECTED_SOURCE_COUNT)
        target_sources(fullmag_fem PRIVATE
            ${FULLMAG_OET0_PRODUCTION_SOURCES})
    endif()
endif()

option(FULLMAG_FEM_BUILD_TESTS "Build FEM contract tests and benchmarks" ON)
option(FULLMAG_FEM_CHECK_SNAPSHOT_SLOTS "Test FEM snapshot bookkeeping without CUDA" OFF)
if(FULLMAG_FEM_BUILD_TESTS OR FULLMAG_FEM_CHECK_SNAPSHOT_SLOTS)
    enable_testing()
    find_package(Threads REQUIRED)
    add_executable(fem_snapshot_slot_contract
        tests/snapshot_slot_contract.cpp
        gpu/cuda/transfer/snapshot_pool.cpp)
    target_compile_definitions(fem_snapshot_slot_contract PRIVATE FULLMAG_HAS_CUDA_RUNTIME=0)
    target_include_directories(fem_snapshot_slot_contract PRIVATE ${CMAKE_CURRENT_SOURCE_DIR})
    target_link_libraries(fem_snapshot_slot_contract PRIVATE Threads::Threads)
    add_test(NAME fem_snapshot_slot_contract COMMAND fem_snapshot_slot_contract)
endif()
if(NOT FULLMAG_FEM_BUILD_TESTS)
    return()
endif()

# ── Tests ──

add_executable(fem_cuda_activity_trace_contract tests/cuda_activity_trace_contract.cpp)
target_link_libraries(fem_cuda_activity_trace_contract PRIVATE fullmag_fem)
target_include_directories(fem_cuda_activity_trace_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include)
if(FULLMAG_FEM_CUPTI_TRACE_SUPPORTED)
    target_compile_definitions(fem_cuda_activity_trace_contract PRIVATE
        FULLMAG_FEM_CUDA_TRACE_TEST_ENABLED=1
        FULLMAG_FEM_CUPTI_LIBRARY_PATH="${FULLMAG_CUPTI_LIBRARY_REALPATH}")
    target_include_directories(fem_cuda_activity_trace_contract PRIVATE "${FULLMAG_CUPTI_INCLUDE_DIR}")
    target_link_libraries(fem_cuda_activity_trace_contract PRIVATE
        CUDA::cudart CUDA::cuda_driver ${CMAKE_DL_LIBS})
endif()
add_test(NAME fem_cuda_activity_trace_contract COMMAND fem_cuda_activity_trace_contract)
set_tests_properties(fem_cuda_activity_trace_contract PROPERTIES
    SKIP_RETURN_CODE 77
    TIMEOUT 75)

if(FULLMAG_USE_MFEM_STACK)
    add_executable(
        fem_mesh_space_preparation_contract
        tests/mesh_space_preparation_contract.cpp
    )
    target_link_libraries(fem_mesh_space_preparation_contract PRIVATE fullmag_fem)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_mesh_space_preparation_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_mesh_space_preparation_contract PRIVATE mfem)
    endif()
    target_include_directories(fem_mesh_space_preparation_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    add_test(
        NAME fem_mesh_space_preparation_contract
        COMMAND fem_mesh_space_preparation_contract)

    add_executable(
        fem_sparse_linear_solver_contract
        tests/sparse_linear_solver_contract.cpp
    )
    target_link_libraries(fem_sparse_linear_solver_contract PRIVATE fullmag_fem Threads::Threads)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_sparse_linear_solver_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_sparse_linear_solver_contract PRIVATE mfem)
    endif()
    if(FULLMAG_FEM_CUDSS_SUPPORTED)
        target_compile_definitions(fem_sparse_linear_solver_contract PRIVATE
            FULLMAG_FEM_CUDSS_POISSON_ENABLED=1)
        target_link_libraries(fem_sparse_linear_solver_contract PRIVATE CUDA::cudart)
    endif()
    target_include_directories(fem_sparse_linear_solver_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    add_test(
        NAME fem_sparse_linear_solver_contract
        COMMAND fem_sparse_linear_solver_contract)

    add_executable(
        fem_oersted_direct_tetra_contract
        tests/oersted_direct_tetra_contract.cpp
    )
    target_link_libraries(fem_oersted_direct_tetra_contract PRIVATE fullmag_fem)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_oersted_direct_tetra_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_oersted_direct_tetra_contract PRIVATE mfem)
    endif()
    target_include_directories(fem_oersted_direct_tetra_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    add_test(
        NAME fem_oersted_direct_tetra_contract
        COMMAND fem_oersted_direct_tetra_contract)
    add_test(
        NAME fem_oersted_direct_tetra_parallel_contract
        COMMAND fem_oersted_direct_tetra_contract --wave2)

    add_executable(
        fem_oersted_vector_potential_contract
        tests/oersted_vector_potential_contract.cpp
    )
    target_link_libraries(fem_oersted_vector_potential_contract PRIVATE fullmag_fem)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_oersted_vector_potential_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_oersted_vector_potential_contract PRIVATE mfem)
    endif()
    target_include_directories(fem_oersted_vector_potential_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    if(FULLMAG_ENABLE_CUDA AND TARGET CUDA::cudart)
        target_link_libraries(fem_oersted_vector_potential_contract PRIVATE CUDA::cudart)
        target_compile_definitions(
            fem_oersted_vector_potential_contract PRIVATE
            FULLMAG_HAS_CUDA_RUNTIME=1
        )
    endif()
    if(FULLMAG_FEM_CUDSS_SUPPORTED)
        target_compile_definitions(
            fem_oersted_vector_potential_contract PRIVATE
            FULLMAG_FEM_CUDSS_ENABLED=1
        )
    endif()
    add_test(
        NAME fem_oersted_vector_potential_contract
        COMMAND fem_oersted_vector_potential_contract)

    add_executable(
        fem_conservative_constraint_rank_contract
        tests/conservative_constraint_rank_contract.cpp
        cpu/mfem/transport/conservative_constraint_rank.cpp
    )
    target_include_directories(fem_conservative_constraint_rank_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
    )
    target_compile_definitions(
        fem_conservative_constraint_rank_contract PRIVATE
        FULLMAG_CONSTRAINT_RANK_TESTING=1)
    add_test(
        NAME fem_conservative_constraint_rank_contract
        COMMAND fem_conservative_constraint_rank_contract)

    add_executable(
        fem_steady_transport_contract
        tests/steady_transport_contract.cpp
        cpu/mfem/common/sparse_linear_solver.cpp
        core/petsc_slepc_runtime.cpp
        cpu/mfem/runtime/hypre_host_policy.cpp
        cpu/mfem/transport/steady_transport.cpp
    )
    target_compile_definitions(fem_steady_transport_contract PRIVATE
        FULLMAG_HAS_MFEM_STACK=1)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_steady_transport_contract PRIVATE MFEM::mfem Threads::Threads ${CMAKE_DL_LIBS})
    else()
        target_link_libraries(fem_steady_transport_contract PRIVATE mfem Threads::Threads ${CMAKE_DL_LIBS})
    endif()
    if(FULLMAG_FEM_WITH_SLEPC)
        target_link_libraries(fem_steady_transport_contract PRIVATE PETSC::petsc)
        target_compile_definitions(fem_steady_transport_contract PRIVATE
            FULLMAG_FEM_WITH_SLEPC=1)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        target_link_libraries(fem_steady_transport_contract PRIVATE CUDA::cusparse)
    endif()
    if(FULLMAG_FEM_CUDSS_SUPPORTED)
        target_sources(fem_steady_transport_contract PRIVATE
            gpu/cuda/demag_poisson/cudss_direct_solver.cpp
            gpu/cuda/demag_poisson/cudss_refinement.cu)
        target_include_directories(fem_steady_transport_contract PRIVATE
            "${FULLMAG_CUDSS_INCLUDE_DIR}")
        target_link_libraries(fem_steady_transport_contract PRIVATE
            "${FULLMAG_CUDSS_LIBRARY}" CUDA::cudart)
        target_compile_definitions(fem_steady_transport_contract PRIVATE
            FULLMAG_FEM_CUDSS_POISSON_ENABLED=1
            FULLMAG_HAS_CUDA_RUNTIME=1)
    endif()
    target_include_directories(fem_steady_transport_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    add_test(NAME fem_steady_transport_contract COMMAND fem_steady_transport_contract)

    add_executable(
        fem_conservative_current_view_contract
        tests/conservative_current_view_contract.cpp
    )
    if(FULLMAG_OET0_PRODUCTION_SOURCE_COUNT EQUAL
            FULLMAG_OET0_EXPECTED_SOURCE_COUNT)
        target_sources(fem_conservative_current_view_contract PRIVATE
            ${FULLMAG_OET0_PRODUCTION_SOURCES}
            cpu/mfem/common/sparse_linear_solver.cpp
            cpu/mfem/runtime/hypre_host_policy.cpp
            core/petsc_slepc_runtime.cpp
            cpu/mfem/transport/affine_rt0_element.cpp
            cpu/mfem/workflows/antenna_field_solve/charge_trace_workspace.cpp
            cpu/mfem/workflows/antenna_field_solve/charge_current_response.cpp
            cpu/mfem/workflows/antenna_field_solve/charge_control_nullspace_rank.cpp
            cpu/mfem/workflows/antenna_field_solve/charge_terminal_current_constraints.cpp
            cpu/mfem/workflows/antenna_field_solve/accepted_terminal_charge_source.cpp
            cpu/mfem/workflows/antenna_field_solve/accepted_external_lead_source.cpp
            cpu/mfem/interactions/oersted/direct_tetra_quadrature.cpp
            cpu/mfem/workflows/antenna_field_solve/frozen_direct_rt0.cpp
            src/frequency_domain/canonical_digest.cpp)
    endif()
    target_compile_definitions(fem_conservative_current_view_contract PRIVATE
        FULLMAG_HAS_MFEM_STACK=1)
    find_package(Threads REQUIRED)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_conservative_current_view_contract PRIVATE
            MFEM::mfem Threads::Threads ${CMAKE_DL_LIBS})
    else()
        target_link_libraries(fem_conservative_current_view_contract PRIVATE
            mfem Threads::Threads ${CMAKE_DL_LIBS})
    endif()
    if(FULLMAG_FEM_WITH_SLEPC AND NOT FULLMAG_OET0_TSAN)
        target_link_libraries(fem_conservative_current_view_contract PRIVATE
            PETSC::petsc)
        target_compile_definitions(fem_conservative_current_view_contract PRIVATE
            FULLMAG_FEM_WITH_SLEPC=1)
    endif()
    target_include_directories(fem_conservative_current_view_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
        ${CMAKE_CURRENT_SOURCE_DIR}/include
        ${CMAKE_SOURCE_DIR}/include
    )
    if(FULLMAG_OET0_TSAN)
        target_compile_definitions(fem_conservative_current_view_contract PRIVATE
            FULLMAG_OET0_DISABLE_MPI=1)
        target_compile_options(fem_conservative_current_view_contract PRIVATE
            -fsanitize=thread -fno-omit-frame-pointer -fno-pie)
        target_link_options(fem_conservative_current_view_contract PRIVATE
            -fsanitize=thread -no-pie)
    endif()
    add_test(
        NAME fem_conservative_current_view_contract
        COMMAND fem_conservative_current_view_contract
    )
    # MPI qualification is registered only when the configured MFEM stack and
    # CMake both expose MPI C++ plus a launcher. Serial-only MFEM consumers may
    # configure this target without a globally REQUIRED mpiexec lookup.
    unset(FULLMAG_MFEM_MPI_QUALIFICATION CACHE)
    unset(FULLMAG_MFEM_MPI_QUALIFICATION)
    if(NOT FULLMAG_OET0_TSAN)
        find_package(MPI COMPONENTS CXX QUIET)
    endif()
    if(NOT FULLMAG_OET0_TSAN AND MPI_CXX_FOUND AND MPIEXEC_EXECUTABLE)
        include(CheckCXXSourceCompiles)
        if(TARGET MFEM::mfem)
            set(CMAKE_REQUIRED_LIBRARIES MFEM::mfem MPI::MPI_CXX)
        else()
            set(CMAKE_REQUIRED_LIBRARIES mfem MPI::MPI_CXX)
        endif()
        check_cxx_source_compiles(
            "#include <mfem.hpp>\n#ifndef MFEM_USE_MPI\n#error MFEM MPI disabled\n#endif\nint main(){return 0;}"
            FULLMAG_MFEM_MPI_QUALIFICATION
        )
        unset(CMAKE_REQUIRED_LIBRARIES)
    endif()
    if(NOT FULLMAG_OET0_TSAN AND FULLMAG_MFEM_MPI_QUALIFICATION)
        target_link_libraries(
            fem_conservative_current_view_contract PRIVATE MPI::MPI_CXX)
        set(FULLMAG_OET0_MPI_N1_BYTES
            "${CMAKE_CURRENT_BINARY_DIR}/oet0-mpi-n1.bin")
        set(FULLMAG_OET0_MPI_N2_BYTES
            "${CMAKE_CURRENT_BINARY_DIR}/oet0-mpi-n2.bin")
        add_test(
            NAME fem_conservative_current_view_mpi_n1
            COMMAND ${CMAKE_COMMAND} -E env
                OMPI_ALLOW_RUN_AS_ROOT=1
                OMPI_ALLOW_RUN_AS_ROOT_CONFIRM=1
                ${MPIEXEC_EXECUTABLE} ${MPIEXEC_NUMPROC_FLAG} 1
                $<TARGET_FILE:fem_conservative_current_view_contract>
                --emit-mpi-records ${FULLMAG_OET0_MPI_N1_BYTES}
        )
        add_test(
            NAME fem_conservative_current_view_mpi_n2
            COMMAND ${CMAKE_COMMAND} -E env
                OMPI_ALLOW_RUN_AS_ROOT=1
                OMPI_ALLOW_RUN_AS_ROOT_CONFIRM=1
                ${MPIEXEC_EXECUTABLE} ${MPIEXEC_NUMPROC_FLAG} 2
                $<TARGET_FILE:fem_conservative_current_view_contract>
                --emit-mpi-records ${FULLMAG_OET0_MPI_N2_BYTES}
        )
        set_tests_properties(
            fem_conservative_current_view_mpi_n1
            fem_conservative_current_view_mpi_n2
            PROPERTIES FIXTURES_SETUP fem_conservative_current_view_mpi_bytes
        )
        add_test(
            NAME fem_conservative_current_view_mpi_byte_identity
            COMMAND ${CMAKE_COMMAND} -E compare_files
                ${FULLMAG_OET0_MPI_N1_BYTES}
                ${FULLMAG_OET0_MPI_N2_BYTES}
        )
        set_tests_properties(
            fem_conservative_current_view_mpi_byte_identity
            PROPERTIES FIXTURES_REQUIRED fem_conservative_current_view_mpi_bytes
        )
    endif()

    add_executable(
        fem_steady_transport_abi_contract
        tests/steady_transport_abi_contract.cpp
    )
    target_link_libraries(fem_steady_transport_abi_contract PRIVATE fullmag_fem)
    target_include_directories(fem_steady_transport_abi_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
    )
    add_test(NAME fem_steady_transport_abi_contract COMMAND fem_steady_transport_abi_contract)

    add_executable(
        fem_charge_transport_abi_contract
        tests/charge_transport_abi_contract.cpp
    )
    target_link_libraries(fem_charge_transport_abi_contract PRIVATE fullmag_fem)
    target_include_directories(fem_charge_transport_abi_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
    )
    add_test(NAME fem_charge_transport_abi_contract COMMAND fem_charge_transport_abi_contract)

    add_executable(
        fem_steady_transport_rt0_contract
        tests/steady_transport_rt0_contract.cpp
    )
    target_link_libraries(fem_steady_transport_rt0_contract PRIVATE fullmag_fem)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_steady_transport_rt0_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_steady_transport_rt0_contract PRIVATE mfem)
    endif()
    target_include_directories(fem_steady_transport_rt0_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include
    )
    add_test(
        NAME fem_steady_transport_rt0_contract
        COMMAND fem_steady_transport_rt0_contract
    )
endif()

add_executable(fem_gpu_state_info tests/gpu_state_info.cpp)
target_link_libraries(fem_gpu_state_info PRIVATE fullmag_fem)
add_test(NAME fem_gpu_state_info COMMAND fem_gpu_state_info)

add_executable(fem_gpu_rk_plan tests/gpu_rk_plan.cpp)
target_link_libraries(fem_gpu_rk_plan PRIVATE fullmag_fem)
target_include_directories(fem_gpu_rk_plan PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_gpu_rk_plan COMMAND fem_gpu_rk_plan)

add_executable(fem_cuda_tetra_gradient_contract tests/cuda_tetra_gradient_contract.cpp)
target_link_libraries(fem_cuda_tetra_gradient_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_cuda_tetra_gradient_contract PRIVATE CUDA::cudart)
endif()
target_include_directories(fem_cuda_tetra_gradient_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_cuda_tetra_gradient_contract COMMAND fem_cuda_tetra_gradient_contract)

add_executable(fem_cuda_slonczewski_contract tests/cuda_slonczewski_contract.cpp)
target_link_libraries(fem_cuda_slonczewski_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_cuda_slonczewski_contract PRIVATE CUDA::cudart)
endif()
target_include_directories(fem_cuda_slonczewski_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_cuda_slonczewski_contract COMMAND fem_cuda_slonczewski_contract)

if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA AND FULLMAG_ENABLE_FEM_GPU)
    add_executable(fem_cuda_mapped_exchange_contract tests/cuda_mapped_exchange_contract.cpp)
    target_link_libraries(fem_cuda_mapped_exchange_contract PRIVATE fullmag_fem CUDA::cudart)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_cuda_mapped_exchange_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_cuda_mapped_exchange_contract PRIVATE mfem)
    endif()
    target_include_directories(fem_cuda_mapped_exchange_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR} ${CMAKE_CURRENT_SOURCE_DIR}/include)
    add_test(NAME fem_cuda_mapped_exchange_contract COMMAND fem_cuda_mapped_exchange_contract)

    add_executable(fem_cuda_bb_exchange_mass_contract tests/cuda_bb_exchange_mass_contract.cpp)
    target_link_libraries(fem_cuda_bb_exchange_mass_contract PRIVATE fullmag_fem CUDA::cudart)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_cuda_bb_exchange_mass_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_cuda_bb_exchange_mass_contract PRIVATE mfem)
    endif()
    target_include_directories(fem_cuda_bb_exchange_mass_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR} ${CMAKE_CURRENT_SOURCE_DIR}/include)
    add_test(NAME fem_cuda_bb_exchange_mass_contract COMMAND fem_cuda_bb_exchange_mass_contract)
    add_executable(fem_cuda_object_average_contract tests/cuda_object_average_contract.cpp)
    target_link_libraries(fem_cuda_object_average_contract PRIVATE fullmag_fem CUDA::cudart)
    target_include_directories(fem_cuda_object_average_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR} ${CMAKE_CURRENT_SOURCE_DIR}/include)
    add_test(NAME fem_cuda_object_average_contract COMMAND fem_cuda_object_average_contract)
    add_executable(fem_cuda_shortrange_kernels_contract tests/cuda_shortrange_kernels_contract.cpp)
    target_link_libraries(fem_cuda_shortrange_kernels_contract PRIVATE fullmag_fem CUDA::cudart)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_cuda_shortrange_kernels_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_cuda_shortrange_kernels_contract PRIVATE mfem)
    endif()
    target_include_directories(fem_cuda_shortrange_kernels_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR} ${CMAKE_CURRENT_SOURCE_DIR}/include)
    add_test(NAME fem_cuda_shortrange_kernels_contract COMMAND fem_cuda_shortrange_kernels_contract)
endif()

add_executable(fem_cuda_sot_contract tests/cuda_sot_contract.cpp)
target_link_libraries(fem_cuda_sot_contract PRIVATE fullmag_fem)
if(FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_cuda_sot_contract PRIVATE CUDA::cudart)
endif()
target_include_directories(fem_cuda_sot_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_SOURCE_DIR}/include
)
add_test(NAME fem_cuda_sot_contract COMMAND fem_cuda_sot_contract)

add_executable(fem_cuda_rk_guard_contract tests/cuda_rk_guard_contract.cpp)
target_link_libraries(fem_cuda_rk_guard_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_cuda_rk_guard_contract PRIVATE CUDA::cudart)
endif()
target_include_directories(fem_cuda_rk_guard_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_cuda_rk_guard_contract COMMAND fem_cuda_rk_guard_contract)

add_executable(
    fem_cuda_rk_heun_rk4_fsal_predictor_contract
    tests/cuda_rk_heun_rk4_fsal_predictor_contract.cpp
)
target_link_libraries(fem_cuda_rk_heun_rk4_fsal_predictor_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_cuda_rk_heun_rk4_fsal_predictor_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_cuda_rk_heun_rk4_fsal_predictor_contract PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        target_link_libraries(fem_cuda_rk_heun_rk4_fsal_predictor_contract PRIVATE CUDA::cudart)
    endif()
endif()
if(FULLMAG_FEM_CUDSS_SUPPORTED)
    target_compile_definitions(fem_cuda_rk_heun_rk4_fsal_predictor_contract
        PRIVATE FULLMAG_FEM_CUDSS_POISSON_ENABLED=1)
endif()
target_include_directories(fem_cuda_rk_heun_rk4_fsal_predictor_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/native/include
)
add_test(
    NAME fem_cuda_rk_heun_rk4_fsal_predictor_contract
    COMMAND fem_cuda_rk_heun_rk4_fsal_predictor_contract
)

add_executable(fem_cuda_pgbb_reuse_contract tests/cuda_pgbb_reuse_contract.cpp)
target_link_libraries(fem_cuda_pgbb_reuse_contract PRIVATE fullmag_fem)
target_include_directories(fem_cuda_pgbb_reuse_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_cuda_pgbb_reuse_contract COMMAND fem_cuda_pgbb_reuse_contract)

add_executable(fem_pgbb_accepted_cache_contract tests/pgbb_accepted_cache_contract.cpp)
target_link_libraries(fem_pgbb_accepted_cache_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_pgbb_accepted_cache_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_pgbb_accepted_cache_contract PRIVATE mfem)
    endif()
endif()
target_include_directories(fem_pgbb_accepted_cache_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_pgbb_accepted_cache_contract COMMAND fem_pgbb_accepted_cache_contract)

if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA AND FULLMAG_ENABLE_FEM_GPU)
    add_executable(
        fem_gpu_pageable_scalar_readback_contract
        tests/gpu_pageable_scalar_readback_contract.cpp
    )
    target_link_libraries(
        fem_gpu_pageable_scalar_readback_contract
        PRIVATE fullmag_fem CUDA::cudart
    )
    target_include_directories(fem_gpu_pageable_scalar_readback_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    add_test(
        NAME fem_gpu_pageable_scalar_readback_contract
        COMMAND fem_gpu_pageable_scalar_readback_contract
    )
endif()

add_executable(fem_cuda_demag_robin_energy_contract tests/cuda_demag_robin_energy_contract.cpp)
add_test(NAME fem_cuda_demag_robin_energy_contract COMMAND fem_cuda_demag_robin_energy_contract)

add_executable(fem_cuda_demag_timing_contract tests/cuda_demag_timing_contract.cpp)
add_test(NAME fem_cuda_demag_timing_contract COMMAND fem_cuda_demag_timing_contract)

add_executable(
    fem_cuda_demag_field_only_contract
    tests/cuda_demag_field_only_contract.cpp
)
add_test(
    NAME fem_cuda_demag_field_only_contract
    COMMAND fem_cuda_demag_field_only_contract
)

add_executable(fem_adaptive_error_policy_contract tests/adaptive_error_policy_contract.cpp)
target_link_libraries(fem_adaptive_error_policy_contract PRIVATE fullmag_fem)
target_include_directories(fem_adaptive_error_policy_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_adaptive_error_policy_contract COMMAND fem_adaptive_error_policy_contract)

add_executable(
    fem_hypre_validation_policy_contract
    tests/hypre_validation_policy_contract.cpp
)
target_link_libraries(fem_hypre_validation_policy_contract PRIVATE fullmag_fem)
target_include_directories(fem_hypre_validation_policy_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(
    NAME fem_hypre_validation_policy_contract
    COMMAND fem_hypre_validation_policy_contract
)

add_executable(fem_cuda_periodic_demag_contract tests/cuda_periodic_demag_contract.cpp)
target_link_libraries(fem_cuda_periodic_demag_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_cuda_periodic_demag_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_cuda_periodic_demag_contract PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        target_link_libraries(fem_cuda_periodic_demag_contract PRIVATE CUDA::cudart)
    endif()
endif()
target_include_directories(fem_cuda_periodic_demag_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_cuda_periodic_demag_contract COMMAND fem_cuda_periodic_demag_contract)

add_executable(fem_cuda_periodic_exchange_contract tests/cuda_periodic_exchange_contract.cpp)
add_test(NAME fem_cuda_periodic_exchange_contract COMMAND fem_cuda_periodic_exchange_contract)

add_executable(fem_exchange_operator_contract tests/exchange_operator_contract.cpp)
target_link_libraries(fem_exchange_operator_contract PRIVATE fullmag_fem)
target_include_directories(fem_exchange_operator_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_exchange_operator_contract COMMAND fem_exchange_operator_contract)

add_executable(
    fem_gpu_relaxation_preconditioner_contract
    tests/gpu_relaxation_preconditioner_contract.cpp
)
target_link_libraries(fem_gpu_relaxation_preconditioner_contract PRIVATE fullmag_fem)
target_include_directories(fem_gpu_relaxation_preconditioner_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(
    NAME fem_gpu_relaxation_preconditioner_contract
    COMMAND fem_gpu_relaxation_preconditioner_contract
)

add_executable(
    fem_gpu_rk_attempt_control_packet_contract
    tests/gpu_rk_attempt_control_packet_contract.cpp
)
target_include_directories(fem_gpu_rk_attempt_control_packet_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(
    NAME fem_gpu_rk_attempt_control_packet_contract
    COMMAND fem_gpu_rk_attempt_control_packet_contract
)

add_executable(fem_transfer_audit tests/transfer_audit.cpp)
target_link_libraries(fem_transfer_audit PRIVATE fullmag_fem)
target_include_directories(fem_transfer_audit PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_transfer_audit COMMAND fem_transfer_audit)

function(add_fem_source_facade_contract target source)
    add_executable(${target} ${source})
    target_link_libraries(${target} PRIVATE fullmag_fem)
    if(target STREQUAL fem_poisson_airbox_modal_eigen_slepc_contract AND FULLMAG_USE_MFEM_STACK AND FULLMAG_FEM_WITH_SLEPC)
        # The modal contract performs a compile-time PetscReal precision
        # assertion; expose both PETSc and MPI include contracts to that test
        # target.  The PETSc imported target supplied by the managed stack
        # does not always carry mpi.h's include directory transitively.
        find_package(MPI REQUIRED COMPONENTS CXX)
        target_link_libraries(${target} PRIVATE MPI::MPI_CXX)
        # This target uses PETSc headers only for the compile-time PetscReal
        # precision assertion.  Linking PETSC::petsc here would pull its
        # optional libCEED/CUDA dependency into the CPU executable; the
        # production fullmag_fem shared library already owns the PETSc/SLEPc
        # runtime linkage.  Add the header contract explicitly instead.
        if(PETSc_INCLUDE_DIRS)
            target_include_directories(${target} PRIVATE ${PETSc_INCLUDE_DIRS})
        elseif(PETSc_INCLUDE_DIR)
            target_include_directories(${target} PRIVATE ${PETSc_INCLUDE_DIR})
        endif()
    endif()
    if(FULLMAG_ENABLE_CUDA)
        # The managed CPU image carries libCEED with CUDA-driver symbols.
        # Every source-facade contract links fullmag_fem, whose CUDA-enabled
        # shared library keeps those symbols in its dependency closure. Resolve
        # the real driver for every contract target, not only the modal target;
        # the helper rejects toolkit stubs through both the supplied path and
        # its canonical REALPATH, including a seeded CMake cache value.
        fullmag_find_cuda_driver_library(FULLMAG_CUDA_DRIVER_LIBRARY)
        target_link_libraries(${target} PRIVATE ${FULLMAG_CUDA_DRIVER_LIBRARY})
    endif()
    target_include_directories(${target} PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    add_test(NAME ${target} COMMAND ${target})
endfunction()

add_fem_source_facade_contract(
    fem_source_facade_contract
    tests/source_facade_contract.cpp
)
add_fem_source_facade_contract(
    fem_source_facade_gpu_state_contract
    tests/source_facade_gpu_state_contract.cpp
)
add_fem_source_facade_contract(
    fem_source_facade_gpu_rk_contract
    tests/source_facade_gpu_rk_contract.cpp
)
add_fem_source_facade_contract(
    fem_source_facade_cuda_kernels_contract
    tests/source_facade_cuda_kernels_contract.cpp
)
add_fem_source_facade_contract(
    fem_source_facade_export_progress_contract
    tests/source_facade_export_progress_contract.cpp
)
add_fem_source_facade_contract(
    fem_dependency_stack_contract
    tests/dependency_stack_contract.cpp
)
add_fem_source_facade_contract(
    fem_gpu_solver_docs_contract
    tests/gpu_solver_docs_contract.cpp
)
add_fem_source_facade_contract(
    fem_relaxation_source_contract
    tests/relaxation_source_contract.cpp
)
add_fem_source_facade_contract(
    fem_relaxation_energy_derivative_contract
    tests/relaxation_energy_derivative_contract.cpp
)
add_fem_source_facade_contract(
    fem_relaxation_operator_contract
    tests/relaxation_operator_contract.cpp
)
if(FULLMAG_USE_MFEM_STACK)
    add_fem_source_facade_contract(
        fem_pgbb_sphere_chord_contract
        tests/pgbb_sphere_chord_contract.cpp
    )
    add_fem_source_facade_contract(
        fem_ni_prism_pgbb_contract
        tests/ni_prism_pgbb_contract.cpp
    )
    # The source-contract runner builds targets by CTest name. Reuse the
    # r47 executable, fixture, stack definitions and CUDA linkage verbatim.
    add_custom_target(fem_ni_prism_poisson_probe)
    add_dependencies(fem_ni_prism_poisson_probe fem_ni_prism_pgbb_contract)
    add_test(NAME fem_ni_prism_poisson_probe COMMAND fem_ni_prism_pgbb_contract
        "${CMAKE_CURRENT_SOURCE_DIR}/tests/ni_prism_r47.txt" --poisson-probe)
    target_compile_definitions(fem_ni_prism_pgbb_contract PRIVATE
        FULLMAG_NI_PRISM_FIXTURE="${CMAKE_CURRENT_SOURCE_DIR}/tests/ni_prism_r47.txt"
    )
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_pgbb_sphere_chord_contract PRIVATE MFEM::mfem)
        target_link_libraries(fem_ni_prism_pgbb_contract PRIVATE MFEM::mfem)
        target_link_libraries(fem_relaxation_energy_derivative_contract PRIVATE MFEM::mfem)
        target_link_libraries(fem_relaxation_operator_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_relaxation_energy_derivative_contract PRIVATE mfem)
        target_link_libraries(fem_relaxation_operator_contract PRIVATE mfem)
        target_link_libraries(fem_pgbb_sphere_chord_contract PRIVATE mfem)
        target_link_libraries(fem_ni_prism_pgbb_contract PRIVATE mfem)
    endif()
endif()
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_relaxation_energy_derivative_contract PRIVATE CUDA::cudart)
    target_link_libraries(fem_relaxation_operator_contract PRIVATE CUDA::cudart)
    target_link_libraries(fem_pgbb_sphere_chord_contract PRIVATE CUDA::cudart)
    target_link_libraries(fem_ni_prism_pgbb_contract PRIVATE CUDA::cudart)
endif()
add_fem_source_facade_contract(
    fem_frequency_domain_contract
    tests/frequency_domain/frequency_domain_contract.cpp
)
# The source checks open repository-relative paths, including in out-of-tree CI builds.
set_tests_properties(fem_frequency_domain_contract PROPERTIES
    WORKING_DIRECTORY "${CMAKE_CURRENT_SOURCE_DIR}/../.."
)
add_fem_source_facade_contract(
    fem_bernstein_poisson_ras_contract
    tests/frequency_domain/bernstein_poisson_ras_contract.cpp
)
add_fem_source_facade_contract(
    fem_lagrange_p2_contract
    tests/lagrange_p2/lagrange_p2_contract.cpp
)
add_fem_source_facade_contract(
    fem_bernstein_poisson_fp32_contract
    tests/frequency_domain/bernstein_poisson_fp32_contract.cpp
)
add_fem_source_facade_contract(
    fem_bernstein_mixed_cycle_contract
    tests/frequency_domain/bernstein_mixed_cycle_contract.cpp
)
add_fem_source_facade_contract(
    fem_bernstein_two_level_contract
    tests/frequency_domain/bernstein_two_level_contract.cpp
)
add_fem_source_facade_contract(
    fem_bernstein_tangent_transfer_contract
    tests/frequency_domain/bernstein_tangent_transfer_contract.cpp
)
add_fem_source_facade_contract(
    fem_frequency_domain_checked_extent_contract
    tests/frequency_domain/checked_extent_test.cpp
)
add_fem_source_facade_contract(
    fem_mode_kinematics_contract
    tests/frequency_domain/mode_kinematics_test.cpp
)
add_fem_source_facade_contract(
    fem_linearized_dynamic_pencil_contract
    tests/frequency_domain/linearized_dynamic_pencil_test.cpp
)
add_fem_source_facade_contract(
    fem_real_frequency_rotated_pencil_contract
    tests/frequency_domain/real_frequency_rotated_pencil_test.cpp
)
add_fem_source_facade_contract(
    fem_operator_contract
    tests/frequency_domain/operator_contract_test.cpp
)
add_fem_source_facade_contract(
    fem_modal_eigen_contract
    tests/frequency_domain/modal_eigen_contract_test.cpp
)
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_FEM_WITH_SLEPC)
    add_executable(
        fem_dispersive_nep_contract
        tests/frequency_domain/dispersive_nep_contract.cpp
    )
    target_link_libraries(fem_dispersive_nep_contract PRIVATE fullmag_fem)
    target_include_directories(fem_dispersive_nep_contract PRIVATE
        ${CMAKE_SOURCE_DIR}/include ${CMAKE_CURRENT_SOURCE_DIR})
    add_test(NAME fem_dispersive_nep_contract COMMAND fem_dispersive_nep_contract)
    set_tests_properties(fem_dispersive_nep_contract PROPERTIES SKIP_RETURN_CODE 77)
endif()
add_executable(fem_modal_eigen_nodal_energy_hessian_contract
    tests/frequency_domain/nodal_energy_hessian_contract_test.cpp
)
add_test(NAME fem_modal_eigen_nodal_energy_hessian_contract
    COMMAND fem_modal_eigen_nodal_energy_hessian_contract
)
add_test(NAME fem_modal_eigen_poisson_iteration_policy_contract
    COMMAND $<TARGET_FILE:fem_modal_eigen_contract> --poisson-iteration-policy)
# Isolate the generic provider contract while preserving the full modal suite.
add_custom_target(fem_modal_eigen_generic_mass_refill_contract
    DEPENDS fem_modal_eigen_contract)
add_test(NAME fem_modal_eigen_generic_mass_refill_contract
    COMMAND $<TARGET_FILE:fem_modal_eigen_contract> --generic-mass-refill)
add_custom_target(fem_modal_eigen_floquet_count_contract
    DEPENDS fem_modal_eigen_contract)
add_test(NAME fem_modal_eigen_floquet_count_contract
    COMMAND $<TARGET_FILE:fem_modal_eigen_contract> --floquet-count-certificate)
add_custom_target(fem_modal_eigen_live_shift_configuration_contract
    DEPENDS fem_modal_eigen_contract)
add_test(NAME fem_modal_eigen_live_shift_configuration_contract
    COMMAND $<TARGET_FILE:fem_modal_eigen_contract> --floquet-live-shift-configuration)
add_custom_target(fem_modal_eigen_damping_admission_contract
    DEPENDS fem_modal_eigen_contract)
add_test(NAME fem_modal_eigen_damping_admission_contract
    COMMAND $<TARGET_FILE:fem_modal_eigen_contract> --modal-damping-admission)
add_custom_target(fem_modal_eigen_phase_convention_contract
    DEPENDS fem_modal_eigen_contract)
add_test(NAME fem_modal_eigen_phase_convention_contract
    COMMAND $<TARGET_FILE:fem_modal_eigen_contract> --modal-slepc-phase-convention)

add_fem_source_facade_contract(
    fem_poisson_airbox_eigen_oracle_contract
    tests/frequency_domain/poisson_airbox_eigen_oracle_test.cpp
)
add_fem_source_facade_contract(
    fem_poisson_airbox_modal_eigen_slepc_contract
    tests/frequency_domain/poisson_airbox_modal_eigen_slepc_test.cpp
)
add_fem_source_facade_contract(
    fem_poisson_airbox_real_split_cpu_contract
    tests/frequency_domain/poisson_airbox_real_split_cpu_test.cpp
)
add_fem_source_facade_contract(
    fem_poisson_airbox_schur_matshell_contract
    tests/frequency_domain/poisson_airbox_schur_matshell_test.cpp
)
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA AND FULLMAG_FEM_WITH_SLEPC)
    # Match the condition that adds modal_petsc_slepc.cpp to fullmag_fem.
    target_compile_definitions(
        fem_poisson_airbox_modal_eigen_slepc_contract
        PRIVATE FULLMAG_POISSON_AIRBOX_MODAL_GPU_AVAILABLE=1
    )
    if(WIN32)
        fullmag_validate_windows_modal()
    else()
        find_package(MPI REQUIRED COMPONENTS CXX)
    endif()
    add_executable(
        fem_gpu_petsc_slepc_runtime_contract
        tests/frequency_domain/gpu_petsc_slepc_runtime_test.cpp
    )
    target_link_libraries(
        fem_gpu_petsc_slepc_runtime_contract
        PRIVATE
            PETSC::petsc
            SLEPC::slepc
            MPI::MPI_CXX
    )
    add_test(
        NAME fem_gpu_petsc_slepc_runtime_contract
        COMMAND fem_gpu_petsc_slepc_runtime_contract
    )
    add_executable(
        fem_gpu_k0_modal_petsc_slepc_contract
        tests/frequency_domain/gpu_k0_modal_petsc_slepc_test.cpp
        tests/frequency_domain/gpu_projected_pencil_test.cu
        tests/frequency_domain/gpu_augmented_modal_pencil_contract.cpp
        tests/frequency_domain/gpu_floquet_modal_pencil_contract.cpp
    )
    target_link_libraries(
        fem_gpu_k0_modal_petsc_slepc_contract
        PRIVATE
            fullmag_fem
            CUDA::cudart
            PETSC::petsc
            SLEPC::slepc
            MPI::MPI_CXX
    )
    target_include_directories(
        fem_gpu_k0_modal_petsc_slepc_contract
        PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}
            ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    # This contract intentionally keeps several ~800 KiB diagnostics records
    # alive in distinct test functions. Release inlining can merge them into a
    # multi-megabyte main frame and overflow the standard container stack
    # before the GPU assertions run.
    target_compile_options(
        fem_gpu_k0_modal_petsc_slepc_contract
        PRIVATE
            $<$<COMPILE_LANG_AND_ID:CXX,GNU,Clang>:-fno-inline>
            $<$<COMPILE_LANG_AND_ID:CXX,MSVC>:/Ob0>
    )
    if(FULLMAG_FEM_CUDSS_SHIFT_SUPPORTED)
        target_link_libraries(fem_gpu_k0_modal_petsc_slepc_contract PRIVATE CUDA::cublas CUDA::cusolver)
        if(TARGET MFEM::mfem)
            target_link_libraries(fem_gpu_k0_modal_petsc_slepc_contract PRIVATE MFEM::mfem)
        else()
            target_link_libraries(fem_gpu_k0_modal_petsc_slepc_contract PRIVATE mfem)
        endif()
        target_compile_definitions(fem_gpu_k0_modal_petsc_slepc_contract
            PRIVATE FULLMAG_FEM_CUDSS_SHIFT_ENABLED=1)
        if(FULLMAG_FEM_CUPTI_TRACE_SUPPORTED)
            target_compile_definitions(fem_gpu_k0_modal_petsc_slepc_contract
                PRIVATE FULLMAG_FEM_CUDSS_TRACE_CONTRACT=1)
        endif()
    endif()
    add_test(
        NAME fem_gpu_k0_modal_petsc_slepc_contract
        COMMAND fem_gpu_k0_modal_petsc_slepc_contract
    )
    add_executable(
        fem_gpu_hypre_device_policy_contract
        tests/frequency_domain/gpu_hypre_device_policy_test.cpp
    )
    target_link_libraries(
        fem_gpu_hypre_device_policy_contract
        PRIVATE
            fullmag_fem
            PETSC::petsc
            SLEPC::slepc
            MPI::MPI_CXX
    )
    target_include_directories(
        fem_gpu_hypre_device_policy_contract
        PRIVATE
            ${CMAKE_CURRENT_SOURCE_DIR}
            ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    add_test(
        NAME fem_gpu_hypre_device_policy_contract
        COMMAND fem_gpu_hypre_device_policy_contract
    )
endif()
add_fem_source_facade_contract(
    fem_floquet_magnetic_operator_contract
    tests/frequency_domain/floquet_magnetic_operator_test.cpp
)
add_fem_source_facade_contract(
    fem_floquet_bloch_scalar_contract
    tests/frequency_domain/floquet_bloch_scalar_test.cpp
)
add_fem_source_facade_contract(
    fem_floquet_airbox_operator_contract
    tests/frequency_domain/floquet_airbox_operator_test.cpp
)
add_fem_source_facade_contract(
    fem_floquet_dynamic_demag_k_contract
    tests/frequency_domain/floquet_dynamic_demag_k_test.cpp
)
add_fem_source_facade_contract(
    fem_floquet_waveguide_demag_k_contract
    tests/frequency_domain/floquet_waveguide_demag_k_test.cpp
)
add_fem_source_facade_contract(
    fem_floquet_waveguide_cross_section_contract
    tests/frequency_domain/floquet_waveguide_cross_section_test.cpp
)
add_fem_source_facade_contract(
    fem_floquet_modal_solver_contract
    tests/frequency_domain/floquet_modal_solver_test.cpp
)
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_FEM_WITH_SLEPC)
    add_fem_source_facade_contract(
        fem_floquet_hill_contract
        tests/frequency_domain/floquet_hill_contract.cpp
    )
    target_link_libraries(fem_floquet_hill_contract PRIVATE
        PETSC::petsc SLEPC::slepc MPI::MPI_CXX
    )
    add_fem_source_facade_contract(
        fem_conservative_orbit_contract
        tests/frequency_domain/conservative_orbit_contract.cpp
    )
    target_link_libraries(fem_conservative_orbit_contract PRIVATE PETSC::petsc MPI::MPI_CXX)
    add_fem_source_facade_contract(
        fem_driven_orbit_contract
        tests/frequency_domain/driven_orbit_contract.cpp
    )
    target_link_libraries(fem_driven_orbit_contract PRIVATE PETSC::petsc MPI::MPI_CXX)
    add_fem_source_facade_contract(
        fem_autonomous_orbit_contract
        tests/frequency_domain/autonomous_orbit_contract.cpp
    )
    target_link_libraries(fem_autonomous_orbit_contract PRIVATE PETSC::petsc MPI::MPI_CXX)
    add_fem_source_facade_contract(
        fem_conservative_orbit_branch_contract
        tests/frequency_domain/conservative_orbit_branch_contract.cpp
    )
    add_fem_source_facade_contract(
        fem_conservative_orbit_abi_contract
        tests/frequency_domain/conservative_orbit_abi_contract.cpp
    )
    add_fem_source_facade_contract(
        fem_driven_orbit_abi_contract
        tests/frequency_domain/driven_orbit_abi_contract.cpp
    )
    add_fem_source_facade_contract(
        fem_autonomous_orbit_abi_contract
        tests/frequency_domain/autonomous_orbit_abi_contract.cpp
    )
    add_fem_source_facade_contract(
        fem_waveguide_orbit_abi_contract
        tests/frequency_domain/waveguide_orbit_abi_contract.cpp
    )
    add_fem_source_facade_contract(
        fem_waveguide_orbit_field_contract
        tests/frequency_domain/waveguide_orbit_field_contract.cpp
    )
    add_fem_source_facade_contract(
        fem_periodic_orbit_field_contract
        tests/frequency_domain/periodic_orbit_field_contract.cpp
    )
    # Docker DEV attests exactly one executable. Compile the same CTest
    # sources into that executable and isolate each PETSc/MPI lifetime in a
    # separate invocation. The ordinary standalone targets are unchanged.
    if(CMAKE_SYSTEM_NAME STREQUAL "Linux")
        if(FULLMAG_ENABLE_CUDA AND FULLMAG_ENABLE_FEM_GPU)
            # DEV requires a real device for this explicit target. It is not
            # part of a default CPU build on CUDA-capable build hosts.
            fullmag_find_cuda_driver_library(FULLMAG_CUDA_DRIVER_LIBRARY)
            add_executable(fem_gpu_nonlinear_contract EXCLUDE_FROM_ALL
                tests/frequency_domain/nonlinear_suite.cpp)
            target_compile_definitions(fem_gpu_nonlinear_contract PRIVATE
                FULLMAG_GPU_NONLINEAR_SUITE=1)
            foreach(case IN ITEMS gpu_orbit_field gpu_harmonic_balance gpu_driven_orbit
                    gpu_autonomous_orbit gpu_floquet_hill)
                add_library(fem_${case}_entry OBJECT EXCLUDE_FROM_ALL
                    tests/frequency_domain/${case}_contract.cpp)
                target_compile_definitions(fem_${case}_entry PRIVATE main=fem_${case}_main)
                target_include_directories(fem_${case}_entry PRIVATE
                    ${CMAKE_CURRENT_SOURCE_DIR} ${CMAKE_CURRENT_SOURCE_DIR}/include)
                target_link_libraries(fem_${case}_entry PRIVATE fullmag_fem
                    CUDA::cudart CUDA::cublas CUDA::cusolver MPI::MPI_CXX PETSC::petsc SLEPC::slepc)
                target_link_libraries(fem_gpu_nonlinear_contract PRIVATE fem_${case}_entry)
            endforeach()
            # The negative SPD fixture edits the assembled mass form in a
            # private test context. MFEM is a private dependency of fullmag_fem.
            if(TARGET MFEM::mfem)
                set(orbit_test_mfem MFEM::mfem)
            else()
                set(orbit_test_mfem mfem)
            endif()
            target_link_libraries(fem_gpu_orbit_field_entry PRIVATE ${orbit_test_mfem})
            target_link_libraries(fem_gpu_nonlinear_contract PRIVATE ${orbit_test_mfem})
            target_sources(fem_gpu_harmonic_balance_entry PRIVATE
                tests/frequency_domain/gpu_hbm_linearization.cu)
            target_sources(fem_gpu_driven_orbit_entry PRIVATE
                tests/frequency_domain/gpu_driven_linearization.cu)
            target_sources(fem_gpu_autonomous_orbit_entry PRIVATE
                tests/frequency_domain/gpu_autonomous_linearization.cu)
            target_link_libraries(fem_gpu_nonlinear_contract PRIVATE fullmag_fem
                CUDA::cudart CUDA::cublas CUDA::cusolver MPI::MPI_CXX
                PETSC::petsc SLEPC::slepc ${FULLMAG_CUDA_DRIVER_LIBRARY})
        endif()
        add_executable(fem_cpu_nonlinear_contract EXCLUDE_FROM_ALL
            tests/frequency_domain/nonlinear_suite.cpp)
        foreach(case IN ITEMS
                fem_conservative_orbit_contract
                fem_conservative_orbit_branch_contract
                fem_conservative_orbit_abi_contract
                fem_driven_orbit_contract
                fem_driven_orbit_abi_contract
                fem_autonomous_orbit_contract
                fem_autonomous_orbit_abi_contract
                fem_periodic_orbit_field_contract
                fem_waveguide_orbit_field_contract
                fem_waveguide_orbit_abi_contract
                fem_floquet_hill_contract
                fem_dispersive_nep_contract)
            get_target_property(case_source ${case} SOURCES)
            get_target_property(case_libraries ${case} LINK_LIBRARIES)
            get_target_property(case_includes ${case} INCLUDE_DIRECTORIES)
            add_library(${case}_entry OBJECT EXCLUDE_FROM_ALL ${case_source})
            target_compile_definitions(${case}_entry PRIVATE main=${case}_main)
            target_include_directories(${case}_entry PRIVATE ${case_includes})
            target_link_libraries(${case}_entry PRIVATE ${case_libraries})
            target_link_libraries(fem_cpu_nonlinear_contract PRIVATE
                ${case}_entry ${case_libraries})
        endforeach()
        # The GPU suite also gates the CPU consumers of shared continuation
        # and spectral checks. Each runs in a separate process, never as a
        # substitute for a CUDA test.
        if(TARGET fem_gpu_nonlinear_contract)
            target_link_libraries(fem_gpu_nonlinear_contract PRIVATE
                fem_driven_orbit_contract_entry fem_driven_orbit_abi_contract_entry
                fem_autonomous_orbit_contract_entry fem_autonomous_orbit_abi_contract_entry
                fem_floquet_hill_contract_entry)
        endif()
    endif()
    add_fem_source_facade_contract(
        fem_shifted_ksp_true_convergence_contract
        tests/frequency_domain/shifted_ksp_true_convergence_test.cpp
    )
    # This regression calls PETSc directly, including the production inline
    # convergence callback. The shared library's private linkage is insufficient.
    find_package(MPI REQUIRED COMPONENTS CXX)
    target_link_libraries(fem_shifted_ksp_true_convergence_contract PRIVATE
        PETSC::petsc MPI::MPI_CXX
    )
    # The isolated certified-recovery selectors use the real public PETSc API;
    # preserve the original full and mixed selectors as independent gates.
    target_link_libraries(fem_modal_eigen_contract PRIVATE PETSC::petsc MPI::MPI_CXX)
    add_custom_target(fem_modal_eigen_certified_recovery_mixed_contract
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME fem_modal_eigen_certified_recovery_mixed_contract
        COMMAND fem_modal_eigen_contract --floquet-certified-recovery-mixed)
    add_custom_target(fem_modal_eigen_certified_recovery_budget_contract
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME fem_modal_eigen_certified_recovery_budget_contract
        COMMAND fem_modal_eigen_contract --floquet-certified-recovery-budget)
    add_custom_target(fem_modal_eigen_certified_recovery_exact_threshold_contract
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME fem_modal_eigen_certified_recovery_exact_threshold_contract
        COMMAND fem_modal_eigen_contract --floquet-certified-recovery-exact-threshold)
    set_tests_properties(
        fem_modal_eigen_certified_recovery_mixed_contract
        fem_modal_eigen_certified_recovery_budget_contract
        fem_modal_eigen_certified_recovery_exact_threshold_contract
        PROPERTIES TIMEOUT 120)
    # Hard EPS errors quarantine PETSc/SLEPc for the remainder of that process.
    # Keep each expected failure probe in its own CTest process.
    add_custom_target(fem_modal_eigen_hard_ksp_opt_out_contract
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME fem_modal_eigen_hard_ksp_opt_out_contract
        COMMAND fem_modal_eigen_contract --floquet-hard-ksp-opt-out)
    add_custom_target(fem_modal_eigen_hard_ksp_nearest_contract
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME fem_modal_eigen_hard_ksp_nearest_contract
        COMMAND fem_modal_eigen_contract --floquet-hard-ksp-nearest)
    add_custom_target(fem_modal_eigen_hard_ksp_fresh_setup_fault_contract
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME fem_modal_eigen_hard_ksp_fresh_setup_fault_contract
        COMMAND fem_modal_eigen_contract --floquet-hard-ksp-fresh-setup-fault)
    add_custom_target(fem_modal_eigen_hard_ksp_window_contract
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME fem_modal_eigen_hard_ksp_window_contract
        COMMAND fem_modal_eigen_contract --floquet-hard-ksp-window)
    set_tests_properties(
        fem_modal_eigen_hard_ksp_opt_out_contract
        fem_modal_eigen_hard_ksp_nearest_contract
        fem_modal_eigen_hard_ksp_fresh_setup_fault_contract
        fem_modal_eigen_hard_ksp_window_contract
        PROPERTIES TIMEOUT 120)
    target_include_directories(fem_shifted_ksp_true_convergence_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/cpu/frequency_domain/modal
    )
    add_fem_source_facade_contract(
        fem_petsc_process_runtime_concurrency_contract
        tests/frequency_domain/petsc_process_runtime_concurrency_test.cpp
    )
    find_package(Threads REQUIRED)
    target_link_libraries(fem_petsc_process_runtime_concurrency_contract PRIVATE
        PETSC::petsc SLEPC::slepc MPI::MPI_CXX Threads::Threads
    )
    # The fixture owns MFEM vectors; private shared-library linkage does not
    # expose the inline MemoryManager symbols used by this executable.
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_petsc_process_runtime_concurrency_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_petsc_process_runtime_concurrency_contract PRIVATE mfem)
    endif()
    set_tests_properties(fem_petsc_process_runtime_concurrency_contract
        PROPERTIES TIMEOUT 120
    )
    add_custom_target(fem_petsc_process_runtime_quarantine_contract
        DEPENDS fem_petsc_process_runtime_concurrency_contract)
    add_test(NAME fem_petsc_process_runtime_quarantine_contract
        COMMAND fem_petsc_process_runtime_concurrency_contract --quarantine-admission)
    set_tests_properties(fem_petsc_process_runtime_quarantine_contract
        PROPERTIES TIMEOUT 120)
    add_custom_target(fem_floquet_forced_inner_failure_contract
        DEPENDS fem_floquet_modal_solver_contract)
    add_test(NAME fem_floquet_forced_inner_failure_contract
        COMMAND fem_floquet_modal_solver_contract --forced-inner-failure)
    # Exercise the inexact magnetic preconditioner specifically. The exact
    # augmented solve can legitimately converge in one Krylov iteration.
    set_tests_properties(fem_floquet_forced_inner_failure_contract
        PROPERTIES TIMEOUT 120 ENVIRONMENT "FULLMAG_FLOQUET_AUGMENTED_SHIFT=0")
    add_custom_target(modal_eigen_live_pc_apply_fault_quarantine
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME modal_eigen_live_pc_apply_fault_quarantine
        COMMAND fem_modal_eigen_contract --floquet-live-pc-apply-fault-quarantine-probe)
    set_tests_properties(modal_eigen_live_pc_apply_fault_quarantine
        PROPERTIES TIMEOUT 120)
    # A failed row restore quarantines PETSc; exercise it in its own process.
    add_custom_target(modal_eigen_borrowed_pmat_row_restore_fault_quarantine
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME modal_eigen_borrowed_pmat_row_restore_fault_quarantine
        COMMAND fem_modal_eigen_contract --floquet-borrowed-pmat-row-restore-fault-quarantine-probe)
    set_tests_properties(modal_eigen_borrowed_pmat_row_restore_fault_quarantine
        PROPERTIES TIMEOUT 120)
    add_custom_target(modal_eigen_borrowed_pmat_row_primary_cleanup_fault_quarantine
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME modal_eigen_borrowed_pmat_row_primary_cleanup_fault_quarantine
        COMMAND fem_modal_eigen_contract --floquet-borrowed-pmat-row-primary-cleanup-fault-quarantine-probe)
    set_tests_properties(modal_eigen_borrowed_pmat_row_primary_cleanup_fault_quarantine
        PROPERTIES TIMEOUT 120)
    # Genuine production backing-byte measurement runs in its own fault process.
    add_custom_target(modal_eigen_row_restore_production_phi_backing_bytes
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME modal_eigen_row_restore_production_phi_backing_bytes
        COMMAND fem_modal_eigen_contract --floquet-row-restore-production-phi-backing-bytes-probe)
    set_tests_properties(modal_eigen_row_restore_production_phi_backing_bytes
        PROPERTIES TIMEOUT 120)
    # Genuine production backing-byte measurement runs in its own fault process.
    add_custom_target(modal_eigen_row_primary_cleanup_production_phi_backing_bytes
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME modal_eigen_row_primary_cleanup_production_phi_backing_bytes
        COMMAND fem_modal_eigen_contract --floquet-row-primary-cleanup-production-phi-backing-bytes-probe)
    set_tests_properties(modal_eigen_row_primary_cleanup_production_phi_backing_bytes
        PROPERTIES TIMEOUT 120)
    add_custom_target(modal_eigen_borrowed_pmat_pattern_mismatch_fixture
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME modal_eigen_borrowed_pmat_pattern_mismatch_fixture
        COMMAND fem_modal_eigen_contract --floquet-borrowed-pmat-pattern-mismatch-fixture-probe)
    set_tests_properties(modal_eigen_borrowed_pmat_pattern_mismatch_fixture
        PROPERTIES TIMEOUT 120)
    # Count-unavailable selected-spectrum semantics, without GPU execution.
    add_custom_target(fem_poisson_airbox_selected_window_contract
        DEPENDS fem_poisson_airbox_modal_eigen_slepc_contract)
    add_test(NAME fem_poisson_airbox_selected_window_contract
        COMMAND $<TARGET_FILE:fem_poisson_airbox_modal_eigen_slepc_contract>)
    set_tests_properties(fem_poisson_airbox_selected_window_contract
        PROPERTIES TIMEOUT 180
        ENVIRONMENT "FULLMAG_N2_CW1_FOCUSED=1;FULLMAG_SKIP_GPU_TESTS=1")
    # Isolate vector transport from unrelated full-suite Floquet failures.
    add_custom_target(fem_modal_eigen_typed_cpu_transport_contract
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME fem_modal_eigen_typed_cpu_transport_contract
        COMMAND fem_modal_eigen_contract --typed-cpu-mode-transport)
    set_tests_properties(fem_modal_eigen_typed_cpu_transport_contract
        PROPERTIES TIMEOUT 120)
    # Run the public Gamma boundary independently without replacing the full suite.
    add_custom_target(fem_modal_eigen_gamma_admission_contract
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME fem_modal_eigen_gamma_admission_contract
        COMMAND fem_modal_eigen_contract --floquet-gamma-admission)
    set_tests_properties(fem_modal_eigen_gamma_admission_contract
        PROPERTIES TIMEOUT 120)
    # Independently exercise caller-owned real-split descriptors and residual certification.
    add_custom_target(fem_modal_eigen_mixed_dense_contract
        DEPENDS fem_modal_eigen_contract)
    add_test(NAME fem_modal_eigen_mixed_dense_contract
        COMMAND fem_modal_eigen_contract --floquet-shared-domain-mixed-dense-real-split)
    set_tests_properties(fem_modal_eigen_mixed_dense_contract
        PROPERTIES TIMEOUT 120)

endif()
add_fem_source_facade_contract(
    fem_poisson_airbox_shared_domain_contract
    tests/frequency_domain/poisson_airbox_shared_domain_test.cpp
)
add_fem_source_facade_contract(
    fem_mesh_symmetry_certificate_v6_contract
    tests/frequency_domain/mesh_symmetry_certificate_v6_test.cpp
)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_poisson_airbox_shared_domain_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_poisson_airbox_shared_domain_contract PRIVATE mfem)
    endif()
endif()
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_modal_eigen_contract PRIVATE MFEM::mfem)
        target_link_libraries(fem_floquet_bloch_scalar_contract PRIVATE MFEM::mfem)
        target_link_libraries(fem_floquet_magnetic_operator_contract PRIVATE MFEM::mfem)
        target_link_libraries(fem_floquet_airbox_operator_contract PRIVATE MFEM::mfem)
        target_link_libraries(fem_floquet_modal_solver_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_modal_eigen_contract PRIVATE mfem)
        target_link_libraries(fem_floquet_bloch_scalar_contract PRIVATE mfem)
        target_link_libraries(fem_floquet_magnetic_operator_contract PRIVATE mfem)
        target_link_libraries(fem_floquet_airbox_operator_contract PRIVATE mfem)
        target_link_libraries(fem_floquet_modal_solver_contract PRIVATE mfem)
    endif()
endif()
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_floquet_bloch_scalar_contract PRIVATE CUDA::cudart)
    target_link_libraries(fem_floquet_magnetic_operator_contract PRIVATE CUDA::cudart)
endif()
add_fem_source_facade_contract(
    fem_driven_response_contract
    tests/frequency_domain/driven_response_contract_test.cpp
)
add_fem_source_facade_contract(
    fem_driven_response_cudss_contract
    tests/frequency_domain/driven_response_cudss_contract.cpp
)
if(FULLMAG_FEM_CUDSS_SUPPORTED)
    target_compile_definitions(fem_driven_response_cudss_contract
        PRIVATE FULLMAG_FEM_CUDSS_DRIVEN_ENABLED=1)
    target_link_libraries(fem_driven_response_cudss_contract PRIVATE CUDA::cudart)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_driven_response_cudss_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_driven_response_cudss_contract PRIVATE mfem)
    endif()
endif()
add_fem_source_facade_contract(
    fem_window_partition_contract
    tests/frequency_domain/window_partition_test.cpp
)
add_fem_source_facade_contract(
    fem_mode_deduplication_contract
    tests/frequency_domain/mode_deduplication_test.cpp
)
add_fem_source_facade_contract(
    fem_contour_interval_solver_contract
    tests/frequency_domain/contour_interval_solver_test.cpp
)

add_executable(fem_dmi_weak_residual tests/dmi_weak_residual.cpp)
target_link_libraries(fem_dmi_weak_residual PRIVATE fullmag_fem)
target_include_directories(fem_dmi_weak_residual PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/include)
add_test(NAME fem_dmi_weak_residual COMMAND fem_dmi_weak_residual)

add_executable(fem_anisotropy_contract tests/anisotropy_contract.cpp)
target_link_libraries(fem_anisotropy_contract PRIVATE fullmag_fem)
target_include_directories(fem_anisotropy_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_anisotropy_contract COMMAND fem_anisotropy_contract)

add_executable(fem_exchange_contract tests/exchange_contract.cpp)
target_link_libraries(fem_exchange_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_exchange_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_exchange_contract PRIVATE mfem)
    endif()
endif()
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_exchange_contract PRIVATE CUDA::cusparse)
endif()
target_include_directories(fem_exchange_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_exchange_contract COMMAND fem_exchange_contract)

add_executable(fem_mixed_p1_contract tests/fem_mixed_p1_contract.cpp)
target_link_libraries(fem_mixed_p1_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_mixed_p1_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_mixed_p1_contract PRIVATE mfem)
    endif()
endif()
target_include_directories(fem_mixed_p1_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_mixed_p1_contract COMMAND fem_mixed_p1_contract)

add_executable(fem_effective_field_contract tests/effective_field_contract.cpp)
target_link_libraries(fem_effective_field_contract PRIVATE fullmag_fem)
target_include_directories(fem_effective_field_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_effective_field_contract COMMAND fem_effective_field_contract)

add_executable(fem_zeeman_contract tests/zeeman_contract.cpp)
target_link_libraries(fem_zeeman_contract PRIVATE fullmag_fem)
target_include_directories(fem_zeeman_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_zeeman_contract COMMAND fem_zeeman_contract)

add_executable(fem_oersted_contract tests/oersted_contract.cpp)
target_link_libraries(fem_oersted_contract PRIVATE fullmag_fem)
target_include_directories(fem_oersted_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_oersted_contract COMMAND fem_oersted_contract)

add_executable(fem_thermal_brown_contract tests/thermal_brown_contract.cpp)
target_link_libraries(fem_thermal_brown_contract PRIVATE fullmag_fem)
if(FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_thermal_brown_contract PRIVATE CUDA::cudart)
endif()
target_include_directories(fem_thermal_brown_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/include
)
add_test(NAME fem_thermal_brown_contract COMMAND fem_thermal_brown_contract)

add_executable(fem_thermal_brown_statistics tests/thermal_brown_contract_statistics.cpp)
target_include_directories(fem_thermal_brown_statistics PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR} ${CMAKE_CURRENT_SOURCE_DIR}/include ${CMAKE_SOURCE_DIR}/include)
target_link_libraries(fem_thermal_brown_statistics PRIVATE fullmag_fem)
add_test(NAME fem_thermal_brown_statistics COMMAND fem_thermal_brown_statistics)
if(FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_thermal_brown_statistics PRIVATE CUDA::cudart)
    add_test(NAME fem_thermal_brown_statistics_gpu COMMAND fem_thermal_brown_statistics --gpu)
endif()

add_executable(fem_stt_contract tests/stt_contract.cpp)
target_link_libraries(fem_stt_contract PRIVATE fullmag_fem)
target_include_directories(fem_stt_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_stt_contract COMMAND fem_stt_contract)

add_executable(fem_magnetoelastic_contract tests/magnetoelastic_contract.cpp)
target_link_libraries(fem_magnetoelastic_contract PRIVATE fullmag_fem)
target_include_directories(fem_magnetoelastic_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_magnetoelastic_contract COMMAND fem_magnetoelastic_contract)

add_executable(fem_dmi_contract tests/dmi_contract.cpp)
target_link_libraries(fem_dmi_contract PRIVATE fullmag_fem)
target_include_directories(fem_dmi_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_dmi_contract COMMAND fem_dmi_contract)

add_executable(fem_curvilinear_dmi_contract tests/curvilinear_dmi_contract.cpp)
target_link_libraries(fem_curvilinear_dmi_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_curvilinear_dmi_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_curvilinear_dmi_contract PRIVATE mfem)
    endif()
endif()
if(FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_curvilinear_dmi_contract PRIVATE CUDA::cudart)
endif()
target_include_directories(fem_curvilinear_dmi_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_curvilinear_dmi_contract COMMAND fem_curvilinear_dmi_contract)

add_executable(fem_exchange_vdw_contract tests/exchange_vdw_contract.cpp)
target_link_libraries(fem_exchange_vdw_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_exchange_vdw_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_exchange_vdw_contract PRIVATE mfem)
    endif()
endif()
if(FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_exchange_vdw_contract PRIVATE CUDA::cudart)
endif()
target_include_directories(fem_exchange_vdw_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_exchange_vdw_contract COMMAND fem_exchange_vdw_contract)

add_executable(fem_llb_cuda_contract tests/llb_cuda_contract.cpp)
target_link_libraries(fem_llb_cuda_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_llb_cuda_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_llb_cuda_contract PRIVATE mfem)
    endif()
endif()
if(FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_llb_cuda_contract PRIVATE CUDA::cudart)
endif()
target_include_directories(fem_llb_cuda_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_llb_cuda_contract COMMAND fem_llb_cuda_contract)

if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA)
    add_executable(fem_cuda_csr_dmi_prism_contract tests/cuda_csr_dmi_prism_contract.cpp)
    target_link_libraries(fem_cuda_csr_dmi_prism_contract PRIVATE fullmag_fem CUDA::cudart)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_cuda_csr_dmi_prism_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_cuda_csr_dmi_prism_contract PRIVATE mfem)
    endif()
    target_include_directories(fem_cuda_csr_dmi_prism_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    add_test(
        NAME fem_cuda_csr_dmi_prism_contract
        COMMAND fem_cuda_csr_dmi_prism_contract
    )

    add_executable(fem_pure_prism_p2_gpu_contract tests/fem_pure_prism_p2_gpu_contract.cpp)
    target_link_libraries(fem_pure_prism_p2_gpu_contract PRIVATE fullmag_fem CUDA::cudart)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_pure_prism_p2_gpu_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_pure_prism_p2_gpu_contract PRIVATE mfem)
    endif()
    target_include_directories(fem_pure_prism_p2_gpu_contract PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
        ${CMAKE_CURRENT_SOURCE_DIR}/include
    )
    add_test(
        NAME fem_pure_prism_p2_gpu_contract
        COMMAND fem_pure_prism_p2_gpu_contract
    )
endif()

add_executable(
    fem_rotated_dmi_absolute_scale_contract
    tests/rotated_dmi_absolute_scale_contract.cpp
)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(
        fem_rotated_dmi_absolute_scale_contract PRIVATE
        -Wall -Wextra -Wpedantic -Werror
    )
endif()
add_test(
    NAME fem_rotated_dmi_absolute_scale_contract
    COMMAND fem_rotated_dmi_absolute_scale_contract
)

add_executable(fem_llg_rhs_contract tests/llg_rhs_contract.cpp)
target_link_libraries(fem_llg_rhs_contract PRIVATE fullmag_fem)
target_include_directories(fem_llg_rhs_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_llg_rhs_contract COMMAND fem_llg_rhs_contract)

add_executable(fem_adaptive_dt_contract tests/adaptive_dt_contract.cpp)
target_link_libraries(fem_adaptive_dt_contract PRIVATE fullmag_fem)
target_include_directories(fem_adaptive_dt_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_adaptive_dt_contract COMMAND fem_adaptive_dt_contract)

add_executable(fem_llg_profile_contract tests/llg_profile_contract.cpp)
target_link_libraries(fem_llg_profile_contract PRIVATE fullmag_fem)
target_include_directories(fem_llg_profile_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR} ${CMAKE_CURRENT_SOURCE_DIR}/include ${CMAKE_SOURCE_DIR}/include)
if(FULLMAG_USE_MFEM_STACK)
    target_compile_definitions(fem_llg_profile_contract PRIVATE FULLMAG_FEM_PROFILE_MFEM=1)
endif()
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA AND FULLMAG_ENABLE_FEM_GPU)
    target_link_libraries(fem_llg_profile_contract PRIVATE CUDA::cudart)
    target_compile_definitions(fem_llg_profile_contract PRIVATE FULLMAG_FEM_PROFILE_CUDA=1)
endif()
add_test(NAME fem_llg_profile_cpu COMMAND fem_llg_profile_contract --cpu)
add_test(NAME fem_llg_profile_gpu COMMAND fem_llg_profile_contract --gpu)
set_tests_properties(fem_llg_profile_cpu fem_llg_profile_gpu PROPERTIES
    SKIP_RETURN_CODE 77 TIMEOUT 120 RUN_SERIAL TRUE)

add_executable(fem_llg_thread_replay_contract tests/llg_thread_replay_contract.cpp)
target_link_libraries(fem_llg_thread_replay_contract PRIVATE fullmag_fem)
target_include_directories(fem_llg_thread_replay_contract PRIVATE
    ${CMAKE_SOURCE_DIR}/include
)
if(FULLMAG_USE_MFEM_STACK AND MFEM_USE_OPENMP)
    target_link_libraries(fem_llg_thread_replay_contract PRIVATE OpenMP::OpenMP_CXX)
    target_compile_definitions(fem_llg_thread_replay_contract PRIVATE FULLMAG_FEM_EXPECTS_OPENMP=1)
endif()
add_test(NAME fem_llg_thread_replay_contract COMMAND fem_llg_thread_replay_contract)
set_tests_properties(fem_llg_thread_replay_contract PROPERTIES SKIP_RETURN_CODE 77)

add_executable(fem_rk_explicit_contract tests/rk_explicit_contract.cpp)
target_link_libraries(fem_rk_explicit_contract PRIVATE fullmag_fem)
target_include_directories(fem_rk_explicit_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_rk_explicit_contract COMMAND fem_rk_explicit_contract)

add_executable(
    fem_rk_transaction_fault_injection_contract
    tests/rk_transaction_fault_injection_contract.cpp
)
target_link_libraries(fem_rk_transaction_fault_injection_contract PRIVATE fullmag_fem)
target_include_directories(fem_rk_transaction_fault_injection_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(
    NAME fem_rk_transaction_fault_injection_contract
    COMMAND fem_rk_transaction_fault_injection_contract
)

add_executable(
    fem_llg_time_domain_qualification
    tests/llg_time_domain_qualification.cpp
)
target_link_libraries(fem_llg_time_domain_qualification PRIVATE fullmag_fem)
target_include_directories(fem_llg_time_domain_qualification PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
if(FULLMAG_USE_MFEM_STACK)
    add_custom_target(fem_accepted_control_checkpoint_cpu DEPENDS fem_llg_time_domain_qualification)
    add_test(NAME fem_accepted_control_checkpoint_cpu
        COMMAND fem_llg_time_domain_qualification accepted-control-cpu)
endif()

add_executable(fem_heun_step_contract tests/heun_step_contract.cpp)
target_link_libraries(fem_heun_step_contract PRIVATE fullmag_fem)
target_include_directories(fem_heun_step_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_heun_step_contract COMMAND fem_heun_step_contract)

add_executable(fem_frozen_spins_contract tests/frozen_spins_contract.cpp)
target_link_libraries(fem_frozen_spins_contract PRIVATE fullmag_fem)
target_include_directories(fem_frozen_spins_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_frozen_spins_contract COMMAND fem_frozen_spins_contract)

add_executable(fem_cpu_threads_contract tests/cpu_threads_contract.cpp)
target_link_libraries(fem_cpu_threads_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK AND MFEM_USE_OPENMP)
    target_link_libraries(fem_cpu_threads_contract PRIVATE OpenMP::OpenMP_CXX)
    target_compile_definitions(fem_cpu_threads_contract PRIVATE FULLMAG_FEM_EXPECTS_OPENMP=1)
endif()
target_include_directories(fem_cpu_threads_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_cpu_threads_contract COMMAND fem_cpu_threads_contract)

add_executable(fem_availability_contract tests/availability_contract.cpp)
target_link_libraries(fem_availability_contract PRIVATE fullmag_fem)
target_include_directories(fem_availability_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_availability_contract COMMAND fem_availability_contract)

add_executable(fem_interrupt_contract tests/interrupt_contract.cpp)
target_link_libraries(fem_interrupt_contract PRIVATE fullmag_fem)
target_include_directories(fem_interrupt_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_interrupt_contract COMMAND fem_interrupt_contract)

add_executable(fem_mfem_device_contract tests/mfem_device_contract.cpp)
target_link_libraries(fem_mfem_device_contract PRIVATE fullmag_fem)
target_include_directories(fem_mfem_device_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_mfem_device_contract COMMAND fem_mfem_device_contract)

add_executable(fem_gpu_state_runtime_contract tests/gpu_state_runtime_contract.cpp)
target_link_libraries(fem_gpu_state_runtime_contract PRIVATE fullmag_fem)
target_include_directories(fem_gpu_state_runtime_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_gpu_state_runtime_contract COMMAND fem_gpu_state_runtime_contract)

add_executable(
    fem_gpu_execution_receipt_contract
    tests/gpu_execution_receipt_contract.cpp
)
target_link_libraries(fem_gpu_execution_receipt_contract PRIVATE fullmag_fem)
target_include_directories(fem_gpu_execution_receipt_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(
    NAME fem_gpu_execution_receipt_contract
    COMMAND fem_gpu_execution_receipt_contract
)

add_executable(
    fem_gpu_performance_snapshot_contract
    tests/gpu_performance_snapshot_contract.cpp
)
target_link_libraries(fem_gpu_performance_snapshot_contract PRIVATE fullmag_fem)
target_include_directories(fem_gpu_performance_snapshot_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/native/include
)
add_test(
    NAME fem_gpu_performance_snapshot_contract
    COMMAND fem_gpu_performance_snapshot_contract
)

add_executable(
    fem_gpu_strict_execution_contract
    tests/gpu_strict_execution_contract.cpp
)
target_link_libraries(fem_gpu_strict_execution_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_gpu_strict_execution_contract PRIVATE CUDA::cudart)
endif()
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_gpu_strict_execution_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_gpu_strict_execution_contract PRIVATE mfem)
    endif()
endif()
if(FULLMAG_FEM_CUDSS_SUPPORTED)
    target_compile_definitions(fem_gpu_strict_execution_contract
        PRIVATE FULLMAG_FEM_CUDSS_POISSON_ENABLED=1)
endif()
target_include_directories(fem_gpu_strict_execution_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_SOURCE_DIR}/native/include
)
add_test(
    NAME fem_gpu_strict_execution_contract
    COMMAND fem_gpu_strict_execution_contract
)

# Memory preflight of the opt-in cuDSS Poisson solve (docs/physics/0997). The
# budget arithmetic always runs; the factorization part needs cuDSS and a GPU.
add_executable(
    fem_cudss_poisson_budget_contract
    tests/cudss_poisson_budget_contract.cpp
)
target_link_libraries(fem_cudss_poisson_budget_contract PRIVATE fullmag_fem)
target_include_directories(fem_cudss_poisson_budget_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}
)
if(FULLMAG_FEM_CUDSS_SUPPORTED)
    target_compile_definitions(fem_cudss_poisson_budget_contract
        PRIVATE FULLMAG_FEM_CUDSS_POISSON_ENABLED=1)
    target_link_libraries(fem_cudss_poisson_budget_contract PRIVATE CUDA::cudart)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_cudss_poisson_budget_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_cudss_poisson_budget_contract PRIVATE mfem)
    endif()
    if(MFEM_USE_MPI)
        target_link_libraries(fem_cudss_poisson_budget_contract PRIVATE MPI::MPI_CXX)
    endif()
endif()
add_test(
    NAME fem_cudss_poisson_budget_contract
    COMMAND fem_cudss_poisson_budget_contract
)

add_executable(
    fem_hypre_pcg_graph_contract
    tests/hypre_pcg_graph_contract.cpp
)
target_link_libraries(fem_hypre_pcg_graph_contract PRIVATE fullmag_fem)
target_include_directories(fem_hypre_pcg_graph_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}
)
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_hypre_pcg_graph_contract PRIVATE CUDA::cudart)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_hypre_pcg_graph_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_hypre_pcg_graph_contract PRIVATE mfem)
    endif()
    if(MFEM_USE_MPI)
        target_link_libraries(fem_hypre_pcg_graph_contract PRIVATE MPI::MPI_CXX)
    endif()
endif()
add_test(
    NAME fem_hypre_pcg_graph_contract
    COMMAND fem_hypre_pcg_graph_contract
)

add_executable(fem_state_io_contract tests/state_io_contract.cpp)
target_link_libraries(fem_state_io_contract PRIVATE fullmag_fem)
target_include_directories(fem_state_io_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_state_io_contract COMMAND fem_state_io_contract)
add_test(NAME fem_torque_observable_contract COMMAND fem_state_io_contract --torque-only)

add_executable(fem_snapshot_contract tests/snapshot_contract.cpp)
target_link_libraries(fem_snapshot_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK AND FULLMAG_ENABLE_CUDA)
    target_link_libraries(fem_snapshot_contract PRIVATE CUDA::cudart)
endif()
target_include_directories(fem_snapshot_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_snapshot_contract COMMAND fem_snapshot_contract)

add_executable(fem_mfem_context_contract tests/mfem_context_contract.cpp)
target_link_libraries(fem_mfem_context_contract PRIVATE fullmag_fem)
target_include_directories(fem_mfem_context_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_mfem_context_contract COMMAND fem_mfem_context_contract)

add_executable(fem_step_metrics_contract tests/step_metrics_contract.cpp)
target_link_libraries(fem_step_metrics_contract PRIVATE fullmag_fem)
target_include_directories(fem_step_metrics_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_step_metrics_contract COMMAND fem_step_metrics_contract)

add_executable(fem_stage_completion_contract tests/stage_completion_contract.cpp)
target_link_libraries(fem_stage_completion_contract PRIVATE fullmag_fem)
target_include_directories(fem_stage_completion_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_stage_completion_contract COMMAND fem_stage_completion_contract)

add_executable(fem_field_refresh_contract tests/field_refresh_contract.cpp)
target_link_libraries(fem_field_refresh_contract PRIVATE fullmag_fem)
target_include_directories(fem_field_refresh_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_field_refresh_contract COMMAND fem_field_refresh_contract)

add_executable(fem_aos_field_contract tests/aos_field_contract.cpp)
target_link_libraries(fem_aos_field_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_aos_field_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_aos_field_contract PRIVATE mfem)
    endif()
endif()
target_include_directories(fem_aos_field_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_aos_field_contract COMMAND fem_aos_field_contract)

add_executable(fem_mesh_contract tests/fem_mesh_contract.cpp)
target_link_libraries(fem_mesh_contract PRIVATE fullmag_fem)
target_include_directories(fem_mesh_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_mesh_contract COMMAND fem_mesh_contract)

add_executable(fem_plan_fields_contract tests/fem_plan_fields_contract.cpp)
target_link_libraries(fem_plan_fields_contract PRIVATE fullmag_fem)
target_include_directories(fem_plan_fields_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_plan_fields_contract COMMAND fem_plan_fields_contract)

add_executable(fem_state_contract tests/fem_state_contract.cpp)
target_link_libraries(fem_state_contract PRIVATE fullmag_fem)
target_include_directories(fem_state_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_state_contract COMMAND fem_state_contract)

add_executable(fem_material_fields_contract tests/fem_material_fields_contract.cpp)
target_link_libraries(fem_material_fields_contract PRIVATE fullmag_fem)
target_include_directories(fem_material_fields_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_material_fields_contract COMMAND fem_material_fields_contract)

add_executable(fem_element_dg0_workflow_contract tests/element_dg0_workflow_contract.cpp)
target_link_libraries(fem_element_dg0_workflow_contract PRIVATE fullmag_fem)
target_include_directories(fem_element_dg0_workflow_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_element_dg0_workflow_contract COMMAND fem_element_dg0_workflow_contract)
add_test(NAME fem_element_dg0_average_contract
    COMMAND fem_element_dg0_workflow_contract --object-averages-only)

add_executable(
    fem_element_quadrature_material_contract
    tests/fem_element_quadrature_material_contract.cpp
)
target_link_libraries(fem_element_quadrature_material_contract PRIVATE fullmag_fem)
target_include_directories(fem_element_quadrature_material_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_element_quadrature_material_contract COMMAND fem_element_quadrature_material_contract)

add_executable(
    fem_zeeman_element_quadrature_contract
    tests/fem_zeeman_element_quadrature_contract.cpp
)
target_link_libraries(fem_zeeman_element_quadrature_contract PRIVATE fullmag_fem)
target_include_directories(fem_zeeman_element_quadrature_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_zeeman_element_quadrature_contract COMMAND fem_zeeman_element_quadrature_contract)

add_executable(
    fem_material_runtime_zeeman_contract
    tests/fem_material_runtime_zeeman_contract.cpp
)
target_link_libraries(fem_material_runtime_zeeman_contract PRIVATE fullmag_fem)
target_include_directories(fem_material_runtime_zeeman_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_material_runtime_zeeman_contract COMMAND fem_material_runtime_zeeman_contract)

add_executable(
    fem_uniaxial_element_quadrature_contract
    tests/fem_uniaxial_element_quadrature_contract.cpp
)
target_link_libraries(fem_uniaxial_element_quadrature_contract PRIVATE fullmag_fem)
target_include_directories(fem_uniaxial_element_quadrature_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_uniaxial_element_quadrature_contract COMMAND fem_uniaxial_element_quadrature_contract)

add_executable(
    fem_material_runtime_uniaxial_contract
    tests/fem_material_runtime_uniaxial_contract.cpp
)
target_link_libraries(fem_material_runtime_uniaxial_contract PRIVATE fullmag_fem)
target_include_directories(fem_material_runtime_uniaxial_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_material_runtime_uniaxial_contract COMMAND fem_material_runtime_uniaxial_contract)

add_executable(
    fem_cubic_element_quadrature_contract
    tests/fem_cubic_element_quadrature_contract.cpp
)
target_link_libraries(fem_cubic_element_quadrature_contract PRIVATE fullmag_fem)
target_include_directories(fem_cubic_element_quadrature_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_cubic_element_quadrature_contract COMMAND fem_cubic_element_quadrature_contract)

add_executable(
    fem_material_runtime_cubic_contract
    tests/fem_material_runtime_cubic_contract.cpp
)
target_link_libraries(fem_material_runtime_cubic_contract PRIVATE fullmag_fem)
target_include_directories(fem_material_runtime_cubic_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_material_runtime_cubic_contract COMMAND fem_material_runtime_cubic_contract)

add_executable(fem_field_buffers_contract tests/fem_field_buffers_contract.cpp)
target_link_libraries(fem_field_buffers_contract PRIVATE fullmag_fem)
target_include_directories(fem_field_buffers_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_field_buffers_contract COMMAND fem_field_buffers_contract)

add_executable(fem_demag_poisson_contract
    tests/demag_poisson_contract.cpp
    tests/regional_marker_map_contract.cpp
)
target_link_libraries(fem_demag_poisson_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    target_sources(fem_demag_poisson_contract PRIVATE tests/charge_transport_abi_contract.cpp
        tests/steady_transport_abi_contract.cpp tests/fem_mixed_p1_contract.cpp)
    target_compile_definitions(fem_demag_poisson_contract PRIVATE FULLMAG_EMBED_CHARGE_TRANSPORT_CONTRACT=1
        FULLMAG_EMBED_STEADY_TRANSPORT_CONTRACT=1 FULLMAG_EMBED_MIXED_MARKER_CONTRACT=1)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_demag_poisson_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_demag_poisson_contract PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        target_link_libraries(fem_demag_poisson_contract PRIVATE CUDA::cudart)
    endif()
endif()
target_include_directories(fem_demag_poisson_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_demag_poisson_contract COMMAND fem_demag_poisson_contract)

add_executable(
    fem_demag_delta_potential_contract
    tests/demag_delta_potential_contract.cpp
)
add_test(
    NAME fem_demag_delta_potential_contract
    COMMAND fem_demag_delta_potential_contract
)

add_executable(fem_demag_fem_bem_contract tests/demag_fem_bem_contract.cpp)
target_link_libraries(fem_demag_fem_bem_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_demag_fem_bem_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_demag_fem_bem_contract PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        target_link_libraries(fem_demag_fem_bem_contract PRIVATE CUDA::cudart)
    endif()
endif()
target_include_directories(fem_demag_fem_bem_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_demag_fem_bem_contract COMMAND fem_demag_fem_bem_contract)

add_executable(fem_demag_fem_bem_gpu_contract tests/demag_fem_bem_gpu_contract.cpp)
target_link_libraries(fem_demag_fem_bem_gpu_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_demag_fem_bem_gpu_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_demag_fem_bem_gpu_contract PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        target_link_libraries(fem_demag_fem_bem_gpu_contract PRIVATE CUDA::cudart)
    endif()
endif()
target_include_directories(fem_demag_fem_bem_gpu_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_demag_fem_bem_gpu_contract COMMAND fem_demag_fem_bem_gpu_contract)

add_executable(fem_demag_contract tests/demag_contract.cpp)
target_link_libraries(fem_demag_contract PRIVATE fullmag_fem)
target_include_directories(fem_demag_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_demag_contract COMMAND fem_demag_contract)

add_executable(fem_interaction_docs_contract tests/interaction_docs_contract.cpp)
target_link_libraries(fem_interaction_docs_contract PRIVATE fullmag_fem)
target_include_directories(fem_interaction_docs_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
)
add_test(NAME fem_interaction_docs_contract COMMAND fem_interaction_docs_contract)

add_executable(fem_contract_validation tests/contract_validation.cpp)
target_link_libraries(fem_contract_validation PRIVATE fullmag_fem)
target_include_directories(fem_contract_validation PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/include)
add_test(NAME fem_contract_validation COMMAND fem_contract_validation)

add_executable(fem_mtj_interfaces_variational_fd_test tests/fem_mtj_interfaces_variational_fd_test.cpp)
target_link_libraries(fem_mtj_interfaces_variational_fd_test PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_mtj_interfaces_variational_fd_test PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_mtj_interfaces_variational_fd_test PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        fullmag_find_cuda_driver_library(FULLMAG_CUDA_DRIVER_LIBRARY)
        target_link_libraries(fem_mtj_interfaces_variational_fd_test PRIVATE
            CUDA::cudart ${FULLMAG_CUDA_DRIVER_LIBRARY})
    endif()
endif()
target_include_directories(fem_mtj_interfaces_variational_fd_test PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/include
)
add_test(NAME fem_mtj_interfaces_variational_fd_test COMMAND fem_mtj_interfaces_variational_fd_test)
set_tests_properties(fem_mtj_interfaces_variational_fd_test PROPERTIES SKIP_RETURN_CODE 77)

add_executable(fem_mtj_tunnel_barrier_robin_contract tests/mtj_tunnel_barrier_robin_contract.cpp)
target_link_libraries(fem_mtj_tunnel_barrier_robin_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_mtj_tunnel_barrier_robin_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_mtj_tunnel_barrier_robin_contract PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        fullmag_find_cuda_driver_library(FULLMAG_CUDA_DRIVER_LIBRARY)
        target_link_libraries(fem_mtj_tunnel_barrier_robin_contract PRIVATE
            CUDA::cudart ${FULLMAG_CUDA_DRIVER_LIBRARY})
    endif()
endif()
target_include_directories(fem_mtj_tunnel_barrier_robin_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/include
)
add_test(NAME fem_mtj_tunnel_barrier_robin_contract COMMAND fem_mtj_tunnel_barrier_robin_contract)

add_executable(fem_tier2_spin_transport_contract tests/tier2_spin_transport_contract.cpp)
target_link_libraries(fem_tier2_spin_transport_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_tier2_spin_transport_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_tier2_spin_transport_contract PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        fullmag_find_cuda_driver_library(FULLMAG_CUDA_DRIVER_LIBRARY)
        target_link_libraries(fem_tier2_spin_transport_contract PRIVATE
            CUDA::cudart ${FULLMAG_CUDA_DRIVER_LIBRARY})
    endif()
endif()
target_include_directories(fem_tier2_spin_transport_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/include
)
add_test(NAME fem_tier2_spin_transport_contract COMMAND fem_tier2_spin_transport_contract)

add_executable(fem_mtj_interface_stt_contract tests/mtj_interface_stt_contract.cpp)
target_link_libraries(fem_mtj_interface_stt_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_mtj_interface_stt_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_mtj_interface_stt_contract PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        fullmag_find_cuda_driver_library(FULLMAG_CUDA_DRIVER_LIBRARY)
        target_link_libraries(fem_mtj_interface_stt_contract PRIVATE
            CUDA::cudart ${FULLMAG_CUDA_DRIVER_LIBRARY})
    endif()
endif()
target_include_directories(fem_mtj_interface_stt_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/include
)
add_test(NAME fem_mtj_interface_stt_contract COMMAND fem_mtj_interface_stt_contract)

add_executable(fem_mtj_circuit_oersted_contract tests/mtj_circuit_oersted_contract.cpp)
target_link_libraries(fem_mtj_circuit_oersted_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_mtj_circuit_oersted_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_mtj_circuit_oersted_contract PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        fullmag_find_cuda_driver_library(FULLMAG_CUDA_DRIVER_LIBRARY)
        target_link_libraries(fem_mtj_circuit_oersted_contract PRIVATE
            CUDA::cudart ${FULLMAG_CUDA_DRIVER_LIBRARY})
    endif()
endif()
target_include_directories(fem_mtj_circuit_oersted_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/include
)
add_test(NAME fem_mtj_circuit_oersted_contract COMMAND fem_mtj_circuit_oersted_contract)

add_executable(fem_mtj_split_demag_contract tests/fem_mtj_split_demag_contract.cpp)
target_link_libraries(fem_mtj_split_demag_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_mtj_split_demag_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_mtj_split_demag_contract PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        fullmag_find_cuda_driver_library(FULLMAG_CUDA_DRIVER_LIBRARY)
        target_link_libraries(fem_mtj_split_demag_contract PRIVATE
            CUDA::cudart ${FULLMAG_CUDA_DRIVER_LIBRARY})
    endif()
endif()
target_include_directories(fem_mtj_split_demag_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/include
)
add_test(NAME fem_mtj_split_demag_contract COMMAND fem_mtj_split_demag_contract)

add_executable(fem_mtj_gpu_zero_warm_transfer_test tests/fem_mtj_gpu_zero_warm_transfer_test.cpp)
target_link_libraries(fem_mtj_gpu_zero_warm_transfer_test PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_mtj_gpu_zero_warm_transfer_test PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_mtj_gpu_zero_warm_transfer_test PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        fullmag_find_cuda_driver_library(FULLMAG_CUDA_DRIVER_LIBRARY)
        target_link_libraries(fem_mtj_gpu_zero_warm_transfer_test PRIVATE
            CUDA::cudart ${FULLMAG_CUDA_DRIVER_LIBRARY})
    endif()
endif()
target_include_directories(fem_mtj_gpu_zero_warm_transfer_test PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/include
)
add_test(NAME fem_mtj_gpu_zero_warm_transfer_test COMMAND fem_mtj_gpu_zero_warm_transfer_test)
set_tests_properties(fem_mtj_gpu_zero_warm_transfer_test PROPERTIES SKIP_RETURN_CODE 77)

add_executable(fem_mtj_gpu_tunnel_transport_contract tests/fem_mtj_gpu_tunnel_transport_contract.cpp)
target_link_libraries(fem_mtj_gpu_tunnel_transport_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_mtj_gpu_tunnel_transport_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_mtj_gpu_tunnel_transport_contract PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        fullmag_find_cuda_driver_library(FULLMAG_CUDA_DRIVER_LIBRARY)
        target_link_libraries(fem_mtj_gpu_tunnel_transport_contract PRIVATE
            CUDA::cudart ${FULLMAG_CUDA_DRIVER_LIBRARY})
    endif()
    if(FULLMAG_FEM_CUDSS_SUPPORTED)
        target_compile_definitions(fem_mtj_gpu_tunnel_transport_contract PRIVATE
            FULLMAG_FEM_CUDSS_ENABLED=1)
    endif()
endif()
target_include_directories(fem_mtj_gpu_tunnel_transport_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/include
)
add_test(NAME fem_mtj_gpu_tunnel_transport_contract COMMAND fem_mtj_gpu_tunnel_transport_contract)
set_tests_properties(fem_mtj_gpu_tunnel_transport_contract PROPERTIES SKIP_RETURN_CODE 77)

add_executable(fem_eigen_mtj_analytical_test tests/fem_eigen_mtj_analytical_test.cpp)
target_link_libraries(fem_eigen_mtj_analytical_test PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_eigen_mtj_analytical_test PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_eigen_mtj_analytical_test PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        fullmag_find_cuda_driver_library(FULLMAG_CUDA_DRIVER_LIBRARY)
        target_link_libraries(fem_eigen_mtj_analytical_test PRIVATE
            CUDA::cudart ${FULLMAG_CUDA_DRIVER_LIBRARY})
    endif()
    if(FULLMAG_FEM_CUDSS_SHIFT_SUPPORTED)
        target_compile_definitions(fem_eigen_mtj_analytical_test PRIVATE
            FULLMAG_FEM_CUDSS_SHIFT_ENABLED=1)
    endif()
endif()
target_include_directories(fem_eigen_mtj_analytical_test PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/include
)
add_test(NAME fem_eigen_mtj_analytical_test COMMAND fem_eigen_mtj_analytical_test)
set_tests_properties(fem_eigen_mtj_analytical_test PROPERTIES TIMEOUT 180)

add_executable(fem_supervisor_runtime_contract tests/supervisor_runtime_contract.cpp)
target_link_libraries(fem_supervisor_runtime_contract PRIVATE fullmag_fem)
if(FULLMAG_USE_MFEM_STACK)
    if(TARGET MFEM::mfem)
        target_link_libraries(fem_supervisor_runtime_contract PRIVATE MFEM::mfem)
    else()
        target_link_libraries(fem_supervisor_runtime_contract PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        target_link_libraries(fem_supervisor_runtime_contract PRIVATE CUDA::cudart)
    endif()
endif()
target_include_directories(fem_supervisor_runtime_contract PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_SOURCE_DIR}/include
)
if(CMAKE_CXX_COMPILER_ID MATCHES "GNU|Clang")
    target_compile_options(fem_supervisor_runtime_contract PRIVATE
        -Wall -Wextra -Wpedantic -Werror
    )
endif()
add_test(NAME fem_supervisor_runtime_contract COMMAND fem_supervisor_runtime_contract)

# S14: PA vs Assembled benchmark (opt-in)
if(FULLMAG_USE_MFEM_STACK)
    add_executable(pa_benchmark examples/pa_benchmark.cpp)
    target_link_libraries(pa_benchmark PRIVATE fullmag_fem)
    if(TARGET MFEM::mfem)
        target_link_libraries(pa_benchmark PRIVATE MFEM::mfem)
    else()
        target_link_libraries(pa_benchmark PRIVATE mfem)
    endif()
    if(FULLMAG_ENABLE_CUDA)
        target_link_libraries(pa_benchmark PRIVATE CUDA::cudart)
    endif()
    set_target_properties(pa_benchmark PROPERTIES EXCLUDE_FROM_ALL TRUE)
endif()
