use anyhow::{anyhow, bail, Context, Result};
use fullmag_ir::{BackendPlanIR, ExecutionPlanIR};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::ops::{Range, RangeInclusive};
use std::time::{Duration, Instant};

use crate::control_room::api_base_url;
use crate::live_workspace::LocalLiveWorkspace;

const DEV_SMOKE_TIMEOUT: Duration = Duration::from_secs(20);
const DEV_SMOKE_POLL_INTERVAL: Duration = Duration::from_millis(200);
const FMMT_HEADER_LEN: usize = 32;
const FMMT_V2_HEADER_LEN: usize = 64;
const FMMT_KIND_F64_U32: u8 = 1;

#[derive(Debug, Deserialize)]
struct MeshSummaryResource {
    revision: Option<u64>,
    mesh_summary: Option<MeshSummaryPayload>,
}

#[derive(Debug, Deserialize)]
struct MeshSummaryPayload {
    mesh_id: Option<String>,
    generation_id: Option<String>,
    domain_mesh_mode: Option<String>,
    node_count: usize,
    element_count: usize,
    boundary_face_count: usize,
}

#[derive(Debug, Deserialize)]
struct MeshActiveBuildResource {
    mesh_pipeline_status: Option<Vec<serde_json::Value>>,
}

#[derive(Debug, Deserialize)]
struct MeshTopologyCounts {
    node_count: u32,
    element_count: u32,
    boundary_face_count: u32,
}

#[derive(Debug, Default, Deserialize)]
struct MeshSharedDomainManifestResource {
    revision: Option<u64>,
    topology_schema_version: Option<u8>,
    topology_fingerprint: Option<String>,
    topology_counts: Option<MeshTopologyCounts>,
    mesh_name: String,
    mesh_id: String,
    generation_id: Option<String>,
    domain_mesh_mode: Option<String>,
    object_segments: Vec<MeshObjectSegmentResource>,
    mesh_parts: Vec<MeshPartResource>,
}

#[derive(Debug, Deserialize)]
struct MeshObjectSegmentResource {
    object_id: String,
    node_count: u32,
    element_count: u32,
    boundary_face_count: u32,
}

#[derive(Debug, Deserialize)]
struct MeshPartResource {
    id: String,
    role: String,
    object_id: Option<String>,
    #[serde(default)]
    node_count: u32,
    #[serde(default)]
    element_count: u32,
    #[serde(default)]
    boundary_face_count: u32,
}

#[derive(Debug, Deserialize)]
struct AuthoringSceneResource {
    objects: Vec<SceneObjectResource>,
}

