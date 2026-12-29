"""Canonical FullMag INL VPW34-TJ8562 vortex MTJ multi-stage workflow.

Constructs the synthetic-antiferromagnet (SAF) + MgO barrier + composite
CoFeB/CoFeSiB free-layer nanopillar, attaches Voronoi grain disorder, RKKY
spacers, exchange bias, interfacial PMA+VCMA, tunnel barrier transport, and
external circuit, and declares relax / R(H) / I(V) / I_dc / RF spin-diode
stages.

Run this file with Python to inspect the requested study. The Fullmag script
launcher loads build() and schedules the declared stages in a configured runtime.
"""

from __future__ import annotations

import argparse
import json

import fullmag as fm
from fullmag.world import begin_script_capture, capture_declared_stages, finish_script_capture


def build(*, engine: str = "fem", device: str = "cpu", diameter_nm: float = 300.0) -> fm.Problem:
    radius_m = 0.5 * diameter_nm * 1.0e-9
    study = fm.study(f"inl_vpw34_tj8562_d{int(round(diameter_nm))}")
    study.engine(engine)
    study.device(device, precision="double")
    study.mode("strict")
    if engine == "fem":
        study.objects.mesh.defaults(maximum_element_size=12.0e-9, minimum_element_size=4.0e-9)

    saf_pl = study.geometry(
        fm.Translate(fm.Cylinder(radius=radius_m, height=2.0e-9), (0.0, 0.0, 1.0e-9)),
        name="saf_pl",
    )
    saf_rl = study.geometry(
        fm.Translate(fm.Cylinder(radius=radius_m, height=2.6e-9), (0.0, 0.0, 4.125e-9)),
        name="saf_rl",
    )
    free_cofeb = study.geometry(
        fm.Translate(fm.Cylinder(radius=radius_m, height=2.0e-9), (0.0, 0.0, 7.425e-9)),
        name="free_cofeb",
    )
    free_cfsb = study.geometry(
        fm.Translate(fm.Cylinder(radius=radius_m, height=80.0e-9), (0.0, 0.0, 48.635e-9)),
        name="free_cofesib",
    )

    if engine == "fdm":
        study.universe.mesh(cell_size=(5.0e-9, 5.0e-9, 2.0e-9))
        # Match the reference layer's thickness exactly while resolving the thick free layer in z.
        for magnet, dz in ((saf_pl, 2.0e-9), (saf_rl, 2.6e-9), (free_cofeb, 2.0e-9), (free_cfsb, 2.0e-9)):
            magnet.mesh(cell_size=(5.0e-9, 5.0e-9, dz))

    saf_pl.Ms, saf_pl.Aex, saf_pl.alpha = 1.10e6, 1.5e-11, 0.02
    saf_pl.m = fm.texture.uniform(0.0, 1.0, 0.0)

    saf_rl.Ms, saf_rl.Aex, saf_rl.alpha = 1.05e6, 1.5e-11, 0.015
    saf_rl.m = fm.texture.uniform(0.0, -1.0, 0.0)

    free_cofeb.Ms, free_cofeb.Aex, free_cofeb.alpha = 1.05e6, 1.5e-11, 0.01
    free_cofeb.m = fm.texture.vortex(circulation=1, core_polarity=1)

    free_cfsb.Ms, free_cfsb.Aex, free_cfsb.alpha = 7.2e5, 1.2e-11, 0.008
    free_cfsb.Ku1 = 0.0
    free_cfsb.material_fields.add(
        fm.fields.voronoi(
            grain_size=25.0e-9,
            seed=17,
            ms_std=0.04,
            ku1_mean=1.2e3,
            ku1_std=500.0,
            axis_distribution="uniform_3d",
            gb_exchange_scale=0.6,
        )
    )
    free_cfsb.m = fm.texture.vortex(circulation=1, core_polarity=1)

    study.couplings.interlayer_exchange(
        saf_pl.surface("top"),
        saf_rl.surface("bottom"),
        J1=-0.65e-3,
        J2=-0.05e-3,
        coupling_id="rkky_saf_ru",
    )
    study.couplings.rkky(
        free_cofeb.surface("top"),
        free_cfsb.surface("bottom"),
        J1=1.20e-3, execution="iec_v1",
        coupling_id="rkky_free_ta",
    )

    study.add(
        fm.ExchangeBiasInterface(
            target=saf_pl,
            J_eb=0.80e-3,
            K_rot=0.05e-3,
            direction=(0.0, 1.0, 0.0),
            surface_selector=fm.SurfaceSelector.axial_cap(saf_pl, "bottom"),
            af_model="static_unidirectional",
            id="eb_irmn_cofe",
        )
    )
    # Relax the conservative stack before enabling voltage-dependent terms or circuit drive.
    free_surface = fm.SurfaceSelector.axial_cap(free_cofeb, "bottom")
    study.add(
        fm.InterfacialAnisotropy(
            target=free_cofeb, K_s=1.20e-3, surface_selector=free_surface, id="ipma_mgo_free"
        )
    )
    study.stages.add_relax(stage_id="relax_vortex", dt=5.0e-13, max_steps=10_000)

    barrier = fm.TunnelBarrierInterface(
        reference_side=saf_rl,
        free_side=free_cofeb,
        ra_p=8.0e-12,
        tmr_0=1.80,
        v_half=0.50,
        bdr_c2_p=0.45,
        torkance_dl_a1=2.95e-5,
        torkance_fl_b2=6.0e-6,
        v_breakdown=1.2,
        barrier_thickness_m=1.0e-9,
        surface_selector=fm.SurfaceSelector.multilayer_face_pair(saf_rl, free_cofeb, axis="z"),
        id="mgo_barrier",
    )
    study.add(barrier)
    study.add(
        fm.InterfacialAnisotropy(
            target=free_cofeb,
            K_s=0.0,
            vcma_xi=35.0e-15,
            barrier_thickness=1.0e-9,
            tunnel_barrier_id=barrier.id,
            surface_selector=free_surface,
            id="vcma_mgo_free",
        )
    )
    circuit = fm.ExternalCircuit(
        topology="four_terminal",
        tunnel_barrier=barrier,
        z0=50.0,
        r_series=6.0,
        c_pad=45.0e-15,
        bias_tee_c=100.0e-12,
        bias_tee_l=1.0e-6,
        r_load=1000.0,
        dc_bias_current=1.5e-3,
        rf_power_dbm=-20.0,
        rf_frequency_hz=450.0e6,
        id="circuit_4t",
    )
    study.add(circuit)

    study.stages.add_hysteresis_sweep(
        field_min_mT=-80.0,
        field_max_mT=80.0,
        field_step_mT=20.0,
        direction=(0.0, 1.0, 0.0),
        record_electrical=True,
        per_layer_magnetization=True,
        circuit_id=circuit.id,
    )
    study.stages.add_iv_sweep(
        stage_id="iv_curve",
        mode="current",
        schedule=[-2.0e-3, -1.0e-3, 0.0, 1.0e-3, 2.0e-3],
        circuit_id=circuit.id,
    )
    study.stages.add_bias_current_sweep(
        stage_id="stno_bias",
        currents_a=[0.5e-3, 1.0e-3, 1.5e-3],
        circuit_id=circuit.id,
        transient_discard_s=5.0e-9,
        window_duration_s=10.0e-9,
        record_psd=True,
        record_vortex_core=True,
    )
    study.stages.add_rf_frequency_sweep(
        stage_id="spin_diode_rf",
        frequencies_hz=[300.0e6, 450.0e6, 600.0e6],
        rf_power_dbm=-20.0,
        circuit_id=circuit.id,
        field_vector_T=(0.0, 3.0e-3, 0.0),
    )

    return study.to_problem()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", choices=("fem", "fdm"), default="fem")
    parser.add_argument("--device", choices=("cpu", "gpu"), default="cpu")
    parser.add_argument("--diameter-nm", type=float, default=300.0)
    args = parser.parse_args()

    begin_script_capture()
    try:
        build(engine=args.engine, device=args.device, diameter_nm=args.diameter_nm)
        stages = capture_declared_stages()
    finally:
        finish_script_capture()

    ir = stages[-1].problem.to_ir(include_geometry_assets=False)
    meta = ir.get("problem_meta", {})
    runtime_sel = meta.get("runtime_metadata", {}).get("runtime_selection", {})
    summary = {
        "problem": meta.get("name"),
        "mtj_schema_version": ir.get("mtj_schema_version"),
        "engine": runtime_sel.get("backend"),
        "device": runtime_sel.get("device"),
        "magnets": len(ir.get("magnets", [])),
        "couplings": len(ir.get("couplings", [])),
        "exchange_bias_interfaces": len(ir.get("exchange_bias_interfaces", [])),
        "interfacial_anisotropies": len(ir.get("interfacial_anisotropies", [])),
        "tunnel_barriers": len(ir.get("tunnel_barriers", [])),
        "external_circuits": len(ir.get("external_circuits", [])),
        "declared_stages": [s.entrypoint_kind for s in stages],
    }
    print(json.dumps(summary, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
