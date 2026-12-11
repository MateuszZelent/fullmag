"""FEM CPU stability on the three branches of the rotating-field FRC."""

from pathlib import Path
import runpy

# %% Compute the damped, driven nonlinear orbits by pseudo-arclength continuation.
example = Path(__file__).with_name("fem_driven_frc_foldover.py")
study = runpy.run_path(str(example))["study"]

# %% Analyze orbits on both outer branches and between the two folds.
study.stages.add_floquet_stability(
    stage_id="frc_stability",
    orbit_stage_id="frc_foldover",
    arc_step_selector=[32, 320, 460],
    modulation_q_grid=[(0.0, 0.0, 0.0)],
    hill_harmonics=5,
    num_exponents=6,
)
