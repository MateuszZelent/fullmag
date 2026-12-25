"""Public Python script end-to-end tests for Milestone 2.1 MTJ coaxial cones."""

from __future__ import annotations

import ctypes
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import textwrap
import unittest

import fullmag as fm
from fullmag.meshing._gmsh_types import (
    MIXED_CERTIFICATE_V3_SCHEMA_VERSION,
    MIXED_V3_STRATEGY_SHARED_AIRBOX,
    MixedLayerTopologyCertificateV3,
)
from fullmag.meshing.persistence import load_mesh_artifact


_R_BOT_M = 100.0e-9
_R_TOP_M = 75.0e-9
_TOTAL_H_M = 30.0e-9
_HMAX_M = 12.0e-9
_AIRBOX_SIZE_M = (500.0e-9, 500.0e-9, 500.0e-9)
_AIRBOX_CENTER_M = (0.0, 0.0, 15.0e-9)
_AIRBOX_HMAX_M = 60.0e-9


def _radius_at_z(z_m: float) -> float:
    return _R_BOT_M + (_R_TOP_M - _R_BOT_M) * (z_m / _TOTAL_H_M)


def _configure_coaxial_cone_study(study_name: str, *, device: str = "cpu", ru_layers: int = 0):
    st = fm.study(study_name)
    st.engine("fem")
    st.device(device, precision="double")
    st.mode("strict")
    st.solver(gamma=2.211e5, integrator="rk4", fix_dt=1.0e-14)
    st.objects.mesh.defaults(hmax=2e-9 if ru_layers else _HMAX_M)
    st.universe(mode="manual", size=(94e-9, 94e-9, 94e-9) if ru_layers else _AIRBOX_SIZE_M, center=_AIRBOX_CENTER_M)
    st.universe.mesh(hmax=8e-9 if ru_layers else _AIRBOX_HMAX_M)

    radial_scale = 0.1 if ru_layers else 1.0
    layers = (
        ("pl", 0.0, 4.0e-9, 1.4e6, 2.0e-11, 0.01, fm.init.UniformMagnetization((0.0, 1.0, 0.0)), 1),
        ("rl", 5.0e-9, 9.0e-9, 1.2e6, 1.8e-11, 0.01, fm.init.UniformMagnetization((0.0, -1.0, 0.0)), 1),
        (
            "fl",
            10.0e-9,
            30.0e-9,
            8.0e5,
            1.3e-11,
            0.01,
            fm.texture.vortex(circulation=1, core_polarity=1, core_radius=12.0e-9, plane="xy"),
            2,
        ),
    )
    handles = {}
    for name, z0, z1, ms, aex, alpha, mag_init, nz in layers:
        shape = fm.shapes.cone(
            radius_bottom=radial_scale * _radius_at_z(z0),
            radius_top=radial_scale * _radius_at_z(z1),
            height=z1 - z0,
            axis=(0.0, 0.0, 1.0),
            center=(0.0, 0.0, 0.5 * (z0 + z1)),
            name=name,
        )
        handle = st.geometry(shape, name=name, object_id=name, geometry_name=name)
        handle.Ms = ms
        handle.Aex = aex
        handle.alpha = alpha
        handle.m = mag_init
        handle.mesh.swept(
            elements=nz,
            distribution="fixed",
            face_meshing="triangular",
            sweep_direction="z",
            transition="pyramid_to_tetrahedra",
            exact_layers=True,
        )
        handles[name] = handle

    binding = {}
    if ru_layers:
        st.geometry_object(
            fm.shapes.cone(
                radius_bottom=radial_scale * _radius_at_z(4e-9), radius_top=radial_scale * _radius_at_z(5e-9),
                height=1e-9, axis=(0., 0., 1.), center=(0., 0., 4.5e-9), name="ru_geometry",
            ),
            name="Ru", object_id="explicit_ru", geometry_name="ru_geometry", type="conductor",
        )
        st.objects.mesh.by_id("explicit_ru").swept(
            elements=ru_layers, distribution="fixed", face_meshing="triangular",
            sweep_direction="z", transition="pyramid_to_tetrahedra", exact_layers=True,
        )
        binding = dict(spacer="explicit_ru", spacer_material="Ru", spacer_thickness_m=1e-9)
    st.exchange()
    st.demag(realization="poisson_robin")
    st.couplings.interlayer_exchange(
        handles["pl"],
        handles["rl"],
        J1=-1.5e-3,
        J2=0.0,
        surface_selector="auto_facing",
        coupling_id="saf_ru_rkky",
        **binding,
    )
    st.add(
        fm.ExchangeBiasInterface(
            target=handles["pl"],
            surface_selector=fm.SurfaceSelector.axial_cap("pl", "bottom"),
            J_eb=2.0e-4,
            direction=(0.0, 1.0, 0.0),
            af_model="static_unidirectional",
        )
    )
    return st, handles


