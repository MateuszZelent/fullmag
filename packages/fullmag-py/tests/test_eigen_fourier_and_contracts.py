"""TDD tests for O-8 Fourier projection API and C-4/C-5/C-7 Python contracts."""

from __future__ import annotations

import math

import pytest

import fullmag as fm
from fullmag.model.outputs import FourierProjection, SaveSpectrum
from fullmag.model.spin_torque import (
    PrescribedSpinOrbitTorque,
    RegionRef,
    SignedScalarDrive,
    SlonczewskiSTT,
    ZhangLiSTT,
)
from fullmag.runtime.script_builder.domains.outputs_monitors import (
    _render_output_statements,
)


def _base_cofeb_problem(
    *,
    study: fm.Eigenmodes,
    spin_torque=None,
    spin_torques=(),
    spin_torque_activation=None,
):
    material = fm.Material(
        name="CoFeB",
        Ms=521_000.0,
        A=15.0e-12,
        alpha=0.01,
        Ku1=161_950.0,
        anisU=(0.0, 0.0, 1.0),
    )
    magnet = fm.Ferromagnet(
        name="cofeb",
        geometry=fm.Box(1600e-9, 800e-9, 1.7e-9, name="cofeb_box"),
        material=material,
        m0=(1.0, 0.0, 0.0),
    )
    kwargs = {
        "name": "cofeb_eigen",
        "magnets": [magnet],
        "energy": [fm.Exchange(), fm.Demag(realization="poisson_robin")],
        "study": study,
    }
    if spin_torque is not None:
        kwargs["spin_torque"] = spin_torque
    if spin_torques:
        kwargs["spin_torques"] = spin_torques
    if spin_torque_activation is not None:
        kwargs["spin_torque_activation"] = spin_torque_activation
    return fm.Problem(**kwargs)


# ---------------------------------------------------------------------------
# O-8: FEM-volume-weighted Fourier projection I(k, f)
# ---------------------------------------------------------------------------


def test_fourier_projection_line_and_explicit_ir_roundtrip() -> None:
    line = fm.FourierProjection.line(
        direction=(1.0, 0.0, 0.0),
        k_min=-40.0e6,
        k_max=40.0e6,
        count=161,
    )
    assert line.to_ir() == {
        "k_grid": {
            "kind": "line",
            "direction": [1.0, 0.0, 0.0],
            "k_min_rad_per_m": -40.0e6,
            "k_max_rad_per_m": 40.0e6,
            "count": 161,
        },
        "components": ["x", "y", "z"],
        "weighting": "fem_volume",
        "include_complex_amplitudes": False,
    }
    assert FourierProjection.from_ir(line.to_ir()) == line

    explicit = fm.FourierProjection.explicit(
        k_vectors=[(0.0, 0.0, 0.0), (10.0e6, 0.0, 0.0), (-10.0e6, 0.0, 0.0)],
        components=("y", "z"),
        include_complex_amplitudes=True,
    )
    assert explicit.to_ir() == {
        "k_grid": {
            "kind": "explicit",
            "k_vectors_rad_per_m": [
                [0.0, 0.0, 0.0],
                [10.0e6, 0.0, 0.0],
                [-10.0e6, 0.0, 0.0],
            ],
        },
        "components": ["y", "z"],
        "weighting": "fem_volume",
        "include_complex_amplitudes": True,
    }
    assert FourierProjection.from_ir(explicit.to_ir()) == explicit


