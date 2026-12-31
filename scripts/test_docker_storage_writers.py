"""Contract checks for the DEV storage writer registry. No engine needed."""
from __future__ import annotations

import ast
from dataclasses import replace
from pathlib import Path
import re
import unittest
from unittest.mock import Mock, patch

import docker_build_control as control


ROOT = Path(__file__).resolve().parents[1]
TOKEN = "a" * 32


def phase_choices(expr, scope, tree):
    """Expand only the finite expressions used by the production launchers."""
    if isinstance(expr, ast.Constant) and isinstance(expr.value, str):
        return {expr.value}
    if isinstance(expr, ast.IfExp):
        return phase_choices(expr.body, scope, tree) | phase_choices(expr.orelse, scope, tree)
    if isinstance(expr, ast.BinOp) and isinstance(expr.op, ast.Add):
        return {a + b for a in phase_choices(expr.left, scope, tree)
                for b in phase_choices(expr.right, scope, tree)}
    if isinstance(expr, ast.Name):
        nodes = tree.body if expr.id == "PHASE" else ast.walk(scope)
        assignments = [node.value for node in nodes if isinstance(node, ast.Assign)
                       and any(isinstance(t, ast.Name) and t.id == expr.id for t in node.targets)]
        if len(assignments) == 1:
            return phase_choices(assignments[0], scope, tree)
        if expr.id == "kind" and not assignments:
            loops = [n for n in ast.walk(scope) if isinstance(n, ast.For)
                     and isinstance(n.target, ast.Tuple) and ast.unparse(n.target.elts[0]) == "kind"]
            if len(loops) == 1 and isinstance(loops[0].iter, ast.Tuple):
                return set().union(*(phase_choices(pair.elts[0], scope, tree)
                                     for pair in loops[0].iter.elts))
    if ast.unparse(expr) == "profile.phase":
        classes = [n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "StopProfile"]
        if len(classes) == 1:
            # The enum is a finite set. Do not accept an unrelated profile object.
            if not any(isinstance(n, ast.Assign) and ast.unparse(n.targets[0]) == "profile"
                       and ast.unparse(n.value) == "stop_profile(args)" for n in ast.walk(scope)):
                raise AssertionError("unclassified profile")
            return {"stop-" + ast.literal_eval(n.value.elts[0])
                    for n in classes[0].body if isinstance(n, ast.Assign)}
    raise AssertionError("unclassified dynamic phase " + ast.unparse(expr))


def operation_phases(source):
    tree = ast.parse(source)
    parents = {child: node for node in ast.walk(tree) for child in ast.iter_child_nodes(node)}
    phases = set()
    for call in ast.walk(tree):
        if not (isinstance(call, ast.Call) and isinstance(call.func, ast.Attribute)
                and call.func.attr == "operation"):
            continue
        scope = call
        while not isinstance(scope, (ast.FunctionDef, ast.AsyncFunctionDef, ast.Module)):
            scope = parents[scope]
        index = 1 if ast.unparse(call.func.value).endswith("BuildControl") else 0
        value = (call.args[index] if len(call.args) > index
                 else next(kw.value for kw in call.keywords if kw.arg == "phase"))
        phases.update(phase_choices(value, scope, tree))
    return phases


