"""Self-contained material identity and source metadata in canonical scripts."""
import copy
import re
import tempfile
import unittest
from pathlib import Path

import fullmag as fm
from fullmag.runtime.scene_document import (
    build_builder_from_scene_document,
    build_scene_document_from_builder,
    builder_overrides_from_scene_document,
)
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_loaded_problem_as_script,
    render_scene_document_as_script,
)


PROPERTIES = {"Ms": 800000.0, "Aex": 1.3e-11, "alpha": 0.01, "Dind": None, "Dbulk": None}
REFERENCES = [
    {"label": "Sample", "citation": "Measured film A", "url": None},
    {"label": "Method", "url": "https://example.org/method", "citation": None},
]
SOURCE = {
    "catalog_id": "builtin:permalloy", "catalog_revision": 1,
    "name": "Permalloy Ni80Fe20", "kind": "builtin",
    "properties": copy.deepcopy(PROPERTIES), "references": copy.deepcopy(REFERENCES),
}


def material_scene(*, shared=False):
    geometries = []
    for index in range(2 if shared else 1):
        geometries.append({
            "object_id": f"body-{index}", "name": f"body {index}",
            "geometry_kind": "box", "geometry_params": {"size": [100e-9, 20e-9, 5e-9]},
            "material": copy.deepcopy(PROPERTIES),
            "magnetization": {"kind": "uniform", "value": [1, 0, 0]},
        })
    scene = build_scene_document_from_builder({
        "revision": 1, "backend": "fem", "requested_device": "cpu",
        "geometries": geometries,
    })
    scene["materials"] = [{
        "id": "mat:measured", "name": "Measured sample", "properties": copy.deepcopy(PROPERTIES),
        "references": copy.deepcopy(REFERENCES), "source": copy.deepcopy(SOURCE),
    }]
    for obj in scene["objects"]:
        obj["material_ref"] = "mat:measured"
    return scene


