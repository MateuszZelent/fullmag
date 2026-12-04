use super::versions::read_published_material_versions_at;
use super::*;
use serde_json::json;

fn draft() -> MaterialLibraryWriteRequest {
    serde_json::from_value(json!({
        "id": "custom:sample",
        "name": "Measured YIG",
        "properties": {
            "Ms": 143000.0, "Aex": 3.6e-12, "alpha": 0.0002, "Dind": -0.001, "Dbulk": null
        },
        "references": [{"label": "Paper", "url": "https://example.org/report"}]
    }))
    .unwrap()
}

fn publish_request(material_id: &str, base_revision: u64) -> MaterialVersionPublishRequest {
    MaterialVersionPublishRequest {
        material_id: material_id.into(),
        base_revision,
        family: "yig".into(),
        version: "kuswik1".into(),
        display_name: "YIG_Kuswik1".into(),
        source_project: Some("Earlier experiment".into()),
    }
}

#[test]
fn open_migrates_v1_without_revising_the_catalog_or_rewriting_drafts() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("library.sqlite3");
    let connection = Connection::open(&path).unwrap();
    connection.execute_batch(SCHEMA_V1_SQL).unwrap();
    connection
        .pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    let document = json!({
        "id": "custom:sample", "revision": 3, "name": "Legacy draft",
        "summary": null, "kind": "custom", "source": null, "references": [],
        "properties": {"Ms": 140000, "Aex": null, "alpha": 0.0001, "Dind": null, "Dbulk": null}
    })
    .to_string();
    connection
        .execute("UPDATE catalog_state SET revision=5", [])
        .unwrap();
    connection
        .execute(
            "INSERT INTO material_entries VALUES('custom:sample',3,?1)",
            [&document],
        )
        .unwrap();
    drop(connection);

    assert!(read_published_material_versions_at(&path)
        .unwrap()
        .is_empty());
    let connection = Connection::open(&path).unwrap();
    assert_eq!(database_identity(&connection).unwrap(), (APPLICATION_ID, 1));
    drop(connection);

    let store = MaterialLibraryStore::open(&path).unwrap();
    assert_eq!(
        database_identity(&store.connection).unwrap(),
        (APPLICATION_ID, 2)
    );
    let catalog = store.list().unwrap();
    assert_eq!(catalog.revision, 5);
    assert!(catalog.versions.is_empty());
    let saved = catalog
        .entries
        .iter()
        .find(|entry| entry.id == "custom:sample")
        .unwrap();
    assert_eq!(saved.revision, 3);
    assert_eq!(saved.name, "Legacy draft");
    assert!(saved.source_project.is_none());
    assert!(serde_json::to_value(saved)
        .unwrap()
        .get("source_project")
        .is_none());
    let persisted: String = store
        .connection
        .query_row(
            "SELECT document FROM material_entries WHERE id='custom:sample'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(persisted, document);
}

#[test]
fn publishing_pins_properties_references_and_builtin_original_after_draft_deletion() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("library.sqlite3");
    let mut store = MaterialLibraryStore::open(&path).unwrap();
    let mut input = draft();
    input.source = Some(builtin_entry("nickel").unwrap().source_snapshot());
    let saved = store.create_with_revision(input.clone()).unwrap();
    let published = store
        .publish(publish_request(&saved.material.id, saved.material.revision))
        .unwrap();

    input.properties.ms = Some(150000.0);
    input.references.clear();
    let edited = store
        .update_with_revision(&saved.material.id, input, saved.material.revision)
        .unwrap();
    store
        .delete(&edited.material.id, edited.material.revision)
        .unwrap();
    drop(store);

    let versions = read_published_material_versions_at(&path).unwrap();
    assert_eq!(versions, vec![published.published.clone()]);
    let version = &versions[0];
    assert_eq!(version.source.catalog_id, "custom:published:yig:kuswik1");
    assert_eq!(version.source.properties.ms, Some(143000.0));
    assert_eq!(version.source.properties.dind, Some(-0.001));
    assert_eq!(
        version.source.references[0].url.as_deref(),
        Some("https://example.org/report")
    );
    let key = version.source.version.as_ref().unwrap();
    assert_eq!(key.source_project.as_deref(), Some("Earlier experiment"));
    assert_eq!(key.copied_from_family.as_deref(), Some("nickel"));
    let original = version.original.as_ref().unwrap();
    assert_eq!(original.catalog_id, "builtin:yig");
    assert_eq!(original.properties.ms, Some(140000.0));
}

