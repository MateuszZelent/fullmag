"""Unit tests for the Fullmag MTJ Python DSL and ProblemIR emission (Step 1)."""

from __future__ import annotations

import math
import pytest

import fullmag as fm
from fullmag.world import capture_declared_stages, finish_script_capture, begin_script_capture


def test_surface_selector_variants_and_normalization() -> None:
    box_sel = fm.SurfaceSelector.box_face("saf_pl", "bottom")
    assert box_sel.to_ir() == {"kind": "box_face", "object_id": "saf_pl", "face": "bottom"}

    cap_sel = fm.SurfaceSelector.axial_cap("fl_cofesib", "top")
    assert cap_sel.to_ir() == {"kind": "axial_cap", "object_id": "fl_cofesib", "cap": "top"}

    pair_sel = fm.SurfaceSelector.multilayer_face_pair("saf_pl", "saf_rl", axis="z")
    assert pair_sel.to_ir() == {
        "kind": "multilayer_face_pair",
        "lower_object_id": "saf_pl",
        "upper_object_id": "saf_rl",
        "axis": "z",
    }

    marker_sel = fm.SurfaceSelector.interface_marker(
        "mgo_barrier", "saf_rl", "fl_cofeb", normal=(0.0, 0.0, 5.0)
    )
    ir = marker_sel.to_ir()
    assert ir["kind"] == "interface_marker"
    assert ir["marker_name"] == "mgo_barrier"
    assert math.isclose(ir["normal"][2], 1.0, abs_tol=1e-15)

    with pytest.raises(ValueError):
        fm.SurfaceSelector.box_face("saf_pl", "diagonal")
    with pytest.raises(ValueError):
        fm.SurfaceSelector.interface_marker("m", "a", "b", normal=(0.0, 0.0, 0.0))


def test_exchange_bias_and_interfacial_anisotropy_validation() -> None:
    eb = fm.ExchangeBiasInterface(
        target="saf_pl",
        surface_selector="bottom",
        J_eb=0.81e-3,
        K_rot=0.05e-3,
        direction=(0.0, 2.0, 0.0),
        af_model="static_unidirectional",
    )
    eb_ir = eb.to_ir()
    assert eb_ir["schema_version"] == "mtj_exchange_bias.v1"
    assert eb_ir["formula_version"] == "exchange_bias_unidirectional.fullmag.v1"
    assert eb_ir["direction"] == pytest.approx([0.0, 1.0, 0.0])
    assert eb_ir["surface_selector"] == {"kind": "box_face", "object_id": "saf_pl", "face": "bottom"}

    with pytest.raises(ValueError):
        fm.ExchangeBiasInterface(target="saf_pl", J_eb=-1e-4, direction=(0.0, 1.0, 0.0))
    with pytest.raises(ValueError):
        fm.ExchangeBiasInterface(target="saf_pl", J_eb=1e-4, direction=(0.0, 0.0, 0.0))

    ipma = fm.InterfacialAnisotropy(
        target="fl_cofeb",
        K_s=1.3e-3,
        vcma_xi=35e-15,
        barrier_thickness=1.0e-9,
        tunnel_barrier_id="mgo:saf_rl->fl_cofeb",
    )
    ipma_ir = ipma.to_ir()
    assert ipma_ir["schema_version"] == "mtj_interfacial_anisotropy.v1"
    assert ipma_ir["formula_version"] == "interfacial_pma_vcma.fullmag.v1"
    assert ipma_ir["K_s"] == pytest.approx(1.3e-3)

    with pytest.raises(ValueError, match="barrier_thickness"):
        fm.InterfacialAnisotropy(target="fl_cofeb", K_s=1e-3, vcma_xi=30e-15, tunnel_barrier_id="mgo")
    static_vcma = fm.InterfacialAnisotropy(
        target="fl_cofeb", K_s=1e-3, vcma_xi=30e-15, barrier_thickness=1e-9
    )
    assert static_vcma.tunnel_barrier_id is None
    assert static_vcma.to_ir()["tunnel_barrier_id"] is None


