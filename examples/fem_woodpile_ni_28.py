"""Parametric reconstruction from Zenodo 18552513 (CC BY 4.0).
M. Gołębiewski and M. Krawczyk. COMSOL 6.1, geom1, elp4, elp5, ext3, ext4.
Axes are expanded by d_sh. This is not a constant normal offset.
Fullmag airbox, field and relaxation step are for a mesh smoke test only.
"""
import fullmag as fm

fm.reset()
study = fm.study("woodpile_Ni_28")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(6.465e-6, 6.465e-6, 5e-6))
study.universe.mesh(maximum_element_size=300e-9)
# Distances in nm until converted to SI at the DSL boundary.
pitch = 1000.
d_sh = 30.
penetration = 410.
within_pair = 2 * (350 + d_sh) - penetration
between_pairs = 2 ** .5 * pitch / 2
if not 0 < within_pair < between_pairs:
    raise ValueError("The two sublayers must stay within the pair repeat.")

def stack(coat):
    radius = 125 + coat
    half_height = 350 + coat
    def sublayer(i, j):
        layer = fm.Woodpile(
            layers=1, rods_per_layer=4 - i % 2, length=(4000 + 2 * radius) * 1e-9,
            radius=radius * 1e-9, half_height=half_height * 1e-9, pitch=pitch * 1e-9,
            name=f"layer_{2*i+j}_{int(coat)}",
        )
        z = (i - 1.5) * between_pairs + (j - .5) * within_pair
        shift = (0., 0., z * 1e-9)
        if j:
            return layer.translate(shift)
        return layer.transform(translation=shift, rotation_quat=(0., 0., .5 ** .5, .5 ** .5))

    def pair(i):
        return sublayer(i, 0).union(sublayer(i, 1))

    return (pair(0).union(pair(1))).union(pair(2).union(pair(3)))

shape = fm.Difference(stack(d_sh), stack(0.), name="Ni")
body = study.geometry(shape, name="Ni 30 nm", object_id="woodpile-ni")
body.Ms = 400e3
body.Aex = 8e-12
body.alpha = .008
body.m = fm.texture.uniform(1., 0., 0.)
body.mesh(maximum_element_size=80e-9, algorithm_3d=1, order=1, compute_quality=True, per_element_quality=True)
# Set to False for the baseline. Re-select the four outer arcs after a geometry change.
refine_joint = True
if refine_joint:
    body.mesh.local_rule(
        id="ni-crossing-2-3", name="Ni · central crossing 2–3", frame="object",
        hmax=12e-9, transition=120e-9,
        target=dict(
            kind="cad", level="edge", mode="manual", angle_deg=45.,
            hmin=4e-9, thickness=20e-9, growth=1.5, scope="both", exclude=[],
            include=[
                "cad-edge-10b91531fa46bd4b182ae84e7bcaacd3",
                "cad-edge-887b5cc9dbfe39a8e44d09ca3ad5f58d",
                "cad-edge-e712e83c4e45c049c4f06a722a18d889",
                "cad-edge-fa35d0bf336d26cde63cbe7ebba0eae0",
            ],
        ),
    )
study.b_ext(.2, 0., 0.)
study.exchange()
study.demag(realization="poisson_robin")
study.build_domain_mesh()
study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=1)
study.interactive(True)
study.wait_for_solve(True)
