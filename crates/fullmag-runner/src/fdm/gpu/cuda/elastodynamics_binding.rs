//! Setup-time compiler & FFI binder mapping `FdmElastodynamicsPlanIR` onto
//! the native CUDA `ElastodynamicsDeviceWorkspace` via `fullmag_fdm_context_bind_elastodynamics_ext_v1`.
//!
//! Reuses Task 7's exact setup-time topology/ABL/drive/multilayer-overlap builders
//! (`FdmCpuElastodynamicsEngine::new` & `MultilayerMagneticMapping::from_multilayer_plan`)
//! so `theta_cell`, `ABL`, compiled `AcousticDriveIR` weights, and partial-fill
//! multilayer overlap weights match `fdm_cpu_reference` bit-for-bit, while ALL
//! stepping and linear solves execute 100% natively on the GPU!

use std::ffi::CStr;

use fullmag_engine::fdm::cpu::elastodynamics::absorbers_and_drives::{
    CompiledAcousticDrive, CompiledTimeEnvelope,
};
use fullmag_engine::fdm::cpu::elastodynamics::staggered_grid::CellMagneticAnisotropy;
use fullmag_engine::FdmCpuElastodynamicsEngine;
use fullmag_fdm_sys as ffi;
use fullmag_ir::{
    parse_mechanical_surface_spec, AnisotropyReferenceIR, FdmElastodynamicsPlanIR,
    FdmMechanicalLayoutIR, FdmMechanicalModeIR, FdmMechanicalSolverKindIR, FdmMultilayerPlanIR,
    FdmPlanIR, MagnetostrictionLawIR, MechanicalBoundaryConditionIR, MechanicalDampingIR,
    TimeEnvelopeExtrapolationIR, TimeEnvelopeIR, TimeEnvelopeInterpolationIR,
};

use crate::types::{FieldSnapshot, RunError};

const BC_KIND_LYSMER_KUHLEMEYER: u32 = 7;
const BC_KIND_PRESCRIBED_DISP: u32 = 8;

/// Check that the compiled native FDM CUDA library advertises `FULLMAG_FDM_CAPABILITY_ELASTODYNAMICS_V1`.
pub(crate) fn ensure_cuda_elastodynamics_supported(
    elasto: Option<&FdmElastodynamicsPlanIR>,
) -> Result<(), RunError> {
    let Some(plan) = elasto else {
        return Ok(());
    };
    crate::fdm::ensure_native_thermal_stresses(plan)?;
    if plan.mode == FdmMechanicalModeIR::PrescribedStrain {
        return Ok(());
    }
    if plan.layout == FdmMechanicalLayoutIR::Lebedev4Grid {
        return Err(RunError {
            message: "UnsupportedCapability(\"fdm_gpu_lebedev4_unsupported\"): Lebedev4Grid mechanical layout is not supported on fdm_gpu_cuda (use VirieuxSplitAnis / PlaneStress2D on GPU or fdm_cpu_reference)".to_string(),
        });
    }
    let caps = unsafe { ffi::fullmag_fdm_capability_bits_v1() };
    if (caps & ffi::FULLMAG_FDM_CAPABILITY_ELASTODYNAMICS_V1) == 0 {
        return Err(RunError {
            message: "UnsupportedCapability(\"fdm_gpu_elastodynamics_unavailable\"): native CUDA FDM library does not advertise FULLMAG_FDM_CAPABILITY_ELASTODYNAMICS_V1".to_string(),
        });
    }
    if plan.has_piezoelectricity && (caps & ffi::FULLMAG_FDM_CAPABILITY_PIEZOELECTRIC_V1) == 0 {
        return Err(RunError {
            message: "UnsupportedCapability(\"fdm_gpu_piezoelectric_unavailable\"): native CUDA FDM library does not advertise FULLMAG_FDM_CAPABILITY_PIEZOELECTRIC_V1".to_string(),
        });
    }
    Ok(())
}

