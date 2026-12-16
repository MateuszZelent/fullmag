from __future__ import annotations

import ast
import contextlib
import inspect
import importlib
import importlib.util
import io
import json
from pathlib import Path
import re
import sys
import tempfile
import types
import unittest

_SRC_DIR = Path(__file__).resolve().parents[1] / "src"
if str(_SRC_DIR) not in sys.path:
    sys.path.insert(0, str(_SRC_DIR))

try:
    import fullmag as fm
except ModuleNotFoundError as _exc:
    if (_exc.name or "").startswith("fullmag"):
        raise
    fm = None  # type: ignore[assignment]


REPOSITORY_ROOT = Path(__file__).resolve().parents[3]
PUBLIC_DOCS_ROOT = REPOSITORY_ROOT / "public_docs/site"
WORKFLOW = REPOSITORY_ROOT / ".github/workflows/documentation.yml"

API_PARAMETER_OWNERS: dict[str, Path] = {
    "Material": Path("python-api/materials/material.md"),
    "Box": Path("python-api/geometry/primitives.md"),
    "Ferromagnet": Path("python-api/magnets-and-textures/ferromagnet.md"),
    "texture.uniform": Path("python-api/magnets-and-textures/uniform-texture.md"),
    "texture.random": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.random_seeded": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.vortex": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.antivortex": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.bloch_skyrmion": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.neel_skyrmion": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.antiskyrmion": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.skyrmionium": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.hopfion": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.vortex_wall": Path("python-api/magnets-and-textures/mumax3-compatibility.md"),
    "texture.hopfion_compact_support": Path(
        "python-api/magnets-and-textures/mumax3-compatibility.md"
    ),
    "texture.bimeron": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.domain_wall": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.two_domain": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.helical": Path("python-api/magnets-and-textures/preset-textures.md"),
    "texture.conical": Path("python-api/magnets-and-textures/preset-textures.md"),
    "TimeEvolution": Path("python-api/studies/time-evolution.md"),
    "LLG": Path("python-api/dynamics/llg.md"),
    "SaveField": Path("python-api/outputs/fields-and-scalars.md"),
    "SaveScalar": Path("python-api/outputs/fields-and-scalars.md"),
    "Problem": Path("python-api/problem/problem.md"),
    "DiscretizationHints": Path("python-api/discretization/discretization-hints.md"),
    "FDM": Path("python-api/meshing/fdm/index.md"),
    "FEM": Path("python-api/meshing/fem/index.md"),
    "MaterialParameterField.constant": Path(
        "python-api/materials/spatial-parameter-fields.md"
    ),
    "MaterialParameterField.linear": Path(
        "python-api/materials/spatial-parameter-fields.md"
    ),
    "MaterialParameterField.radial": Path(
        "python-api/materials/spatial-parameter-fields.md"
    ),
    "MaterialParameterField.sampled": Path(
        "python-api/materials/spatial-parameter-fields.md"
    ),
    "MaterialParameterField.surface_normal": Path(
        "python-api/materials/spatial-parameter-fields.md"
    ),
    "fm.fields.function": Path("python-api/materials/spatial-parameter-fields.md"),
    "fm.fields.vector_function": Path("python-api/materials/spatial-parameter-fields.md"),
    "ExchangeBiasInterface": Path("python-api/interactions/mtj-interfaces.md"),
    "InterfacialAnisotropy": Path("python-api/interactions/mtj-interfaces.md"),
    "TunnelBarrierInterface": Path("python-api/interactions/mtj-interfaces.md"),
    "ExternalCircuit": Path("python-api/interactions/mtj-interfaces.md"),
}

