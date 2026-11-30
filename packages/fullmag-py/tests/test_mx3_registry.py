"""Unit tests for the MuMax3 (.mx3) API registry and pure-Python stdlib."""

from __future__ import annotations

import json
import math
from pathlib import Path
from typing import Sequence
import unittest

try:
    from mx3.registry import (
        API_REGISTRY,
        METHOD_REGISTRY,
        MethodSpec,
        SymbolSpec,
        list_symbols,
        lookup_method,
        lookup_symbol,
    )
    from mx3.stdlib import (
        STDLIB_CONSTS,
        STDLIB_FUNCS,
        call_stdlib,
        fork_int,
        safe_int,
    )
except ModuleNotFoundError:
    from fullmag.importers.mx3.registry import (
        API_REGISTRY,
        METHOD_REGISTRY,
        MethodSpec,
        SymbolSpec,
        list_symbols,
        lookup_method,
        lookup_symbol,
    )
    from fullmag.importers.mx3.stdlib import (
        STDLIB_CONSTS,
        STDLIB_FUNCS,
        call_stdlib,
        fork_int,
        safe_int,
    )


SCRATCH_INVENTORY = Path(
    "/home/kkingstoun/.gemini/antigravity/brain/64262ced-7c28-4699-a9ba-e63a46556aee/scratch/mumax3_api_inventory.json"
)


class _DummySymbolic:
    is_symbolic = True

    def __init__(self, expr: str) -> None:
        self.expr = expr


