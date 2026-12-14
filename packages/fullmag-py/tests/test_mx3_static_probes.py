"""Static MuMax3 demagnetizing-field observations in the canonical Python DSL."""

from __future__ import annotations

import ast
import json
import unittest

try:
    from mx3 import interpret_mx3, parse_mx3, translate_mx3
    from mx3.valid_bridge import build_valid_bridge_payload
except ModuleNotFoundError:
    from fullmag.importers.mx3 import interpret_mx3, parse_mx3, translate_mx3
    from fullmag.importers.mx3.valid_bridge import build_valid_bridge_payload


_MESH = """N := 2
c := 1e-9
SetGridSize(N, N, N)
SetCellSize(c, c, c)
Msat = 1 / mu0
tol := 5e-4
"""
_STATE = "m = Uniform(1, 0, 0)\n"
_READ = 'expect("kxx", B_demag.Average()[0], -1./3., tol)\n'


def _observables(script, results):
    """Run only the generated pure reporting hook on synthetic, non-reference field values."""
    hook = next(node for node in ast.parse(script).body
                if isinstance(node, ast.FunctionDef) and node.name == "compute_observables")
    namespace = {"__builtins__": {}}
    exec(compile(ast.Module(body=[hook], type_ignores=[]), "<probe-hook>", "exec"), namespace)
    return namespace["compute_observables"](results)["observables"]


