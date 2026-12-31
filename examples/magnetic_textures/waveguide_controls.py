"""Causal W0-W5 spin-wave waveguide scattering and skyrmion backaction suite.

Selects one protocol case via ``FULLMAG_WAVEGUIDE_CASE`` (default ``W4``):
- ``W0``: empty waveguide without RF wave (numerical baseline)
- ``W1``: empty waveguide with RF wave (incident packet, group delay, damping)
- ``W2``: skyrmion without RF wave (intrinsic relaxation/edge drift baseline)
- ``W3``: pinned skyrmion with RF wave (stationary-core scattering benchmark)
- ``W4``: free skyrmion with RF wave (wave-driven motion & sideband backaction)
- ``W5``: reversed downstream RF excitation on free skyrmion (reciprocity/directionality)
"""

from __future__ import annotations

import os

import fullmag as fm
from fullmag.model.texture_monitor import TextureMonitorConfig, TextureSupportSpec


VALID_CASES = ("W0", "W1", "W2", "W3", "W4", "W5")
CASE = os.environ.get("FULLMAG_WAVEGUIDE_CASE", "W4").strip().upper()
if CASE not in VALID_CASES:
    raise ValueError(f"FULLMAG_WAVEGUIDE_CASE must be one of {VALID_CASES}, got {CASE!r}")

INCLUDE_TRAP_IN_EMPTY = os.environ.get("FULLMAG_WAVEGUIDE_PINNING_TRAP", "0").strip() == "1"
DRIVE_FREQ_HZ = float(os.environ.get("FULLMAG_WAVEGUIDE_FREQ_HZ", "18.0e9"))
DRIVE_AMP_T = float(os.environ.get("FULLMAG_WAVEGUIDE_AMP_T", "1.5e-3"))
PROPAGATE_UNTIL_S = float(os.environ.get("FULLMAG_WAVEGUIDE_UNTIL_S", "2.5e-9"))
PROBE_SAMPLE_DT_S = float(os.environ.get("FULLMAG_WAVEGUIDE_SAMPLE_S", "10.0e-12"))

LENGTH_M = 1.6e-6
WIDTH_M = 160.0e-9
THICKNESS_M = 2.0e-9
ABSORBER_M = 240.0e-9
CELL_M = (4.0e-9, 4.0e-9, 2.0e-9)

HAS_SKYRMION = CASE in ("W2", "W3", "W4", "W5")
HAS_WAVE = CASE in ("W1", "W3", "W4", "W5")
HAS_PINNING_TRAP = (CASE == "W3") or (CASE in ("W0", "W1") and INCLUDE_TRAP_IN_EMPTY)
SOURCE_SIGN = -1.0 if CASE != "W5" else 1.0  # -x upstream for W1/W3/W4, +x downstream for W5