class TestRegistry(unittest.TestCase):
    def test_exact_symbol_counts_and_schema(self) -> None:
        self.assertEqual(len(API_REGISTRY), 423)
        upstream = list_symbols(origin="upstream_3_12")
        fork = list_symbols(origin="fork_origin_master")
        self.assertEqual(len(upstream), 334)
        self.assertEqual(len(fork), 89)

        valid_origins = {"upstream_3_12", "fork_origin_master"}
        valid_statuses = {"exact", "partial", "harness", "unsupported"}
        for key, spec in API_REGISTRY.items():
            self.assertIsInstance(spec, SymbolSpec)
            self.assertEqual(spec.key, key)
            self.assertIn(spec.origin, valid_origins)
            self.assertIn(spec.mapping_status, valid_statuses)
            self.assertTrue(spec.name)

    def test_category_counts(self) -> None:
        expected = {
            "mesh_grid_pbc_geometry_shapes_regions": (36, 25),
            "material_parameters": (36, 2),
            "magnetization_initial_textures_loadfile": (16, 3),
            "fields_excitations_masks_time_dependence": (14, 10),
            "energy_fields_torques_custom_terms": (37, 1),
            "solvers_integrators_stages": (23, 3),
            "outputs_tables_snapshots_postprocessing": (52, 29),
            "extensions_ext": (48, 13),
            "math_stdlib_constants": (65, 2),
            "testing_utility": (7, 1),
        }
        for cat, (up_count, fork_count) in expected.items():
            with self.subTest(category=cat):
                all_cat = list_symbols(category=cat)
                up_cat = list_symbols(origin="upstream_3_12", category=cat)
                fork_cat = list_symbols(origin="fork_origin_master", category=cat)
                self.assertEqual(len(up_cat), up_count)
                self.assertEqual(len(fork_cat), fork_count)
                self.assertEqual(len(all_cat), up_count + fork_count)

    def test_lookup_symbol_case_rules_and_include_fork(self) -> None:
        # source is strictly case-sensitive
        self.assertIsNotNone(lookup_symbol("source"))
        self.assertIsNone(lookup_symbol("Source"))
        self.assertIsNone(lookup_symbol("SOURCE"))

        # World symbols are case-insensitive
        s1 = lookup_symbol("SetGridSize")
        s2 = lookup_symbol("setgridsize")
        s3 = lookup_symbol("SETGRIDSIZE")
        self.assertIsNotNone(s1)
        self.assertEqual(s1, s2)
        self.assertEqual(s2, s3)

        # Fork symbols obey include_fork flag
        self.assertIsNotNone(lookup_symbol("Nx", include_fork=True))
        self.assertIsNone(lookup_symbol("Nx", include_fork=False))
        self.assertIsNotNone(lookup_symbol("SpongeAlpha", include_fork=True))
        self.assertIsNone(lookup_symbol("SpongeAlpha", include_fork=False))

    def test_method_registry_and_lookup(self) -> None:
        self.assertEqual(len(METHOD_REGISTRY), 27)
        m1 = lookup_method("Shape", "transl")
        m2 = lookup_method("Shape", "TRANSL")
        m3 = lookup_method("engine.Shape", "Transl")
        self.assertIsInstance(m1, MethodSpec)
        self.assertEqual(m1, m2)
        self.assertEqual(m2, m3)

        # Fork-added Excitation.Revision is present; Go-exclusive methods are absent.
        self.assertIsNotNone(lookup_method("Excitation", "revision"))
        self.assertIsNone(lookup_method("RegionwiseScalar", "SetRegionFuncGo"))
        self.assertIsNotNone(lookup_method("Duration", "seconds"))

    def test_reconciled_mapping_statuses(self) -> None:
        expected = {
            "diamond": "exact",
            "eqtriangle": "exact",
            "hexagon": "exact",
            "archwaveguide": "unsupported",
            "sinwaveguide": "unsupported",
            "sinwaveguide2": "unsupported",
            "ext_setabsorbingboundary": "unsupported",
            "ext_setabsorbingboundaryadvanced": "unsupported",
            "ext_clearabsorbingboundary": "unsupported",
            "ext_autoabsorbingboundary": "unsupported",
            "runwhile": "unsupported",
            "autosave": "partial",
            "autosnapshot": "partial",
            "source": "exact",
            "t": "exact",
            "index2coord": "exact",
            "rand": "exact",
            "randexp": "exact",
            "randint": "exact",
            "randnorm": "exact",
            "randseed": "exact",
            "nregion": "exact",
            "readarrayfromstring": "exact",
            "readarrayfromfile": "exact",
        }
        for name, want_status in expected.items():
            spec = lookup_symbol(name)
            self.assertIsNotNone(spec, msg=name)
            assert spec is not None
            self.assertEqual(spec.mapping_status, want_status, msg=name)

    def test_cross_check_against_inventory_json_if_present(self) -> None:
        if not SCRATCH_INVENTORY.is_file():
            self.skipTest(f"Missing {SCRATCH_INVENTORY}")
        data = json.loads(SCRATCH_INVENTORY.read_text(encoding="utf-8"))
        inv_syms = data["symbols"]
        self.assertEqual(len(inv_syms), 423)

        inv_by_key = {
            ("source" if s["name"] == "source" else s["name"].lower()): s for s in inv_syms
        }
        self.assertEqual(set(API_REGISTRY.keys()), set(inv_by_key.keys()))
        for key, spec in API_REGISTRY.items():
            inv = inv_by_key[key]
            self.assertEqual(spec.name, inv["name"])
            self.assertEqual(spec.origin, inv["availability"])
            self.assertEqual(spec.category, inv["category"])

        inv_types = {t["name"]: t for t in data["exposed_types"]}
        self.assertEqual(set(METHOD_REGISTRY.keys()), set(inv_types.keys()))
        for type_name, inv_t in inv_types.items():
            expected_methods = {
                m["name"].lower()
                for m in (
                    inv_t.get("script_callable_methods", [])
                    + inv_t.get("fork_added_methods", [])
                )
            }
            actual_methods = {m.key for m in METHOD_REGISTRY[type_name]}
            self.assertEqual(actual_methods, expected_methods, msg=type_name)


