from __future__ import annotations

import json
import re
import unittest
from collections.abc import Mapping
from pathlib import Path

import fullmag as fm
from fullmag.runtime.scene_document import (
    build_builder_from_scene_document,
    build_scene_document_from_builder,
)
from fullmag.runtime.script_builder.direct_problem import materialize_loaded_problem
from fullmag.runtime.script_builder.render import render_scene_document_as_script


REPO_ROOT = Path(__file__).resolve().parents[3]
MANIFEST_PATH = REPO_ROOT / "docs/specs/mtj-authoring-parameter-parity-v1.json"


def _path_values(root: object, path: str) -> list[object]:
    tokens = [token for token in path.split(".") if token]

    def walk(value: object, remaining: list[str]) -> list[object]:
        if not remaining:
            return [value]
        token = remaining[0]
        match = re.fullmatch(r"([^\[]+)(?:\[\*\])?", token)
        if match is None:
            raise AssertionError(f"invalid parity path token {token!r}")
        name = match.group(1)
        wildcard = "[*]" in token
        if isinstance(value, Mapping):
            if name not in value:
                return []
            child = value[name]
        else:
            try:
                child = getattr(value, name)
            except AttributeError:
                to_ir = getattr(value, "to_ir", None)
                if not callable(to_ir):
                    return []
                generated = to_ir()
                if not isinstance(generated, Mapping) or name not in generated:
                    return []
                child = generated[name]
        if wildcard:
            if not isinstance(child, (list, tuple)):
                return []
            result: list[object] = []
            for item in child:
                result.extend(walk(item, remaining[1:]))
            return result
        return walk(child, remaining[1:])

    return walk(root, tokens)


