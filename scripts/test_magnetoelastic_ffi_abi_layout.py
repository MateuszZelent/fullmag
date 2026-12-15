#!/usr/bin/env python3
"""Contract tests for Task 6 append-only FDM/FEM mechanics C ABI v1 & operator masks."""
from __future__ import annotations

from pathlib import Path
import re
import unittest

REPO_ROOT = Path(__file__).resolve().parents[1]


def _read(relative: str) -> str:
    return (REPO_ROOT / relative).read_text(encoding="utf-8")


def _extract_c_struct_fields(header: str, struct_name: str) -> list[str]:
    clean_header = re.sub(r"/\*.*?\*/", "", header, flags=re.DOTALL)
    clean_header = re.sub(r"//[^\n]*", "", clean_header)
    pattern = re.compile(
        rf"typedef\s+struct\s+(?:{re.escape(struct_name)}\s*)?\{{(?P<body>[^}}]*)\}}\s*{re.escape(struct_name)}\s*;",
        re.DOTALL,
    )
    match = pattern.search(clean_header)
    if match is None:
        raise AssertionError(f"C struct {struct_name} not found")
    body = match.group("body")
    fields: list[str] = []
    for raw_stmt in body.split(";"):
        stmt = raw_stmt.strip()
        if not stmt:
            continue
        # Strip trailing array dimensions like [21]
        stmt = re.sub(r"\[[^\]]*\]", "", stmt).strip()
        tokens = re.findall(r"[A-Za-z_][A-Za-z0-9_]*", stmt)
        if not tokens:
            continue
        fields.append(tokens[-1])
    return fields


def _extract_rust_struct_fields(source: str, struct_name: str) -> list[str]:
    pattern = re.compile(
        rf"#\[repr\(C\)\][^\n]*\n(?:#\[[^\]]+\]\s*\n)*pub\s+struct\s+{re.escape(struct_name)}\s*\{{(?P<body>[^}}]*)\}}",
        re.DOTALL,
    )
    match = pattern.search(source)
    if match is None:
        raise AssertionError(f"Rust #[repr(C)] struct {struct_name} not found")
    fields = re.findall(r"pub\s+([A-Za-z_][A-Za-z0-9_]*)\s*:", match.group("body"))
    return fields