/// Bind `FdmElastodynamicsPlanIR` to an already created native CUDA `fullmag_fdm_backend`
/// handle (single-grid or multilayer) during setup, BEFORE any stepping begins.
pub(crate) fn bind_elastodynamics_to_handle(
    handle: *mut ffi::fullmag_fdm_backend,
    elasto: &FdmElastodynamicsPlanIR,
    single_plan: Option<&FdmPlanIR>,
    ml_plan: Option<&FdmMultilayerPlanIR>,
) -> Result<(), RunError> {
    if elasto.mode == FdmMechanicalModeIR::PrescribedStrain {
        use fullmag_engine::fdm::cpu::elastodynamics::prescribed;
        let upload = |layer, forms: &[[f64; 7]]| -> Result<(), RunError> {
            let rc = unsafe { ffi::fullmag_fdm_context_set_prescribed_mel_v2(
                handle, layer, forms.as_ptr().cast(), forms.len() as u64,
            ) };
            if rc == ffi::FULLMAG_FDM_OK { Ok(()) } else { Err(RunError {
                message: format!("FDM CUDA fixed-deformation coefficient upload failed (rc={rc})"),
            }) }
        };
        let invalid = |e| RunError { message: format!("FDM prescribed magnetoelasticity: {e}") };
        if let Some(plan) = single_plan {
            if let Some(forms) = prescribed::single_forms(plan).map_err(invalid)? { upload(u32::MAX, &forms)?; }
        }
        if let Some(plan) = ml_plan {
            if let Some(layers) = prescribed::multilayer_forms(plan).map_err(invalid)? {
                for (i, forms) in layers.iter().enumerate() { upload(i as u32, forms)?; }
            }
        }
        return Ok(());
    }
    ensure_cuda_elastodynamics_supported(Some(elasto))?;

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

    // Compile exact topology, localized theta_c, ABL face rates, and acoustic drives ONCE at setup.
    let engine = FdmCpuElastodynamicsEngine::new(elasto, periodic_axes).map_err(|err| RunError {
        message: format!("FDM GPU elastodynamics setup build failed: {err}"),
    })?;

    let n_cells = engine.grid.cell_count();
    let n_mats = elasto.materials_voigt_lab.len();

    // Map per-material magnetic parameters (Ms, anisotropy) from single-grid or multilayer plan.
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

    // Build per-material ABI structs & extended arrays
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
    let mut mat_include_barnett = Vec::with_capacity(n_mats);
    let mut mat_include_shape = Vec::with_capacity(n_mats);
    let mut mat_shape_normal_xyz = Vec::with_capacity(3 * n_mats);
    let mut mat_gamma0 = Vec::with_capacity(n_mats);
    let mut mat_alpha = Vec::with_capacity(n_mats);
    let plan_gamma0 = single_plan
        .map(|sp| sp.gyromagnetic_ratio)
        .or_else(|| ml_plan.map(|mp| mp.gyromagnetic_ratio))
        .unwrap_or(2.2127615e5);
    let single_alpha_default = single_plan.map_or(0.0, |sp| sp.material.damping);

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

        // Resolve magnetic Ms, damping alpha, and anisotropy for this material
        let (ms_val, alpha_val, ani_val) = if let Some(mp) = ml_plan {
            let matched = mp.layers.iter().find(|layer| {
                layer.object_id == row.object_id || layer.magnet_name == row.geometry_name
            });
            if let Some(layer) = matched {
                let cubic_rot = match (
                    layer.material.cubic_anisotropy_axis1,
                    layer.material.cubic_anisotropy_axis2,
                ) {
                    (Some(a1), Some(a2)) => CellMagneticAnisotropy::rotation_from_two_axes(a1, a2),
                    _ => CellMagneticAnisotropy::identity_axes(),
                };
                (
                    layer.material.saturation_magnetisation,
                    layer.material.damping,
                    CellMagneticAnisotropy {
                        ms: layer.material.saturation_magnetisation,
                        ku1: layer.material.uniaxial_anisotropy_ku1.unwrap_or(0.0),
                        anis_u: layer.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
                        kc1: layer.material.cubic_anisotropy_kc1.unwrap_or(0.0),
                        cubic_rot,
                    },
                )
            } else {
                (0.0, 0.0, CellMagneticAnisotropy::default())
            }
        } else if row.is_ferromagnet {
            (single_ms_default, single_alpha_default, single_ani_default)
        } else {
            (0.0, 0.0, CellMagneticAnisotropy::default())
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
        // Columns of cubic_rot are [c1, c2, c3]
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
        mat_include_barnett.push(u8::from(row.include_barnett_gyromagnetic));
        mat_include_shape.push(u8::from(row.include_shape_rotation));
        mat_shape_normal_xyz.extend_from_slice(&row.shape_normal);
        mat_gamma0.push(if row.is_ferromagnet { plan_gamma0 } else { 0.0 });
        mat_alpha.push(alpha_val);
    }

    // Domain mask & u8 material id mask (plus full u16 override in ext)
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

    // Compile boundary conditions with full extended face masks, owner material id, and vectors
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
            MechanicalBoundaryConditionIR::Periodic { .. } => {
                // Already folded into engine.grid.periodic!
            }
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
                        ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_TRACTION_FREE as u32,
                        [0.0; 3],
                    ),
                    MechanicalBoundaryConditionIR::Clamped { surface } => (
                        surface.as_str(),
                        ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_CLAMPED,
                        ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_CLAMPED as u32,
                        [0.0; 3],
                    ),
                    MechanicalBoundaryConditionIR::PrescribedDisplacement { surface, u } => (
                        surface.as_str(),
                        ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_CLAMPED,
                        BC_KIND_PRESCRIBED_DISP,
                        *u,
                    ),
                    MechanicalBoundaryConditionIR::PrescribedTraction { surface, t } => (
                        surface.as_str(),
                        ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_TRACTION_DRIVE,
                        ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_TRACTION_DRIVE as u32,
                        *t,
                    ),
                    MechanicalBoundaryConditionIR::RollerSymmetry { surface } => (
                        surface.as_str(),
                        ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_ROLLER_SYM,
                        ffi::fullmag_fdm_mech_bc_kind::FULLMAG_FDM_MECH_BC_ROLLER_SYM as u32,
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

    // Static body forces per face (static normal traction is already added from BC in workspace.cu!)
    let static_face_force_x: Vec<f64> = engine
        .grid
        .faces_x
        .iter()
        .map(|f| f.static_body_force)
        .collect();
    let static_face_force_y: Vec<f64> = engine
        .grid
        .faces_y
        .iter()
        .map(|f| f.static_body_force)
        .collect();
    let static_face_force_z: Vec<f64> = engine
        .grid
        .faces_z
        .iter()
        .map(|f| f.static_body_force)
        .collect();
    let has_static_body_force = static_face_force_x.iter().any(|&v| v != 0.0)
        || static_face_force_y.iter().any(|&v| v != 0.0)
        || static_face_force_z.iter().any(|&v| v != 0.0);

    // Static uniform cell stress load (if any)
    let has_static_cell_stress = engine
        .grid
        .prescribed_stress_load
        .iter()
        .any(|&v| v != 0.0);
    let mut static_cell_stress_voigt = Vec::new();
    if has_static_cell_stress {
        static_cell_stress_voigt.resize(6 * n_cells, 0.0);
        for c in 0..n_cells {
            if engine.grid.material_id_mask[c] > 0 {
                for comp in 0..6 {
                    // The kernel adds this term. External traction enters the residual as -T.
                    static_cell_stress_voigt[6 * c + comp] =
                        -engine.grid.prescribed_stress_load[comp];
                }
            }
        }
    }

    // Compile multilayer exact volume-weighted Push/Pull CSR overlap tables
    let mut push_offsets = Vec::<u32>::new();
    let mut push_layer_idx = Vec::<u32>::new();
    let mut push_mag_cell = Vec::<u32>::new();
    let mut push_weights = Vec::<f64>::new();

    let mut pull_offsets_vecs = Vec::<Vec<u32>>::new();
    let mut pull_mech_cell_vecs = Vec::<Vec<u32>>::new();
    let mut pull_weights_vecs = Vec::<Vec<f64>>::new();
    let mut pull_layer_cell_counts = Vec::<u64>::new();

    let ml_map = crate::fdm::magnetic_quadrature::MagneticQuadrature::mapping(&engine.grid, ml_plan)?;
    let quadrature = crate::fdm::magnetic_quadrature::MagneticQuadrature::new(
        &engine.grid, elasto.mag_subgrid_offset, single_plan, ml_map.as_ref(),
    )?;
    if let Some(ml_map) = &ml_map {
        let n_layers = ml_map.layer_cells.len();
        let vc = engine.grid.vc;

        // Push CSR (mech_cell -> (layer, mag_cell, overlap_vol / V_mech))
        push_offsets.reserve(n_cells + 1);
        push_offsets.push(0);
        let mut pull_buckets: Vec<Vec<Vec<(u32, f64)>>> = Vec::with_capacity(n_layers);
        for l in 0..n_layers {
            let lc = ml_map.layer_cells[l][0] * ml_map.layer_cells[l][1] * ml_map.layer_cells[l][2];
            pull_layer_cell_counts.push(lc as u64);
            pull_buckets.push(vec![Vec::new(); lc]);
        }

        for (c, overlaps) in ml_map.table.cell_overlaps.iter().enumerate() {
            for ov in overlaps {
                push_layer_idx.push(ov.layer as u32);
                push_mag_cell.push(ov.native_idx as u32);
                push_weights.push(ov.overlap_vol / vc);
                let v_nat = ml_map.table.layer_native_volumes[ov.layer];
                pull_buckets[ov.layer][ov.native_idx].push((c as u32, ov.overlap_vol / v_nat));
            }
            push_offsets.push(push_layer_idx.len() as u32);
        }

        for buckets in pull_buckets {
            let mut offs = Vec::with_capacity(buckets.len() + 1);
            let mut cells = Vec::new();
            let mut wts = Vec::new();
            offs.push(0);
            for entries in buckets {
                for (mc, w) in entries {
                    cells.push(mc);
                    wts.push(w);
                }
                offs.push(cells.len() as u32);
            }
            pull_offsets_vecs.push(offs);
            pull_mech_cell_vecs.push(cells);
            pull_weights_vecs.push(wts);
        }
    }

    let pull_offset_ptrs: Vec<*const u32> = pull_offsets_vecs.iter().map(|v| v.as_ptr()).collect();
    let pull_cell_ptrs: Vec<*const u32> =
        pull_mech_cell_vecs.iter().map(|v| v.as_ptr()).collect();
    let pull_weight_ptrs: Vec<*const f64> = pull_weights_vecs.iter().map(|v| v.as_ptr()).collect();

    // Compile acoustic drives onto device-resident metadata & sparse entry tables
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
        let mut meta = ffi::fullmag_fdm_drive_meta_v1::default();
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
                        drive_idx: d_idx as u32,
                        face_idx: face_idx as u32,
                        pad2: 0,
                        re_force_n: f_n,
                        im_force_n: 0.0,
                    });
                }
                for &(ghost_idx, tp, tq) in ghost_tractions {
                    drive_ghost_entries.push(ffi::fullmag_fdm_drive_ghost_entry_v1 {
                        drive_idx: d_idx as u32,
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
                for &(cell_idx, s_peak) in cell_stresses {
                    drive_cell_entries.push(ffi::fullmag_fdm_drive_cell_entry_v1 {
                        drive_idx: d_idx as u32,
                        cell_idx: cell_idx as u32,
                        peak_iso_stress_pa: s_peak,
                    });
                }
            }
            CompiledAcousticDrive::Harmonic {
                face_forces,
                ghost_tractions,
            } => {
                // `AcousticDriveIR::HarmonicSurfaceTraction` carries a frequency-domain phasor
                // (`[[re, im]; 3]`) without a `frequency_hz` field in IR (`crates/fullmag-ir/src/mechanics.rs`).
                // In time-domain runs both CPU (`absorbers_and_drives.rs`) and GPU evaluate
                // `Re(phasor)` (`frequency_hz = 0.0`); time-domain oscillating tractions use
                // `AcousticDriveIR::IdtSurfaceTraction` (kind = 0, carrying `frequency_hz`).
                meta.kind = 2;
                meta.frequency_hz = 0.0;
                for &(axis, face_idx, re_f, im_f) in face_forces {
                    drive_face_entries.push(ffi::fullmag_fdm_drive_face_entry_v1 {
                        axis,
                        pad0: 0,
                        pad1: 0,
                        drive_idx: d_idx as u32,
                        face_idx: face_idx as u32,
                        pad2: 0,
                        re_force_n: re_f,
                        im_force_n: im_f,
                    });
                }
                for &(ghost_idx, re_tp, im_tp, re_tq, im_tq) in ghost_tractions {
                    drive_ghost_entries.push(ffi::fullmag_fdm_drive_ghost_entry_v1 {
                        drive_idx: d_idx as u32,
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

    // Mode, layout, linear solver mapping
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
    let solver_choice = match effective_solver_kind {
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
    let dt_eff = engine.effective_substep_dt();
    let dt_mech_s = if dt_eff.is_finite() && dt_eff > 0.0 {
        dt_eff
    } else {
        0.0
    };

    let desc = ffi::fullmag_fdm_elastodynamics_desc_v1 {
        abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_ABI_V1,
        struct_size: std::mem::size_of::<ffi::fullmag_fdm_elastodynamics_desc_v1>() as u32,
        mode: abi_mode,
        layout: abi_layout,
        linear_solver: solver_choice,
        mech_grid: ffi::fullmag_fdm_grid_desc {
            nx: elasto.mech_grid.cells[0],
            ny: elasto.mech_grid.cells[1],
            nz: elasto.mech_grid.cells[2],
            dx: elasto.mech_cell_m[0],
            dy: elasto.mech_cell_m[1],
            dz: elasto.mech_cell_m[2],
        },
        mag_subgrid_offset: elasto.mag_subgrid_offset,
        include_rotational_mel: if elasto.include_lattice_rotation { 1 } else { 0 },
        hht_alpha: elasto.hht_alpha,
        cfl_safety: elasto.cfl_safety,
        linear_tol,
        adaptive_u_atol_m: 1.0e-18,
        adaptive_u_rtol: 1.0e-6,
        thermal_temperature_k: elasto.thermal_temperature_k,
        thermal_rng_seed: elasto.thermal_rng_seed,
        linear_max_iter,
        material_count: abi_mats.len() as u32,
        materials: if abi_mats.is_empty() {
            std::ptr::null()
        } else {
            abi_mats.as_ptr()
        },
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

    let ext = ffi::fullmag_fdm_elastodynamics_ext_desc_v1 {
        abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_ABI_V1,
        struct_size: std::mem::size_of::<ffi::fullmag_fdm_elastodynamics_ext_desc_v1>() as u32,
        mech_origin_m: elasto.mech_origin_m,
        mag_subgrid_offset: elasto.mag_subgrid_offset,
        solver_override: 0,
        dt_mech_s,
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
        include_rotation: if elasto.include_lattice_rotation { 1 } else { 0 },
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
        abl_face_x: if engine.abl.has_any {
            engine.abl.face_x.as_ptr()
        } else {
            std::ptr::null()
        },
        abl_face_y: if engine.abl.has_any {
            engine.abl.face_y.as_ptr()
        } else {
            std::ptr::null()
        },
        abl_face_z: if engine.abl.has_any {
            engine.abl.face_z.as_ptr()
        } else {
            std::ptr::null()
        },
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
        push_entry_count: push_layer_idx.len() as u32,
        pull_layer_count: pull_offset_ptrs.len() as u32,
        push_offsets: if push_offsets.is_empty() {
            std::ptr::null()
        } else {
            push_offsets.as_ptr()
        },
        push_layer_idx: if push_layer_idx.is_empty() {
            std::ptr::null()
        } else {
            push_layer_idx.as_ptr()
        },
        push_mag_cell: if push_mag_cell.is_empty() {
            std::ptr::null()
        } else {
            push_mag_cell.as_ptr()
        },
        push_weights: if push_weights.is_empty() {
            std::ptr::null()
        } else {
            push_weights.as_ptr()
        },
        pull_offsets: if pull_offset_ptrs.is_empty() {
            std::ptr::null()
        } else {
            pull_offset_ptrs.as_ptr()
        },
        pull_mech_cell: if pull_cell_ptrs.is_empty() {
            std::ptr::null()
        } else {
            pull_cell_ptrs.as_ptr()
        },
        pull_weights: if pull_weight_ptrs.is_empty() {
            std::ptr::null()
        } else {
            pull_weight_ptrs.as_ptr()
        },
        pull_layer_cell_counts: if pull_layer_cell_counts.is_empty() {
            std::ptr::null()
        } else {
            pull_layer_cell_counts.as_ptr()
        },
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

    let extended = quadrature.descriptor(ext);
    let rc = unsafe { ffi::fullmag_fdm_context_bind_elastodynamics_ext_v1(handle, &desc, &extended.base) };
    if rc != ffi::FULLMAG_FDM_OK {
        let msg = unsafe {
            let err = ffi::fullmag_fdm_backend_last_error(handle);
            if err.is_null() {
                format!("fullmag_fdm_context_bind_elastodynamics_ext_v1 failed (rc={rc})")
            } else {
                CStr::from_ptr(err).to_string_lossy().into_owned()
            }
        };
        return Err(RunError { message: msg });
    }
    let any_v21 = elasto.use_mixed_up_incompressible
        || mat_include_barnett.iter().any(|&v| v != 0)
        || mat_include_shape.iter().any(|&v| v != 0);
    if any_v21 {
        let v21_desc = ffi::fullmag_fdm_elastodynamics_v21_physics_desc_v1 {
            abi_version: ffi::FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_elastodynamics_v21_physics_desc_v1>()
                as u32,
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
            ffi::fullmag_fdm_context_set_elastodynamics_v21_physics_v1(handle, &v21_desc)
        };
        if rc_v21 != ffi::FULLMAG_FDM_OK {
            let msg = unsafe {
                let err = ffi::fullmag_fdm_backend_last_error(handle);
                if err.is_null() {
                    format!("fullmag_fdm_context_set_elastodynamics_v21_physics_v1 failed (rc={rc_v21})")
                } else {
                    CStr::from_ptr(err).to_string_lossy().into_owned()
                }
            };
            return Err(RunError { message: msg });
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
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_elastodynamics_v22_desc_v1>() as u32,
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
            material_count: n_mats as u32,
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
            unsafe { ffi::fullmag_fdm_context_set_elastodynamics_v22_v1(handle, &v22_desc) };
        if rc_v22 != ffi::FULLMAG_FDM_OK {
            let msg = unsafe {
                let err = ffi::fullmag_fdm_backend_last_error(handle);
                if err.is_null() {
                    format!("fullmag_fdm_context_set_elastodynamics_v22_v1 failed (rc={rc_v22})")
                } else {
                    CStr::from_ptr(err).to_string_lossy().into_owned()
                }
            };
            return Err(RunError { message: msg });
        }
    }
    if elasto.has_piezoelectricity {
        if single_plan.is_some_and(|p| p.precision != fullmag_ir::ExecutionPrecision::Double)
            || ml_plan.is_some_and(|p| p.precision != fullmag_ir::ExecutionPrecision::Double)
        {
            return Err(RunError {
                message: "piezoelectric_requires_fp64_double: CUDA FDM piezoelectricity strictly requires double (FP64) precision".to_string(),
            });
        }
        let packed = crate::fdm::cpu::native_hpc::pack_piezo_ffi_desc(elasto)?;
        let piezo_desc = packed.as_ffi();
        let rc_pz = unsafe { ffi::fullmag_fdm_context_set_piezo_v1(handle, &piezo_desc) };
        if rc_pz != ffi::FULLMAG_FDM_OK {
            let msg = unsafe {
                let err = ffi::fullmag_fdm_backend_last_error(handle);
                if err.is_null() {
                    format!("fullmag_fdm_context_set_piezo_v1 failed (rc={rc_pz})")
                } else {
                    CStr::from_ptr(err).to_string_lossy().into_owned()
                }
            };
            return Err(RunError { message: msg });
        }
    }
    Ok(())
}

/// Non-mutating mechanical snapshot readback matching `elastodynamics_driver.rs` metadata 1:1.
pub(crate) fn copy_cuda_mechanical_field_snapshot(
    backend: &super::native::NativeFdmBackend,
    elasto: &FdmElastodynamicsPlanIR,
    mag_cell_count: usize,
    name: &str,
    step: u64,
    time: f64,
    solver_dt: f64,
) -> Result<FieldSnapshot, RunError> {
    let mech_cells = (elasto.mech_grid.cells[0] as usize)
        * (elasto.mech_grid.cells[1] as usize)
        * (elasto.mech_grid.cells[2] as usize);
    let (field_id, component_count, component_order, location, scope, count) = match name {
        "u" => (
            ffi::FULLMAG_FDM_MECH_FIELD_U,
            3usize,
            "xyz",
            "cell",
            "mech_grid",
            3 * mech_cells,
        ),
        "u_dot" => (
            ffi::FULLMAG_FDM_MECH_FIELD_U_DOT,
            3usize,
            "xyz",
            "cell",
            "mech_grid",
            3 * mech_cells,
        ),
        "eps" => (
            ffi::FULLMAG_FDM_MECH_FIELD_EPS,
            6usize,
            "xx,yy,zz,yz,xz,xy",
            "cell",
            "mech_grid",
            6 * mech_cells,
        ),
        "sigma" => (
            ffi::FULLMAG_FDM_MECH_FIELD_SIGMA,
            6usize,
            "xx,yy,zz,yz,xz,xy",
            "cell",
            "mech_grid",
            6 * mech_cells,
        ),
        "eden_el" => (
            ffi::FULLMAG_FDM_MECH_FIELD_EDEN_EL,
            1usize,
            "scalar",
            "cell",
            "mech_grid",
            mech_cells,
        ),
        "eden_mel" if elasto.mode == FdmMechanicalModeIR::PrescribedStrain => (
            ffi::FULLMAG_FDM_MECH_FIELD_EDEN_MEL, 1usize, "scalar", "sample", "full", mag_cell_count,
        ),
        "eden_mel" => (
            ffi::FULLMAG_FDM_MECH_FIELD_EDEN_MEL,
            1usize,
            "scalar",
            "cell",
            "mech_grid",
            mech_cells,
        ),
        "eden_kin_el" => (
            ffi::FULLMAG_FDM_MECH_FIELD_EDEN_KIN_EL,
            1usize,
            "scalar",
            "cell",
            "mech_grid",
            mech_cells,
        ),
        "omega_rot" => (
            ffi::FULLMAG_FDM_MECH_FIELD_OMEGA_ROT,
            3usize,
            "yz,xz,xy",
            "cell",
            "mech_grid",
            3 * mech_cells,
        ),
        "sigma_rot" => (
            ffi::FULLMAG_FDM_MECH_FIELD_SIGMA_ROT,
            3usize,
            "yz,xz,xy",
            "cell",
            "mech_grid",
            3 * mech_cells,
        ),
        "omega_lat_dot" => (
            ffi::FULLMAG_FDM_MECH_FIELD_OMEGA_LAT_DOT,
            3usize,
            "xyz",
            "cell",
            "mech_grid",
            3 * mech_cells,
        ),
        "sigma_edh" => (
            ffi::FULLMAG_FDM_MECH_FIELD_SIGMA_EDH,
            3usize,
            "yz,xz,xy",
            "cell",
            "mech_grid",
            3 * mech_cells,
        ),
        "pressure" => (
            ffi::FULLMAG_FDM_MECH_FIELD_PRESSURE,
            1usize,
            "scalar",
            "cell",
            "mech_grid",
            mech_cells,
        ),
        "gl_strain" => (
            ffi::FULLMAG_FDM_MECH_FIELD_GL_STRAIN,
            6usize,
            "xx,yy,zz,yz,xz,xy",
            "cell",
            "mech_grid",
            6 * mech_cells,
        ),
        "pk2_stress" => (
            ffi::FULLMAG_FDM_MECH_FIELD_PK2_STRESS,
            6usize,
            "xx,yy,zz,yz,xz,xy",
            "cell",
            "mech_grid",
            6 * mech_cells,
        ),
        "pk1_stress" => (
            ffi::FULLMAG_FDM_MECH_FIELD_PK1_STRESS,
            9usize,
            "xx,xy,xz,yx,yy,yz,zx,zy,zz",
            "cell",
            "mech_grid",
            9 * mech_cells,
        ),
        "phi_e" => (
            ffi::FULLMAG_FDM_MECH_FIELD_PHI_E,
            1usize,
            "scalar",
            "cell",
            "mech_grid",
            mech_cells,
        ),
        "e_field" => (
            ffi::FULLMAG_FDM_MECH_FIELD_E_FIELD,
            3usize,
            "xyz",
            "cell",
            "mech_grid",
            3 * mech_cells,
        ),
        "d_field" => (
            ffi::FULLMAG_FDM_MECH_FIELD_D_FIELD,
            3usize,
            "xyz",
            "cell",
            "mech_grid",
            3 * mech_cells,
        ),
        "H_mel" => (
            ffi::FULLMAG_FDM_MECH_FIELD_H_MEL,
            3usize,
            "xyz",
            "sample",
            "full",
            3 * mag_cell_count,
        ),
        other => {
            return Err(RunError {
                message: format!("unsupported CUDA mechanical snapshot quantity '{other}'"),
            });
        }
    };
    let mut values = backend.copy_mech_field_f64(field_id, count)?;
    if name == "gl_strain" {
        crate::fdm::cpu::elastodynamics_driver::convert_fdm_gl_strain_to_tensor(&mut values)?;
    }
    Ok(FieldSnapshot {
        name: name.to_string(),
        step,
        time,
        solver_dt,
        component_count: component_count as u8,
        component_order: component_order.to_string(),
        location: location.to_string(),
        scope: scope.to_string(),
        revision: step.saturating_add(1),
        values,
    })
}