def _resolve_fullmag_bin() -> Path | None:
    override = os.environ.get("FULLMAG_BIN")
    if override:
        candidate = Path(override)
        return candidate if candidate.is_file() else None
    packaged = Path("/opt/fullmag/package/bin/fullmag-bin")
    if packaged.is_file():
        return packaged
    discovered = shutil.which("fullmag-bin")
    return Path(discovered) if discovered else None


def _cuda_available() -> bool:
    try:
        libcuda = ctypes.CDLL("libcuda.so.1")
    except OSError:
        return False
    if libcuda.cuInit(0) != 0:
        return False
    count = ctypes.c_int(0)
    if libcuda.cuDeviceGetCount(ctypes.byref(count)) != 0:
        return False
    return count.value > 0


def _public_cli_script_source(*, study_name: str, device: str, expected_mesh_action: str | None = None) -> str:
    action_assert = ""
    if expected_mesh_action is not None:
        action_assert = (
            f'assert mesh_result.action == "{expected_mesh_action}", '
            f'f"expected mesh action {expected_mesh_action}, got {{mesh_result.action}}"\n'
        )
    return textwrap.dedent(
        f"""\
        from pathlib import Path
        import fullmag as fm

        st = fm.study("{study_name}")
        st.engine("fem")
        st.device("{device}", precision="double")
        st.mode("strict")
        st.solver(gamma=2.211e5, integrator="rk4", fix_dt=1.0e-14)
        st.objects.mesh.defaults(hmax={_HMAX_M!r})
        st.universe(mode="manual", size={_AIRBOX_SIZE_M!r}, center={_AIRBOX_CENTER_M!r})
        st.universe.mesh(hmax={_AIRBOX_HMAX_M!r})

        pl = st.geometry(
            fm.shapes.cone(
                radius_bottom={_radius_at_z(0.0)!r},
                radius_top={_radius_at_z(4.0e-9)!r},
                height=4.0e-9,
                axis=(0.0, 0.0, 1.0),
                center=(0.0, 0.0, 2.0e-9),
                name="pl",
            ),
            name="pl",
            object_id="pl",
            geometry_name="pl",
        )
        pl.Ms = 1.4e6
        pl.Aex = 2.0e-11
        pl.alpha = 0.01
        pl.m = fm.init.UniformMagnetization((0.0, 1.0, 0.0))
        pl.mesh.swept(
            elements=1,
            distribution="fixed",
            face_meshing="triangular",
            sweep_direction="z",
            transition="pyramid_to_tetrahedra",
            exact_layers=True,
        )

        rl = st.geometry(
            fm.shapes.cone(
                radius_bottom={_radius_at_z(5.0e-9)!r},
                radius_top={_radius_at_z(9.0e-9)!r},
                height=4.0e-9,
                axis=(0.0, 0.0, 1.0),
                center=(0.0, 0.0, 7.0e-9),
                name="rl",
            ),
            name="rl",
            object_id="rl",
            geometry_name="rl",
        )
        rl.Ms = 1.2e6
        rl.Aex = 1.8e-11
        rl.alpha = 0.01
        rl.m = fm.init.UniformMagnetization((0.0, -1.0, 0.0))
        rl.mesh.swept(
            elements=1,
            distribution="fixed",
            face_meshing="triangular",
            sweep_direction="z",
            transition="pyramid_to_tetrahedra",
            exact_layers=True,
        )

        fl = st.geometry(
            fm.shapes.cone(
                radius_bottom={_radius_at_z(10.0e-9)!r},
                radius_top={_radius_at_z(30.0e-9)!r},
                height=20.0e-9,
                axis=(0.0, 0.0, 1.0),
                center=(0.0, 0.0, 20.0e-9),
                name="fl",
            ),
            name="fl",
            object_id="fl",
            geometry_name="fl",
        )
        fl.Ms = 8.0e5
        fl.Aex = 1.3e-11
        fl.alpha = 0.01
        fl.m = fm.texture.vortex(circulation=1, core_polarity=1, core_radius=12.0e-9, plane="xy")
        fl.mesh.swept(
            elements=2,
            distribution="fixed",
            face_meshing="triangular",
            sweep_direction="z",
            transition="pyramid_to_tetrahedra",
            exact_layers=True,
        )

        st.exchange()
        st.demag(realization="poisson_robin")
        st.couplings.interlayer_exchange(
            pl,
            rl,
            J1=-1.5e-3,
            J2=0.0,
            surface_selector="auto_facing",
            coupling_id="saf_ru_rkky",
        )
        st.add(
            fm.ExchangeBiasInterface(
                target=pl,
                surface_selector=fm.SurfaceSelector.axial_cap("pl", "bottom"),
                J_eb=2.0e-4,
                direction=(0.0, 1.0, 0.0),
                af_model="static_unidirectional",
            )
        )
        mesh_result = st.mesh.save_or_load(Path(__file__).with_name("mtj_cone.fullmag-mesh"))
        """
    ) + action_assert + textwrap.dedent(
        """\
        st.save("spectrum")
        st.stages.add_minimize(method="bb", max_steps=6000, tolA=0.1)
        st.stages.add_eigenmodes(
            count=1,
            operator="full_2x2",
            include_demag=True,
            equilibrium_source="relax",
            normalization="unit_l2",
            damping_policy="ignore",
            k_vector=(0.0, 0.0, 0.0),
            bc="free",
            magnetostatic_bc="open_airbox_k0",
            target="nearest",
            target_frequency=6.0e8,
        )
        """
    )