#[test]
fn metadata_changes_and_archival_share_catalog_clock_without_changing_the_pin() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = MaterialLibraryStore::open(&directory.path().join("library.sqlite3")).unwrap();
    let published = store.publish(publish_request("builtin:yig", 1)).unwrap();
    let mut concurrent =
        MaterialLibraryStore::open(&directory.path().join("library.sqlite3")).unwrap();
    let saved = concurrent.create_with_revision(draft()).unwrap();

    let patch = MaterialVersionUpdateRequest {
        base_revision: published.published.revision,
        display_name: "New label".into(),
        archived: true,
    };
    let updated = store
        .update_version("yig", "kuswik1", patch.clone())
        .unwrap();
    assert_eq!(updated.catalog_revision, saved.catalog_revision + 1);
    assert!(matches!(
        store.update_version("yig", "kuswik1", patch),
        Err(MaterialLibraryError::Conflict(_))
    ));
    assert!(matches!(
        store.publish(publish_request("builtin:yig", 1)),
        Err(MaterialLibraryError::Conflict(_))
    ));
    let catalog = store.list().unwrap();
    assert_eq!(catalog.versions, [updated.published.clone()]);
    assert_eq!(catalog.revision, updated.catalog_revision);
    assert_eq!(updated.published.revision, updated.catalog_revision);
    assert_eq!(updated.published.source, published.published.source);
    assert_eq!(updated.published.original, published.published.original);
    assert_eq!(updated.published.source.name, "YIG_Kuswik1");
    assert_eq!(updated.published.display_name, "New label");
    assert!(updated.published.archived);
}

#[test]
fn rejects_incomplete_drafts_reserved_ids_and_invalid_python_keys() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = MaterialLibraryStore::open(&directory.path().join("library.sqlite3")).unwrap();
    let mut input = draft();
    input.properties.aex = None;
    let saved = store.create_with_revision(input.clone()).unwrap();
    assert!(matches!(
        store.publish(publish_request(&saved.material.id, 1)),
        Err(MaterialLibraryError::Conflict(_))
    ));
    assert!(matches!(
        store.publish(publish_request(&saved.material.id, saved.material.revision)),
        Err(MaterialLibraryError::Invalid(_))
    ));
    input.properties.aex = Some(0.0);
    let saved = store
        .update_with_revision(&saved.material.id, input.clone(), saved.material.revision)
        .unwrap();
    assert_eq!(saved.material.properties.aex, Some(0.0));
    assert!(matches!(
        store.publish(publish_request(&saved.material.id, saved.material.revision)),
        Err(MaterialLibraryError::Invalid(_))
    ));
    input.id = Some("custom:published:yig:kuswik1".into());
    assert!(matches!(
        store.create_with_revision(input),
        Err(MaterialLibraryError::Invalid(_))
    ));
    let mut request = publish_request("builtin:yig", 1);
    for key in [
        "",
        "Yig",
        "class",
        "_private",
        "ni-fe",
        "yíg",
        "yig_very_long_family_name_rejected_because_of_length",
    ] {
        request.version = key.into();
        assert!(
            matches!(
                store.publish(request.clone()),
                Err(MaterialLibraryError::Invalid(_))
            ),
            "{key}"
        );
    }
    let catalog = store.list().unwrap();
    assert_eq!(catalog.revision, saved.catalog_revision);
    assert!(catalog.versions.is_empty());
}

#[test]
fn reading_when_catalog_is_absent_has_no_filesystem_side_effect() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("new-profile").join("library.sqlite3");
    assert!(read_published_material_versions_at(&path)
        .unwrap()
        .is_empty());
    assert!(!path.parent().unwrap().exists());
}

#[test]
fn bounded_reader_accounts_for_delimiters_and_rejects_large_snapshots() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("library.sqlite3");
    let mut store = MaterialLibraryStore::open(&path).unwrap();
    let first = store.publish(publish_request("builtin:yig", 1)).unwrap();
    let mut request = publish_request("builtin:yig", 1);
    request.version = "sample_2".into();
    let second = store.publish(request).unwrap();
    let expected = vec![first.published, second.published];
    let encoded_bytes = serde_json::to_vec(&expected).unwrap().len();
    let transaction = store.connection.unchecked_transaction().unwrap();
    assert_eq!(
        versions::read_versions(&transaction, encoded_bytes).unwrap(),
        expected
    );
    assert!(matches!(
        versions::read_versions(&transaction, encoded_bytes - 1),
        Err(MaterialLibraryError::Invalid(_))
    ));
}