API_CONSTRUCTORS = (
    {
        "Material": fm.Material,
        "Box": fm.Box,
        "Ferromagnet": fm.Ferromagnet,
        "texture.uniform": fm.texture.uniform,
        "texture.random": fm.texture.random,
        "texture.random_seeded": fm.texture.random_seeded,
        "texture.vortex": fm.texture.vortex,
        "texture.antivortex": fm.texture.antivortex,
        "texture.bloch_skyrmion": fm.texture.bloch_skyrmion,
        "texture.neel_skyrmion": fm.texture.neel_skyrmion,
        "texture.antiskyrmion": fm.texture.antiskyrmion,
        "texture.skyrmionium": fm.texture.skyrmionium,
        "texture.hopfion": fm.texture.hopfion,
        "texture.vortex_wall": fm.texture.vortex_wall,
        "texture.hopfion_compact_support": fm.texture.hopfion_compact_support,
        "texture.bimeron": fm.texture.bimeron,
        "texture.domain_wall": fm.texture.domain_wall,
        "texture.two_domain": fm.texture.two_domain,
        "texture.helical": fm.texture.helical,
        "texture.conical": fm.texture.conical,
        "TimeEvolution": fm.TimeEvolution,
        "LLG": fm.LLG,
        "SaveField": fm.SaveField,
        "SaveScalar": fm.SaveScalar,
        "Problem": fm.Problem,
        "DiscretizationHints": fm.DiscretizationHints,
        "FDM": fm.FDM,
        "FEM": fm.FEM,
        "MaterialParameterField.constant": fm.MaterialParameterField.constant,
        "MaterialParameterField.linear": fm.MaterialParameterField.linear,
        "MaterialParameterField.radial": fm.MaterialParameterField.radial,
        "MaterialParameterField.sampled": fm.MaterialParameterField.sampled,
        "MaterialParameterField.surface_normal": fm.MaterialParameterField.surface_normal,
        "fm.fields.function": fm.fields.function,
        "fm.fields.vector_function": fm.fields.vector_function,
        "ExchangeBiasInterface": fm.ExchangeBiasInterface,
        "InterfacialAnisotropy": fm.InterfacialAnisotropy,
        "TunnelBarrierInterface": fm.TunnelBarrierInterface,
        "ExternalCircuit": fm.ExternalCircuit,
    }
    if fm is not None
    else {}
)


