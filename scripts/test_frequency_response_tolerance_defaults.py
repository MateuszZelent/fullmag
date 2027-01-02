#!/usr/bin/env python3
"""Keep the default FEM driven-response solver settings in the solver only.

Recipes, examples and scripts may forward a tolerance or a demag iteration
limit chosen by the user. A numeric fallback next to the variable name would
silently replace the solver default, which is how 1e-3 and 1e-4 survived after
the defaults were tightened.
"""

from __future__ import annotations

import ast
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
NAMES = (
    "FULLMAG_FMR_RESPONSE_RTOL",
    "FULLMAG_FEM_FREQUENCY_RESPONSE_RTOL",
    "FULLMAG_FMR_DEMAG_RTOL",
    "FULLMAG_FEM_FREQUENCY_RESPONSE_DEMAG_RTOL",
    "FULLMAG_FMR_DEMAG_MAX_ITERATIONS",
    "FULLMAG_FEM_FREQUENCY_RESPONSE_DEMAG_MAX_ITERATIONS",
)
# ${X:-1e-3}, X=1e-3, env("X", 1e-3) and {"X": "1e-3"}.
NUMERIC_DEFAULT = re.compile(
    rf"\b(?:{'|'.join(NAMES)})\b[\"']?\s*(?::-|:|=|,)\s*[\"']?\.?\d"
)
# Studies with a response stage that deliberately author their own tolerances.
AUTHORED = {
    "examples/cofeb_finite_layer_qualification/cofeb_finite_layer_qualification.py": {
        ("fem_demag_solver", 1.0e-12)
    },
    "examples/fem_woodpile_ni28_refinement.py": {
        ("fem_demag_solver", 1.0e-12),
        ("add_frequency_response", 1.0e-9),
    },
}


def sources():
    yield from (ROOT / name for name in ("justfile", "compose.yaml"))
    for folder, suffixes in (
        ("examples", {".py"}),
        ("scripts", {".py", ".sh", ".ps1"}),
        (".github/workflows", {".yml"}),
    ):
        for path in sorted((ROOT / folder).rglob("*")):
            if path.suffix in suffixes and not path.name.startswith("test_"):
                yield path


def authored_tolerances(path: Path):
    """Return solver calls that set a tolerance in a script with a response stage."""
    calls = [
        (node.func.attr, {k.arg: k.value for k in node.keywords})
        for node in ast.walk(ast.parse(path.read_text(encoding="utf-8")))
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute)
    ]
    if not any(name == "add_frequency_response" for name, _ in calls):
        return set()
    found = set()
    for name, keywords in calls:
        if name == "fem_demag_solver":
            # Without rtol this call still authors the Python default of 1e-8.
            value = keywords.get("rtol")
        elif name == "add_frequency_response" and "solver_rtol" in keywords:
            value = keywords["solver_rtol"]
        else:
            continue
        found.add((name, value.value if isinstance(value, ast.Constant) else None))
    return found


class FrequencyResponseToleranceDefaultsTest(unittest.TestCase):
    def test_pattern_recognizes_each_form_of_a_numeric_default(self) -> None:
        name = NAMES[0]
        for text in (
            f'-e {name}="${{{name}:-1e-3}}"',
            f"export {name}=1e-3",
            f'env_float("{name}", 1e-3)',
            f'{{"{name}": "1e-3"}}',
        ):
            self.assertRegex(text, NUMERIC_DEFAULT)
        self.assertNotRegex(f'-e {name}="${{{name}:-}}"', NUMERIC_DEFAULT)

    def test_no_recipe_example_or_script_repeats_a_default(self) -> None:
        found = [
            f"{path.relative_to(ROOT)}:{number}: {line.strip()}"
            for path in sources()
            for number, line in enumerate(
                path.read_text(encoding="utf-8", errors="replace").splitlines(), 1
            )
            if NUMERIC_DEFAULT.search(line)
        ]
        self.assertEqual(found, [])

    def test_recipes_still_forward_an_explicit_setting(self) -> None:
        text = (ROOT / "justfile").read_text(encoding="utf-8")
        for name in (
            "FULLMAG_FMR_RESPONSE_RTOL",
            "FULLMAG_FMR_DEMAG_RTOL",
            "FULLMAG_FMR_DEMAG_MAX_ITERATIONS",
        ):
            self.assertIn(f'-e {name}="${{{name}:-}}"', text)

    def test_only_listed_studies_author_their_own_tolerance(self) -> None:
        found = {}
        for path in sorted((ROOT / "examples").rglob("*.py")):
            tolerances = authored_tolerances(path)
            if tolerances:
                found[path.relative_to(ROOT).as_posix()] = tolerances
        self.assertEqual(found, AUTHORED)

    def test_solver_owns_one_value_of_each_default(self) -> None:
        header = (
            ROOT / "backends/fem/cpu/frequency_domain/production_cpu_driven_response.hpp"
        ).read_text(encoding="utf-8")
        runner = (ROOT / "crates/fullmag-runner/src/frequency_response.rs").read_text(
            encoding="utf-8"
        )
        self.assertIn(
            "kProductionFrequencyResponseDefaultRelativeTolerance = 1.0e-6;", header
        )
        self.assertIn(
            "const FREQUENCY_RESPONSE_DEFAULT_DEMAG_RTOL: f64 = 1.0e-10;", runner
        )
        self.assertIn(
            "const FREQUENCY_RESPONSE_DEFAULT_DEMAG_MAX_ITERATIONS: u32 = 2000;", runner
        )


if __name__ == "__main__":
    unittest.main()
