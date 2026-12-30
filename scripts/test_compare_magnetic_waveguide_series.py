"""Offline regression tests for evidence checks and directional comparisons."""
from copy import deepcopy
import base64
import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent / "analysis"))
import compare_magnetic_waveguide_series as c

RECIPE = {"drive_frequency_hz": 62.5e9, "drive_amplitude_t": .0015, "probe_spacing_m": 8e-9,
          "sample_period_s": 1e-12, "duration_s": .8e-9, "max_abs_k_rad_m": 80e6,
          "dispersion_evidence_sha256": "a" * 64}


def phase(direction):
    positions = [250e-9 + i * 8e-9 for i in range(3)] if direction == 1 else [
        550e-9 - i * 8e-9 for i in range(3)]
    return {"drive_band_verified": True, "drive_frequency_hz": 62.5e9,
            "drive_band_rms": [1e-6] * 3, "drive_band_power_fraction": [.9] * 3,
            "recorded_drive_cycles": 50, "pairs": [
                {"from_s_m": a, "to_s_m": b, "phase_delay_rad": .4, "phase_uncertainty_rad": .01,
                 "alias_safe": True, "positive_delay": True} for a, b in zip(positions, positions[1:])]}


def response(positions):
    def window(start):
        return {"first_time_s": start, "last_time_s": start + 99e-12, "sample_count": 100,
                "sections": [{"position_m": p, "gain": 2., "phase_rad": .2,
                              "texture_rms_sqrt_m": 2e-6, "empty_rms_sqrt_m": 1e-6,
                              "texture_explained": .9, "empty_explained": .9,
                              "texture_residual_rms_sqrt_m": 1e-8, "empty_residual_rms_sqrt_m": 1e-8}
                             for p in positions]}
    return {"frequency_hz": 62.5e9, "basis": "exp(+iwt)", "windows": [window(100e-12), window(400e-12)]}


def runtime():
    return {"build_identity": {"source_snapshot_sha256": "b" * 64, "git_commit": "c" * 40},
            "execution_engine": "cuda_fdm", "execution_mode": "strict", "precision": "double",
            "requested_integrator": "rk4", "resolved_integrator": "rk4", "demag_operator_kind": "tensor_fft_newell",
            "fft_backend": "cuFFT", "timestep_policy": {"resolved": {"timestep_s": 1e-13}},
            "compute_capability": "8.9", "device_name": "GPU", "lossy_fallback_used": False}


def report():
    from verify_magnetic_waveguide_series import texture_track_coverage
    times = [i * 1e-12 for i in range(801)]
    def track(moving=False):
        ds = [i * 2e-12 if moving else 0. for i in range(801)]
        du = [i * 1e-12 if moving else 0. for i in range(801)]
        return {"selected_track_id": "track", "times_s": times[:],
                "s_m": [400e-9 + x for x in ds], "u_m": du, "charges_q": [-1.] * 801,
                "radii_m": [10e-9] * 801, "edge_clearance_m": [50e-9] * 801,
                "contour_edge_clearance_m": [40e-9] * 801, "projection_ambiguous": [False] * 801,
                "control_alignment": {"times_s": times[:], "net_wave_displacement_s_m": ds,
                                      "net_wave_displacement_u_m": du}}
    w2 = track()
    summaries = {"w3_vs_w1_trap": track(), "w4_vs_w2": track(True), "w5_vs_w2": track(True)}
    coverage = texture_track_coverage(times, summaries, w2, [4e-9, 4e-9, 2e-9])
    return {"models": {"w1": {"script_sha256": "a" * 64,
                                "stage_provenance": dict(runtime(), source_hash="a" * 64)}},
            "measurements": {"time_begin_s": 0., "time_end_s": .8e-9, "frame_count": 801,
                             "signal_floor_sqrt_m": 1e-10, "texture_track_coverage": coverage,
                             "incident_w1_minus_w0": phase(1), "reverse_incident_w1_minus_w0": phase(-1),
                             "field_diagnostics": {"w5_minus_w2_direction": phase(-1)},
                             "downstream_field_response": {
                                 "w4_over_w1": response([534e-9, 542e-9, 550e-9]),
                                 "w5_over_w1_reverse": response([250e-9, 258e-9, 266e-9])}},
            "jobs": {k: {"manifest": {"summary": v}} for k, v in summaries.items()},
            "texture_track_jobs": {"w2": {"manifest": {"summary": w2}}}}


