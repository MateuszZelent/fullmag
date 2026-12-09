"""Thermal spectrum of an open 1600 × 800 × 1.7 nm CoFeB rectangle.

Set FULLMAG_COFEB_TEMPERATURE_K and FULLMAG_COFEB_GILBERT_ALPHA from the
measurement. FULLMAG_COFEB_OUTPUT_ZARR must point to the dedicated storage
mount visible to the managed runtime. This case is intended for FEM CPU.
"""

# %% Material and experimental inputs
from math import cos, isfinite, pi, radians, sin
from os import environ
from pathlib import Path

import fullmag as fm

temperature = float(environ["FULLMAG_COFEB_TEMPERATURE_K"])
gilbert_alpha = float(environ["FULLMAG_COFEB_GILBERT_ALPHA"])
output_zarr = Path(environ["FULLMAG_COFEB_OUTPUT_ZARR"])
if not all(isfinite(value) and value > 0.0 for value in (temperature, gilbert_alpha)):
    raise ValueError("Temperature and physical Gilbert damping must be positive")
if not output_zarr.is_absolute() or output_zarr.suffix != ".zarr":
    raise ValueError("FULLMAG_COFEB_OUTPUT_ZARR must be an absolute Zarr output path")

# %% Open magnetic film and Poisson-Robin airbox
study = fm.study("cofeb-finite-thermal-spectrum")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(
    mode="manual",
    size=(3.2e-6, 2.4e-6, 1.6e-6),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=100e-9, growth_rate=1.5, grading="geometric")
film = study.geometry(fm.Box(1.6e-6, 0.8e-6, 1.7e-9), name="cofeb")
film.Ms = 521e3
film.Aex = 15e-12
film.Ku1 = 161950.0
film.anisU = (0.0, 0.0, 1.0)
film.alpha = gilbert_alpha
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
film.mesh.thin_film(
    maximum_element_size=3.125e-9,
    minimum_element_size=0.85e-9,
    interface_maximum_element_size=3.125e-9,
    layers=2,
    order=1,
    topology="tetrahedral",
)
study.exchange()
study.demag(realization="poisson_robin")
bias_angle = radians(88.0)
study.b_ext(25e-3 * cos(bias_angle), 25e-3 * sin(bias_angle), 0.0)
study.storage(output_dir=str(output_zarr), temp_dir=str(output_zarr.parent / ".fullmag-tmp"))
study.build_domain_mesh()
study.clear_outputs()

# %% Static equilibrium, then thermal fluctuations
study.stages.add_relax(
    stage_id="finite-cofeb-equilibrium", algorithm="projected_gradient_bb",
    max_steps=20000, tolT=1e-6,
)
study.thermal_noise(temperature, seed=131)
study.solver(fix_dt=0.1e-12, integrator="heun", gamma=1.7595e11 * 4.0 * pi * 1.0e-7)
study.stages.fft_response(
    fm.FiniteKResponseAnalysis(
        response_component="mz", probe_count=512,
        thermal_sample_period_s=25e-12, thermal_warmup_s=5e-9,
    ),
)
study.stages.add_run(until=25e-9, stage_id="finite-cofeb-thermal-spectrum")
