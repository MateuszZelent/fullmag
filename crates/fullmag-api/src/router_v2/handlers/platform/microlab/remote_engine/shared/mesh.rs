//! Freeze only typed, model-relative FEM inputs. Never send a local path or
//! reopen a client-selected source when resuming an interrupted transfer.
use super::*;

const LIMIT: u64 = 128 << 20;
const MAX_FILES: usize = 32;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Mesh {
    pub(super) name: String,
    pub(super) size: u64,
    pub(super) sha256: String,
}

impl Mesh {
    fn local_name(&self) -> String {
        format!(".fullmag-mesh-{}", self.sha256)
    }

    pub(super) fn load(&self, directory: &Path) -> Result<Vec<u8>, String> {
        if !frozen::digest(&self.sha256) || !(1..=LIMIT).contains(&self.size) {
            return Err("Invalid shared runner mesh identity.".into());
        }
        let bytes = read(directory, &self.local_name(), self.size)?;
        if bytes.len() as u64 != self.size || sha256_hex(&bytes) != self.sha256 {
            return Err("The captured mesh changed. The runner upload was stopped.".into());
        }
        Ok(bytes)
    }
}

#[cfg(unix)]
fn read(root: &Path, relative: &str, limit: u64) -> Result<Vec<u8>, String> {
    // Anchor at / so even parents of the session's asset directory are
    // opened one at a time without following symlinks.
    let path = root.join(relative);
    let rel = path
        .strip_prefix("/")
        .ok()
        .and_then(Path::to_str)
        .ok_or("Invalid mesh asset root.")?;
    delivery::read_beneath(Path::new("/"), rel, limit)
}

#[cfg(not(unix))]
fn read(_: &Path, _: &str, _: u64) -> Result<Vec<u8>, String> {
    Err("Shared runners require a Linux Fullmag client.".into())
}

pub(super) fn persist(directory: &Path, stages: &[HybridStageRunInput]) -> Result<(), String> {
    let mut saved = HashSet::new();
    for stage in stages {
        let Some(segment) = &stage.scene else {
            continue;
        };
        if segment.meshes.len() != stage.mesh_bytes.len() {
            return Err("Incomplete shared runner mesh capture.".into());
        }
        for (mesh, bytes) in segment.meshes.iter().zip(&stage.mesh_bytes) {
            if saved.insert(&mesh.sha256) {
                write_confined_output_atomic(directory, &mesh.local_name(), bytes)
                    .map_err(|_| "Cannot save the shared runner mesh checkpoint.")?;
            }
        }
    }
    Ok(())
}

#[derive(Default)]
pub(in super::super) struct MeshCapture {
    // Each segment uses the same scene geometry. Avoid rereading a mutable
    // input or retaining multiple copies when a hybrid study is split.
    known: HashMap<PathBuf, usize>,
    descriptors: Vec<Mesh>,
    data: Vec<Arc<Vec<u8>>>,
    size: u64,
}