class CalibrationLocationTests(unittest.TestCase):
    def test_verify_calibration_after_move_requires_exact_old_location_and_field(self):
        from types import SimpleNamespace
        from unittest.mock import Mock
        with tempfile.TemporaryDirectory() as name:
            base = Path(name).resolve()
            original, local = base / "old", base / "new"
            tail = Path("dispersion", "pulse.zarr", "run-A", "step-attempt-1", "main.zarr")
            store = local / tail
            store.mkdir(parents=True)
            data = {"source_id": "id-A", "source_content_hash": "a" * 64}
            stream = SimpleNamespace(source=SimpleNamespace(source_id="new", content_hash="b" * 64))
            def binding(path):
                return {"source_id": "id-A" if path == str(original / tail) else "wrong",
                        "content_hash": "a" * 64}
            stream.zarr_location_proof = Mock(side_effect=binding)
            with self.assertRaisesRegex(ValueError, "identity differs"):
                c.verify_calibration_identity(stream, data, store, local)
            stream.zarr_location_proof.assert_not_called()
            c.verify_calibration_identity(stream, data, store, local, original)
            stream.zarr_location_proof.assert_called_once_with(str(original / tail))
            self.assertFalse(original.exists())
            for wrong in (Path("relative"), base / "other", original / ".." / "old"):
                with self.assertRaises(ValueError):
                    c.verify_calibration_identity(stream, data, store, local, wrong)
            other_root = base / "wrong-root"
            other_root.mkdir()
            with self.assertRaisesRegex(ValueError, "outside"):
                c.verify_calibration_identity(stream, data, store, other_root, original)
            with self.assertRaisesRegex(ValueError, "identity differs"):
                c.verify_calibration_identity(stream, dict(data, source_content_hash="c" * 64),
                                              store, local, original)
            altered = local / str(tail).replace("run-A", "run-B")
            altered.mkdir(parents=True)
            with self.assertRaisesRegex(ValueError, "identity differs"):
                c.verify_calibration_identity(stream, data, altered, local, original)