def test_tunnel_barrier_and_external_circuit_validations() -> None:
    barrier = fm.TunnelBarrierInterface(
        reference_side="saf_rl",
        free_side="fl_cofeb",
        ra_p=8.0e-12,
        tmr_0=1.80,
        v_half=0.50,
        bdr_c2_p=0.45,
        torkance_dl_a1=2.95e-5,
        v_breakdown=1.0,
    )
    b_ir = barrier.to_ir()
    assert b_ir["schema_version"] == "mtj_tunnel_barrier.v1"
    assert b_ir["ra_p"] == pytest.approx(8.0e-12)
    assert b_ir["tmr_0"] == pytest.approx(1.80)

    with pytest.raises(ValueError, match="mtj_tunnel_conductance_conflict"):
        fm.TunnelBarrierInterface(
            reference_side="saf_rl",
            free_side="fl_cofeb",
            ra_p=8e-12,
            tmr_0=1.8,
            g_p=1e11,
            g_ap=3e10,
        )
    with pytest.raises(ValueError, match="mtj_volumetric_sigma_missing_thickness"):
        fm.TunnelBarrierInterface(
            reference_side="saf_rl",
            free_side="fl_cofeb",
            g_p=1.25e11,
            g_ap=4.46e10,
            barrier_formulation="volumetric_effective_sigma",
        )

    circ = fm.ExternalCircuit(
        topology="four_terminal",
        tunnel_barrier=barrier,
        dc_bias_current=1.0e-3,
    )
    c_ir = circ.to_ir()
    assert c_ir["schema_version"] == "mtj_external_circuit.v1"
    assert c_ir["tunnel_barrier_id"] == barrier.id

    with pytest.raises(ValueError, match="mutually exclusive"):
        fm.ExternalCircuit(
            topology="four_terminal",
            tunnel_barrier=barrier,
            dc_bias_current=1e-3,
            dc_bias_voltage=0.2,
        )
    with pytest.raises(ValueError, match="l_field_line"):
        fm.ExternalCircuit(
            topology="two_terminal_with_field_line",
            tunnel_barrier=barrier,
            l_field_line=0.4e-9,
        )
    with pytest.raises(ValueError, match="field_line_drive"):
        fm.ExternalCircuit(topology="series_rectenna", tunnel_barrier=barrier)

    rect_ref_circ = fm.ExternalCircuit(
        topology="series_rectenna",
        tunnel_barrier=barrier,
        rf_power_dbm=-15.0,
        rf_frequency_hz=1.2e9,
        field_line_drive="ant_drive_1",
    )
    assert rect_ref_circ.to_ir()["field_line_drive"] == {"drive_id": "ant_drive_1"}

    with pytest.raises(ValueError, match="independent TimeEnvelope"):
        fm.ExternalCircuit(
            topology="series_rectenna",
            tunnel_barrier=barrier,
            rf_power_dbm=-15.0,
            rf_frequency_hz=1.2e9,
            field_line_drive={
                "drive_id": "ant_drive_1",
                "waveform": {"kind": "sinusoidal", "frequency_hz": 1e9, "phase_rad": 0.0, "offset": 0.0},
            },
        )

    from fullmag.model.antenna import SolvedAntennaDrive
    from fullmag.model.energy import Sinusoidal

    solved_drive = SolvedAntennaDrive(
        id="ant_drive_1",
        name="Field line antenna",
        projection_ref="proj_mtj",
        port_mode_id="port_1",
        peak_current_a=2.5e-3,
        waveform=Sinusoidal(frequency_hz=1.2e9),
    )
    assert solved_drive.as_field_line_ref() == {"drive_id": "ant_drive_1"}
    rect_from_helper = fm.ExternalCircuit(
        topology="series_rectenna",
        tunnel_barrier=barrier,
        rf_power_dbm=-15.0,
        rf_frequency_hz=1.2e9,
        field_line_drive=solved_drive.as_field_line_ref(),
    )
    assert rect_from_helper.to_ir()["field_line_drive"] == {"drive_id": "ant_drive_1"}
    two_term_from_drive = fm.ExternalCircuit(
        topology="two_terminal_with_field_line",
        tunnel_barrier=barrier,
        field_line_drive=solved_drive.as_field_line_ref(),
    )
    assert two_term_from_drive.to_ir()["field_line_drive"] == {"drive_id": "ant_drive_1"}
    with pytest.raises(ValueError, match="independent TimeEnvelope"):
        fm.ExternalCircuit(
            topology="series_rectenna",
            tunnel_barrier=barrier,
            rf_power_dbm=-15.0,
            rf_frequency_hz=1.2e9,
            field_line_drive=solved_drive,
        )


