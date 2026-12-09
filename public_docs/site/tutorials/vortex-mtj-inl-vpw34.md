---
title: INL VPW34-TJ8562 Vortex MTJ Simulation Workflow
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-12-09
reviewed_revision: ba7168104e292d17d91440e9896fcb6349f6f4d9
---

(public-docs-tutorials-vortex-mtj-inl-vpw34)=
# INL VPW34-TJ8562 Vortex MTJ Simulation Workflow

Configure a complete four-layer synthetic-antiferromagnet (SAF) + vortex free-layer magnetic tunnel junction matching the INL Braga `VPW34-TJ8562` nanopillar stack (`IrMn / 2.0 CoFe30 / 0.825 Ru / 2.6 CoFe40B20 / MgO / 2.0 CoFe40B20 / 0.21 Ta / 80 CoFeSiB`) using FullMag's stage-first Python DSL (`fm.study(...)`).

For full parameter contracts on the MTJ interface and circuit classes used below, see {doc}`../python-api/interactions/mtj-interfaces` and {doc}`../python-api/interactions/inter-region-couplings`.

## 1. Nominal Device Stack and Geometry ($d = 300\;\mathrm{nm}$)

| Functional layer | Thickness ($\mathrm{nm}$) | Role in `VPW34-TJ8562` | Primary FullMag construct |
| --- | --- | --- | --- |
| `saf_pl` (`CoFe30`) | $2.0$ | Exchange-biased pinned SAF layer on `6 IrMn` | `fm.ExchangeBiasInterface` |
| `Ru` spacer | $0.825$ | Antiferromagnetic RKKY SAF coupling | `study.couplings.rkky` ($J_1 < 0$) |
| `saf_rl` (`CoFe40B20`) | $2.6$ | SAF reference layer interfacing MgO barrier | `TunnelBarrierInterface.reference_side` |
| `MgO` tunnel barrier | $1.0$ | BDR tunneling conductance, TMR, and voltage STT | `fm.TunnelBarrierInterface` |
| `free_cofeb` (`CoFe40B20`) | $2.0$ | Interfacial PMA + VCMA active free sublayer | `fm.InterfacialAnisotropy` |
| `Ta` spacer | $0.21$ | Strong ferromagnetic RKKY coupling ($J_1 > 0$) | `study.couplings.rkky` ($J_1 > 0$) |
| `free_cofesib` (`CoFeSiB`) | $80.0$ |Thick amorphous vortex oscillator / pinning disk | `fm.texture.vortex` + `fm.fields.voronoi` |

The composite free layer combines a high-TMR `2.0 nm` CoFeB interface layer with an `80 nm` CoFeSiB disk ($\beta = L / R \approx 0.55$) supporting a sub-GHz gyrotropic vortex mode.

## 2. Multilayer Authoring, Voronoi Disorder, and Interfaces

```python
# %% Stage-first INL VPW34-TJ8562 vortex MTJ stack, couplings, barrier, and circuit
import fullmag as fm

study = fm.study("inl_vpw34_tj8562_d300")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(maximum_element_size=12.0e-9, minimum_element_size=4.0e-9)

# 1. Nanopillar cylinders stacked along +z (radius = 150 nm -> d = 300 nm)
saf_pl = study.geometry(
    fm.Translate(fm.Cylinder(radius=150e-9, height=2.0e-9), (0.0, 0.0, 1.0e-9)),
    name="saf_pl",
)
saf_rl = study.geometry(
    fm.Translate(fm.Cylinder(radius=150e-9, height=2.6e-9), (0.0, 0.0, 4.125e-9)),
    name="saf_rl",
)
free_cofeb = study.geometry(
    fm.Translate(fm.Cylinder(radius=150e-9, height=2.0e-9), (0.0, 0.0, 7.425e-9)),
    name="free_cofeb",
)
free_cfsb = study.geometry(
    fm.Translate(fm.Cylinder(radius=150e-9, height=80.0e-9), (0.0, 0.0, 48.635e-9)),
    name="free_cofesib",
)

# 2. Material assignments, uniform SAF textures, and CCW C=+1 vortex free state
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

# 3. Interlayer RKKY across Ru (AFM, bilinear + biquadratic) and Ta (FM) spacers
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
    J1=1.20e-3,
    coupling_id="rkky_free_ta",
)

# 4. Exchange bias, MgO tunnel barrier, interfacial PMA+VCMA, and 4T external circuit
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

# %% Electrical characterization after magnetic relaxation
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
```

## 3. Inspect and run the repository example

From the repository root, `python3 -B examples/vortex_mtj_inl_vpw34_workflow.py` prints the requested engine and device, four magnetic bodies, two interlayer couplings and five stage kinds. Use `--engine fem|fdm`, `--device cpu|gpu` and `--diameter-nm` for parameterized capture. The first stage contains the static exchange bias and surface anisotropy. The four electrical stages also contain the MgO barrier, the voltage-dependent part of the anisotropy, and the driven circuit.

To submit the default FEM CPU study, open `examples/vortex_mtj_inl_vpw34_workflow.py` in a configured Fullmag workspace or use `fullmag examples/vortex_mtj_inl_vpw34_workflow.py` in its managed runtime. FEM transport needs a shared mesh with matched barrier interfaces. Inspect the mesh evidence and stage stop reasons before interpreting the sweep curves. The parameter values and stage budgets here illustrate the authoring workflow. Device-level validation uses the B1–B6 cases in {doc}`../validation/qualification-status`.