def test_fourier_projection_plane_v2_fields_and_script_export_roundtrip() -> None:
    plane = fm.FourierProjection.plane(
        e1=(1.0, 0.0, 0.0),
        e2=(0.0, 1.0, 0.0),
        k1_min=-20.0e6,
        k1_max=20.0e6,
        n1=11,
        k2_min=-10.0e6,
        k2_max=10.0e6,
        n2=5,
        origin=(1.0e6, 0.0, 0.0),
        components=("z",),
        include_complex_amplitudes=True,
        observable="delta_m",
        normalization="v2_volume_weighted_mean",
        window="hann",
        region_id="cofeb_film",
        phase_origin_m=(0.0, 0.0, 0.0),
    )
    ir = plane.to_ir()
    assert ir["k_grid"] == {
        "kind": "plane",
        "origin_rad_per_m": [1.0e6, 0.0, 0.0],
        "e1": [1.0, 0.0, 0.0],
        "e2": [0.0, 1.0, 0.0],
        "k1_min_rad_per_m": -20.0e6,
        "k1_max_rad_per_m": 20.0e6,
        "n1": 11,
        "k2_min_rad_per_m": -10.0e6,
        "k2_max_rad_per_m": 10.0e6,
        "n2": 5,
    }
    assert ir["observable"] == "delta_m"
    assert ir["normalization"] == "v2_volume_weighted_mean"
    assert ir["window"] == "hann"
    assert ir["region_id"] == "cofeb_film"
    assert ir["phase_origin_m"] == [0.0, 0.0, 0.0]
    assert FourierProjection.from_ir(ir) == plane

    # Single-point explicit projection & script export
    single = fm.FourierProjection.explicit(
        [(9.5e6, 0.0, 0.0)],
        components=("z",),
        normalization="v2_volume_weighted_mean",
    )
    assert FourierProjection.from_ir(single.to_ir()) == single
    rendered = _render_output_statements(
        [SaveSpectrum(fourier_projection=plane)], {}, surface="study"
    )
    joined = "\n".join(rendered)
    assert "fm.FourierProjection.plane(" in joined
    assert "normalization=" in joined and "v2_volume_weighted_mean" in joined
    assert "window=" in joined and "hann" in joined
    assert "region_id=" in joined and "cofeb_film" in joined


def test_fourier_projection_plane_and_v2_reject_invalid_inputs() -> None:
    with pytest.raises(ValueError, match="linearly independent"):
        FourierProjection.plane(
            e1=(1.0, 0.0, 0.0),
            e2=(3.0, 0.0, 0.0),
            k1_min=-1e6,
            k1_max=1e6,
            n1=3,
            k2_min=-1e6,
            k2_max=1e6,
            n2=3,
        )
    with pytest.raises(ValueError, match="observable"):
        FourierProjection.explicit([(0.0, 0.0, 0.0)], observable="bad")
    with pytest.raises(ValueError, match="normalization"):
        FourierProjection.explicit([(0.0, 0.0, 0.0)], normalization="bad")
    with pytest.raises(ValueError, match="window"):
        FourierProjection.explicit([(0.0, 0.0, 0.0)], window="hamming")
    with pytest.raises(ValueError, match="region_id"):
        FourierProjection.explicit([(0.0, 0.0, 0.0)], region_id="   ")
    with pytest.raises(ValueError, match="phase_origin_m"):
        FourierProjection.explicit([(0.0, 0.0, 0.0)], phase_origin_m=(math.inf, 0.0, 0.0))


def test_fourier_projection_rejects_invalid_inputs() -> None:
    with pytest.raises(ValueError, match="direction"):
        FourierProjection.line(direction=(0.0, 0.0, 0.0), k_min=-1e6, k_max=1e6, count=5)
    with pytest.raises(ValueError, match="count"):
        FourierProjection.line(direction=(1.0, 0.0, 0.0), k_min=-1e6, k_max=1e6, count=0)
    with pytest.raises(ValueError, match="k_min"):
        FourierProjection.line(direction=(1.0, 0.0, 0.0), k_min=2e6, k_max=1e6, count=5)
    with pytest.raises(ValueError, match="k_min"):
        FourierProjection.line(direction=(1.0, 0.0, 0.0), k_min=1e6, k_max=1e6, count=5)
    with pytest.raises(ValueError, match="k_vectors"):
        FourierProjection.explicit(k_vectors=[])
    with pytest.raises(ValueError, match="finite"):
        FourierProjection.explicit(k_vectors=[(math.nan, 0.0, 0.0)])
    with pytest.raises(ValueError, match="components"):
        FourierProjection.line(
            direction=(1.0, 0.0, 0.0), k_min=-1e6, k_max=1e6, count=5, components=()
        )
    with pytest.raises(ValueError, match="components"):
        FourierProjection.line(
            direction=(1.0, 0.0, 0.0),
            k_min=-1e6,
            k_max=1e6,
            count=5,
            components=("x", "x"),
        )
    with pytest.raises(ValueError, match="weighting"):
        FourierProjection.line(
            direction=(1.0, 0.0, 0.0),
            k_min=-1e6,
            k_max=1e6,
            count=5,
            weighting="unweighted",
        )
    with pytest.raises(ValueError, match="include_complex_amplitudes"):
        FourierProjection.line(
            direction=(1.0, 0.0, 0.0),
            k_min=-1e6,
            k_max=1e6,
            count=5,
            include_complex_amplitudes="yes",  # type: ignore[arg-type]
        )