class TestMaterialAssetsRoundtrip(unittest.TestCase):
    def test_scene_builder_roundtrip_preserves_identity_references_source_and_sharing(self):
        scene = material_scene(shared=True)
        builder = build_builder_from_scene_document(scene)
        self.assertEqual(builder["material_assets"]["version"], "fullmag.material-assets.v1")
        self.assertEqual(builder_overrides_from_scene_document(scene)["material_assets"], builder["material_assets"])
        rebuilt = build_scene_document_from_builder(builder)
        self.assertEqual(rebuilt["materials"], scene["materials"])
        self.assertEqual([obj["material_ref"] for obj in rebuilt["objects"]], ["mat:measured"] * 2)

    def test_dormant_catalog_dmi_remains_disabled_after_script_roundtrip(self):
        scene = material_scene()
        scene["materials"][0]["properties"].update(Dind=-0.001, Dbulk=0.002)
        scene["objects"][0]["physics_stack"].extend([
            {"kind": "interfacial_dmi", "enabled": False, "params": {"dind": -0.001}},
            {"kind": "bulk_dmi", "enabled": False, "params": {"dbulk": 0.002}},
        ])
        canonical = render_scene_document_as_script(scene)
        with tempfile.TemporaryDirectory(prefix="fullmag-material-dmi-") as temporary:
            path = Path(temporary) / "dmi.py"
            path.write_text(canonical, encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            rebuilt = build_scene_document_from_builder(export_builder_draft(loaded))
        entries = {entry["kind"]: entry for entry in rebuilt["objects"][0]["physics_stack"]}
        self.assertFalse(entries["interfacial_dmi"]["enabled"])
        self.assertFalse(entries["bulk_dmi"]["enabled"])
        self.assertEqual(rebuilt["materials"][0]["properties"], scene["materials"][0]["properties"])

    def test_unassigned_material_survives_roundtrip(self):
        scene = material_scene()
        unassigned = copy.deepcopy(scene["materials"][0])
        unassigned.update(id="mat:unassigned", name="Unused sample")
        scene["materials"].append(unassigned)
        rebuilt = build_scene_document_from_builder(build_builder_from_scene_document(scene))
        self.assertEqual(rebuilt["materials"], scene["materials"])

    def test_legacy_effective_references_roundtrip_without_catalog_limits(self):
        scene = material_scene()
        material = scene["materials"][0]
        material.pop("source")
        refs = [{"label": "Historical reference " + str(index)} for index in range(65)]
        refs.append({"label": "Long label " * 70, "url": "https:///path"})
        material["references"] = refs
        material["id"] = " legacy-material "
        material["name"] = " Legacy material "
        scene["objects"][0]["material_ref"] = material["id"]
        canonical = render_scene_document_as_script(scene)
        with tempfile.TemporaryDirectory(prefix="fullmag-material-old-") as temporary:
            path = Path(temporary) / "legacy.py"
            path.write_text(canonical, encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            rebuilt = build_scene_document_from_builder(export_builder_draft(loaded))
        self.assertEqual(rebuilt["materials"][0], material)
        self.assertEqual(rebuilt["objects"][0]["material_ref"], material["id"])

    def test_effective_parameters_always_override_stale_metadata(self):
        builder = build_builder_from_scene_document(material_scene())
        builder["geometries"][0]["material"]["Ms"] = 900000.0
        rebuilt = build_scene_document_from_builder(builder)
        material = rebuilt["materials"][0]
        self.assertEqual(material["id"], "mat:measured")
        self.assertEqual(material["properties"]["Ms"], 900000.0)
        self.assertEqual(material["source"]["properties"]["Ms"], 800000.0)
        self.assertEqual(material["references"], REFERENCES)

    def test_individual_change_splits_shared_material_without_overwriting_other_object(self):
        builder = build_builder_from_scene_document(material_scene(shared=True))
        builder["geometries"][1]["material"]["Ms"] = 900000.0
        self.assertEqual(builder["geometries"][0]["material"]["Ms"], 800000.0)
        rebuilt = build_scene_document_from_builder(builder)
        materials = {mat["id"]: mat for mat in rebuilt["materials"]}
        first, second = rebuilt["objects"]
        self.assertEqual(first["material_ref"], "mat:measured")
        self.assertNotEqual(second["material_ref"], first["material_ref"])
        self.assertEqual(materials[first["material_ref"]]["properties"]["Ms"], 800000.0)
        self.assertEqual(materials[second["material_ref"]]["properties"]["Ms"], 900000.0)
        self.assertEqual(materials[second["material_ref"]]["source"], SOURCE)
        again = build_scene_document_from_builder(builder)
        self.assertEqual(again["materials"], rebuilt["materials"])

    def test_shared_material_edited_equally_keeps_identity(self):
        builder = build_builder_from_scene_document(material_scene(shared=True))
        for geom in builder["geometries"]:
            geom["material"]["alpha"] = 0.02
        rebuilt = build_scene_document_from_builder(builder)
        self.assertEqual(len(rebuilt["materials"]), 1)
        self.assertEqual(rebuilt["materials"][0]["id"], "mat:measured")
        self.assertEqual(rebuilt["materials"][0]["properties"]["alpha"], 0.02)

    def test_rename_does_not_change_material_identity(self):
        builder = build_builder_from_scene_document(material_scene())
        builder["geometries"][0]["name"] = "Renamed body"
        rebuilt = build_scene_document_from_builder(builder)
        self.assertEqual(rebuilt["objects"][0]["material_ref"], "mat:measured")
        self.assertEqual(rebuilt["materials"][0]["name"], "Measured sample")

    def test_rust_builder_without_object_id_uses_explicit_identity_map(self):
        builder = build_builder_from_scene_document(material_scene())
        self.assertEqual(builder["material_assets"]["object_ids"], {"body 0": "body-0"})
        builder["geometries"][0].pop("object_id")
        rebuilt = build_scene_document_from_builder(builder)
        self.assertEqual(rebuilt["objects"][0]["id"], "body-0")
        self.assertEqual(rebuilt["objects"][0]["material_ref"], "mat:measured")

    def test_removed_and_new_objects_do_not_infer_a_catalog_source(self):
        builder = build_builder_from_scene_document(material_scene())
        fresh = copy.deepcopy(builder["geometries"][0])
        fresh.update(object_id="body-new", name="new body")
        builder["geometries"] = [fresh]
        rebuilt = build_scene_document_from_builder(builder)
        materials = {mat["id"]: mat for mat in rebuilt["materials"]}
        self.assertIn("mat:measured", materials)
        new = materials[rebuilt["objects"][0]["material_ref"]]
        self.assertIsNone(new.get("source"))
        self.assertEqual(new.get("references", []), [])

    def test_replacement_geometry_without_object_id_does_not_inherit_material_source(self):
        scene = material_scene()
        canonical = render_scene_document_as_script(scene)
        edited, count = re.subn(
            r"(?m)^(\w+ = (?:study|fm)\.geometry)\([^\n]+\)$",
            r"\1(fm.Box(200e-9, 20e-9, 5e-9), name='body 0')",
            canonical,
            count=1,
        )
        self.assertEqual(count, 1)
        self.assertIn("fm.runtime_metadata('material_assets'", edited)
        with tempfile.TemporaryDirectory(prefix="fullmag-material-replacement-") as temporary:
            path = Path(temporary) / "replacement.py"
            path.write_text(edited, encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            builder = export_builder_draft(loaded)
            rebuilt = build_scene_document_from_builder(builder)
        self.assertEqual(builder["geometries"][0]["object_id"], "body 0")
        replacement = rebuilt["objects"][0]
        self.assertEqual(replacement["id"], "body 0")
        self.assertEqual(replacement["name"], "body 0")
        materials = {material["id"]: material for material in rebuilt["materials"]}
        self.assertNotEqual(replacement["material_ref"], "mat:measured")
        self.assertIsNone(materials[replacement["material_ref"]].get("source"))
        self.assertEqual(materials[replacement["material_ref"]].get("references", []), [])
        self.assertEqual(materials["mat:measured"], scene["materials"][0])
        self.assertNotIn("mat:measured", [obj["material_ref"] for obj in rebuilt["objects"]])

    def test_replacement_without_object_id_keeps_default_identity_without_old_source(self):
        scene = material_scene()
        scene["objects"][0]["id"] = scene["objects"][0]["name"]
        canonical = render_scene_document_as_script(scene)
        edited, count = re.subn(
            r"(?m)^(\w+ = (?:study|fm)\.geometry)\([^\n]+\)$",
            r"\1(fm.Box(200e-9, 20e-9, 5e-9), name='body 0')",
            canonical,
            count=1,
        )
        self.assertEqual(count, 1)
        with tempfile.TemporaryDirectory(prefix="fullmag-material-default-identity-") as temporary:
            path = Path(temporary) / "replacement.py"
            path.write_text(edited, encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            original_metadata = copy.deepcopy(loaded.problem.runtime_metadata["material_assets"])
            builder = export_builder_draft(loaded)
            rebuilt = build_scene_document_from_builder(builder)
            self.assertEqual(loaded.problem.runtime_metadata["material_assets"], original_metadata)
        replacement = rebuilt["objects"][0]
        self.assertEqual(builder["geometries"][0]["object_id"], "body 0")
        self.assertEqual(replacement["id"], "body 0")
        self.assertEqual(replacement["name"], "body 0")
        materials = {material["id"]: material for material in rebuilt["materials"]}
        self.assertNotEqual(replacement["material_ref"], "mat:measured")
        self.assertIsNone(materials[replacement["material_ref"]].get("source"))
        self.assertEqual(materials[replacement["material_ref"]].get("references", []), [])
        self.assertEqual(materials["mat:measured"], scene["materials"][0])
        self.assertNotIn("mat:measured", [obj["material_ref"] for obj in rebuilt["objects"]])

    def test_legacy_material_does_not_gain_source_from_name_or_equal_values(self):
        builder = build_builder_from_scene_document(material_scene())
        builder.pop("material_assets", None)
        rebuilt = build_scene_document_from_builder(builder)
        self.assertIsNone(rebuilt["materials"][0].get("source"))

    def test_malformed_metadata_is_rejected(self):
        builder = build_builder_from_scene_document(material_scene())
        malformed = [
            [],
            {"version": "unsupported", "materials": [], "assignments": {}},
            {"version": "fullmag.material-assets.v1", "materials": [], "assignments": {"body-0": "missing"}},
        ]
        duplicate = copy.deepcopy(builder["material_assets"])
        duplicate["materials"].append(copy.deepcopy(duplicate["materials"][0]))
        malformed.append(duplicate)
        invalid_source = copy.deepcopy(builder["material_assets"])
        invalid_source["materials"][0]["source"]["properties"]["Ms"] = float("inf")
        malformed.append(invalid_source)
        for metadata in malformed:
            with self.subTest(metadata=metadata):
                broken = copy.deepcopy(builder)
                broken["material_assets"] = metadata
                with self.assertRaisesRegex(ValueError, "material_assets"):
                    build_scene_document_from_builder(broken)

    def test_source_validation_matches_the_catalog_contract(self):
        mutations = [
            ("nonpositive Ms", lambda source: source["properties"].update(Ms=0)),
            ("mismatched identity", lambda source: source.update(catalog_id="custom:wrong")),
            ("invalid identity", lambda source: source.update(catalog_id="builtin:invalid id")),
            ("long identity", lambda source: source.update(catalog_id="builtin:" + "a" * 160)),
            ("long name", lambda source: source.update(name="a" * 241)),
            ("too many references", lambda source: source.update(references=[{}] * 65)),
            ("hostless URL", lambda source: source.update(references=[{"url": "https:///path"}])),
            ("URL whitespace", lambda source: source.update(references=[{"url": "https://exam ple.org"}])),
        ]
        for label, mutate in mutations:
            with self.subTest(invalid=label):
                scene = material_scene()
                mutate(scene["materials"][0]["source"])
                with self.assertRaisesRegex(ValueError, "material_assets"):
                    build_builder_from_scene_document(scene)

    def test_canonical_script_roundtrip_preserves_material_and_independent_source(self):
        scene = material_scene()
        scene["materials"][0]["properties"]["Ms"] = 900000.0
        canonical = render_scene_document_as_script(scene)
        self.assertIn("fm.runtime_metadata('material_assets'", canonical)
        with tempfile.TemporaryDirectory(prefix="fullmag-material-assets-") as temporary:
            path = Path(temporary) / "materials.py"
            path.write_text(canonical, encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            rebuilt = build_scene_document_from_builder(export_builder_draft(loaded))
            self.assertEqual(rebuilt["materials"], scene["materials"])
            self.assertEqual(rebuilt["objects"][0]["material_ref"], "mat:measured")
            rewritten = render_loaded_problem_as_script(loaded)
            self.assertIn("fm.runtime_metadata('material_assets'", rewritten)

    def test_inactive_zero_dmi_survives_without_activating_an_interaction(self):
        scene = material_scene()
        scene["materials"][0]["properties"].update(Dind=0.0, Dbulk=0.0)
        canonical = render_scene_document_as_script(scene)
        self.assertNotRegex(canonical, r"\.D(?:ind|bulk)\s*=")
        with tempfile.TemporaryDirectory(prefix="fullmag-material-zero-") as temporary:
            path = Path(temporary) / "zero.py"
            path.write_text(canonical, encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            rebuilt = build_scene_document_from_builder(export_builder_draft(loaded))
        self.assertEqual(rebuilt["materials"][0]["properties"]["Dind"], 0.0)
        self.assertEqual(rebuilt["materials"][0]["properties"]["Dbulk"], 0.0)
        kinds = {term["kind"] for term in rebuilt["objects"][0]["physics_stack"]}
        self.assertNotIn("interfacial_dmi", kinds)
        self.assertNotIn("bulk_dmi", kinds)

    def test_active_dmi_can_keep_a_null_catalog_coefficient(self):
        scene = material_scene()
        scene["objects"][0]["physics_stack"].append({
            "kind": "interfacial_dmi", "enabled": True, "params": {"dind": 0.0},
        })
        canonical = render_scene_document_as_script(scene)
        self.assertRegex(canonical, r"\.Dind\s*=\s*0")
        edited, count = re.subn(r"(\.Dind\s*=\s*)[^\n]+", r"\g<1>0.003", canonical, count=1)
        self.assertEqual(count, 1)
        with tempfile.TemporaryDirectory(prefix="fullmag-material-active-dmi-") as temporary:
            path = Path(temporary) / "active.py"
            for text, coefficient in ((canonical, None), (edited, 0.003)):
                with self.subTest(coefficient=coefficient):
                    path.write_text(text, encoding="utf-8")
                    loaded = fm.load_problem_from_script(path, lightweight_assets=True)
                    rebuilt = build_scene_document_from_builder(export_builder_draft(loaded))
                    self.assertEqual(rebuilt["materials"][0]["properties"]["Dind"], coefficient)
                    interaction = next(entry for entry in rebuilt["objects"][0]["physics_stack"]
                                       if entry["kind"] == "interfacial_dmi")
                    self.assertTrue(interaction["enabled"])

    def test_signed_active_dmi_roundtrips(self):
        for key in ("Dind", "Dbulk"):
            with self.subTest(coefficient=key):
                scene = material_scene()
                scene["materials"][0]["properties"][key] = -0.001
                canonical = render_scene_document_as_script(scene)
                with tempfile.TemporaryDirectory(prefix="fullmag-material-dmi-") as temporary:
                    path = Path(temporary) / "signed.py"
                    path.write_text(canonical, encoding="utf-8")
                    loaded = fm.load_problem_from_script(path, lightweight_assets=True)
                    rebuilt = build_scene_document_from_builder(export_builder_draft(loaded))
                self.assertEqual(rebuilt["materials"][0]["properties"][key], -0.001)
                self.assertIsNone(rebuilt["materials"][0]["source"]["properties"][key])

    def test_removed_nonzero_dmi_is_not_restored_from_metadata(self):
        scene = material_scene()
        scene["materials"][0]["properties"]["Dind"] = -0.001
        canonical = render_scene_document_as_script(scene)
        edited, count = re.subn(r"[^\n]*\.Dind\s*=\s*[^\n]+\n", "", canonical, count=1)
        self.assertEqual(count, 1)
        with tempfile.TemporaryDirectory(prefix="fullmag-material-remove-dmi-") as temporary:
            path = Path(temporary) / "removed.py"
            path.write_text(edited, encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            rebuilt = build_scene_document_from_builder(export_builder_draft(loaded))
        self.assertIsNone(rebuilt["materials"][0]["properties"]["Dind"])

    def test_manual_script_parameter_change_wins_over_material_metadata(self):
        canonical = render_scene_document_as_script(material_scene())
        edited, count = re.subn(r"(\.Ms\s*=\s*)[^\n]+", r"\g<1>975000.0", canonical, count=1)
        self.assertEqual(count, 1)
        with tempfile.TemporaryDirectory(prefix="fullmag-material-edit-") as temporary:
            path = Path(temporary) / "edited.py"
            path.write_text(edited, encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            rebuilt = build_scene_document_from_builder(export_builder_draft(loaded))
        material = rebuilt["materials"][0]
        self.assertEqual(material["properties"]["Ms"], 975000.0)
        self.assertEqual(material["source"]["properties"]["Ms"], 800000.0)
        self.assertEqual(material["references"], REFERENCES)


def test_published_version_assignment_preserves_dormant_dmi_and_exports_offline(tmp_path):
    published = copy.deepcopy(PUBLISHED)
    source = tmp_path / "catalog.py"
    source.write_text(
        "import fullmag as fm\n"
        "disc = fm.geometry(fm.Box(20e-9, 10e-9, 5e-9), name='disc')\n"
        "disc.Ku1 = 200.0\n"
        "disc.anisU = (0.0, 0.0, 1.0)\n"
        "disc.material = fm.materials.yig.kuswik\n"
        "assert disc.Dind == -0.002\n"
        "disc.Ms = 975000.0\n",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(source, lightweight_assets=True, material_catalog=[published])
    published["source"]["properties"]["Dind"] = -0.003
    assert not any(isinstance(term, fm.InterfacialDMI) for term in loaded.problem.energy)
    assert loaded.problem.magnets[0].material.Dind is None
    assert loaded.problem.magnets[0].material.Ku1 == 200.0
    assert loaded.problem.magnets[0].material.anisU == (0, 0, 1)
    first = build_scene_document_from_builder(export_builder_draft(loaded))
    material = first["materials"][0]
    assert material["name"] == "Measured YIG alias"
    assert material["source"] == PUBLISHED["source"]
    assert material["properties"]["Ms"] == 975000.0
    assert material["properties"]["Dind"] == -0.002
    assert next(term for term in first["objects"][0]["physics_stack"]
                if term["kind"] == "interfacial_dmi")["enabled"] is False

    for script in (render_scene_document_as_script(first), render_loaded_problem_as_script(loaded)):
        assert "fm.materials.yig.kuswik" not in script
        canonical = tmp_path / "offline.py"
        canonical.write_text(script, encoding="utf-8")
        replayed = fm.load_problem_from_script(canonical, lightweight_assets=True)
        replay_scene = build_scene_document_from_builder(export_builder_draft(replayed))
        assert replay_scene["materials"] == first["materials"]
        assert replay_scene["objects"][0]["physics_stack"] == first["objects"][0]["physics_stack"]


def test_material_version_keeps_dormant_dmi_beside_explicit_zero(tmp_path):
    for parameter, kind, coefficient in (
        ("Dind", "interfacial_dmi", -0.002),
        ("Dbulk", "bulk_dmi", 0.003),
    ):
        _assert_material_version_keeps_dormant_dmi(tmp_path, parameter, kind, coefficient)


def _assert_material_version_keeps_dormant_dmi(tmp_path, parameter, kind, coefficient):
    published = copy.deepcopy(PUBLISHED)
    published["source"]["properties"][parameter] = coefficient
    path = tmp_path / "mixed.py"
    path.write_text(
        "import fullmag as fm\n"
        "a = fm.geometry(fm.Box(20e-9, 10e-9, 5e-9), name='a', object_id='first')\n"
        "a.Ms = 800000\n"
        "a.Aex = 1.3e-11\n"
        f"a.{parameter} = 0\n"
        "b = fm.geometry(fm.Box(20e-9, 10e-9, 5e-9), name='b', object_id='second')\n"
        "b.material = fm.materials.yig.kuswik\n",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(path, lightweight_assets=True, material_catalog=[published])
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    first, second = scene["objects"]
    materials = {material["id"]: material for material in scene["materials"]}
    for obj, enabled in ((first, True), (second, False)):
        term = next(term for term in obj["physics_stack"] if term["kind"] == kind)
        assert term["enabled"] is enabled
    assert materials[second["material_ref"]]["properties"][parameter] == coefficient

    offline = tmp_path / "offline-mixed.py"
    canonical_source = render_loaded_problem_as_script(loaded)
    for script in (render_scene_document_as_script(scene), canonical_source):
        offline.write_text(script, encoding="utf-8")
        replayed = fm.load_problem_from_script(offline, lightweight_assets=True)
        rebuilt = build_scene_document_from_builder(export_builder_draft(replayed))
        assert rebuilt["materials"] == scene["materials"]
        assert [obj["physics_stack"] for obj in rebuilt["objects"]] == [
            obj["physics_stack"] for obj in scene["objects"]
        ]

    # Explicit authored zero remains authoritative even with dormant metadata.
    edited, count = re.subn(r"(b\.Ms\s*=[^\n]+\n)", rf"\g<1>b.{parameter} = 0\n", canonical_source)
    assert count == 1
    offline.write_text(edited, encoding="utf-8")
    edited_scene = build_scene_document_from_builder(export_builder_draft(
        fm.load_problem_from_script(offline, lightweight_assets=True)
    ))
    second = edited_scene["objects"][1]
    term = next(term for term in second["physics_stack"] if term["kind"] == kind)
    assert term["enabled"]
    edited_material = next(material for material in edited_scene["materials"] if material["id"] == second["material_ref"])
    assert edited_material["properties"][parameter] == 0
    assert edited_material["source"] == published["source"]


def test_published_version_assignment_keeps_explicit_dmi_activation(tmp_path):
    source = tmp_path / "active.py"
    source.write_text(
        "import fullmag as fm\n"
        "a = fm.geometry(fm.Box(20e-9, 10e-9, 5e-9), name='a')\n"
        "a.Dind = 0.001\n"
        "a.Dbulk = 0.001\n"
        "a.material = fm.materials.yig.kuswik\n",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(source, lightweight_assets=True, material_catalog=[PUBLISHED])
    assert next(term for term in loaded.problem.energy if isinstance(term, fm.InterfacialDMI)).D == -0.002
    assert next(term for term in loaded.problem.energy if isinstance(term, fm.BulkDMI)).D == 0
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    assert scene["materials"][0]["properties"]["Dbulk"] is None
    assert next(term for term in scene["objects"][0]["physics_stack"] if term["kind"] == "bulk_dmi")["enabled"]
    offline = tmp_path / "offline-active.py"
    offline.write_text(render_scene_document_as_script(scene), encoding="utf-8")
    replayed = fm.load_problem_from_script(offline, lightweight_assets=True)
    rebuilt = build_scene_document_from_builder(export_builder_draft(replayed))
    assert rebuilt["materials"] == scene["materials"]
    assert rebuilt["objects"][0]["physics_stack"] == scene["objects"][0]["physics_stack"]


def test_unavailable_catalog_blocks_lookup_only_and_canonical_export_replays(tmp_path):
    import pytest

    script = tmp_path / "catalog.py"
    declarations = (
        "import fullmag as fm\n"
        "disc = fm.geometry(fm.Box(20e-9, 10e-9, 5e-9), name='disc')\n"
    )
    script.write_text(declarations + "disc.Ms = 140000\n" + "disc.Aex = 3.5e-12\n", encoding="utf-8")
    assert fm.load_problem_from_script(
        script, lightweight_assets=True, material_catalog_unavailable=True,
    ).problem.magnets[0].material.Ms == 140000

    script.write_text(declarations + "disc.material = fm.materials.yig.kuswik\n", encoding="utf-8")
    with pytest.raises(LookupError, match=r"catalog is unavailable.*yig\.kuswik"):
        fm.load_problem_from_script(
            script, lightweight_assets=True, material_catalog_unavailable=True,
        )
    loaded = fm.load_problem_from_script(script, lightweight_assets=True, material_catalog=[PUBLISHED])
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    script.write_text(render_scene_document_as_script(scene), encoding="utf-8")
    offline = fm.load_problem_from_script(
        script, lightweight_assets=True, material_catalog_unavailable=True,
    )
    rebuilt = build_scene_document_from_builder(export_builder_draft(offline))
    assert rebuilt["materials"] == scene["materials"]


def test_missing_published_version_reports_full_key_and_binding_does_not_leak(tmp_path):
    import pytest

    source = tmp_path / "lookup.py"
    source.write_text("import fullmag as fm\nfm.materials.yig.kuswik\n", encoding="utf-8")
    with pytest.raises(LookupError, match=r"yig\.kuswik"):
        fm.load_problem_from_script(source, lightweight_assets=True)
    with pytest.raises(LookupError, match=r"unknown_family\.unknown_version"):
        fm.materials.unknown_family.unknown_version
    with pytest.raises(ValueError, match=r"duplicate.*yig\.kuswik"):
        fm.load_problem_from_script(source, lightweight_assets=True, material_catalog=[PUBLISHED, PUBLISHED])
    with pytest.raises(LookupError, match=r"yig\.kuswik"):
        fm.materials.yig.kuswik


def test_published_material_source_validates_keys_and_coefficients(tmp_path):
    import pytest

    source = tmp_path / "validate.py"
    source.write_text("import fullmag as fm\nfm.materials.yig.kuswik\n", encoding="utf-8")
    for path, value, message in (
        (("version", "family"), "class", "non-keyword ASCII"),
        (("version", "version"), "Bad-key", "non-keyword ASCII"),
        (("version", "copied_from_family"), "yig", "must differ"),
        (("properties", "Ms"), None, "requires Ms and Aex"),
        (("properties", "Aex"), 0, "Aex must be positive"),
        (("catalog_id",), "custom:yig", "catalog_id and version disagree"),
    ):
        invalid = copy.deepcopy(PUBLISHED)
        field = invalid["source"] if len(path) == 1 else invalid["source"][path[0]]
        field[path[-1]] = value
        with pytest.raises(ValueError, match=message):
            fm.load_problem_from_script(source, lightweight_assets=True, material_catalog=[invalid])


def test_client_material_catalog_binding_exposes_one_snapshot_and_restores_context(tmp_path):
    import pytest
    from fullmag.client import Client
    from live_api_fake import FakeFullmagApi

    source = tmp_path / "standalone.py"
    source.write_text(
        "import fullmag as fm\n"
        "disc = fm.geometry(fm.Box(20e-9, 10e-9, 5e-9))\n"
        "disc.material = fm.materials.yig.kuswik\n",
        encoding="utf-8",
    )
    endpoint = "/v2/workspace/material-library"
    with FakeFullmagApi() as fake:
        fake.route("GET", endpoint, {"entries": [], "revision": 7, "versions": [PUBLISHED]})
        with Client(fake.url) as client, client.bind_material_catalog():
            assert fm.materials.yig.kuswik.archived
            loaded = fm.load_problem_from_script(source, lightweight_assets=True)
            assert loaded.problem.magnets[0].material.Ms == PROPERTIES["Ms"]
            with pytest.raises(AttributeError):
                fm.materials.yig.kuswik.archived = False
            with pytest.raises(LookupError, match=r"yig\.kuswik"):
                fm.load_problem_from_script(source, lightweight_assets=True, material_catalog=[])
            assert fm.materials.yig.kuswik.archived
        assert len(fake.find("GET", endpoint)) == 1
    with pytest.raises(LookupError, match=r"yig\.kuswik"):
        fm.materials.yig.kuswik


PUBLISHED = {
    "source": {
        "catalog_id": "custom:published:yig:kuswik",
        "catalog_revision": 3,
        "name": "Published YIG",
        "kind": "modified",
        "properties": {**PROPERTIES, "Dind": -0.002},
        "references": REFERENCES,
        "version": {
            "family": "yig",
            "version": "kuswik",
            "source_project": "Prior project",
            "copied_from_family": "permalloy",
        },
    },
    "original": SOURCE,
    "display_name": "Measured YIG alias",
    "archived": True,
    "revision": 7,
}


def test_magnetoelastic_and_elastic_solid_bilayer_roundtrip_offline(tmp_path):
    source = tmp_path / "bilayer.py"
    source.write_text(
        "import fullmag as fm\n"
        "study = fm.study('yig_ggg_assets')\n"
        "study.engine('fem')\n"
        "study.mode('strict')\n"
        "ggg = study.solid(fm.Box(2e-6, 1e-6, 500e-9).translate((0, 0, -250e-9)), name='GGG', object_id='ggg-id')\n"
        "yig = study.geometry(fm.Box(2e-6, 1e-6, 100e-9).translate((0, 0, 50e-9)), name='YIG', object_id='yig-id')\n"
        "ggg.material = fm.materials.ggg.v1\n"
        "yig.material = fm.materials.yig.v1\n"
        "yig.m = fm.texture.uniform(1, 0, 0)\n"
        "ggg.mechanical_bc.clamped(faces=('z-',))\n"
        "study.stages.add_relax(stage_id='relax_eq', dt=1e-13, mechanics='quasistatic')\n",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))

    mats_by_id = {mat["id"]: mat for mat in scene["materials"]}
    objs_by_id = {obj["id"]: obj for obj in scene["objects"]}

    yig_ref = objs_by_id["yig-id"]["material_ref"]
    ggg_ref = objs_by_id["ggg-id"]["material_ref"]
    assert yig_ref in mats_by_id
    assert ggg_ref in mats_by_id

    yig_mat = mats_by_id[yig_ref]
    ggg_mat = mats_by_id[ggg_ref]
    assert yig_mat["material_class"] == "magnetoelastic"
    assert yig_mat["properties"]["c11_pa"] == 269.0e9
    assert yig_mat["properties"]["b1_j_m3"] == 0.348e6
    assert yig_mat["source"]["catalog_id"] == "builtin:yig"
    assert yig_mat["source"]["material_class"] == "magnetoelastic"

    assert ggg_mat["material_class"] == "elastic_solid"
    assert "alpha" not in ggg_mat["properties"]
    assert ggg_mat["properties"]["Ms"] is None
    assert ggg_mat["properties"]["density_kg_m3"] == 7080.0
    assert ggg_mat["properties"]["c11_pa"] == 285.7e9
    assert ggg_mat["source"]["catalog_id"] == "builtin:ggg"
    assert ggg_mat["source"]["material_class"] == "elastic_solid"

    # Export canonical script and replay completely offline (catalog unavailable!)
    for script in (render_scene_document_as_script(scene), render_loaded_problem_as_script(loaded)):
        assert "fm.materials." not in script
        offline = tmp_path / "offline_bilayer.py"
        offline.write_text(script, encoding="utf-8")
        replayed = fm.load_problem_from_script(
            offline, lightweight_assets=True, material_catalog_unavailable=True
        )
        rebuilt = build_scene_document_from_builder(export_builder_draft(replayed))
        assert rebuilt["materials"] == scene["materials"]
        assert {o["id"]: o["material_ref"] for o in rebuilt["objects"]} == {
            o["id"]: o["material_ref"] for o in scene["objects"]
        }
        assert rebuilt["elasticity_modules"] == scene["elasticity_modules"]
        assert rebuilt["magnetoelastic_modules"] == scene["magnetoelastic_modules"]


def test_isotropic_magnetoelastic_and_trigonal_elastic_solid_roundtrip_bit_stable(tmp_path):
    source = tmp_path / "iso_tri.py"
    source.write_text(
        "import fullmag as fm\n"
        "study = fm.study('py_linbo3')\n"
        "study.engine('fem')\n"
        "study.mode('strict')\n"
        "sub = study.solid(fm.Box(2e-6, 1e-6, 500e-9).translate((0, 0, -250e-9)), name='LN', object_id='ln-id')\n"
        "film = study.geometry(fm.Box(2e-6, 1e-6, 50e-9).translate((0, 0, 25e-9)), name='Py', object_id='py-id')\n"
        "sub.material = fm.materials.yz_linbo3.v1\n"
        "film.material = fm.materials.permalloy.v1\n"
        "film.m = fm.texture.uniform(1, 0, 0)\n"
        "sub.mechanical_bc.clamped(faces=('z-',))\n",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))

    offline = tmp_path / "offline_iso_tri.py"
    offline.write_text(render_scene_document_as_script(scene), encoding="utf-8")
    replayed = fm.load_problem_from_script(
        offline, lightweight_assets=True, material_catalog_unavailable=True
    )
    rebuilt = build_scene_document_from_builder(export_builder_draft(replayed))
    # Verify exact (E, nu) preserved without 1-ULP Lame conversion drift and trigonal C14 preserved
    assert rebuilt["materials"] == scene["materials"]
    mats_by_class = {m["material_class"]: m for m in rebuilt["materials"]}
    assert mats_by_class["magnetoelastic"]["properties"]["youngs_modulus_pa"] == 200.0e9
    assert mats_by_class["magnetoelastic"]["properties"]["poissons_ratio"] == 0.30
    assert mats_by_class["elastic_solid"]["properties"]["elastic_symmetry"] == "trigonal_3m"
    assert mats_by_class["elastic_solid"]["properties"]["c14_pa"] == 9.0e9


def test_published_elastic_solid_version_without_magnetic_fields_roundtrips(tmp_path):
    published_ggg = {
        "source": {
            "catalog_id": "custom:published:ggg:wafer_a",
            "catalog_revision": 2,
            "name": "Published GGG Wafer A",
            "kind": "custom",
            "material_class": "elastic_solid",
            "properties": {
                "Ms": None,
                "Aex": None,
                "Dind": None,
                "Dbulk": None,
                "density_kg_m3": 7085.0,
                "elastic_symmetry": "cubic",
                "c11_pa": 286.0e9,
                "c12_pa": 115.0e9,
                "c44_pa": 90.5e9,
            },
            "references": [],
            "version": {"family": "ggg", "version": "wafer_a"},
        },
        "display_name": "GGG Wafer A",
        "archived": False,
    }
    source = tmp_path / "pure_solid.py"
    source.write_text(
        "import fullmag as fm\n"
        "study = fm.study('pure_ggg')\n"
        "study.engine('fem')\n"
        "study.mode('strict')\n"
        "sub = study.solid(fm.Box(2e-6, 1e-6, 500e-9), name='GGG', object_id='ggg-id')\n"
        "sub.material = fm.materials.ggg.wafer_a\n"
        "sub.mechanical_bc.clamped(faces=('z-',))\n"
        "study.stages.add_eigenmodes(stage_id='modes', count=4, include_demag=False, include_mechanics=True)\n",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(
        source, lightweight_assets=True, material_catalog=[published_ggg]
    )
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    assert len(scene["materials"]) == 1
    assert scene["materials"][0]["material_class"] == "elastic_solid"
    assert scene["materials"][0]["source"] == published_ggg["source"]
    assert scene["objects"][0]["material_ref"] == scene["materials"][0]["id"]

    offline = tmp_path / "offline_pure_solid.py"
    offline.write_text(render_scene_document_as_script(scene), encoding="utf-8")
    replayed = fm.load_problem_from_script(
        offline, lightweight_assets=True, material_catalog_unavailable=True
    )
    rebuilt = build_scene_document_from_builder(export_builder_draft(replayed))
    assert rebuilt["materials"] == scene["materials"]
    assert rebuilt["objects"][0]["material_ref"] == scene["objects"][0]["material_ref"]


def test_material_assets_validation_enforces_class_rules_and_born_stability():
    import pytest
    from fullmag.runtime.material_assets import (
        scene_material_asset_from_dict,
        validate_material_properties_for_class,
        validate_material_source,
    )

    # Legacy ferromagnet omits material_class on serialize (byte-identical)
    legacy = scene_material_asset_from_dict({
        "id": "mat:py",
        "name": "Py",
        "material_class": "ferromagnet",
        "properties": copy.deepcopy(PROPERTIES),
        "references": [],
    })
    assert "material_class" not in legacy
    assert set(legacy["properties"]) == {"Ms", "Aex", "alpha", "Dind", "Dbulk"}

    # Ferromagnet rejects mechanical fields
    with pytest.raises(ValueError, match="forbidden for ferromagnet"):
        validate_material_properties_for_class(
            "ferromagnet",
            {**PROPERTIES, "density_kg_m3": 8700.0},
        )

    # ElasticSolid rejects magnetic fields
    with pytest.raises(ValueError, match="forbidden for elastic_solid"):
        validate_material_properties_for_class(
            "elastic_solid",
            {
                "Ms": 1.0e5,
                "density_kg_m3": 7080.0,
                "elastic_symmetry": "cubic",
                "c11_pa": 285.7e9,
                "c12_pa": 114.9e9,
                "c44_pa": 90.2e9,
            },
        )

    # Born SPD failures for all 4 symmetries
    with pytest.raises(ValueError, match="Born stability"):
        validate_material_properties_for_class(
            "elastic_solid",
            {
                "density_kg_m3": 2200.0,
                "elastic_symmetry": "isotropic",
                "youngs_modulus_pa": 73e9,
                "poissons_ratio": 0.5,
            },
        )
    with pytest.raises(ValueError, match="Born SPD"):
        validate_material_properties_for_class(
            "elastic_solid",
            {
                "density_kg_m3": 7080.0,
                "elastic_symmetry": "cubic",
                "c11_pa": 100e9,
                "c12_pa": 110e9,
                "c44_pa": 50e9,
            },
        )
    with pytest.raises(ValueError, match="Born SPD"):
        validate_material_properties_for_class(
            "elastic_solid",
            {
                "density_kg_m3": 8900.0,
                "elastic_symmetry": "hexagonal",
                "c11_pa": 100e9,
                "c12_pa": 50e9,
                "c13_pa": 100e9,
                "c33_pa": 100e9,
                "c44_pa": 50e9,
            },
        )
    with pytest.raises(ValueError, match="Born SPD"):
        validate_material_properties_for_class(
            "elastic_solid",
            {
                "density_kg_m3": 4647.0,
                "elastic_symmetry": "trigonal3m",
                "c11_pa": 203e9,
                "c12_pa": 53e9,
                "c13_pa": 75e9,
                "c14_pa": 90e9,
                "c33_pa": 245e9,
                "c44_pa": 60e9,
            },
        )

    # Cubic coupling XOR validation (both b1_j_m3 and lambda_100 forbidden)
    with pytest.raises(ValueError, match="exactly one of b1_j_m3 or lambda_100"):
        validate_material_properties_for_class(
            "magnetoelastic",
            {
                **PROPERTIES,
                "density_kg_m3": 5170.0,
                "elastic_symmetry": "cubic",
                "c11_pa": 269e9,
                "c12_pa": 107.7e9,
                "c44_pa": 76.4e9,
                "magnetoelastic_kind": "cubic",
                "b1_j_m3": 0.348e6,
                "lambda_100": 1e-6,
                "b2_j_m3": 0.696e6,
            },
        )

    # Valid trigonal3m alias normalizes to canonical trigonal_3m
    src = validate_material_source({
        "catalog_id": "builtin:yz_linbo3",
        "catalog_revision": 1,
        "name": "YZ-LiNbO3",
        "kind": "builtin",
        "material_class": "elastic_solid",
        "properties": {
            "density_kg_m3": 4647.0,
            "elastic_symmetry": "trigonal3m",
            "c11_pa": 203e9,
            "c12_pa": 53e9,
            "c13_pa": 75e9,
            "c14_pa": 9e9,
            "c33_pa": 245e9,
            "c44_pa": 60e9,
        },
        "references": [],
    })
    assert src["material_class"] == "elastic_solid"
    assert src["properties"]["elastic_symmetry"] == "trigonal_3m"


def test_shared_elastic_solid_material_forks_on_single_object_edit(tmp_path):
    source = tmp_path / "shared_solid.py"
    source.write_text(
        "import fullmag as fm\n"
        "study = fm.study('shared_ggg')\n"
        "study.engine('fem')\n"
        "study.mode('strict')\n"
        "s0 = study.solid(fm.Box(1e-6, 1e-6, 200e-9).translate((0, 0, -100e-9)), name='S0', object_id='s0-id')\n"
        "s1 = study.solid(fm.Box(1e-6, 1e-6, 200e-9).translate((0, 0, 100e-9)), name='S1', object_id='s1-id')\n"
        "s0.material = fm.materials.ggg.v1\n"
        "s1.material = fm.materials.ggg.v1\n"
        "s0.mechanical_bc.clamped(faces=('z-',))\n"
        "study.stages.add_eigenmodes(stage_id='modes', count=4, include_demag=False, include_mechanics=True)\n",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    # Share one material asset between both solids, then edit s1's C11 in elasticity_modules
    shared_mat = copy.deepcopy(scene["materials"][0])
    shared_mat["id"] = "mat:shared-ggg"
    scene["materials"] = [shared_mat]
    for obj in scene["objects"]:
        obj["material_ref"] = "mat:shared-ggg"

    builder = build_builder_from_scene_document(scene)
    for mod in builder["elasticity_modules"]:
        if mod["object_id"] == "s1-id":
            mod["stiffness"]["c11_pa"] = 290.0e9

    rebuilt = build_scene_document_from_builder(builder)
    mats = {m["id"]: m for m in rebuilt["materials"]}
    objs = {o["id"]: o for o in rebuilt["objects"]}
    assert objs["s0-id"]["material_ref"] == "mat:shared-ggg"
    assert objs["s1-id"]["material_ref"] != "mat:shared-ggg"
    assert mats[objs["s0-id"]["material_ref"]]["properties"]["c11_pa"] == 285.7e9
    assert mats[objs["s1-id"]["material_ref"]]["properties"]["c11_pa"] == 290.0e9
    assert mats[objs["s1-id"]["material_ref"]]["material_class"] == "elastic_solid"


def test_unassigned_magnetoelastic_and_solid_preserve_mechanics_and_combined_damping_on_reconcile(tmp_path):
    source = tmp_path / "unassigned_mech.py"
    source.write_text(
        "import fullmag as fm\n"
        "study = fm.study('mixed_assigned_unassigned')\n"
        "study.engine('fem')\n"
        "study.mode('strict')\n"
        "assigned_fm = study.geometry(fm.Box(1e-6, 1e-6, 50e-9).translate((0, 0, 100e-9)), name='AssignedYIG', object_id='assigned-yig')\n"
        "assigned_fm.material = fm.materials.yig.v1\n"
        "assigned_fm.m = fm.texture.uniform(1, 0, 0)\n"
        "unassigned_fm = study.geometry(fm.Box(1e-6, 1e-6, 50e-9).translate((0, 0, 200e-9)), name='CustomMel', object_id='custom-mel')\n"
        "unassigned_fm.material = fm.MagnetoelasticMaterial(\n"
        "    'CustomMel', Ms=4.85e5, Aex=8.0e-12, alpha=0.03,\n"
        "    rho=8908.0, C11=254e9, C12=155e9, C44=122e9,\n"
        "    B1=6.831e6, B2=8.784e6,\n"
        "    damping=fm.CombinedMechanicalDamping(eta_m_per_s=2.5e4, viscosity_voigt_pa_s=[0.0] * 21),\n"
        ")\n"
        "unassigned_fm.m = fm.texture.uniform(1, 0, 0)\n"
        "unassigned_solid = study.solid(fm.Box(1e-6, 1e-6, 200e-9).translate((0, 0, -100e-9)), name='CustomSolid', object_id='custom-solid')\n"
        "unassigned_solid.elasticity = fm.Elasticity.cubic(rho=7080.0, C11=285.7e9, C12=114.9e9, C44=90.2e9)\n"
        "unassigned_solid.mechanical_bc.clamped(faces=('z-',))\n",
        encoding="utf-8",
    )
    loaded = fm.load_problem_from_script(source, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    mats = {m["id"]: m for m in scene["materials"]}
    objs = {o["id"]: o for o in scene["objects"]}

    custom_mel_mat = mats[objs["custom-mel"]["material_ref"]]
    assert custom_mel_mat["material_class"] == "magnetoelastic"
    assert custom_mel_mat["properties"]["density_kg_m3"] == 8908.0
    assert custom_mel_mat["properties"]["c11_pa"] == 254.0e9
    assert custom_mel_mat["properties"]["b1_j_m3"] == 6.831e6
    assert "mechanical_damping_eta_m_per_s" not in custom_mel_mat["properties"]
    assert custom_mel_mat["properties"]["mechanical_damping"] == {
        "kind": "combined",
        "eta_m_per_s": 2.5e4,
        "viscosity_voigt_pa_s": [0.0] * 21,
    }

    custom_solid_mat = mats[objs["custom-solid"]["material_ref"]]
    assert custom_solid_mat["material_class"] == "elastic_solid"
    assert custom_solid_mat["properties"]["density_kg_m3"] == 7080.0
    assert custom_solid_mat["properties"]["c11_pa"] == 285.7e9


if __name__ == "__main__":
    unittest.main()
