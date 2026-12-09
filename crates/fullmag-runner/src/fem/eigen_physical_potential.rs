//! Physical scalar-potential trace and demag field exports on the shared mesh.
use super::eigen_output::json_artifact;
use crate::types::{AuxiliaryArtifact, RunError};
use fullmag_engine::fem::MeshTopology;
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

fn flatten_p2_element_fields(
    fields: &[[Complex64; 3]],
    expected_element_count: usize,
) -> Result<Vec<Complex64>, RunError> {
    if fields.len() != expected_element_count {
        return Err(RunError {
            message: format!(
                "P2 element-field count {} does not match source mesh element count {}",
                fields.len(), expected_element_count
            ),
        });
    }
    let mut flattened = Vec::with_capacity(fields.len() * 3);
    for field in fields {
        for component in field {
            if !component.re.is_finite() || !component.im.is_finite() {
                return Err(RunError {
                    message: "physical P2 demag field contains a non-finite component".into(),
                });
            }
            flattened.push(*component);
        }
    }
    Ok(flattened)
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
    physical_potential_artifacts_with_p2(
        topology,
        reduced,
        scalar_class_count,
        classes,
        phases,
        None,
        sample_index,
        mode_index,
        provenance,
    )
}

/// The phases must use the same class representatives as native C_phi.
/// Gradients are element-wise: no nodal recovery across material interfaces.
/// When `p2_element_fields` is supplied, it contains the per-cell volume
/// averages of the native MFEM H1(P2) gradient.  This path supports all
/// admitted non-pyramid 3D cells, including prism and hexahedron face/cell DOFs.
pub(super) fn physical_potential_artifacts_with_p2(
    topology: &MeshTopology,
    reduced: &[Complex64],
    scalar_class_count: usize,
    classes: &[u32],
    phases: &[Complex64],
    p2_element_fields: Option<(&[[Complex64; 3]], usize)>,
    sample_index: usize,
    mode_index: usize,
    provenance: &serde_json::Value,
) -> Result<Vec<AuxiliaryArtifact>, RunError> {
    if classes.len() != topology.n_nodes ||
        (p2_element_fields.is_none() &&
         topology.grad_phi.len() != topology.elements.len())
    {
        return Err(RunError {
            message: "physical potential mesh dimensions do not match the scalar map".into(),
        });
    }
    let full = expand_potential(reduced, scalar_class_count, classes, phases)?;
    let mut fields = Vec::with_capacity(topology.n_elements * 3);
    let (potential_meta_extra, demag_reconstruction, demag_source_order,
         demag_association) =
        if let Some((p2_element_fields, p2_dof_count)) = p2_element_fields {
            fields = flatten_p2_element_fields(p2_element_fields, topology.n_elements)?;
            (
                Some((2_u64, p2_dof_count, "h1_p2_vertex_nodal_trace")),
                "-MFEM_volume_average(grad(phi_h1_p2))",
                2_u64,
                "source_mesh_elements",
            )
        } else {
            if topology.is_mixed_topology() {
                return Err(RunError {
                    message: "P1 physical potential element fields are unavailable for mixed source topology".into(),
                });
            }
            for (nodes, gradients) in topology.elements.iter().zip(&topology.grad_phi) {
                fields.extend(element_demag_field(&full, nodes, gradients)?);
            }
            (None, "-grad(phi_full)", 1_u64, "source_mesh_tet4_elements")
        };
    let source_mesh_topology_sha256 =
        required_source_identity(provenance, "source_mesh_topology_sha256")?;
    let operator_input_signature_sha256 =
        required_source_identity(provenance, "operator_input_signature_sha256")?;
    let phase_constraint_sha256 = required_source_identity(provenance, "phase_constraint_sha256")?;
    let prefix = format!("eigen/mode_fields/sample_{sample_index:04}/mode_{mode_index:04}");
    let phi_path = format!("{prefix}/potential_full.bin");
    let h_path = format!("{prefix}/demag_element_full.bin");
    let phi_bytes = complex_bytes(full);
    let h_bytes = complex_bytes(fields);
    let mut potential_obj = serde_json::json!({
        "path": phi_path,
        "sha256": format!("sha256:{:x}", Sha256::digest(&phi_bytes)),
        "dtype": "float64",
        "byte_order": "little",
        "layout": "node_major_real_imag",
        "association": "source_mesh_nodes",
        "count": topology.n_nodes,
        "unit": "A"
    });
    if let (Some(obj), Some((source_order, dof_count, projection))) =
        (potential_obj.as_object_mut(), potential_meta_extra)
    {
        obj.insert("source_order".to_string(), serde_json::json!(source_order));
        obj.insert("potential_dof_count".to_string(), serde_json::json!(dof_count));
        obj.insert("export_projection".to_string(), serde_json::json!(projection));
        obj.insert(
            "coefficient_reference".to_string(),
            serde_json::json!({
                "path": format!("eigen/modes/mode_{mode_index:04}.json"),
                "real_field": "phi_real",
                "imag_field": "phi_imag",
                "basis": "native_mfem_h1_p2",
                "dof_layout": "native_mfem_h1_p2_true_dof_order",
                "count": dof_count
            }),
        );
    }
    let mut demag_obj = serde_json::json!({
        "path": h_path,
        "sha256": format!("sha256:{:x}", Sha256::digest(&h_bytes)),
        "dtype": "float64",
        "byte_order": "little",
        "layout": "element_major_xyz_real_imag",
        "association": demag_association,
        "count": topology.n_elements,
        "unit": "A/m",
        "reconstruction": demag_reconstruction,
        "recovery": if demag_source_order >= 2 { "mfem_h1_p2_quadrature" } else { "none" }
    });
    if demag_source_order >= 2 {
        if let Some(obj) = demag_obj.as_object_mut() {
            obj.insert("source_order".to_string(), serde_json::json!(demag_source_order));
            obj.insert(
                "potential_coefficient_reference".to_string(),
                serde_json::json!({
                    "path": format!("eigen/modes/mode_{mode_index:04}.json"),
                    "real_field": "phi_real",
                    "imag_field": "phi_imag",
                    "basis": "native_mfem_h1_p2",
                    "dof_layout": "native_mfem_h1_p2_true_dof_order",
                    "count": p2_phi_dof_count
                }),
            );
            obj.insert(
                "quadrature".to_string(),
                serde_json::json!({
                    "family": "MFEM_IntRules",
                    "order": 8,
                    "weight": "reference_weight_times_element_jacobian"
                }),
            );
        }
    }
    let manifest = serde_json::json!({
        "schema_version": "fem_modal_physical_potential.v1",
        "sample_index": sample_index, "mode_index": mode_index,
        "representation": "full_physical_phasor", "phasor_convention": "exp(+i*omega*t)",
        "reconstruction": "phi_full[node] = C_phi[node,class] * phi_reduced[class]",
        "normalization": "same_complex_scale_as_published_magnetization_mode",
        "source_mesh_topology_sha256": source_mesh_topology_sha256,
        "operator_input_signature_sha256": operator_input_signature_sha256,
        "phase_constraint_sha256": phase_constraint_sha256,
        "potential": potential_obj,
        "demag_field": demag_obj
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

    #[test]
    fn p2_element_field_flattening_validates_cardinality_and_finiteness() {
        let fields = [[
            Complex64::new(1.0, -2.0),
            Complex64::new(3.0, 4.0),
            Complex64::new(-5.0, 6.0),
        ]];
        assert_eq!(flatten_p2_element_fields(&fields, 1).unwrap(), fields[0]);
        assert!(flatten_p2_element_fields(&fields, 2).is_err());

        let non_finite = [[
            Complex64::new(f64::NAN, 0.0),
            Complex64::new(0.0, 0.0),
            Complex64::new(0.0, 0.0),
        ]];
        assert!(flatten_p2_element_fields(&non_finite, 1).is_err());
    }

    #[test]
    fn p2_prism_physical_artifact_references_full_mfem_coefficients() {
        let mesh = fullmag_ir::MeshIR {
            mesh_name: "p2_prism_artifact_fixture".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 1.0],
                [0.0, 1.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR {
                types: vec![fullmag_ir::FemCellTypeIR::Prism6],
                offsets: vec![0, 6],
                nodes: vec![0, 1, 2, 3, 4, 5],
                global_ordinals: vec![0],
                mesh_parts: Vec::new(),
            },
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
            boundary_markers: vec![1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        fullmag_ir::validate_mesh_for_execution(&mesh)
            .expect("prism fixture satisfies the admitted mesh contract");
        let topology = MeshTopology::from_ir(&mesh).expect("valid prism source topology");
        assert_eq!(topology.n_elements, 1);
        assert!(topology.elements.is_empty());
        assert!(topology.grad_phi.is_empty());

        let classes = (0..topology.n_nodes as u32).collect::<Vec<_>>();
        let phases = vec![Complex64::new(1.0, 0.0); topology.n_nodes];
        let phi_vertices = (0..topology.n_nodes)
            .map(|node| Complex64::new(mesh.nodes[node][0], 0.25 * node as f64))
            .collect::<Vec<_>>();
        let element_field = [[
            Complex64::new(-1.0, 0.5),
            Complex64::new(2.0, -0.25),
            Complex64::new(0.0, 3.0),
        ]];
        let provenance = serde_json::json!({
            "source_mesh_topology_sha256": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "operator_input_signature_sha256": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "phase_constraint_sha256": "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
        });
        let artifacts = physical_potential_artifacts_with_p2(
            &topology,
            &phi_vertices,
            topology.n_nodes,
            &classes,
            &phases,
            Some((&element_field, 18)),
            2,
            7,
            &provenance,
        )
        .expect("P2 fields are supported on mixed topology without P1 gradients");

        let potential = artifacts
            .iter()
            .find(|artifact| artifact.relative_path.ends_with("potential_full.bin"))
            .expect("vertex trace remains published");
        assert_eq!(potential.bytes.len(), topology.n_nodes * 16);
        let demag = artifacts
            .iter()
            .find(|artifact| artifact.relative_path.ends_with("demag_element_full.bin"))
            .expect("one physical P2 cell field is published");
        assert_eq!(demag.bytes.len(), 6 * 8);
        let manifest_artifact = artifacts
            .iter()
            .find(|artifact| artifact.relative_path.ends_with("physical_potential.v1.json"))
            .expect("P2 provenance manifest is published");
        let manifest: serde_json::Value =
            serde_json::from_slice(&manifest_artifact.bytes).expect("valid manifest JSON");
        assert_eq!(manifest["potential"]["count"], topology.n_nodes);
        assert_eq!(manifest["potential"]["export_projection"], "h1_p2_vertex_nodal_trace");
        assert_eq!(manifest["potential"]["coefficient_reference"]["path"], "eigen/modes/mode_0007.json");
        assert_eq!(manifest["potential"]["coefficient_reference"]["real_field"], "phi_real");
        assert_eq!(manifest["potential"]["coefficient_reference"]["dof_layout"], "native_mfem_h1_p2_true_dof_order");
        assert_eq!(manifest["potential"]["coefficient_reference"]["count"], 18);
        assert_eq!(manifest["demag_field"]["association"], "source_mesh_elements");
        assert_eq!(manifest["demag_field"]["count"], 1);
        assert_eq!(manifest["demag_field"]["recovery"], "mfem_h1_p2_quadrature");
        assert_eq!(manifest["demag_field"]["quadrature"]["order"], 8);
    }
}