#[test]
fn catalog_capacity_rejects_growth_without_advancing_revision_and_allows_shrinking() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("library.sqlite3");
    let mut store = MaterialLibraryStore::open(&path).unwrap();
    let first = store.publish(publish_request("builtin:yig", 1)).unwrap();
    let mut request = publish_request("builtin:yig", 1);
    request.version = "sample_2".into();
    let second = store.publish(request.clone()).unwrap();

    // A valid noncanonical document models a catalog already at its wire limit.
    let first_document = serde_json::to_string(&first.published).unwrap();
    let mut pad = first_document.clone();
    pad.push_str(&" ".repeat(MAX_PUBLISHED_MATERIAL_CATALOG_BYTES + 1 - first_document.len()));
    store.connection.execute(
        "UPDATE published_material_versions SET document=?1 WHERE family='yig' AND version='kuswik1'",
        [&pad],
    ).unwrap();

    request.version = "sample_3".into();
    assert!(matches!(
        store.publish(request.clone()),
        Err(MaterialLibraryError::Invalid(_))
    ));
    let alias = MaterialVersionUpdateRequest {
        base_revision: second.published.revision,
        display_name: "An alias that needs more bytes".into(),
        archived: false,
    };
    assert!(matches!(
        store.update_version("yig", "sample_2", alias),
        Err(MaterialLibraryError::Invalid(_))
    ));
    let unchanged = store.list().unwrap();
    assert_eq!(unchanged.revision, second.catalog_revision);
    assert_eq!(
        unchanged.versions,
        [first.published.clone(), second.published]
    );
    assert!(read_published_material_versions_at(&path).is_err());

    let repaired = store
        .update_version(
            "yig",
            "kuswik1",
            MaterialVersionUpdateRequest {
                base_revision: first.published.revision,
                display_name: "Kuswik 1".into(),
                archived: true,
            },
        )
        .unwrap();
    assert_eq!(repaired.catalog_revision, second.catalog_revision + 1);
    assert_eq!(repaired.published.source, first.published.source);
    assert_eq!(read_published_material_versions_at(&path).unwrap().len(), 2);
    assert!(store.publish(request).is_ok());
}

#[test]
fn corrupt_published_source_cannot_enter_a_snapshot() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("library.sqlite3");
    let mut store = MaterialLibraryStore::open(&path).unwrap();
    let mut request = publish_request("builtin:yig", 1);
    request.family = "sample".into();
    let mut published = store.publish(request).unwrap().published;
    assert!(published.original.is_none());

    published.source.properties.ms = None;
    store
        .connection
        .execute(
            "UPDATE published_material_versions SET document=?1",
            [serde_json::to_string(&published).unwrap()],
        )
        .unwrap();
    for failure in [
        store.list().unwrap_err(),
        read_published_material_versions_at(&path).unwrap_err(),
    ] {
        assert!(matches!(failure, MaterialLibraryError::Storage(_)));
        assert!(failure.to_string().contains("sample.kuswik1"));
    }
}

#[test]
fn publishing_a_reopened_draft_prefers_its_copied_project_over_the_upstream_project() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("library.sqlite3");
    let mut store = MaterialLibraryStore::open(&path).unwrap();
    let upstream = store
        .publish(publish_request("builtin:yig", 1))
        .unwrap()
        .published
        .source;
    let mut input = draft();
    input.source = Some(upstream.clone());
    input.source_project = Some("Reopened project".into());
    let saved = store.create_with_revision(input).unwrap();
    assert_eq!(
        saved.material.source_project.as_deref(),
        Some("Reopened project")
    );
    drop(store);

    let mut store = MaterialLibraryStore::open(&path).unwrap();
    let catalog = store.list().unwrap();
    let saved = catalog
        .entries
        .iter()
        .find(|entry| entry.id == saved.material.id)
        .unwrap();
    assert_eq!(saved.source_project.as_deref(), Some("Reopened project"));
    assert_eq!(saved.source.as_ref(), Some(&upstream));

    let mut rename = draft();
    rename.name = "Sample after reopening".into();
    let updated = store
        .update_with_revision(&saved.id, rename.clone(), saved.revision)
        .unwrap()
        .material;
    assert_eq!(updated.source_project, saved.source_project);
    assert_eq!(updated.source, saved.source);

    rename.source_project = Some("Different project".into());
    assert!(matches!(
        store.update_with_revision(&updated.id, rename, updated.revision),
        Err(MaterialLibraryError::Invalid(_))
    ));

    let mut publication = publish_request(&updated.id, updated.revision);
    publication.version = "second_measurement".into();
    publication.source_project = Some("Explicit publish fallback".into());
    let source = store.publish(publication).unwrap().published.source;
    assert_eq!(
        source.version.unwrap().source_project.as_deref(),
        Some("Reopened project")
    );
    assert_eq!(
        upstream.version.unwrap().source_project.as_deref(),
        Some("Earlier experiment")
    );
}