def _run_headless_cli(script_path: Path, out_zarr: Path, ws_dir: Path) -> tuple[float, dict, dict]:
    fullmag_bin = _resolve_fullmag_bin()
    if fullmag_bin is None:
        raise unittest.SkipTest("packaged fullmag-bin is unavailable")
    env = os.environ.copy()
    env.pop("FULLMAG_API_PORT", None)
    completed = subprocess.run(
        [
            str(fullmag_bin),
            str(script_path),
            "--headless",
            "--output-dir",
            str(out_zarr),
            "--workspace-root",
            str(ws_dir),
        ],
        env=env,
        capture_output=True,
        text=True,
        timeout=600,
    )
    if completed.returncode != 0:
        raise AssertionError(
            f"headless CLI {fullmag_bin} failed ({completed.returncode}):\n"
            f"stdout:\n{completed.stdout}\nstderr:\n{completed.stderr}"
        )
    gens_dir = out_zarr / "artifacts" / "frequency_domain" / "generations"
    gen_dirs = sorted(
        path for path in gens_dir.iterdir()
        if path.is_dir() and (path / "eigen" / "spectrum.v2.json").is_file()
    )
    if not gen_dirs:
        raise AssertionError(f"no eigen/spectrum.v2.json generation found under {gens_dir}")
    gen_dir = gen_dirs[-1]
    spectrum_v2 = json.loads((gen_dir / "eigen" / "spectrum.v2.json").read_text(encoding="utf-8"))
    freq_hz = float(spectrum_v2["samples"][0]["modes"][0]["frequency_hz"])
    metadata = json.loads((gen_dir / "metadata.json").read_text(encoding="utf-8"))
    solver_diag = json.loads(
        (gen_dir / "eigen" / "diagnostics" / "solver.v1.json").read_text(encoding="utf-8")
    )
    return freq_hz, metadata, solver_diag


