//! CPU MPI preferences for the ordinary Remote Engine. Dispatch requires a
//! separately qualified MPI-capable worker and is currently unavailable.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in super::super) enum CpuMpiFabric {
    InfinibandRequired,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct CpuMpiDefaults {
    pub(in super::super) nodes: u32,
    pub(in super::super) ranks_per_node: u32,
    pub(in super::super) fabric: CpuMpiFabric,
}

// Fields are serialized in canonical ASCII order for the MicroLab digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(in super::super) struct CpuMpiAllocation {
    fabric: CpuMpiFabric,
    memory_mib_per_node: u32,
    nodes: u32,
    ranks_per_node: u32,
    schema: String,
    threads_per_rank: u32,
}

impl PcssEngineDefaults {
    pub(super) fn cpu_mpi_allocation(&self) -> Result<Option<CpuMpiAllocation>, ApiError> {
        let Some(mpi) = self.cpu_mpi.as_ref() else {
            return Ok(None);
        };
        if self.requested_device != RequestedDevice::Cpu
            || !matches!(self.partition, Partition::Standard | Partition::ProximaCpu)
        {
            return Err(bad_request(
                "remote_engine_cpu_mpi_device_required",
                "CPU MPI requires device=cpu and the standard or proxima-cpu partition.".into(),
            ));
        }
        if !(1..=15).contains(&mpi.nodes)
            || !(mpi.ranks_per_node == 1 || (matches!(mpi.nodes, 2 | 3) && mpi.ranks_per_node == 2))
        {
            return Err(bad_request(
                "remote_engine_invalid_cpu_mpi_topology",
                "CPU MPI requires 1–15 nodes and one rank per node. Two ranks are supported only on 2 or 3 nodes.".into(),
            ));
        }
        if !(6..=124).contains(&self.num_cpus)
            || self.num_cpus % mpi.ranks_per_node != 0
            || !(24..=1024).contains(&self.memory_gb)
        {
            return Err(bad_request(
                "remote_engine_invalid_cpu_mpi_resources",
                "CPU MPI requires 6–124 solver CPUs per node divisible by ranks_per_node, plus 4 service CPUs, and 24–1024 GiB per node.".into(),
            ));
        }
        Ok(Some(CpuMpiAllocation {
            fabric: mpi.fabric,
            memory_mib_per_node: self.memory_gb * 1024,
            nodes: mpi.nodes,
            ranks_per_node: mpi.ranks_per_node,
            schema: "fullmag.microlab.cpu_mpi.v1".into(),
            threads_per_rank: self.num_cpus / mpi.ranks_per_node,
        }))
    }
}

impl RemoteEnginePolicy {
    /// A distributed Study request must survive every route through Compute.
    /// Check the authored resources before rendering scripts or loading assets.
    pub(super) fn check_study_resources(
        &self,
        scene: &fullmag_authoring::SceneDocument,
    ) -> Result<(), ApiError> {
        use fullmag_ir::compute_resources::{ComputeParallelismIR, ComputeTargetIR};

        let allocation = self.pcss_defaults.cpu_mpi_allocation()?;
        let study = &scene.study;
        let authored = study.compute_resources.as_ref();
        let conflict = |message: &str| {
            bad_request("remote_engine_study_mpi_conflict", message.to_string())
        };
        let Some(mpi) = allocation else {
            if authored.is_some_and(|r| matches!(r.parallelism, ComputeParallelismIR::Distributed { .. })) {
                return Err(conflict("This study requests distributed execution. The selected engine has no MPI allocation."));
            }
            return Ok(());
        };
        if !matches!(study.requested_device.as_str(), "auto" | "cpu")
            || study.requested_cpu_threads.is_some_and(|n| n != mpi.threads_per_rank)
        {
            return Err(conflict("The study device or thread count conflicts with the CPU MPI allocation."));
        }
        let Some(resources) = authored else { return Ok(()) };
        resources.validate().map_err(|errors| conflict(&errors.join(", ")))?;
        let layout = ComputeParallelismIR::Distributed {
            ranks: mpi.nodes * mpi.ranks_per_node,
            threads_per_rank: mpi.threads_per_rank,
            ranks_per_node: mpi.ranks_per_node,
            gpus_per_rank: 0,
        };
        if !matches!(resources.target, ComputeTargetIR::Pool { .. })
            || resources.gpu.is_some()
            || resources.parallelism != layout
        {
            return Err(conflict("The study requires a different target, device or rank layout."));
        }
        if [resources.cpu.native_threads, resources.cpu.blas_threads]
            .iter().any(|t| t.count().is_some_and(|n| n > mpi.threads_per_rank))
            || resources.ram.reservation_bytes.unwrap_or(0)
                > u64::from(mpi.memory_mib_per_node) * u64::from(mpi.nodes) * 1024 * 1024
        {
            return Err(conflict("The study exceeds the CPU MPI thread or memory budget."));
        }
        Ok(())
    }