#[derive(Debug, Deserialize)]
struct SceneObjectResource {
    id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FmmtHeader {
    version: u8,
    node_count: u32,
    element_count: u32,
    boundary_face_count: u32,
    element_marker_count: u32,
    boundary_marker_count: u32,
    cell_type_counts: [u32; 4],
}

pub(crate) fn run_post_materialization_dev_smoke_tests(
    session_id: &str,
    execution_plan: &ExecutionPlanIR,
    live_workspace: &LocalLiveWorkspace,
) -> Result<()> {
    if !matches!(
        execution_plan.backend_plan,
        BackendPlanIR::Fem(_) | BackendPlanIR::FemEigen(_)
    ) {
        return Ok(());
    }

    live_workspace.push_log("system", "Running dev mesh API smoke test");
    eprintln!(
        "[fullmag][dev] running mesh API smoke test for session {}",
        session_id
    );

    let smoke_result = run_mesh_api_smoke_test(&execution_plan.backend_plan);
    match smoke_result {
        Ok(summary) => {
            let message = format!("Dev mesh API smoke test passed: {summary}");
            eprintln!("[fullmag][dev] {message}");
            live_workspace.push_log("info", message);
            Ok(())
        }
        Err(error) => {
            let message = format!("Dev mesh API smoke test failed: {error:#}");
            eprintln!("[fullmag][dev][FAIL] {message}");
            live_workspace.push_log("error", message);
            Err(error)
        }
    }
}

fn run_mesh_api_smoke_test(plan: &BackendPlanIR) -> Result<String> {
    let scene = wait_for_json_resource::<AuthoringSceneResource, _>(
        "/v2/sessions/current/model/scene",
        "authoring scene",
        |scene| !scene.objects.is_empty(),
    )?;
    let summary = wait_for_json_resource::<MeshSummaryResource, _>(
        "/v2/sessions/current/meshing/summary",
        "mesh summary",
        |summary| {
            summary.mesh_summary.as_ref().is_some_and(|mesh_summary| {
                mesh_summary.node_count > 0 && mesh_summary.element_count > 0
            })
        },
    )?;
    let active_build = wait_for_json_resource::<MeshActiveBuildResource, _>(
        "/v2/sessions/current/meshing/builds/current",
        "mesh active build",
        |active_build| {
            active_build
                .mesh_pipeline_status
                .as_ref()
                .is_some_and(|stages| !stages.is_empty())
        },
    )?;
    let manifest = wait_for_json_resource::<MeshSharedDomainManifestResource, _>(
        "/v2/sessions/current/meshing/meshes/shared-domain/manifest",
        "mesh shared-domain manifest",
        |manifest| !manifest.object_segments.is_empty(),
    )?;
    let summary_mesh = summary
        .mesh_summary
        .as_ref()
        .ok_or_else(|| anyhow!("mesh summary missing after readiness wait"))?;
    // The FMMT bytes do not carry a generation. Bind the live publication to
    // the same identity as StageFemMeshAsset, without cloning its mesh payload.
    let generation = match plan {
        BackendPlanIR::Fem(plan) if plan.mesh.quadratic_geometry.is_some() => {
            Some(fullmag_runner::fem_plan_mesh_generation_id(plan))
        }
        BackendPlanIR::FemEigen(plan) if plan.mesh.quadratic_geometry.is_some() => {
            Some(fullmag_runner::fem_eigen_mesh_generation_id(plan))
        }
        _ => None,
    };
    validate_quadratic_publication(
        &manifest,
        summary_mesh,
        summary.revision,
        generation.as_deref(),
    )?;
    let shared_header = wait_for_topology(
        "/v2/sessions/current/meshing/meshes/shared-domain/topology",
        "mesh shared-domain topology",
        &manifest,
        None,
    )?;

    let scene_object_ids = scene
        .objects
        .iter()
        .map(|entry| entry.id.clone())
        .collect::<BTreeSet<_>>();
    let object_id = resolve_smoke_object_id(&scene_object_ids, &manifest)?;

    let object_header = wait_for_topology(
        &format!("/v2/sessions/current/meshing/meshes/objects/{object_id}/topology"),
        "mesh object topology",
        &manifest,
        Some(&object_id),
    )?;

    if shared_header.node_count == 0 || shared_header.element_count == 0 {
        bail!(
            "shared-domain FMMT payload is empty (nodes={}, elements={})",
            shared_header.node_count,
            shared_header.element_count
        );
    }
    if summary_mesh.boundary_face_count > 0 && shared_header.boundary_face_count == 0 {
        bail!(
            "mesh summary advertises {} boundary faces but shared-domain FMMT payload has none",
            summary_mesh.boundary_face_count
        );
    }
    if object_header.node_count == 0 || object_header.element_count == 0 {
        bail!(
            "object FMMT payload is empty for {} (nodes={}, elements={})",
            object_id,
            object_header.node_count,
            object_header.element_count
        );
    }
    if object_header.node_count > shared_header.node_count
        || object_header.element_count > shared_header.element_count
    {
        bail!(
            "object topology {} is larger than shared-domain topology (object: {} nodes/{} elements, shared: {} nodes/{} elements)",
            object_id,
            object_header.node_count,
            object_header.element_count,
            shared_header.node_count,
            shared_header.element_count
        );
    }
    if object_header.version != shared_header.version {
        bail!(
            "object topology {} uses FMMT v{} but shared-domain topology uses FMMT v{}",
            object_id,
            object_header.version,
            shared_header.version
        );
    }
    for (label, (object_count, shared_count)) in
        ["tet4", "prism6", "pyramid5", "hex8"].into_iter().zip(
            object_header
                .cell_type_counts
                .into_iter()
                .zip(shared_header.cell_type_counts),
        )
    {
        if object_count > shared_count {
            bail!(
                "object topology {} has more {} cells than shared-domain topology (object={}, shared={})",
                object_id,
                label,
                object_count,
                shared_count
            );
        }
    }

    let expects_airbox = manifest.domain_mesh_mode.as_deref()
        == Some("shared_domain_mesh_with_air")
        || summary_mesh.domain_mesh_mode.as_deref() == Some("shared_domain_mesh_with_air");
    let has_airbox = manifest.mesh_parts.iter().any(|part| part.role == "air");
    if expects_airbox && !has_airbox {
        bail!(
            "shared-domain mesh manifest declares air-enabled meshing but exposes no air mesh part"
        );
    }

    validate_smoke_object_membership(&manifest, &object_id)?;

    let pipeline_stage_count = active_build
        .mesh_pipeline_status
        .as_ref()
        .map(|stages| stages.len())
        .unwrap_or(0);
    Ok(format_mesh_api_smoke_summary(
        &manifest,
        summary_mesh,
        &object_id,
        shared_header,
        object_header,
        pipeline_stage_count,
    ))
}

fn format_mesh_api_smoke_summary(
    manifest: &MeshSharedDomainManifestResource,
    summary_mesh: &MeshSummaryPayload,
    object_id: &str,
    shared_header: FmmtHeader,
    object_header: FmmtHeader,
    pipeline_stage_count: usize,
) -> String {
    let generation_id = manifest
        .generation_id
        .as_deref()
        .or(summary_mesh.generation_id.as_deref())
        .or(summary_mesh.mesh_id.as_deref())
        .unwrap_or("unknown");
    let airbox = manifest
        .mesh_parts
        .iter()
        .find(|part| part.role == "air")
        .map(format_mesh_part_counts)
        .unwrap_or_else(|| "absent".to_string());

    format!(
        "mesh_name={} mesh_id={} generation_id={} object_id={} airbox={} ferromagnet={}:{}n/{}e/{}bf shared={}n/{}e/{}bf pipeline_stages={}",
        manifest.mesh_name,
        manifest.mesh_id,
        generation_id,
        object_id,
        airbox,
        object_id,
        object_header.node_count,
        object_header.element_count,
        object_header.boundary_face_count,
        shared_header.node_count,
        shared_header.element_count,
        shared_header.boundary_face_count,
        pipeline_stage_count,
    )
}

fn format_mesh_part_counts(part: &MeshPartResource) -> String {
    format!(
        "{}:{}n/{}e/{}bf",
        part.id, part.node_count, part.element_count, part.boundary_face_count
    )
}

fn validate_smoke_object_membership(
    manifest: &MeshSharedDomainManifestResource,
    object_id: &str,
) -> Result<()> {
    // Match subset_object_mesh: named parts own membership. Diagnostic segments
    // can still carry legacy magnet names distinct from the stable object ID.
    let mut found = false;
    for part in manifest.mesh_parts.iter().filter(|part| {
        part.role == "magnetic_object" && part.object_id.as_deref() == Some(object_id)
    }) {
        if part.node_count == 0 || part.element_count == 0 {
            bail!("shared-domain magnetic part {} for {object_id} is empty", part.id);
        }
        found = true;
    }
    if found {
        return Ok(());
    }
    let object_segment = manifest
        .object_segments
        .iter()
        .find(|segment| segment.object_id == object_id)
        .ok_or_else(|| anyhow!("shared-domain manifest missing object segment for {object_id}"))?;
    if object_segment.node_count == 0 || object_segment.element_count == 0 {
        bail!(
            "shared-domain manifest segment for {} is empty (nodes={}, elements={}, boundary_faces={})",
            object_id,
            object_segment.node_count,
            object_segment.element_count,
            object_segment.boundary_face_count
        );
    }

    Ok(())
}

fn resolve_smoke_object_id(
    scene_object_ids: &BTreeSet<String>,
    manifest: &MeshSharedDomainManifestResource,
) -> Result<String> {
    if let Some(object_id) = manifest
        .mesh_parts
        .iter()
        .filter(|part| part.role == "magnetic_object")
        .filter_map(|part| part.object_id.as_ref())
        .find(|object_id| scene_object_ids.contains(*object_id))
    {
        return Ok(object_id.clone());
    }
    if let Some(object_id) = manifest
        .object_segments
        .iter()
        .map(|segment| &segment.object_id)
        .find(|object_id| scene_object_ids.contains(*object_id))
    {
        return Ok(object_id.clone());
    }
    bail!("mesh manifest exposes no magnetic object that matches the canonical authoring scene");
}

fn wait_for_json_resource<T, F>(path: &str, label: &str, ready: F) -> Result<T>
where
    T: DeserializeOwned,
    F: Fn(&T) -> bool,
{
    let deadline = Instant::now() + DEV_SMOKE_TIMEOUT;
    let url = format!("{}{}", api_base_url(), path);
    let mut last_error: Option<anyhow::Error> = None;

    while Instant::now() < deadline {
        match crate::control_room::send_verified_api_request(
            "GET",
            &url,
            &[],
            None,
            None,
            Duration::from_secs(20),
            crate::control_room::DEFAULT_MAX_API_RESPONSE_BYTES,
        ) {
            Ok(response) => {
                if response.status == 404 || response.status == 204 {
                    last_error = Some(anyhow!("{label} not ready yet ({})", response.status));
                } else {
                    match response.error_for_status() {
                        Ok(()) => match response.json::<T>() {
                            Ok(parsed) if ready(&parsed) => return Ok(parsed),
                            Ok(_) => {
                                last_error = Some(anyhow!(
                                    "{label} responded but readiness invariant failed"
                                ));
                            }
                            Err(error) => {
                                last_error = Some(error);
                            }
                        },
                        Err(error) => {
                            last_error = Some(error);
                        }
                    }
                }
            }
            Err(error) => {
                last_error = Some(error);
            }
        }
        std::thread::sleep(DEV_SMOKE_POLL_INTERVAL);
    }

    Err(last_error.unwrap_or_else(|| anyhow!("timed out waiting for {label} ({url})")))
        .with_context(|| format!("timed out waiting for {label}"))
}

fn validate_quadratic_publication(
    manifest: &MeshSharedDomainManifestResource,
    summary: &MeshSummaryPayload,
    summary_revision: Option<u64>,
    plan_generation: Option<&str>,
) -> Result<()> {
    if plan_generation.is_none() && manifest.topology_schema_version != Some(3) {
        return Ok(());
    }
    let generation = plan_generation.context("unexpected quadratic mesh in live manifest")?;
    if manifest.topology_schema_version != Some(3)
        || manifest.generation_id.as_deref() != Some(generation)
        || manifest.mesh_id != format!("{}:{generation}", manifest.mesh_name)
    {
        bail!("FMMT v3 manifest does not match planned mesh generation {generation}");
    }
    if summary_revision.is_none() || summary_revision != manifest.revision {
        bail!("FMMT v3 summary and manifest have inconsistent mesh revisions");
    }
    let counts = manifest
        .topology_counts
        .as_ref()
        .context("FMMT v3 manifest missing topology counts")?;
    if counts.node_count as usize != summary.node_count
        || counts.element_count as usize != summary.element_count
        || counts.boundary_face_count as usize != summary.boundary_face_count
    {
        bail!("FMMT v3 summary and manifest topology counts disagree");
    }
    // current_fem_mesh_workspace still writes this display key to both
    // summary IDs. It is not authoritative, even for equal-sized meshes.
    let display_key = format!(
        "{}:{}:{}",
        manifest.mesh_name, summary.node_count, summary.element_count
    );
    for (id, canonical) in [
        (summary.mesh_id.as_deref(), manifest.mesh_id.as_str()),
        (summary.generation_id.as_deref(), generation),
    ] {
        if id.is_some_and(|id| id != canonical && id != display_key.as_str()) {
            bail!("FMMT v3 summary is for a different mesh generation");
        }
    }
    Ok(())
}

fn validate_topology_response(
    header: &FmmtHeader,
    manifest: &MeshSharedDomainManifestResource,
    object_id: Option<&str>,
    response_generation: Option<&str>,
    topology_hash: Option<&str>,
    etag: Option<&str>,
) -> Result<()> {
    if header.version != 3 && manifest.topology_schema_version != Some(3) {
        return Ok(());
    }
    if header.version != 3 || manifest.topology_schema_version != Some(3) {
        bail!("FMMT v3 topology version does not match the shared manifest");
    }
    let generation = manifest
        .generation_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .context("FMMT v3 missing mesh generation")?;
    if response_generation != Some(generation) {
        bail!("FMMT v3 missing or stale domain generation header, expected {generation}");
    }
    let revision = manifest.revision.context("FMMT v3 missing mesh revision")?;
    let hash = topology_hash.context("FMMT v3 missing mesh topology hash")?;
    if !hash.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    }) {
        bail!("FMMT v3 invalid topology hash");
    }
    // Object subsets have a different hash, but the same parent generation
    // and revision. The API includes all three in the representation ETag.
    let scope = if let Some(id) = object_id {
        format!("mesh-object-topology:{id}")
    } else {
        if Some(hash) != manifest.topology_fingerprint.as_deref() {
            bail!("FMMT v3 shared topology hash differs from the manifest");
        }
        let counts = manifest
            .topology_counts
            .as_ref()
            .context("FMMT v3 manifest missing topology counts")?;
        if counts.node_count != header.node_count
            || counts.element_count != header.element_count
            || counts.boundary_face_count != header.boundary_face_count
        {
            bail!("FMMT v3 shared topology counts differ from the manifest");
        }
        "mesh-shared-domain-topology".to_owned()
    };
    let token = format!("fmmt3:{scope}:{generation}:{hash}:{revision}");
    let expected = format!("\"{}\"", token.replace('\\', "\\\\").replace('"', "\\\""));
    if etag != Some(expected.as_str()) {
        bail!("FMMT v3 {scope} ETag does not match generation {generation} revision {revision}");
    }
    Ok(())
}

