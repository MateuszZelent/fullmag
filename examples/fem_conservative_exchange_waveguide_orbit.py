"""Follow a finite-angle exchange wave on a P1 FEM cross section."""

import math

import fullmag as fm

# %% Specify a homogeneous guide and its signed axial wave vector.
width_m = 20e-9
ms_a_per_m = 800e3
exchange_j_per_m = 13e-12
bias_t = 0.018
angle_rad = 0.8
k_rad_per_m = -5e7
mu0 = 4e-7 * math.pi

study = fm.study("fem-conservative-exchange-waveguide-orbit")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.demag(enabled=False)
study.b_ext(0.0, 0.0, bias_t)

section_nodes_m = ((0.0, 0.0), (width_m, 0.0), (0.0, width_m))
core = study.geometry(
    fm.PolygonPrism(vertices_xy=section_nodes_m, thickness=width_m),
    name="core",
    object_id="waveguide-core",
)
core.Ms = ms_a_per_m
core.Aex = exchange_j_per_m
core.alpha = 0.0
core.m = fm.texture.uniform(0, 0, 1)

boundary = [
    {"triangle_index": 0, "local_edge_index": edge}
    for edge in range(3)
]
section = {
    "schema": "fullmag.waveguide-cross-section-mesh.v1",
    "nodes_uv_m": section_nodes_m,
    "triangles": [{"nodes": [0, 1, 2], "region_id": "core"}],
    "edges": [
        {"nodes": [0, 1], "incidences": [boundary[0]]},
        {"nodes": [0, 2], "incidences": [boundary[2]]},
        {"nodes": [1, 2], "incidences": [boundary[1]]},
    ],
    "regions": [
        {
            "kind": "magnetic",
            "region_id": "core",
            "object_id": "waveguide-core",
            "material_id": "mat_core",
        }
    ],
    "boundary_components": [
        {
            "boundary_component_id": "boundary-core-outer",
            "region_id": "core",
            "loop_kind": "outer",
            "half_edges": boundary,
        }
    ],
}
frame = {
    "origin_m": [0.0, 0.0, 0.0],
    "e_u": [1.0, 0.0, 0.0],
    "e_v": [0.0, 1.0, 0.0],
    "axis_unit": [0.0, 0.0, 1.0],
}

# %% Correct the full periodic LLG orbit at the specified action per metre.
gamma0 = fm.LLG().gamma
frequency_expected = gamma0 * (
    bias_t / mu0
    + 2.0 * exchange_j_per_m * k_rad_per_m**2 * math.cos(angle_rad) / (mu0 * ms_a_per_m)
)
action_per_m = (
    mu0 * ms_a_per_m / gamma0 * width_m**2 / 2.0 * (1.0 - math.cos(angle_rad))
)
study.stages.add_nonlinear_dispersion(
    stage_id="exchange_orbit",
    seed_angle_rad=angle_rad,
    frequency_seed_rad_s=0.95 * frequency_expected,
    harmonics=3,
    output_phase_count=24,
    waveguide=fm.WaveguideOrbit(
        frame=frame,
        cross_section_mesh=section,
        k_vector_rad_per_m=(0.0, 0.0, k_rad_per_m),
        reference_m_xyz=((0.0, 0.0, 1.0),) * len(section["nodes_uv_m"]),
        action_target_j_s_per_m=action_per_m,
    ),
)
