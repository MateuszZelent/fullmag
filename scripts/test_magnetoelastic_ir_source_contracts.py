#!/usr/bin/env python3
"""Source-contract verification for Task 3: fullmag-quantities, ProblemIR v0.3/v0.4, authoring, API/runner glue, and IR spec."""
from __future__ import annotations

import re
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent

NEW_QUANTITY_VARIANTS = (
    ("UDot", "u_dot"),
    ("GlStrain", "gl_strain"),
    ("Pk1Stress", "pk1_stress"),
    ("Pk2Stress", "pk2_stress"),
    ("EMel", "E_mel"),
    ("EdenEl", "eden_el"),
    ("EdenMel", "eden_mel"),
    ("EdenKinEl", "eden_kin_el"),
    ("OmegaRot", "omega_rot"),
    ("SigmaRot", "sigma_rot"),
    ("ModeHybridizationIndex", "mode_hybridization_index"),
    ("Pressure", "pressure"),
    ("OmegaLatDot", "omega_lat_dot"),
    ("SigmaEdh", "sigma_edh"),
    ("PhiE", "phi_e"),
    ("EField", "e_field"),
    ("DField", "d_field"),
)

VOIGT_6_PROJECTION_VARIANTS = (
    ("Xx", "xx"),
    ("Yy", "yy"),
    ("Zz", "zz"),
    ("Yz", "yz"),
    ("Xz", "xz"),
    ("Xy", "xy"),
    ("Trace", "trace"),
    ("VonMises", "von_mises"),
)

FLOW_MAJOR_9_PROJECTION_VARIANTS = (
    "C0",
    "C1",
    "C2",
    "C3",
    "C4",
    "C5",
    "C6",
    "C7",
    "C8",
    "Frobenius",
    "SpinFlowX",
    "SpinFlowY",
    "SpinFlowZ",
)


def read_text(rel_path: str) -> str:
    return (REPO_ROOT / rel_path).read_text(encoding="utf-8")


