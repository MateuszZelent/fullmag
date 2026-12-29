use crate::types::RunError;
use fullmag_ir::FemFrequencyResponsePlanIR;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Identity and raw input binding for the M0 vectors consumed by native FMR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrequencyResponseInputDescriptor {
    pub full_node_count: u64,
    pub native_node_count: u64,
    pub topology_fingerprint: String,
    pub equilibrium_sha256: String,
    pub magnetic_node_indices: Vec<u64>,
    pub magnetic_node_indices_sha256: String,
}

/// Describe the exact provided equilibrium slice and native magnetic-node order.
pub fn frequency_response_input_descriptor(
    plan: &FemFrequencyResponsePlanIR,
) -> Result<FrequencyResponseInputDescriptor, RunError> {
    if !matches!(plan.fe_order, 1 | 2) {
        return Err(invalid(
            "frequency-response input descriptor requires P1 or P2 magnetization",
        ));
    }
    if !plan.supports_accepted_equilibrium() {
        return Err(invalid(
            "FEM frequency-response P1 requires Provided or RelaxedInitialState. P2 requires Provided with vertex and edge coefficients.",
        ));
    }

    let full_node_count = u64::try_from(plan.equilibrium_magnetization.len())
        .map_err(|_| invalid("frequency-response full node count exceeds u64"))?;
    let magnetic_node_indices = super::frequency_response_magnetic_node_indices(plan).ok_or_else(
        || {
            invalid(
                "frequency-response input mesh and M0 node counts do not match or the native magnetic map is empty",
            )
        },
    )?;
    let native_node_count = u64::try_from(magnetic_node_indices.len())
        .map_err(|_| invalid("frequency-response native node count exceeds u64"))?;

    // Validate the exact index list selected by the native compaction helper
    // before converting it into the stable, serialized u64 representation.
    super::compact_node_index_map(plan.equilibrium_magnetization.len(), &magnetic_node_indices).ok_or_else(
        || {
            invalid(
                "frequency-response native magnetic node map has an out-of-range or duplicate index",
            )
        },
    )?;
    let magnetic_node_indices = magnetic_node_indices
        .into_iter()
        .map(|index| {
            u64::try_from(index)
                .map_err(|_| invalid("frequency-response magnetic node index exceeds u64"))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let topology_fingerprint = plan
        .mesh
        .mixed_topology_fingerprint_v3()
        .map_err(|reason| {
            invalid(format!(
                "frequency-response mesh topology fingerprint failed: {reason}"
            ))
        })?;

    let mut equilibrium_hasher = Sha256::new();
    for component in plan.equilibrium_magnetization.iter().flatten() {
        equilibrium_hasher.update(component.to_le_bytes());
    }
    let equilibrium_sha256 = format!("{:x}", equilibrium_hasher.finalize());

    let mut magnetic_node_indices_hasher = Sha256::new();
    for index in &magnetic_node_indices {
        magnetic_node_indices_hasher.update(index.to_le_bytes());
    }
    let magnetic_node_indices_sha256 = format!("{:x}", magnetic_node_indices_hasher.finalize());

    Ok(FrequencyResponseInputDescriptor {
        full_node_count,
        native_node_count,
        topology_fingerprint,
        equilibrium_sha256,
        magnetic_node_indices,
        magnetic_node_indices_sha256,
    })
}

/// Bind the accepted PG-BB control order as well as the actual field bytes.
/// No RF parameters enter this identity: changing the RF phase, frequency
/// or amplitude leaves the static equilibrium unchanged.
pub(crate) fn mapped_dg0_handoff_sha256(plan: &FemFrequencyResponsePlanIR) -> Result<String, RunError> {
    let dg0 = plan.dg0_material.as_ref().ok_or_else(|| invalid("Missing mapped DG0 material"))?;
    dg0.cell_fields(&plan.mesh, plan.material.damping).map_err(invalid)?;
    let descriptor = frequency_response_input_descriptor(plan)?;
    let edge_map = if plan.fe_order == 2 {
        Some(crate::p2_magnetization_space(&plan.mesh)?.map_sha256)
    } else {
        None
    };
    let static_inputs = serde_json::to_vec(&(
        "fullmag.fem.cpu.pg_bb.mapped_dg0.v1",
        descriptor.topology_fingerprint,
        descriptor.equilibrium_sha256,
        descriptor.magnetic_node_indices_sha256,
        descriptor.full_node_count,
        descriptor.native_node_count,
        plan.fe_order,
        edge_map,
        plan.hmax,
        &dg0.material_fingerprint,
        plan.external_field,
        &plan.demag_realization,
        &plan.air_box_config,
        &plan.exchange_bc,
    )).map_err(|error| invalid(format!("Cannot bind mapped DG0 equilibrium: {error}")))?;
    Ok(format!("sha256:{:x}", Sha256::digest(static_inputs)))
}

/// Bind the static inputs after the producer layout and the exact magnetic
/// support have been verified. New RF drives may reuse the same equilibrium.
pub(crate) fn mapped_uniform_handoff_sha256(plan: &FemFrequencyResponsePlanIR) -> Result<String, RunError> {
    if plan.dg0_material.is_some() || (!plan.is_lagrange_consistent() && plan.mesh.quadratic_geometry.is_none()) {
        return Err(invalid("Expected one uniform material on a mapped RF mesh"));
    }
    let descriptor = frequency_response_input_descriptor(plan)?;
    let edge_map = if plan.fe_order == 2 {
        Some(crate::p2_magnetization_space(&plan.mesh)?.map_sha256)
    } else {
        None
    };
    let static_inputs = serde_json::to_vec(&(
        if plan.is_lagrange_consistent() { "fullmag.fem.cpu.lagrange.tangent_newton.v1" } else { "fullmag.fem.cpu.pg_bb.mapped_uniform.v1" },
        descriptor.topology_fingerprint,
        descriptor.equilibrium_sha256,
        descriptor.magnetic_node_indices_sha256,
        plan.fe_order, edge_map, plan.hmax,
        plan.material.saturation_magnetisation, plan.material.exchange_stiffness,
        plan.external_field, &plan.demag_realization, &plan.air_box_config, &plan.exchange_bc,
    )).map_err(|error| invalid(format!("Cannot bind mapped equilibrium: {error}")))?;
    Ok(format!("sha256:{:x}", Sha256::digest(static_inputs)))
}

fn invalid(message: impl Into<String>) -> RunError {
    RunError {
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn shared_domain_plan(
        node_count: usize,
        magnetic_node_indices: &[usize],
    ) -> FemFrequencyResponsePlanIR {
        let mut plan = super::super::tests::minimal_frequency_response_plan();
        plan.mesh.nodes = (0..node_count)
            .map(|node_index| [node_index as f64, 0.0, 0.0])
            .collect();
        plan.equilibrium_magnetization = vec![[0.0; 3]; node_count];
        for node_index in magnetic_node_indices {
            plan.equilibrium_magnetization[*node_index] = [1.0, 0.0, 0.0];
        }
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        plan
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let digest = Sha256::digest(bytes);
        digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    }

    fn raw_magnetization_bytes(plan: &FemFrequencyResponsePlanIR) -> Vec<u8> {
        plan.equilibrium_magnetization
            .iter()
            .flat_map(|vector| vector.iter())
            .flat_map(|component| component.to_le_bytes())
            .collect()
    }

    fn node_index_bytes(indices: &[u64]) -> Vec<u8> {
        indices
            .iter()
            .flat_map(|index| index.to_le_bytes())
            .collect()
    }

    #[test]
    fn descriptor_uses_the_exact_nonprefix_shared_domain_native_map() {
        let plan = shared_domain_plan(7, &[1, 3, 4, 6]);

        let descriptor = frequency_response_input_descriptor(&plan)
            .expect("provided shared-domain M0 should be describable");

        assert_eq!(descriptor.full_node_count, 7);
        assert_eq!(descriptor.native_node_count, 4);
        assert_eq!(descriptor.magnetic_node_indices, vec![1, 3, 4, 6]);
        assert_eq!(
            descriptor.topology_fingerprint,
            plan.mesh.mixed_topology_fingerprint_v3().unwrap()
        );
    }

    #[test]
    fn descriptor_hashes_all_raw_m0_bits_and_ordered_u64_indices() {
        let mut plan = shared_domain_plan(7, &[1, 3, 4, 6]);
        plan.equilibrium_magnetization[0] = [-0.0, 0.0, 0.0];
        let raw_m0 = raw_magnetization_bytes(&plan);

        let descriptor = frequency_response_input_descriptor(&plan)
            .expect("provided shared-domain M0 should be describable");

        assert_eq!(descriptor.equilibrium_sha256, sha256_hex(&raw_m0));
        assert_eq!(
            descriptor.magnetic_node_indices_sha256,
            sha256_hex(&node_index_bytes(&[1, 3, 4, 6]))
        );

        plan.equilibrium_magnetization[0][0] = 0.0;
        let positive_zero_descriptor = frequency_response_input_descriptor(&plan)
            .expect("air-node signed zero does not change the compacted map");
        assert_ne!(
            descriptor.equilibrium_sha256,
            positive_zero_descriptor.equilibrium_sha256,
            "the raw equilibrium digest must preserve signed-zero bits, including air nodes"
        );
    }

    #[test]
    fn merged_domain_descriptor_keeps_all_nodes_in_full_order() {
        let mut plan = super::super::tests::minimal_frequency_response_plan();
        plan.mesh.nodes = (0..5)
            .map(|node_index| [node_index as f64, 0.0, 0.0])
            .collect();
        plan.equilibrium_magnetization = vec![[1.0, 0.0, 0.0]; 5];
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh;

        let descriptor = frequency_response_input_descriptor(&plan)
            .expect("merged magnetic mesh keeps the full node order");

        assert_eq!(descriptor.full_node_count, 5);
        assert_eq!(descriptor.native_node_count, 5);
        assert_eq!(descriptor.magnetic_node_indices, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn descriptor_rejects_empty_or_count_mismatched_shared_maps() {
        let empty = shared_domain_plan(4, &[]);
        assert!(frequency_response_input_descriptor(&empty).is_err());

        let mut mismatched = shared_domain_plan(4, &[0, 2]);
        mismatched.mesh.nodes.pop();
        assert!(frequency_response_input_descriptor(&mismatched).is_err());
    }

    #[test]
    fn descriptor_rejects_artifact_equilibrium_and_incomplete_p2() {
        let mut artifact = shared_domain_plan(4, &[0, 2]);
        artifact.equilibrium = fullmag_ir::EquilibriumSourceIR::Artifact {
            path: "state.json".to_string(),
        };
        assert!(frequency_response_input_descriptor(&artifact).is_err());

        let mut p2 = shared_domain_plan(4, &[0, 2]);
        p2.fe_order = 2;
        assert!(frequency_response_input_descriptor(&p2).is_err());

        let mut relaxed = shared_domain_plan(4, &[0, 2]);
        relaxed.equilibrium = fullmag_ir::EquilibriumSourceIR::RelaxedInitialState;
        let relaxed_descriptor = frequency_response_input_descriptor(&relaxed)
            .expect("materialized relaxed-initial-state equilibrium should be describable");
        assert_eq!(relaxed_descriptor.native_node_count, 2);
    }
}