fn wait_for_topology(
    path: &str,
    label: &str,
    manifest: &MeshSharedDomainManifestResource,
    object_id: Option<&str>,
) -> Result<FmmtHeader> {
    let deadline = Instant::now() + DEV_SMOKE_TIMEOUT;
    let url = format!("{}{}", api_base_url(), path);
    let mut last_error: Option<anyhow::Error> = None;

    while Instant::now() < deadline {
        match crate::control_room::send_verified_api_request(
            "GET",
            &url,
            &[],
            None,
            None,
            Duration::from_secs(20),
            crate::control_room::DEFAULT_MAX_API_RESPONSE_BYTES,
        ) {
            Ok(response) => {
                if response.status == 404 || response.status == 204 {
                    last_error = Some(anyhow!("{label} not ready yet ({})", response.status));
                } else {
                    match response.error_for_status() {
                        Ok(()) => {
                            if !response.body.is_empty() {
                                let header = parse_fmmt_header(&response.body)
                                    .with_context(|| format!("invalid {label}"))?;
                                validate_topology_response(
                                    &header,
                                    manifest,
                                    object_id,
                                    response.header("x-fullmag-domain-generation-id"),
                                    response.header("x-fullmag-mesh-topology-hash"),
                                    response.header("etag"),
                                )
                                .with_context(|| format!("invalid {label} identity"))?;
                                return Ok(header);
                            }
                            last_error =
                                Some(anyhow!("{label} responded with an empty binary payload"));
                        }
                        Err(error) => {
                            last_error = Some(error);
                        }
                    }
                }
            }
            Err(error) => {
                last_error = Some(error);
            }
        }
        std::thread::sleep(DEV_SMOKE_POLL_INTERVAL);
    }

    Err(last_error.unwrap_or_else(|| anyhow!("timed out waiting for {label} ({url})")))
        .with_context(|| format!("timed out waiting for {label}"))
}

fn parse_fmmt_header(bytes: &[u8]) -> Result<FmmtHeader> {
    if bytes.len() < FMMT_HEADER_LEN {
        bail!(
            "FMMT buffer too short: got {} bytes, need at least {}",
            bytes.len(),
            FMMT_HEADER_LEN
        );
    }
    if &bytes[0..4] != b"FMMT" {
        bail!("invalid FMMT magic in mesh topology payload");
    }
    if bytes[5] != FMMT_KIND_F64_U32 {
        bail!("unsupported FMMT topology kind {}", bytes[5]);
    }

    match bytes[4] {
        1 => parse_fmmt_v1_header(bytes),
        2 | 3 => parse_fmmt_csr_header(bytes),
        version => bail!("unsupported FMMT version {version}"),
    }
}

fn parse_fmmt_v1_header(bytes: &[u8]) -> Result<FmmtHeader> {
    let node_count = u32::from_le_bytes(bytes[8..12].try_into().expect("slice length"));
    let element_count = u32::from_le_bytes(bytes[12..16].try_into().expect("slice length"));
    let boundary_face_count = u32::from_le_bytes(bytes[16..20].try_into().expect("slice length"));
    let element_marker_count = u32::from_le_bytes(bytes[20..24].try_into().expect("slice length"));
    let boundary_marker_count = u32::from_le_bytes(bytes[24..28].try_into().expect("slice length"));
    let expected_len = FMMT_HEADER_LEN as u64
        + u64::from(node_count) * 24
        + u64::from(element_count) * 16
        + u64::from(boundary_face_count) * 12
        + u64::from(element_marker_count) * 4
        + u64::from(boundary_marker_count) * 4;
    if bytes.len() as u64 != expected_len {
        bail!(
            "FMMT byte-length mismatch: expected {}, got {}",
            expected_len,
            bytes.len()
        );
    }

    Ok(FmmtHeader {
        version: 1,
        node_count,
        element_count,
        boundary_face_count,
        element_marker_count,
        boundary_marker_count,
        cell_type_counts: [element_count, 0, 0, 0],
    })
}