class M21PublicScriptE2ETests(unittest.TestCase):
    def setUp(self) -> None:
        fm.reset()

    def tearDown(self) -> None:
        fm.reset()

    def test_coaxial_cone_save_or_load_and_v3_certificate(self) -> None:
        with TemporaryDirectory() as tmp:
            mesh_path = Path(tmp) / "mtj_cone.fullmag-mesh"
            st1, _ = _configure_coaxial_cone_study("mtj_m21_cone_save")
            first = st1.mesh.save_or_load(mesh_path)
            self.assertEqual(first.action, "saved")

            fm.reset()
            st2, _ = _configure_coaxial_cone_study("mtj_m21_cone_load")
            second = st2.mesh.save_or_load(mesh_path)
            self.assertEqual(second.action, "loaded")
            self.assertEqual(second.topology_fingerprint, first.topology_fingerprint)

            artifact = load_mesh_artifact(mesh_path)

        cert = artifact.mesh.mixed_layer_topology_certificate
        self.assertIsInstance(cert, MixedLayerTopologyCertificateV3)
        assert isinstance(cert, MixedLayerTopologyCertificateV3)
        self.assertEqual(cert.schema_version, MIXED_CERTIFICATE_V3_SCHEMA_VERSION)
        self.assertEqual(cert.certificate_status, "accepted")
        self.assertEqual(cert.strategy, MIXED_V3_STRATEGY_SHARED_AIRBOX)
        self.assertEqual(len(cert.magnetic_regions), 3)
        self.assertTrue(all(region.geometry_kind == "cone_frustum" for region in cert.magnetic_regions))
        self.assertEqual(len(cert.spacer_regions), 2)
        self.assertTrue({"prism6", "pyramid5", "tet4"}.issubset(set(artifact.mesh.cell_types.tolist())))
        self.assertEqual(cert.nonconforming_face_count, 0)
        self.assertEqual(cert.orphan_face_count, 0)
        self.assertEqual(cert.nonmanifold_face_count, 0)

        for iface_name in ("Gamma_pl_rl", "Gamma_rl_fl"):
            iface = cert.interface_marker_by_name(iface_name)
            self.assertIsNotNone(iface, f"missing interface marker {iface_name}")
            assert iface is not None
            self.assertEqual(iface.pairing_kind, "matched_facet_pair")
            self.assertGreater(iface.facet_count, 0)
            self.assertGreater(iface.max_in_plane_offset_m, 0.0)

    def test_coaxial_cone_explicit_ru_spacer_roundtrip(self) -> None:
        with TemporaryDirectory() as tmp:
            reference = None
            for layers in (1, 2, 4, 8):
                path = Path(tmp) / f"physical_{layers}.fullmag-mesh"
                for name in ("write", "read"):
                    fm.reset()
                    st, _ = _configure_coaxial_cone_study(name, ru_layers=layers)
                    action = st.mesh.save_or_load(path)
                    self.assertEqual(action.action, "saved" if name == "write" else "loaded")
                mesh = load_mesh_artifact(path).mesh
                cert = mesh.mixed_layer_topology_certificate
                self.assertEqual(len(cert.magnetic_regions), 3)
                self.assertEqual(len(cert.spacer_regions), 2)
                ru, = [r for r in cert.spacer_regions if r.spacer_id == "explicit_ru"]
                self.assertEqual((ru.lower_object_id, ru.upper_object_id), ("pl", "rl"))
                self.assertEqual(ru.spacer_kind, "metallic_ohmic")
                self.assertAlmostEqual(ru.thickness_m / 1e-9, 1.0, places=10)
                self.assertGreater(ru.prism_element_count, 0)
                self.assertGreater(ru.volume_m3, 0.0)
                iface = cert.interface_marker_by_name(ru.interface_marker_name)
                self.assertEqual(ru.prism_element_count, iface.facet_count * layers)
                if reference is None:
                    reference = (iface.facet_count, iface.area_m2, ru.volume_m3)
                self.assertEqual(iface.facet_count, reference[0])
                self.assertAlmostEqual(iface.area_m2 / reference[1], 1.0, places=10)
                self.assertAlmostEqual(ru.volume_m3 / reference[2], 1.0, places=10)

    def test_coaxial_cone_rejects_local_size_field_fail_closed(self) -> None:
        st, handles = _configure_coaxial_cone_study("mtj_m21_cone_reject_size_field")
        handles["fl"].mesh.size_field(
            "Ball",
            VIn=2.0e-9,
            VOut=12.0e-9,
            Radius=25.0e-9,
            XCenter=0.0,
            YCenter=0.0,
            ZCenter=20.0e-9,
        )
        with self.assertRaisesRegex(ValueError, r"local/size fields"):
            st.build_mesh()

    def test_public_cli_headless_cpu_relax_to_eigenmodes(self) -> None:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            script_path = root / "run_mtj_cpu.py"
            script_path.write_text(
                _public_cli_script_source(
                    study_name="mtj_m21_cli_cpu",
                    device="cpu",
                    expected_mesh_action="saved",
                ),
                encoding="utf-8",
            )
            freq_hz, meta, _solver_diag = _run_headless_cli(
                script_path,
                root / "out_cpu.zarr",
                root / "ws_cpu",
            )

        self.assertTrue(math.isfinite(freq_hz) and freq_hz > 0.0)
        resolved = meta["execution_provenance"]["execution_resolution"]["resolved_execution"]
        self.assertEqual(resolved["backend"], "fem")
        self.assertEqual(resolved["device"], "cpu")

    def test_public_cli_headless_gpu_relax_to_eigenmodes_and_cpu_parity(self) -> None:
        if not _cuda_available():
            if os.environ.get("FULLMAG_REQUIRE_CUDA_TESTS") == "1":
                self.fail("CUDA GPU is required (FULLMAG_REQUIRE_CUDA_TESTS=1) but unavailable")
            self.skipTest("CUDA GPU is unavailable")

        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            cpu_script = root / "run_mtj_cpu.py"
            gpu_script = root / "run_mtj_gpu.py"
            cpu_script.write_text(
                _public_cli_script_source(
                    study_name="mtj_m21_cli_cpu_parity",
                    device="cpu",
                    expected_mesh_action="saved",
                ),
                encoding="utf-8",
            )
            gpu_script.write_text(
                _public_cli_script_source(
                    study_name="mtj_m21_cli_gpu_parity",
                    device="gpu",
                    expected_mesh_action="loaded",
                ),
                encoding="utf-8",
            )

            f_cpu, meta_cpu, _ = _run_headless_cli(
                cpu_script,
                root / "out_cpu.zarr",
                root / "ws_cpu",
            )
            f_gpu, meta_gpu, solver_diag_gpu = _run_headless_cli(
                gpu_script,
                root / "out_gpu.zarr",
                root / "ws_gpu",
            )

        self.assertTrue(math.isfinite(f_cpu) and f_cpu > 0.0)
        self.assertTrue(math.isfinite(f_gpu) and f_gpu > 0.0)
        self.assertEqual(
            meta_cpu["execution_provenance"]["execution_resolution"]["resolved_execution"]["device"],
            "cpu",
        )
        gpu_prov = meta_gpu["execution_provenance"]
        self.assertEqual(gpu_prov["execution_resolution"]["resolved_execution"]["backend"], "fem")
        self.assertEqual(gpu_prov["execution_resolution"]["resolved_execution"]["device"], "gpu")
        self.assertIs(gpu_prov["execution_resolution"]["fallback_occurred"], False)
        self.assertIsNone(gpu_prov.get("resolved_fallback"))
        self.assertEqual(gpu_prov["execution_engine"], "fem_eigen_native_gpu")
        self.assertEqual(solver_diag_gpu["execution_lane"], "production_gpu")

        rel_diff = abs(f_gpu - f_cpu) / f_cpu
        self.assertLessEqual(
            rel_diff,
            1.0e-4,
            f"CPU ({f_cpu:.6e} Hz) vs GPU ({f_gpu:.6e} Hz) rel_diff={rel_diff:.6e} > 1e-4",
        )


if __name__ == "__main__":
    unittest.main()
