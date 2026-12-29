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

Model a 300 nm magnetic tunnel junction (MTJ) based on the INL Braga
`VPW34-TJ8562` stack. Two magnetic layers form a synthetic antiferromagnet
(SAF). The other two form the free layer, which starts in a vortex state.
First relax the magnetization. Then measure how the junction responds to
a field, a current and a radio-frequency drive.

The stack uses exchange across the metallic spacers, a tunnel barrier and
voltage-dependent magnetic anisotropy. The barrier model includes tunnelling
magnetoresistance and spin-transfer torque. See
{doc}`../python-api/interactions/mtj-interfaces` for the circuit and barrier
parameters and {doc}`../python-api/interactions/inter-region-couplings` for
exchange across the spacers.

## 1. Nominal Device Stack and Geometry ($d = 300\;\mathrm{nm}$)

| Functional layer | Thickness ($\mathrm{nm}$) | Role in `VPW34-TJ8562` | Primary FullMag construct |
| --- | --- | --- | --- |
| `saf_pl` (`CoFe30`) | $2.0$ | Exchange-biased pinned SAF layer on `6 IrMn` | `fm.ExchangeBiasInterface` |
| `Ru` spacer | $0.825$ | Antiferromagnetic RKKY SAF coupling | `study.couplings.interlayer_exchange` ($J_1 < 0$) |
| `saf_rl` (`CoFe40B20`) | $2.6$ | SAF reference layer interfacing MgO barrier | `TunnelBarrierInterface.reference_side` |
| `MgO` tunnel barrier | $1.0$ | BDR tunneling conductance, TMR, and voltage STT | `fm.TunnelBarrierInterface` |
| `free_cofeb` (`CoFe40B20`) | $2.0$ | Interfacial PMA + VCMA active free sublayer | `fm.InterfacialAnisotropy` |
| `Ta` spacer | $0.21$ | Strong ferromagnetic RKKY coupling ($J_1 > 0$) | `study.couplings.rkky` ($J_1 > 0$) |
| `free_cofesib` (`CoFeSiB`) | $80.0$ | Thick amorphous vortex oscillator / pinning disk | `fm.texture.vortex` + `fm.fields.voronoi` |

The composite free layer combines a `2.0 nm` CoFeB interface layer with an
`80 nm` CoFeSiB disk. Its total thickness $L$ is about 0.55 times the disk
radius $R$, supporting a sub-GHz gyrotropic vortex mode.

## 2. Build the stack and set up the sweeps

```python
# %% INL VPW34-TJ8562 vortex MTJ
import fullmag as fm

study = fm.study("inl_vpw34_tj8562_d300")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(maximum_element_size=12.0e-9, minimum_element_size=4.0e-9)

# Magnetic layers, from bottom to top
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

# Antiparallel SAF layers and a counterclockwise vortex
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

# Antiferromagnetic coupling across Ru and ferromagnetic coupling across Ta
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

# Static exchange bias and surface anisotropy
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

With the Python package installed, run the script from the repository root
to inspect the model.

```console
python3 -B examples/vortex_mtj_inl_vpw34_workflow.py
```

The summary should list four magnets, two interlayer couplings and five
stages. This command builds the study without running the solver. Use
`--engine`, `--device` and `--diameter-nm` to inspect another configuration.

The first stage uses static exchange bias and surface anisotropy. The four
electrical sweeps also include the MgO barrier, voltage-dependent anisotropy
and driven circuit.

To run the default FEM CPU study after {doc}`setup <../getting-started/installation>`,
use the Docker launcher.

```console
just fullmag-dev-container examples/vortex_mtj_inl_vpw34_workflow.py "$PWD"
```

Check that the shared mesh has matching barrier interfaces. Review the
stopping reason for each stage before interpreting the curves. For the
separate MTJ validation cases, see {doc}`../validation/cpu-gpu-parity`.
