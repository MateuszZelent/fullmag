"""Permalloy antidot array. Static state for the conservative Gamma calculation."""

# %% Execution and SI inputs
import math
import fullmag as fm

study = fm.study("py_gamma_d100_g5")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.interactive(False)

period = 500e-9
thickness = 20e-9
diameter = 100e-9
pitch = 5e-9
angle = math.radians(0.001)
bias = (0.05 * math.cos(angle), 0.05 * math.sin(angle), 0.0)
size = (period, period, thickness)
study.universe(mode="manual", size=size, center=(0., 0., 0.), padding=(0., 0., 0.))
study.cell(pitch, pitch, pitch)
study.pbc(x=True, y=True, z=False, demag="truncated_images", images=(16, 16, 0))
study.boundary_correction("none")

# %% A cylindrical void with free exchange boundaries
hole = fm.Cylinder(radius=diameter / 2, height=thickness)
film = study.geometry(fm.Box(size=size) - hole, name="Permalloy", object_id="py")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.01
film.m = fm.init.UniformMagnetization((math.cos(angle), math.sin(angle), 0.0))
study.exchange()
study.demag()
study.b_ext(*bias)
study.solver(gamma=2.211e5)

# %% Save the field components for a check of the linearized operator
relax = study.stages.add_relax(
    stage_id="relax", algorithm="projected_gradient_bb", tolT=1e-7, max_steps=20000,
)
relax.autosave(fm.StageAutosave(
    target="relax", format="zarr",
    table=fm.TableAutosave(
        every_steps=10,
        quantities=["step", "mx", "my", "mz", "E_total", "max_torque_T"],
    ),
    fields=[fm.FieldAutosave(key, every_steps=500) for key in ("m", "H_demag", "H_ex", "H_eff")],
))