fn parse_fmmt_csr_header(bytes: &[u8]) -> Result<FmmtHeader> {
    let version = bytes[4];
    if bytes.len() < FMMT_V2_HEADER_LEN {
        bail!(
            "FMMT v{version} buffer too short: got {} bytes, need at least {}",
            bytes.len(),
            FMMT_V2_HEADER_LEN
        );
    }

    let node_count = read_u32(bytes, 8);
    let element_count = read_u32(bytes, 12);
    let boundary_face_count = read_u32(bytes, 16);
    let cell_connectivity_count = read_u32(bytes, 20);
    let facet_connectivity_count = read_u32(bytes, 24);
    let element_marker_count = read_u32(bytes, 28);
    let boundary_marker_count = read_u32(bytes, 32);
    let header_len = read_u32(bytes, 36) as usize;
    let cell_ordinal_count = read_u32(bytes, 40);
    let facet_ordinal_count = read_u32(bytes, 44);
    for (label, count, expected) in [
        ("cell", cell_ordinal_count, element_count),
        ("facet", facet_ordinal_count, boundary_face_count),
    ] {
        if count != 0 && count != expected {
            bail!("FMMT v{version} {label} global ordinal count must be zero or {expected}, got {count}");
        }
    }
    if header_len != FMMT_V2_HEADER_LEN || !header_len.is_multiple_of(8) {
        bail!(
            "FMMT v{version} header length must be {} and 8-byte aligned, got {}",
            FMMT_V2_HEADER_LEN,
            header_len
        );
    }
    if element_marker_count != 0 && element_marker_count != element_count {
        bail!(
            "FMMT v{version} cell marker count must be zero or {}, got {}",
            element_count,
            element_marker_count
        );
    }
    if boundary_marker_count != 0 && boundary_marker_count != boundary_face_count {
        bail!(
            "FMMT v{version} facet marker count must be zero or {}, got {}",
            boundary_face_count,
            boundary_marker_count
        );
    }

    let position_count = (node_count as usize)
        .checked_mul(3)
        .ok_or_else(|| anyhow!("FMMT v{version} position count overflow"))?;
    let cell_offset_count = (element_count as usize)
        .checked_add(1)
        .ok_or_else(|| anyhow!("FMMT v{version} cell offset count overflow"))?;
    let facet_offset_count = (boundary_face_count as usize)
        .checked_add(1)
        .ok_or_else(|| anyhow!("FMMT v{version} facet offset count overflow"))?;
    let mut offset = header_len;
    let positions = fmmt_v2_section(&mut offset, position_count, 8, "positions")?;
    let cell_types = fmmt_v2_section(&mut offset, element_count as usize, 4, "cell types")?;
    let cell_offsets = fmmt_v2_section(&mut offset, cell_offset_count, 4, "cell offsets")?;
    let cell_nodes = fmmt_v2_section(
        &mut offset,
        cell_connectivity_count as usize,
        4,
        "cell connectivity",
    )?;
    let facet_types = fmmt_v2_section(&mut offset, boundary_face_count as usize, 4, "facet types")?;
    let facet_roles = fmmt_v2_section(&mut offset, boundary_face_count as usize, 4, "facet roles")?;
    let facet_offsets = fmmt_v2_section(&mut offset, facet_offset_count, 4, "facet offsets")?;
    let facet_nodes = fmmt_v2_section(
        &mut offset,
        facet_connectivity_count as usize,
        4,
        "facet connectivity",
    )?;
    let _cell_markers = fmmt_v2_section(
        &mut offset,
        element_marker_count as usize,
        4,
        "cell markers",
    )?;
    let _facet_markers = fmmt_v2_section(
        &mut offset,
        boundary_marker_count as usize,
        4,
        "facet markers",
    )?;
    // Optional stable identities follow the markers in the API's v2 layout.
    // Absent sections do not introduce alignment padding.
    for (label, count) in [
        ("cell global ordinals", cell_ordinal_count),
        ("facet global ordinals", facet_ordinal_count),
    ] {
        if count != 0 {
            fmmt_v2_section(&mut offset, count as usize, 8, label)?;
        }
    }
    // V3 retains the full v2 layout including optional global ordinals.
    // Prove the exact aligned length before any indexing or scratch allocation.
    let geometry = if version == 3 {
        let edges = read_u32(bytes, 48);
        if bytes[6..8] != [0; 2] || bytes[52..64] != [0; 12] {
            bail!("FMMT v3 nonzero flags or reserved header bytes");
        }
        if node_count < 4
            || edges < 6
            || u64::from(edges) > 6 * u64::from(element_count)
            || u64::from(boundary_face_count) > 4 * u64::from(element_count)
            || node_count.checked_add(edges).is_none()
            || element_count.checked_mul(4) != Some(cell_connectivity_count)
            || boundary_face_count.checked_mul(3) != Some(facet_connectivity_count)
        {
            bail!("FMMT v3 inconsistent Tet4/Tri3 connectivity or geometry edge count");
        }
        Some((
            fmmt_v2_section(&mut offset, edges as usize, 8, "geometry edges")?,
            fmmt_v2_section(&mut offset, edges as usize, 24, "geometry points")?,
        ))
    } else {
        None
    };
    if bytes.len() != offset {
        bail!(
            "FMMT byte-length mismatch: expected {}, got {}",
            offset,
            bytes.len()
        );
    }

    validate_fmmt_v2_positions(bytes, &positions)?;
    let counts = validate_fmmt_v2_csr(
        bytes,
        "cell",
        &cell_types,
        &cell_offsets,
        &cell_nodes,
        node_count,
        |code| match code {
            1 => Some(4),
            2 if version == 2 => Some(6),
            3 if version == 2 => Some(5),
            4 if version == 2 => Some(8),
            _ => None,
        },
    )?;
    validate_fmmt_v2_csr(
        bytes,
        "facet",
        &facet_types,
        &facet_offsets,
        &facet_nodes,
        node_count,
        |code| match code {
            1 => Some(3),
            2 if version == 2 => Some(4),
            _ => None,
        },
    )?;
    if let Some((edges, points)) = geometry {
        validate_fmmt_v2_codes(bytes, &facet_roles, "facet role", 1..=2)?;
        validate_fmmt_v2_positions(bytes, &points).context("FMMT v3 invalid geometry point")?;
        validate_fmmt_v3_support(
            node_count,
            &bytes[cell_nodes],
            &bytes[facet_nodes],
            &bytes[edges],
        )?;
    } else {
        validate_fmmt_v2_codes(bytes, &facet_roles, "facet role", 1..=3)?;
    }

    Ok(FmmtHeader {
        version,
        node_count,
        element_count,
        boundary_face_count,
        element_marker_count,
        boundary_marker_count,
        cell_type_counts: counts,
    })
}