class MagnetoelasticFfiAbiLayoutTests(unittest.TestCase):
    def test_frozen_fdm_plan_v2_and_fem_receipt_v1_are_untouched(self) -> None:
        plan_def = _read("native/include/fullmag_fdm_plan_desc_v2_layout.def")
        expected_counts = {
            "FULLMAG_FDM_PLAN_V2_HEADER_FIELD": 2,
            "FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD": 2,
            "FULLMAG_FDM_PLAN_V2_BASE_FIELD": 140,
            "FULLMAG_FDM_PLAN_V2_GRID_FIELD": 6,
            "FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD": 4,
            "FULLMAG_FDM_PLAN_V2_TIME_FIELD": 13,
            "FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD": 8,
        }
        for macro, expected in expected_counts.items():
            actual = len(re.findall(rf"(?m)^{macro}\(", plan_def))
            self.assertEqual(
                actual,
                expected,
                f"Frozen fullmag_fdm_plan_desc_v2_layout.def count drifted for {macro}",
            )

        fem_build = _read("crates/fullmag-fem-sys/build.rs")
        self.assertIn(
            "assert!(std::mem::size_of::<fullmag_fem_gpu_execution_receipt_v1>() == 136);",
            fem_build,
        )
        self.assertIn(
            "assert!(std::mem::align_of::<fullmag_fem_gpu_execution_receipt_v1>() == 8);",
            fem_build,
        )
        self.assertIn('("hot_loop_compute_host_sync_count", 128),', fem_build)

        fem_header = _read("native/include/fullmag_fem.h")
        self.assertRegex(
            fem_header,
            r"static_assert\(\s*sizeof\(fullmag_fem_gpu_execution_receipt_v1\)\s*==\s*136",
        )

    def test_fdm_operator_mask_is_synchronized_to_24_bits(self) -> None:
        values_def = _read("native/include/fullmag_fdm_execution_receipt_v1_values.def")
        entries = re.findall(
            r"FULLMAG_FDM_OPERATOR_MASK_VALUE\(\s*([A-Z0-9_]+)\s*,\s*1ull\s*<<\s*(\d+)\s*\)",
            values_def,
        )
        self.assertEqual(len(entries), 24, "FDM operator mask def must contain exactly 24 entries")
        shifts = [int(bit) for _, bit in entries]
        self.assertEqual(shifts, list(range(24)), "FDM operator mask bits must be contiguous 0..23")

        expected_tail = [
            ("FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_VERLET", "19"),
            ("FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_IMEX_Z", "20"),
            ("FULLMAG_FDM_OPERATOR_MECH_DIRECT_SOLVE", "21"),
            ("FULLMAG_FDM_OPERATOR_MECH_ITERATIVE_SOLVE", "22"),
            ("FULLMAG_FDM_OPERATOR_PIEZO_GAUSS_SOLVE", "23"),
        ]
        self.assertEqual(entries[19:], expected_tail)

        fdm_build = _read("crates/fullmag-fdm-sys/build.rs")
        self.assertIn(
            'assert_eq!(operator_mask_count, 24, "operator mask value count drift");',
            fdm_build,
        )

        fdm_sys = _read("crates/fullmag-fdm-sys/src/lib.rs")
        for name, bit in entries:
            self.assertIn(
                f"pub const {name}: u64 = 1 << {bit};",
                fdm_sys,
                f"crates/fullmag-fdm-sys/src/lib.rs missing {name}",
            )

        context_hpp = _read("backends/fdm/include/context.hpp")
        self.assertIn(
            "bit <= FULLMAG_FDM_OPERATOR_PIEZO_GAUSS_SOLVE;",
            context_hpp,
            "backends/fdm/include/context.hpp operator loop must reach bit 23",
        )
        self.assertNotIn(
            "bit <= FULLMAG_FDM_OPERATOR_GPU_TRANSPORT;",
            context_hpp,
            "Stale bit-18 loop upper bound still present in context.hpp",
        )

        residency_rs = _read("crates/fullmag-runner/src/fdm/gpu/cuda/native/residency.rs")
        self.assertIn(
            "const KNOWN_OPERATOR_MASK: u64 = (1_u64 << 24) - 1;",
            residency_rs,
        )
        # Verify all 24 operator bits are mapped inside query_execution_receipt's operator_residency assembly.
        residency_block = residency_rs[
            residency_rs.index("let mut operator_residency = Vec::new();") : residency_rs.index(
                'operator: "control".to_string(),'
            )
        ]
        mapped_bits = re.findall(r"ffi::(FULLMAG_FDM_OPERATOR_[A-Z0-9_]+)", residency_block)
        self.assertEqual(
            len(mapped_bits),
            24,
            f"residency.rs must map all 24 FDM operator bits, found {len(mapped_bits)}",
        )
        self.assertEqual(
            set(mapped_bits),
            {name for name, _ in entries},
            "residency.rs mapped operator names must match all 24 FDM operator bits",
        )

        evidence_py = _read("scripts/fdm_gpu_strict_residency_evidence.py")
        self.assertIn(
            "KNOWN_OPERATOR_MASK = (1 << 24) - 1",
            evidence_py,
            "scripts/fdm_gpu_strict_residency_evidence.py must be synchronized to 24 FDM bits",
        )

    def test_fem_operator_mask_is_synchronized_to_18_bits_and_excludes_both_direct_solves(
        self,
    ) -> None:
        fem_header = _read("native/include/fullmag_fem.h")
        # runtime_info.rs counts literal `#define FULLMAG_FEM_GPU_OPERATOR_` occurrences!
        self.assertEqual(
            fem_header.count("#define FULLMAG_FEM_GPU_OPERATOR_"),
            18,
            "native/include/fullmag_fem.h must define exactly 18 FULLMAG_FEM_GPU_OPERATOR_* macros",
        )
        expected_fem_ops = [
            ("FULLMAG_FEM_GPU_OPERATOR_EXCHANGE", 0),
            ("FULLMAG_FEM_GPU_OPERATOR_DEMAG_RHS", 1),
            ("FULLMAG_FEM_GPU_OPERATOR_DEMAG_SOLVE", 2),
            ("FULLMAG_FEM_GPU_OPERATOR_DEMAG_RECOVERY", 3),
            ("FULLMAG_FEM_GPU_OPERATOR_LOCAL_FIELDS", 4),
            ("FULLMAG_FEM_GPU_OPERATOR_DIRECT_TORQUES", 5),
            ("FULLMAG_FEM_GPU_OPERATOR_LLG_RHS", 6),
            ("FULLMAG_FEM_GPU_OPERATOR_RK_STEPPER", 7),
            ("FULLMAG_FEM_GPU_OPERATOR_REDUCTIONS", 8),
            ("FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER", 9),
            ("FULLMAG_FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB", 10),
            ("FULLMAG_FEM_GPU_OPERATOR_NONLINEAR_CG", 11),
            ("FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE", 12),
            ("FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION", 13),
            ("FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE", 14),
            ("FULLMAG_FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG", 15),
            ("FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG", 16),
            ("FULLMAG_FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE", 17),
        ]
        for name, bit in expected_fem_ops:
            # Exact single-space format required by runtime_info.rs unit test
            self.assertIn(f"#define {name} (UINT64_C(1) << {bit})", fem_header)

        receipt_hpp = _read("backends/fem/gpu/cuda/runtime/execution_receipt.hpp")
        receipt_cpp = _read("backends/fem/gpu/cuda/runtime/execution_receipt.cpp")
        for full_name, bit in expected_fem_ops:
            short_name = full_name.removeprefix("FULLMAG_")
            self.assertIn(f"{short_name} = UINT64_C(1) << {bit},", receipt_hpp)
            self.assertIn(short_name, receipt_hpp.split("FEM_GPU_OPERATOR_KNOWN_MASK =")[1].split(";")[0])
            self.assertRegex(
                receipt_cpp,
                rf"static_assert\(\s*{short_name}\s*==\s*{full_name}\s*\)",
            )

        # Verify linear_solve_bits_are_consistent checks mechanics direct vs Krylov AMG
        consistency_fn = receipt_cpp.split("bool linear_solve_bits_are_consistent(")[1].split("bool plan_masks_are_valid(")[0]
        self.assertIn("FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE", consistency_fn)
        self.assertIn("FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG", consistency_fn)
        self.assertIn("FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION", consistency_fn)
        self.assertIn("FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE", consistency_fn)

        fem_sys = _read("crates/fullmag-fem-sys/src/lib.rs")
        for name, bit in expected_fem_ops:
            self.assertIn(f"pub const {name}: u64 = 1 << {bit};", fem_sys)

        runtime_info = _read("crates/fullmag-runner/src/native_fem/runtime_info.rs")
        known_mask_block = runtime_info.split("const FEM_GPU_KNOWN_OPERATOR_MASK: u64 =")[1].split(";")[0]
        for name, _ in expected_fem_ops:
            self.assertIn(f"ffi::{name}", known_mask_block)

        rust_consistency = runtime_info.split("fn linear_solve_operator_bits_are_consistent(")[1].split("/// Provenance name")[0]
        self.assertIn("FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE", rust_consistency)
        self.assertIn("FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG", rust_consistency)
        self.assertIn("FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION", rust_consistency)
        self.assertIn("FULLMAG_FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE", rust_consistency)

        krylov_mask_block = runtime_info.split("const KRYLOV_RECEIPT_MASK: u64 =")[1].split(";")[0]
        self.assertIn("ffi::FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE", krylov_mask_block)
        self.assertIn("ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE", krylov_mask_block)

        mirrored_block = runtime_info.split("let mirrored: [(&str, u64); 18] = [")[1].split("];")[0]
        for name, _ in expected_fem_ops:
            self.assertIn(f'"{name}"', mirrored_block)

        # Verify explicit positive & negative mechanics receipt consistency tests exist in both C++ and Rust.
        cpp_contract = _read("backends/fem/tests/gpu_execution_receipt_contract.cpp")
        self.assertIn("mechanics_linear_solve_bits_are_validated", cpp_contract)
        for bit_name in (
            "FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION",
            "FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE",
            "FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG",
            "FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG",
            "FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE",
        ):
            self.assertIn(bit_name, cpp_contract)

        self.assertIn("gpu_execution_receipt_validates_mechanics_linear_solve_bits", runtime_info)

    def test_fdm_elastodynamics_c_and_rust_abi_declarations_and_layout_assertions(self) -> None:
        fdm_header = _read("native/include/fullmag_fdm.h")
        fdm_sys = _read("crates/fullmag-fdm-sys/src/lib.rs")
        fdm_build = _read("crates/fullmag-fdm-sys/build.rs")

        self.assertIn("#define FULLMAG_FDM_ERR_UNSUPPORTED -9", fdm_header)
        self.assertIn("#define FULLMAG_FDM_ELASTODYNAMICS_ABI_V1 UINT32_C(1)", fdm_header)
        self.assertIn("#define FULLMAG_FDM_CAPABILITY_ELASTODYNAMICS_V1 (UINT64_C(1) << 3)", fdm_header)
        self.assertIn("#define FULLMAG_FDM_PIEZOELECTRIC_ABI_V1 UINT32_C(1)", fdm_header)
        self.assertIn("#define FULLMAG_FDM_CAPABILITY_PIEZOELECTRIC_V1 (UINT64_C(1) << 4)", fdm_header)

        self.assertIn("pub const FULLMAG_FDM_ERR_UNSUPPORTED: i32 = -9;", fdm_sys)
        self.assertIn("pub const FULLMAG_FDM_ELASTODYNAMICS_ABI_V1: u32 = 1;", fdm_sys)
        self.assertIn("pub const FULLMAG_FDM_CAPABILITY_ELASTODYNAMICS_V1: u64 = 1_u64 << 3;", fdm_sys)
        self.assertIn("pub const FULLMAG_FDM_PIEZOELECTRIC_ABI_V1: u32 = 1;", fdm_sys)
        self.assertIn("pub const FULLMAG_FDM_CAPABILITY_PIEZOELECTRIC_V1: u64 = 1_u64 << 4;", fdm_sys)

        expected_enums = [
            "fullmag_fdm_mech_mode",
            "fullmag_fdm_mech_layout",
            "fullmag_fdm_mech_linear_solver",
            "fullmag_fdm_mech_bc_kind",
        ]
        for enum_name in expected_enums:
            self.assertIn(f"}} {enum_name};", fdm_header)
            self.assertIn(f"pub enum {enum_name}", fdm_sys)

        expected_structs: dict[str, tuple[int, list[str]]] = {
            "fullmag_fdm_elastic_material_v1": (
                480,
                [
                    "density_kg_m3",
                    "c_voigt_upper_pa",
                    "eta_voigt_upper_pas",
                    "rayleigh_gamma_inv_s",
                    "b_mel_sym_pa",
                    "crystal_rot_row_major",
                    "symmetry_class",
                    "reserved0",
                ],
            ),
            "fullmag_fdm_mech_bc_desc_v1": (
                56,
                [
                    "face_id",
                    "kind",
                    "absorber_cells",
                    "drive_expr_id",
                    "target_reflection",
                    "cfs_f0_hz",
                    "prescribed_value",
                ],
            ),
            "fullmag_fdm_acoustic_drive_desc_v1": (
                136,
                [
                    "drive_kind",
                    "face_id",
                    "geometry_params",
                    "waveform_params",
                ],
            ),
            "fullmag_fdm_mech_checkpoint_v1": (
                48,
                [
                    "abi_version",
                    "struct_size",
                    "pitched_element_count",
                    "u_xyz_host",
                    "v_xyz_host",
                    "pml_psi_host",
                    "pml_psi_bytes",
                ],
            ),
            "fullmag_fdm_elastodynamics_desc_v1": (
                200,
                [
                    "abi_version",
                    "struct_size",
                    "mode",
                    "layout",
                    "linear_solver",
                    "mech_grid",
                    "mag_subgrid_offset",
                    "include_rotational_mel",
                    "hht_alpha",
                    "cfl_safety",
                    "linear_tol",
                    "adaptive_u_atol_m",
                    "adaptive_u_rtol",
                    "thermal_temperature_k",
                    "thermal_rng_seed",
                    "linear_max_iter",
                    "material_count",
                    "materials",
                    "domain_mask",
                    "material_id",
                    "cell_count",
                    "boundary_conditions",
                    "boundary_condition_count",
                    "acoustic_drive_count",
                    "acoustic_drives",
                ],
            ),
            "fullmag_fdm_floquet_1d_desc_v1": (
                96,
                [
                    "abi_version",
                    "struct_size",
                    "elastodynamics",
                    "m0_layers_xyz",
                    "u0_layers_xyz",
                    "k_xy_rad_per_m",
                    "gyromagnetic_ratio",
                    "gilbert_alpha",
                    "external_field_a_per_m",
                    "nz_mag",
                    "nz_mech",
                    "k_point_count",
                    "requested_mode_count",
                ],
            ),
            "fullmag_fdm_floquet_1d_result_v1": (
                32,
                [
                    "out_omega_re_rad_s",
                    "out_omega_im_rad_s",
                    "out_hybridization_chi_ph",
                    "out_eigenvectors_re_im",
                ],
            ),
            "fullmag_fdm_piezo_material_v1": (
                208,
                [
                    "piezo_active",
                    "reserved0",
                    "e_voigt_lab_c_m2",
                    "epsilon_s_lab_upper",
                    "free_charge_density_c_m3",
                ],
            ),
            "fullmag_fdm_electric_bc_desc_v1": (
                192,
                [
                    "kind",
                    "face_mask",
                    "material_id",
                    "electrode_index",
                    "finger_pairs",
                    "bipolar",
                    "env_kind",
                    "env_table_offset",
                    "env_table_count",
                    "env_interp_extrap",
                    "voltage_v",
                    "voltage_phasor_re_im",
                    "total_charge_c",
                    "center_m",
                    "direction_unit",
                    "pitch_m",
                    "metallization_ratio",
                    "aperture_m",
                    "frequency_hz",
                    "phase_rad",
                    "env_params",
                ],
            ),
            "fullmag_fdm_piezo_desc_v1": (
                80,
                [
                    "abi_version",
                    "struct_size",
                    "material_count",
                    "electric_bc_count",
                    "floating_electrode_count",
                    "gauss_solver_policy",
                    "gauss_rel_tol",
                    "gauss_abs_tol",
                    "materials",
                    "electric_bcs",
                    "env_times_s",
                    "env_values",
                    "env_table_len",
                ],
            ),
            "fullmag_fdm_piezo_scalars_v1": (
                48,
                [
                    "abi_version",
                    "struct_size",
                    "piezo_active",
                    "reserved0",
                    "e_elec_j",
                    "h_piezo_j",
                    "gauss_residual_norm",
                    "max_abs_phi_e_v",
                ],
            ),
            "fullmag_fdm_floquet_1d_piezo_layer_v1": (
                200,
                [
                    "piezo_active",
                    "reserved0",
                    "e_voigt_lab_c_m2",
                    "epsilon_s_lab_upper",
                ],
            ),
            "fullmag_fdm_floquet_1d_piezo_desc_v1": (
                32,
                [
                    "abi_version",
                    "struct_size",
                    "layer_count",
                    "electric_bc_z_minus",
                    "electric_bc_z_plus",
                    "reserved0",
                    "layers",
                ],
            ),
        }

        for struct_name, (expected_size, expected_fields) in expected_structs.items():
            c_fields = _extract_c_struct_fields(fdm_header, struct_name)
            r_fields = _extract_rust_struct_fields(fdm_sys, struct_name)
            self.assertEqual(c_fields, expected_fields, f"C fields mismatch for {struct_name}")
            self.assertEqual(r_fields, expected_fields, f"Rust fields mismatch for {struct_name}")
            self.assertRegex(
                fdm_header,
                rf"static_assert\(\s*sizeof\({struct_name}\)\s*==\s*{expected_size}",
                f"C header missing static_assert sizeof({struct_name}) == {expected_size}",
            )
            self.assertIn(
                struct_name,
                fdm_build,
                f"crates/fullmag-fdm-sys/build.rs must verify layout of {struct_name}",
            )

        self.assertIn("elastodynamics_abi_v1_layout_assertions.rs", fdm_build)
        self.assertIn("elastodynamics_abi_v1_layout_assertions.rs", fdm_sys)
        self.assertIn("typedef struct fullmag_fdm_cpu_hpc_backend fullmag_fdm_cpu_hpc_backend;", fdm_header)
        self.assertIn("pub struct fullmag_fdm_cpu_hpc_backend", fdm_sys)

        expected_fdm_fns = [
            "fullmag_fdm_context_bind_elastodynamics_v1",
            "fullmag_fdm_get_mech_checkpoint_v1",
            "fullmag_fdm_set_mech_checkpoint_v1",
            "fullmag_fdm_solve_floquet_1d_v1",
            "fullmag_fdm_cpu_hpc_backend_create_v1",
            "fullmag_fdm_cpu_hpc_solve_quasistatic_v1",
            "fullmag_fdm_cpu_hpc_solve_quasistatic_at_v1",
            "fullmag_fdm_cpu_hpc_solve_quasistatic_at_v2",
            "fullmag_fdm_cpu_hpc_step_elastodynamics_v1",
            "fullmag_fdm_cpu_hpc_backend_destroy_v1",
            "fullmag_fdm_context_set_piezo_v1",
            "fullmag_fdm_cpu_hpc_set_piezo_v1",
            "fullmag_fdm_backend_get_piezo_scalars_v1",
            "fullmag_fdm_cpu_hpc_get_piezo_scalars_v1",
            "fullmag_fdm_solve_floquet_1d_piezo_v1",
            "fullmag_fdm_solve_harmonic_balance_3d_piezo_v1",
        ]
        for fn_name in expected_fdm_fns:
            self.assertIn(f"{fn_name}(", fdm_header)
            self.assertIn(f"pub fn {fn_name}(", fdm_sys)

    def test_fem_mechanics_c_and_rust_abi_declarations_and_layout_assertions(self) -> None:
        fem_header = _read("native/include/fullmag_fem.h")
        fem_sys = _read("crates/fullmag-fem-sys/src/lib.rs")
        fem_build = _read("crates/fullmag-fem-sys/build.rs")

        self.assertIn("#define FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION 1u", fem_header)
        self.assertIn("pub const FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION: u32 = 1;", fem_sys)

        expected_structs: dict[str, tuple[int, list[str]]] = {
            "fullmag_fem_sponge_abl_desc_v1": (
                32,
                [
                    "region_marker",
                    "face_mask",
                    "thickness_m",
                    "max_damping_per_s",
                    "exponent",
                ],
            ),
            "fullmag_fem_mechanics_ext_v1": (
                104,
                [
                    "abi_version",
                    "struct_size",
                    "use_mitc6_ans_eas",
                    "use_b_bar_sri",
                    "has_explicit_rho_inf",
                    "reserved_pad",
                    "sponge_abls",
                    "sponge_abl_count",
                    "drive_envelopes",
                    "drive_envelope_count",
                    "loads",
                    "load_count",
                    "mech_abs_tol",
                    "sponge_abl_ramp_widths_m",
                    "sponge_abl_profile_kinds",
                    "sponge_abl_use_global_bbox",
                ],
            ),
            "fullmag_fem_elastic_region_desc_v1": (
                472,
                [
                    "cell_marker",
                    "symmetry_class",
                    "density_kg_per_m3",
                    "c_voigt_upper_pa",
                    "crystal_rotation_row_major",
                    "eta_mass_per_s",
                    "eta_kv_voigt_upper_pa_s",
                    "b_mel_constants_pa",
                    "include_lattice_rotation",
                    "reserved_pad",
                ],
            ),
            "fullmag_fem_mech_bc_desc_v1": (
                64,
                [
                    "facet_marker",
                    "bc_kind",
                    "value_xyz",
                    "pml_width_m",
                    "pml_target_reflection",
                    "pml_f0_hz",
                    "waveform_drive_index",
                    "reserved_pad",
                ],
            ),
            "fullmag_fem_acoustic_drive_desc_v1": (
                136,
                [
                    "drive_kind",
                    "target_marker",
                    "geometry_params",
                    "waveform_params",
                ],
            ),
            "fullmag_fem_mechanics_desc_v1": (
                128,
                [
                    "abi_version",
                    "struct_size",
                    "mode",
                    "displacement_order",
                    "time_scheme",
                    "linear_solver_policy",
                    "rho_inf",
                    "mech_rel_tol",
                    "dt_refactor_min_ratio",
                    "dt_refactor_max_ratio",
                    "max_frozen_pcg_iters",
                    "strong_coupling_corrector",
                    "thermal_temperature_k",
                    "thermal_rng_seed",
                    "regions",
                    "region_count",
                    "boundary_conditions",
                    "boundary_condition_count",
                    "acoustic_drives",
                    "acoustic_drive_count",
                ],
            ),
            "fullmag_fem_magnon_polaron_desc_v1": (
                88,
                [
                    "abi_version",
                    "struct_size",
                    "backend_handle",
                    "mechanics",
                    "m0_nodal_soa",
                    "u0_mech_nodal",
                    "k_vectors_rad_per_m",
                    "frequencies_hz",
                    "target_omega_rad_s",
                    "modal_residual_tol",
                    "k_point_count",
                    "freq_count",
                    "requested_mode_count",
                    "waveguide_2p5d_axis_z",
                ],
            ),
            "fullmag_fem_magnon_polaron_result_v1": (
                40,
                [
                    "out_omega_re_rad_s",
                    "out_omega_im_rad_s",
                    "out_hybridization_chi_ph",
                    "out_max_block_residual",
                    "out_modes_q_u_re_im",
                ],
            ),
            "fullmag_fem_region_piezo_v1": (
                208,
                [
                    "cell_marker",
                    "piezo_active",
                    "e_voigt_lab_c_m2",
                    "epsilon_s_lab_upper",
                    "free_charge_density_c_m3",
                ],
            ),
            "fullmag_fem_electric_bc_desc_v1": (
                200,
                [
                    "facet_marker",
                    "kind",
                    "face_mask",
                    "region_marker",
                    "electrode_index",
                    "finger_pairs",
                    "bipolar",
                    "env_kind",
                    "env_table_offset",
                    "env_table_count",
                    "env_interp_extrap",
                    "reserved0",
                    "voltage_v",
                    "voltage_phasor_re_im",
                    "total_charge_c",
                    "center_m",
                    "direction_unit",
                    "pitch_m",
                    "metallization_ratio",
                    "aperture_m",
                    "frequency_hz",
                    "phase_rad",
                    "env_params",
                ],
            ),
            "fullmag_fem_mechanics_piezo_ext_v1": (
                96,
                [
                    "abi_version",
                    "struct_size",
                    "potential_order",
                    "floating_electrode_count",
                    "gauss_solver_policy",
                    "reserved0",
                    "gauss_rel_tol",
                    "gauss_abs_tol",
                    "region_piezo",
                    "region_piezo_count",
                    "electric_bcs",
                    "electric_bc_count",
                    "env_times_s",
                    "env_values",
                    "env_table_len",
                ],
            ),
            "fullmag_fem_mechanics_piezo_telemetry_v1": (
                64,
                [
                    "abi_version",
                    "struct_size",
                    "piezo_active",
                    "potential_order",
                    "potential_dofs",
                    "floating_electrode_dofs",
                    "e_elec_j",
                    "h_piezo_j",
                    "gauss_residual_norm",
                    "max_abs_phi_e_v",
                ],
            ),
        }

        for struct_name, (expected_size, expected_fields) in expected_structs.items():
            c_fields = _extract_c_struct_fields(fem_header, struct_name)
            r_fields = _extract_rust_struct_fields(fem_sys, struct_name)
            self.assertEqual(c_fields, expected_fields, f"C fields mismatch for {struct_name}")
            self.assertEqual(r_fields, expected_fields, f"Rust fields mismatch for {struct_name}")
            self.assertRegex(
                fem_header,
                rf"static_assert\(\s*sizeof\({struct_name}\)\s*==\s*{expected_size}",
                f"C header missing static_assert sizeof({struct_name}) == {expected_size}",
            )
            self.assertIn(
                struct_name,
                fem_build,
                f"crates/fullmag-fem-sys/build.rs must verify layout of {struct_name}",
            )

        self.assertIn("mechanics_abi_v1_layout_assertions.rs", fem_build)
        self.assertIn("mechanics_abi_v1_layout_assertions.rs", fem_sys)

        expected_fem_fns = [
            "fullmag_fem_backend_configure_mechanics_v1",
            "fullmag_fem_backend_get_gpu_mechanics_amg_coarse_relax_type_v1",
            "fullmag_fem_backend_get_mechanics_solver_stats_v1",
            "fullmag_fem_solve_coupled_magnon_polaron_v1",
            "fullmag_fem_backend_configure_mechanics_piezo_v1",
            "fullmag_fem_backend_get_mechanics_piezo_telemetry_v1",
            "fullmag_fem_solve_coupled_magnon_polaron_piezo_v1",
        ]
        for fn_name in expected_fem_fns:
            self.assertIn(f"FULLMAG_FEM_API int {fn_name}(", fem_header)
            self.assertIn(f"pub fn {fn_name}(", fem_sys)

    def test_c_abi_stub_entrypoints_validate_abi_and_return_unsupported_or_unavailable(self) -> None:
        fdm_api = _read("backends/fdm/api/c_api.cpp")
        for fn_name in (
            "fullmag_fdm_context_bind_elastodynamics_v1",
            "fullmag_fdm_get_mech_checkpoint_v1",
            "fullmag_fdm_set_mech_checkpoint_v1",
            "fullmag_fdm_solve_floquet_1d_v1",
            "fullmag_fdm_cpu_hpc_backend_create_v1",
            "fullmag_fdm_cpu_hpc_solve_quasistatic_v1",
            "fullmag_fdm_cpu_hpc_solve_quasistatic_at_v1",
            "fullmag_fdm_cpu_hpc_solve_quasistatic_at_v2",
            "fullmag_fdm_cpu_hpc_step_elastodynamics_v1",
            "fullmag_fdm_cpu_hpc_backend_destroy_v1",
            "fullmag_fdm_context_set_piezo_v1",
            "fullmag_fdm_cpu_hpc_set_piezo_v1",
            "fullmag_fdm_backend_get_piezo_scalars_v1",
            "fullmag_fdm_cpu_hpc_get_piezo_scalars_v1",
            "fullmag_fdm_solve_floquet_1d_piezo_v1",
            "fullmag_fdm_solve_harmonic_balance_3d_piezo_v1",
        ):
            self.assertIn(f"{fn_name}(", fdm_api)
        self.assertIn("FULLMAG_FDM_ELASTODYNAMICS_ABI_V1", fdm_api)
        self.assertIn("FULLMAG_FDM_ERR_UNSUPPORTED", fdm_api)
        # Task 8 attached the native CUDA FDM GPU elastodynamics solver and advertises
        # FULLMAG_FDM_CAPABILITY_ELASTODYNAMICS_V1 when built with FULLMAG_HAS_CUDA.
        cap_fn = fdm_api.split("uint64_t fullmag_fdm_capability_bits_v1(void)")[1].split("}")[0]
        self.assertIn("FULLMAG_FDM_CAPABILITY_ELASTODYNAMICS_V1", cap_fn)

        # Floquet 1D spectral stub must validate non-zero counts against null pointers.
        floquet_fn = fdm_api.split("int fullmag_fdm_solve_floquet_1d_v1(")[1].split("int fullmag_fdm_cpu_hpc_backend_create_v1(")[0]
        self.assertIn("desc->nz_mag > 0 && desc->m0_layers_xyz == nullptr", floquet_fn)
        self.assertIn("desc->nz_mech > 0 && desc->u0_layers_xyz == nullptr", floquet_fn)
        self.assertIn("desc->k_point_count > 0 && desc->k_xy_rad_per_m == nullptr", floquet_fn)

        fem_api = _read("backends/fem/src/api.cpp")
        for fn_name in (
            "fullmag_fem_backend_configure_mechanics_v1",
            "fullmag_fem_backend_get_gpu_mechanics_amg_coarse_relax_type_v1",
            "fullmag_fem_backend_get_mechanics_solver_stats_v1",
            "fullmag_fem_solve_coupled_magnon_polaron_v1",
            "fullmag_fem_backend_configure_mechanics_piezo_v1",
            "fullmag_fem_backend_get_mechanics_piezo_telemetry_v1",
            "fullmag_fem_solve_coupled_magnon_polaron_piezo_v1",
        ):
            self.assertIn(f"int {fn_name}(", fem_api)
        self.assertIn("FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION", fem_api)
        self.assertIn("FULLMAG_FEM_ERR_UNAVAILABLE", fem_api)

        # Critical memory-safety invariant: ABI mismatch branch in magnon-polaron entrypoint
        # must NEVER read desc->backend_handle (offset 8) before struct_size is verified!
        mp_fn = fem_api.split("int fullmag_fem_solve_coupled_magnon_polaron_v1(")[1]
        abi_branch = mp_fn.split("if (desc->backend_handle == nullptr)")[0]
        self.assertNotIn(
            "desc->backend_handle",
            abi_branch,
            "ABI/struct_size check must not dereference or read desc->backend_handle before struct_size is verified",
        )
        self.assertIn("fullmag_fem_set_global_error(", abi_branch)
        self.assertIn("desc->k_point_count > 0 && desc->k_vectors_rad_per_m == nullptr", mp_fn)
        self.assertIn("desc->freq_count > 0 && desc->frequencies_hz == nullptr", mp_fn)


if __name__ == "__main__":
    unittest.main()