class StaticProbeTests(unittest.TestCase):
    def test_cube_uses_one_probe_per_orientation_and_measures_all_components(self):
        source = _MESH
        expected = {}
        results = []
        for i, axis in enumerate("xyz"):
            direction = [int(i == j) for j in range(3)]
            source += f"m = uniform({direction[0]}, {direction[1]}, {direction[2]})\n"
            fields = [10 * (i + 1) + j for j in range(3)]
            results.append({"stage_id": f"probe_{i + 1}", "field_averages": {"B_demag": fields}})
            for j, component in enumerate("xyz"):
                label = "k" + axis + component
                source += f'expect("{label}", B_demag.Average()[{j}], {"-1./3." if i == j else "0"}, tol)\n'
                expected[label] = fields[j]

        result = translate_mx3(source)
        self.assertTrue(result.runnable, result.blockers)
        self.assertTrue(result.ast_valid)
        self.assertEqual(result.unsupported, [])
        self.assertEqual(result.coverage_summary["stages_count"], 3)
        self.assertEqual(result.harness, [
            f"L{i}: expect(...)" for i, line in enumerate(source.splitlines(), 1) if line.startswith("expect(")
        ])
        self.assertIn("study.disable_exchange()", result.script)
        self.assertNotRegex(result.script, r"\.add_(run|relax|minimize)\(|\.solver\(|\.save\(|0\.333333")
        measurements = _observables(result.script, results[::-1])
        self.assertEqual(list(measurements.items()), list(expected.items()))
        with self.assertRaises(KeyError):
            _observables(result.script, results[:-1])

        state = interpret_mx3(parse_mx3(source))
        self.assertEqual([stage.kind for stage in state.stages], ["static_probe"] * 3)
        self.assertEqual([stage.line for stage in state.stages], [8, 12, 16])
        for i, stage in enumerate(state.stages):
            self.assertEqual(stage.params_snapshot["m_initial"].args, tuple(int(i == j) for j in range(3)))

        bridge = build_valid_bridge_payload(source)
        self.assertEqual(bridge["fidelity_status"], "verified", bridge["fidelity_diagnostics"])
        self.assertEqual(bridge["canonical_python_script"], result.script)
        self.assertEqual(bridge["geometry_summary"]["stages_detected"], 3)
        self.assertEqual(bridge["geometry_summary"]["static_probes_detected"], 3)
        self.assertTrue(bridge["geometry_summary"]["runnable"])
        expects = bridge["extracted_expects"]
        self.assertEqual([item["observable_key"] for item in expects], list(expected))
        self.assertEqual([item["component"] for item in expects], list("xyz" * 3))
        self.assertTrue(all(item["kind"] == "scalar" and item["unit"] == "T"
                            and "comparison_issue" not in item for item in expects))
        self.assertEqual(bridge["static_demag_bindings"], [
            {"key": key, "stage_id": f"probe_{i // 3 + 1}", "axis": i % 3,
             "m": [int(j == i // 3) for j in range(3)]}
            for i, key in enumerate(expected)
        ])

    def test_bridge_binds_aliases_by_measurement_and_keeps_native_names_reserved(self):
        source = _MESH + _STATE + """old := B_demag.Average()
m = uniform(0, 3, -4)
expect("ovf_active_cells", B_demag.Average()[1], 0, tol)
expect("old", old[2], 0, tol)
"""
        bridge = build_valid_bridge_payload(source)
        self.assertEqual(bridge["static_demag_bindings"], [
            {"key": "expect:ovf_active_cells", "stage_id": "probe_2", "axis": 1, "m": [0, 3, -4]},
            {"key": "old", "stage_id": "probe_1", "axis": 2, "m": [1, 0, 0]},
        ])
        self.assertEqual(bridge["extracted_expects"][1]["actual_expr"], "old[2]")
        self.assertEqual(bridge["extracted_expects"][1]["line"], 11)
        self.assertEqual(_observables(bridge["canonical_python_script"], [
            {"stage_id": "probe_1", "field_averages": {"B_demag": [7, 8, 9]}},
            {"stage_id": "probe_2", "field_averages": {"B_demag": [1, 2, 3]}},
        ]), {"expect:ovf_active_cells": 2, "old": 9})

    def test_invalid_probe_mesh_returns_a_json_diagnostic_not_a_verified_study(self):
        for mesh in (_MESH.replace("N := 2", "N := 2.5"), _MESH.replace("1e-9", "1e309"),
                     _MESH.replace("1e-9", "1e308"), _MESH.replace("1e-9", "1e-306")):
            with self.subTest(mesh=mesh):
                bridge = build_valid_bridge_payload(mesh + _STATE + _READ)
                json.dumps(bridge, allow_nan=False)
                self.assertEqual(bridge["fidelity_status"], "blocked_by_fidelity")
                self.assertTrue(bridge["fidelity_diagnostics"])
                self.assertFalse(bridge["geometry_summary"]["runnable"])
                self.assertFalse(bridge.get("static_demag_bindings"))

    def test_bridge_rejects_unbound_static_readings_without_advertising_measurements(self):
        for command in (_READ + _READ, _READ.replace("tol)", "-1)"), _READ + "Run(1e-9)\n",
                        _READ.replace("[0]", "[3]"), _READ.replace("[0]", "[1.5]")):
            with self.subTest(command=command):
                bridge = build_valid_bridge_payload(_MESH + _STATE + command)
                self.assertEqual(bridge["fidelity_status"], "blocked_by_fidelity")
                self.assertTrue(bridge["fidelity_diagnostics"])
                self.assertFalse(bridge["geometry_summary"]["runnable"])
                self.assertFalse(bridge.get("static_demag_bindings"))
                self.assertNotIn("add_static_probe", bridge["canonical_python_script"])
                for item in bridge["extracted_expects"]:
                    self.assertTrue(item.get("comparison_issue"))
                    self.assertNotIn("observable_key", item)

    def test_aliased_average_keeps_its_original_state_and_repeated_assignment_is_a_reset(self):
        source = _MESH + "Aex = 2e-12\n" + _STATE + """old := B_demag.Average()
m.Set(uniform(0, 1, 0))
expect("new", b_DEMAG.average()[1], 0, tol)
expect("old", old[2], 0, tol)
m = uniform(0, 1, 0)
expect("last", B_demag.Average()[0], 0, tol)
"""
        result = translate_mx3(source)
        self.assertTrue(result.runnable, result.blockers)
        self.assertNotIn("disable_exchange", result.script)
        self.assertEqual(result.script.count("body.m = "), 3)
        self.assertEqual(_observables(result.script, [
            {"stage_id": f"probe_{i}", "field_averages": {"B_demag": [i * 10 + j for j in range(3)]}}
            for i in (1, 2, 3)
        ]), {"new": 21, "old": 12, "last": 30})

    def test_incomplete_or_unsupported_static_protocols_do_not_claim_runnable(self):
        for source in (
            _MESH + _READ + _STATE,
            _MESH + "m = uniform(0,0,0)\n" + _READ,
            _MESH + "m = randommag()\n" + _READ,
            _MESH + _STATE + "EnableDemag = false\n" + _READ,
            _MESH + _STATE + "SetPBC(1,0,0)\n" + _READ,
            _MESH + _STATE + "SetGeom(ellipsoid(c,c,c))\n" + _READ,
            _MESH + _STATE + _READ + "Msat = 1e6\n",
            _MESH + _STATE + _READ + "SetGridSize(4,4,4)\n",
            _MESH + _STATE + _READ + _READ,
            _MESH + _STATE + _READ.replace("tol)", "-1)"),
            _MESH + _STATE + _READ.replace("B_demag", "B_ext"),
            _MESH + _STATE + _READ + 'expect("extra", m.Average()[0], 0, tol)\n',
            _MESH + _STATE + _READ + "Run(1e-9)\n",
            _MESH + _STATE + "Run(1e-9)\n" + _STATE + _READ,
            _MESH + _STATE + "AutoSave(m, 1e-9)\n" + _READ,
            _MESH + _STATE + "TableAdd(E_total)\n" + _READ,
            _MESH + _STATE + "SetSolver(4)\n" + _READ,
        ):
            with self.subTest(source=source):
                result = translate_mx3(source)
                self.assertFalse(result.runnable)
                self.assertTrue(result.blockers)
                self.assertNotIn("add_static_probe", result.script)
                self.assertNotIn("compute_observables", result.script)

    def test_bindings_preserve_harness_metadata_and_avoid_oracle_name_collisions(self):
        names = ("name", "k x", "k_x", "mx_final", "e_total", "constructor", "a'b")
        source = _MESH + _STATE + "".join(_READ.replace("kxx", label) for label in names)
        state = interpret_mx3(parse_mx3(source))
        self.assertEqual([item.label for item in state.static_expects], list(names))
        for index, item in enumerate(state.static_expects):
            self.assertEqual((item.stage_id, item.line, item.component), ("probe_1", index + 8, 0))
            self.assertEqual((item.expected_value, item.tolerance), (-1 / 3, 5e-4))
        result = translate_mx3(source)
        self.assertTrue(result.runnable, result.blockers)
        readings = _observables(result.script, [{"stage_id": "probe_1", "field_averages": {"B_demag": [7, 8, 9]}}])
        self.assertEqual(readings, {("expect:" + label if i else label): 7 for i, label in enumerate(names)})

    def test_dynamic_harness_is_unchanged(self):
        result = translate_mx3(_MESH + _STATE + "Run(1e-9)\n" + 'expect("mx", m.Average()[0], 1, tol)\n')
        self.assertTrue(result.runnable)
        self.assertIn("study.stages.add_run(", result.script)
        self.assertNotIn("add_static_probe", result.script)


if __name__ == "__main__":
    unittest.main()
