//! Physical P1 scalar-potential and element field exports on the shared mesh.
use super::eigen_output::json_artifact;
use crate::types::{AuxiliaryArtifact, RunError};
use fullmag_engine::fem::MeshTopology;
use fullmag_ir::ModalStorageProfileIR;
use num_complex::Complex64;
use sha2::{Digest, Sha256};

fn expand_potential(
    reduced: &[Complex64],
    scalar_class_count: usize,
    classes: &[u32],
    phases: &[Complex64],
) -> Result<Vec<Complex64>, RunError> {
    if scalar_class_count == 0
        || reduced.len() != scalar_class_count
        || classes.len() != phases.len()
    {
        return Err(RunError {
            message: "physical potential has inconsistent class/phase dimensions".into(),
        });
    }
    classes
        .iter()
        .zip(phases)
        .map(|(&class, &phase)| {
            let value = reduced.get(class as usize).ok_or_else(|| RunError {
                message: "physical potential references a missing scalar class".into(),
            })?;
            if !value.re.is_finite()
                || !value.im.is_finite()
                || !phase.re.is_finite()
                || !phase.im.is_finite()
                || (phase.norm_sqr() - 1.0).abs() > 1e-10
            {
                return Err(RunError {
                    message: "physical potential contains invalid coefficients or phase".into(),
                });
            }
            Ok(phase * value)
        })
        .collect()
}

/// Convert the native Floquet certificate's doubled real-split scalar vector
/// back to the complex scalar potential used by the physical mesh export.
/// The native layout is `[phi_real, phi_imag]`, where both halves can carry
/// complex modal coefficients because the magnetic mode itself is complex.
pub(super) fn doubled_real_split_to_complex(
    real_split: &[Complex64],
    scalar_class_count: usize,
) -> Result<Vec<Complex64>, RunError> {
    let expected_len = scalar_class_count.checked_mul(2).ok_or_else(|| RunError {
        message: "physical potential scalar class count overflows doubled layout".to_string(),
    })?;
    if scalar_class_count == 0 || real_split.len() != expected_len {
        return Err(RunError {
            message: format!(
                "native Floquet potential has {} coefficients; expected {} for {} scalar classes",
                real_split.len(),
                expected_len,
                scalar_class_count
            ),
        });
    }
    let imaginary = Complex64::new(0.0, 1.0);
    let reduced = (0..scalar_class_count)
        .map(|index| real_split[index] + imaginary * real_split[scalar_class_count + index])
        .collect::<Vec<_>>();
    if reduced
        .iter()
        .any(|value| !value.re.is_finite() || !value.im.is_finite())
    {
        return Err(RunError {
            message: "native Floquet potential contains non-finite reconstructed coefficients"
                .to_string(),
        });
    }
    Ok(reduced)
}

fn complex_bytes(values: impl IntoIterator<Item = Complex64>) -> Vec<u8> {
    values
        .into_iter()
        .flat_map(|v| v.re.to_le_bytes().into_iter().chain(v.im.to_le_bytes()))
        .collect()
}

fn complex_bytes_checked(values: &[Complex64]) -> Result<Vec<u8>, RunError> {
    let mut bytes = Vec::with_capacity(values.len() * 2 * std::mem::size_of::<f64>());
    for &value in values {
        if !value.re.is_finite() || !value.im.is_finite() {
            return Err(RunError {
                message: "physical potential contains non-finite coefficients".into(),
            });
        }
        bytes.extend_from_slice(&value.re.to_le_bytes());
        bytes.extend_from_slice(&value.im.to_le_bytes());
    }
    Ok(bytes)
}

fn potential_summary_json(values: &[Complex64]) -> serde_json::Value {
    let mut max_abs = 0.0_f64;
    let mut sum_abs = 0.0_f64;
    for value in values {
        let magnitude = value.re.hypot(value.im);
        if magnitude > max_abs {
            max_abs = magnitude;
        }
        sum_abs += magnitude;
    }
    let mean_abs = if values.is_empty() || !sum_abs.is_finite() {
        0.0
    } else {
        sum_abs / values.len() as f64
    };
    serde_json::json!({
        "count": values.len(),
        "max_abs": if max_abs.is_finite() { max_abs } else { 0.0 },
        "mean_abs": mean_abs,
    })
}