fn validate_fmmt_v3_support(
    node_count: u32,
    cells: &[u8],
    facets: &[u8],
    edges: &[u8],
) -> Result<()> {
    // All slices are bounded by the verified response and the exact CSR
    // lengths. Search the wire table in place instead of expanding six edges
    // and four faces for every tetrahedron into mesh-sized hash sets.
    let edge_count = edges.len() / 8;
    let edge_at = |row: usize| [read_u32(edges, row * 8), read_u32(edges, row * 8 + 4)];
    let mut previous = None;
    for row in 0..edge_count {
        let [a, b] = edge_at(row);
        if a >= b || b >= node_count || previous.is_some_and(|pair| pair >= [a, b]) {
            bail!("FMMT v3 invalid or unsorted geometry edge at row {row}");
        }
        previous = Some([a, b]);
    }

    let mut seen = Vec::new();
    seen.try_reserve_exact(edge_count)
        .context("FMMT v3 edge coverage allocation failed")?;
    seen.resize(edge_count, false);
    let mut marked = Vec::new();
    marked
        .try_reserve_exact(facets.len() / 12)
        .context("FMMT v3 marked face allocation failed")?;
    for raw in facets.chunks_exact(12) {
        let mut face = [read_u32(raw, 0), read_u32(raw, 4), read_u32(raw, 8)];
        face.sort_unstable();
        marked.push((face, false));
    }
    marked.sort_unstable();
    if marked.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        bail!("FMMT v3 repeated Tri3 facet");
    }

    for (cell, raw) in cells.chunks_exact(16).enumerate() {
        let mut vertices = [
            read_u32(raw, 0),
            read_u32(raw, 4),
            read_u32(raw, 8),
            read_u32(raw, 12),
        ];
        vertices.sort_unstable();
        let [a, b, c, d] = vertices;
        if a == b || b == c || c == d {
            bail!("FMMT v3 repeated vertex in Tet4 cell {cell}");
        }
        for key in [[a, b], [a, c], [a, d], [b, c], [b, d], [c, d]] {
            let (mut lo, mut hi) = (0, edge_count);
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if edge_at(mid) < key {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            if lo == edge_count || edge_at(lo) != key {
                bail!("FMMT v3 missing geometry edge {key:?} of Tet4 cell {cell}");
            }
            seen[lo] = true;
        }
        // Three existing edges alone do not prove that a face exists.
        for face in [[a, b, c], [a, b, d], [a, c, d], [b, c, d]] {
            if let Ok(index) = marked.binary_search_by_key(&face, |entry| entry.0) {
                marked[index].1 = true;
            }
        }
    }
    if seen.contains(&false) {
        bail!("FMMT v3 geometry edge outside the Tet4 mesh");
    }
    if marked.iter().any(|entry| !entry.1) {
        bail!("FMMT v3 marked Tri3 facet is not a Tet4 face");
    }
    Ok(())
}

fn fmmt_v2_section(
    offset: &mut usize,
    element_count: usize,
    bytes_per_element: usize,
    label: &str,
) -> Result<Range<usize>> {
    let start = offset
        .checked_add(7)
        .map(|value| value & !7)
        .ok_or_else(|| anyhow!("FMMT {label} alignment overflow"))?;
    let end = element_count
        .checked_mul(bytes_per_element)
        .and_then(|byte_len| start.checked_add(byte_len))
        .ok_or_else(|| anyhow!("FMMT {label} byte-length overflow"))?;
    *offset = end;
    Ok(start..end)
}

fn validate_fmmt_v2_positions(bytes: &[u8], positions: &Range<usize>) -> Result<()> {
    for (index, raw) in bytes[positions.clone()].chunks_exact(8).enumerate() {
        let value = f64::from_le_bytes(raw.try_into().expect("position value length"));
        if !value.is_finite() {
            bail!("FMMT contains non-finite position at scalar index {index}");
        }
    }
    Ok(())
}

fn validate_fmmt_v2_csr(
    bytes: &[u8],
    label: &str,
    types: &Range<usize>,
    offsets: &Range<usize>,
    nodes: &Range<usize>,
    node_count: u32,
    arity: impl Fn(u32) -> Option<usize>,
) -> Result<[u32; 4]> {
    let entity_count = types.len() / 4;
    let connectivity_count = nodes.len() / 4;
    if read_section_u32(bytes, offsets, 0) != 0 {
        bail!("FMMT {label} offsets must start at zero");
    }

    let mut counts = [0u32; 4];
    for ordinal in 0..entity_count {
        let code = read_section_u32(bytes, types, ordinal);
        let expected_arity = arity(code)
            .ok_or_else(|| anyhow!("FMMT contains unknown {label} type code {code}"))?;
        let start = read_section_u32(bytes, offsets, ordinal) as usize;
        let end = read_section_u32(bytes, offsets, ordinal + 1) as usize;
        if end < start || end > connectivity_count {
            bail!("FMMT {label} {ordinal} has invalid CSR range {start}..{end}");
        }
        if end - start != expected_arity {
            bail!(
                "FMMT {label} {ordinal} has arity {}, expected {}",
                end - start,
                expected_arity
            );
        }
        counts[code as usize - 1] += 1;
    }

    let terminal = read_section_u32(bytes, offsets, entity_count) as usize;
    if terminal != connectivity_count {
        bail!(
            "FMMT {label} terminal offset {terminal} does not match connectivity count {connectivity_count}"
        );
    }
    for ordinal in 0..connectivity_count {
        let node = read_section_u32(bytes, nodes, ordinal);
        if node >= node_count {
            bail!("FMMT {label} connectivity contains out-of-range node {node}");
        }
    }
    Ok(counts)
}

fn validate_fmmt_v2_codes(
    bytes: &[u8],
    section: &Range<usize>,
    label: &str,
    allowed: RangeInclusive<u32>,
) -> Result<()> {
    for index in 0..section.len() / 4 {
        let code = read_section_u32(bytes, section, index);
        if !allowed.contains(&code) {
            bail!("FMMT contains unknown {label} code {code}");
        }
    }
    Ok(())
}

fn read_section_u32(bytes: &[u8], section: &Range<usize>, index: usize) -> u32 {
    read_u32(bytes, section.start + index * 4)
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("u32 slice length"),
    )
}

#[cfg(test)]
mod tests {
    use super::{parse_fmmt_header, resolve_smoke_object_id, FMMT_HEADER_LEN};

    #[test]
    fn parse_fmmt_header_accepts_valid_payload() {
        let mut bytes = vec![0u8; FMMT_HEADER_LEN + 3 * 4 * 8 + 4 * 4 + 3 * 3 * 4 + 4 + 12];
        bytes[0..4].copy_from_slice(b"FMMT");
        bytes[4] = 1;
        bytes[5] = 1;
        bytes[8..12].copy_from_slice(&(4u32).to_le_bytes());
        bytes[12..16].copy_from_slice(&(1u32).to_le_bytes());
        bytes[16..20].copy_from_slice(&(3u32).to_le_bytes());
        bytes[20..24].copy_from_slice(&(1u32).to_le_bytes());
        bytes[24..28].copy_from_slice(&(3u32).to_le_bytes());
        let header = parse_fmmt_header(&bytes).expect("valid FMMT header");
        assert_eq!(header.node_count, 4);
        assert_eq!(header.element_count, 1);
        assert_eq!(header.boundary_face_count, 3);
    }

    #[test]
    fn parse_fmmt_header_accepts_canonical_v2_mixed_payload() {
        let bytes = mixed_fmmt_v2_payload();

        let header = parse_fmmt_header(&bytes).expect("valid mixed FMMT v2 payload");

        assert_eq!(header.version, 2);
        assert_eq!(header.node_count, 8);
        assert_eq!(header.element_count, 3);
        assert_eq!(header.boundary_face_count, 2);
        assert_eq!(header.element_marker_count, 3);
        assert_eq!(header.boundary_marker_count, 2);
        assert_eq!(header.cell_type_counts, [1, 1, 1, 0]);
    }