class PublicPythonApiDocumentationTests(unittest.TestCase):
    def test_parameter_tables_have_stable_markdown_columns(self) -> None:
        malformed: list[str] = []
        unescaped_pipe = re.compile(r"(?<!\\)\|")
        for relative_page in sorted(set(API_PARAMETER_OWNERS.values())):
            lines = (PUBLIC_DOCS_ROOT / relative_page).read_text(encoding="utf-8").splitlines()
            expected_columns: int | None = None
            for line_number, line in enumerate(lines, start=1):
                if not line.startswith("|"):
                    expected_columns = None
                    continue
                separators = len(unescaped_pipe.findall(line))
                if expected_columns is None:
                    expected_columns = separators
                if separators != expected_columns:
                    malformed.append(
                        f"{relative_page}:{line_number}: {separators} separators, "
                        f"expected {expected_columns}"
                    )
        self.assertEqual(malformed, [])

    @unittest.skipIf(fm is None, "requires fullmag runtime dependencies (numpy) in Docker DEV")
    def test_each_constructor_signature_is_complete_on_its_owner_page(self) -> None:
        missing: list[str] = []
        duplicate_owners: list[str] = []
        owner_pages = {
            path: (PUBLIC_DOCS_ROOT / path).read_text(encoding="utf-8")
            for path in set(API_PARAMETER_OWNERS.values())
        }
        for qualified_name, owner in API_PARAMETER_OWNERS.items():
            page = owner_pages[owner]
            constructor = API_CONSTRUCTORS[qualified_name]
            for parameter in inspect.signature(constructor).parameters.values():
                if parameter.kind in {
                    inspect.Parameter.VAR_POSITIONAL,
                    inspect.Parameter.VAR_KEYWORD,
                }:
                    continue
                token = f"`{qualified_name}.{parameter.name}`"
                if token not in page:
                    missing.append(f"{owner}: {token}")
                for other_owner, other_page in owner_pages.items():
                    if other_owner != owner and token in other_page:
                        duplicate_owners.append(f"{token}: {owner} and {other_owner}")
        self.assertEqual(missing, [], f"undocumented constructor parameters: {missing}")
        self.assertEqual(
            duplicate_owners,
            [],
            f"constructor parameters with multiple canonical API owners: {duplicate_owners}",
        )

    @unittest.skipIf(fm is None, "requires fullmag runtime dependencies (numpy) in Docker DEV")
    def test_each_authored_python_api_reference_has_a_valid_source_map(self) -> None:
        validator_path = REPOSITORY_ROOT / (
            ".agents/skills/scientific-documentation-contract/scripts/"
            "validate_scientific_docs.py"
        )
        spec = importlib.util.spec_from_file_location("validate_scientific_docs", validator_path)
        assert spec is not None and spec.loader is not None
        validator = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(validator)

        authored_pages = {
            *API_PARAMETER_OWNERS.values(),
            Path("python-api/materials/spatial-parameter-fields.md"),
            Path("python-api/problem/problem-ir.md"),
        }
        failures: dict[str, list[str]] = {}
        for relative_page in sorted(authored_pages):
            source_map = (PUBLIC_DOCS_ROOT / relative_page).with_suffix(".source-map.json")
            if not source_map.is_file():
                failures[str(relative_page)] = ["adjacent source map is missing"]
                continue
            manifest = json.loads(source_map.read_text(encoding="utf-8"))
            errors = validator.validate_page(REPOSITORY_ROOT, manifest)
            documented = {
                parameter["python"]
                for parameter in manifest.get("public_api", {}).get("parameters", [])
            }
            page_owners = [
                name for name, owner in API_PARAMETER_OWNERS.items() if owner == relative_page
            ]
            expected = {
                f"{name}.{parameter.name}"
                for name in page_owners
                for parameter in inspect.signature(API_CONSTRUCTORS[name]).parameters.values()
                if parameter.kind
                not in {inspect.Parameter.VAR_POSITIONAL, inspect.Parameter.VAR_KEYWORD}
            }
            if documented != expected:
                errors.append(
                    f"source-map parameters differ from constructor signature: "
                    f"missing={sorted(expected - documented)}, extra={sorted(documented - expected)}"
                )
            if errors:
                failures[str(relative_page)] = errors
        self.assertEqual(failures, {})

    @unittest.skipIf(fm is None, "requires fullmag runtime dependencies")
    def test_vortex_mtj_tutorial_loads_as_a_conservative_then_driven_sequence(self) -> None:
        from fullmag.runtime.loader import load_problem_from_script

        tutorial = (PUBLIC_DOCS_ROOT / "tutorials/vortex-mtj-inl-vpw34.md").read_text()
        blocks = re.findall(r"^```python\n(.*?)^```$", tutorial, re.MULTILINE | re.DOTALL)
        self.assertTrue(blocks)
        with tempfile.TemporaryDirectory() as tmp:
            extracted = Path(tmp) / "tutorial.py"
            extracted.write_text("\n".join(blocks), encoding="utf-8")
            example = REPOSITORY_ROOT / "examples/vortex_mtj_inl_vpw34_workflow.py"
            for script in (example, extracted):
                with self.subTest(script=script.name):
                    loaded = load_problem_from_script(script, lightweight_assets=True)
                    self.assertEqual(
                        [stage.entrypoint_kind for stage in loaded.stages],
                        ["flat_relax", "flat_hysteresis", "flat_iv_sweep",
                         "flat_bias_current_sweep", "flat_rf_frequency_sweep"],
                    )
                    equilibrium, *measurements = loaded.stages
                    self.assertFalse(equilibrium.problem.tunnel_barriers)
                    self.assertFalse(equilibrium.problem.external_circuits)
                    static = equilibrium.problem.interfacial_anisotropies
                    self.assertEqual([(i.K_s, i.vcma_xi) for i in static], [(1.2e-3, 0.0)])
                    for stage in measurements:
                        ir = stage.problem.to_ir(include_geometry_assets=False)
                        self.assertEqual(ir["external_circuits"][0]["tunnel_barrier_id"], "mgo_barrier")
                        self.assertEqual(ir["tunnel_barriers"][0]["id"], "mgo_barrier")
                        self.assertEqual(sum(i["K_s"] for i in ir["interfacial_anisotropies"]), 1.2e-3)
                        self.assertEqual(sum(i["vcma_xi"] for i in ir["interfacial_anisotropies"]), 35e-15)

    @unittest.skipIf(fm is None, "requires fullmag runtime dependencies")
    def test_nonlinear_orbit_examples_lower_to_the_documented_studies(self) -> None:
        # Parsing misses invalid combinations of saved phases and Hill orders.
        # Compare the actual stage inputs with the standalone reference models.
        def lower(path: Path) -> list[tuple[str, dict[str, object]]]:
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            return [
                (stage.stage_id, stage.problem.to_ir(include_geometry_assets=False))
                for stage in loaded.stages
            ]

        references = {
            "larmor_orbit": "examples/fem_floquet_larmor_stability.py",
            "frc_foldover": "examples/fem_floquet_frc_stability.py",
            "sot_anchor": "examples/validation/fem_autonomous_2c_sot.py",
        }
        checked = set()
        for page in (
            "python-api/studies/nonlinear-orbits.md",
            "numerical-methods/eigensolvers/floquet-stability.md",
        ):
            text = (PUBLIC_DOCS_ROOT / page).read_text(encoding="utf-8")
            blocks = re.findall(r"^```python\n(.*?)^```$", text, re.MULTILINE | re.DOTALL)
            studies = []
            for index, block in enumerate(blocks, 1):
                with self.subTest(page=page, block=index), tempfile.TemporaryDirectory() as tmp:
                    script = Path(tmp) / "orbit.py"
                    script.write_text(block, encoding="utf-8")
                    stages = lower(script)
                    for _, problem in stages:
                        study = problem["study"]
                        self.assertIsInstance(study, dict)
                        studies.append(study)
                        if study["kind"] == "floquet_stability":
                            source_id = study["orbit_stage_id"]
                            if source_id in references:
                                expected = lower(REPOSITORY_ROOT / references[source_id])
                                self.assertEqual(stages, expected)
                                checked.add(source_id)
            with self.subTest(page=page):
                fragments = re.findall(r"^```json\n(.*?)^```$", text, re.MULTILINE | re.DOTALL)
                self.assertTrue(fragments)
                for fragment in fragments:
                    self.assertIn(json.loads(fragment), studies)
        self.assertEqual(checked, set(references))

    def test_documentation_workflow_guards_python_api_contracts(self) -> None:
        publisher = WORKFLOW.read_text(encoding="utf-8")
        builder = WORKFLOW.with_name("documentation-build.yml").read_text(encoding="utf-8")
        rules = json.loads((REPOSITORY_ROOT / ".github/ci-required-paths.json").read_text())
        self.assertIn("uses: ./.github/workflows/documentation-build.yml", publisher)
        self.assertIn("packages/fullmag-py/**", rules["documentation"])
        self.assertIn("public_docs/site/python-api/**", rules["documentation"])
        self.assertIn("test_public_python_api_documentation.py", builder)


