"""Guards for the full-length Song protocol and independent defect controls."""

import itertools
from pathlib import Path

import fullmag as fm
import pytest


@pytest.fixture(scope="module")
def protocol():
    with pytest.MonkeyPatch.context() as mp:
        mp.syspath_prepend(str(Path(__file__).resolve().parents[3] / "examples"))
        import prepare_fege_2nm
        yield prepare_fege_2nm


def test_fixed_centres_and_periodic_exclusion(protocol):
    centres = protocol.centres(2024)
    assert centres == protocol.centres(2024)
    assert len(centres) == 1000
    assert centres != protocol.centres(2025)
    for (x, y, z), (a, b, c) in itertools.combinations(centres, 2):
        dx = min(abs(x - a), 500 - abs(x - a))
        assert 4 * (dx**2 + (y - b)**2 + (z - c)**2) >= 15**2
    small = protocol.indices(centres, 0)
    large = protocol.indices(centres, 2)
    assert set(small) < set(large)
    assert (len(small), len(large)) == (1000, 19000)
    assert len(set(large)) == len(large)
    assert min(large) >= 0 and max(large) < 1875000
    seam = protocol.indices([(0, 20, 20)], 1)
    assert 500*(50*20+20)+499 in seam
    with pytest.raises(ValueError):
        protocol.indices([(0, 0, 0)], 2)


def test_full_size_inputs_and_spin_velocity(protocol, tmp_path):
    for j in (9.5, 38., 57.):
        f = protocol.prepare(tmp_path, current_ga=j, seed=2024, shell=1, k=20000, shift=2)
        with pytest.raises(FileExistsError):
            protocol.prepare(tmp_path, current_ga=j, seed=2024, shell=1, k=20000, shift=2)
        loaded = fm.load_problem_from_script(f, lightweight_assets=True)
        relax, pulse, free = [s for s in loaded.stages if s.action is None]
        assert pulse.default_until_seconds == 5e-9
        assert free.default_until_seconds == pytest.approx((120 if j == 57 else 145)*1e-9, abs=1e-18)
        for stage in (relax, pulse, free):
            ir = stage.problem.to_ir(include_geometry_assets=False)
            torque, = ir["spin_torque_modules"]
            assert torque["degree"] / (1 + torque["beta"]**2) == pytest.approx(.7)
            assert torque["current_density"] == [j*1e9, 0., 0.]
            assert (ir["physics_graph"]["modules"][-1]["activation"] == "active") == (stage is pulse)
            assert ir["pbc"]["axes"] == ["periodic", "open", "open"]
        ir = loaded.to_ir(requested_backend=None, execution_mode=None, execution_precision=None,
                          include_geometry_assets=True, asset_cache=loaded.problem.geometry_asset_cache)
        asset, = ir["material_field_assets"]
        assert asset["parameter"] == "ku1"
        assert len(asset["values"]) == 500 * 50 * 75
        assert asset["values"].count(-20000.) == 7000
        assert asset["values"].count(0.) == 1875000 - 7000


def test_longer_relaxation_increases_only_the_budget(protocol, tmp_path):
    kwargs = dict(current_ga=38., seed=2955, shell=2, k=20000, shift=435, end_ns=40)
    first = protocol.prepare(tmp_path, **kwargs)
    longer = protocol.prepare(tmp_path, **kwargs, relax_steps=8_000_000)
    assert longer.stem == first.stem + "_relax8000000"
    assert first.read_bytes().count(b"max_steps=2000000") == 1
    assert longer.read_bytes().count(b"max_steps=8000000") == 1
    assert longer.read_bytes().replace(longer.stem.encode(), first.stem.encode()).replace(
        b"max_steps=8000000", b"max_steps=2000000"
    ) == first.read_bytes()
    with pytest.raises(FileExistsError):
        protocol.prepare(tmp_path, **kwargs, relax_steps=2_000_000)
    for invalid in (False, 0, -2, 2.5):
        with pytest.raises(ValueError, match="relax_steps"):
            protocol.prepare(tmp_path, **kwargs, relax_steps=invalid)
