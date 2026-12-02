"""Canonical Fullmag script generated from the model builder.

Source: scene_document.py
Entrypoint: flat_workspace
"""

import fullmag as fm

study = fm.study("contract-test")

# Engine
study.engine("fdm")
study.parallel_execution(mode='serial', max_cpu_percent=90.0, max_memory_percent=80.0, memory_reserve_bytes=1073741824, max_workers=None, threads_per_worker=1)
study.interactive(False)
study.wait_for_solve(False)

# Geometry & Material
body = study.geometry(fm.Box(2e-07, 2e-08, 6e-09, name="body_geom"), name="body", object_id="body", geometry_name="body_geom")
body.Ms = 800000.0
body.Aex = 1.3e-11
body.alpha = 0.1
body.m = fm.PresetTexture(preset_version=2, preset_kind="uniform", params={"direction": [1, 0, 0]}, mapping=fm.TextureMapping(space="object", projection="object_local", clamp_mode="none"), transform=fm.TextureTransform3D(translation=(0, 0, 0), rotation_quat=(0, 0, 0, 1), scale=(1, 1, 1), pivot=(0, 0, 0)), ui_label="Uniform", preview_proxy=None)

# Solver
study.solver()
study.interactive(False)
study.wait_for_solve(False)
fm.runtime_metadata('material_assets', {"assignments": {"body": "mat:body"}, "materials": [{"id": "mat:body", "name": "body material", "properties": {"Aex": 1.3e-11, "Dbulk": None, "Dind": None, "Ms": 800000, "alpha": 0.1}, "references": []}], "object_ids": {"body": "body"}, "version": "fullmag.material-assets.v1"})
