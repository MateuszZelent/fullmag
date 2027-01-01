//! CPU MPI preferences and admission for the ordinary Remote Engine.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in super::super) enum CpuMpiFabric {
    InfinibandRequired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in super::super) enum CpuMpiMode {
    PcssPerCompute,
    PcssReserved,
    PcssRunner,
    Headless,
    #[serde(rename = "remote-controlled")]
    RemoteControlled,
    Remote,
    Pool,
}

impl CpuMpiMode {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::PcssPerCompute => "pcss_per_compute",
            Self::PcssReserved => "pcss_reserved",
            Self::PcssRunner => "pcss_runner",
            Self::Headless => "headless",
            Self::RemoteControlled => "remote-controlled",
            Self::Remote => "remote",
            Self::Pool => "pool",
        }
    }

    pub(super) fn requires_project(self) -> bool {
        matches!(self, Self::Headless | Self::RemoteControlled | Self::Remote | Self::Pool)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct CpuMpiDefaults {
    pub(in super::super) nodes: u32,
    pub(in super::super) ranks_per_node: u32,
    pub(in super::super) fabric: CpuMpiFabric,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in super::super) mode: Option<CpuMpiMode>,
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
    /// MPI leases are managed by the authenticated MPI gateway, independently
    /// of legacy runner and reservation bindings.
    pub(super) fn require_study_mpi(&self, target: EngineTarget) -> Result<(), ApiError> {
        if self.pcss_defaults.cpu_mpi_allocation()?.is_none()
            || target != EngineTarget::PcssPerCompute
            || self.runner_id.is_some()
            || self.continue_run_id.is_some()
            || !self.stage_overrides.is_empty()
        {
            return Err(bad_request(
                "remote_engine_cpu_mpi_route",
                "Route the study to PCSS Per Compute with a separate CPU MPI mode and no legacy runner or stage overrides.".into(),
            ));
        }
        let mode = self.pcss_defaults.cpu_mpi.as_ref().and_then(|m| m.mode)
            .unwrap_or(CpuMpiMode::PcssPerCompute);
        if mode.requires_project() != self.pcss_defaults.project_id.is_some()
            || self.pcss_defaults.project_id == Some(0)
        {
            return Err(bad_request(
                "remote_engine_cpu_mpi_project",
                "Select a positive MicroLab project only for project-scoped MPI modes.".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn check_mpi_request(
        &self,
        request: &CreateHybridRunRequest,
        session: &str,
    ) -> Result<(), ApiError> {
        let p = &self.pcss_defaults;
        if self.stage_override_session_id.as_deref() != Some(session)
            || request.project_id.is_some_and(|id| Some(id) != p.project_id)
            || request.reservation_id.is_some()
            || request.output_directory.is_some()
            || p.output_directory.as_deref().is_some_and(|s| !s.trim().is_empty())
        {
            return Err(bad_request(
                "remote_engine_cpu_mpi_scope",
                "Apply MPI settings to this session. Use its project, default results folder and a new MPI allocation.".into(),
            ));
        }
        if !p.per_compute_time_limit.ends_with(":00")
            || (p.cpu_mpi.as_ref().and_then(|mpi| mpi.mode) == Some(CpuMpiMode::Remote)
                && (p.num_cpus > 44 || p.memory_gb > 700))
        {
            return Err(bad_request(
                "remote_engine_cpu_mpi_limits",
                "Use a whole-minute MPI limit. Remote mode allows at most 44 solver CPUs and 700 GiB per node.".into(),
            ));
        }
        Ok(())
    }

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
            mode: None,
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
    fn study_modes_require_exact_project_scope_and_independent_mpi_routing() {
        let modes = [
            CpuMpiMode::PcssPerCompute, CpuMpiMode::PcssReserved, CpuMpiMode::PcssRunner,
            CpuMpiMode::Headless, CpuMpiMode::RemoteControlled, CpuMpiMode::Remote,
            CpuMpiMode::Pool,
        ];
        for mode in modes {
            let mut p = policy(5, 1);
            p.pcss_defaults.cpu_mpi.as_mut().unwrap().mode = Some(mode);
            p.stage_override_session_id = Some("session-1".into());
            p.pcss_defaults.project_id = if mode.requires_project() { Some(31) } else { None };
            assert_eq!(serde_json::to_value(mode).unwrap(), json!(mode.as_str()));
            assert!(p.require_study_mpi(EngineTarget::PcssPerCompute).is_ok());
            assert!(p.require_study_mpi(EngineTarget::PcssRunner).is_err());
            p.pcss_defaults.project_id = if mode.requires_project() { None } else { Some(31) };
            assert!(p.require_study_mpi(EngineTarget::PcssPerCompute).is_err());
            p.pcss_defaults.project_id = if mode.requires_project() { Some(31) } else { None };
            p.runner_id = Some(Uuid::new_v4());
            assert!(p.require_study_mpi(EngineTarget::PcssPerCompute).is_err());
        }
    }

    #[test]
    fn study_rejects_conflicting_session_project_and_legacy_settings() {
        let mut p = policy(5, 1);
        let mut req: CreateHybridRunRequest = serde_json::from_value(json!({"name":"run"})).unwrap();
        let sid = "session-111111111111111111111111";
        assert!(p.check_mpi_request(&req, sid).is_err());
        p.stage_override_session_id = Some(sid.into());
        assert!(p.check_mpi_request(&req, sid).is_ok());
        req.project_id = Some(31);
        assert!(p.check_mpi_request(&req, sid).is_err());
        p.pcss_defaults.project_id = Some(31);
        p.pcss_defaults.cpu_mpi.as_mut().unwrap().mode = Some(CpuMpiMode::Remote);
        assert!(p.check_mpi_request(&req, sid).is_ok());
        p.pcss_defaults.per_compute_time_limit = "00:02:30".into();
        assert!(p.check_mpi_request(&req, sid).is_err());
        p.pcss_defaults.per_compute_time_limit = "00:02:00".into();
        req.reservation_id = Some("legacy".into());
        assert!(p.check_mpi_request(&req, sid).is_err());
        req.reservation_id = None;
        req.output_directory = Some("custom".into());
        assert!(p.check_mpi_request(&req, sid).is_err());
    }

    #[test]
    fn portable_snippet_preserves_mode_without_embedding_project_identity() {
        for mode in [CpuMpiMode::PcssPerCompute, CpuMpiMode::PcssReserved,
            CpuMpiMode::PcssRunner, CpuMpiMode::Headless, CpuMpiMode::RemoteControlled,
            CpuMpiMode::Remote, CpuMpiMode::Pool] {
            let mut p = policy(5, 1);
            p.pcss_defaults.cpu_mpi.as_mut().unwrap().mode = Some(mode);
            p.pcss_defaults.project_id = mode.requires_project().then_some(987654321);
            let snippet = p.render_canonical_python_snippet();
            assert!(snippet.contains(&format!("\"mode\": \"{}\"", mode.as_str())));
            assert!(!snippet.contains("987654321"));
            assert_eq!(snippet.contains("project_id=project_id"), mode.requires_project());
            assert_eq!(snippet.contains("project_id = None"), mode.requires_project());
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
