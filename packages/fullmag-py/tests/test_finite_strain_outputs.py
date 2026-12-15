"""The typed output API must reach the finite-strain archive without a name bypass."""
import pytest

import fullmag as fm
from fullmag.model.outputs import SaveField, Snapshot
from fullmag.model.study import FieldAutosave, StageAutosave


FIELDS = ("gl_strain", "pk1_stress", "pk2_stress")


@pytest.mark.parametrize("quantity", FIELDS)
def test_finite_strain_output_preserves_canonical_name(quantity):
    assert SaveField(quantity, every=1e-12).to_ir()["name"] == quantity
    assert Snapshot(quantity, "3D", every=1e-12).to_ir()["field"] == quantity
    with pytest.raises(ValueError, match="full tensor"):
        Snapshot(quantity, "x", every=1e-12)
    with pytest.raises(ValueError, match="full tensor"):
        Snapshot(quantity, "3D", every=1e-12, layer="top")


def test_elastic_only_stage_accepts_finite_strain_archive_fields():
    fm.reset()
    try:
        study = fm.study("finite_strain_archive")
        study.engine("fdm")
        study.device("cpu", precision="double")
        study.cell(1e-9, 1e-9, 1e-9)
        cube = study.solid(fm.Box(4e-9, 4e-9, 4e-9), name="cube")
        cube.elasticity = fm.Elasticity.isotropic(
            rho=2500, E=1e10, nu=0.25, kinematics="green_lagrange"
        )
        cube.mechanical_bc.clamped(faces=("z-",))
        for quantity in FIELDS:
            study.save(quantity, every=1e-13)
        stage = study.stages.add_run(1e-12, mechanics="elastodynamics", kinematics="green_lagrange")
        stage.autosave(StageAutosave(fields=tuple(FieldAutosave(quantity=q, every=1e-13) for q in FIELDS)))
        ir = study.to_ir(stage_index=0, include_geometry_assets=False)
        names = {entry.get("name") for entry in ir["study"]["sampling"]["outputs"]}
        assert set(FIELDS) <= names
    finally:
        fm.reset()