/// Reconstruct element-wise P1 demagnetizing field `-grad(phi_full)` on every Tet4
/// element directly from the full nodal physical scalar potential `phi_full`.
///
/// Uses the exact same gradient accumulation as `Qualification` mode's
/// `demag_element_full.bin`, so reconstructed values match bit-for-bit.
pub fn reconstruct_element_demag_field_from_full_potential(
    topology: &MeshTopology,
    phi_full: &[Complex64],
) -> Result<Vec<[Complex64; 3]>, RunError> {
    if phi_full.len() != topology.n_nodes || topology.grad_phi.len() != topology.elements.len() {
        return Err(RunError {
            message: "physical potential mesh dimensions do not match the full potential".into(),
        });
    }
    if phi_full
        .iter()
        .any(|value| !value.re.is_finite() || !value.im.is_finite())
    {
        return Err(RunError {
            message: "physical potential contains non-finite coefficients".into(),
        });
    }
    let mut fields = Vec::with_capacity(topology.elements.len());
    for (nodes, gradients) in topology.elements.iter().zip(&topology.grad_phi) {
        fields.push(element_demag_field(phi_full, nodes, gradients)?);
    }
    Ok(fields)
}

/// Verify that the reduced-to-full scalar potential map `C_phi` is the exact
/// nodal identity (`C_phi = I`), so `phi_reduced_complex` is byte-identical
/// to `phi_full`. Never approximate: requires exact `classes[i] == i` and
/// exact `phases[i] == 1 + 0i` for every node `0..topology.n_nodes`.
pub(super) fn is_identity_scalar_map(
    topology: &MeshTopology,
    reduced: &[Complex64],
    scalar_class_count: usize,
    classes: &[u32],
    phases: &[Complex64],
) -> bool {
    let n_nodes = topology.n_nodes;
    if n_nodes == 0
        || !topology.periodic_node_pairs.is_empty()
        || scalar_class_count != n_nodes
        || reduced.len() != n_nodes
        || classes.len() != n_nodes
        || phases.len() != n_nodes
    {
        return false;
    }
    classes.iter().enumerate().all(|(i, &class)| {
        class as usize == i
            && phases[i].re.to_bits() == 1.0_f64.to_bits()
            && phases[i].im.to_bits() == 0.0_f64.to_bits()
    })
}

fn element_demag_field(
    full: &[Complex64],
    nodes: &[u32; 4],
    gradients: &[[f64; 3]; 4],
) -> Result<[Complex64; 3], RunError> {
    let mut field = [Complex64::new(0.0, 0.0); 3];
    for axis in 0..3 {
        for local in 0..4 {
            let phi = full.get(nodes[local] as usize).ok_or_else(|| RunError {
                message: "physical potential element references a missing node".into(),
            })?;
            if !gradients[local][axis].is_finite() {
                return Err(RunError {
                    message: "physical potential element has a non-finite gradient".into(),
                });
            }
            field[axis] -= phi * gradients[local][axis];
        }
        if !field[axis].re.is_finite() || !field[axis].im.is_finite() {
            return Err(RunError {
                message: "physical demag field is non-finite".into(),
            });
        }
    }
    Ok(field)
}

fn required_source_identity(provenance: &serde_json::Value, key: &str) -> Result<String, RunError> {
    provenance
        .get(key)
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| RunError {
            message: format!(
                "physical potential export requires non-empty source identity '{key}'"
            ),
        })
}