study = fm.study(f"magnetic_textures_waveguide_{CASE.lower()}")
study.engine("fdm")
study.device(os.environ.get("FULLMAG_DEVICE", "auto"), precision="double")
study.mode("strict")
study.universe(
    mode="manual",
    size=(LENGTH_M, WIDTH_M, THICKNESS_M),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(*CELL_M)
study.demag()
study.b_ext(0.0, 0.0, 0.05)

guide = study.geometry(
    fm.Box(size=(LENGTH_M, WIDTH_M, THICKNESS_M), name="waveguide_shape"),
    name="waveguide",
    object_id="waveguide",
)
guide.Ms = 580.0e3
guide.Aex = 15.0e-12
guide.alpha = 0.01
guide.Ku1 = 0.78e6
guide.anisU = (0.0, 0.0, 1.0)
guide.Dind = 2.8e-3

if HAS_SKYRMION:
    guide.m = fm.texture.neel_skyrmion(
        radius=22.0e-9,
        wall_width=6.0e-9,
        chirality=1,
        core_polarity=-1,
    ).with_mapping(space="world", projection="object_local")
else:
    guide.m = fm.texture.uniform(0.0, 0.0, 1.0)

# Three-step absorbing damping ramps at both longitudinal ends
for side_label, end_sign in (("left", -1.0), ("right", 1.0)):
    for band_idx, (band_width, band_alpha) in enumerate(
        ((ABSORBER_M, 0.08), (2.0 * ABSORBER_M / 3.0, 0.25), (ABSORBER_M / 3.0, 0.80)),
        start=1,
    ):
        band_center_x = end_sign * (0.5 * LENGTH_M - 0.5 * band_width)
        absorber = guide.add_region(
            f"{side_label}_absorber_{band_idx}",
            fm.Box(
                size=(band_width, WIDTH_M, THICKNESS_M),
                name=f"{side_label}_abs_box_{band_idx}",
            ).translate((band_center_x, 0.0, 0.0)),
            region_id=f"{side_label}-absorber-{band_idx}",
            priority=band_idx,
        )
        absorber.material.alpha = band_alpha

if HAS_PINNING_TRAP:
    trap = guide.add_region(
        "core_pinning_trap",
        fm.Cylinder(radius=16.0e-9, height=THICKNESS_M, name="trap_cyl"),
        region_id="core-pinning-trap",
        priority=20,
    )
    trap.material.Ku1 = 0.62e6
    trap.material.anisU = (0.0, 0.0, 1.0)

source_x_m = SOURCE_SIGN * 420.0e-9
antenna_strip = guide.add_region(
    "rf_antenna_strip",
    fm.Box(size=(32.0e-9, WIDTH_M, THICKNESS_M), name="antenna_strip_box").translate(
        (source_x_m, 0.0, 0.0)
    ),
    region_id="rf-antenna-strip",
    priority=30,
)

if HAS_WAVE:
    study.field_drives.add(
        fm.RegionalFieldDrive(
            id="waveguide_rf_excitation",
            name=f"Waveguide RF excitation ({CASE})",
            target=fm.FieldTarget.region(antenna_strip.owner_object, antenna_strip.region_id),
            amplitude_B_T=DRIVE_AMP_T,
            direction=(1.0, 0.0, 0.0),
            spatial_profile=fm.UniformFieldProfile(),
            waveform=fm.Sinusoidal(frequency_hz=DRIVE_FREQ_HZ, phase_rad=0.0),
            time_origin="stage_local",
            activation=fm.DriveActivation.stage_ids(["propagate"]),
        )
    )

study.solver(
    integrator="rk4",
    fix_dt=1.0e-13,
    gamma=221_100.0,
)
study.runtime_metadata(
    "magnetic_textures_waveguide_protocol",
    {
        "protocol_case": CASE,
        "has_skyrmion": HAS_SKYRMION,
        "has_wave": HAS_WAVE,
        "has_pinning_trap": HAS_PINNING_TRAP,
        "drive_frequency_hz": DRIVE_FREQ_HZ if HAS_WAVE else 0.0,
        "drive_direction": int(-SOURCE_SIGN),
        "source_x_m": source_x_m,
        "upstream_probes_s_m": [-260.0e-9, -220.0e-9, -180.0e-9],
        "downstream_probes_s_m": [180.0e-9, 220.0e-9, 260.0e-9],
        "excluded_absorber_ranges_m": [
            [-0.5 * LENGTH_M, -0.5 * LENGTH_M + ABSORBER_M],
            [0.5 * LENGTH_M - ABSORBER_M, 0.5 * LENGTH_M],
        ],
    },
)

# The monitor writes live tracks; saved magnetization remains available for replay.
study.monitors.add_textures(
    monitor_id="waveguide_controls-textures",
    name="waveguide_controls_textures",
    stage_id="propagate",
    support=TextureSupportSpec(plane="xy", slice_mode="midplane", object_id="waveguide"),
    every_s=PROBE_SAMPLE_DT_S,
    storage="tracks",
    config=TextureMonitorConfig(texture_family="auto", max_cores=8),
    analysis_device="cpu",
)

study.stages.add_relax(
    stage_id="relax",
    algorithm="llg_overdamped",
    dt=1.0e-13,
    tolT=1.0e-5,
    max_steps=50_000,
)

saved_fields = (
    (
        fm.FieldAutosave("m", every=PROBE_SAMPLE_DT_S),
        fm.FieldAutosave("H_drive", every=PROBE_SAMPLE_DT_S),
    )
    if HAS_WAVE
    else (fm.FieldAutosave("m", every=PROBE_SAMPLE_DT_S),)
)
study.stages.add_run(PROPAGATE_UNTIL_S, stage_id="propagate").autosave(
    fm.StageAutosave(
        target="main",
        format="zarr",
        layout="continuous",
        table=fm.TableAutosave(
            t_sampl=PROBE_SAMPLE_DT_S,
            quantities=("t", "mx", "my", "mz", "e_total"),
        ),
        fields=saved_fields,
    )
)
