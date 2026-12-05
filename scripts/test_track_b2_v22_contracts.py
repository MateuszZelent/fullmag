#!/usr/bin/env python3
"""Source, planner, runner, and append-only C ABI / Rust FFI layout contracts for Track B2 v2.2.

Verifies all 3 Track B2 pillars across Rust IR, Planner, Runner, C headers, Rust -sys crates,
and C++ fail-closed stubs without running host cargo.
"""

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
    fields: list[str] = []
    for raw_stmt in match.group("body").split(";"):
        stmt = re.sub(r"\[[^\]]*\]", "", raw_stmt).strip()
        if not stmt:
            continue
        tokens = re.findall(r"[A-Za-z_][A-Za-z0-9_]*", stmt)
        if tokens:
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
    return re.findall(r"pub\s+([A-Za-z_][A-Za-z0-9_]*)\s*:", match.group("body"))


class TrackB2V22ContractTests(unittest.TestCase):
    def test_pillar1_taylor_hood_coupled_spectral_guard_is_lifted_and_wired(self) -> None:
        planner_mech = _read("crates/fullmag-plan/src/mechanics.rs")
        runner_mp = _read("crates/fullmag-runner/src/fem/magnon_polaron.rs")
        native_fem = _read("crates/fullmag-runner/src/native_fem.rs")

        self.assertNotIn("fem_coupled_spectral_taylor_hood_unsupported", planner_mech)
        self.assertNotIn("fem_coupled_spectral_taylor_hood_unsupported", runner_mp)
        self.assertIn("green_lagrange_spectral_unsupported_without_equilibrium_tangent", runner_mp)
        self.assertIn("fullmag_fem_solve_coupled_magnon_polaron_v22_v1", native_fem)
        self.assertIn("enable_taylor_hood_spectral: u32::from(mech.use_taylor_hood_p2_p1)", native_fem)

    def test_ir_schemas_migration_and_validation_hooks_present(self) -> None:
        ir_mech = _read("crates/fullmag-ir/src/mechanics.rs")
        ir_plan = _read("crates/fullmag-ir/src/plan.rs")
        ir_lib = _read("crates/fullmag-ir/src/lib.rs")
        ir_v04 = _read("crates/fullmag-ir/src/physics_object.rs")
        ir_val = _read("crates/fullmag-ir/src/validation.rs")
        auth_val = _read("crates/fullmag-authoring/src/validation.rs")
        api_auth = _read("crates/fullmag-api/src/router_v2/handlers/model/authoring.rs")

        for sym in (
            "pub enum ElasticKinematicsIR",
            "pub enum FiniteStrainConstitutiveModelIR",
            "pub struct NonlinearMechanicsSolverConfigIR",
            "pub enum MechanicalInterfaceIR",
            "SchoenbergLinearSlip",
        ):
            self.assertIn(sym, ir_mech)

        self.assertIn("pub struct ResolvedMechanicalInterfacePlanIR", ir_plan)
        self.assertIn("pub mechanical_interfaces: Vec<ResolvedMechanicalInterfacePlanIR>", ir_plan)
        self.assertIn("pub mechanical_interfaces: Vec<MechanicalInterfaceIR>", ir_lib)
        self.assertIn("pub mechanical_interfaces: Vec<MechanicalInterfaceIR>", ir_v04)
        self.assertIn('root.get_mut("mechanical_interfaces")', ir_v04)
        self.assertIn("pub fn validate_v22_mechanics_extensions<'a>(", ir_val)
        self.assertIn("fullmag_ir::validate_v22_mechanics_extensions(", auth_val)
        self.assertIn("fullmag_ir::validate_v22_mechanics_extensions(", api_auth)

    def test_planner_guards_and_lowering_present_across_fdm_and_fem(self) -> None:
        planner_mech = _read("crates/fullmag-plan/src/mechanics.rs")
        planner_fdm = _read("crates/fullmag-plan/src/fdm.rs")
        for token in (
            "v22_mechanics_requires_fp64",
            "green_lagrange_spectral_unsupported_without_equilibrium_tangent",
            "green_lagrange_incompatible_with_prescribed_strain",
            "green_lagrange_incompatible_with_fdm_imex_z_hevi",
            "green_lagrange_incompatible_with_spectral_z_thomas_pcg",
            "green_lagrange_requires_3d_fdm_grid",
            "green_lagrange_incompressible_mixed_up_unsupported",
            "schoenberg_interface_no_contact_faces",
            "resolve_fdm_mechanical_interfaces",
            "resolve_fem_mechanical_interfaces",
        ):
            self.assertIn(token, planner_mech)
        self.assertIn("green_lagrange_spectral_unsupported_without_equilibrium_tangent", planner_fdm)

    def test_fdm_v22_c_abi_and_rust_ffi_layout_parity(self) -> None:
        header = _read("native/include/fullmag_fdm.h")
        rs = _read("crates/fullmag-fdm-sys/src/lib.rs")
        cpp = _read("backends/fdm/api/c_api.cpp")

        expected_structs = {
            "fullmag_fdm_schoenberg_interface_v1": (232, 8),
            "fullmag_fdm_elastodynamics_v22_desc_v1": (72, 8),
            "fullmag_fdm_elastodynamics_v22_telemetry_v1": (56, 8),
            "fullmag_fdm_spectral_v22_interfaces_desc_v1": (32, 8),
        }
        for name, (size, align) in expected_structs.items():
            c_fields = _extract_c_struct_fields(header, name)
            r_fields = _extract_rust_struct_fields(rs, name)
            self.assertEqual(
                c_fields,
                r_fields,
                f"FDM v2.2 field mismatch between C header and Rust FFI for {name}",
            )
            self.assertRegex(header, rf"static_assert\(\s*sizeof\({name}\)\s*==\s*{size}")
            self.assertRegex(header, rf"static_assert\(\s*alignof\({name}\)\s*==\s*{align}")
            self.assertIn(f"assert!(std::mem::size_of::<{name}>() == {size});", rs)
            self.assertIn(f"assert!(std::mem::align_of::<{name}>() == {align});", rs)

        expected_fns = (
            "fullmag_fdm_context_set_elastodynamics_v22_v1",
            "fullmag_fdm_context_get_elastodynamics_v22_telemetry_v1",
            "fullmag_fdm_cpu_hpc_set_v22_v1",
            "fullmag_fdm_cpu_hpc_get_v22_telemetry_v1",
            "fullmag_fdm_solve_floquet_1d_v22_v1",
            "fullmag_fdm_solve_harmonic_balance_3d_v22_v1",
        )
        for fn in expected_fns:
            self.assertIn(fn, header, f"missing {fn} in fullmag_fdm.h")
            self.assertIn(f"pub fn {fn}(", rs, f"missing {fn} in fullmag-fdm-sys")
            self.assertIn(f"int {fn}(", cpp, f"missing {fn} stub in backends/fdm/api/c_api.cpp")

        # Verify runner calls all FDM v2.2 entrypoints
        self.assertIn(
            "fullmag_fdm_context_set_elastodynamics_v22_v1",
            _read("crates/fullmag-runner/src/fdm/gpu/cuda/elastodynamics_binding.rs"),
        )
        self.assertIn(
            "fullmag_fdm_cpu_hpc_set_v22_v1",
            _read("crates/fullmag-runner/src/fdm/cpu/native_hpc.rs"),
        )
        spectral_rs = _read("crates/fullmag-runner/src/fdm/spectral.rs")
        self.assertIn("fullmag_fdm_solve_floquet_1d_v22_v1", spectral_rs)
        self.assertIn("fullmag_fdm_solve_harmonic_balance_3d_v22_v1", spectral_rs)

    def test_fem_v22_c_abi_and_rust_ffi_layout_parity(self) -> None:
        header = _read("native/include/fullmag_fem.h")
        rs = _read("crates/fullmag-fem-sys/src/lib.rs")
        cpp = _read("backends/fem/src/api.cpp")

        expected_structs = {
            "fullmag_fem_region_v22_kinematics_v1": (16, 4),
            "fullmag_fem_schoenberg_interface_v1": (232, 8),
            "fullmag_fem_mechanics_v22_ext_v1": (72, 8),
            "fullmag_fem_mechanics_v22_telemetry_v1": (64, 8),
        }
        for name, (size, align) in expected_structs.items():
            c_fields = _extract_c_struct_fields(header, name)
            r_fields = _extract_rust_struct_fields(rs, name)
            self.assertEqual(
                c_fields,
                r_fields,
                f"FEM v2.2 field mismatch between C header and Rust FFI for {name}",
            )
            self.assertRegex(header, rf"static_assert\(\s*sizeof\({name}\)\s*==\s*{size}")
            self.assertRegex(header, rf"static_assert\(\s*alignof\({name}\)\s*==\s*{align}")
            self.assertIn(f"assert!(std::mem::size_of::<{name}>() == {size});", rs)
            self.assertIn(f"assert!(std::mem::align_of::<{name}>() == {align});", rs)

        expected_fns = (
            "fullmag_fem_backend_configure_mechanics_v22_v1",
            "fullmag_fem_backend_get_mechanics_v22_telemetry_v1",
            "fullmag_fem_solve_coupled_magnon_polaron_v22_v1",
        )
        for fn in expected_fns:
            self.assertIn(fn, header, f"missing {fn} in fullmag_fem.h")
            self.assertIn(f"pub fn {fn}(", rs, f"missing {fn} in fullmag-fem-sys")
            self.assertIn(f"int {fn}(", cpp, f"missing {fn} stub in backends/fem/src/api.cpp")

        native_fem = _read("crates/fullmag-runner/src/native_fem.rs")
        for fn in expected_fns:
            self.assertIn(fn, native_fem, f"missing runner FFI call to {fn}")


if __name__ == "__main__":
    unittest.main()