/// The phases must use the same class representatives as native C_phi.
/// Gradients are element-wise: no nodal recovery across material interfaces.
/// Emits profile-appropriate physical potential artifacts (`Visualization`, `Scientific`, `Qualification`).
#[allow(clippy::too_many_arguments)]
pub(super) fn physical_potential_artifacts_for_profile(
    topology: &MeshTopology,
    reduced: &[Complex64],
    scalar_class_count: usize,
    classes: &[u32],
    phases: &[Complex64],
    sample_index: usize,
    mode_index: usize,
    provenance: &serde_json::Value,
    profile: ModalStorageProfileIR,
    open_k0_phi_zarr_ref: Option<(&str, &str)>,
) -> Result<Vec<AuxiliaryArtifact>, RunError> {
    if profile == ModalStorageProfileIR::Visualization {
        return Ok(Vec::new());
    }
    if classes.len() != topology.n_nodes
        || phases.len() != topology.n_nodes
        || topology.grad_phi.len() != topology.elements.len()
    {
        return Err(RunError {
            message: "physical potential mesh dimensions do not match the scalar map".into(),
        });
    }
    let source_mesh_topology_sha256 =
        required_source_identity(provenance, "source_mesh_topology_sha256")?;
    let operator_input_signature_sha256 =
        required_source_identity(provenance, "operator_input_signature_sha256")?;
    let phase_constraint_sha256 = required_source_identity(provenance, "phase_constraint_sha256")?;
    let prefix = format!("eigen/mode_fields/sample_{sample_index:04}/mode_{mode_index:04}");

    match profile {
        ModalStorageProfileIR::Visualization => Ok(Vec::new()),
        ModalStorageProfileIR::Qualification => {
            let full = expand_potential(reduced, scalar_class_count, classes, phases)?;
            let fields = reconstruct_element_demag_field_from_full_potential(topology, &full)?;
            let phi_path = format!("{prefix}/potential_full.bin");
            let h_path = format!("{prefix}/demag_element_full.bin");
            let phi_bytes = complex_bytes(full);
            let h_bytes = complex_bytes(fields.into_iter().flatten());
            let manifest = serde_json::json!({
                "schema_version": "fem_modal_physical_potential.v1",
                "sample_index": sample_index, "mode_index": mode_index,
                "representation": "full_physical_phasor", "phasor_convention": "exp(+i*omega*t)",
                "reconstruction": "phi_full[node] = C_phi[node,class] * phi_reduced[class]",
                "normalization": "same_complex_scale_as_published_magnetization_mode",
                "source_mesh_topology_sha256": source_mesh_topology_sha256,
                "operator_input_signature_sha256": operator_input_signature_sha256,
                "phase_constraint_sha256": phase_constraint_sha256,
                "potential": {"path": phi_path, "sha256": format!("sha256:{:x}", Sha256::digest(&phi_bytes)),
                    "dtype": "float64", "byte_order": "little", "layout": "node_major_real_imag",
                    "association": "source_mesh_nodes", "count": topology.n_nodes, "unit": "A"},
                "demag_field": {"path": h_path, "sha256": format!("sha256:{:x}", Sha256::digest(&h_bytes)),
                    "dtype": "float64", "byte_order": "little", "layout": "element_major_xyz_real_imag",
                    "association": "source_mesh_tet4_elements", "count": topology.elements.len(),
                    "unit": "A/m", "reconstruction": "-grad(phi_full)", "recovery": "none"}
            });
            Ok(vec![
                AuxiliaryArtifact {
                    relative_path: phi_path,
                    bytes: phi_bytes,
                },
                AuxiliaryArtifact {
                    relative_path: h_path,
                    bytes: h_bytes,
                },
                json_artifact(format!("{prefix}/physical_potential.v1.json"), &manifest)?,
            ])
        }
        ModalStorageProfileIR::Scientific => {
            let mut artifacts = Vec::new();
            let (potential_metadata, potential_summary) = match (
                open_k0_phi_zarr_ref,
                is_identity_scalar_map(topology, reduced, scalar_class_count, classes, phases),
            ) {
                (Some((zarr_chunk_path, zarr_chunk_sha256)), true) => {
                    let phi_bytes = complex_bytes_checked(reduced)?;
                    let actual_sha256 = format!("sha256:{:x}", Sha256::digest(&phi_bytes));
                    if zarr_chunk_path.trim().is_empty() || actual_sha256 != zarr_chunk_sha256 {
                        return Err(RunError {
                            message: format!(
                                "open-k0 phi Zarr reference '{zarr_chunk_path}' does not match reduced potential bytes"
                            ),
                        });
                    }
                    let metadata = serde_json::json!({
                        "path": zarr_chunk_path,
                        "sha256": zarr_chunk_sha256,
                        "byte_length": phi_bytes.len(),
                        "storage_format": "zarr_chunk",
                        "representation_identity": "open_k0_identity_map",
                        "dtype": "float64",
                        "byte_order": "little",
                        "layout": "node_major_real_imag",
                        "association": "source_mesh_nodes",
                        "count": topology.n_nodes,
                        "unit": "A",
                    });
                    (metadata, potential_summary_json(reduced))
                }
                _ => {
                    let full = expand_potential(reduced, scalar_class_count, classes, phases)?;
                    let summary = potential_summary_json(&full);
                    let phi_bytes = complex_bytes(full);
                    let phi_sha256 = format!("sha256:{:x}", Sha256::digest(&phi_bytes));
                    let phi_path = format!("{prefix}/potential_full.bin");
                    let metadata = serde_json::json!({
                        "path": phi_path,
                        "sha256": phi_sha256,
                        "byte_length": phi_bytes.len(),
                        "storage_format": "raw_binary",
                        "representation_identity": "expanded_full_potential",
                        "dtype": "float64",
                        "byte_order": "little",
                        "layout": "node_major_real_imag",
                        "association": "source_mesh_nodes",
                        "count": topology.n_nodes,
                        "unit": "A",
                    });
                    artifacts.push(AuxiliaryArtifact {
                        relative_path: phi_path,
                        bytes: phi_bytes,
                    });
                    (metadata, summary)
                }
            };
            let manifest = serde_json::json!({
                "schema_version": "fem_modal_physical_potential.v2",
                "sample_index": sample_index,
                "mode_index": mode_index,
                "representation": "full_physical_phasor",
                "phasor_convention": "exp(+i*omega*t)",
                "reconstruction": "phi_full[node] = C_phi[node,class] * phi_reduced[class]",
                "normalization": "same_complex_scale_as_published_magnetization_mode",
                "scalar_class_count": scalar_class_count,
                "node_count": topology.n_nodes,
                "element_count": topology.elements.len(),
                "source_mesh_topology_sha256": source_mesh_topology_sha256,
                "operator_input_signature_sha256": operator_input_signature_sha256,
                "phase_constraint_sha256": phase_constraint_sha256,
                "provenance": provenance,
                "potential_summary": potential_summary,
                "potential": potential_metadata,
                "demag_field": {
                    "storage": "on_demand_p1_gradient",
                    "reconstruction": "-grad(phi_full)",
                    "recovery": "none",
                    "count": topology.elements.len(),
                    "unit": "A/m",
                },
            });
            artifacts.push(json_artifact(
                format!("{prefix}/physical_potential.v2.json"),
                &manifest,
            )?);
            Ok(artifacts)
        }
    }
}