def _load_stdlib_module(fqname: str, rel_path: Path):
    """Import a pure-stdlib fullmag module in both Docker DEV and stdlib-only host runs."""
    if fm is not None:
        return importlib.import_module(fqname)
    for pkg_name, pkg_path in (
        ("fullmag", _SRC_DIR / "fullmag"),
        ("fullmag.runtime", _SRC_DIR / "fullmag" / "runtime"),
    ):
        if pkg_name not in sys.modules:
            stub = types.ModuleType(pkg_name)
            stub.__path__ = [str(pkg_path)]  # type: ignore[attr-defined]
            sys.modules[pkg_name] = stub
    if fqname in sys.modules:
        return sys.modules[fqname]
    spec = importlib.util.spec_from_file_location(fqname, _SRC_DIR / rel_path)
    if spec is None or spec.loader is None:
        raise ModuleNotFoundError(f"No module named {fqname!r}", name=fqname)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[fqname] = mod
    try:
        spec.loader.exec_module(mod)
    except Exception:
        sys.modules.pop(fqname, None)
        raise
    return mod


class DslSchemaV1ContractTests(unittest.TestCase):
    """CI drift guard and completeness checks for single-source dsl_schema.v1 (Plan C Task 1)."""

    def test_schema_meta_param_meta_and_inherit_doc_contract(self) -> None:
        meta_mod = _load_stdlib_module("fullmag._schema_meta", Path("fullmag/_schema_meta.py"))
        ParamMeta = meta_mod.ParamMeta
        inherit_doc = meta_mod.inherit_doc

        meta = ParamMeta(
            unit="s",
            min=0.0,
            max=1.0,
            exclusive_min=True,
            control="scientific_number",
            group="timestep_mode",
            alias_of="fix_dt",
            choices_ref="SUPPORTED_INTEGRATORS",
            scene_field="solver.fixed_timestep",
        )
        self.assertEqual(meta.unit, "s")
        self.assertTrue(meta.exclusive_min)
        self.assertEqual(meta.alias_of, "fix_dt")
        with self.assertRaises(Exception):
            meta.unit = "m"  # frozen dataclass

        def _src() -> None:
            """Source summary line."""

        @inherit_doc(_src)
        def _dst() -> None:
            pass

        @inherit_doc(_src)
        def _keep() -> None:
            """Own summary."""

        self.assertEqual(_dst.__doc__, "Source summary line.")
        self.assertEqual(_keep.__doc__, "Own summary.")

    def test_dsl_schema_snapshot_matches_builder_byte_for_byte(self) -> None:
        dsl_mod = _load_stdlib_module(
            "fullmag.runtime.dsl_schema", Path("fullmag/runtime/dsl_schema.py")
        )
        snapshot_path: Path = dsl_mod.DSL_SCHEMA_V1_PATH
        self.assertTrue(
            snapshot_path.is_file(),
            f"dsl_schema.v1.json snapshot missing at {snapshot_path}",
        )
        built = dsl_mod.build_dsl_schema_v1(REPOSITORY_ROOT)
        rendered = dsl_mod.serialize_dsl_schema_v1(built)
        on_disk = snapshot_path.read_text(encoding="utf-8")
        self.assertEqual(
            rendered,
            on_disk,
            "dsl_schema.v1.json is out of sync with build_dsl_schema_v1(); "
            "regenerate via `python3 -B -m fullmag.runtime.helper export-dsl-schema --out "
            "packages/fullmag-py/src/fullmag/runtime/dsl_schema.v1.json`",
        )
        self.assertEqual(built["schema_version"], "dsl_schema.v1")
        self.assertRegex(str(built["schema_sha256"]), r"^[0-9a-f]{64}$")
        self.assertEqual(
            set(built.keys()),
            {
                "schema_version",
                "schema_sha256",
                "commands",
                "attributes",
                "enums",
                "param_groups",
                "quantities",
            },
        )

    def test_dsl_schema_covers_core_classes_methods_units_enums_and_param_groups(self) -> None:
        dsl_mod = _load_stdlib_module(
            "fullmag.runtime.dsl_schema", Path("fullmag/runtime/dsl_schema.py")
        )
        schema = dsl_mod.build_dsl_schema_v1(REPOSITORY_ROOT)
        commands: dict[str, dict[str, object]] = schema["commands"]
        attributes: dict[str, dict[str, object]] = schema["attributes"]
        enums: dict[str, dict[str, object]] = schema["enums"]
        param_groups: dict[str, list[dict[str, object]]] = schema["param_groups"]

        # 1. Verify EVERY public method of StudyBuilder, StudyStagesBuilder, MagnetHandle, GeometryMeshHandle
        world_tree = ast.parse((_SRC_DIR / "fullmag/world.py").read_text(encoding="utf-8"))
        owner_prefix_map = {
            "StudyBuilder": "study.",
            "StudyStagesBuilder": "study.stages.",
            "MagnetHandle": "MagnetHandle.",
            "GeometryMeshHandle": "GeometryMeshHandle.",
        }
        missing_methods: list[str] = []
        empty_summaries: list[str] = []
        for cls_node in world_tree.body:
            if not isinstance(cls_node, ast.ClassDef) or cls_node.name not in owner_prefix_map:
                continue
            prefix = owner_prefix_map[cls_node.name]
            seen_names: set[str] = set()
            for item in cls_node.body:
                if not isinstance(item, ast.FunctionDef) or item.name.startswith("_"):
                    continue
                # Skip @property / @*.setter (documented under `attributes`, not `commands`)
                is_prop = any(
                    (isinstance(d, ast.Name) and d.id == "property")
                    or (isinstance(d, ast.Attribute) and d.attr in {"setter", "deleter"})
                    for d in item.decorator_list
                )
                if is_prop:
                    continue
                if item.name in seen_names:
                    continue
                seen_names.add(item.name)
                key = f"{prefix}{item.name}"
                if key not in commands:
                    missing_methods.append(key)
                    continue
                if not str(commands[key].get("summary", "")).strip():
                    empty_summaries.append(key)

        self.assertEqual(missing_methods, [], f"missing DSL commands: {missing_methods}")
        self.assertEqual(empty_summaries, [], f"commands missing summary: {empty_summaries}")

        # 2. Verify core fm.* constructors/functions are present with non-empty summaries
        for core_cmd in (
            "fm.Box",
            "fm.Cylinder",
            "fm.Sphere",
            "fm.Material",
            "fm.Ferromagnet",
            "fm.Demag",
            "fm.Exchange",
            "fm.InterfacialDMI",
            "fm.BulkDMI",
            "fm.UniaxialAnisotropy",
            "fm.CubicAnisotropy",
            "fm.TimeEvolution",
            "fm.Relaxation",
            "fm.Eigenmodes",
            "fm.FrequencyResponse",
            "fm.Hysteresis",
            "fm.LLG",
            "fm.FDM",
            "fm.FEM",
            "fm.Problem",
            "fm.SaveField",
            "fm.SaveScalar",
            "fm.FloquetBC",
            "fm.PeriodicBC",
            "fm.KPath",
            "fm.KPoint",
            "fm.Elasticity",
            "fm.MagnetoelasticCoupling",
            "fm.MechanicalBoundaryCondition",
            "fm.SpinDriftDiffusion",
            "fm.CurrentTransport",
            "fm.OerstedCylinder",
            "fm.RegionalFieldDrive",
            "fm.MaskAntenna",
            "fm.study",
            "fm.solver",
            "fm.b_ext",
            "fm.relax",
            "fm.run",
        ):
            self.assertIn(core_cmd, commands, f"missing core command {core_cmd}")
            self.assertTrue(
                str(commands[core_cmd].get("summary", "")).strip(),
                f"empty summary on {core_cmd}",
            )

        # 3. Verify SI units from cross-joined source-maps + ParamMeta
        def _param(cmd_key: str, pname: str) -> dict[str, object]:
            for p in commands[cmd_key]["params"]:  # type: ignore[index]
                if p["name"] == pname:
                    return p
            self.fail(f"param {pname!r} not found on {cmd_key!r}")

        self.assertEqual(_param("study.solver", "fix_dt").get("unit"), "s")
        self.assertEqual(_param("study.solver", "dt").get("alias_of"), "fix_dt")
        self.assertEqual(_param("study.b_ext", "magnitude").get("unit"), "T")
        self.assertEqual(_param("study.b_ext", "theta").get("unit"), "deg")
        self.assertEqual(_param("study.b_ext", "phi").get("unit"), "deg")
        self.assertEqual(_param("fm.b_ext", "theta").get("unit"), "deg")
        self.assertEqual(_param("fm.b_ext", "phi").get("unit"), "deg")
        self.assertEqual(_param("fm.ArrayAxisSpec", "step_rotation_euler_deg").get("unit"), "deg")
        self.assertEqual(_param("fm.Box", "size_or_x").get("unit"), "m")

        # Audit #10: scoped enum hints never attach eigenmode choices to unrelated commands
        rkky_target = _param("study.couplings.rkky", "target")
        self.assertNotIn("choices", rkky_target)
        self.assertNotIn("choices_ref", rkky_target)
        pm_operator = _param("fm.PlanarMonitor", "operator")
        self.assertNotIn("choices", pm_operator)
        self.assertNotIn("choices_ref", pm_operator)
        apm_norm = _param("fm.AntennaPortMode", "normalization")
        self.assertNotIn("choices", apm_norm)
        self.assertNotIn("choices_ref", apm_norm)
        self.assertEqual(
            _param("study.stages.add_eigenmodes", "target").get("choices_ref"),
            "SUPPORTED_EIGEN_TARGETS",
        )

        # Audit #10: internal world.py helpers & unexported symbols never appear as fm.* commands
        for internal_cmd in (
            "fm.scoped_world_state",
            "fm.begin_script_capture",
            "fm.finish_script_capture",
            "fm.capture_workspace_problem",
            "fm.capture_declared_stages",
            "fm.capture_executed_stages",
            "fm.capture_antenna_authoring_inventory",
            "fm.set_script_capture_lightweight_assets",
            "fm.AbsorbingBoundaryLayers",
        ):
            self.assertNotIn(
                internal_cmd,
                commands,
                f"internal helper {internal_cmd!r} leaked into dsl_schema.v1 commands",
            )
        self.assertEqual(_param("GeometryMeshHandle.configure", "hmax").get("alias_of"), "maximum_element_size")
        self.assertEqual(_param("GeometryMeshHandle.configure", "hmin").get("alias_of"), "minimum_element_size")
        self.assertEqual(_param("study.stages.add_relax", "tolA").get("alias_of"), "tolT")
        self.assertIn("MagnetHandle.Ms", attributes)
        self.assertEqual(attributes["MagnetHandle.Ms"].get("unit"), "A/m")
        self.assertEqual(attributes["MagnetHandle.Aex"].get("unit"), "J/m")
        self.assertEqual(attributes["MagnetHandle.alpha"].get("unit"), "1")

        # 4. Verify promoted SUPPORTED_* and MagnetHandle.visualization() enums have explicit choices
        for enum_key in (
            "SUPPORTED_INTEGRATORS",
            "SUPPORTED_RELAXATION_ALGORITHMS",
            "SUPPORTED_EIGEN_OPERATORS",
            "SUPPORTED_EIGEN_TARGETS",
            "SUPPORTED_EQUILIBRIUM_SOURCES",
            "SUPPORTED_EIGEN_NORMALIZATIONS",
            "SUPPORTED_EIGEN_DAMPING_POLICIES",
            "SUPPORTED_RELAX_MECHANICS",
            "SUPPORTED_RUN_MECHANICS",
            "SUPPORTED_MECHANICAL_SOLVERS",
            "SUPPORTED_MECHANICAL_SCHEMES",
            "SUPPORTED_SPIN_WAVE_BCS",
            "SUPPORTED_MAGNETOSTATIC_BCS",
            "SUPPORTED_FREQUENCY_RESPONSE_SOLVER_METHODS",
            "SUPPORTED_FREQUENCY_RESPONSE_PRECONDITIONERS",
            "SUPPORTED_AUTOSAVE_LAYOUTS",
            "SUPPORTED_AUTOSAVE_FORMATS",
            "SURFACE_COLOR_SOURCE",
            "GEOMETRY_SCOPE",
            "VECTOR_DOMAIN",
            "VECTOR_COLOR_MODE",
            "FIELD_COMPONENT",
        ):
            self.assertIn(enum_key, enums, f"missing enum {enum_key}")
            self.assertGreater(len(enums[enum_key]["values"]), 0)  # type: ignore[arg-type]

        # Visualization params carry explicit choices
        for viz_param in (
            "surface_color_source",
            "geometry_scope",
            "vector_domain",
            "vector_color_mode",
            "field_component",
        ):
            p = _param("MagnetHandle.visualization", viz_param)
            self.assertTrue(
                bool(p.get("choices")) or bool(p.get("choices_ref")),
                f"MagnetHandle.visualization.{viz_param} missing explicit choices",
            )

        # 5. Verify required param_groups for Box, b_ext, solver, add_relax, Demag
        for group_owner in (
            "fm.Box",
            "study.b_ext",
            "study.solver",
            "study.stages.add_relax",
            "fm.Demag",
        ):
            self.assertIn(group_owner, param_groups, f"missing param_groups for {group_owner}")
            self.assertGreater(len(param_groups[group_owner]), 0)

    def test_export_dsl_schema_helper_subcommand(self) -> None:
        dsl_mod = _load_stdlib_module(
            "fullmag.runtime.dsl_schema", Path("fullmag/runtime/dsl_schema.py")
        )
        # Import helper via stdlib loader if numpy absent
        if fm is not None:
            helper = importlib.import_module("fullmag.runtime.helper")
        else:
            from test_script_builder_statement_ir import _import_runtime_helper

            helper = _import_runtime_helper()

        stdout = io.StringIO()
        with contextlib.redirect_stdout(stdout):
            rc = helper.main(["export-dsl-schema"])
        self.assertEqual(rc, 0)
        parsed = json.loads(stdout.getvalue())
        self.assertEqual(parsed["schema_version"], "dsl_schema.v1")
        self.assertEqual(parsed["schema_sha256"], dsl_mod.build_dsl_schema_v1(REPOSITORY_ROOT)["schema_sha256"])

        with tempfile.TemporaryDirectory(prefix="fullmag-dsl-schema-") as tmp:
            out_path = Path(tmp) / "dsl_schema.v1.json"
            stdout2 = io.StringIO()
            with contextlib.redirect_stdout(stdout2):
                rc2 = helper.main(["export-dsl-schema", "--out", str(out_path)])
            self.assertEqual(rc2, 0)
            self.assertEqual(
                out_path.read_text(encoding="utf-8"),
                dsl_mod.DSL_SCHEMA_V1_PATH.read_text(encoding="utf-8"),
            )

    def test_dsl_schema_completeness_clean_units_enums_and_all_textures(self) -> None:
        dsl_mod = _load_stdlib_module(
            "fullmag.runtime.dsl_schema", Path("fullmag/runtime/dsl_schema.py")
        )
        schema = dsl_mod.build_dsl_schema_v1(REPOSITORY_ROOT)
        commands: dict[str, dict[str, object]] = schema["commands"]
        attributes: dict[str, dict[str, object]] = schema["attributes"]
        enums: dict[str, dict[str, object]] = schema["enums"]

        # All 21 real fm.texture.* presets present and bogus from_function absent
        tex_cmds = {k for k in commands if k.startswith("fm.texture.")}
        self.assertEqual(len(tex_cmds), 21)
        self.assertNotIn("fm.texture.from_function", commands)
        for preset in ("vortex", "neel_skyrmion", "bloch_skyrmion", "bimeron", "domain_wall", "hopfion"):
            self.assertIn(f"fm.texture.{preset}", commands)

        # Previously missing active handles, fluent geometry ops, factories, and model classes
        for required_cmd in (
            "study.monitors.add_planar",
            "study.airbox.visualization",
            "study.field_drives.add",
            "study.terms.add",
            "study.add_simpleantenna.arbitrary_mask",
            "AlphaControl.absorbing_boundary",
            "MechanicalBoundaryHandle.clamped",
            "MagnetizationHandle.set",
            "Geometry.translate",
            "Geometry.rotate",
            "fm.ElasticMaterial",
            "fm.MagnetoelasticMaterial",
            "fm.fields.linear",
            "fm.RegionRef",
            "fm.MonitorTarget.object",
            "fm.PlanarExtent.target_bounds",
            "fm.PlanarFrame.xy",
            "fm.Simulation",
        ):
            self.assertIn(required_cmd, commands, f"missing command {required_cmd}")
        self.assertIn("SolidHandle.material", attributes)
        self.assertEqual(attributes["MagnetHandle.Ms"].get("quantity_id"), "mat_ms")

        # 0 broken LaTeX units, 0 single-choice ["auto"] traps, 0 empty meanings
        for cmd_id, cmd in commands.items():
            for param in cmd["params"]:  # type: ignore[index]
                unit = param.get("unit")
                if unit is not None:
                    self.assertNotIn("\\", str(unit), f"broken LaTeX unit on {cmd_id}.{param['name']}: {unit}")
                self.assertNotEqual(
                    param.get("choices"),
                    ["auto"],
                    f"float | Literal['auto'] collapsed into single-option select on {cmd_id}.{param['name']}",
                )
                self.assertTrue(
                    str(param.get("meaning") or "").strip(),
                    f"missing meaning on {cmd_id}.{param['name']}",
                )

        # Hybrid float | Literal["auto"] controls use quantity_or_auto with SI unit "s"
        for cmd_id, pname in (
            ("study.stages.add_relax", "dt"),
            ("study.tableautosave", "every"),
            ("study.save", "every"),
            ("fm.SaveField", "every"),
        ):
            param = next(p for p in commands[cmd_id]["params"] if p["name"] == pname)  # type: ignore[index]
            self.assertEqual(param.get("control"), "quantity_or_auto", f"{cmd_id}.{pname}")
            self.assertEqual(param.get("unit"), "s", f"{cmd_id}.{pname}")

        # Key runtime/study enums are wired and all enums carry human-readable labels
        for cmd_id, pname, expected_enum in (
            ("study.engine", "backend", "BackendTarget"),
            ("study.device", "spec", "ExecutionDevice"),
            ("study.device", "precision", "ExecutionPrecision"),
            ("study.mode", "execution_mode", "ExecutionMode"),
            ("study.demag", "realization", "DemagRealization"),
        ):
            param = next(p for p in commands[cmd_id]["params"] if p["name"] == pname)  # type: ignore[index]
            self.assertEqual(param.get("choices_ref"), expected_enum, f"{cmd_id}.{pname}")
        for enum_id, enum_spec in enums.items():
            labels = enum_spec.get("labels")
            self.assertIsInstance(labels, dict, f"missing labels map on enum {enum_id}")
            self.assertGreater(len(labels), 0, f"empty labels map on enum {enum_id}")

        # doc_path no longer polluted by cross-referenced parameter tables
        self.assertNotEqual(
            commands["study.stages.add_relax"].get("doc_path"),
            "python-api/interactions/magnetoelastic.md",
        )


if __name__ == "__main__":
    unittest.main()