def test_save_spectrum_backward_compatible_and_supports_fourier_projection() -> None:
    plain = SaveSpectrum()
    assert plain.to_ir() == {
        "kind": "eigen_spectrum",
        "quantity": "eigenfrequency",
        "scope": "per_sample",
    }
    assert "fourier_projection" not in plain.to_ir()

    proj = FourierProjection.line(
        direction=(1.0, 0.0, 0.0),
        k_min=-30.0e6,
        k_max=30.0e6,
        count=121,
    )
    with_proj = SaveSpectrum(fourier_projection=proj)
    assert with_proj.to_ir() == {
        "kind": "eigen_spectrum",
        "quantity": "eigenfrequency",
        "scope": "per_sample",
        "fourier_projection": proj.to_ir(),
    }
    # Dict coercion also works
    assert SaveSpectrum(fourier_projection=proj.to_ir()) == with_proj


def test_study_save_spectrum_with_fourier_projection_avoids_saving_3d_modes() -> None:
    fm.reset()
    try:
        proj = fm.FourierProjection.line(
            direction=(1.0, 0.0, 0.0),
            k_min=-25.0e6,
            k_max=25.0e6,
            count=101,
        )
        study = fm.study("cofeb_fourier")
        study.save("spectrum", fourier_projection=proj)

        with pytest.raises(ValueError, match="fourier_projection applies only to spectrum"):
            study.save("mode", indices=[0], fourier_projection=proj)

        outputs = [output.to_ir() for output in fm.world._state._outputs]
        assert len(outputs) == 1
        assert outputs[0]["kind"] == "eigen_spectrum"
        assert outputs[0]["fourier_projection"] == proj.to_ir()
        assert all(out["kind"] != "eigen_mode" for out in outputs)

        # Script builder renders FourierProjection cleanly
        rendered = _render_output_statements(
            [SaveSpectrum(fourier_projection=proj)], {}, surface="study"
        )
        assert len(rendered) == 1
        assert 'study.save("spectrum", fourier_projection=' in rendered[0]
        assert "FourierProjection.line(" in rendered[0]
    finally:
        fm.reset()


# ---------------------------------------------------------------------------
# C-4: frequency_min == 0.0 allowed on frequency_window
# ---------------------------------------------------------------------------


def test_eigenmodes_allows_zero_frequency_min_on_frequency_window() -> None:
    study = fm.Eigenmodes(
        outputs=[fm.SaveSpectrum()],
        count=16,
        target="frequency_window",
        frequency_min=0.0,
        frequency_max=10.0e9,
        include_demag=True,
        spin_wave_bc="free",
        magnetostatic_bc="open_airbox_k0",
        k_vector=(0.0, 0.0, 0.0),
    )
    assert study.to_ir()["target"] == {
        "kind": "frequency_window",
        "frequency_min_hz": 0.0,
        "frequency_max_hz": 10.0e9,
    }

    with pytest.raises(ValueError, match="frequency_min"):
        fm.Eigenmodes(
            outputs=[fm.SaveSpectrum()],
            target="frequency_window",
            frequency_min=-1.0,
            frequency_max=10.0e9,
        )
    with pytest.raises(ValueError, match="frequency_max"):
        fm.Eigenmodes(
            outputs=[fm.SaveSpectrum()],
            target="frequency_window",
            frequency_min=0.0,
            frequency_max=0.0,
        )


# ---------------------------------------------------------------------------
# C-5: Fail-closed finite-layer k routing & FloquetAirbox consistency
# ---------------------------------------------------------------------------


@pytest.mark.parametrize(
    "spin_wave_bc",
    [
        "free",
        "pinned",
        {"kind": "surface_anisotropy", "ks": 1.0e-4},
    ],
)
def test_c5_finite_spin_wave_bc_rejects_nonzero_k_and_kpath(spin_wave_bc) -> None:
    with pytest.raises(ValueError, match="FloquetBC|k_vector"):
        fm.Eigenmodes(
            outputs=[fm.SaveSpectrum()],
            spin_wave_bc=spin_wave_bc,
            magnetostatic_bc="open",
            k_vector=(10.0e6, 0.0, 0.0),
        )

    kpath = fm.KPath(
        points=[
            fm.KPoint("Gamma", (0.0, 0.0, 0.0)),
            fm.KPoint("X", (10.0e6, 0.0, 0.0)),
        ],
        samples_per_segment=[4],
    )
    with pytest.raises(ValueError, match="FloquetBC|KPath"):
        fm.Eigenmodes(
            outputs=[fm.SaveSpectrum()],
            spin_wave_bc=spin_wave_bc,
            magnetostatic_bc="open",
            k_sampling=kpath,
        )