class ComparisonTests(unittest.TestCase):
    def test_signed_phase_rejects_wrong_direction_alias_and_noise(self):
        p = phase(-1)
        self.assertTrue(c.phase_gate(p, RECIPE, -1, 1e-10))
        self.assertFalse(c.phase_gate(p, RECIPE, 1, 1e-10))
        for field, value in (("phase_delay_rad", -.4), ("phase_delay_rad", 3.1),
                             ("phase_uncertainty_rad", .5), ("alias_safe", False)):
            q = deepcopy(p)
            q["pairs"][0][field] = value
            self.assertFalse(c.phase_gate(q, RECIPE, -1, 1e-10))
        p["drive_band_rms"][0] = 0
        self.assertFalse(c.phase_gate(p, RECIPE, -1, 1e-10))

    def test_response_mirrors_and_weak_signal(self):
        r = report()
        d = {"bound_supported_for_both_directions": True}
        out = c.compare_measurements(r, RECIPE, d)
        self.assertEqual(len(out["mirrored_response_differences"]), 3)
        self.assertEqual(out["mirrored_response_differences"][0]["gain_positive_minus_negative"], 0)
        self.assertFalse(out["positive_output_direction_verified"])
        r["measurements"]["downstream_field_response"]["w4_over_w1"]["windows"][1]["sections"][0][
            "empty_rms_sqrt_m"] = 0
        out = c.compare_measurements(r, RECIPE, d)
        self.assertFalse(out["qualified_response"]["positive_x"]["sections"][0]["available"])
        r["measurements"]["field_diagnostics"]["w5_minus_w2_direction"]["pairs"][0]["positive_delay"] = False
        out = c.compare_measurements(r, RECIPE, d)
        self.assertIsNone(out["qualified_response"])
        self.assertIn("positive", out["motion_observations"])

    def test_partial_or_legacy_tracks_never_publish_response_or_motion(self):
        r = report()
        d = {"bound_supported_for_both_directions": True}
        old = deepcopy(r)
        del old["texture_track_jobs"]
        with self.assertRaisesRegex(ValueError, "Legacy"):
            c.compare_measurements(old, RECIPE, d)
        # Recompute the coverage from the shortened tracks, as the producer does.
        from verify_magnetic_waveguide_series import texture_track_coverage
        for key in ("w4_vs_w2", "w5_vs_w2"):
            track = r["jobs"][key]["manifest"]["summary"]
            for field in ("times_s", "s_m", "u_m", "charges_q", "radii_m", "edge_clearance_m",
                          "contour_edge_clearance_m", "projection_ambiguous"):
                track[field] = track[field][:19]
        w2 = r["texture_track_jobs"]["w2"]["manifest"]["summary"]
        summaries = {k: v["manifest"]["summary"] for k, v in r["jobs"].items()}
        r["measurements"]["texture_track_coverage"] = texture_track_coverage(
            w2["times_s"], summaries, w2, [4e-9, 4e-9, 2e-9])
        out = c.compare_measurements(r, RECIPE, d)
        self.assertFalse(out["direction_gates"]["texture_tracks_complete"])
        self.assertFalse(out["motion_observations"]["available"])
        self.assertIsNone(out["qualified_response"])
        # A forged complete flag cannot bypass the actual tracks.
        r["measurements"]["texture_track_coverage"]["complete"] = True
        with self.assertRaisesRegex(ValueError, "coverage differs"):
            c.compare_measurements(r, RECIPE, d)

    def test_identity_and_parameter_axes(self):
        d = {"bound_supported_for_both_directions": True}
        low = dict(RECIPE, drive_amplitude_t=.00075)
        other = dict(RECIPE, drive_frequency_hz=60e9)
        entries = [(name, rec, report(), {name}, {"request_" + name}, d)
                   for name, rec in (("a", RECIPE), ("b", low), ("c", other))]
        result = c.compare_series(entries)
        self.assertEqual(result["parameter_secants"]["a_to_b"]["parameter"], "drive_amplitude_t")
        self.assertEqual(result["parameter_secants"]["a_to_c"]["parameter"], "drive_frequency_hz")
        self.assertIsNone(result["parameter_secants"]["b_to_c"])
        bad = deepcopy(entries)
        bad[1] = ("b", dict(low, sample_period_s=2e-12), *bad[1][2:])
        with self.assertRaisesRegex(ValueError, "fixed recipe"):
            c.compare_series(bad)
        bad = deepcopy(entries)
        bad[1] = (*bad[1][:3], {"a"}, bad[1][4], d)
        with self.assertRaisesRegex(ValueError, "reused"):
            c.compare_series(bad)

    def test_runtime_and_w1_trap_script_identity(self):
        models = {"w1": {"script_sha256": "a" * 64, "stage_provenance": dict(runtime(), source_hash="a" * 64)},
                  "w1_trap": {"script_sha256": "d" * 64, "stage_provenance": dict(runtime(), source_hash="d" * 64)}}
        c.model_runtime(models)
        bad = deepcopy(models)
        bad["w1_trap"]["stage_provenance"]["source_hash"] = "a" * 64
        with self.assertRaisesRegex(ValueError, "script SHA"):
            c.model_runtime(bad)
        bad = deepcopy(models)
        bad["w1_trap"]["stage_provenance"]["build_identity"]["source_snapshot_sha256"] = "e" * 64
        with self.assertRaisesRegex(ValueError, "Runtime differs"):
            c.model_runtime(bad)

    def test_dispersion_requires_same_dmi_in_both_directions(self):
        def evidence(label, n):
            h = hashlib.sha256(label.encode()).hexdigest()
            return {"execution_engine": "cuda_fdm", "stage_manifest_sha256": h,
                    "source_content_hash": h, "source_id": label, "script_sha256": h,
                    "activation": {"schema": "fullmag.docker-dev-run-script.v1",
                        "status": "completed", "outcome": "completed", "state": "terminal", "exit_code": 0,
                        "source_sha256": h, "run_id": "run-live-" + h, "request_id": str(n)}}
        with tempfile.TemporaryDirectory() as tmp:
            f, r = Path(tmp)/"forward.json", Path(tmp)/"reverse.json"
            forward = {"guide_dind_j_m2": .004, "evidence": {
                k: evidence(k, i) for i, k in enumerate(("dispersion_pulse", "dispersion_baseline"))}}
            reverse = {"guide_dind_j_m2": .004, "evidence": {
                k: evidence(k, i+2) for i, k in enumerate(("dispersion_reverse_pulse", "dispersion_reverse_baseline"))}}
            f.write_text(json.dumps(forward)); r.write_text(json.dumps(reverse))
            recipe = dict(RECIPE, guide_dind_j_m2=.004, dispersion_evidence_sha256=c.sha(f))
            c.check_dispersion(f, r, recipe, lambda *a: {})
            reverse["guide_dind_j_m2"] = .0028
            r.write_text(json.dumps(reverse))
            with self.assertRaisesRegex(ValueError, "interfacial DMI"):
                c.check_dispersion(f, r, recipe, lambda *a: {})

    def test_hash_and_nested_measurement_checks(self):
        with tempfile.TemporaryDirectory() as tmp:
            f, r = Path(tmp)/"forward.json", Path(tmp)/"reverse.json"
            f.write_text("{}")
            r.write_text("{}")
            with self.assertRaisesRegex(ValueError, "SHA"):
                c.check_dispersion(f, r, RECIPE, lambda *args: {})
        self.assertTrue(c.same_measurement({"a": [1., 2.]}, {"a": [1., 2.]}))
        self.assertFalse(c.same_measurement({"a": [1., 2.]}, {"a": [1., 3.]}))
        self.assertFalse(c.same_measurement({"a": True}, {"a": 1}))


