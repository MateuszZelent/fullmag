"""3D multi-layer FEM chiral skyrmion tube for through-thickness depth linking.

Models a 60 nm thick B20 chiral cylindrical pillar on a 6-layer P1 FEM mesh so
planar Tet4/P1 sectioning across multiple ``z`` elevations resolves tube tilt,
radial breathing bow, and surface-twist helicity modulation.
"""

from __future__ import annotations

import os

import fullmag as fm
from fullmag.model.texture_monitor import TextureMonitorConfig, TextureSupportSpec


RADIUS_M = 90.0e-9
THICKNESS_M = 60.0e-9
LAYERS = 6
SAMPLE_PERIOD_S = float(os.environ.get("FULLMAG_FEM_TUBE_SAMPLE_S", "25.0e-12"))
DYNAMICS_DURATION_S = float(os.environ.get("FULLMAG_FEM_TUBE_DURATION_S", "1.5e-9"))

study = fm.study("magnetic_textures_fem_tube")
study.engine("fem")
study.device(os.environ.get("FULLMAG_FEM_DEVICE", "cpu"), precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(500.0e-9, 500.0e-9, 320.0e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(
    minimum_element_size=12.0e-9,
    maximum_element_size=75.0e-9,
    maximum_element_growth_rate=1.8,
    grading="geometric",
)

pillar = study.geometry(
    fm.Cylinder(radius=RADIUS_M, height=THICKNESS_M, name="chiral_pillar_shape"),
    name="chiral_pillar",
    object_id="chiral_pillar",
)
pillar.Ms = 384.0e3
pillar.Aex = 3.25e-12
pillar.Dbulk = 0.583e-3
pillar.alpha = 0.03
pillar.m = fm.texture.bloch_skyrmion(
    radius=32.0e-9,
    wall_width=10.0e-9,
    chirality=1,
    core_polarity=-1,
).with_mapping(space="world", projection="object_local")
pillar.mesh.thin_film(
    minimum_element_size=4.5e-9,
    maximum_element_size=6.0e-9,
    layers=LAYERS,
    topology="prismatic",
    exact_layers=True,
    transition="pyramid_to_tetrahedra",
    order=1,
)

study.b_ext(0.0, 0.0, 0.20)
study.demag(realization="poisson_robin")
study.fem_demag_solver(
    solver="CG",
    preconditioner="AMG",
    rtol=1.0e-10,
    max_iterations=500,
)
study.solver(
    integrator="rk45",
    max_err=1.0e-5,
    dt_min=1.0e-17,
    dt_max=5.0e-13,
    gamma=221_100.0,
)
study.runtime_metadata(
    "magnetic_textures_fem_tube",
    {
        "radius_m": RADIUS_M,
        "thickness_m": THICKNESS_M,
        "layers": LAYERS,
        "z_section_planes_m": [-25.0e-9, -15.0e-9, -5.0e-9, 5.0e-9, 15.0e-9, 25.0e-9],
    },
)

# Sample the interior sections of the pillar independently.
for idx, z_m in enumerate((-25.0e-9, -15.0e-9, -5.0e-9, 5.0e-9, 15.0e-9, 25.0e-9)):
    study.monitors.add_textures(
        monitor_id=f"tube-section-{idx}",
        name=f"tube_section_{idx}",
        stage_id="tube_dynamics",
        support=TextureSupportSpec(
            plane="xy", slice_mode="coordinate", slice_coordinate_m=z_m, object_id="chiral_pillar"
        ),
        every_s=SAMPLE_PERIOD_S,
        storage="tracks",
        config=TextureMonitorConfig(texture_family="skyrmion", max_cores=1),
        analysis_device="cpu",
    )

study.stages.add_relax(
    stage_id="relax_tube",
    algorithm="projected_gradient_bb",
    max_steps=40_000,
    tolT=1.0e-6,
)
study.stages.add_save_state(
    artifact_name="relaxed_tube_m.zarr",
    format="zarr",
    dataset="m",
)
study.stages.add_run(DYNAMICS_DURATION_S, stage_id="tube_dynamics").autosave(
    fm.StageAutosave(
        target="main",
        format="zarr",
        layout="continuous",
        table=fm.TableAutosave(
            t_sampl=SAMPLE_PERIOD_S,
            quantities=("t", "mx", "my", "mz", "e_ex", "e_demag", "e_total"),
        ),
        fields=(fm.FieldAutosave("m", every=SAMPLE_PERIOD_S),),
    )
)