class WriterSourceTests(unittest.TestCase):
    def test_build_control_rejects_an_unknown_phase_before_a_probe_or_helper(self):
        instance = control.BuildControl.__new__(control.BuildControl)
        instance.namespace = ""
        instance.space = Mock(side_effect=AssertionError("unregistered writer reached storage"))
        with patch.object(control.subprocess, "Popen") as start:
            with self.assertRaisesRegex(control.BuildControlError, "Unregistered"):
                with instance.operation("new-qa-cache", {}):
                    self.fail("unregistered writer admitted")
            instance.space.assert_not_called()
            start.assert_not_called()

    def test_dynamic_phase_must_have_a_finite_classification(self):
        with self.assertRaisesRegex(AssertionError, "dynamic phase"):
            operation_phases("control.operation(request.phase, {})")
        self.assertEqual(operation_phases("control.operation(phase='inspection' if x else 'activation')"),
                         {"activation", "inspection"})

    def test_selected_writer_registry_belongs_to_the_pinned_launcher(self):
        import docker_helper_source as helpers
        import docker_storage_writers as writers
        name = "scripts/docker_storage_writers.py"
        self.assertIn(name, helpers.PRODUCTION_LAUNCHER_FILES)
        with patch.dict("sys.modules", docker_dev=control):
            self.assertEqual(helpers.current_executed_files()[name], Path(writers.__file__))

    def test_all_build_control_operations_have_a_journal_and_an_activation_decision(self):
        import docker_storage_writers as writers
        from docker_activation_history_inventory import KNOWN_ROOTS, EXCLUDED_ROOTS

        phases = set()
        for path in sorted((ROOT / "scripts").glob("*.py")):
            if path.name.startswith("test_"):
                continue
            source = path.read_text(encoding="utf-8")
            if re.search(r"\.\s*operation\s*\(", source):
                with self.subTest(script=path.name):
                    phases.update(operation_phases(source))
        self.assertEqual(phases, set(writers.CONTROL_WRITERS))
        self.assertEqual(phases - KNOWN_ROOTS, set())
        self.assertEqual(phases & EXCLUDED_ROOTS, {"verification"})
        for phase in phases:
            spec = writers.CONTROL_WRITERS[phase]
            self.assertEqual(spec.phase, phase)
            self.assertEqual(spec.subpath, phase + "/attempts/{attempt}")
            self.assertEqual(spec.max_generations, control._attempt_limit(phase))
            self.assertGreater(spec.max_growth_bytes, control.MAX_LOG_BYTES)
            self.assertTrue(all((spec.writer_id, spec.owner, spec.lock, spec.mount, spec.data_kind,
                                 spec.evidence, spec.terminal_event, spec.consumer_check)))

    def test_literal_control_roots_and_cargo_targets_are_reviewed(self):
        import docker_storage_writers as writers
        from docker_activation_history_inventory import KNOWN_ROOTS

        for path in sorted((ROOT / "scripts").glob("*.py")):
            if path.name.startswith("test_"):
                continue
            source = path.read_text(encoding="utf-8")
            if not re.search(r"(?:control|probe)\s*\.\s*write(?:_bytes)?\s*\(", source):
                continue
            for node in ast.walk(ast.parse(source)):
                if not (isinstance(node, ast.Call) and node.args and isinstance(node.func, ast.Attribute)
                        and node.func.attr in {"write", "write_bytes"}
                        and ast.unparse(node.func.value) in {"control", "self.control", "probe"}):
                    continue
                expr = node.args[0]
                while isinstance(expr, ast.BinOp) and isinstance(expr.op, ast.Add):
                    expr = expr.left
                if isinstance(expr, ast.JoinedStr) and expr.values:
                    expr = expr.values[0]
                if isinstance(expr, ast.Constant) and isinstance(expr.value, str) and "/" in expr.value:
                    self.assertIn(expr.value.split("/")[0], KNOWN_ROOTS, f"{path.name}:{node.lineno}")

        for relative in ("scripts", "docker", "testlab/adapters", "crates"):
            for path in (ROOT / relative).rglob("*"):
                if not (path.suffix in {".py", ".ps1", ".sh", ".mjs", ".rs"} or path.name.startswith("Dockerfile")):
                    continue
                # test_*.sh scripts can be launchers that write to a real target.
                if ((path.name.startswith("test_") and path.suffix != ".sh")
                        or "tests" in path.parts or path.name == "docker_storage_writers.py"):
                    continue
                source = path.read_text(encoding="utf-8")
                if re.search(r"CARGO_TARGET_(DIR|ROOT)|PODMAN_DESKTOP_CONTAINER_TARGET_DIR|--target-dir|/test-target\b|cargo-targets/", source):
                    self.assertIn(path.relative_to(ROOT).as_posix(), writers.TARGET_SOURCES)
                    if path.name == "cargo_target_guard.rs":
                        source = source.replace("CARGO_TARGET_DIR=/path/outside/worktree cargo ...", "")
                    self.assertFalse(writers.unknown_cargo_targets(source), str(path))
        self.assertFalse(writers.unknown_cargo_targets((ROOT / "justfile").read_text(encoding="utf-8")))
        self.assertFalse(writers.unknown_cargo_targets(
            'PODMAN_DESKTOP_CONTAINER_TARGET_DIR="/opt/fullmag-podman/cargo-target"'))
        for source in ("CARGO_TARGET_DIR=/build/test-target", "cargo test --target-dir /build/rogue",
                       'PODMAN_DESKTOP_CONTAINER_TARGET_DIR="/workspace/target"',
                       "env['CARGO_TARGET_DIR'] = '/build/new'", "foo='/workspace/.fullmag-build/cargo-targets/extra'"):
            with self.subTest(source=source):
                self.assertTrue(writers.unknown_cargo_targets(source))


class WriterLeaseTests(unittest.TestCase):
    def test_writer_lease_is_bound_to_admission_and_existing_evidence(self):
        import docker_storage_writers as writers
        spec = writers.CONTROL_WRITERS["verification"]
        receipt = {"schema": "fullmag.docker-build-operation.v1", "attempt": TOKEN,
                   "phase": "verification", "state": "starting", "compose_project": "fullmag-test",
                   "control_volume": "control-test", "helper_container": "fullmag-control-" + TOKEN}
        grant = {"root": "verification/attempts/" + TOKEN, "receipt": receipt, "lease_ready": True,
                 "helper_container_id": "b" * 64}
        for change in ({"lease_ready": False}, {"root": "../foreign"}, {"helper_container_id": "b" * 12}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                writers.begin_write(spec, TOKEN, {**grant, **change})
        with self.assertRaises(ValueError):
            writers.begin_write(replace(spec, subpath="foreign"), TOKEN, grant)
        with self.assertRaises(ValueError):
            writers.begin_write(spec, "c" * 32, grant)
        lease = writers.begin_write(spec, TOKEN, grant)
        terminal = {**receipt, "state": "succeeded"}
        for change in ({"attempt": "c" * 32}, {"control_volume": "other"},
                       {"compose_project": "foreign"}, {"phase": "development"}, {"state": "starting"}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                writers.finish_write(lease, "succeeded", {**terminal, **change})
        result = writers.finish_write(lease, "succeeded", terminal)
        self.assertEqual(result.writer_id, spec.writer_id)
        self.assertEqual(result.attempt, TOKEN)
        self.assertEqual(result.outcome, "succeeded")
        self.assertEqual(result.receipt_path, grant["root"] + "/terminal.json")
        self.assertEqual(result.sha256, control.hashlib.sha256(control.canonical(terminal) + b"\n").hexdigest())

    def test_absence_of_a_terminal_never_releases_an_unknown_attempt(self):
        import docker_storage_writers as writers
        with self.assertRaises(ValueError):
            writers.begin_write(writers.CONTROL_WRITERS["development"], TOKEN, {})
        self.assertEqual(writers.PROTECTED_PATHS["/build/test-target"].owner, "unknown")
        self.assertIn("/build/cache/fem-mesh", writers.PROTECTED_PATHS)
        self.assertIn("local/cache/fem_mesh_assets", writers.PROTECTED_PATHS)


if __name__ == "__main__":
    unittest.main()