#[test]
fn republishing_a_variant_inherits_the_upstream_project_if_the_request_omits_it() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = MaterialLibraryStore::open(&directory.path().join("library.sqlite3")).unwrap();
    let first = store.publish(publish_request("builtin:yig", 1)).unwrap();
    let mut input = draft();
    input.source = Some(first.published.source);
    let saved = store.create(input).unwrap();

    let mut request = publish_request(&saved.id, saved.revision);
    request.version = "followup".into();
    request.source_project = None;
    let result = store.publish(request).unwrap();
    assert_eq!(
        result
            .published
            .source
            .version
            .unwrap()
            .source_project
            .as_deref(),
        Some("Earlier experiment")
    );
}

#[test]
fn draft_source_project_validates_blank_and_utf8_byte_length() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = MaterialLibraryStore::open(&directory.path().join("library.sqlite3")).unwrap();
    let mut input = draft();
    for value in [" \t\n".into(), "é".repeat(2049)] {
        input.source_project = Some(value);
        assert!(matches!(
            store.create_with_revision(input.clone()),
            Err(MaterialLibraryError::Invalid(_))
        ));
    }
    let maximum = "é".repeat(2048);
    input.source_project = Some(maximum.clone());
    let saved = store.create_with_revision(input).unwrap();
    assert_eq!(
        saved.material.source_project.as_deref(),
        Some(maximum.as_str())
    );
    assert_eq!(saved.catalog_revision, 2);
}

#[test]
fn all_ten_builtin_entries_validate_and_satisfy_ir_born_stability() {
    let entries = builtin_entries();
    assert_eq!(entries.len(), 10);
    let ids = entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>();
    assert_eq!(
        ids,
        [
            "builtin:permalloy",
            "builtin:cofeb",
            "builtin:yig",
            "builtin:nickel",
            "builtin:iron",
            "builtin:ggg",
            "builtin:sio2",
            "builtin:silicon",
            "builtin:aluminum",
            "builtin:yz_linbo3",
        ]
    );
    for (index, entry) in entries.iter().enumerate() {
        validate_entry(entry).unwrap_or_else(|e| panic!("entry {} failed: {e}", entry.id));
        let snapshot = entry.source_snapshot();
        validate_material_source(&snapshot)
            .unwrap_or_else(|e| panic!("snapshot {} failed: {e}", entry.id));
        let expected_class = if index < 5 {
            MaterialClass::Magnetoelastic
        } else {
            MaterialClass::ElasticSolid
        };
        assert_eq!(entry.material_class, expected_class, "{}", entry.id);
        let wire = serde_json::to_value(entry).unwrap();
        assert_eq!(wire["material_class"], expected_class.as_str());

        fullmag_authoring::validate_material_mechanics_against_ir(
            expected_class,
            &snapshot.properties,
            "body",
        )
        .unwrap_or_else(|e| panic!("{} IR validation failed: {e}", entry.id));
    }
}