class EvidenceTests(unittest.TestCase):
    def fixture(self, root):
        labels = ("w0", "w1", "w1_trap", "w1_reverse", "w2", "w3", "w4", "w5")
        hashes = {k: hashlib.sha256(k.encode()).hexdigest() for k in labels}
        sources = {k: {"local": k, "api": {"path": "/server/" + k, "stage_id": "propagate"}} for k in labels}
        pairs = {"w1_vs_w0": ("w1", "w0", "W1", "W0", False),
                 "w3_vs_w1_trap": ("w3", "w1_trap", "W3", "W1_trap", True),
                 "w4_vs_w2": ("w4", "w2", "W4", "W2", False),
                 "w5_vs_w2": ("w5", "w2", "W5", "W2", False)}
        def proof(label):
            return {"source_id": "src_" + label, "stage_id": "propagate", "dataset_id": "fields/m",
                    "content_hash": hashlib.sha256(("decoded-" + label).encode()).hexdigest()}
        def manifest(label):
            return {"source": {"source_id": "artifact:" + hashes[label][:16], "content_sha256": hashes[label],
                               "stage_id": "propagate"},
                    "completeness": {"is_complete": True}, "summary": {}}
        jobs = {}
        for key, (src, ref, sc, rc, _) in pairs.items():
            m = manifest(src)
            prov = {"source_case": sc, "reference_case": rc}
            for role, label in (("source", src), ("reference", ref)):
                for name, value in proof(label).items():
                    prov[role + "_" + ("id" if name == "source_id" else name)] = value
            if sc in ("W4", "W5"):
                sign = 1 if sc == "W4" else -1
                w1 = "w1" if sign == 1 else "w1_reverse"
                prov.update(incident_drive_direction=sign, incident_port="left" if sign == 1 else "right",
                            incident_sources={"W1": {**proof(w1), "fingerprint": hashes[w1]},
                                              "W0": {**proof("w0"), "fingerprint": hashes["w0"]}})
            m["summary"]["protocol_provenance"] = prov
            jobs[key] = {"manifest": m}
        identities = {k: {"manifest": manifest(k)} for k in ("w0", "w1_trap", "w1_reverse", "w2")}
        models = {}
        for k in labels:
            h = hashlib.sha256(("script" + k).encode()).hexdigest()
            models[k] = {"script_sha256": h, "stage_provenance": dict(runtime(), source_hash=h),
                         "activation": {
                "schema": "fullmag.docker-dev-run-script.v1", "status": "completed", "outcome": "completed",
                "state": "terminal", "exit_code": 0, "source_sha256": h,
                "run_id": "run-live-" + hashes[k], "request_id": "request-" + k}}
        reqs = {k: {"support": {"plane": "xy", "slice_mode": "midplane"},
                    "parameters": {"waveguide": {"kind": "straight", "origin_m": [-400e-9, 0],
                                    "direction": [1, 0], "length_m": 800e-9, "width_m": 160e-9}}}
                for k in pairs}
        reqpath, reportpath = root/"requests.json", root/"report.json"
        reqpath.write_text(json.dumps({"recipe": RECIPE}))
        measured = report()
        for k, job in jobs.items():
            job["manifest"]["completeness"] = {"is_complete": True, "planned_sample_count": 801,
                "recorded_sample_count": 801, "gap_count": 0, "gaps": []}
            if k in measured["jobs"]:
                job["manifest"]["summary"].update(measured["jobs"][k]["manifest"]["summary"])
        w2 = measured["texture_track_jobs"]["w2"]["manifest"]
        w2.update(source=manifest("w2")["source"], operation="waveguide",
                  cache_key="cache", completeness=jobs["w4_vs_w2"]["manifest"]["completeness"])
        request = {"source_path": "/server/w2", "stage_id": "propagate", "object_id": "waveguide",
                   "support": {"plane": "xy", "slice_mode": "midplane", "flip_normal": False},
                   "operation": "waveguide", "parameters": {"waveguide": reqs["w4_vs_w2"]["parameters"]["waveguide"]}}
        encoded = base64.b64encode(json.dumps(request).encode()).decode()
        script = ("import json, base64\nfrom fullmag.analysis.textures.worker import execute_texture_analysis_job\n"
                  f"spec = json.loads(base64.b64decode('{encoded}'))\n"
                  "result = execute_texture_analysis_job(spec)\n")
        w2["provenance"] = {"python_script": script}
        measured["texture_track_jobs"]["w2"]["job"] = {"cache_key": "cache"}
        result = {"schema": "fullmag.waveguide_series_qualification.v1", "status": "measured_unqualified",
                  "errors": [], "requests_sha256": c.sha(reqpath), "qualification_recipe_sha256": "recipe",
                  "models": models, "sources": {k: {"path": "/server/" + k, "local_sha256": hashes[k]}
                                               for k in labels},
                  "jobs": jobs, "reference_identity_jobs": identities,
                  "texture_track_jobs": measured["texture_track_jobs"], "measurements": measured["measurements"]}
        expected_measurements = deepcopy(measured["measurements"])
        tools = (lambda *a: (reqs, sources), lambda *a: models, lambda label: hashes[label],
                 lambda *a: None, pairs, lambda x: x, lambda x: "recipe", lambda src, req: ({}, proof(src["local"])),
                 lambda *a: deepcopy(expected_measurements))
        reportpath.write_text(json.dumps(result))
        return result, reqpath, reportpath, tools

    def test_w2_track_must_use_the_frozen_source_and_support(self):
        from verify_magnetic_waveguide_series import validate_w2_track_job, w2_track_request
        with tempfile.TemporaryDirectory() as tmp:
            result, _, _, tools = self.fixture(Path(tmp))
            requests, sources = tools[0]()
            request = w2_track_request(sources, requests)
            track, identity = result["texture_track_jobs"]["w2"], result["reference_identity_jobs"]["w2"]
            digest = result["sources"]["w2"]["local_sha256"]
            validate_w2_track_job(track, request, identity, digest)
            wrong = deepcopy(request)
            wrong["source"]["path"] = "/server/wrong"
            with self.assertRaisesRegex(ValueError, "specification differs"):
                validate_w2_track_job(track, wrong, identity, digest)
            wrong = deepcopy(request)
            wrong["support"]["slice_mode"] = "other"
            with self.assertRaisesRegex(ValueError, "specification differs"):
                validate_w2_track_job(track, wrong, identity, digest)

    def test_cannot_substitute_archive_or_another_dataset_for_decoded_identity(self):
        for key in ("reference_content_hash", "reference_id", "source_id", "source_stage_id", "source_dataset_id"):
            with self.subTest(key=key), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                result, req, reportpath, tools = self.fixture(root)
                m = result["jobs"]["w1_vs_w0"]["manifest"]
                m["summary"]["protocol_provenance"][key] = m["source"]["source_id"]
                reportpath.write_text(json.dumps(result))
                with self.assertRaisesRegex(ValueError, "reference or source identity"):
                    c.load_verified_series(root, reportpath, req, Path("/server"), tools)

    def test_rechecks_source_and_incident_provenance_and_recomputed_measurement(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            result, req, reportpath, tools = self.fixture(root)
            c.load_verified_series(root, reportpath, req, Path("/server"), tools)
            result["jobs"]["w5_vs_w2"]["manifest"]["summary"]["protocol_provenance"][
                "incident_sources"]["W1"]["fingerprint"] = "0" * 64
            reportpath.write_text(json.dumps(result))
            with self.assertRaisesRegex(ValueError, "incident identity"):
                c.load_verified_series(root, reportpath, req, Path("/server"), tools)
            result, req, reportpath, tools = self.fixture(root)
            result["measurements"]["tampered"] = True
            reportpath.write_text(json.dumps(result))
            with self.assertRaisesRegex(ValueError, "Recomputed"):
                c.load_verified_series(root, reportpath, req, Path("/server"), tools)


if __name__ == "__main__":
    unittest.main()