/// The phases must use the same class representatives as native C_phi.
/// Gradients are element-wise: no nodal recovery across material interfaces.
#[allow(clippy::too_many_arguments)]
pub(super) fn physical_potential_artifacts(
    topology: &MeshTopology,
    reduced: &[Complex64],
    scalar_class_count: usize,
    classes: &[u32],
    phases: &[Complex64],
    sample_index: usize,
    mode_index: usize,
    provenance: &serde_json::Value,
) -> Result<Vec<AuxiliaryArtifact>, RunError> {
    physical_potential_artifacts_for_profile(
        topology,
        reduced,
        scalar_class_count,
        classes,
        phases,
        sample_index,
        mode_index,
        provenance,
        ModalStorageProfileIR::Qualification,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eigen_physical_potential_expands_complex_phase_and_preserves_scaling() {
        let q = [Complex64::new(2.0, 3.0), Complex64::new(-1.0, 4.0)];
        let phases = [
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, -1.0),
            Complex64::new(-1.0, 0.0),
        ];
        let full = expand_potential(&q, 2, &[0, 0, 1], &phases).unwrap();
        assert_eq!(full, vec![q[0], Complex64::new(3.0, -2.0), -q[1]]);
        let bytes = complex_bytes(full);
        assert_eq!(bytes.len(), 48);
        assert_eq!(f64::from_le_bytes(bytes[16..24].try_into().unwrap()), 3.0);
        assert_eq!(f64::from_le_bytes(bytes[24..32].try_into().unwrap()), -2.0);
    }
    #[test]
    fn eigen_physical_potential_rejects_invalid_map_and_phase() {
        let q = [Complex64::new(1.0, 0.0)];
        assert!(expand_potential(&q, 1, &[1], &q).is_err());
        assert!(expand_potential(&q, 1, &[0], &[Complex64::new(2.0, 0.0)]).is_err());
        assert!(expand_potential(&q, 2, &[0], &[Complex64::new(1.0, 0.0)]).is_err());
    }

    #[test]
    fn physical_potential_manifest_requires_non_null_source_identities() {
        let missing = serde_json::json!({
            "source_mesh_topology_sha256": null,
            "operator_input_signature_sha256": "",
        });
        assert!(required_source_identity(&missing, "source_mesh_topology_sha256").is_err());
        assert!(required_source_identity(&missing, "operator_input_signature_sha256").is_err());

        let valid = serde_json::json!({
            "source_mesh_topology_sha256": "sha256:topology",
        });
        assert_eq!(
            required_source_identity(&valid, "source_mesh_topology_sha256").unwrap(),
            "sha256:topology"
        );
    }

    #[test]
    fn doubled_real_split_potential_reconstructs_complex_scalar_coefficients() {
        let real_split = [
            Complex64::new(2.0, 1.0),
            Complex64::new(-3.0, 4.0),
            Complex64::new(5.0, -2.0),
            Complex64::new(7.0, 6.0),
        ];
        let reduced = doubled_real_split_to_complex(&real_split, 2).unwrap();
        assert_eq!(
            reduced,
            vec![
                real_split[0] + Complex64::new(0.0, 1.0) * real_split[2],
                real_split[1] + Complex64::new(0.0, 1.0) * real_split[3],
            ]
        );
        assert!(doubled_real_split_to_complex(&real_split[..3], 2).is_err());
    }

    #[test]
    fn tet4_linear_potential_produces_constant_negative_gradient_field() {
        // Reference tetrahedron N0=1-x-y-z, N1=x, N2=y, N3=z.
        let gradients = [
            [-1.0, -1.0, -1.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        let full = [
            Complex64::new(0.0, 0.0),
            Complex64::new(1.0, 0.0),
            Complex64::new(0.0, 0.0),
            Complex64::new(0.0, 0.0),
        ];
        let field = element_demag_field(&full, &[0, 1, 2, 3], &gradients).unwrap();
        assert_eq!(
            field,
            [
                Complex64::new(-1.0, 0.0),
                Complex64::new(0.0, 0.0),
                Complex64::new(0.0, 0.0)
            ]
        );
    }

    fn two_tet_open_topology() -> MeshTopology {
        let mesh = fullmag_ir::MeshIR {
            mesh_name: "two-tet-open".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [1, 2, 3, 4]]),
            element_markers: vec![1, 0],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
            boundary_markers: vec![1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        MeshTopology::from_ir(&mesh).expect("two-tet open topology is valid")
    }

    fn sample_provenance() -> serde_json::Value {
        serde_json::json!({
            "source_mesh_topology_sha256": format!("sha256:{}", "1".repeat(64)),
            "operator_input_signature_sha256": format!("sha256:{}", "2".repeat(64)),
            "phase_constraint_sha256": format!("sha256:{}", "3".repeat(64)),
            "equilibrium_artifact_sha256": format!("sha256:{}", "4".repeat(64)),
        })
    }

    fn decode_complex_f64_le_bytes(bytes: &[u8]) -> Vec<Complex64> {
        assert_eq!(bytes.len() % 16, 0);
        bytes
            .chunks_exact(16)
            .map(|pair| {
                Complex64::new(
                    f64::from_le_bytes(pair[0..8].try_into().unwrap()),
                    f64::from_le_bytes(pair[8..16].try_into().unwrap()),
                )
            })
            .collect()
    }

    #[test]
    fn scientific_open_k0_aliases_phi_and_reconstructs_bit_exact_element_demag() {
        use fullmag_ir::ModalStorageProfileIR;

        let topology = two_tet_open_topology();
        let n_nodes = topology.n_nodes;
        let classes: Vec<u32> = (0..n_nodes as u32).collect();
        let phases = vec![Complex64::new(1.0, 0.0); n_nodes];
        let reduced = vec![
            Complex64::new(0.25, -0.125),
            Complex64::new(1.5, 0.75),
            Complex64::new(-0.625, 0.375),
            Complex64::new(0.1, -2.25),
            Complex64::new(-1.125, -0.5),
        ];
        assert!(is_identity_scalar_map(
            &topology, &reduced, n_nodes, &classes, &phases
        ));

        let provenance = sample_provenance();
        let phi_bytes = complex_bytes(reduced.iter().copied());
        let zarr_chunk_path =
            "eigen/coefficients.zarr/sample_0002/mode_0003/phi_reduced_complex/0.0";
        let zarr_chunk_sha256 = format!("sha256:{:x}", Sha256::digest(&phi_bytes));

        let qual_artifacts = physical_potential_artifacts_for_profile(
            &topology,
            &reduced,
            n_nodes,
            &classes,
            &phases,
            2,
            3,
            &provenance,
            ModalStorageProfileIR::Qualification,
            Some((zarr_chunk_path, &zarr_chunk_sha256)),
        )
        .expect("Qualification emission should succeed");
        let qual_demag_bytes = &qual_artifacts
            .iter()
            .find(|a| a.relative_path == "eigen/mode_fields/sample_0002/mode_0003/demag_element_full.bin")
            .expect("Qualification emits demag_element_full.bin")
            .bytes;

        let sci_artifacts = physical_potential_artifacts_for_profile(
            &topology,
            &reduced,
            n_nodes,
            &classes,
            &phases,
            2,
            3,
            &provenance,
            ModalStorageProfileIR::Scientific,
            Some((zarr_chunk_path, &zarr_chunk_sha256)),
        )
        .expect("Scientific open-k0 emission should succeed");

        assert_eq!(sci_artifacts.len(), 1);
        assert_eq!(
            sci_artifacts[0].relative_path,
            "eigen/mode_fields/sample_0002/mode_0003/physical_potential.v2.json"
        );
        assert!(sci_artifacts
            .iter()
            .all(|a| !a.relative_path.ends_with("potential_full.bin")
                && !a.relative_path.ends_with("demag_element_full.bin")
                && !a.relative_path.ends_with("physical_potential.v1.json")));

        let manifest: serde_json::Value =
            serde_json::from_slice(&sci_artifacts[0].bytes).expect("valid v2 JSON");
        assert_eq!(manifest["schema_version"], "fem_modal_physical_potential.v2");
        assert_eq!(manifest["sample_index"], 2);
        assert_eq!(manifest["mode_index"], 3);
        assert_eq!(manifest["scalar_class_count"], n_nodes);
        assert_eq!(manifest["node_count"], n_nodes);
        assert_eq!(manifest["element_count"], topology.elements.len());
        assert_eq!(
            manifest["source_mesh_topology_sha256"],
            provenance["source_mesh_topology_sha256"]
        );
        assert_eq!(
            manifest["operator_input_signature_sha256"],
            provenance["operator_input_signature_sha256"]
        );
        assert_eq!(
            manifest["phase_constraint_sha256"],
            provenance["phase_constraint_sha256"]
        );
        assert_eq!(manifest["provenance"], provenance);
        assert_eq!(manifest["potential"]["path"], zarr_chunk_path);
        assert_eq!(manifest["potential"]["sha256"], zarr_chunk_sha256);
        assert_eq!(manifest["potential"]["byte_length"], n_nodes * 16);
        assert_eq!(manifest["potential"]["storage_format"], "zarr_chunk");
        assert_eq!(
            manifest["potential"]["representation_identity"],
            "open_k0_identity_map"
        );
        assert_eq!(manifest["potential"]["count"], n_nodes);
        assert_eq!(manifest["potential"]["dtype"], "float64");
        assert_eq!(manifest["potential"]["byte_order"], "little");
        assert_eq!(manifest["potential"]["layout"], "node_major_real_imag");
        assert_eq!(manifest["potential"]["association"], "source_mesh_nodes");
        assert_eq!(manifest["potential"]["unit"], "A");
        assert_eq!(
            manifest["demag_field"],
            serde_json::json!({
                "storage": "on_demand_p1_gradient",
                "reconstruction": "-grad(phi_full)",
                "recovery": "none",
                "count": topology.elements.len(),
                "unit": "A/m",
            })
        );

        let reconstructed = reconstruct_element_demag_field_from_full_potential(&topology, &reduced)
            .expect("on-demand reconstruction should succeed");
        let reconstructed_bytes = complex_bytes(reconstructed.iter().flatten().copied());
        assert_eq!(reconstructed_bytes.len(), qual_demag_bytes.len());
        for (actual, expected) in reconstructed_bytes
            .chunks_exact(8)
            .zip(qual_demag_bytes.chunks_exact(8))
        {
            let a = f64::from_le_bytes(actual.try_into().unwrap());
            let b = f64::from_le_bytes(expected.try_into().unwrap());
            assert_eq!(a.to_bits(), b.to_bits());
        }

        // Without open_k0_phi_zarr_ref, Scientific must still write potential_full.bin (never dangling).
        let no_ref_artifacts = physical_potential_artifacts_for_profile(
            &topology,
            &reduced,
            n_nodes,
            &classes,
            &phases,
            2,
            3,
            &provenance,
            ModalStorageProfileIR::Scientific,
            None,
        )
        .expect("Scientific without zarr ref writes potential_full.bin");
        assert_eq!(no_ref_artifacts.len(), 2);
        assert!(no_ref_artifacts
            .iter()
            .any(|a| a.relative_path == "eigen/mode_fields/sample_0002/mode_0003/potential_full.bin"));
        let no_ref_v2: serde_json::Value = serde_json::from_slice(
            &no_ref_artifacts
                .iter()
                .find(|a| a.relative_path.ends_with("physical_potential.v2.json"))
                .unwrap()
                .bytes,
        )
        .unwrap();
        assert_eq!(
            no_ref_v2["potential"]["representation_identity"],
            "expanded_full_potential"
        );
        assert_eq!(no_ref_v2["potential"]["storage_format"], "raw_binary");

        // Mismatched Zarr SHA-256 must fail closed.
        let wrong_sha = format!("sha256:{}", "f".repeat(64));
        assert!(physical_potential_artifacts_for_profile(
            &topology,
            &reduced,
            n_nodes,
            &classes,
            &phases,
            2,
            3,
            &provenance,
            ModalStorageProfileIR::Scientific,
            Some((zarr_chunk_path, &wrong_sha)),
        )
        .is_err());
    }

    #[test]
    fn scientific_floquet_nonzero_k_never_aliases_reduced_phi_and_writes_potential_full_bin() {
        use fullmag_ir::ModalStorageProfileIR;

        let topology = two_tet_open_topology();
        let n_nodes = topology.n_nodes;
        let provenance = sample_provenance();
        let fake_zarr_path =
            "eigen/coefficients.zarr/sample_0001/mode_0000/phi_reduced_complex/0.0";

        // Case 1: Non-identity equivalence class (scalar_class_count < n_nodes).
        let reduced_periodic = vec![
            Complex64::new(1.0, 0.25),
            Complex64::new(-0.5, 0.5),
            Complex64::new(0.75, -1.25),
            Complex64::new(-2.0, 0.125),
        ];
        let periodic_classes = vec![0, 1, 2, 3, 0];
        let bloch_phases = vec![
            Complex64::new(1.0, 0.0),
            Complex64::new(1.0, 0.0),
            Complex64::new(1.0, 0.0),
            Complex64::new(1.0, 0.0),
            Complex64::from_polar(1.0, 0.7),
        ];
        assert!(!is_identity_scalar_map(
            &topology,
            &reduced_periodic,
            4,
            &periodic_classes,
            &bloch_phases
        ));
        let fake_sha = format!(
            "sha256:{:x}",
            Sha256::digest(complex_bytes(reduced_periodic.iter().copied()))
        );

        let qual_artifacts = physical_potential_artifacts_for_profile(
            &topology,
            &reduced_periodic,
            4,
            &periodic_classes,
            &bloch_phases,
            1,
            0,
            &provenance,
            ModalStorageProfileIR::Qualification,
            Some((fake_zarr_path, &fake_sha)),
        )
        .unwrap();
        let qual_demag = &qual_artifacts
            .iter()
            .find(|a| a.relative_path.ends_with("demag_element_full.bin"))
            .unwrap()
            .bytes;

        let sci_artifacts = physical_potential_artifacts_for_profile(
            &topology,
            &reduced_periodic,
            4,
            &periodic_classes,
            &bloch_phases,
            1,
            0,
            &provenance,
            ModalStorageProfileIR::Scientific,
            Some((fake_zarr_path, &fake_sha)),
        )
        .unwrap();
        assert_eq!(sci_artifacts.len(), 2);
        assert!(sci_artifacts
            .iter()
            .all(|a| !a.relative_path.ends_with("demag_element_full.bin")));
        let phi_full_artifact = sci_artifacts
            .iter()
            .find(|a| a.relative_path == "eigen/mode_fields/sample_0001/mode_0000/potential_full.bin")
            .expect("Floquet Scientific run must emit explicit potential_full.bin");
        let v2: serde_json::Value = serde_json::from_slice(
            &sci_artifacts
                .iter()
                .find(|a| a.relative_path == "eigen/mode_fields/sample_0001/mode_0000/physical_potential.v2.json")
                .unwrap()
                .bytes,
        )
        .unwrap();
        assert_eq!(v2["potential"]["path"], phi_full_artifact.relative_path);
        assert_eq!(v2["potential"]["byte_length"], n_nodes * 16);
        assert_eq!(v2["potential"]["storage_format"], "raw_binary");
        assert_eq!(
            v2["potential"]["representation_identity"],
            "expanded_full_potential"
        );
        assert_eq!(v2["demag_field"]["storage"], "on_demand_p1_gradient");

        let phi_full = decode_complex_f64_le_bytes(&phi_full_artifact.bytes);
        let reconstructed =
            reconstruct_element_demag_field_from_full_potential(&topology, &phi_full).unwrap();
        let reconstructed_bytes = complex_bytes(reconstructed.iter().flatten().copied());
        for (actual, expected) in reconstructed_bytes
            .chunks_exact(8)
            .zip(qual_demag.chunks_exact(8))
        {
            assert_eq!(
                f64::from_le_bytes(actual.try_into().unwrap()).to_bits(),
                f64::from_le_bytes(expected.try_into().unwrap()).to_bits()
            );
        }

        // Case 2: Same class count == n_nodes and classes[i] == i, but tiny non-identity phase != 1+0i.
        let identity_classes: Vec<u32> = (0..n_nodes as u32).collect();
        let near_identity_phases = vec![
            Complex64::new(1.0, 0.0),
            Complex64::new(1.0, 0.0),
            Complex64::new(1.0, 0.0),
            Complex64::new(1.0, 0.0),
            Complex64::from_polar(1.0, 1.0e-12),
        ];
        let full_reduced = vec![Complex64::new(1.0, -0.5); n_nodes];
        let full_sha = format!(
            "sha256:{:x}",
            Sha256::digest(complex_bytes(full_reduced.iter().copied()))
        );
        assert!(!is_identity_scalar_map(
            &topology,
            &full_reduced,
            n_nodes,
            &identity_classes,
            &near_identity_phases
        ));
        let non_id_artifacts = physical_potential_artifacts_for_profile(
            &topology,
            &full_reduced,
            n_nodes,
            &identity_classes,
            &near_identity_phases,
            1,
            0,
            &provenance,
            ModalStorageProfileIR::Scientific,
            Some((fake_zarr_path, &full_sha)),
        )
        .unwrap();
        assert!(non_id_artifacts
            .iter()
            .any(|a| a.relative_path.ends_with("potential_full.bin")));
    }

    #[test]
    fn visualization_and_qualification_profiles_honor_physical_potential_contracts() {
        use fullmag_ir::ModalStorageProfileIR;

        let topology = two_tet_open_topology();
        let n_nodes = topology.n_nodes;
        let classes: Vec<u32> = (0..n_nodes as u32).collect();
        let phases = vec![Complex64::new(1.0, 0.0); n_nodes];
        let reduced = vec![Complex64::new(1.0, 0.5); n_nodes];
        let provenance = sample_provenance();
        let zarr_path = "eigen/coefficients.zarr/sample_0000/mode_0000/phi_reduced_complex/0.0";
        let zarr_sha = format!(
            "sha256:{:x}",
            Sha256::digest(complex_bytes(reduced.iter().copied()))
        );

        let viz = physical_potential_artifacts_for_profile(
            &topology,
            &reduced,
            n_nodes,
            &classes,
            &phases,
            0,
            0,
            &provenance,
            ModalStorageProfileIR::Visualization,
            Some((zarr_path, &zarr_sha)),
        )
        .unwrap();
        assert!(viz.is_empty());

        let qual = physical_potential_artifacts_for_profile(
            &topology,
            &reduced,
            n_nodes,
            &classes,
            &phases,
            0,
            0,
            &provenance,
            ModalStorageProfileIR::Qualification,
            Some((zarr_path, &zarr_sha)),
        )
        .unwrap();
        assert_eq!(qual.len(), 3);
        assert!(qual.iter().any(|a| a.relative_path.ends_with("physical_potential.v1.json")));
        assert!(qual.iter().any(|a| a.relative_path.ends_with("potential_full.bin")));
        assert!(qual.iter().any(|a| a.relative_path.ends_with("demag_element_full.bin")));
    }

    #[test]
    fn scientific_periodic_k0_and_negative_zero_phase_never_alias_reduced_phi() {
        use fullmag_ir::ModalStorageProfileIR;

        // Periodic k=[0,0,0]: merged classes with unit phase 1+0i must never alias.
        let mut periodic_topology = two_tet_open_topology();
        periodic_topology.periodic_node_pairs = vec![("px".to_string(), 0, 4)];
        let n_nodes = periodic_topology.n_nodes;
        let merged_classes = vec![0, 1, 2, 3, 0];
        let unit_phases = vec![Complex64::new(1.0, 0.0); n_nodes];
        let reduced_merged = vec![
            Complex64::new(0.2, 0.1),
            Complex64::new(-0.3, 0.4),
            Complex64::new(0.5, -0.2),
            Complex64::new(-0.1, 0.3),
        ];
        let fake_zarr = "eigen/coefficients.zarr/sample_0000/mode_0000/phi_reduced_complex/0.0";
        let merged_sha = format!(
            "sha256:{:x}",
            Sha256::digest(complex_bytes(reduced_merged.iter().copied()))
        );
        assert!(!is_identity_scalar_map(
            &periodic_topology,
            &reduced_merged,
            4,
            &merged_classes,
            &unit_phases
        ));
        let periodic_artifacts = physical_potential_artifacts_for_profile(
            &periodic_topology,
            &reduced_merged,
            4,
            &merged_classes,
            &unit_phases,
            0,
            0,
            &sample_provenance(),
            ModalStorageProfileIR::Scientific,
            Some((fake_zarr, &merged_sha)),
        )
        .unwrap();
        assert!(periodic_artifacts
            .iter()
            .any(|a| a.relative_path.ends_with("potential_full.bin")));

        // Even degenerate periodic_node_pairs or signed -0.0 imaginary phase fails closed.
        let identity_classes: Vec<u32> = (0..n_nodes as u32).collect();
        let full_reduced = vec![Complex64::new(1.0, -0.5); n_nodes];
        assert!(!is_identity_scalar_map(
            &periodic_topology,
            &full_reduced,
            n_nodes,
            &identity_classes,
            &unit_phases
        ));
        let open_topology = two_tet_open_topology();
        let mut neg_zero_phases = unit_phases;
        neg_zero_phases[0] = Complex64::new(1.0, -0.0);
        assert!(!is_identity_scalar_map(
            &open_topology,
            &full_reduced,
            n_nodes,
            &identity_classes,
            &neg_zero_phases
        ));
    }
}