def build_mtj_parity_fixtures() -> dict[tuple[str, str], dict[str, object]]:
    sel_pair = fm.SurfaceSelector(
        kind="multilayer_face_pair",
        lower_object_id="ref_layer",
        upper_object_id="free_layer",
        axis="z",
    )
    sel_eb = fm.SurfaceSelector(
        kind="box_face",
        object_id="ref_layer",
        face="bottom",
    )
    sel_ipma = fm.SurfaceSelector(
        kind="box_face",
        object_id="free_layer",
        face="bottom",
    )

    iec = fm.InterlayerExchangeCoupling(
        "ref_layer",
        "free_layer",
        J1=-1.2e-3,
        J2=2.0e-4,
        surface_selector=sel_pair,
        id="iec_saf",
    )
    eb = fm.ExchangeBiasInterface(
        target="ref_layer",
        J_eb=8.5e-4,
        K_rot=1.5e-4,
        direction=(1.0, 0.0, 0.0),
        surface_selector=sel_eb,
        af_model="static_unidirectional",
        id="eb_afm",
    )
    ipma = fm.InterfacialAnisotropy(
        target="free_layer",
        K_s=1.1e-3,
        vcma_xi=4.5e-14,
        barrier_thickness=1.2e-9,
        tunnel_barrier_id="tb_mgo",
        surface_selector=sel_ipma,
        normal=(0.0, 0.0, 1.0),
        id="ipma_fl",
    )
    voronoi = fm.fields.voronoi(
        grain_size=12.0e-9,
        seed=42,
        ms_std=0.02,
        ku1_mean=1500.0,
        ku1_std=120.0,
        axis_distribution="uniform_in_plane",
        gb_exchange_scale=0.65,
    )
    barrier = fm.TunnelBarrierInterface(
        reference_side="ref_layer",
        free_side="free_layer",
        surface_selector=sel_pair,
        ra_p=12.0e-12,
        tmr_0=1.2,
        v_half=0.45,
        v_breakdown=1.4,
        refresh_mode="per_rk_stage",
        barrier_formulation="broken_h1_robin",
        reaction_on_reference=True,
        id="tb_mgo",
    )
    circuit = fm.ExternalCircuit(
        topology="four_terminal",
        tunnel_barrier_id="tb_mgo",
        z0=50.0,
        r_series=10.0,
        dc_bias_current=1.0e-4,
        rf_power_dbm=-18.0,
        rf_frequency_hz=450.0e6,
        id="circ_4t",
    )
    hysteresis = fm.model.study.Hysteresis(
        outputs=(),
        field_min_mT=-20.0,
        field_max_mT=20.0,
        field_step_mT=5.0,
        record_electrical=True,
        circuit_id="circ_4t",
    )
    iv_sweep = fm.model.study.IvSweep(
        mode="voltage",
        schedule=(-0.2, 0.0, 0.2),
        circuit_id="circ_4t",
    )
    rf_sweep = fm.model.study.RfFrequencySweep(
        frequencies_hz=(350.0e6, 450.0e6),
        rf_power_dbm=-20.0,
        circuit_id="circ_4t",
        record_spatial_fft_snapshots=True,
    )
    bias_sweep = fm.model.study.BiasCurrentSweep(
        currents_a=(-2.0e-4, 2.0e-4),
        circuit_id="circ_4t",
    )

    return {
        ("interlayer_exchange", "bilinear_biquadratic"): {
            "python": {"InterlayerExchangeCoupling": iec},
            "ir": iec.to_ir(),
        },
        ("exchange_bias", "interfacial"): {
            "python": {"ExchangeBiasInterface": eb},
            "ir": eb.to_ir(),
        },
        ("interfacial_anisotropy", "pma_vcma"): {
            "python": {"InterfacialAnisotropy": ipma},
            "ir": ipma.to_ir(),
        },
        ("voronoi_granular", "voronoi"): {
            "python": {"fm": {"fields": {"voronoi": voronoi}}},
            "ir": voronoi.to_ir("free_layer"),
        },
        ("tunnel_barrier", "bdr_torkance"): {
            "python": {"TunnelBarrierInterface": barrier},
            "ir": barrier.to_ir(),
        },
        ("external_circuit", "lumped_dae"): {
            "python": {"ExternalCircuit": circuit},
            "ir": circuit.to_ir(),
        },
        ("mtj_sweeps", "hysteresis"): {
            "python": {"add_hysteresis_sweep": hysteresis},
            "ir": hysteresis.to_ir(),
        },
        ("mtj_sweeps", "iv_sweep"): {
            "python": {"StudyStagesBuilder": {"add_iv_sweep": iv_sweep}},
            "ir": {"stages": [{"iv_sweep": iv_sweep.to_ir()}]},
        },
        ("mtj_sweeps", "rf_frequency_sweep"): {
            "python": {"StudyStagesBuilder": {"add_rf_frequency_sweep": rf_sweep}},
            "ir": {"stages": [{"rf_frequency_sweep": rf_sweep.to_ir()}]},
        },
        ("mtj_sweeps", "bias_current_sweep"): {
            "python": {"StudyStagesBuilder": {"add_bias_current_sweep": bias_sweep}},
            "ir": {"stages": [{"bias_current_sweep": bias_sweep.to_ir()}]},
        },
    }


class MtjAuthoringParameterParityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
        cls.fixtures = build_mtj_parity_fixtures()

    def test_every_manifest_parameter_present_in_python_and_ir(self) -> None:
        for param in self.manifest["parameters"]:
            if param["round_trip"] == "forbidden":
                continue
            key = (param["family"], param["variant"])
            case = self.fixtures.get(key)
            self.assertIsNotNone(case, f"missing MTJ fixture for {key}")
            py_vals = _path_values(case["python"], param["python_path"])
            ir_vals = _path_values(case["ir"], param["ir_path"])
            self.assertTrue(py_vals, f"{param['id']} missing python_path {param['python_path']}")
            self.assertTrue(ir_vals, f"{param['id']} missing ir_path {param['ir_path']}")

    def test_mtj_scene_builder_and_canonical_study_round_trip(self) -> None:
        fixtures = self.fixtures
        eb_ir = fixtures[("exchange_bias", "interfacial")]["ir"]
        ipma_ir = fixtures[("interfacial_anisotropy", "pma_vcma")]["ir"]
        tb_ir = fixtures[("tunnel_barrier", "bdr_torkance")]["ir"]
        circ_ir = fixtures[("external_circuit", "lumped_dae")]["ir"]
        voronoi_ir = fixtures[("voronoi_granular", "voronoi")]["ir"]
        iv_ir = fixtures[("mtj_sweeps", "iv_sweep")]["ir"]["stages"][0]["iv_sweep"]  # type: ignore[index]
        rf_ir = fixtures[("mtj_sweeps", "rf_frequency_sweep")]["ir"]["stages"][0]["rf_frequency_sweep"]  # type: ignore[index]
        bc_ir = fixtures[("mtj_sweeps", "bias_current_sweep")]["ir"]["stages"][0]["bias_current_sweep"]  # type: ignore[index]

        builder = {
            "revision": 3,
            "geometries": [
                {
                    "id": "ref_layer",
                    "name": "ref_layer",
                    "role": "magnet",
                    "geometry_kind": "Box",
                    "geometry_params": {"size": [60.0e-9, 60.0e-9, 3.0e-9]},
                    "material": {"Ms": 8.0e5, "Aex": 1.3e-11, "alpha": 0.01},
                    "magnetization": {"kind": "uniform", "vector": [1.0, 0.0, 0.0]},
                    "voronoi_fields": [],
                },
                {
                    "id": "free_layer",
                    "name": "free_layer",
                    "role": "magnet",
                    "geometry_kind": "Box",
                    "geometry_params": {"size": [60.0e-9, 60.0e-9, 2.0e-9]},
                    "material": {"Ms": 8.0e5, "Aex": 1.3e-11, "alpha": 0.01},
                    "magnetization": {"kind": "uniform", "vector": [0.0, 1.0, 0.0]},
                    "voronoi_fields": [voronoi_ir],
                },
            ],
            "exchange_bias_interfaces": [eb_ir],
            "interfacial_anisotropies": [ipma_ir],
            "tunnel_barriers": [tb_ir],
            "external_circuits": [circ_ir],
            "stages": [
                {**iv_ir, "stage_id": "iv-1"},
                {**bc_ir, "stage_id": "bc-1"},
                {**rf_ir, "stage_id": "rf-1"},
            ],
        }
        scene = build_scene_document_from_builder(builder)
        inverse = build_builder_from_scene_document(scene)
        self.assertEqual(scene["exchange_bias_interfaces"], [eb_ir])
        self.assertEqual(scene["interfacial_anisotropies"], [ipma_ir])
        self.assertEqual(scene["tunnel_barriers"], [tb_ir])
        self.assertEqual(scene["external_circuits"], [circ_ir])
        self.assertEqual(inverse["exchange_bias_interfaces"], [eb_ir])
        self.assertEqual(inverse["interfacial_anisotropies"], [ipma_ir])
        self.assertEqual(inverse["tunnel_barriers"], [tb_ir])
        self.assertEqual(inverse["external_circuits"], [circ_ir])
        self.assertEqual(inverse["geometries"][1]["voronoi_fields"], [voronoi_ir])

        loaded = materialize_loaded_problem(scene, source_root=REPO_ROOT)
        problem = loaded.workspace_problem or loaded.problem
        self.assertEqual(len(problem.tunnel_barriers), 1)
        self.assertEqual(len(problem.exchange_bias_interfaces), 1)
        self.assertEqual(len(problem.interfacial_anisotropies), 1)
        self.assertEqual(len(problem.external_circuits), 1)
        self.assertEqual(problem.magnets[1].voronoi_fields[0].to_ir("free_layer"), voronoi_ir)
        self.assertEqual([st.problem.study.to_ir()["kind"] for st in loaded.stages], [
            "iv_sweep",
            "bias_current_sweep",
            "rf_frequency_sweep",
        ])

        canonical_script = render_scene_document_as_script(scene)
        for token in (
            "ExchangeBiasInterface",
            "InterfacialAnisotropy",
            "TunnelBarrierInterface",
            "ExternalCircuit",
            "voronoi",
            "add_iv_sweep",
            "add_bias_current_sweep",
            "add_rf_frequency_sweep",
        ):
            self.assertIn(token, canonical_script)


if __name__ == "__main__":
    unittest.main()