#[test]
fn elastic_solid_and_magnetoelastic_crud_and_publish_lifecycle() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("library.sqlite3");
    let mut store = MaterialLibraryStore::open(&path).unwrap();

    // Elastic solid omits alpha, Ms, Aex and succeeds at deserialize, create, update, and publish.
    let elastic_req: MaterialLibraryWriteRequest = serde_json::from_value(json!({
        "id": "custom:quartz_sub",
        "name": "Custom Fused Silica",
        "material_class": "elastic_solid",
        "properties": {
            "density_kg_m3": 2200.0,
            "elastic_symmetry": "isotropic",
            "youngs_modulus_pa": 73.0e9,
            "poissons_ratio": 0.17,
            "mechanical_damping_eta_m_per_s": 50.0
        },
        "references": [{"label": "Handbook", "url": "https://example.org/sio2"}]
    }))
    .unwrap();
    let created = store.create_with_revision(elastic_req).unwrap();
    assert_eq!(created.material.material_class, MaterialClass::ElasticSolid);
    assert!(created.material.properties.alpha.is_none());
    assert!(created.material.properties.ms.is_none());

    let published = store
        .publish(MaterialVersionPublishRequest {
            material_id: created.material.id.clone(),
            base_revision: created.material.revision,
            family: "sio2".into(),
            version: "lab_wafer".into(),
            display_name: "SiO2 Lab Wafer".into(),
            source_project: None,
        })
        .unwrap();
    assert_eq!(
        published.published.source.material_class,
        MaterialClass::ElasticSolid
    );
    assert_eq!(
        published.published.original.as_ref().unwrap().catalog_id,
        "builtin:sio2"
    );

    // Direct publish of a builtin elastic_solid (builtin:yz_linbo3) also succeeds.
    let pub_linbo3 = store
        .publish(MaterialVersionPublishRequest {
            material_id: "builtin:yz_linbo3".into(),
            base_revision: 1,
            family: "yz_linbo3".into(),
            version: "saw_v1".into(),
            display_name: "YZ-LiNbO3 SAW v1".into(),
            source_project: None,
        })
        .unwrap();
    assert_eq!(
        pub_linbo3.published.source.material_class,
        MaterialClass::ElasticSolid
    );
    assert_eq!(pub_linbo3.published.source.properties.c14_pa, Some(9.0e9));

    // Magnetoelastic custom entry CRUD & publish.
    let mel_req: MaterialLibraryWriteRequest = serde_json::from_value(json!({
        "id": "custom:yig_strained",
        "name": "Strained YIG",
        "material_class": "magnetoelastic",
        "properties": {
            "Ms": 145000.0,
            "Aex": 3.8e-12,
            "alpha": 0.00015,
            "density_kg_m3": 5170.0,
            "elastic_symmetry": "cubic",
            "c11_pa": 269.0e9,
            "c12_pa": 107.7e9,
            "c44_pa": 76.4e9,
            "magnetoelastic_kind": "cubic",
            "b1_j_m3": 0.35e6,
            "b2_j_m3": 0.70e6,
            "anisotropy_reference": "clamped",
            "include_lattice_rotation": true
        }
    }))
    .unwrap();
    let mel_saved = store.create_with_revision(mel_req).unwrap();
    assert_eq!(
        mel_saved.material.material_class,
        MaterialClass::Magnetoelastic
    );
    let mel_pub = store
        .publish(MaterialVersionPublishRequest {
            material_id: mel_saved.material.id.clone(),
            base_revision: mel_saved.material.revision,
            family: "yig".into(),
            version: "strained_v1".into(),
            display_name: "Strained YIG v1".into(),
            source_project: None,
        })
        .unwrap();
    assert_eq!(
        mel_pub.published.source.material_class,
        MaterialClass::Magnetoelastic
    );
    assert_eq!(
        mel_pub.published.original.as_ref().unwrap().material_class,
        MaterialClass::Magnetoelastic
    );

    drop(store);
    let versions = read_published_material_versions_at(&path).unwrap();
    assert_eq!(versions.len(), 3);
}

#[test]
fn rejects_born_unstable_and_cross_class_catalog_entries() {
    let directory = tempfile::tempdir().unwrap();
    let mut store = MaterialLibraryStore::open(&directory.path().join("library.sqlite3")).unwrap();

    // Unstable cubic stiffness on elastic_solid.
    let bad_born: MaterialLibraryWriteRequest = serde_json::from_value(json!({
        "id": "custom:bad_born",
        "name": "Unstable",
        "material_class": "elastic_solid",
        "properties": {
            "density_kg_m3": 5000.0,
            "elastic_symmetry": "cubic",
            "c11_pa": 100.0e9,
            "c12_pa": 120.0e9,
            "c44_pa": 50.0e9
        }
    }))
    .unwrap();
    assert!(matches!(
        store.create_with_revision(bad_born),
        Err(MaterialLibraryError::Invalid(_))
    ));

    // Magnetic field on elastic_solid rejected.
    let elastic_with_ms: MaterialLibraryWriteRequest = serde_json::from_value(json!({
        "id": "custom:bad_elastic",
        "name": "Elastic with Ms",
        "material_class": "elastic_solid",
        "properties": {
            "Ms": 140000.0,
            "density_kg_m3": 7080.0,
            "elastic_symmetry": "cubic",
            "c11_pa": 285.7e9,
            "c12_pa": 114.9e9,
            "c44_pa": 90.2e9
        }
    }))
    .unwrap();
    assert!(matches!(
        store.create_with_revision(elastic_with_ms),
        Err(MaterialLibraryError::Invalid(_))
    ));

    // Mechanical field on ferromagnet rejected.
    let ferro_with_rho: MaterialLibraryWriteRequest = serde_json::from_value(json!({
        "id": "custom:bad_ferro",
        "name": "Ferro with density",
        "material_class": "ferromagnet",
        "properties": {
            "Ms": 800000.0,
            "Aex": 1.3e-11,
            "alpha": 0.01,
            "density_kg_m3": 8700.0
        }
    }))
    .unwrap();
    assert!(matches!(
        store.create_with_revision(ferro_with_rho),
        Err(MaterialLibraryError::Invalid(_))
    ));
}

