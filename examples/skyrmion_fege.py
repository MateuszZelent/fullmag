"""Current pulse and free motion of a Bloch skyrmion in a FeGe nanotrack.

Run each current independently. FULLMAG_SKYRMION_CURRENT is the signed
conventional current density in A/m² along +x. Use 0 (control), 5.7e10
(Fig. 3), or 8.69e10 (the high-current end of Fig. 2). FULLMAG_SKYRMION_PROFILE selects the 5 nm
pilot or the 2 nm paper mesh. FULLMAG_SKYRMION_FIELD_T sets Bz in tesla
(default 0.150; use 0.234 for the field experiment). The default is the 5.7e10 pilot.

Song et al., Nature Communications 15, 5614 (2024),
https://doi.org/10.1038/s41467-024-49976-6, Methods and Figs. 2–3.
This clean track omits the paper's unspecified random pinning map,
demagnetization, heating, and temperature fluctuations. The pilot is not
a mesh-converged reproduction. Use a fixed middle-z plane for tracking.
"""

# %% SI parameters and independent run selection
import math
import os

import fullmag as fm

PROFILE = os.environ.get("FULLMAG_SKYRMION_PROFILE", "pilot").strip().lower()
CURRENT = float(os.environ.get("FULLMAG_SKYRMION_CURRENT", "5.7e10"))
FIELD_T = float(os.environ.get("FULLMAG_SKYRMION_FIELD_T", "0.150"))
if PROFILE not in {"pilot", "paper"}:
    raise ValueError("FULLMAG_SKYRMION_PROFILE must be pilot or paper")
if not math.isfinite(CURRENT):
    raise ValueError("FULLMAG_SKYRMION_CURRENT must be finite")
if not math.isfinite(FIELD_T):
    raise ValueError("FULLMAG_SKYRMION_FIELD_T must be finite")

SIZE = (1000e-9, 100e-9, 150e-9)
CELL = (5e-9, 5e-9, 5e-9) if PROFILE == "pilot" else (2e-9, 2e-9, 2e-9)
SAMPLE_PERIOD = 0.1e-9 if PROFILE == "pilot" else 0.5e-9
DT_MAX = 1e-12 if PROFILE == "pilot" else 0.16e-12
PULSE = 5e-9
FREE = 10e-9

# %% Geometry and material
study = fm.study("skyrmion_fege")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
# Let the single Box define the grid. This keeps the seed analytic until planning.
study.cell(*CELL)
study.pbc(x=True, y=False, z=False)
track = study.geometry(fm.Box(size=SIZE, name="track"), name="track", object_id="track")
track.Ms = 384e3
track.Aex = 3.25e-12
track.Dbulk = 0.583e-3
track.alpha = 0.0167

# Positive bulk DMI favors +pi/2 helicity for the down-core Bloch texture.
track.m = fm.texture.bloch_skyrmion(
    radius=35e-9, wall_width=10e-9, chirality=1, core_polarity=-1
).with_mapping(space="world", projection="object_local")
study.disable_demag()
study.b_ext(0.0, 0.0, FIELD_T)
study.solver(
    integrator="rk45", dt_initial=1e-14, dt_min=1e-18,
    dt_max=DT_MAX, max_err=1e-5, gamma=221100.0,
)

# %% Signed conventional current. FDM's versioned MuMax3 operator is
# central-stencil Zhang–Li with g=2. A positive J advects the texture toward −x.
study.spin_torque(
    fm.ZhangLiSTT(
        current_density=(CURRENT, 0.0, 0.0),
        degree=0.7,
        beta=0.1336,
        id="fege_zhang_li",
        target=fm.RegionRef("track"),
        lande_g=2.0,
        operator_version="zl_mumax3_central_v1",
    )
)
study.runtime_metadata("skyrmion_fege", {
    "profile": PROFILE,
    "current_A_m2": CURRENT,
    "field_T": FIELD_T,
    "current_convention": "conventional_charge_current",
    "pulse_duration_s": PULSE,
    "free_duration_s": FREE,
    "cell_m": list(CELL),
    "source": "https://doi.org/10.1038/s41467-024-49976-6",
})

# %% Relax at zero current, drive for 5 ns, then continue with the torque off.
study.stages.set_spin_torque_enabled(
    module_id="fege_zhang_li", enabled=False, stage_id="disable_stt_for_relax"
)
# Exclude the relaxation clock from the pulse. The torque threshold is in T.
study.stages.add_relax(
    stage_id="relax", algorithm="llg_overdamped", dt=0.5 * DT_MAX,
    tolT=1e-5, max_steps=100000,
)
study.stages.set_spin_torque_enabled(
    module_id="fege_zhang_li", enabled=True, stage_id="enable_stt_for_pulse"
)

# Each physical stage has its own Zarr field and scalar table on the same clock.
def sample_dynamics(stage):
    return stage.autosave(
        fm.StageAutosave(
            target="main", format="zarr", layout="continuous",
            table=fm.TableAutosave(t_sampl=SAMPLE_PERIOD, quantities=("t", "e_total")),
            fields=(fm.FieldAutosave("m", every=SAMPLE_PERIOD),),
        )
    )


sample_dynamics(study.stages.add_run(PULSE, stage_id="pulse"))
study.stages.set_spin_torque_enabled(
    module_id="fege_zhang_li", enabled=False, stage_id="disable_stt_for_free"
)
sample_dynamics(study.stages.add_run(FREE, stage_id="free"))