def test_c5_floquet_airbox_requires_floquet_bc_and_demag() -> None:
    with pytest.raises(ValueError, match="floquet_airbox"):
        fm.Eigenmodes(
            outputs=[fm.SaveSpectrum()],
            include_demag=True,
            spin_wave_bc="free",
            magnetostatic_bc="floquet_airbox",
            k_vector=(0.0, 0.0, 0.0),
        )

    with pytest.raises(ValueError, match="floquet_airbox"):
        fm.Eigenmodes(
            outputs=[fm.SaveSpectrum()],
            include_demag=False,
            spin_wave_bc=fm.FloquetBC(["x_faces"]),
            magnetostatic_bc="floquet_airbox",
            k_vector=(10.0e6, 0.0, 0.0),
        )

    # Valid FloquetAirbox + FloquetBC + demag passes
    valid = fm.Eigenmodes(
        outputs=[fm.SaveSpectrum()],
        include_demag=True,
        spin_wave_bc=fm.FloquetBC(["x_faces", "y_faces"]),
        magnetostatic_bc="floquet_airbox",
        k_vector=(10.0e6, 0.0, 0.0),
    )
    assert valid.to_ir()["magnetostatic_bc"] == "floquet_airbox"


# ---------------------------------------------------------------------------
# C-7: Fail-closed active non-zero STT / SOT on Eigenmodes
# ---------------------------------------------------------------------------


def test_c7_eigenmodes_rejects_active_nonzero_stt_and_sot_but_allows_zero_or_disabled() -> None:
    eigen_study = fm.Eigenmodes(
        outputs=[fm.SaveSpectrum()],
        count=8,
        include_demag=True,
        spin_wave_bc="free",
        magnetostatic_bc="open_airbox_k0",
        k_vector=(0.0, 0.0, 0.0),
    )

    # Active non-zero Zhang-Li STT -> rejected
    with pytest.raises(ValueError, match="STT|SOT|spin"):
        _base_cofeb_problem(
            study=eigen_study,
            spin_torque=ZhangLiSTT(
                current_density=(1.0e11, 0.0, 0.0),
                degree=0.5,
                beta=0.05,
            ),
        )

    # Active non-zero Slonczewski STT -> rejected
    with pytest.raises(ValueError, match="STT|SOT|spin"):
        _base_cofeb_problem(
            study=eigen_study,
            spin_torque=SlonczewskiSTT(
                current_density=(0.0, 0.0, 1.0e11),
                spin_polarization=(0.0, 0.0, 1.0),
                degree=0.4,
            ),
        )

    # Active non-zero SOT -> rejected
    sot_nonzero = PrescribedSpinOrbitTorque(
        name="sot_active",
        target=RegionRef(object_id="cofeb"),
        drive=SignedScalarDrive(1.0e11, sigma=(0.0, 1.0, 0.0)),
        xi_dl=0.1,
        xi_fl=0.02,
        free_layer_thickness_m=1.7e-9,
    )
    with pytest.raises(ValueError, match="STT|SOT|spin"):
        _base_cofeb_problem(study=eigen_study, spin_torques=[sot_nonzero])

    # Zero-current Zhang-Li STT (J == 0) -> allowed
    problem_zero_zl = _base_cofeb_problem(
        study=eigen_study,
        spin_torque=ZhangLiSTT(
            current_density=(0.0, 0.0, 0.0),
            degree=0.5,
            beta=0.05,
        ),
    )
    assert problem_zero_zl.study == eigen_study

    # Zero-current SOT (J == 0) -> allowed
    sot_zero = PrescribedSpinOrbitTorque(
        name="sot_zero",
        target=RegionRef(object_id="cofeb"),
        drive=SignedScalarDrive(0.0, sigma=(0.0, 1.0, 0.0)),
        xi_dl=0.1,
        xi_fl=0.02,
        free_layer_thickness_m=1.7e-9,
    )
    problem_zero_sot = _base_cofeb_problem(study=eigen_study, spin_torques=[sot_zero])
    assert problem_zero_sot.study == eigen_study

    # Explicitly disabled non-zero SOT -> allowed
    problem_disabled_sot = _base_cofeb_problem(
        study=eigen_study,
        spin_torques=[sot_nonzero],
        spin_torque_activation={"sot_active": False},
    )
    assert problem_disabled_sot.study == eigen_study