#[test]
fn decodes_legacy_v2_sqlite_rows_without_material_class_and_keeps_user_version_2() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("legacy_v2.sqlite3");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(SCHEMA_V1_SQL).unwrap();
    conn.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    conn.execute_batch(SCHEMA_V2_SQL).unwrap();
    conn.execute("UPDATE catalog_state SET revision=4", [])
        .unwrap();
    let legacy_entry = json!({
        "id": "custom:legacy_yig",
        "revision": 2,
        "name": "Legacy YIG Draft",
        "summary": null,
        "kind": "custom",
        "properties": {"Ms": 140000.0, "Aex": 3.7e-12, "alpha": 0.0001, "Dind": null, "Dbulk": null},
        "references": [],
        "source": null
    })
    .to_string();
    conn.execute(
        "INSERT INTO material_entries VALUES('custom:legacy_yig', 2, ?1)",
        [&legacy_entry],
    )
    .unwrap();
    let legacy_published = json!({
        "source": {
            "catalog_id": "custom:published:yig:legacy_v1",
            "catalog_revision": 3,
            "name": "Legacy YIG v1",
            "kind": "modified",
            "properties": {"Ms": 141000.0, "Aex": 3.7e-12, "alpha": 0.0001, "Dind": null, "Dbulk": null},
            "references": [],
            "version": {"family": "yig", "version": "legacy_v1"}
        },
        "original": {
            "catalog_id": "builtin:yig",
            "catalog_revision": 1,
            "name": "YIG",
            "kind": "builtin",
            "properties": {"Ms": 140000.0, "Aex": 3.7e-12, "alpha": 0.0001, "Dind": null, "Dbulk": null},
            "references": [{"label": "Reference", "url": "https://doi.org/10.1109/TMAG.1988.194098"}]
        },
        "display_name": "Legacy YIG v1",
        "archived": false,
        "revision": 4
    })
    .to_string();
    conn.execute(
        "INSERT INTO published_material_versions VALUES('yig', 'legacy_v1', 4, ?1)",
        [&legacy_published],
    )
    .unwrap();
    drop(conn);

    let store = MaterialLibraryStore::open(&path).unwrap();
    assert_eq!(
        database_identity(&store.connection).unwrap(),
        (APPLICATION_ID, 2)
    );
    let catalog = store.list().unwrap();
    assert_eq!(catalog.entries.len(), 11);
    let loaded = catalog
        .entries
        .iter()
        .find(|e| e.id == "custom:legacy_yig")
        .unwrap();
    assert_eq!(loaded.material_class, MaterialClass::Ferromagnet);
    assert_eq!(catalog.versions.len(), 1);
    assert_eq!(
        catalog.versions[0].source.material_class,
        MaterialClass::Ferromagnet
    );
    assert_eq!(
        catalog.versions[0].original.as_ref().unwrap().material_class,
        MaterialClass::Ferromagnet
    );
}