    /// Refuse legacy workers for every remote target, including restored policies.
    pub(super) fn require_legacy_worker(&self, target: EngineTarget) -> Result<(), ApiError> {
        if target.is_remote() && self.pcss_defaults.cpu_mpi_allocation()?.is_some() {
            return Err(bad_request(
                "remote_engine_cpu_mpi_worker_unsupported",
                "This Remote Engine worker does not support CPU MPI. Select a single-node policy or use an explicitly supported CPU MPI workflow.".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn policy(nodes: u32, ranks_per_node: u32) -> RemoteEnginePolicy {
        let mut policy = RemoteEnginePolicy::default();
        policy.pcss_defaults.partition = Partition::Standard;
        policy.pcss_defaults.requested_device = RequestedDevice::Cpu;
        policy.pcss_defaults.num_cpus = 24;
        policy.pcss_defaults.memory_gb = 64;
        policy.pcss_defaults.cpu_mpi = Some(CpuMpiDefaults {
            nodes,
            ranks_per_node,
            fabric: CpuMpiFabric::InfinibandRequired,
        });
        policy
    }

    #[test]
    fn derives_all_supported_layouts_and_blocks_legacy_targets() {
        for (nodes, ranks) in (1..=15).map(|n| (n, 1)).chain([(2, 2), (3, 2)]) {
            let p = policy(nodes, ranks);
            assert!(p.validate().is_ok());
            let allocation = p.pcss_defaults.cpu_mpi_allocation().unwrap().unwrap();
            assert_eq!(
                serde_json::to_value(allocation).unwrap(),
                json!({
                    "schema": "fullmag.microlab.cpu_mpi.v1", "fabric": "infiniband_required",
                    "nodes": nodes, "ranks_per_node": ranks, "threads_per_rank": 24/ranks,
                    "memory_mib_per_node": 65536
                })
            );
            assert!(p.require_legacy_worker(EngineTarget::Local).is_ok());
            for target in [
                EngineTarget::PcssReserved,
                EngineTarget::PcssPerCompute,
                EngineTarget::PcssRunner,
            ] {
                assert_eq!(
                    p.require_legacy_worker(target).unwrap_err().code.as_deref(),
                    Some("remote_engine_cpu_mpi_worker_unsupported")
                );
            }
            let snippet = p.render_canonical_python_snippet();
            assert!(snippet.contains("\"infiniband_required\"},\n    reserved_duration="));
            assert!(snippet.contains(&format!(
                r#""nodes": {}, "ranks_per_node": {}"#,
                nodes, ranks
            )));
        }
    }

    #[test]
    fn authored_distributed_study_cannot_run_as_a_single_process_or_lose_its_budget() {
        for backend in ["fdm", "fem"] {
            let mut scene: fullmag_authoring::SceneDocument = serde_json::from_value(json!({
                "revision": 1,
                "study": {
                    "requested_backend": backend,
                    "requested_device": "auto",
                    "compute_resources": {
                        "schema_version": "compute_resources.v1",
                        "target": {"kind": "pool", "id": "test-pool"},
                        "parallelism": {"kind":"distributed", "ranks":5,
                            "threads_per_rank":6, "ranks_per_node":1, "gpus_per_rank":0}
                    }
                }
            })).unwrap();
            let mut p = policy(5, 1);
            p.pcss_defaults.num_cpus = 6;
            p.pcss_defaults.memory_gb = 24;
            let original = scene.clone();
            p.check_study_resources(&scene).unwrap();
            assert_eq!(scene, original);
            assert!(RemoteEnginePolicy::default().check_study_resources(&scene).is_err());
            assert!(policy(3, 1).check_study_resources(&scene).is_err());
            scene.study.requested_device = "gpu".into();
            assert!(p.check_study_resources(&scene).is_err());
            scene.study.requested_device = "cpu".into();
            scene.study.compute_resources.as_mut().unwrap().ram.reservation_bytes =
                Some(120 * 1024_u64.pow(3) + 1);
            assert!(p.check_study_resources(&scene).is_err());
        }
    }

    #[test]
    fn distributed_cpu_ir_rejects_gpu_intent_before_planning() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        let resources: fullmag_ir::compute_resources::ComputeResourcesIR =
            serde_json::from_value(json!({
                "schema_version": "compute_resources.v1",
                "target": {"kind":"pool", "id":"cpu-pool"},
                "parallelism": {"kind":"distributed", "ranks":5, "threads_per_rank":6,
                    "ranks_per_node":1, "gpus_per_rank":0}
            })).unwrap();
        resources.validate().unwrap();
        for (intent, valid) in [
            (json!({"device":"auto"}), true),
            (json!({"device":"cpu","gpu_count":0,"device_index":null}), true),
            (json!({"device":"gpu"}), false),
            (json!({"device":"cuda"}), false),
            (json!({"gpu_count":1}), false),
            (json!({"device_index":0}), false),
        ] {
            problem.problem_meta.runtime_metadata.insert("runtime_selection".into(), intent);
            assert_eq!(resources.validate_legacy_selection(&problem).is_ok(), valid);
        }
    }

    #[test]
    fn invalid_persisted_preferences_fail_closed() {
        for (nodes, ranks, cpus, memory) in [
            (0, 1, 24, 64),
            (16, 1, 24, 64),
            (10, 2, 24, 64),
            (2, 0, 24, 64),
            (2, 2, 7, 64),
            (1, 1, 5, 64),
            (1, 1, 125, 64),
            (1, 1, 24, 23),
        ] {
            let mut p = policy(nodes, ranks);
            p.pcss_defaults.num_cpus = cpus;
            p.pcss_defaults.memory_gb = memory;
            assert!(p.validate().is_err());
            assert!(p.require_legacy_worker(EngineTarget::PcssReserved).is_err());
        }
        let mut p = policy(10, 1);
        p.pcss_defaults.requested_device = RequestedDevice::Auto;
        assert!(p.validate().is_err());
        p.pcss_defaults.requested_device = RequestedDevice::Cpu;
        p.pcss_defaults.partition = Partition::Proxima;
        assert!(p.validate().is_err());
        let mut shared = policy(10, 1);
        shared.runner_id = Some(Uuid::new_v4());
        assert_eq!(
            shared.validate().unwrap_err().code.as_deref(),
            Some("remote_engine_cpu_mpi_worker_unsupported")
        );
    }
}
