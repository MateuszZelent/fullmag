#!/usr/bin/env python3
"""Source-contract verification for Task 3: fullmag-quantities, ProblemIR v0.3/v0.4, authoring, API/runner glue, and IR spec."""
from __future__ import annotations

import re
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent

NEW_QUANTITY_VARIANTS = (
    ("UDot", "u_dot"),
    ("EMel", "E_mel"),
    ("EdenEl", "eden_el"),
    ("EdenMel", "eden_mel"),
    ("EdenKinEl", "eden_kin_el"),
    ("OmegaRot", "omega_rot"),
    ("SigmaRot", "sigma_rot"),
    ("ModeHybridizationIndex", "mode_hybridization_index"),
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
    def test_a_eight_new_quantity_ids_present_across_catalog_registry_dataset_and_runner(self) -> None:
        id_rs = read_text("crates/fullmag-quantities/src/id.rs")
        catalog_rs = read_text("crates/fullmag-quantities/src/catalog.rs")
        registry_rs = read_text("crates/fullmag-quantities/src/registry.rs")
        dataset_rs = read_text("crates/fullmag-api/src/schemas/materialized_dataset.rs")
        runner_q_rs = read_text("crates/fullmag-runner/src/quantities.rs")

        self.assertIn("const CATALOG: [QuantitySpec; 64] = [", catalog_rs)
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
        for tensor_id in ("QuantityId::Eps", "QuantityId::Sigma"):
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
        for field in ("elasticity_modules", "magnetoelastic_modules", "acoustic_drives"):
            self.assertIn(field, scene_rs, f"SceneDocument missing {field}")
        self.assertIn('"solid" => PhysicsObjectTypeIR::Solid', graph_rs)
        self.assertIn("elasticity_to_magnetoelastic", graph_rs)
        self.assertIn("magnetoelastic_requires_object_elasticity", graph_rs)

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
            self.assertIn(
                "mechanical_domain_not_yet_materialized",
                text,
                f"{path} must fail closed for MechanicalDomain with mechanical_domain_not_yet_materialized",
            )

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


if __name__ == "__main__":
    unittest.main()