#[test]
fn sqlite_v2_round_trips_seven_symmetries_so3_and_five_damping_models_plus_legacy_eta() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("full_elastic_v2.sqlite3");

    // 1. Seed a legacy SQLite v2 fixture row containing only mechanical_damping_eta_m_per_s (no new JSON keys).
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA_V1_SQL).unwrap();
        conn.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        conn.execute_batch(SCHEMA_V2_SQL).unwrap();
        conn.execute("UPDATE catalog_state SET revision=2", [])
            .unwrap();
        let legacy_elastic = json!({
            "id": "custom:legacy_ggg",
            "revision": 2,
            "name": "Legacy GGG",
            "summary": null,
            "kind": "custom",
            "material_class": "elastic_solid",
            "properties": {
                "density_kg_m3": 7080.0,
                "elastic_symmetry": "cubic",
                "c11_pa": 285.7e9,
                "c12_pa": 114.9e9,
                "c44_pa": 90.2e9,
                "mechanical_damping_eta_m_per_s": 2500.0
            },
            "references": [],
            "source": null
        })
        .to_string();
        conn.execute(
            "INSERT INTO material_entries VALUES('custom:legacy_ggg', 2, ?1)",
            [&legacy_elastic],
        )
        .unwrap();
    }

    let mut store = MaterialLibraryStore::open(&path).unwrap();
    assert_eq!(
        database_identity(&store.connection).unwrap(),
        (APPLICATION_ID, 2)
    );
    let initial = store.list().unwrap();
    let legacy_loaded = initial
        .entries
        .iter()
        .find(|e| e.id == "custom:legacy_ggg")
        .unwrap();
    assert_eq!(
        legacy_loaded.properties.mechanical_damping_eta_m_per_s,
        Some(2500.0)
    );
    assert!(legacy_loaded.properties.mechanical_damping.is_none());
    assert!(legacy_loaded.properties.crystal_rotation_so3.is_none());

    // Verify all 10 built-in materials remain untouched without any of the 7 new keys serialized.
    for builtin in &initial.entries[..10] {
        let wire = serde_json::to_value(&builtin.properties).unwrap();
        for new_key in [
            "c22_pa",
            "c23_pa",
            "c55_pa",
            "c66_pa",
            "voigt_21_pa",
            "crystal_rotation_so3",
            "mechanical_damping",
        ] {
            assert!(
                wire.get(new_key).is_none(),
                "builtin {} unexpectedly serialized {new_key}",
                builtin.id
            );
        }
    }

    let rot = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
    let mut kv_visc = [0.0_f64; 21];
    for idx in fullmag_authoring::VOIGT21_DIAGONAL_INDICES {
        kv_visc[idx] = 1.2e-3;
    }

    // 2. Tetragonal 4/mmm + SO(3) + Kelvin-Voigt from_fQ
    let tet_req: MaterialLibraryWriteRequest = serde_json::from_value(json!({
        "id": "custom:rutile_tet",
        "name": "Rutile TiO2",
        "material_class": "elastic_solid",
        "properties": {
            "density_kg_m3": 4250.0,
            "elastic_symmetry": "tetragonal_4mmm",
            "c11_pa": 268.0e9,
            "c12_pa": 175.0e9,
            "c13_pa": 147.0e9,
            "c33_pa": 484.0e9,
            "c44_pa": 124.0e9,
            "c66_pa": 190.0e9,
            "crystal_rotation_so3": rot,
            "mechanical_damping": {
                "kind": "kelvin_voigt",
                "fq_longitudinal_hz": 1.0e13,
                "fq_transverse_hz": 5.0e12
            }
        }
    }))
    .unwrap();
    let tet_saved = store.create_with_revision(tet_req).unwrap();
    assert_eq!(
        tet_saved.material.properties.elastic_symmetry,
        Some(MaterialElasticSymmetry::Tetragonal4mmm)
    );
    assert_eq!(tet_saved.material.properties.c66_pa, Some(190.0e9));
    assert_eq!(tet_saved.material.properties.crystal_rotation_so3, Some(rot));

    // Update rutile to direct Kelvin-Voigt viscosity and publish it.
    let tet_update: MaterialLibraryWriteRequest = serde_json::from_value(json!({
        "name": "Rutile TiO2 Direct KV",
        "material_class": "elastic_solid",
        "properties": {
            "density_kg_m3": 4250.0,
            "elastic_symmetry": "tetragonal_4mmm",
            "c11_pa": 268.0e9,
            "c12_pa": 175.0e9,
            "c13_pa": 147.0e9,
            "c33_pa": 484.0e9,
            "c44_pa": 124.0e9,
            "c66_pa": 190.0e9,
            "crystal_rotation_so3": rot,
            "mechanical_damping": {
                "kind": "kelvin_voigt",
                "viscosity_voigt_pa_s": kv_visc
            }
        }
    }))
    .unwrap();
    let tet_updated = store
        .update_with_revision(
            &tet_saved.material.id,
            tet_update,
            tet_saved.material.revision,
        )
        .unwrap();
    let tet_pub = store
        .publish(MaterialVersionPublishRequest {
            material_id: tet_updated.material.id.clone(),
            base_revision: tet_updated.material.revision,
            family: "rutile".into(),
            version: "v1".into(),
            display_name: "Rutile v1".into(),
            source_project: None,
        })
        .unwrap();
    assert_eq!(
        tet_pub.published.source.properties.elastic_symmetry,
        Some(MaterialElasticSymmetry::Tetragonal4mmm)
    );

    // 3. Orthorhombic + Rayleigh
    let ortho_req: MaterialLibraryWriteRequest = serde_json::from_value(json!({
        "id": "custom:ortho_sub",
        "name": "Orthorhombic Crystal",
        "material_class": "elastic_solid",
        "properties": {
            "density_kg_m3": 3200.0,
            "elastic_symmetry": "orthorhombic",
            "c11_pa": 220.0e9,
            "c12_pa": 60.0e9,
            "c13_pa": 50.0e9,
            "c22_pa": 200.0e9,
            "c23_pa": 55.0e9,
            "c33_pa": 240.0e9,
            "c44_pa": 70.0e9,
            "c55_pa": 65.0e9,
            "c66_pa": 80.0e9,
            "mechanical_damping": {
                "kind": "rayleigh",
                "alpha_r_per_s": 120.0,
                "beta_r_s": 2.0e-12
            }
        }
    }))
    .unwrap();
    store.create_with_revision(ortho_req).unwrap();

    // 4. Anisotropic Voigt-21 + Combined damping + SO(3)
    let voigt_21 = [
        203.0e9, 53.0e9, 75.0e9, 9.0e9, 2.0e9, 0.0,
        203.0e9, 75.0e9, -9.0e9, 0.0, -1.5e9,
        245.0e9, 0.0, 0.0, 0.0,
        60.0e9, 0.0, 0.0,
        60.0e9, 9.0e9,
        75.0e9,
    ];
    let aniso_req: MaterialLibraryWriteRequest = serde_json::from_value(json!({
        "id": "custom:aniso_xtal",
        "name": "General Anisotropic",
        "material_class": "elastic_solid",
        "properties": {
            "density_kg_m3": 4647.0,
            "elastic_symmetry": "anisotropic",
            "voigt_21_pa": voigt_21,
            "crystal_rotation_so3": rot,
            "mechanical_damping": {
                "kind": "combined",
                "eta_m_per_s": 500.0,
                "viscosity_voigt_pa_s": kv_visc
            }
        }
    }))
    .unwrap();
    store.create_with_revision(aniso_req).unwrap();

    // 5. Conflicting damping rejected cleanly.
    let bad_conflict: MaterialLibraryWriteRequest = serde_json::from_value(json!({
        "id": "custom:bad_damping",
        "name": "Conflict",
        "material_class": "elastic_solid",
        "properties": {
            "density_kg_m3": 7080.0,
            "elastic_symmetry": "cubic",
            "c11_pa": 285.7e9,
            "c12_pa": 114.9e9,
            "c44_pa": 90.2e9,
            "mechanical_damping_eta_m_per_s": 2500.0,
            "mechanical_damping": {
                "kind": "rayleigh",
                "alpha_r_per_s": 10.0,
                "beta_r_s": 1.0e-12
            }
        }
    }))
    .unwrap();
    assert!(matches!(
        store.create_with_revision(bad_conflict),
        Err(MaterialLibraryError::Invalid(_))
    ));

    // Reopen SQLite DB from disk and verify lossless reload & IR validation of all entries.
    drop(store);
    let reopened = MaterialLibraryStore::open(&path).unwrap();
    assert_eq!(
        database_identity(&reopened.connection).unwrap(),
        (APPLICATION_ID, 2)
    );
    let catalog = reopened.list().unwrap();
    for id in [
        "custom:legacy_ggg",
        "custom:rutile_tet",
        "custom:ortho_sub",
        "custom:aniso_xtal",
    ] {
        let entry = catalog.entries.iter().find(|e| e.id == id).unwrap();
        let snapshot = entry.source_snapshot();
        fullmag_authoring::validate_material_mechanics_against_ir(
            entry.material_class,
            &snapshot.properties,
            "body",
        )
        .unwrap_or_else(|e| panic!("{id} IR validation failed: {e}"));
    }
    let aniso_reloaded = catalog
        .entries
        .iter()
        .find(|e| e.id == "custom:aniso_xtal")
        .unwrap();
    assert_eq!(aniso_reloaded.properties.voigt_21_pa, Some(voigt_21));
    assert_eq!(aniso_reloaded.properties.crystal_rotation_so3, Some(rot));
    assert_eq!(
        aniso_reloaded.properties.mechanical_damping,
        Some(MaterialMechanicalDamping::Combined {
            eta_m_per_s: 500.0,
            viscosity_voigt_pa_s: kv_visc,
        })
    );
}