enum Source<'a> {
    Volume,
    PinnedDomain(&'a str),
    ImportedGeometry(Option<&'a str>),
}

// Some runner versions reject all keys containing the word "shell". Only the
// default for a solid Woodpile may be omitted. Traverse the already validated
// CAD tree on a new capture, never the original document or a saved request.
fn omit_solid_woodpile_defaults(geometry: &mut Value) {
    match geometry {
        Value::Object(object) => {
            if object.get("geometry_kind").and_then(Value::as_str) == Some("Woodpile") {
                if let Some(params) = object
                    .get_mut("geometry_params")
                    .and_then(Value::as_object_mut)
                {
                    if params.get("shell_thickness").and_then(Value::as_f64) == Some(0.0) {
                        params.remove("shell_thickness");
                    }
                }
            }
            for child in object.values_mut() {
                omit_solid_woodpile_defaults(child);
            }
        }
        Value::Array(children) => {
            for child in children {
                omit_solid_woodpile_defaults(child);
            }
        }
        _ => {}
    }
}

impl MeshCapture {
    fn add(&mut self, root: &Path, relative: &str, name: String) -> Result<(), ApiError> {
        if self.descriptors.len() >= MAX_FILES {
            return Err(invalid("A shared study accepts up to 32 mesh files."));
        }
        let bytes = read(root, relative, LIMIT - self.size)
            .map_err(|_| invalid("Mesh or metadata is missing, unsafe or exceeds the shared runner limit of 128 MiB."))?;
        if bytes.is_empty() {
            return Err(invalid("An empty file cannot be used as a FEM mesh."));
        }
        self.size += bytes.len() as u64;
        self.descriptors.push(Mesh {
            name,
            size: bytes.len() as u64,
            sha256: sha256_hex(&bytes),
        });
        self.data.push(Arc::new(bytes));
        Ok(())
    }

    fn bind(
        &mut self,
        root: &Path,
        slot: &mut Value,
        source_kind: Source<'_>,
    ) -> Result<(), ApiError> {
        let source = slot
            .as_str()
            .ok_or_else(|| invalid("Expected a mesh source."))?;
        let path = Path::new(source);
        let relative = if path.is_absolute() {
            path.strip_prefix(root).ok()
        } else {
            Some(path)
        }
        .and_then(Path::to_str)
        .ok_or_else(|| invalid("Keep FEM meshes beside the model or in its subdirectories."))?;
        if relative.contains(['\\', ':'])
            || relative.split('/').any(|p| matches!(p, "" | "." | ".."))
        {
            return Err(invalid("Invalid FEM mesh asset path."));
        }
        let lower = relative.to_ascii_lowercase();
        if lower.ends_with(".stl") && !matches!(source_kind, Source::ImportedGeometry(_)) {
            return Err(invalid("An STL surface can only supply imported geometry."));
        }
        let index = if let Some(&i) = self.known.get(Path::new(relative)) {
            i
        } else {
            let suffix = ["fullmag-mesh", "mesh.json", "msh", "mphtxt", "npz", "stl"]
                .into_iter()
                .find(|s| lower.ends_with(&format!(".{s}")))
                .ok_or_else(|| {
                    invalid("Use a .fullmag-mesh, .mesh.json, .npz, .msh or .mphtxt mesh.")
                })?;
            let i = self.descriptors.len();
            let name = format!("mesh-{i}.{suffix}");
            self.add(root, relative, name.clone())?;
            if suffix == "stl" {
                fullmag_authoring::parse_stl_surface(&self.data[i]).map_err(invalid)?;
            }
            if matches!(suffix, "msh" | "mphtxt") {
                // Both importers require the hash-bound unit and marker map.
                self.add(
                    root,
                    &format!("{relative}.fullmag.json"),
                    format!("{name}.fullmag.json"),
                )?;
            }
            self.known.insert(relative.into(), i);
            i
        };
        let mesh = &self.descriptors[index];
        let valid = match source_kind {
            Source::PinnedDomain(sha) => sha == mesh.sha256 && mesh.name.ends_with(".fullmag-mesh"),
            Source::ImportedGeometry(Some(sha)) => {
                sha == mesh.sha256 && mesh.name.ends_with(".stl")
            }
            _ => true,
        };
        if !valid {
            return Err(invalid(
                "The FEM input does not match the saved SHA-256 reference.",
            ));
        }
        *slot = json!(mesh.name);
        Ok(())
    }

    pub(in super::super) fn freeze(
        &mut self,
        root: &Path,
        mut scene: Value,
        first: &str,
    ) -> Result<(Segment, Vec<Arc<Vec<u8>>>), ApiError> {
        let study = &mut scene["study"];
        if let Some(pinned) = study.get_mut("fem_domain_mesh").filter(|p| !p.is_null()) {
            let pin = pinned["sha256"]
                .as_str()
                .filter(|s| frozen::digest(s))
                .ok_or_else(|| invalid("Missing FEM mesh digest."))?
                .to_owned();
            self.bind(root, &mut pinned["source"], Source::PinnedDomain(&pin))?;
        }
        if let Some(shared) = study
            .get_mut("shared_domain_mesh_source")
            .filter(|p| !p.is_null())
        {
            if shared["kind"] == "explicit" {
                self.bind(root, &mut shared["source"], Source::Volume)?;
            } else if *shared != json!({"kind":"generated"}) {
                return Err(invalid("Invalid shared-domain mesh source."));
            }
        }
        for key in ["shared_domain_mesh", "mesh_defaults"] {
            for field in ["source", "domain_mesh_source"] {
                if let Some(source) = study
                    .get_mut(key)
                    .and_then(|v| v.get_mut(field))
                    .filter(|p| !p.is_null())
                {
                    self.bind(root, source, Source::Volume)?;
                }
            }
        }
        if let Some(objects) = scene.get_mut("objects").and_then(Value::as_array_mut) {
            for object in objects {
                if object["geometry"]["geometry_kind"] == "ImportedGeometry" {
                    let geometry = &mut object["geometry"];
                    // The project's archive path has no meaning in /work. Replace
                    // the validated reference with an equally pinned runner input.
                    let asset = geometry
                        .as_object_mut()
                        .and_then(|v| v.remove("source_asset"))
                        .filter(|value| !value.is_null())
                        .map(
                            serde_json::from_value::<
                                fullmag_authoring::SceneImportedGeometryAssetRef,
                            >,
                        )
                        .transpose()
                        .map_err(|_| invalid("Invalid STL asset identity."))?;
                    if let Some(reference) = &asset {
                        reference.validate().map_err(invalid)?;
                    }
                    let pin = asset
                        .as_ref()
                        .map(|reference| reference.content_sha256.as_str());
                    self.bind(
                        root,
                        &mut geometry["geometry_params"]["source"],
                        Source::ImportedGeometry(pin),
                    )?;
                }
                for key in ["object_mesh", "mesh_override"] {
                    if let Some(source) = object
                        .get_mut(key)
                        .and_then(|v| v.get_mut("source"))
                        .filter(|p| !p.is_null())
                    {
                        self.bind(root, source, Source::Volume)?;
                    }
                }
            }
        }
        let mut segment = Segment::new(scene, first)?;
        if let Some(objects) = segment
            .scene
            .get_mut("objects")
            .and_then(Value::as_array_mut)
        {
            for object in objects {
                if let Some(geometry) = object.get_mut("geometry") {
                    omit_solid_woodpile_defaults(geometry);
                }
            }
        }
        if !self.descriptors.is_empty() && segment.execution["method"] != "fem" {
            return Err(invalid("File-backed meshes require a FEM study."));
        }
        segment.meshes.clone_from(&self.descriptors);
        Ok((segment, self.data.clone()))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn scene(source: &str) -> Value {
        json!({"version":"scene.v2", "revision":1,
            "study":{"requested_backend":"fem","requested_device":"auto","requested_precision":"double",
                "stages":[{"kind":"eigenmodes","stage_id":"modes"}]},
            "objects":[{"object_mesh":{"source":source}}]})
    }

    #[test]
    fn default_mesh_sources_are_captured_once_and_never_sent_as_local_paths() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("tetra.mesh.json"), b"volume").unwrap();
        let mut input = scene("unused");
        input["objects"] = json!([]);
        for key in ["mesh_defaults", "shared_domain_mesh"] {
            input["study"][key] = json!({"source": root.join("tetra.mesh.json")});
        }
        let (segment, bytes) = MeshCapture::default()
            .freeze(root, input.clone(), "modes")
            .unwrap();
        assert_eq!(bytes.len(), 1);
        assert_eq!(segment.meshes[0].sha256, sha256_hex(b"volume"));
        for key in ["mesh_defaults", "shared_domain_mesh"] {
            assert_eq!(segment.scene["study"][key]["source"], "mesh-0.mesh.json");
            let mut invalid = input.clone();
            invalid["study"][key]["source"] = json!("../outside.mesh.json");
            assert!(MeshCapture::default().freeze(root, invalid, "modes").is_err());
        }
    }

    #[test]
    fn new_runner_inputs_omit_only_solid_woodpile_defaults() {
        let temp = tempfile::tempdir().unwrap();
        let mut input = scene("unused");
        input["objects"] = json!([{"geometry":{
            "geometry_kind":"Difference", "geometry_params":{
                "base":{"geometry_kind":"Woodpile","geometry_params":{"shell_thickness":0.0}},
                "tool":{"geometry_kind":"Woodpile","geometry_params":{"shell_thickness":3e-9}}
            }
        }}]);
        let base = "/objects/0/geometry/geometry_params/base/geometry_params";
        let mut expected = input.clone();
        *expected.pointer_mut(base).unwrap() = json!({});
        let (frozen, _) = MeshCapture::default()
            .freeze(temp.path(), input.clone(), "modes")
            .unwrap();
        assert_eq!(frozen.scene["objects"], expected["objects"]);
        assert_eq!(
            frozen.digest(),
            Segment::new(expected, "modes").unwrap().digest()
        );
        // Rehydrating an existing journal must keep its original bytes and identity.
        let saved = Segment::new(input.clone(), "modes").unwrap();
        assert_eq!(saved.scene["objects"], input["objects"]);
        assert_ne!(saved.digest(), frozen.digest());
        let spec = |scene: &Value| {
            fullmag_ir::WoodpileSpecIR::from_parameters(scene.pointer(base).unwrap()).unwrap()
        };
        assert_eq!(spec(&saved.scene), spec(&frozen.scene));
        input.pointer_mut(base).unwrap()["shell_thickness"] = json!(false);
        assert!(MeshCapture::default()
            .freeze(temp.path(), input, "modes")
            .is_err());
    }

    #[test]
    fn captured_mesh_is_private_deduplicated_and_checked_on_resume() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = root.join("domain.fullmag-mesh");
        let data = vec![45u8; (4 << 20) + 1];
        fs::write(&path, &data).unwrap();
        let mut original = scene("domain.fullmag-mesh");
        original["study"]["fem_domain_mesh"] = json!({
            "source":path, "sha256":sha256_hex(&data), "build_requested":false
        });
        original["objects"][0]["geometry"] = json!({
            "geometry_kind": "ImportedGeometry",
            "geometry_params": {"source":"domain.fullmag-mesh"}
        });
        let mut capture = MeshCapture::default();
        let (segment, bytes) = capture.freeze(root, original.clone(), "modes").unwrap();
        assert_eq!(segment.meshes.len(), 1);
        assert_eq!(
            segment.scene["study"]["fem_domain_mesh"]["source"],
            "mesh-0.fullmag-mesh"
        );
        assert_eq!(
            segment.scene["objects"][0]["object_mesh"]["source"],
            "mesh-0.fullmag-mesh"
        );
        assert!(!segment.scene.to_string().contains("domain.fullmag-mesh"));
        assert_eq!(bytes[0].as_slice(), data.as_slice());
        let hash = segment.digest();
        let mut stage: HybridStageRunInput = serde_json::from_value(json!({
            "stage_id":"modes", "stage_kind":"eigenmodes", "label":"Modes", "script_source":""
        }))
        .unwrap();
        stage.scene = Some(segment.clone());
        stage.mesh_bytes = bytes;
        persist(root, &[stage]).unwrap();
        fs::write(&path, b"changed").unwrap();
        assert_eq!(
            capture
                .freeze(root, original.clone(), "modes")
                .unwrap()
                .0
                .digest(),
            hash
        );
        assert!(MeshCapture::default()
            .freeze(root, original, "modes")
            .is_err());
        let mesh = &segment.meshes[0];
        assert_eq!(mesh.load(root).unwrap(), data);
        fs::write(root.join(mesh.local_name()), vec![46u8; data.len()]).unwrap();
        assert!(mesh.load(root).is_err());
        let mut altered = segment;
        altered.meshes[0].sha256 = "f".repeat(64);
        assert_ne!(altered.digest(), hash);
    }

    #[test]
    fn imported_stl_is_bound_to_the_project_digest_and_has_no_archive_path() {
        let temp = tempfile::tempdir().unwrap();
        let data = b"solid body\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid body\n";
        fs::write(temp.path().join("body.stl"), data).unwrap();
        let mut input = scene("body.stl");
        assert!(MeshCapture::default()
            .freeze(temp.path(), input.clone(), "modes")
            .is_err());
        input["objects"][0] = json!({"geometry":{
            "geometry_kind":"ImportedGeometry", "geometry_params":{"source":"body.stl"},
            "source_asset":{"asset_id":"body", "content_sha256":sha256_hex(data), "archive_path":"project/assets/body.stl"}
        }});
        let (segment, _) = MeshCapture::default()
            .freeze(temp.path(), input.clone(), "modes")
            .unwrap();
        let geometry = &segment.scene["objects"][0]["geometry"];
        assert!(geometry.get("source_asset").is_none());
        assert_eq!(geometry["geometry_params"]["source"], "mesh-0.stl");
        assert_eq!(segment.meshes[0].sha256, sha256_hex(data));
        input["objects"][0]["geometry"]["source_asset"]["content_sha256"] = json!("f".repeat(64));
        assert!(MeshCapture::default()
            .freeze(temp.path(), input, "modes")
            .is_err());
    }

    #[test]
    fn confines_mesh_files_and_requires_import_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("input.msh"), b"gmsh").unwrap();
        symlink(root.join("input.msh"), root.join("link.npz")).unwrap();
        symlink(root, root.join("other")).unwrap();
        for path in [
            "../outside.npz",
            "/etc/private.npz",
            "link.npz",
            "other/input.msh",
            "source.py",
            "input.msh",
        ] {
            assert!(MeshCapture::default()
                .freeze(root, scene(path), "modes")
                .is_err());
        }
        fs::write(root.join("input.msh.fullmag.json"), b"{}").unwrap();
        let (segment, _) = MeshCapture::default()
            .freeze(root, scene("input.msh"), "modes")
            .unwrap();
        assert_eq!(segment.meshes[0].name, "mesh-0.msh");
        assert_eq!(segment.meshes[1].name, "mesh-0.msh.fullmag.json");
    }
}