def test_c2_damping_policy_include_unblocked_on_k0_airbox_studies() -> None:
    open_damped = fm.Eigenmodes(
        outputs=[fm.SaveSpectrum()],
        count=8,
        include_demag=True,
        spin_wave_bc="free",
        magnetostatic_bc="open_airbox_k0",
        k_vector=(0.0, 0.0, 0.0),
        damping_policy="include",
    )
    assert open_damped.to_ir()["damping_policy"] == "include"

    periodic_damped = fm.Eigenmodes(
        outputs=[fm.SaveSpectrum()],
        count=8,
        include_demag=True,
        spin_wave_bc="periodic",
        magnetostatic_bc="periodic_airbox_k0",
        k_vector=(0.0, 0.0, 0.0),
        damping_policy="include",
    )
    assert periodic_damped.to_ir()["damping_policy"] == "include"


def test_c2_open_airbox_k0_accepts_surface_anisotropy_bc() -> None:
    study = fm.Eigenmodes(
        outputs=[fm.SaveSpectrum()],
        count=8,
        include_demag=True,
        spin_wave_bc="surface_anisotropy",
        magnetostatic_bc="open_airbox_k0",
        k_vector=(0.0, 0.0, 0.0),
    )
    ir = study.to_ir()
    assert ir["magnetostatic_bc"] == "open_airbox_k0"
    assert ir["spin_wave_bc"] == "surface_anisotropy"

    # Pinned BC remains rejected on open_airbox_k0
    with pytest.raises(ValueError, match="open_airbox_k0"):
        fm.Eigenmodes(
            outputs=[fm.SaveSpectrum()],
            count=8,
            include_demag=True,
            spin_wave_bc="pinned",
            magnetostatic_bc="open_airbox_k0",
            k_vector=(0.0, 0.0, 0.0),
        )


def test_r3_air_box_policy_robin_beta_mode_and_study_demag_wiring() -> None:
    policy = fm.AirBoxPolicy(robin_beta_mode="local_dipole")
    assert policy.to_ir() == {"robin_beta_mode": "local_dipole"}
    assert fm.AirBoxPolicy.from_ir(policy.to_ir()) == policy

    user_policy = fm.AirBoxPolicy(robin_beta_mode="user", robin_beta_factor=1.75)
    assert user_policy.to_ir() == {"robin_beta_mode": "user", "robin_beta_factor": 1.75}
    assert fm.AirBoxPolicy.from_ir(user_policy.to_ir()) == user_policy

    with pytest.raises(ValueError, match="robin_beta_mode"):
        fm.AirBoxPolicy(robin_beta_mode="invalid_mode")
    with pytest.raises(ValueError, match="robin_beta_factor"):
        fm.AirBoxPolicy(robin_beta_factor=0.0)

    fm.reset()
    try:
        study = fm.study("r3_local_dipole_demag")
        study.engine("fem")
        study.device("cpu", precision="double")
        film = study.geometry(fm.Box(size=(80e-9, 40e-9, 2e-9), name="film"), name="film")
        film.Ms = 521e3
        film.Aex = 15e-12
        film.alpha = 0.01
        film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
        study.demag(realization="poisson_robin", robin_beta_mode="local_dipole")
        study.save("spectrum")
        study.stages.add_eigenmodes(
            count=4,
            include_demag=True,
            bc="free",
            magnetostatic_bc="open_airbox_k0",
            k_vector=(0.0, 0.0, 0.0),
        )
        prob = study.to_problem()
        ir = prob.to_ir(include_geometry_assets=False)
        assert ir["air_box_policy"] == {"robin_beta_mode": "local_dipole"}

        # Script-builder roundtrip preserves robin_beta_mode
        from fullmag.runtime.script_builder.domains.runtime_solver import _render_demag

        rendered = "\n".join(_render_demag(prob, overrides={}, surface="study"))
        assert 'robin_beta_mode="local_dipole"' in rendered

        # Non-Robin realization rejects robin_beta_mode
        with pytest.raises(ValueError, match="robin_beta_mode|Robin"):
            study.demag(model="airbox", variant="dirichlet", robin_beta_mode="local_dipole")
    finally:
        fm.reset()