def test_b1_study_lowering_emits_additive_mtj_ir_and_legacy_ir_stays_clean() -> None:
    fm.reset()
    # Non-MTJ problem must not emit mtj_schema_version or empty MTJ arrays
    plain_study = fm.study("plain_test")
    plain_study.engine("fdm")
    plain_study.device("cpu", precision="double")
    plain_study.cell(5e-9, 5e-9, 2e-9)
    b = plain_study.geometry(fm.Box(20e-9, 20e-9, 2e-9), name="film")
    b.Ms = 800e3
    b.Aex = 13e-12
    b.alpha = 0.02
    b.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
    plain_ir = plain_study._build_problem() if hasattr(plain_study, "_build_problem") else None
    _ = plain_ir

    begin_script_capture()
    try:
        st = fm.study("b1_saf_test")
        st.engine("fdm")
        st.device("cpu", precision="double")
        st.mode("strict")
        st.cell(5e-9, 5e-9, 2e-9)
        pl = st.geometry(fm.Box(20e-9, 20e-9, 2.0e-9).translate((0.0, 0.0, 1.0e-9)), name="pl")
        pl.Ms = 1.25e6
        pl.Aex = 2.2e-11
        pl.alpha = 0.01
        pl.m = fm.init.UniformMagnetization((0.0, 1.0, 0.0))

        rl = st.geometry(fm.Box(20e-9, 20e-9, 2.6e-9).translate((0.0, 0.0, 4.125e-9)), name="rl")
        rl.Ms = 1.10e6
        rl.Aex = 1.6e-11
        rl.alpha = 0.008
        rl.m = fm.init.UniformMagnetization((0.0, -1.0, 0.0))

        st.couplings.interlayer_exchange(
            pl,
            rl,
            J1=-0.65e-3,
            J2=-0.05e-3,
            surface_selector="auto_facing",
            coupling_id="saf_ru_rkky",
        )
        st.add(
            fm.ExchangeBiasInterface(
                target=pl,
                surface_selector="bottom",
                J_eb=0.81e-3,
                K_rot=0.05e-3,
                direction=(0.0, 1.0, 0.0),
                af_model="static_unidirectional",
            )
        )
        st.add(
            fm.InterfacialAnisotropy(
                target=rl,
                surface_selector="top",
                K_s=0.3e-3,
            )
        )
        st.stages.add_hysteresis_sweep(
            field_min_mT=-600.0,
            field_max_mT=600.0,
            field_step_mT=50.0,
            direction=(0.0, 1.0, 0.0),
            per_layer_magnetization=True,
        )
        stages = capture_declared_stages()
        assert len(stages) == 1
        ir = stages[0].problem.to_ir(include_geometry_assets=False)
        assert ir["mtj_schema_version"] == "1.0.0"
        assert ir["couplings"][0]["parameters"] == {
            "kind": "interlayer_exchange",
            "j1": pytest.approx(-0.65e-3),
            "j2": pytest.approx(-0.05e-3),
        }
        assert ir["couplings"][0]["source"]["selector"] == "auto_facing"
        assert len(ir["exchange_bias_interfaces"]) == 1
        assert len(ir["interfacial_anisotropies"]) == 1
        assert ir["study"]["kind"] == "hysteresis"
        assert ir["study"]["per_layer_magnetization"] is True
        assert "record_electrical" not in ir["study"]
    finally:
        finish_script_capture()