class MagnetoelasticIrSourceContractTests(unittest.TestCase):
    def test_a_mechanics_quantity_ids_present_across_catalog_registry_dataset_and_runner(self) -> None:
        id_rs = read_text("crates/fullmag-quantities/src/id.rs")
        catalog_rs = read_text("crates/fullmag-quantities/src/catalog.rs")
        registry_rs = read_text("crates/fullmag-quantities/src/registry.rs")
        dataset_rs = read_text("crates/fullmag-api/src/schemas/materialized_dataset.rs")
        runner_q_rs = read_text("crates/fullmag-runner/src/quantities.rs")

        self.assertIn("const CATALOG: [QuantitySpec; QuantityId::ALL.len()] = [", catalog_rs)
        for variant, wire_name in NEW_QUANTITY_VARIANTS:
            self.assertRegex(id_rs, rf"\b{variant}\b", f"id.rs missing variant {variant}")
            self.assertIn(f'"{wire_name}"', id_rs, f"id.rs missing wire name {wire_name}")
            self.assertIn(f"QuantityId::{variant}", catalog_rs, f"catalog.rs missing {variant}")
            self.assertRegex(registry_rs, rf"\b{variant}\b", f"registry.rs missing {variant}")
            self.assertIn(f'#[serde(rename = "{wire_name}")]', dataset_rs, f"materialized_dataset.rs missing {wire_name}")
            self.assertIn(f"QuantityId::{variant} => Self::{variant}", dataset_rs)
            self.assertGreaterEqual(
                runner_q_rs.count(f"QuantityId::{variant}"),
                3,
                f"runner/src/quantities.rs must handle QuantityId::{variant} in fdm, multilayer, and fem plans",
            )

        # Eps and Sigma switched to TensorField and TensorFieldProvider
        for tensor_id in ("QuantityId::Eps", "QuantityId::Sigma", "QuantityId::GlStrain", "QuantityId::Pk1Stress", "QuantityId::Pk2Stress"):
            match = re.search(rf"id:\s*{re.escape(tensor_id)},[\s\S]{{0,350}}?shape:\s*QuantityShape::(\w+),", catalog_rs)
            self.assertIsNotNone(match, f"Could not find QuantitySpec for {tensor_id}")
            self.assertEqual(match.group(1), "TensorField", f"{tensor_id} must have QuantityShape::TensorField")
        self.assertRegex(registry_rs, r"TensorFieldProvider::new\([^)]*\)|for id in \[[^\]]*Eps[^\]]*Sigma[^\]]*\]")
        self.assertIn("TensorFieldProvider", registry_rs)

    def test_b_projection_tables_and_tensor_kind_separated(self) -> None:
        lib_rs = read_text("crates/fullmag-quantities/src/lib.rs")
        desc_rs = read_text("crates/fullmag-quantities/src/descriptor.rs")
        catalog_rs = read_text("crates/fullmag-quantities/src/catalog.rs")

        self.assertIn("QuantityTensorKind", lib_rs)
        self.assertIn("pub enum QuantityTensorKind", desc_rs)
        self.assertIn("SpinCurrentFlowMajor9", desc_rs)
        self.assertIn("SymmetricVoigt6", desc_rs)
        self.assertIn("pub enum QuantityDomain", desc_rs)
        self.assertIn("MechanicalDomain", desc_rs)
        self.assertIn('"mechanical_domain"', desc_rs)

        flow_match = re.search(
            r"FLOW_MAJOR_9_PROJECTIONS:\s*\[(?:Self|QuantityTensorProjection);\s*13\]\s*=\s*\[([\s\S]*?)\];",
            desc_rs,
        )
        self.assertIsNotNone(flow_match, "FLOW_MAJOR_9_PROJECTIONS [..; 13] missing in descriptor.rs")
        for token in FLOW_MAJOR_9_PROJECTION_VARIANTS:
            self.assertIn(token, flow_match.group(1))

        voigt_match = re.search(
            r"SYMMETRIC_VOIGT_6_PROJECTIONS:\s*\[(?:Self|QuantityTensorProjection);\s*8\]\s*=\s*\[([\s\S]*?)\];",
            desc_rs,
        )
        self.assertIsNotNone(voigt_match, "SYMMETRIC_VOIGT_6_PROJECTIONS [..; 8] missing in descriptor.rs")
        for variant, wire in VOIGT_6_PROJECTION_VARIANTS:
            self.assertIn(variant, voigt_match.group(1))
            self.assertIn(f'"{wire}"', desc_rs)

        self.assertIn("supports_symmetric_voigt_6_projections", desc_rs)
        self.assertIn("QuantityId::Eps", catalog_rs.split("const CATALOG")[0])
        self.assertIn("QuantityId::Sigma", catalog_rs.split("const CATALOG")[0])

    def test_c_problem_ir_v03_v04_study_and_scene_document_contracts(self) -> None:
        mech_rs = read_text("crates/fullmag-ir/src/mechanics.rs")
        lib_rs = read_text("crates/fullmag-ir/src/lib.rs")
        phys_rs = read_text("crates/fullmag-ir/src/physics_object.rs")
        study_rs = read_text("crates/fullmag-ir/src/study.rs")
        study_v04_rs = read_text("crates/fullmag-ir/src/study_v04.rs")
        plan_rs = read_text("crates/fullmag-ir/src/plan.rs")
        scene_rs = read_text("crates/fullmag-authoring/src/scene.rs")
        graph_rs = read_text("crates/fullmag-authoring/src/physics_graph.rs")

        for symbol in (
            "pub enum StiffnessTensorIR",
            "AnisotropicVoigt21",
            "Trigonal3m",
            "Tetragonal4mmm",
            "Orthorhombic",
            "Hexagonal",
            "pub enum AnisotropyReferenceIR",
            "StressFree",
            "Clamped",
            "pub enum MechanicalDampingIR",
            "MassProportional",
            "KelvinVoigt",
            "Rayleigh",
            "Combined",
            "RollerSymmetry",
            "Periodic",
            "LysmerKuhlemeyer",
            "AdeCfsPml",
            "pub struct ObjectElasticityModuleIR",
            "SpatialAbsorbingLayerIR",
            "pub struct ObjectMagnetoelasticModuleIR",
            "include_lattice_rotation",
            "include_shape_rotation",
            "include_barnett_gyromagnetic",
            "pub enum AcousticDriveIR",
            "IdtSurfaceTraction",
            "PicosecondLaserStrain",
            "HarmonicSurfaceTraction",
            "pub struct EquilibriumMechanicalStateIR",
            "pub struct ObjectPiezoelectricModuleIR",
            "pub enum ElectricBoundaryConditionIR",
            "DirichletPotential",
            "FloatingElectrode",
            "IdtVoltageDrive",
        ):
            self.assertIn(symbol, mech_rs, f"mechanics.rs missing {symbol}")

        # Preserve name: String on MagnetostrictionLawIR variants
        self.assertRegex(mech_rs, r"Cubic\s*\{\s*name:\s*String,\s*b1:\s*f64,\s*b2:\s*f64,?\s*\}")
        self.assertRegex(mech_rs, r"Isotropic\s*\{\s*name:\s*String,\s*lambda_s:\s*f64,?\s*\}")
        self.assertRegex(
            mech_rs,
            r"Hexagonal\s*\{\s*name:\s*String,\s*b1_pa:\s*f64,\s*b2_pa:\s*f64,\s*b3_pa:\s*f64,\s*b4_pa:\s*f64,?\s*\}",
        )

        # ProblemIR & ProblemIRWire (lib.rs)
        wire_section = lib_rs.split("struct ProblemIRWire")[1].split("impl ProblemIR {")[0]
        for field in (
            "elasticity_modules",
            "magnetoelastic_modules",
            "piezoelectric_modules",
            "electric_bcs",
            "acoustic_drives",
            "equilibrium_mechanical_state",
        ):
            self.assertIn(field, lib_rs.split("struct ProblemIRWire")[0], f"ProblemIR missing {field}")
            self.assertIn(field, wire_section, f"ProblemIRWire missing {field}")

        # PhysicsObjectTypeIR::Solid & ProblemIRV04 / ProblemIRV04Wire (physics_object.rs)
        self.assertRegex(phys_rs, r"pub enum PhysicsObjectTypeIR\s*\{[\s\S]*?\bSolid\b")
        v04_wire_section = phys_rs.split("struct ProblemIRV04Wire")[1].split("impl<'de> Deserialize<'de> for ProblemIRV04")[0]
        for field in (
            "elasticity_modules",
            "magnetoelastic_modules",
            "piezoelectric_modules",
            "electric_bcs",
            "acoustic_drives",
            "equilibrium_mechanical_state",
        ):
            self.assertIn(field, phys_rs.split("struct ProblemIRV04Wire")[0], f"ProblemIRV04 missing {field}")
            self.assertIn(field, v04_wire_section, f"ProblemIRV04Wire missing {field}")

        # PeriodicUnknownFamilyIR::DisplacementDynamic (plan.rs)
        self.assertRegex(plan_rs, r"pub enum PeriodicUnknownFamilyIR\s*\{[\s\S]*?\bDisplacementDynamic\b")

        # StudyIR and StudyIRV04 mechanics / coupled frequency-domain fields + StudyIRV04::mechanics
        for token in ("mechanics:", "include_mechanics:", "equilibrium_mechanics:", "mechanical_damping_policy:", "pub fn mechanics("):
            self.assertIn(token, study_rs, f"study.rs missing {token}")
            self.assertIn(token, study_v04_rs, f"study_v04.rs missing {token}")
        for field_literal in ('"mechanics"', '"include_mechanics"', '"equilibrium_mechanics"', '"mechanical_damping_policy"'):
            self.assertIn(field_literal, study_v04_rs, f"validate_v04_study_wire missing allowed field {field_literal}")

        # SceneDocument and PhysicsGraphIR
        for field in ("elasticity_modules", "magnetoelastic_modules", "piezoelectric_modules", "electric_bcs", "acoustic_drives"):
            self.assertIn(field, scene_rs, f"SceneDocument missing {field}")
        self.assertIn('"solid" => PhysicsObjectTypeIR::Solid', graph_rs)
        self.assertIn("elasticity_to_magnetoelastic", graph_rs)
        self.assertIn("magnetoelastic_requires_object_elasticity", graph_rs)
        self.assertIn("elasticity_to_piezoelectric", graph_rs)
        self.assertIn("piezoelectric_requires_object_elasticity", graph_rs)

    def test_d_explicit_three_way_quantity_domain_branching_in_api_handlers_and_session(self) -> None:
        session_rs = read_text("crates/fullmag-api/src/session.rs")
        for domain in ("QuantityDomain::MagneticOnly", "QuantityDomain::MechanicalDomain", "QuantityDomain::FullDomain"):
            self.assertIn(domain, session_rs, f"session.rs missing explicit 3-way branch for {domain}")

        data_handlers = (
            "crates/fullmag-api/src/router_v2/handlers/data/quantities.rs",
            "crates/fullmag-api/src/router_v2/handlers/data/fields.rs",
            "crates/fullmag-api/src/router_v2/handlers/data/inspection_field_provider.rs",
            "crates/fullmag-api/src/router_v2/handlers/data/planar_fields.rs",
        )
        for path in data_handlers:
            text = read_text(path)
            for domain in ("QuantityDomain::MagneticOnly", "QuantityDomain::MechanicalDomain", "QuantityDomain::FullDomain"):
                self.assertIn(domain, text, f"{path} missing explicit 3-way branch for {domain}")
            self.assertNotIn(
                "mechanical_domain_not_yet_materialized",
                text,
                f"{path} must lift the Task 3 mechanical_domain_not_yet_materialized placeholder in Task 15",
            )
        fields_rs = read_text("crates/fullmag-api/src/router_v2/handlers/data/fields.rs")
        self.assertIn('"mechanical_domain"', fields_rs)
        self.assertIn("serialize_field_vector_binary_v5", fields_rs)

    def test_e_ir_spec_documents_hydrostatic_offset_and_aligned_fdm_plan_heading(self) -> None:
        spec = read_text("docs/specs/problem-ir-magnetoelastic-v1.md")
        self.assertIn("magnetoelastic.rs:195", spec)
        self.assertIn(r"\frac{1}{3}", spec)
        self.assertIn("B_1 a", spec)
        self.assertIn("pure shear", spec.lower())
        self.assertIn("(mel-ir-fdm-virieux-imex-plan)=", spec)
        self.assertIn("FdmElastodynamicsPlanIR", spec)
        self.assertIn("`layout`", spec)
        self.assertNotIn("FdmMechanicalPlanIR", spec)

    def test_f_fem_planners_fail_closed_on_coupled_mechanics(self) -> None:
        fem_rs = read_text("crates/fullmag-plan/src/fem.rs")

        # plan_fem_frequency_response must bind (not wildcard-ignore) coupled mechanics fields,
        # reject stray equilibrium/damping metadata when !include_mechanics, and validate
        # certified equilibrium_mechanical_state when include_mechanics=true (Task 5).
        freq_fn = fem_rs.split("pub(crate) fn plan_fem_frequency_response")[1]
        self.assertNotIn("include_mechanics: _", freq_fn)
        self.assertNotIn("equilibrium_mechanics: _", freq_fn)
        self.assertNotIn("mechanical_damping_policy: _", freq_fn)
        self.assertIn("validate_certified_equilibrium_mechanical_state", freq_fn)
        self.assertIn("validate_deferred_v2_1_flags_and_gpu", freq_fn)
        self.assertIn("equilibrium_mechanics and mechanical_damping_policy require include_mechanics=true", freq_fn)

        # plan_fem_eigen must likewise bind coupled mechanics fields and enforce certified equilibrium.
        eigen_fn = fem_rs.split("pub(crate) fn plan_fem_eigen")[1].split(
            "pub(crate) fn plan_fem_frequency_response"
        )[0]
        self.assertIn("include_mechanics,", eigen_fn)
        self.assertIn("equilibrium_mechanics,", eigen_fn)
        self.assertIn("mechanical_damping_policy,", eigen_fn)
        self.assertIn("validate_certified_equilibrium_mechanical_state", eigen_fn)
        self.assertIn("validate_deferred_v2_1_flags_and_gpu", eigen_fn)
        self.assertIn("equilibrium_mechanics and mechanical_damping_policy require include_mechanics=true", eigen_fn)

    def test_g_v03_to_v04_migration_fails_closed_on_v2_mechanics_owners(self) -> None:
        phys_rs = read_text("crates/fullmag-ir/src/physics_object.rs")
        section = phys_rs.split('"elasticity_modules",')[1].split('root.remove("magnets")')[0]
        self.assertIn(".as_array_mut()", section)
        self.assertIn("expected an array", section)
        self.assertIn("required_string(", section)
        self.assertIn("unresolved legacy object", section)

    def test_h_resolve_field_scope_handles_mechanical_domain_and_rejects_airbox(self) -> None:
        fields_rs = read_text("crates/fullmag-api/src/router_v2/handlers/data/fields.rs")
        fn_body = fields_rs.split("fn resolve_field_scope(")[1].split("fn resolve_fdm_field_scope_from_carrier(")[0]
        self.assertIn("QuantityDomain::MechanicalDomain", fn_body)
        self.assertIn('scope_kind == "mechanical_domain"', fn_body)
        self.assertIn('scope_kind == "airbox"', fn_body)
        self.assertNotIn("mechanical_domain_not_yet_materialized", fn_body)

    def test_i_v2_mechanics_validation_shared_across_ir_v03_v04_and_authoring(self) -> None:
        ir_val = read_text("crates/fullmag-ir/src/validation.rs")
        ir_lib = read_text("crates/fullmag-ir/src/lib.rs")
        study_rs = read_text("crates/fullmag-ir/src/study.rs")
        study_v04_rs = read_text("crates/fullmag-ir/src/study_v04.rs")
        auth_val = read_text("crates/fullmag-authoring/src/validation.rs")

        # Shared canonical helper exported from fullmag-ir and called in v0.3, v0.4, and authoring
        self.assertIn("pub fn validate_v2_mechanics_components<'a>(", ir_val)
        self.assertIn("pub fn validate_v2_piezoelectric_components<'a>(", ir_val)
        self.assertIn("validate_v2_mechanics_components", ir_lib)
        self.assertIn("validate_v2_piezoelectric_components", ir_lib)
        self.assertIn("validate_v2_mechanics_components(", auth_val)
        self.assertIn("validate_v2_piezoelectric_components(", auth_val)
        self.assertNotIn("1e-9", auth_val.split("fn validate_scene_mechanics")[1].split("fn validate_dmi_scope_exclusivity")[0])

        # Exact 1e-12 SO(3) tolerance in shared validation
        v2_val_section = ir_val.split("const VOIGT21_DIAGONAL_INDICES")[1].split("pub(crate) fn validate_unique_names")[0]
        self.assertIn("const SO3_TOLERANCE: f64 = 1e-12;", v2_val_section)
        self.assertNotIn("1e-9", v2_val_section)

        # Physical checks: stiffness positivity/Born, Kelvin-Voigt diagonal indices, absorbing boundary,
        # duplicate object_id, mechanical_bcs (incl. AdeCfsPml), acoustic_drives + envelope, equilibrium state
        for token in (
            "3.0 * lambda_pa + 2.0 * mu_pa",
            "c11_pa + 2.0 * c12_pa",
            "[0, 6, 11, 15, 18, 20]",
            "validate_absorbing_boundary_config",
            "AdeCfsPml",
            "target_reflection",
            "metallization_ratio",
            "finger_pairs",
            "absorption_depth_m",
            "validate_time_envelope",
            "u0_tensor_id",
            "elastic_residual_norm",
            "duplicate elasticity module",
            "duplicate magnetoelastic module",
        ):
            self.assertIn(token, ir_val, f"fullmag-ir/src/validation.rs missing {token}")

        # ProblemIRV04::validate (validate_physics_object_problem) calls validate_v2_mechanics_components
        v04_fn = ir_val.split("pub(crate) fn validate_physics_object_problem(")[1].split("fn validate_object_region_reference(")[0]
        self.assertIn("validate_v2_mechanics_components(", v04_fn)
        self.assertIn("validate_study_mechanics_contract(", v04_fn)

        # Conflicting StudyIR.mechanics vs DynamicsIR::Llg.mechanics rejected (no silent shadowing)
        self.assertIn("pub fn has_conflicting_mechanics(", study_rs)
        self.assertIn("pub fn has_conflicting_mechanics(", study_v04_rs)
        self.assertIn("conflicts with study.dynamics.mechanics", ir_val)
        self.assertIn("conflicts with study.dynamics.mechanics", study_v04_rs)
        self.assertIn(
            "llg.mechanics requires a Magnetoelastic energy term or elasticity_modules / magnetoelastic_modules",
            ir_val,
        )

    def test_j_fix_round1_v03_v04_migration_preparation_topology_and_fredholm_sign(self) -> None:
        # Critical #2: migrate_v0_3_problem_ir_to_v0_4_in_place consumes root.remove("physics_objects")
        phys_rs = read_text("crates/fullmag-ir/src/physics_object.rs")
        mig_fn = phys_rs.split("fn migrate_v0_3_problem_ir_to_v0_4_in_place(")[1]
        self.assertIn('root.remove("physics_objects")', mig_fn)

        # Important #2: validate_virieux_3d_topology must NOT silently skip grids > 2_000_000
        mech_rs = read_text("crates/fullmag-plan/src/mechanics.rs")
        virieux_fn = mech_rs.split("fn validate_virieux_3d_topology(")[1].split("fn rotate_vec_by_quat_xyzw(")[0]
        self.assertNotIn("2_000_000", virieux_fn)
        self.assertNotIn("RollerSymmetry", virieux_fn)

        # Task 14 / PR review fix: preparation.rs materializes FdmEigen & FdmFrequencyResponse from fdm_base
        prep_rs = read_text("crates/fullmag-plan/src/preparation.rs")
        prep_fn = prep_rs.split("impl<'a> FdmPreparationEvidence<'a>")[1].split("fn new(")[0]
        self.assertIn("BackendPlanIR::FdmEigen(eigen)", prep_fn)
        self.assertIn("BackendPlanIR::FdmFrequencyResponse(response)", prep_fn)
        self.assertIn("Self::from_single_grid_plan(&eigen.fdm_base", prep_fn)
        self.assertIn("Self::from_single_grid_plan(&response.fdm_base", prep_fn)
        self.assertNotIn("fdm_coupled_spectral_pending_task14", prep_fn)

        # Important #4: lattice_torque_density must be +(m x grad_m e_ani), NOT -(m x grad_m e_ani)
        torque_fn = mech_rs.split("fn lattice_torque_density(")[1].split("fn rotational_hessian(")[0]
        self.assertNotIn("[-mx_g[0]", torque_fn)
        self.assertIn("cross3(m, g)", torque_fn)

    def test_k_fix_round2_external_audit_contracts(self) -> None:
        # P2.3: GlobalQuantityRow::scalar_value must wire e_mel / E_mel
        step_data = read_text("crates/fullmag-quantities/src/step_data.rs")
        self.assertIn('alias = "E_mel"', step_data)
        self.assertIn('pub e_mel: f64', step_data)
        self.assertIn('"e_mel" | "E_mel" => Some(self.e_mel)', step_data)

        # P0.1 & P0.2: Defense-in-depth runtime execution guards across runner & API worker
        runner_lib = read_text("crates/fullmag-runner/src/lib.rs")
        self.assertIn("fdm_bidirectional_mechanics_pending_task7_task8_task9", runner_lib)
        self.assertIn("fem_bidirectional_mechanics_pending_task10_task11", runner_lib)
        self.assertIn("fem_coupled_spectral_pending_task13", runner_lib)
        self.assertIn("pub fn validate_execution_plan_mechanics_support(", runner_lib)

        for rel_path, expected_call in (
            ("crates/fullmag-runner/src/dispatch.rs", "validate_execution_plan_mechanics_support("),
            ("crates/fullmag-runner/src/fdm/cpu/reference.rs", "execute_coupled_single_grid_fdm_cpu("),
            ("crates/fullmag-runner/src/fdm/cpu/multilayer_reference.rs", "FdmCpuElastodynamicsEngine::new("),
            ("crates/fullmag-runner/src/solvers/fdm/execute.rs", "validate_fdm_plan_mechanics_execution_support("),
            ("crates/fullmag-runner/src/solvers/fdm/execute.rs", "validate_fdm_multilayer_plan_mechanics_execution_support("),
            ("crates/fullmag-runner/src/fdm/gpu/cuda/native.rs", "ensure_cuda_elastodynamics_supported("),
            ("crates/fullmag-runner/src/fdm/gpu/cuda/multilayer.rs", "validate_fdm_multilayer_plan_mechanics_execution_support("),
            ("crates/fullmag-runner/src/native_fem.rs", "validate_fem_plan_mechanics_execution_support("),
            ("crates/fullmag-runner/src/frequency_response.rs", "validate_fem_frequency_response_mechanics_execution_support("),
            ("crates/fullmag-runner/src/fem/eigen_execution.rs", "validate_fem_eigen_mechanics_execution_support("),
            ("crates/fullmag-api/src/accepted_study_worker.rs", "validate_execution_plan_mechanics_support("),
        ):
            self.assertIn(expected_call, read_text(rel_path), f"{rel_path} missing guard {expected_call}")

    def test_l_fix_round3_runner_bypasses_and_magnetic_abl_target_reflection_rejection(self) -> None:
        # 1. Remaining P0.1/P0.2 runner bypasses guarded across interactive, hysteresis, fem_reference, fem/relax, dispatch, eigen
        runner_lib = read_text("crates/fullmag-runner/src/lib.rs")
        # Non-interactive entry allows FDM CPU double-precision via device-aware guard while rejecting hysteresis/GPU/FEM
        hyst_entry_slice = runner_lib.split("pub fn run_planned_problem_with_hysteresis_stage_id(")[1][:800]
        self.assertIn(
            "validate_execution_plan_mechanics_support_for_device(",
            hyst_entry_slice,
            "run_planned_problem_with_hysteresis_stage_id missing device-aware mechanics support guard",
        )
        for fn_name in (
            "pub fn run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_hysteresis_stage_id_and_fem_mesh_identity_and_autosave_root(",
            "pub fn run_problem_with_interactive_fdm_runtime_live_preview_interruptible(",
            "pub fn run_problem_with_interactive_fem_runtime_live_preview_interruptible(",
            "pub fn create_planned_interactive_runtime_with_stage_fem_mesh_asset_preview_cadence_and_frozen_spins_lifecycle(",
            "pub fn run_planned_problem_with_interactive_runtime_live_preview_interruptible(",
        ):
            fn_slice = runner_lib.split(fn_name)[1][:800]
            self.assertIn(
                "validate_execution_plan_mechanics_support(",
                fn_slice,
                f"{fn_name} in crates/fullmag-runner/src/lib.rs missing mechanics support guard",
            )

        hyst_rs = read_text("crates/fullmag-runner/src/hysteresis.rs")
        self.assertIn(
            "validate_execution_plan_mechanics_support(plan)?;",
            hyst_rs.split("pub(crate) fn run_planned_hysteresis_with_live_preview(")[1][:800],
        )

        inter_rs = read_text("crates/fullmag-runner/src/interactive_runtime.rs")
        fdm_inter = inter_rs.split("impl InteractiveFdmPreviewRuntime {")[1].split("impl InteractiveFemPreviewRuntime {")[0]
        self.assertGreaterEqual(
            fdm_inter.count("validate_fdm_plan_mechanics_execution_support("),
            5,
            "InteractiveFdmPreviewRuntime must guard create, create_from_plan, from_fdm_plan, execute_with_live_preview, execute_with_live_preview_streaming",
        )
        fem_inter = inter_rs.split("impl InteractiveFemPreviewRuntime {")[1].split("impl CpuInteractiveFdmPreviewRuntime {")[0]
        self.assertGreaterEqual(
            fem_inter.count("validate_fem_plan_mechanics_execution_support("),
            5,
            "InteractiveFemPreviewRuntime must guard create, create_from_plan, from_fem_plan, execute_with_live_preview, execute_with_live_preview_streaming",
        )

        unified_inter = read_text("crates/fullmag-runner/src/interactive/runtime.rs")
        self.assertIn(
            "validate_execution_plan_mechanics_support(&plan)?;",
            unified_inter.split("pub fn execute_streaming(")[1][:700],
        )
        self.assertIn(
            "validate_execution_plan_mechanics_support(plan)?;",
            unified_inter.split("pub fn execute_planned_streaming(")[1][:700],
        )

        fem_relax_rs = read_text("crates/fullmag-runner/src/fem/relax/mod.rs")
        self.assertGreaterEqual(
            fem_relax_rs.count("validate_fem_plan_mechanics_execution_support(plan)?;"),
            2,
            "fem/relax/mod.rs must guard both execute_fem_relax_in_mode and execute_fem_relax_with_context_in_mode",
        )
        fem_ref_rs = read_text("crates/fullmag-runner/src/fem_reference.rs")
        self.assertIn(
            "validate_fem_plan_mechanics_execution_support(plan)?;",
            fem_ref_rs.split("pub(crate) fn execute_reference_fem_with_context(")[1][:500],
        )
        dispatch_rs = read_text("crates/fullmag-runner/src/dispatch.rs")
        self.assertIn(
            "validate_fem_plan_mechanics_execution_support(&normalized_plan)?;",
            dispatch_rs.split("FemStaticPbcLane::ReferenceReduction => {")[1][:250],
        )
        self.assertIn(
            "validate_fem_eigen_mechanics_execution_support(plan)?;",
            dispatch_rs.split("pub(crate) fn execute_fem_eigen_with_progress_and_producer_identity_and_parallel_policy(")[1][:600],
        )
        self.assertIn(
            "validate_fem_eigen_mechanics_execution_support(plan)?;",
            dispatch_rs.split("pub(crate) fn execute_fem_eigen_with_progress_and_stage_handoff_and_producer_identity_and_parallel_policy(")[1][:700],
        )
        eigen_exec_rs = read_text("crates/fullmag-runner/src/fem/eigen_execution.rs")
        self.assertIn(
            "validate_fem_eigen_mechanics_execution_support(plan)?;",
            eigen_exec_rs.split("pub(crate) fn execute_gpu_fem_eigen_with_handoff_and_progress_and_producer_identity(")[1][:600],
        )
        self.assertIn(
            "validate_fem_eigen_mechanics_execution_support(plan)?;",
            eigen_exec_rs.split("fn execute_native_gpu_k0_kittel_modal(")[1][:600],
        )

        # 2. Magnetic SpatialAbsorbingLayer rejects target_reflection and max_damping <= 0 across IR, Plan, and Python
        abl_ir = read_text("crates/fullmag-ir/src/absorbing_boundary.rs")
        self.assertIn("pub fn validate_elastic_absorbing_boundary_layer(", abl_ir)
        self.assertIn("magnetic_absorbing_boundary_does_not_support_target_reflection", abl_ir)
        ir_val = read_text("crates/fullmag-ir/src/validation.rs")
        self.assertIn("validate_elastic_absorbing_boundary_layer(", ir_val)
        plan_abl = read_text("crates/fullmag-plan/src/spatial_absorber.rs")
        self.assertIn("magnetic_absorbing_boundary_does_not_support_target_reflection", plan_abl)
        py_abl = read_text("packages/fullmag-py/src/fullmag/model/absorbing_boundary.py")
        self.assertIn("magnetic_absorbing_boundary_does_not_support_target_reflection", py_abl)

    def test_m_task07_fix_round1_fail_closed_and_engine_contracts(self) -> None:
        # Finding 1: live callback and live preview paths remain strictly fail-closed in lib.rs,
        # and reference.rs / multilayer_reference.rs fail closed on live/checkpoint/terminal/PG-BB/ABM3.
        runner_lib = read_text("crates/fullmag-runner/src/lib.rs")
        for entry in ("callback", "live_preview"):
            with self.subTest(entry=entry):
                name = f"fn run_planned_problem_with_{entry}_artifact_context("
                body = runner_lib.split(name, 1)[1].split("\n}", 1)[0]
                before_artifacts, marker, _ = body.partition("let mut artifact_pipeline")
                self.assertTrue(marker, f"{entry} must start the artifact pipeline")
                self.assertIn("validate_execution_plan_mechanics_support(plan)?;", before_artifacts)
                self.assertNotIn("validate_execution_plan_mechanics_support_for_device(", body)

        ref_rs = read_text("crates/fullmag-runner/src/fdm/cpu/reference.rs")
        elasto_hook = ref_rs.split("if let Some(elasto_plan) = plan")[1][:600]
        self.assertIn("live.is_some()", elasto_hook)
        self.assertIn("has_coupled_checkpoint", elasto_hook)
        self.assertIn("terminal.is_some()", elasto_hook)

        ml_rs = read_text("crates/fullmag-runner/src/fdm/cpu/multilayer_reference.rs")
        ml_guard = ml_rs.split("if has_bidirectional_mech {", 1)[1].split("\n    }", 1)[0]
        self.assertIn("live.is_some() || checkpoint.is_some()", ml_guard)
        self.assertIn("if direct_multilayer_bb", ml_guard)
        self.assertIn("IntegratorChoice::Abm3", ml_guard)

        # Finding 2 & 3: real 4-subgrid Lebedev4Grid (dead stub removed) & production DP45/RK23+Hermite
        sg_rs = read_text("crates/fullmag-engine/src/fdm/cpu/elastodynamics/staggered_grid.rs")
        self.assertNotIn("Lebedev4SubgridAux", sg_rs)
        leb_rs = read_text("crates/fullmag-engine/src/fdm/cpu/elastodynamics/lebedev4.rs")
        self.assertIn("pub struct Lebedev4Grid", leb_rs)
        drv_rs = read_text("crates/fullmag-runner/src/fdm/cpu/elastodynamics_driver.rs")
        self.assertIn("step_dp45_hermite_coupled(", drv_rs)
        self.assertIn("step_rk23_hermite_coupled(", drv_rs)
        self.assertNotIn("_ => m.to_vec()", drv_rs)


if __name__ == "__main__":
    unittest.main()