class TestStdlib(unittest.TestCase):
    def test_safe_int_and_fork_int(self) -> None:
        self.assertEqual(safe_int(0), 0)
        self.assertEqual(safe_int(5), 5)
        self.assertEqual(safe_int(5.0), 5)
        self.assertEqual(safe_int(-12.0), -12)

        for bad in (True, False, "5", 1.5, float("nan"), float("inf"), 500e-9 / 1e-9):
            with self.subTest(bad=bad):
                with self.assertRaises((ValueError, TypeError)):
                    safe_int(bad)

        # 500e-9 / 1e-9 == 499.99999999999994 (1 ULP below 500.0)
        self.assertEqual(fork_int(500e-9 / 1e-9), 500)
        self.assertEqual(fork_int(math.nextafter(3.0, 0.0)), 3)
        self.assertEqual(fork_int(math.nextafter(3.0, 4.0)), 3)
        self.assertEqual(fork_int(2.9), 2)
        self.assertEqual(fork_int(-2.9), -2)
        for bad in (True, False, "5", float("nan"), float("inf"), float("-inf")):
            with self.subTest(bad=bad):
                with self.assertRaises((ValueError, TypeError)):
                    fork_int(bad)

    def test_stdlib_inventory_coverage(self) -> None:
        # 5 constants + 62 functions = 67 math_stdlib_constants entries
        self.assertEqual(set(STDLIB_CONSTS.keys()), {"true", "false", "pi", "inf", "mu0"})
        self.assertEqual(len(STDLIB_FUNCS), 62)
        for sym in list_symbols(category="math_stdlib_constants"):
            if sym.kind == "const":
                self.assertIn(sym.key, STDLIB_CONSTS)
            else:
                self.assertIn(sym.key, STDLIB_FUNCS)

    def test_math_helpers_and_edge_cases(self) -> None:
        self.assertEqual(STDLIB_FUNCS["heaviside"](-0.1), 0.0)
        self.assertEqual(STDLIB_FUNCS["heaviside"](0.0), 0.5)
        self.assertEqual(STDLIB_FUNCS["heaviside"](0.1), 1.0)

        self.assertEqual(STDLIB_FUNCS["sinc"](0.0), 1.0)
        self.assertAlmostEqual(STDLIB_FUNCS["sinc"](math.pi / 2), 2.0 / math.pi, places=15)

        self.assertAlmostEqual(STDLIB_FUNCS["norm"](0.0), 1.0 / math.sqrt(2.0 * math.pi), places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["norm"](1.0), math.exp(-0.5) / math.sqrt(2.0 * math.pi), places=15)

        self.assertEqual(STDLIB_FUNCS["sign"](-3.5), -1.0)
        self.assertEqual(STDLIB_FUNCS["sign"](0.0), 0.0)
        self.assertEqual(STDLIB_FUNCS["sign"](3.5), 1.0)

        self.assertEqual(STDLIB_FUNCS["pow10"](3), 1000.0)
        self.assertAlmostEqual(STDLIB_FUNCS["mod"](-5.5, 2.0), -1.5, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["remainder"](5.5, 2.0), -0.5, places=15)
        self.assertEqual(STDLIB_FUNCS["logb"](8.0), 3.0)
        self.assertEqual(STDLIB_FUNCS["ilogb"](8.0), 3)
        self.assertEqual(STDLIB_FUNCS["ldexp"](0.5, 4), 8.0)
        self.assertAlmostEqual(STDLIB_FUNCS["cbrt"](-27.0), -3.0, places=14)
        self.assertEqual(STDLIB_FUNCS["exp2"](10.0), 1024.0)
        self.assertEqual(STDLIB_FUNCS["trunc"](-3.9), -3.0)
        self.assertEqual(STDLIB_FUNCS["round"](2.5), 3.0)
        self.assertEqual(STDLIB_FUNCS["round"](-2.5), -3.0)
        self.assertTrue(STDLIB_FUNCS["isinf"](math.inf, 1))
        self.assertFalse(STDLIB_FUNCS["isinf"](math.inf, -1))
        self.assertTrue(STDLIB_FUNCS["isnan"](float("nan")))

    def test_bessel_functions_accuracy(self) -> None:
        # High-precision reference values verified directly against Go `math` package
        self.assertAlmostEqual(STDLIB_FUNCS["j0"](0.0), 1.0, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["j0"](2.4048255576957729), 0.0, places=14)
        self.assertAlmostEqual(STDLIB_FUNCS["j0"](10.0), -0.24593576445134832, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["j0"](35.0), -0.12684568275631258, places=15)

        self.assertAlmostEqual(STDLIB_FUNCS["j1"](0.0), 0.0, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["j1"](3.8317059702075123), 0.0, places=14)
        self.assertAlmostEqual(STDLIB_FUNCS["j1"](-2.0), -STDLIB_FUNCS["j1"](2.0), places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["j1"](10.0), 0.043472746168861424, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["j1"](35.0), 0.043990942179625639, places=15)

        self.assertAlmostEqual(STDLIB_FUNCS["jn"](2, 5.0), 0.0465651162777522, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["jn"](5, 35.0), -0.0015053072953907058, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["jn"](12, 5.0), 7.6278131660845533e-05, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["jn"](-3, 2.0), -STDLIB_FUNCS["jn"](3, 2.0), places=15)

        self.assertTrue(math.isinf(STDLIB_FUNCS["y0"](0.0)) and STDLIB_FUNCS["y0"](0.0) < 0)
        self.assertAlmostEqual(STDLIB_FUNCS["y0"](1.0), 0.08825696421567697, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["y0"](40.0), 0.12593641705826095, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["y1"](2.0), -0.10703243154093756, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["y1"](40.0), -0.005793505821549633, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["yn"](3, 5.0), 0.14626716269319279, places=15)
        self.assertAlmostEqual(STDLIB_FUNCS["yn"](5, 40.0), 0.031869448780850372, places=15)

    def test_sprint_sprintf_rng_time_and_symbolic_lift(self) -> None:
        rng_state: dict[str, object] = {}
        lifted: list[tuple[str, Sequence[object]]] = []

        def lift(name: str, args: Sequence[object]) -> _DummySymbolic:
            lifted.append((name, args))
            return _DummySymbolic(f"{name}(...)")

        # RNG determinism via randSeed
        call_stdlib("randSeed", [123], rng_state=rng_state, symbolic_lift=lift)
        a = call_stdlib("rand", [], rng_state=rng_state, symbolic_lift=lift)
        b = call_stdlib("randInt", [100], rng_state=rng_state, symbolic_lift=lift)
        call_stdlib("randSeed", [123], rng_state=rng_state, symbolic_lift=lift)
        self.assertEqual(call_stdlib("rand", [], rng_state=rng_state, symbolic_lift=lift), a)
        self.assertEqual(call_stdlib("randInt", [100], rng_state=rng_state, symbolic_lift=lift), b)
        self.assertGreaterEqual(call_stdlib("randExp", [], rng_state=rng_state, symbolic_lift=lift), 0.0)
        self.assertIsInstance(call_stdlib("randNorm", [], rng_state=rng_state, symbolic_lift=lift), float)

        # sprint and sprintf
        self.assertEqual(
            call_stdlib("sprint", ["a=", 1, "_b=", True], rng_state=rng_state, symbolic_lift=lift),
            "a=1_b=true",
        )
        self.assertEqual(
            call_stdlib("sprint", [1, 2], rng_state=rng_state, symbolic_lift=lift),
            "1 2",
        )
        self.assertEqual(
            call_stdlib("sprintf", ["m_%06d_%.2f_%v_%s", 7, 1.25, True, "ok"], rng_state=rng_state, symbolic_lift=lift),
            "m_000007_1.25_true_ok",
        )

        # now and since
        t0 = call_stdlib("now", [], rng_state=rng_state, symbolic_lift=lift)
        dur = call_stdlib("since", [t0], rng_state=rng_state, symbolic_lift=lift)
        self.assertGreater(dur.Seconds(), 0.0)

        # Symbolic lift on math funcs
        sym = _DummySymbolic("t")
        res = call_stdlib("sin", [sym], rng_state=rng_state, symbolic_lift=lift)
        self.assertIsInstance(res, _DummySymbolic)
        self.assertEqual(lifted[-1][0], "sin")


if __name__ == "__main__":
    unittest.main()
