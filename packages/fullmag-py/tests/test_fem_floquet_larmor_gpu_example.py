from __future__ import annotations

import ast
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
EXAMPLES = REPO_ROOT / "examples"


def _module(path: Path) -> ast.Module:
    return ast.parse(path.read_text(encoding="utf-8"), filename=str(path))


def _method_calls(tree: ast.Module, name: str) -> list[ast.Call]:
    return [
        node
        for node in ast.walk(tree)
        if isinstance(node, ast.Call)
        and isinstance(node.func, ast.Attribute)
        and isinstance(node.func.value, ast.Name)
        and node.func.value.id == "study"
        and node.func.attr == name
    ]


def _normalized_for_comparison(tree: ast.Module) -> ast.Module:
    body = []
    for node in tree.body:
        if (
            isinstance(node, ast.Expr)
            and isinstance(node.value, ast.Call)
            and isinstance(node.value.func, ast.Attribute)
            and isinstance(node.value.func.value, ast.Name)
            and node.value.func.value.id == "study"
            and node.value.func.attr == "exchange"
        ):
            continue
        body.append(node)
    tree.body = body
    if tree.body and isinstance(tree.body[0], ast.Expr) and isinstance(tree.body[0].value, ast.Constant):
        tree.body[0].value.value = "same-example-description"
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call) or not isinstance(node.func, ast.Attribute):
            continue
        if isinstance(node.func.value, ast.Name) and node.func.value.id == "study":
            if node.func.attr == "device":
                node.args[0] = ast.Constant("same-device-choice")
        elif isinstance(node.func.value, ast.Name) and node.func.value.id == "fm" and node.func.attr == "study":
            node.args[0] = ast.Constant("same-study-name")
    return tree


def test_gpu_larmor_example_requests_strict_fp64_and_explicit_exchange() -> None:
    cpu = _module(EXAMPLES / "fem_floquet_larmor_stability.py")
    gpu = _module(EXAMPLES / "fem_floquet_larmor_stability_gpu.py")

    devices = _method_calls(gpu, "device")
    assert len(devices) == 1
    assert ast.literal_eval(devices[0].args[0]) == "gpu"
    assert ast.literal_eval(next(k.value for k in devices[0].keywords if k.arg == "precision")) == "double"
    assert len(_method_calls(gpu, "mode")) == 1
    assert ast.literal_eval(_method_calls(gpu, "mode")[0].args[0]) == "strict"
    assert len(_method_calls(gpu, "exchange")) == 1
    assert len(_method_calls(gpu, "disable_demag")) == 1

    # The CPU example remains a separate reference. Apart from the explicit
    # exchange enablement and the requested device, the authored problems match.
    assert len(_method_calls(cpu, "device")) == 1
    assert ast.literal_eval(_method_calls(cpu, "device")[0].args[0]) == "cpu"
    assert ast.dump(_normalized_for_comparison(cpu), include_attributes=False) == ast.dump(
        _normalized_for_comparison(gpu), include_attributes=False
    )


def test_full_spectrum_only_changes_the_hill_band_and_requested_count() -> None:
    import fullmag as fm

    def stages(path: Path) -> list[dict]:
        loaded = fm.load_problem_from_script(path, lightweight_assets=True)
        studies = []
        for stage in loaded.stages:
            ir = stage.to_ir(
                requested_backend="fem",
                execution_mode="strict",
                execution_precision="double",
                include_geometry_assets=False,
                script_source=loaded.script_source,
            )
            request = ir["problem_meta"]["runtime_metadata"]["runtime_selection"]
            assert (request["backend"], request["device"]) == ("fem", "gpu")
            assert (request["execution_precision"], request["execution_mode"]) == ("double", "strict")
            studies.append(ir["study"])
        return studies

    orbit, hill = stages(EXAMPLES / "fem_floquet_larmor_stability_gpu.py")
    full_orbit, full_hill = stages(EXAMPLES / "validation" / "fem_floquet_larmor_full_gpu.py")
    assert orbit == full_orbit
    assert (hill["hill_harmonics"], hill["num_exponents"]) == (3, 2)
    assert full_hill == dict(hill, hill_harmonics=9, num_exponents=28)