    #[test]
    fn parse_fmmt_header_rejects_malformed_v2_payload_lengths() {
        let valid = mixed_fmmt_v2_payload();
        for malformed in [
            &valid[..valid.len() - 1],
            &[valid.as_slice(), &[0]].concat(),
        ] {
            let error = parse_fmmt_header(malformed)
                .expect_err("truncated or trailing FMMT v2 bytes must reject");
            assert!(
                error.to_string().contains("byte-length mismatch"),
                "{error:#}"
            );
        }
    }

    #[test]
    fn parse_fmmt_header_accepts_optional_v2_global_ordinals() {
        for (cells, facets) in [(3u32, 0u32), (0, 2), (3, 2)] {
            let mut bytes = mixed_fmmt_v2_payload();
            bytes[40..44].copy_from_slice(&cells.to_le_bytes());
            bytes[44..48].copy_from_slice(&facets.to_le_bytes());
            for count in [cells, facets] {
                if count != 0 {
                    bytes.resize(bytes.len().next_multiple_of(8), 0);
                    for ordinal in 0..count {
                        bytes.extend_from_slice(&(u64::from(ordinal) + 100).to_le_bytes());
                    }
                }
            }
            parse_fmmt_header(&bytes).expect("optional global ordinals must be accepted");
            bytes.pop();
            assert!(
                parse_fmmt_header(&bytes).is_err(),
                "truncated ordinals must reject"
            );
        }
    }

    #[test]
    fn parse_fmmt_header_rejects_invalid_v2_global_ordinal_counts() {
        assert_fmmt_v2_u32_corruption(&[(40, 2)], "cell global ordinal count");
        assert_fmmt_v2_u32_corruption(&[(44, 1)], "facet global ordinal count");
    }

    #[test]
    fn parse_fmmt_header_rejects_same_length_invalid_v2_positions_types_and_roles() {
        assert_fmmt_v2_u64_corruption(POSITIONS_OFFSET, f64::NAN.to_bits(), "non-finite");
        assert_fmmt_v2_u32_corruption(&[(CELL_TYPES_OFFSET, 9)], "unknown cell type code");
        assert_fmmt_v2_u32_corruption(&[(FACET_TYPES_OFFSET, 9)], "unknown facet type code");
        assert_fmmt_v2_u32_corruption(&[(FACET_ROLES_OFFSET, 9)], "unknown facet role code");
    }

    #[test]
    fn parse_fmmt_header_rejects_same_length_invalid_v2_cell_csr() {
        assert_fmmt_v2_u32_corruption(&[(CELL_OFFSETS_OFFSET, 1)], "offsets must start");
        assert_fmmt_v2_u32_corruption(&[(CELL_OFFSETS_OFFSET + 8, 5)], "invalid CSR range");
        assert_fmmt_v2_u32_corruption(&[(CELL_OFFSETS_OFFSET + 4, 5)], "has arity");
        assert_fmmt_v2_u32_corruption(
            &[
                (CELL_TYPES_OFFSET + 4, 1),
                (CELL_OFFSETS_OFFSET + 8, 10),
                (CELL_OFFSETS_OFFSET + 12, 14),
            ],
            "terminal offset",
        );
    }

    #[test]
    fn parse_fmmt_header_rejects_same_length_invalid_v2_facet_csr() {
        assert_fmmt_v2_u32_corruption(&[(FACET_OFFSETS_OFFSET, 1)], "offsets must start");
        assert_fmmt_v2_u32_corruption(&[(FACET_OFFSETS_OFFSET + 8, 2)], "invalid CSR range");
        assert_fmmt_v2_u32_corruption(&[(FACET_OFFSETS_OFFSET + 4, 2)], "has arity");
        assert_fmmt_v2_u32_corruption(
            &[(FACET_TYPES_OFFSET + 4, 1), (FACET_OFFSETS_OFFSET + 8, 6)],
            "terminal offset",
        );
    }

    #[test]
    fn parse_fmmt_header_rejects_same_length_out_of_range_v2_nodes() {
        assert_fmmt_v2_u32_corruption(&[(CELL_NODES_OFFSET, 8)], "out-of-range node");
        assert_fmmt_v2_u32_corruption(&[(FACET_NODES_OFFSET, 8)], "out-of-range node");
    }

    const POSITIONS_OFFSET: usize = 64;
    const CELL_TYPES_OFFSET: usize = 256;
    const CELL_OFFSETS_OFFSET: usize = 272;
    const CELL_NODES_OFFSET: usize = 288;
    const FACET_TYPES_OFFSET: usize = 352;
    const FACET_ROLES_OFFSET: usize = 360;
    const FACET_OFFSETS_OFFSET: usize = 368;
    const FACET_NODES_OFFSET: usize = 384;

    fn assert_fmmt_v2_u64_corruption(offset: usize, value: u64, expected: &str) {
        let mut bytes = mixed_fmmt_v2_payload();
        bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
        assert_fmmt_v2_corruption_rejects(bytes, expected);
    }

    fn assert_fmmt_v2_u32_corruption(writes: &[(usize, u32)], expected: &str) {
        let mut bytes = mixed_fmmt_v2_payload();
        for (offset, value) in writes {
            bytes[*offset..*offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        assert_fmmt_v2_corruption_rejects(bytes, expected);
    }

    fn assert_fmmt_v2_corruption_rejects(bytes: Vec<u8>, expected: &str) {
        assert_eq!(
            bytes.len(),
            440,
            "fixture corruption must preserve byte length"
        );
        let error = parse_fmmt_header(&bytes).expect_err("corrupt FMMT v2 payload must reject");
        assert!(error.to_string().contains(expected), "{error:#}");
    }

    fn mixed_fmmt_v2_payload() -> Vec<u8> {
        let node_count = 8u32;
        let cell_types = [2u32, 3, 1];
        let cell_offsets = [0u32, 6, 11, 15];
        let cell_nodes = [0u32, 1, 2, 4, 5, 6, 0, 1, 2, 3, 4, 0, 1, 2, 4];
        let facet_types = [1u32, 2];
        let facet_roles = [1u32, 2];
        let facet_offsets = [0u32, 3, 7];
        let facet_nodes = [0u32, 1, 2, 0, 1, 5, 4];
        let cell_markers = [1u32, 1, 2];
        let facet_markers = [3u32, 4];
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"FMMT");
        bytes.push(2);
        bytes.push(1);
        bytes.extend_from_slice(&0u16.to_le_bytes());
        for count in [
            node_count,
            cell_types.len() as u32,
            facet_types.len() as u32,
            cell_nodes.len() as u32,
            facet_nodes.len() as u32,
            cell_markers.len() as u32,
            facet_markers.len() as u32,
        ] {
            bytes.extend_from_slice(&count.to_le_bytes());
        }
        bytes.extend_from_slice(&64u32.to_le_bytes());
        bytes.resize(64, 0);
        append_f64_section(&mut bytes, &vec![0.0; node_count as usize * 3]);
        append_u32_section(&mut bytes, &cell_types);
        append_u32_section(&mut bytes, &cell_offsets);
        append_u32_section(&mut bytes, &cell_nodes);
        append_u32_section(&mut bytes, &facet_types);
        append_u32_section(&mut bytes, &facet_roles);
        append_u32_section(&mut bytes, &facet_offsets);
        append_u32_section(&mut bytes, &facet_nodes);
        append_u32_section(&mut bytes, &cell_markers);
        append_u32_section(&mut bytes, &facet_markers);
        bytes
    }

    fn append_f64_section(bytes: &mut Vec<u8>, values: &[f64]) {
        bytes.resize(bytes.len().next_multiple_of(8), 0);
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }

    fn append_u32_section(bytes: &mut Vec<u8>, values: &[u32]) {
        bytes.resize(bytes.len().next_multiple_of(8), 0);
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }

    // Two tetrahedra with a common triangular face and nine distinct edges.
    // These offsets are independent of the decoder, without global ordinals.
    const V3_EDGES: usize = 312;
    const V3_POINTS: usize = 384;

    fn quadratic_fmmt_v3_payload(ordinals: bool) -> Vec<u8> {
        let count = if ordinals { 2 } else { 0 };
        let mut bytes = b"FMMT\x03\x01\0\0".to_vec();
        append_u32_section(&mut bytes, &[5, 2, 2, 8, 6, 2, 2, 64, count, count, 9]);
        bytes.resize(64, 0);
        append_f64_section(
            &mut bytes,
            &[0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., -1.],
        );
        append_u32_section(&mut bytes, &[1, 1]);
        append_u32_section(&mut bytes, &[0, 4, 8]);
        append_u32_section(&mut bytes, &[0, 1, 2, 3, 0, 2, 1, 4]);
        append_u32_section(&mut bytes, &[1, 1]);
        append_u32_section(&mut bytes, &[1, 2]);
        append_u32_section(&mut bytes, &[0, 3, 6]);
        append_u32_section(&mut bytes, &[0, 1, 3, 2, 1, 0]);
        append_u32_section(&mut bytes, &[1, 2]);
        append_u32_section(&mut bytes, &[7, 8]);
        if ordinals {
            for id in [16u64, 21, 33, 72] {
                bytes.extend_from_slice(&id.to_le_bytes());
            }
        }
        append_u32_section(
            &mut bytes,
            &[0, 1, 0, 2, 0, 3, 0, 4, 1, 2, 1, 3, 1, 4, 2, 3, 2, 4],
        );
        append_f64_section(
            &mut bytes,
            &[
                0.5, -0.05, 0., 0., 0.5, 0., 0., 0., 0.5, 0., 0., -0.5, 0.5, 0.5, 0.,
                0.5, 0., 0.5, 0.5, 0., -0.5, 0., 0.5, 0.5, 0., 0.5, -0.5,
            ],
        );
        bytes
    }

    fn assert_v3_corrupt(offset: usize, value: u32, message: &str) {
        let mut bytes = quadratic_fmmt_v3_payload(false);
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        let err = parse_fmmt_header(&bytes).unwrap_err();
        assert!(err.to_string().contains(message), "{offset}: {err:#}");
    }

    #[test]
    fn parse_fmmt_header_accepts_complete_v3_geometry() {
        for ordinals in [false, true] {
            let bytes = quadratic_fmmt_v3_payload(ordinals);
            assert_eq!(bytes.len(), if ordinals { 632 } else { 600 });
            let header = parse_fmmt_header(&bytes).expect("complete quadratic topology");
            assert_eq!(header.version, 3);
            assert_eq!(header.node_count, 5);
            assert_eq!(header.cell_type_counts, [2, 0, 0, 0]);
            assert_eq!(header.boundary_face_count, 2);
        }
    }

    #[test]
    fn parse_fmmt_header_rejects_malformed_v3_headers_and_lengths() {
        let mut bytes = quadratic_fmmt_v3_payload(true);
        for end in 0..bytes.len() {
            assert!(
                parse_fmmt_header(&bytes[..end]).is_err(),
                "accepted {end} bytes"
            );
        }
        bytes.push(0);
        assert!(parse_fmmt_header(&bytes).is_err());
        for index in [6, 7, 52, 55, 59, 63] {
            let mut bytes = quadratic_fmmt_v3_payload(false);
            bytes[index] = 1;
            assert!(parse_fmmt_header(&bytes).is_err());
        }
        for (offset, value) in [(8, u32::MAX), (20, 7), (24, 5), (48, 0), (48, u32::MAX)] {
            assert_v3_corrupt(offset, value, "inconsistent");
        }
        assert_v3_corrupt(36, 56, "header length");
        assert_v3_corrupt(40, 1, "global ordinal count");
        assert_v3_corrupt(32, 1, "marker count");
        assert_v3_corrupt(48, 8, "byte-length mismatch");
        // Large internally plausible counts must fail before any allocation.
        let mut tiny = quadratic_fmmt_v3_payload(false);
        tiny.truncate(64);
        for (offset, value) in [
            (12, 100_000_000u32),
            (20, 400_000_000),
            (28, 0),
            (48, 500_000_000),
        ] {
            tiny[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        assert!(parse_fmmt_header(&tiny).is_err());
    }

    #[test]
    fn parse_fmmt_header_rejects_wrong_v3_edge_support_and_coordinates() {
        for (offset, value) in [(0, 1), (12, 1), (12, 4), (28, 5)] {
            assert_v3_corrupt(V3_EDGES + offset, value, "invalid or unsorted");
        }
        for offset in [64, V3_POINTS, V3_POINTS + 208] {
            let mut bytes = quadratic_fmmt_v3_payload(false);
            bytes[offset..offset + 8].copy_from_slice(&f64::INFINITY.to_le_bytes());
            assert!(parse_fmmt_header(&bytes).is_err());
        }
        // Both wrong tables remain sorted and have exactly the declared length.
        let mut missing = quadratic_fmmt_v3_payload(false);
        missing[48..52].copy_from_slice(&8u32.to_le_bytes());
        missing.drain(V3_POINTS - 8..V3_POINTS);
        missing.truncate(missing.len() - 24);
        let err = parse_fmmt_header(&missing).unwrap_err();
        assert!(err.to_string().contains("missing geometry edge"), "{err:#}");

        let mut extra = quadratic_fmmt_v3_payload(false);
        extra[48..52].copy_from_slice(&10u32.to_le_bytes());
        extra.splice(
            V3_POINTS..V3_POINTS,
            3u32.to_le_bytes().into_iter().chain(4u32.to_le_bytes()),
        );
        append_f64_section(&mut extra, &[0., 0., 0.]);
        let err = parse_fmmt_header(&extra).unwrap_err();
        assert!(err.to_string().contains("outside the Tet4 mesh"), "{err:#}");
    }

    #[test]
    fn parse_fmmt_header_rejects_invalid_v3_surface_or_csr() {
        assert_v3_corrupt(184, 2, "unknown cell type");
        assert_v3_corrupt(196, 3, "arity");
        assert_v3_corrupt(208, 1, "repeated vertex");
        assert_v3_corrupt(212, 5, "out-of-range node");
        assert_v3_corrupt(240, 2, "unknown facet type");
        assert_v3_corrupt(248, 3, "unknown facet role");
        assert_v3_corrupt(260, 2, "arity");
        assert_v3_corrupt(272, 4, "not a Tet4 face");
        assert_v3_corrupt(284, 3, "repeated Tri3 facet");

        // All edges of [2,3,4] exist, but no tetrahedron contains that face.
        let mut cells = Vec::new();
        let mut facets = Vec::new();
        let mut edges = Vec::new();
        append_u32_section(&mut cells, &[0, 1, 2, 3, 0, 1, 2, 4, 0, 1, 3, 4]);
        append_u32_section(&mut facets, &[2, 3, 4]);
        append_u32_section(
            &mut edges,
            &[0, 1, 0, 2, 0, 3, 0, 4, 1, 2, 1, 3, 1, 4, 2, 3, 2, 4, 3, 4],
        );
        let err = super::validate_fmmt_v3_support(5, &cells, &facets, &edges).unwrap_err();
        assert!(err.to_string().contains("not a Tet4 face"), "{err:#}");
    }

    #[test]
    fn v3_topology_requires_same_generation_revision_and_hash() {
        use super::{validate_quadratic_publication, validate_topology_response};
        let header = parse_fmmt_header(&quadratic_fmmt_v3_payload(false)).unwrap();
        let shared_hash = format!("sha256:{}", "a".repeat(64));
        let subset_hash = format!("sha256:{}", "b".repeat(64));
        let mut manifest = super::MeshSharedDomainManifestResource {
            mesh_name: "mesh".into(),
            mesh_id: "mesh:41".into(),
            generation_id: Some("41".into()),
            revision: Some(12),
            topology_schema_version: Some(3),
            topology_fingerprint: Some(shared_hash.clone()),
            topology_counts: Some(super::MeshTopologyCounts {
                node_count: 5,
                element_count: 2,
                boundary_face_count: 2,
            }),
            ..Default::default()
        };
        let mut summary = super::MeshSummaryPayload {
            mesh_id: Some("mesh:5:2".into()),
            generation_id: Some("mesh:5:2".into()),
            domain_mesh_mode: None,
            node_count: 5,
            element_count: 2,
            boundary_face_count: 2,
        };
        validate_quadratic_publication(&manifest, &summary, Some(12), Some("41")).unwrap();
        for (revision, generation) in [(11, Some("41")), (12, Some("40")), (12, None)] {
            assert!(validate_quadratic_publication(
                &manifest,
                &summary,
                Some(revision),
                generation,
            )
            .is_err());
        }
        summary.generation_id = Some("40".into());
        assert!(validate_quadratic_publication(&manifest, &summary, Some(12), Some("41")).is_err());
        let shared = format!("\"fmmt3:mesh-shared-domain-topology:41:{shared_hash}:12\"");
        let object = format!("\"fmmt3:mesh-object-topology:bar:41:{subset_hash}:12\"");
        let stale = format!("\"fmmt3:mesh-object-topology:bar:41:{subset_hash}:11\"");
        let bar = Some("bar");
        let check = |id: Option<&str>, generation: Option<&str>, hash: &str, tag: &str| {
            validate_topology_response(&header, &manifest, id, generation, Some(hash), Some(tag))
        };
        check(None, Some("41"), &shared_hash, &shared).unwrap();
        check(bar, Some("41"), &subset_hash, &object).unwrap();
        assert!(check(None, Some("41"), &subset_hash, &shared).is_err());
        assert!(check(bar, Some("40"), &subset_hash, &object).is_err());
        assert!(check(bar, None, &subset_hash, &object).is_err());
        assert!(check(bar, Some("41"), &subset_hash, &stale).is_err());
        assert!(check(bar, Some("41"), &shared_hash, &object).is_err());
        assert!(check(Some("other"), Some("41"), &subset_hash, &object).is_err());
        let legacy = parse_fmmt_header(&mixed_fmmt_v2_payload()).unwrap();
        assert!(validate_topology_response(&legacy, &manifest, None, None, None, None).is_err());
        manifest.topology_schema_version = Some(2);
        validate_topology_response(&legacy, &manifest, None, None, None, None).unwrap();
        assert!(validate_topology_response(&header, &manifest, None, None, None, None).is_err());
    }

    #[test]
    fn resolve_smoke_object_prefers_manifest_parts_and_scene_overlap() {
        let scene_ids = ["body".to_string(), "other".to_string()]
            .into_iter()
            .collect();
        let manifest = super::MeshSharedDomainManifestResource {
            mesh_name: "mesh".to_string(),
            mesh_id: "mesh:1".to_string(),
            generation_id: Some("gen:1".to_string()),
            domain_mesh_mode: Some("shared_domain_mesh_with_air".to_string()),
            object_segments: vec![super::MeshObjectSegmentResource {
                object_id: "body".to_string(),
                node_count: 4,
                element_count: 1,
                boundary_face_count: 4,
            }],
            mesh_parts: vec![super::MeshPartResource {
                id: "body".to_string(),
                role: "magnetic_object".to_string(),
                object_id: Some("body".to_string()),
                node_count: 4,
                element_count: 1,
                boundary_face_count: 4,
            }],
            ..Default::default()
        };
        let object_id = resolve_smoke_object_id(&scene_ids, &manifest).expect("object id");
        assert_eq!(object_id, "body");
        let mut manifest = manifest;
        manifest.object_segments[0].object_id = "Legacy name".into();
        super::validate_smoke_object_membership(&manifest, &object_id).unwrap();
        manifest.mesh_parts[0].element_count = 0;
        assert!(super::validate_smoke_object_membership(&manifest, &object_id).is_err());
        manifest.mesh_parts.clear();
        assert!(super::validate_smoke_object_membership(&manifest, &object_id).is_err());
        manifest.object_segments[0].object_id = object_id.clone();
        super::validate_smoke_object_membership(&manifest, &object_id).unwrap();
    }

    #[test]
    fn format_mesh_api_smoke_summary_labels_airbox_and_ferromagnet_counts() {
        let summary = super::MeshSummaryPayload {
            mesh_id: Some("summary-mesh:1".to_string()),
            generation_id: None,
            domain_mesh_mode: Some("shared_domain_mesh_with_air".to_string()),
            node_count: 128,
            element_count: 512,
            boundary_face_count: 96,
        };
        let manifest = super::MeshSharedDomainManifestResource {
            mesh_name: "study_domain".to_string(),
            mesh_id: "study_domain:42".to_string(),
            generation_id: Some("42".to_string()),
            domain_mesh_mode: Some("shared_domain_mesh_with_air".to_string()),
            object_segments: vec![super::MeshObjectSegmentResource {
                object_id: "arch_waveguide".to_string(),
                node_count: 17,
                element_count: 41,
                boundary_face_count: 23,
            }],
            mesh_parts: vec![
                super::MeshPartResource {
                    id: "part:__air__".to_string(),
                    role: "air".to_string(),
                    object_id: None,
                    node_count: 111,
                    element_count: 471,
                    boundary_face_count: 73,
                },
                super::MeshPartResource {
                    id: "arch_waveguide".to_string(),
                    role: "magnetic_object".to_string(),
                    object_id: Some("arch_waveguide".to_string()),
                    node_count: 17,
                    element_count: 41,
                    boundary_face_count: 23,
                },
            ],
            ..Default::default()
        };

        let summary_line = super::format_mesh_api_smoke_summary(
            &manifest,
            &summary,
            "arch_waveguide",
            super::FmmtHeader {
                version: 1,
                node_count: 128,
                element_count: 512,
                boundary_face_count: 96,
                element_marker_count: 512,
                boundary_marker_count: 96,
                cell_type_counts: [512, 0, 0, 0],
            },
            super::FmmtHeader {
                version: 1,
                node_count: 17,
                element_count: 41,
                boundary_face_count: 23,
                element_marker_count: 41,
                boundary_marker_count: 23,
                cell_type_counts: [41, 0, 0, 0],
            },
            7,
        );

        assert_eq!(
            summary_line,
            "mesh_name=study_domain mesh_id=study_domain:42 generation_id=42 object_id=arch_waveguide airbox=part:__air__:111n/471e/73bf ferromagnet=arch_waveguide:17n/41e/23bf shared=128n/512e/96bf pipeline_stages=7"
        );
    }
}
