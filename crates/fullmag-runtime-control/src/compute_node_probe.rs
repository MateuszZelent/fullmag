//! Bounded host sampling for the durable compute-node resource.
//!
//! Missing topology, affinity, quota, or runtime capabilities stay explicit.
//! A sample is observation only; it never creates a scheduler offer.

use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
    path::Path,
    process::{Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::process_environment::remove_local_compute_operator_token;
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use chrono::{DateTime, Utc};
use fullmag_session::{
    compute_node_snapshot::{
        ComputeNodeSample, ComputeNodeSnapshot, ComputeNodeSnapshotData, CpuLogicalProcessor,
        CpuOsConstraints, CpuQuota, CpuSnapshot, CpuTopology, EnforcementSnapshot,
        EnforcementStatus, GpuDeviceSnapshot, GpuPartition, MemorySnapshot,
        Observation, Reported,
        SampleSource, UnavailableReason,
    },
    host_resource_ledger::{HostInventoryOwnerDescriptor, HostResourceLedger, HostRuntimeReadiness},
    repository_path::read_bounded_regular_file,
};

const NVIDIA_SAMPLE_TIMEOUT: Duration = Duration::from_secs(10);
const NVIDIA_NVML_SAMPLE_TIMEOUT: Duration = Duration::from_secs(5);
// Cold Docker initialization can collect three inventories within its 60 s
// parent timeout. Bound each scan to 5 s for SMI and 12 s for all NVML children.
const NVIDIA_INITIAL_SAMPLE_TIMEOUT: Duration = Duration::from_secs(5);
const NVIDIA_NVML_INITIAL_SCAN_TIMEOUT: Duration = Duration::from_secs(12);
const NVIDIA_MEMORY_MIB: u64 = 1024 * 1024;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DockerHostCpuMax {
    #[serde(deserialize_with = "required_nullable_u64")]
    quota_micros: Option<u64>,
    #[serde(deserialize_with = "required_nullable_u64")]
    period_micros: Option<u64>,
}

/// Root/VM facts published by the existing privileged maintenance helper.
/// Container quotas remain separate process constraints, never host identity.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DockerHostCapacity {
    schema: String,
    scope: String,
    project_id: String,
    daemon_id_sha256: String,
    boot_id: String,
    allowed_cpu_ids: Vec<u32>,
    cpu_max: DockerHostCpuMax,
    #[serde(deserialize_with = "required_nullable_u64")]
    memory_max_bytes: Option<u64>,
    kernel_memory_total_bytes: u64,
    docker_cpu_count: u64,
    docker_memory_total_bytes: u64,
}

fn required_nullable_u64<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<u64>, D::Error> {
    serde::Deserialize::deserialize(deserializer)
}

impl DockerHostCapacity {
    fn cpu_quota(&self) -> Result<CpuQuota> {
        match (self.cpu_max.quota_micros, self.cpu_max.period_micros) {
            // The true cgroup v2 root has no cpu.max file.
            (None, None) => Ok(CpuQuota::Unlimited),
            (None, Some(period)) if period > 0 => Ok(CpuQuota::Unlimited),
            (Some(quota), Some(period)) if period > 0 => {
                let millis = u64::try_from(u128::from(quota) * 1000 / u128::from(period))
                    .context("Docker root CPU capacity overflowed")?;
                if millis == 0 {
                    bail!("Docker root CPU quota has no positive milli-CPU capacity");
                }
                Ok(CpuQuota::Limited {
                    capacity_millis: millis,
                })
            }
            _ => bail!("Docker root CPU quota/period binding is invalid"),
        }
    }

    fn allowed_cpu_ids(&self, topology: &CpuTopology) -> Result<BTreeSet<u32>> {
        if self.allowed_cpu_ids.is_empty()
            || self
                .allowed_cpu_ids
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
            || u64::try_from(self.allowed_cpu_ids.len())? > self.docker_cpu_count
        {
            bail!("Docker root CPU mask must be nonempty, sorted and within Docker capacity");
        }
        let online: BTreeSet<u32> = topology.logical_cpus.iter().map(|cpu| cpu.id).collect();
        let allowed: BTreeSet<u32> = self.allowed_cpu_ids.iter().copied().collect();
        if !allowed.is_subset(&online) {
            bail!("Docker root CPU mask differs from the observed CPU topology");
        }
        Ok(allowed)
    }

    fn memory(&self, mut observed: MemoryObservation) -> Result<MemoryObservation> {
        if self.kernel_memory_total_bytes == 0
            || self.docker_memory_total_bytes == 0
            || self.memory_max_bytes == Some(0)
            || observed.total_bytes != self.kernel_memory_total_bytes
        {
            bail!("Docker host memory descriptor differs from the current kernel observation");
        }
        observed.total_bytes = observed
            .total_bytes
            .min(self.docker_memory_total_bytes)
            .min(self.memory_max_bytes.unwrap_or(u64::MAX));
        observed.available_bytes = observed.available_bytes.min(observed.total_bytes);
        validate_memory(observed)
    }
}

fn docker_host_capacity_from_environment() -> Result<Option<DockerHostCapacity>> {
    let (path, digest) = match (
        std::env::var_os("FULLMAG_DOCKER_HOST_CAPACITY_PATH"),
        std::env::var_os("FULLMAG_DOCKER_HOST_CAPACITY_SHA256"),
    ) {
        (None, None) => return Ok(None),
        (Some(path), Some(digest)) => (path, digest),
        _ => bail!("Docker host capacity path and digest must be set together"),
    };
    if std::env::var("FULLMAG_DOCKER_HOST_EXECUTION").as_deref() != Ok("1")
        || std::env::var("FULLMAG_HOST_LEDGER_PROFILE").as_deref() != Ok("host-ledger-v1")
    {
        bail!("Docker host capacity requires the explicit managed host profile");
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, digest);
        bail!("Docker root capacity is supported only in the Linux runtime");
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let digest = digest
            .into_string()
            .map_err(|_| anyhow::anyhow!("invalid Docker capacity digest"))?;
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            bail!("Docker host capacity digest must be lowercase SHA-256");
        }
        let root = Path::new("/host-ledger");
        let relative = format!("capacity/{digest}.json");
        if std::path::PathBuf::from(path) != root.join(&relative) {
            bail!("Docker host capacity path differs from its immutable descriptor");
        }
        for directory in [root.to_path_buf(), root.join("capacity")] {
            let metadata = std::fs::symlink_metadata(directory)?;
            if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
                bail!("Docker host capacity directory is not root-controlled");
            }
        }
        let metadata = std::fs::symlink_metadata(root.join(&relative))?;
        if !metadata.is_file()
            || metadata.uid() != 0
            || metadata.nlink() != 1
            || metadata.mode() & 0o222 != 0
        {
            bail!("Docker host capacity descriptor is not immutable and root-owned");
        }
        let bytes = read_bounded_regular_file(root, &relative, 64 * 1024)?;
        if format!("{:x}", Sha256::digest(&bytes)) != digest {
            bail!("Docker host capacity bytes differ from the pinned digest");
        }
        let capacity: DockerHostCapacity =
            serde_json::from_slice(&bytes).context("decode Docker host capacity descriptor")?;
        if capacity.schema != "fullmag.docker-host-capacity.v1"
            || capacity.scope != "docker_vm_root"
            || std::env::var("FULLMAG_DOCKER_HOST_ID").as_deref()
                != Ok(capacity.daemon_id_sha256.as_str())
            || std::env::var("FULLMAG_HOST_LEDGER_PROJECT_ID").as_deref()
                != Ok(capacity.project_id.as_str())
            || format!("linux-boot-{}", capacity.boot_id) != current_host_boot_id(Utc::now())?
            || capacity.docker_cpu_count == 0
            || capacity.kernel_memory_total_bytes == 0
            || capacity.docker_memory_total_bytes == 0
            || capacity.memory_max_bytes == Some(0)
            || capacity.allowed_cpu_ids.is_empty()
            || capacity
                .allowed_cpu_ids
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
            || u64::try_from(capacity.allowed_cpu_ids.len())? > capacity.docker_cpu_count
        {
            bail!("Docker host capacity scope, project, daemon or boot differs");
        }
        capacity.cpu_quota()?;
        Ok(Some(capacity))
    }
}

/// True only after validating the pinned root/VM descriptor. An invalid
/// explicit descriptor never falls back to consumer-scoped inventory.
pub fn docker_host_capacity_is_configured() -> Result<bool> {
    Ok(docker_host_capacity_from_environment()?.is_some())
}

pub struct ProcessCpuCapacity {
    pub allowed_cpu_ids: BTreeSet<u32>,
    pub cpu_millis: u64,
}

/// Observe the actual consumer constraints independently of global inventory.
pub fn current_process_cpu_capacity() -> Result<ProcessCpuCapacity> {
    let topology = observe_cpu_topology()?;
    let allowed_cpu_ids = observe_allowed_cpu_ids(&topology)?;
    let quota = observe_cpu_quota()?;
    let cpu_millis =
        effective_cpu_capacity_millis(Ok(0), &Ok(allowed_cpu_ids.clone()), &Ok(quota))?;
    if cpu_millis == 0 {
        bail!("current process has no positive CPU capacity");
    }
    Ok(ProcessCpuCapacity {
        allowed_cpu_ids,
        cpu_millis,
    })
}

/// The managed Docker consumer's memory ceiling, including all visible v2
/// ancestors. This is separate from the root/VM memory in shared inventory.
#[cfg(target_os = "linux")]
pub fn current_process_memory_capacity_bytes() -> Result<u64> {
    let memberships =
        parse_linux_cgroup_memberships(&std::fs::read_to_string("/proc/self/cgroup")?)?;
    let mounts = parse_linux_cgroup_mounts(&std::fs::read_to_string("/proc/self/mountinfo")?)?;
    let membership = memberships
        .iter()
        .find(|entry| entry.version == LinuxCgroupVersion::V2)
        .context("Docker memory capacity requires a unified cgroup membership")?;
    let mount = mounts
        .iter()
        .filter(|mount| {
            mount.version == LinuxCgroupVersion::V2 && membership.path.starts_with(&mount.root)
        })
        .min_by_key(|mount| mount.root.components().count())
        .context("Docker memory capacity requires a matching cgroup v2 mount")?;
    let mut current = linux_cgroup_mount_path(&membership.path, &mount.root, &mount.mount_point)?;
    let mut limit = observe_memory()?.total_bytes;
    let mut observed = false;
    loop {
        match std::fs::read_to_string(current.join("memory.max")) {
            Ok(raw) => {
                observed = true;
                let value = raw.trim();
                if value != "max" {
                    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                        bail!("invalid cgroup v2 memory.max");
                    }
                    limit = limit.min(value.parse::<u64>().context("parse cgroup v2 memory.max")?);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("read cgroup v2 memory.max"),
        }
        if current == mount.mount_point {
            break;
        }
        if !current.starts_with(&mount.mount_point) || !current.pop() {
            bail!("Docker memory cgroup path escaped its mount point");
        }
    }
    if !observed || limit == 0 {
        bail!("Docker consumer memory capacity is not proven positive");
    }
    Ok(limit)
}

#[cfg(not(target_os = "linux"))]
pub fn current_process_memory_capacity_bytes() -> Result<u64> {
    bail!("Docker consumer memory capacity requires the Linux runtime")
}

#[derive(Debug)]
enum NvidiaProbeUnavailableKind {
    Launch(std::io::Error),
    Poll(std::io::Error),
    Collect(std::io::Error),
    Timeout,
    Exited {
        status: ExitStatus,
        stderr: String,
    },
}

#[derive(Debug)]
struct NvidiaProbeUnavailable {
    kind: NvidiaProbeUnavailableKind,
}

impl NvidiaProbeUnavailable {
    fn launch(error: std::io::Error) -> Self {
        Self {
            kind: NvidiaProbeUnavailableKind::Launch(error),
        }
    }

    fn poll(error: std::io::Error) -> Self {
        Self {
            kind: NvidiaProbeUnavailableKind::Poll(error),
        }
    }

    fn collect(error: std::io::Error) -> Self {
        Self {
            kind: NvidiaProbeUnavailableKind::Collect(error),
        }
    }

    fn timeout() -> Self {
        Self {
            kind: NvidiaProbeUnavailableKind::Timeout,
        }
    }

    fn exited(status: ExitStatus, stderr: String) -> Self {
        Self {
            kind: NvidiaProbeUnavailableKind::Exited { status, stderr },
        }
    }

    fn reason(&self) -> UnavailableReason {
        match &self.kind {
            NvidiaProbeUnavailableKind::Launch(error)
                if error.kind() == std::io::ErrorKind::NotFound =>
            {
                UnavailableReason::SourceUnavailable
            }
            _ => UnavailableReason::ProbeFailed,
        }
    }

    fn is_warm_recoverable(&self) -> bool {
        match &self.kind {
            NvidiaProbeUnavailableKind::Timeout => true,
            NvidiaProbeUnavailableKind::Launch(error)
                if error.kind() == std::io::ErrorKind::NotFound => true,
            _ => false,
        }
    }
}

impl fmt::Display for NvidiaProbeUnavailable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            NvidiaProbeUnavailableKind::Launch(error) => {
                write!(formatter, "launch nvidia-smi: {error}")
            }
            NvidiaProbeUnavailableKind::Poll(error) => {
                write!(formatter, "poll nvidia-smi: {error}")
            }
            NvidiaProbeUnavailableKind::Collect(error) => {
                write!(formatter, "collect nvidia-smi output: {error}")
            }
            NvidiaProbeUnavailableKind::Timeout => {
                formatter.write_str("nvidia-smi exceeded its bounded sampling timeout")
            }
            NvidiaProbeUnavailableKind::Exited { status, stderr } => {
                write!(formatter, "nvidia-smi exited with {status}: {stderr}")
            }
        }
    }
}

impl Error for NvidiaProbeUnavailable {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.kind {
            NvidiaProbeUnavailableKind::Launch(error)
            | NvidiaProbeUnavailableKind::Poll(error)
            | NvidiaProbeUnavailableKind::Collect(error) => Some(error),
            NvidiaProbeUnavailableKind::Timeout | NvidiaProbeUnavailableKind::Exited { .. } => None,
        }
    }
}

/// Collect one bounded host sample and assign its durable revisions from the
/// last snapshot stored by the shared host ledger.
pub fn sample_compute_node(
    ledger: &HostResourceLedger,
    previous: Option<&ComputeNodeSnapshot>,
) -> Result<ComputeNodeSnapshot> {
    sample_compute_node_with_advanced_timestamp(previous, move || {
        sample_compute_node_inner(
            ledger.node_id(),
            ledger.owner_id(),
            ledger.policy().owner_epoch,
            None,
            previous,
            None,
        )
    })
}

/// Collect one host observation pinned to the active shared-host inventory owner.
pub fn sample_compute_node_for_owner(
    ledger: &HostResourceLedger,
    owner: &HostInventoryOwnerDescriptor,
    previous: Option<&ComputeNodeSnapshot>,
) -> Result<ComputeNodeSnapshot> {
    sample_compute_node_with_advanced_timestamp(previous, move || {
        sample_compute_node_inner(
            ledger.node_id(),
            ledger.owner_id(),
            ledger.policy().owner_epoch,
            Some(owner),
            previous,
            None,
        )
    })
}

/// Collect a host observation with the typed native FEM/GPU ABI result. The
/// readiness result is injected rather than inferred from `nvidia-smi`.
pub fn sample_compute_node_for_owner_with_readiness(
    ledger: &HostResourceLedger,
    owner: &HostInventoryOwnerDescriptor,
    previous: Option<&ComputeNodeSnapshot>,
    readiness: &HostRuntimeReadiness,
) -> Result<ComputeNodeSnapshot> {
    sample_compute_node_with_advanced_timestamp(previous, move || {
        sample_compute_node_inner(
            ledger.node_id(),
            ledger.owner_id(),
            ledger.policy().owner_epoch,
            Some(owner),
            previous,
            Some(readiness),
        )
    })
}

/// Probe a host before a ledger exists, using identities supplied by the
/// canonical host-profile initializer.
pub fn sample_compute_node_for_identity(
    node_id: String,
    runtime_owner_id: String,
    owner_epoch: u64,
    host_owner: &HostInventoryOwnerDescriptor,
    previous: Option<&ComputeNodeSnapshot>,
    readiness: &HostRuntimeReadiness,
) -> Result<ComputeNodeSnapshot> {
    sample_compute_node_with_advanced_timestamp(previous, move || {
        sample_compute_node_inner(
            node_id.clone(),
            runtime_owner_id.clone(),
            owner_epoch,
            Some(host_owner),
            previous,
            Some(readiness),
        )
    })
}

/// Probe a host before a ledger exists for FDM-only GPU/CPU builds that use a
/// `host_resource_ledger_policy.v1` ledger (without native FEM readiness).
pub fn sample_compute_node_for_identity_without_readiness(
    node_id: String,
    runtime_owner_id: String,
    owner_epoch: u64,
    host_owner: &HostInventoryOwnerDescriptor,
    previous: Option<&ComputeNodeSnapshot>,
) -> Result<ComputeNodeSnapshot> {
    sample_compute_node_with_advanced_timestamp(previous, move || {
        sample_compute_node_inner(
            node_id.clone(),
            runtime_owner_id.clone(),
            owner_epoch,
            Some(host_owner),
            previous,
            None,
        )
    })
}

const SAMPLE_TIMESTAMP_RETRY_WINDOW: Duration = Duration::from_secs(5);
const SAMPLE_TIMESTAMP_RETRY_INTERVAL: Duration = Duration::from_millis(50);

fn sample_compute_node_with_advanced_timestamp(
    previous: Option<&ComputeNodeSnapshot>,
    capture: impl FnMut() -> Result<ComputeNodeSnapshot>,
) -> Result<ComputeNodeSnapshot> {
    retry_sample_until_timestamp_advances(
        capture,
        move |candidate| {
            let previous = previous?;
            candidate.sample_does_not_advance(previous).then(|| {
                format!(
                    "previous_boot_monotonic_ns={:?}, current_boot_monotonic_ns={:?}, previous_collected_at={}, current_collected_at={}",
                    previous.sample.boot_monotonic_ns,
                    candidate.sample.boot_monotonic_ns,
                    previous.sample.collected_at.to_rfc3339(),
                    candidate.sample.collected_at.to_rfc3339(),
                )
            })
        },
        Instant::now,
        thread::sleep,
    )
}

fn retry_sample_until_timestamp_advances<T, Capture, RetryReason, Clock, Wait>(
    mut capture: Capture,
    mut retry_reason: RetryReason,
    mut now: Clock,
    mut wait: Wait,
) -> Result<T>
where
    Capture: FnMut() -> Result<T>,
    RetryReason: FnMut(&T) -> Option<String>,
    Clock: FnMut() -> Instant,
    Wait: FnMut(Duration),
{
    // This is a retry budget measured between capture attempts. A capture is
    // not interruptible, so the complete call may outlast the window; an
    // advancing result from a slow capture remains valid.
    let deadline = now() + SAMPLE_TIMESTAMP_RETRY_WINDOW;
    loop {
        let candidate = capture()?;
        let Some(reason) = retry_reason(&candidate) else {
            return Ok(candidate);
        };
        if now() >= deadline {
            bail!(
                "compute-node sample retry window elapsed after a non-advancing timestamp: {reason}"
            );
        }
        // The timestamp is taken again after a fresh probe. Waiting here
        // handles a short wall-clock rollback or coarse host clock without
        // fabricating a timestamp or relaxing the ledger's monotonicity rule.
        wait(SAMPLE_TIMESTAMP_RETRY_INTERVAL);
    }
}

#[cfg(test)]
fn sample_timestamp_is_non_advancing(
    previous: Option<(&str, &str, &DateTime<Utc>)>,
    candidate: (&str, &str, &DateTime<Utc>),
) -> bool {
    let Some((previous_node_id, previous_boot_id, previous_collected_at)) = previous else {
        return false;
    };
    previous_node_id == candidate.0
        && previous_boot_id == candidate.1
        && candidate.2 <= previous_collected_at
}

/// Read and validate the bounded typed native FEM/GPU readiness ABI result.
/// Query the in-process native FEM/GPU ABI and the current physical GPU
/// inventory.  This is the production initializer path; a JSON readiness file
/// remains available only for typed fixture tests and is never its authority.
pub fn probe_native_fem_gpu_readiness() -> Result<HostRuntimeReadiness> {
    let build = fullmag_build_info::identity();
    let source_snapshot_sha256 = build.source_snapshot_sha256.to_owned();
    let status = fullmag_runner::native_fem_gpu_status();
    if !fullmag_runner::is_native_fem_gpu_available() || !status.available {
        bail!(
            "native FEM/GPU ABI is unavailable: {}",
            status.reason_gpu
        );
    }
    if !status.cpu_available {
        bail!("native FEM/GPU ABI has no usable FEM CPU lane");
    }
    if status.visible_cuda_device_count < 1 || status.resolved_gpu_index < 0 {
        bail!(
            "native FEM/GPU ABI must expose at least one resolved CUDA device (visible={}, resolved={})",
            status.visible_cuda_device_count,
            status.resolved_gpu_index
        );
    }
    if status.memory_total_bytes == 0 || status.memory_free_bytes > status.memory_total_bytes {
        bail!("native FEM/GPU ABI returned invalid CUDA memory bounds");
    }

    let devices = discover_nvidia_gpus(None)?;
    if devices.len() != usize::try_from(status.visible_cuda_device_count)? {
        bail!(
            "native CUDA visibility ({}) differs from the current NVIDIA inventory ({})",
            status.visible_cuda_device_count,
            devices.len()
        );
    }
    let mut gpu_runtime_compatibility = BTreeMap::new();
    for device in devices {
        if !matches!(
            &device.partition,
            Reported::Available {
                value: GpuPartition::FullDevice
            }
        ) {
            bail!(
                "native FEM/GPU readiness requires a full physical GPU partition for {}",
                device.uuid
            );
        }
        if !matches!(
            &device.vram_bytes,
            Reported::Available { value } if *value > 0
        ) {
            bail!(
                "native FEM/GPU readiness requires positive VRAM for {}",
                device.uuid
            );
        }
        gpu_runtime_compatibility.insert(device.uuid, vec!["fem.gpu".to_owned()]);
    }
    if gpu_runtime_compatibility.is_empty() {
        bail!("native FEM/GPU ABI exposed no physical GPU UUID");
    }
    let cuda_uuids = crate::cuda_device_identity::discover_cuda_device_uuids()?;
    let cuda_uuid_set = cuda_uuids.into_iter().collect::<BTreeSet<_>>();
    let nvidia_uuid_set = gpu_runtime_compatibility
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    if cuda_uuid_set != nvidia_uuid_set {
        bail!(
            "CUDA Driver API UUIDs differ from the current NVIDIA inventory"
        );
    }

    // Keep this identity independent of transient free memory and probe
    // diagnostics. It binds persisted readiness to this build and the ABI
    // selection/enforcement result that was actually observed.
    let runtime_identity_sha256 = native_fem_gpu_runtime_identity(
        build.git_commit,
        &source_snapshot_sha256,
        &status,
    );
    let readiness = HostRuntimeReadiness {
        schema_version: fullmag_session::host_resource_ledger::HOST_RUNTIME_READINESS_SCHEMA_V1
            .to_owned(),
        status: "ready".to_owned(),
        source_kind: "native_fem_gpu_abi".to_owned(),
        source_snapshot_sha256,
        runtime_identity_sha256,
        capabilities: vec!["fem.gpu".to_owned()],
        gpu_runtime_compatibility,
        gpu_visibility: EnforcementStatus::Supported,
        inventory_sha256: None,
        capabilities_sha256: None,
    };
    readiness.validate_probe()?;
    Ok(readiness)
}

/// Revalidate the persisted native ABI identity against this exact binary.
/// The caller-provided readiness record cannot manufacture a current GPU
/// capability or silently survive a source/runtime image change.
pub fn validate_native_fem_gpu_readiness(readiness: &HostRuntimeReadiness) -> Result<()> {
    readiness.validate_probe()?;
    let build = fullmag_build_info::identity();
    if readiness.source_snapshot_sha256 != build.source_snapshot_sha256 {
        bail!(
            "native readiness source identity differs from the running build"
        );
    }
    let status = fullmag_runner::native_fem_gpu_status();
    if !fullmag_runner::is_native_fem_gpu_available()
        || !status.available
        || !status.cpu_available
    {
        bail!(
            "native FEM/GPU ABI is no longer available: {}",
            status.reason_gpu
        );
    }
    if status.visible_cuda_device_count < 1 || status.resolved_gpu_index < 0 {
        bail!(
            "native FEM/GPU ABI no longer exposes a resolved CUDA device"
        );
    }
    let expected_runtime_identity = native_fem_gpu_runtime_identity(
        build.git_commit,
        build.source_snapshot_sha256,
        &status,
    );
    if readiness.runtime_identity_sha256 != expected_runtime_identity {
        bail!(
            "native readiness runtime identity differs from the running FEM/GPU ABI"
        );
    }
    Ok(())
}

/// Validate this binary's native runtime independently of the producer of a
/// shared host generation. Sampling still checks actual topology/capability
/// digests before publishing: copying those digests here does not attest them.
pub fn validate_native_runtime_readiness_for_host(host: &HostRuntimeReadiness) -> Result<()> {
    host.validate_probe()?;
    // Do not run a second nvidia-smi/NVML probe here. The sampler below owns
    // live hardware observations and their bounded warm-recovery policy.
    let build = fullmag_build_info::identity();
    let status = fullmag_runner::native_fem_gpu_status();
    let mut local = host.clone();
    local.source_snapshot_sha256 = build.source_snapshot_sha256.to_owned();
    if host.is_cpu_only_profile() {
        local.runtime_identity_sha256 = native_fem_cpu_runtime_identity(
            build.git_commit, build.source_snapshot_sha256, &status,
        );
        local.capabilities = vec!["fem.cpu".to_owned()];
        local.gpu_runtime_compatibility.clear();
        local.gpu_visibility = EnforcementStatus::Unavailable;
    } else {
        local.runtime_identity_sha256 = native_fem_gpu_runtime_identity(
            build.git_commit, build.source_snapshot_sha256, &status,
        );
        local.capabilities = vec!["fem.gpu".to_owned()];
        local.gpu_runtime_compatibility = host.gpu_runtime_compatibility.keys()
            .map(|uuid| (uuid.clone(), vec!["fem.gpu".to_owned()]))
            .collect();
        local.gpu_visibility = EnforcementStatus::Supported;
    }
    validate_native_runtime_readiness(&local)?;
    if !local.has_same_host_abi(host) {
        bail!("local native runtime differs from the persisted host ABI facts");
    }
    Ok(())
}

fn validate_cpu_abi(
    status: &fullmag_runner::NativeFemGpuStatus,
    native_cpu_available: bool,
    verified_slurm_cpu: bool,
) -> Result<()> {
    if !native_cpu_available || !status.cpu_available {
        bail!("native FEM CPU ABI is unavailable: {}", status.reason_cpu);
    }
    let full_stack = status.built_with_cuda_runtime && status.built_with_ceed;
    let cpu_only = !status.built_with_cuda_runtime && !status.built_with_ceed;
    if !status.built_with_mfem_stack || !(full_stack || (cpu_only && verified_slurm_cpu)) {
        bail!(
            "native FEM CPU requires the full stack or a CPU-only MFEM build in a verified Slurm CPU job (mfem={}, cuda={}, ceed={})",
            status.built_with_mfem_stack,
            status.built_with_cuda_runtime,
            status.built_with_ceed,
        );
    }
    if status.available || status.visible_cuda_device_count != 0 || status.resolved_gpu_index >= 0 {
        bail!(
            "native FEM CPU readiness requires no visible CUDA device (visible={}, resolved={})",
            status.visible_cuda_device_count,
            status.resolved_gpu_index
        );
    }
    Ok(())
}

fn checked_native_fem_cpu_status() -> Result<fullmag_runner::NativeFemGpuStatus> {
    use fullmag_session::slurm_allocation::{self, Device};

    let status = fullmag_runner::native_fem_gpu_status();
    // A profile flag alone cannot authorize a CPU-only binary. Check the
    // kernel job, step and cpuset here, including when revalidating a receipt.
    let verified_slurm_cpu = if !status.built_with_cuda_runtime
        && slurm_allocation::requested_device()? == Some(Device::Cpu)
    {
        slurm_allocation::host_id().context("verify Slurm CPU allocation for native FEM")?;
        true
    } else {
        false
    };
    validate_cpu_abi(&status, fullmag_runner::is_native_fem_cpu_available(), verified_slurm_cpu)?;
    Ok(status)
}

/// Advertise only native FEM CPU with no CUDA device or GPU compatibility entries.
pub fn probe_native_fem_cpu_readiness() -> Result<HostRuntimeReadiness> {
    let build = fullmag_build_info::identity();
    let source_snapshot_sha256 = build.source_snapshot_sha256.to_owned();
    let status = checked_native_fem_cpu_status()?;
    let runtime_identity_sha256 = native_fem_cpu_runtime_identity(
        build.git_commit,
        &source_snapshot_sha256,
        &status,
    );
    let readiness = HostRuntimeReadiness {
        schema_version: fullmag_session::host_resource_ledger::HOST_RUNTIME_READINESS_SCHEMA_V2
            .to_owned(),
        status: "ready".to_owned(),
        source_kind: "native_fem_cpu_abi".to_owned(),
        source_snapshot_sha256,
        runtime_identity_sha256,
        capabilities: vec!["fem.cpu".to_owned()],
        gpu_runtime_compatibility: BTreeMap::new(),
        gpu_visibility: EnforcementStatus::Unavailable,
        inventory_sha256: None,
        capabilities_sha256: None,
    };
    readiness.validate_probe()?;
    Ok(readiness)
}

/// Revalidate either the strict GPU profile or the explicit CPU-only profile
/// against the running native binary.
pub fn validate_native_runtime_readiness(readiness: &HostRuntimeReadiness) -> Result<()> {
    match readiness.schema_version.as_str() {
        fullmag_session::host_resource_ledger::HOST_RUNTIME_READINESS_SCHEMA_V1 => {
            validate_native_fem_gpu_readiness(readiness)
        }
        fullmag_session::host_resource_ledger::HOST_RUNTIME_READINESS_SCHEMA_V2 => {
            validate_native_fem_cpu_readiness(readiness)
        }
        _ => {
            readiness.validate_probe()?;
            bail!("unsupported native runtime readiness profile")
        }
    }
}

fn validate_native_fem_cpu_readiness(readiness: &HostRuntimeReadiness) -> Result<()> {
    readiness.validate_probe()?;
    let build = fullmag_build_info::identity();
    if readiness.source_snapshot_sha256 != build.source_snapshot_sha256 {
        bail!("native CPU readiness source identity differs from the running build");
    }
    let status = checked_native_fem_cpu_status()?;
    let expected_runtime_identity = native_fem_cpu_runtime_identity(
        build.git_commit,
        build.source_snapshot_sha256,
        &status,
    );
    if readiness.runtime_identity_sha256 != expected_runtime_identity {
        bail!("native CPU readiness runtime identity differs from the running FEM ABI");
    }
    Ok(())
}

fn native_fem_gpu_runtime_identity(
    git_commit: &str,
    source_snapshot_sha256: &str,
    status: &fullmag_runner::NativeFemGpuStatus,
) -> String {
    let runtime_material = format!(
        "fullmag.native-fem-gpu.v1\ngit={git_commit}\nsource={source_snapshot_sha256}\navailable={}\ncpu_available={}\nvisible={}\nrequested={}\nresolved={}\n",
        status.available,
        status.cpu_available,
        status.visible_cuda_device_count,
        status.requested_gpu_index,
        status.resolved_gpu_index,
    );
    format!("{:x}", Sha256::digest(runtime_material.as_bytes()))
}

fn native_fem_cpu_runtime_identity(
    git_commit: &str,
    source_snapshot_sha256: &str,
    status: &fullmag_runner::NativeFemGpuStatus,
) -> String {
    let runtime_material = format!(
        "fullmag.native-fem-cpu.v2\ngit={git_commit}\nsource={source_snapshot_sha256}\nbuilt_with_mfem_stack={}\nbuilt_with_cuda_runtime={}\nbuilt_with_ceed={}\ncpu_available={}\nvisible={}\nresolved={}\n",
        status.built_with_mfem_stack,
        status.built_with_cuda_runtime,
        status.built_with_ceed,
        status.cpu_available,
        status.visible_cuda_device_count,
        status.resolved_gpu_index,
    );
    format!("{:x}", Sha256::digest(runtime_material.as_bytes()))
}

pub fn load_native_runtime_readiness(path: &Path) -> Result<HostRuntimeReadiness> {
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        bail!("native runtime readiness path must be absolute without parent traversal");
    }
    let parent = path.parent().context("native readiness path has no parent")?;
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .context("native readiness file name is not UTF-8")?;
    let bytes = read_bounded_regular_file(parent, name, 256 * 1024)
        .context("read native runtime readiness ABI result")?;
    let readiness: HostRuntimeReadiness = serde_json::from_slice(&bytes)
        .context("parse native runtime readiness ABI result")?;
    readiness.validate_probe()?;
    Ok(readiness)
}

pub fn load_native_fem_gpu_readiness(path: &Path) -> Result<HostRuntimeReadiness> {
    let readiness = load_native_runtime_readiness(path)?;
    if readiness.schema_version
        != fullmag_session::host_resource_ledger::HOST_RUNTIME_READINESS_SCHEMA_V1
    {
        bail!("readiness fixture is not the strict native FEM/GPU profile");
    }
    Ok(readiness)
}

fn sample_compute_node_inner(
    node_id: String,
    runtime_owner_id: String,
    owner_epoch: u64,
    host_owner: Option<&HostInventoryOwnerDescriptor>,
    previous: Option<&ComputeNodeSnapshot>,
    readiness: Option<&HostRuntimeReadiness>,
) -> Result<ComputeNodeSnapshot> {
    let host_capacity = docker_host_capacity_from_environment()?;
    let cpu_topology_probe = observe_cpu_topology();
    let allowed_cpu_ids_probe = match &host_capacity {
        Some(capacity) => {
            let topology = cpu_topology_probe.as_ref().map_err(|error| {
                anyhow::anyhow!("Docker host CPU topology is unavailable: {error:#}")
            })?;
            Ok(capacity.allowed_cpu_ids(topology)?)
        }
        None => match &cpu_topology_probe {
            Ok(topology) => observe_allowed_cpu_ids(topology),
            Err(error) => Err(anyhow::anyhow!("CPU topology is unavailable: {error:#}")),
        },
    };
    let cpu_quota_probe = match &host_capacity {
        Some(capacity) => capacity.cpu_quota(),
        None => observe_cpu_quota(),
    };
    let cpu_capacity_fallback = std::thread::available_parallelism()
        .context("detect effective logical CPU capacity")
        .and_then(|count| {
            u64::try_from(count.get())
                .context("logical CPU count does not fit in u64")?
                .checked_mul(1000)
                .context("logical CPU capacity overflow")
        });
    let cpu_capacity = effective_cpu_capacity_millis(
        cpu_capacity_fallback,
        &allowed_cpu_ids_probe,
        &cpu_quota_probe,
    );
    let cpu_capacity_unavailable_reason = cpu_quota_probe
        .as_ref()
        .err()
        .map(probe_failure_reason)
        .unwrap_or(UnavailableReason::ProbeFailed);
    let memory = match &host_capacity {
        Some(capacity) => Ok(capacity.memory(observe_memory()?)?),
        None => observe_memory(),
    };
    // A CPU readiness profile intentionally does not query NVIDIA at all.
    // This keeps an absent device an explicit unavailable observation rather
    // than turning an empty probe result into a verified GPU inventory.
    let cpu_only_profile = readiness.is_some_and(HostRuntimeReadiness::is_cpu_only_profile);
    // Partition identity survives an absent NVML observation only within the
    // node and boot that proved it.
    let previous_gpus = previous
        .filter(|snapshot| {
            snapshot.node_id == node_id
                && current_host_boot_id(Utc::now()).is_ok_and(|boot_id| boot_id == snapshot.boot_id)
        })
        .and_then(|snapshot| snapshot.gpus.known_value())
        .map(Vec::as_slice);
    let gpus = (!cpu_only_profile).then(|| discover_nvidia_gpus(previous_gpus));
    let now = Utc::now();
    let boot_monotonic_ns = current_boot_monotonic_ns()?;
    let boot_id = current_host_boot_id(now.clone())?;

    let cpu_failed = cpu_capacity.is_err()
        || cpu_quota_probe.is_err()
        || cpu_topology_probe.is_err()
        || allowed_cpu_ids_probe.is_err();
    let memory_failed = memory.is_err();
    let gpu_failed = matches!(gpus.as_ref(), Some(Err(_)));
    let cpu_effective_capacity_millis = match cpu_capacity {
        Ok(value) if value > 0 => Observation::Available { value },
        Ok(_) => Observation::Unavailable {
            reason: UnavailableReason::ProbeFailed,
        },
        Err(_) => Observation::Unavailable {
            reason: cpu_capacity_unavailable_reason,
        },
    };
    let (memory_total_bytes, memory_available_bytes) = match memory {
        Ok(memory) => (
            Observation::Available {
                value: memory.total_bytes,
            },
            Observation::Available {
                value: memory.available_bytes,
            },
        ),
        Err(_) => (
            Observation::Unavailable {
                reason: UnavailableReason::ProbeFailed,
            },
            Observation::Unavailable {
                reason: UnavailableReason::ProbeFailed,
            },
        ),
    };
    let (gpu_inventory, capabilities, gpu_visibility) = match (gpus, readiness) {
        (None, Some(readiness)) if readiness.is_cpu_only_profile() => {
            readiness.validate_probe()?;
            (
                Reported::Unavailable {
                    reason: UnavailableReason::SourceUnavailable,
                    last_known: None,
                },
                Reported::Available {
                    value: readiness.capabilities.clone(),
                },
                readiness.gpu_visibility,
            )
        }
        (None, Some(_)) => {
            bail!("native GPU sampling requires a strict GPU readiness profile");
        }
        (Some(Ok(mut devices)), Some(readiness)) => {
            readiness.validate_probe()?;
            let observed = devices
                .iter()
                .map(|device| device.uuid.clone())
                .collect::<BTreeSet<_>>();
            let expected = readiness
                .gpu_runtime_compatibility
                .keys()
                .cloned()
                .collect::<BTreeSet<_>>();
            if observed != expected {
                bail!("native FEM/GPU readiness UUIDs differ from current NVIDIA inventory");
            }
            for device in &mut devices {
                let compatibility = readiness
                    .gpu_runtime_compatibility
                    .get(&device.uuid)
                    .context("native readiness is missing a current GPU UUID")?
                    .clone();
                device.runtime_compatibility = Reported::Available {
                    value: compatibility,
                };
            }
            (
                Reported::Available { value: devices },
                Reported::Available {
                    value: readiness.capabilities.clone(),
                },
                readiness.gpu_visibility,
            )
        }
        (Some(Ok(devices)), None) => (
            Reported::Available { value: devices },
            Reported::Unavailable {
                reason: UnavailableReason::NotReported,
                last_known: previous
                    .and_then(|snapshot| snapshot.capabilities.known_value().cloned()),
            },
            EnforcementStatus::Unavailable,
        ),
        (Some(Err(error)), Some(readiness))
            if !cpu_failed && !memory_failed && nvidia_probe_unavailable(&error).is_some() =>
        {
            warm_gpu_probe_projection(&error, previous, readiness)?
        }
        (Some(Err(error)), Some(_)) => {
            return Err(error)
                .context("native FEM/GPU readiness requires a current NVIDIA inventory")
        }
        (Some(Err(error)), None) => (
            Reported::Unavailable {
                reason: gpu_failure_reason(&error),
                last_known: previous.and_then(|snapshot| snapshot.gpus.known_value().cloned()),
            },
            Reported::Unavailable {
                reason: UnavailableReason::NotReported,
                last_known: previous
                    .and_then(|snapshot| snapshot.capabilities.known_value().cloned()),
            },
            EnforcementStatus::Unavailable,
        ),
        (None, None) => bail!("CPU-only sampling requires an explicit CPU readiness profile"),
    };

    let cpu_quota_enforcement = {
        #[cfg(target_os = "linux")]
        {
            if crate::worker_cgroup::probe_delegated_cpu_quota_settled().is_ok() {
                EnforcementStatus::Supported
            } else {
                EnforcementStatus::Unavailable
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            EnforcementStatus::Advisory
        }
    };

    let topology = reported_probe(
        cpu_topology_probe,
        previous.and_then(|snapshot| snapshot.cpu.topology.known_value().cloned()),
    );
    let allowed_cpu_ids = reported_probe(
        allowed_cpu_ids_probe,
        previous
            .and_then(|snapshot| snapshot.cpu.os_constraints.allowed_logical_cpu_ids.known_value())
            .cloned(),
    );
    let cpu_quota = reported_probe(
        cpu_quota_probe,
        previous
            .and_then(|snapshot| snapshot.cpu.os_constraints.quota.known_value())
            .cloned(),
    );
    let sample_error = if cpu_only_profile {
        (cpu_failed || memory_failed).then_some(UnavailableReason::ProbeFailed)
    } else {
        (cpu_failed && memory_failed && gpu_failed).then_some(UnavailableReason::ProbeFailed)
    };

    let enforcement = EnforcementSnapshot {
        cpu_affinity: EnforcementStatus::Unavailable,
        cpu_quota: cpu_quota_enforcement,
        memory_cap: EnforcementStatus::Advisory,
        // Native readiness is the only accepted proof for runtime GPU
        // visibility; the CPU profile intentionally publishes unavailable.
        gpu_visibility,
        storage_quota: EnforcementStatus::Advisory,
    };

    let data = ComputeNodeSnapshotData {
        node_id,
        boot_id,
        runtime_owner_id,
        owner_epoch,
        host_owner_id: host_owner.map(|owner| owner.host_owner_id.clone()),
        host_owner_epoch: host_owner.map(|owner| owner.host_owner_epoch),
        inventory_revision: 1,
        capabilities_revision: 1,
        cpu: CpuSnapshot {
            topology,
            os_constraints: CpuOsConstraints {
                allowed_logical_cpu_ids: allowed_cpu_ids,
                quota: cpu_quota,
            },
            effective_capacity_millis: cpu_effective_capacity_millis,
            load_percent: Observation::Unavailable {
                reason: UnavailableReason::NotReported,
            },
        },
        memory: MemorySnapshot {
            total_bytes: memory_total_bytes,
            available_bytes: memory_available_bytes,
        },
        gpus: gpu_inventory,
        capabilities,
        sample: ComputeNodeSample::new(SampleSource::HostOs, now.clone(), sample_error, now.clone())
            .with_boot_monotonic_ns(boot_monotonic_ns),
        enforcement,
    };
    ComputeNodeSnapshot::successor(data, previous, now)
}

fn nvidia_probe_unavailable(error: &anyhow::Error) -> Option<&NvidiaProbeUnavailable> {
    error
        .chain()
        .find_map(|cause| {
            cause
                .downcast_ref::<NvidiaProbeUnavailable>()
                .filter(|probe| probe.is_warm_recoverable())
        })
}

fn nvidia_probe_reason(error: &anyhow::Error) -> UnavailableReason {
    nvidia_probe_unavailable(error)
        .map(NvidiaProbeUnavailable::reason)
        .unwrap_or(UnavailableReason::ProbeFailed)
}

fn warm_gpu_probe_projection(
    error: &anyhow::Error,
    previous: Option<&ComputeNodeSnapshot>,
    readiness: &HostRuntimeReadiness,
) -> Result<(
    Reported<Vec<GpuDeviceSnapshot>>,
    Reported<Vec<String>>,
    EnforcementStatus,
)> {
    nvidia_probe_unavailable(error).context("NVIDIA probe failure is not warm-recoverable")?;
    let previous = previous.with_context(|| {
        format!("a transient NVIDIA probe failure requires a previous GPU inventory: {error:#}")
    })?;
    let last_known = validate_warm_gpu_inventory(previous, readiness)?;
    Ok((
        Reported::Unavailable {
            reason: nvidia_probe_reason(error),
            last_known: Some(last_known),
        },
        Reported::Available {
            value: readiness.capabilities.clone(),
        },
        readiness.gpu_visibility,
    ))
}

fn validate_warm_gpu_inventory(
    previous: &ComputeNodeSnapshot,
    readiness: &HostRuntimeReadiness,
) -> Result<Vec<GpuDeviceSnapshot>> {
    readiness.validate_probe()?;
    let expected_inventory = readiness
        .inventory_sha256
        .as_deref()
        .context("warm NVIDIA recovery requires a persisted inventory digest")?;
    let expected_capabilities = readiness
        .capabilities_sha256
        .as_deref()
        .context("warm NVIDIA recovery requires a persisted capability digest")?;
    if previous.inventory_sha256 != expected_inventory
        || previous.computed_inventory_sha256()? != expected_inventory
        || previous.computed_capabilities_sha256()? != expected_capabilities
        || previous.capabilities.known_value() != Some(&readiness.capabilities)
        || previous.enforcement.gpu_visibility != readiness.gpu_visibility
    {
        bail!("previous GPU inventory does not match persisted native readiness or host policy");
    }

    let devices = previous
        .gpus
        .known_value()
        .cloned()
        .context("warm NVIDIA recovery has no last-known GPU identity")?;
    if devices.is_empty() {
        bail!("warm NVIDIA recovery has an empty last-known GPU inventory");
    }
    let observed = devices
        .iter()
        .map(|device| device.uuid.clone())
        .collect::<BTreeSet<_>>();
    let expected = readiness
        .gpu_runtime_compatibility
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    if observed != expected {
        bail!("previous GPU UUIDs differ from persisted native readiness");
    }
    for device in &devices {
        if !matches!(
            &device.vram_bytes,
            Reported::Available { value } if *value > 0
        ) {
            bail!(
                "previous GPU {} has no complete durable VRAM identity",
                device.uuid
            );
        }
        // A partition retained as last-known after an absent NVML observation
        // is still the identity bound by the digests checked above.
        if device.partition.known_value().is_none() {
            bail!(
                "previous GPU {} has no complete durable partition identity",
                device.uuid
            );
        }
        let compatibility = match &device.runtime_compatibility {
            Reported::Available { value } => value,
            Reported::Unavailable { .. } => {
                bail!(
                    "previous GPU {} has no complete runtime compatibility identity",
                    device.uuid
                )
            }
        };
        if readiness.gpu_runtime_compatibility.get(&device.uuid) != Some(compatibility) {
            bail!(
                "previous GPU {} runtime compatibility differs from persisted readiness",
                device.uuid
            );
        }
    }
    Ok(devices)
}

fn effective_cpu_capacity_millis(
    fallback: Result<u64>,
    allowed_cpu_ids: &Result<BTreeSet<u32>>,
    quota: &Result<CpuQuota>,
) -> Result<u64> {
    let allowed_capacity = allowed_cpu_ids
        .as_ref()
        .ok()
        .map(|ids| {
            u64::try_from(ids.len())
                .context("allowed logical CPU count does not fit in u64")?
                .checked_mul(1000)
                .context("allowed logical CPU capacity overflow")
        })
        .transpose()?;
    let quota = quota.as_ref().map_err(|error| {
        anyhow::anyhow!(
            "effective CPU capacity is unknown because quota sampling failed: {error:#}"
        )
    })?;
    match (allowed_capacity, quota) {
        (Some(allowed), CpuQuota::Limited { capacity_millis }) => Ok(allowed.min(*capacity_millis)),
        (Some(allowed), CpuQuota::Unlimited) => Ok(allowed),
        (None, CpuQuota::Limited { capacity_millis }) => Ok(fallback?.min(*capacity_millis)),
        (None, CpuQuota::Unlimited) => fallback,
    }
}

fn reported_probe<T>(probe: Result<T>, last_known: Option<T>) -> Reported<T> {
    match probe {
        Ok(value) => Reported::Available { value },
        Err(error) => Reported::Unavailable {
            reason: probe_failure_reason(&error),
            last_known,
        },
    }
}

fn probe_failure_reason(error: &anyhow::Error) -> UnavailableReason {
    if error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
    }) {
        UnavailableReason::PermissionDenied
    } else if error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }) {
        UnavailableReason::SourceUnavailable
    } else if error.to_string().contains("unsupported") {
        UnavailableReason::Unsupported
    } else {
        UnavailableReason::ProbeFailed
    }
}

#[cfg(target_os = "linux")]
fn observe_cpu_topology() -> Result<CpuTopology> {
    use std::{fs, path::Path};

    let cpu_root = Path::new("/sys/devices/system/cpu");
    let online = parse_cpu_id_list(
        &fs::read_to_string(cpu_root.join("online")).context("read Linux online CPU set")?,
    )?;
    if online.is_empty() {
        bail!("Linux reports no online logical CPUs");
    }
    let numa_by_cpu = observe_linux_numa_nodes()?;
    let mut logical_cpus = Vec::with_capacity(online.len());
    for id in &online {
        let topology_root = cpu_root.join(format!("cpu{id}/topology"));
        let socket_id = read_optional_linux_id(&topology_root.join("physical_package_id"))?;
        let core_id = read_optional_linux_id(&topology_root.join("core_id"))?;
        let siblings = parse_cpu_id_list(
            &fs::read_to_string(topology_root.join("thread_siblings_list"))
                .with_context(|| format!("read SMT siblings for Linux CPU {id}"))?,
        )?;
        let smt_sibling_ids = siblings.intersection(&online).copied().collect::<Vec<_>>();
        if smt_sibling_ids.is_empty() || smt_sibling_ids.binary_search(id).is_err() {
            bail!("Linux CPU {id} has an inconsistent online SMT sibling set");
        }
        logical_cpus.push(CpuLogicalProcessor {
            id: *id,
            socket_id,
            numa_node_id: numa_by_cpu.get(id).copied(),
            core_id,
            smt_sibling_ids,
            processor_group: None,
            group_logical_cpu_id: None,
        });
    }
    Ok(CpuTopology { logical_cpus })
}

#[cfg(target_os = "linux")]
fn read_optional_linux_id(path: &std::path::Path) -> Result<Option<u32>> {
    match std::fs::read_to_string(path) {
        Ok(value) => {
            let value = value.trim();
            if value == "-1" {
                Ok(None)
            } else {
                value.parse::<u32>().map(Some).with_context(|| {
                    format!("parse Linux topology identifier at {}", path.display())
                })
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

#[cfg(target_os = "linux")]
fn observe_linux_numa_nodes() -> Result<std::collections::BTreeMap<u32, u32>> {
    use std::{collections::BTreeMap, fs, path::Path};

    let node_root = Path::new("/sys/devices/system/node");
    let entries = match fs::read_dir(node_root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error).context("read Linux NUMA node directory"),
    };
    let mut numa_by_cpu = BTreeMap::new();
    for entry in entries {
        let entry = entry.context("read Linux NUMA node entry")?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(node_id) = name.strip_prefix("node") else {
            continue;
        };
        if node_id.is_empty() || !node_id.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let node_id = node_id
            .parse::<u32>()
            .context("parse Linux NUMA node identifier")?;
        let cpus = parse_cpu_id_list(
            &fs::read_to_string(entry.path().join("cpulist"))
                .with_context(|| format!("read CPU list for Linux NUMA node {node_id}"))?,
        )?;
        for cpu_id in cpus {
            if let Some(previous_node) = numa_by_cpu.insert(cpu_id, node_id) {
                if previous_node != node_id {
                    bail!("Linux CPU {cpu_id} is assigned to multiple NUMA nodes");
                }
            }
        }
    }
    Ok(numa_by_cpu)
}

#[cfg(target_os = "linux")]
fn observe_allowed_cpu_ids(topology: &CpuTopology) -> Result<BTreeSet<u32>> {
    // pid=0 reports the sampling thread's effective set; E3 still has to
    // enforce and verify the child worker's own affinity.
    const MAX_CPU_SET_BYTES: usize = 16 * 1024 * 1024;

    let max_cpu_id = topology
        .logical_cpus
        .last()
        .context("CPU topology is empty")?
        .id;
    let bit_count = usize::try_from(max_cpu_id)
        .context("Linux CPU identifier does not fit in usize")?
        .checked_add(1)
        .context("Linux CPU identifier range overflow")?;
    let required_bytes = bit_count
        .checked_add(7)
        .context("Linux CPU affinity buffer size overflow")?
        / 8;
    let word_bytes = std::mem::size_of::<usize>();
    let min_bytes = std::mem::size_of::<libc::cpu_set_t>();
    let mut buffer_bytes = required_bytes.max(min_bytes);
    buffer_bytes = buffer_bytes
        .checked_add(word_bytes - 1)
        .context("Linux CPU affinity buffer alignment overflow")?
        / word_bytes
        * word_bytes;
    if buffer_bytes > MAX_CPU_SET_BYTES {
        bail!("Linux CPU affinity set exceeds the supported probe bound");
    }

    let topology_ids = topology
        .logical_cpus
        .iter()
        .map(|cpu| cpu.id)
        .collect::<BTreeSet<_>>();
    loop {
        let mut words = vec![0usize; buffer_bytes / word_bytes];
        let result = unsafe {
            libc::sched_getaffinity(
                0,
                buffer_bytes,
                words.as_mut_ptr().cast::<libc::cpu_set_t>(),
            )
        };
        if result == 0 {
            let mut allowed = BTreeSet::new();
            for cpu_id in &topology_ids {
                let cpu_id = usize::try_from(*cpu_id)
                    .context("Linux CPU identifier does not fit in usize")?;
                let word = cpu_id / usize::BITS as usize;
                let bit = cpu_id % usize::BITS as usize;
                if words
                    .get(word)
                    .is_some_and(|value| value & (1usize << bit) != 0)
                {
                    allowed.insert(u32::try_from(cpu_id).context("CPU identifier overflow")?);
                }
            }
            if allowed.is_empty() {
                bail!("Linux effective CPU affinity is empty");
            }
            return Ok(allowed);
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EINVAL) && buffer_bytes < MAX_CPU_SET_BYTES {
            buffer_bytes = buffer_bytes
                .checked_mul(2)
                .context("Linux CPU affinity buffer size overflow")?
                .min(MAX_CPU_SET_BYTES);
            continue;
        }
        return Err(error).context("read Linux effective CPU affinity");
    }
}

#[cfg(target_os = "linux")]
fn parse_cpu_id_list(value: &str) -> Result<BTreeSet<u32>> {
    let mut ids = BTreeSet::new();
    for segment in value.trim().split(',') {
        let segment = segment.trim();
        if segment.is_empty() {
            bail!("CPU list contains an empty segment");
        }
        let mut range = segment.split('-');
        let start = range
            .next()
            .context("CPU list segment is missing its start")?
            .parse::<u32>()
            .context("parse CPU list range start")?;
        let end = match range.next() {
            Some(end) => end.parse::<u32>().context("parse CPU list range end")?,
            None => start,
        };
        if range.next().is_some() || end < start || end - start > 1_000_000 {
            bail!("CPU list contains an invalid or oversized range");
        }
        for id in start..=end {
            if !ids.insert(id) {
                bail!("CPU list repeats logical CPU {id}");
            }
        }
    }
    Ok(ids)
}

#[cfg(target_os = "linux")]
fn observe_cpu_quota() -> Result<CpuQuota> {
    use std::fs;

    observe_linux_cpu_quota(
        &fs::read_to_string("/proc/self/cgroup").context("read Linux cgroup membership")?,
        &fs::read_to_string("/proc/self/mountinfo").context("read Linux cgroup mounts")?,
    )
}

#[cfg(target_os = "linux")]
fn observe_linux_cpu_quota(cgroup: &str, mountinfo: &str) -> Result<CpuQuota> {
    let memberships = parse_linux_cgroup_memberships(cgroup)?;
    let mounts = parse_linux_cgroup_mounts(mountinfo)?;

    // Prefer the widest visible hierarchy. A more specific delegated bind
    // mount can hide an ancestor quota even though it matches this process.
    if let Some(membership) = memberships
        .iter()
        .find(|entry| {
            entry.version == LinuxCgroupVersion::V1 && entry.controllers.contains("cpu")
        })
    {
        let mount = mounts
            .iter()
            .filter(|mount| {
                mount.version == LinuxCgroupVersion::V1
                    && mount.controllers.contains("cpu")
                    && membership.path.starts_with(&mount.root)
            })
            .min_by_key(|mount| mount.root.components().count())
            .context("Linux cgroup v1 CPU controller mount is unavailable")?;
        let current = linux_cgroup_mount_path(&membership.path, &mount.root, &mount.mount_point)?;
        return read_linux_v1_cpu_quota(&current, &mount.mount_point);
    }

    let membership = memberships
        .iter()
        .find(|entry| entry.version == LinuxCgroupVersion::V2)
        .context("Linux does not expose a unified cgroup membership")?;
    let mount = mounts
        .iter()
        .filter(|mount| {
            mount.version == LinuxCgroupVersion::V2 && membership.path.starts_with(&mount.root)
        })
        .min_by_key(|mount| mount.root.components().count())
        .context("Linux does not expose a matching cgroup v2 mount")?;
    let current = linux_cgroup_mount_path(&membership.path, &mount.root, &mount.mount_point)?;
    read_linux_v2_cpu_quota(&current, &mount.mount_point)
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinuxCgroupVersion {
    V1,
    V2,
}

#[cfg(target_os = "linux")]
struct LinuxCgroupMembership {
    version: LinuxCgroupVersion,
    controllers: BTreeSet<String>,
    path: std::path::PathBuf,
}

#[cfg(target_os = "linux")]
struct LinuxCgroupMount {
    version: LinuxCgroupVersion,
    controllers: BTreeSet<String>,
    root: std::path::PathBuf,
    mount_point: std::path::PathBuf,
}

#[cfg(target_os = "linux")]
fn parse_linux_cgroup_memberships(input: &str) -> Result<Vec<LinuxCgroupMembership>> {
    use std::path::PathBuf;

    let mut memberships = Vec::new();
    for line in input.lines().filter(|line| !line.trim().is_empty()) {
        let mut fields = line.splitn(3, ':');
        let hierarchy = fields.next().context("cgroup membership is missing hierarchy")?;
        let controllers = fields
            .next()
            .context("cgroup membership is missing controllers")?;
        let path = fields.next().context("cgroup membership is missing path")?;
        let version = if hierarchy == "0" && controllers.is_empty() {
            LinuxCgroupVersion::V2
        } else {
            LinuxCgroupVersion::V1
        };
        if !path.starts_with('/') || PathBuf::from(path).components().any(|component| {
            matches!(component, std::path::Component::ParentDir)
        }) {
            bail!("Linux cgroup membership path is not absolute and normalized");
        }
        memberships.push(LinuxCgroupMembership {
            version,
            controllers: controllers
                .split(',')
                .filter(|controller| !controller.is_empty())
                .map(str::to_owned)
                .collect(),
            path: PathBuf::from(path),
        });
    }
    if memberships.is_empty() {
        bail!("Linux returned no cgroup memberships");
    }
    Ok(memberships)
}

#[cfg(target_os = "linux")]
fn parse_linux_cgroup_mounts(input: &str) -> Result<Vec<LinuxCgroupMount>> {
    use std::path::PathBuf;

    let mut mounts = Vec::new();
    for line in input.lines().filter(|line| !line.trim().is_empty()) {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let separator = fields
            .iter()
            .position(|field| *field == "-")
            .context("mountinfo row is missing its filesystem separator")?;
        if separator < 6 || fields.len() <= separator + 3 {
            bail!("Linux cgroup mountinfo row is truncated");
        }
        let file_system = fields[separator + 1];
        let version = match file_system {
            "cgroup2" => LinuxCgroupVersion::V2,
            "cgroup" => LinuxCgroupVersion::V1,
            _ => continue,
        };
        let super_options = fields[separator + 3]
            .split(',')
            .filter(|option| !option.is_empty())
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        mounts.push(LinuxCgroupMount {
            version,
            controllers: if version == LinuxCgroupVersion::V1 {
                super_options
            } else {
                BTreeSet::new()
            },
            root: PathBuf::from(decode_mountinfo_path(fields[3])?),
            mount_point: PathBuf::from(decode_mountinfo_path(fields[4])?),
        });
    }
    Ok(mounts)
}

#[cfg(target_os = "linux")]
fn decode_mountinfo_path(value: &str) -> Result<String> {
    let source = value.as_bytes();
    let mut decoded = Vec::with_capacity(source.len());
    let mut index = 0usize;
    while index < source.len() {
        if source[index] != b'\\' {
            decoded.push(source[index]);
            index += 1;
            continue;
        }
        if index + 3 >= source.len()
            || !(source[index + 1..index + 4]
                .iter()
                .all(|byte| (b'0'..=b'7').contains(byte)))
        {
            bail!("Linux mountinfo path contains an invalid escape");
        }
        let escaped = u16::from(source[index + 1] - b'0') * 64
            + u16::from(source[index + 2] - b'0') * 8
            + u16::from(source[index + 3] - b'0');
        decoded.push(u8::try_from(escaped).context("mountinfo escape exceeds one byte")?);
        index += 4;
    }
    String::from_utf8(decoded).context("Linux mountinfo path is not UTF-8")
}

#[cfg(target_os = "linux")]
fn linux_cgroup_mount_path(
    cgroup_path: &std::path::Path,
    mount_root: &std::path::Path,
    mount_point: &std::path::Path,
) -> Result<std::path::PathBuf> {
    let relative = cgroup_path
        .strip_prefix(mount_root)
        .context("Linux cgroup path is outside its mount root")?;
    if relative
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        bail!("Linux cgroup path escapes its mount root");
    }
    Ok(mount_point.join(relative))
}

#[cfg(target_os = "linux")]
fn read_linux_v2_cpu_quota(
    current: &std::path::Path,
    mount_point: &std::path::Path,
) -> Result<CpuQuota> {
    use std::fs;

    let mut path = current.to_path_buf();
    let mut found_quota_file = false;
    let mut tightest_limit: Option<u64> = None;
    loop {
        match fs::read_to_string(path.join("cpu.max")) {
            Ok(value) => {
                found_quota_file = true;
                if let CpuQuota::Limited { capacity_millis } = parse_linux_v2_cpu_quota(&value)? {
                    tightest_limit = Some(
                        tightest_limit.map_or(capacity_millis, |current| current.min(capacity_millis)),
                    );
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("read cgroup v2 cpu.max"),
        }
        if path == mount_point {
            break;
        }
        if !path.starts_with(mount_point) || !path.pop() {
            bail!("Linux cgroup v2 parent path escaped its mount point");
        }
    }
    if !found_quota_file {
        return Ok(CpuQuota::Unlimited);
    }
    Ok(match tightest_limit {
        Some(capacity_millis) => CpuQuota::Limited { capacity_millis },
        None => CpuQuota::Unlimited,
    })
}

#[cfg(target_os = "linux")]
fn parse_linux_v2_cpu_quota(value: &str) -> Result<CpuQuota> {
    let fields = value.split_whitespace().collect::<Vec<_>>();
    if fields.len() != 2 {
        bail!("cgroup v2 cpu.max must contain quota and period");
    }
    let period = fields[1]
        .parse::<u64>()
        .context("parse cgroup v2 CPU quota period")?;
    if period == 0 {
        bail!("cgroup v2 CPU quota period must be positive");
    }
    if fields[0] == "max" {
        return Ok(CpuQuota::Unlimited);
    }
    let quota = fields[0]
        .parse::<u64>()
        .context("parse cgroup v2 CPU quota")?;
    limited_cpu_quota(quota, period)
}

#[cfg(target_os = "linux")]
fn read_linux_v1_cpu_quota(
    current: &std::path::Path,
    mount_point: &std::path::Path,
) -> Result<CpuQuota> {
    use std::fs;

    let mut path = current.to_path_buf();
    let mut tightest_limit: Option<u64> = None;
    loop {
        let quota = fs::read_to_string(path.join("cpu.cfs_quota_us"))
            .with_context(|| format!("read cgroup v1 CPU quota at {}", path.display()))?;
        let period = fs::read_to_string(path.join("cpu.cfs_period_us"))
            .with_context(|| format!("read cgroup v1 CPU period at {}", path.display()))?;
        let quota = quota
            .trim()
            .parse::<i64>()
            .context("parse cgroup v1 CPU quota")?;
        let period = period
            .trim()
            .parse::<u64>()
            .context("parse cgroup v1 CPU period")?;
        if quota == -1 {
            if period == 0 {
                bail!("cgroup v1 CPU quota period must be positive");
            }
        } else if quota <= 0 {
            bail!("cgroup v1 CPU quota must be -1 or positive");
        } else if let CpuQuota::Limited { capacity_millis } =
            limited_cpu_quota(quota as u64, period)?
        {
            tightest_limit = Some(
                tightest_limit.map_or(capacity_millis, |current| current.min(capacity_millis)),
            );
        }
        if path == mount_point {
            break;
        }
        if !path.starts_with(mount_point) || !path.pop() {
            bail!("Linux cgroup v1 parent path escaped its mount point");
        }
    }
    Ok(match tightest_limit {
        Some(capacity_millis) => CpuQuota::Limited { capacity_millis },
        None => CpuQuota::Unlimited,
    })
}

#[cfg(target_os = "linux")]
fn limited_cpu_quota(quota: u64, period: u64) -> Result<CpuQuota> {
    if quota == 0 || period == 0 {
        bail!("CPU quota and period must be positive");
    }
    let capacity_millis = quota
        .checked_mul(1000)
        .context("CPU quota capacity overflow")?
        / period;
    if capacity_millis == 0 {
        bail!("CPU quota is below the snapshot's milli-CPU precision");
    }
    Ok(CpuQuota::Limited { capacity_millis })
}

#[cfg(windows)]
fn observe_cpu_quota() -> Result<CpuQuota> {
    let process = unsafe { GetCurrentProcess() };
    let mut in_job = 0i32;
    if unsafe { IsProcessInJob(process, std::ptr::null_mut(), &mut in_job) } == 0 {
        return Err(std::io::Error::last_os_error())
            .context("check Windows CPU quota job membership");
    }
    if in_job != 0 {
        bail!(
            "Windows effective CPU quota is unsupported inside a Job Object because ancestor job limits are not observable"
        );
    }
    Ok(CpuQuota::Unlimited)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn observe_cpu_quota() -> Result<CpuQuota> {
    bail!("CPU quota sampling is unsupported on this operating system")
}

#[cfg(windows)]
fn observe_cpu_topology() -> Result<CpuTopology> {
    const RELATION_PROCESSOR_CORE: u32 = 0;
    const MAX_TOPOLOGY_BYTES: usize = 16 * 1024 * 1024;

    let mut required_bytes = 0u32;
    unsafe {
        GetLogicalProcessorInformationEx(
            RELATION_PROCESSOR_CORE,
            std::ptr::null_mut(),
            &mut required_bytes,
        );
    }
    let required_bytes = usize::try_from(required_bytes)
        .context("Windows CPU topology size does not fit in usize")?;
    if required_bytes == 0 || required_bytes > MAX_TOPOLOGY_BYTES {
        bail!("Windows returned an invalid CPU topology size");
    }
    let word_bytes = std::mem::size_of::<usize>();
    let mut words = vec![0usize; required_bytes.div_ceil(word_bytes)];
    let mut returned_bytes = u32::try_from(required_bytes)
        .context("Windows CPU topology buffer size does not fit in u32")?;
    let succeeded = unsafe {
        GetLogicalProcessorInformationEx(
            RELATION_PROCESSOR_CORE,
            words.as_mut_ptr().cast(),
            &mut returned_bytes,
        )
    };
    if succeeded == 0 {
        return Err(std::io::Error::last_os_error()).context("read Windows CPU topology");
    }
    let returned_bytes = usize::try_from(returned_bytes)
        .context("Windows CPU topology length does not fit in usize")?;
    if returned_bytes > words.len() * word_bytes {
        bail!("Windows returned a CPU topology length beyond its buffer");
    }
    let bytes = unsafe {
        std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), returned_bytes)
    };
    parse_windows_cpu_core_records(bytes)
}

#[cfg(windows)]
fn parse_windows_cpu_core_records(bytes: &[u8]) -> Result<CpuTopology> {
    const RELATION_PROCESSOR_CORE: u32 = 0;
    const RECORD_HEADER_BYTES: usize = 8;
    const PROCESSOR_RELATIONSHIP_BYTES: usize = 24;
    const GROUP_MASK_OFFSET: usize = RECORD_HEADER_BYTES + PROCESSOR_RELATIONSHIP_BYTES;

    let mut offset = 0usize;
    let mut logical_cpus = Vec::new();
    while offset < bytes.len() {
        let header_end = offset
            .checked_add(RECORD_HEADER_BYTES)
            .context("Windows CPU topology record offset overflow")?;
        if header_end > bytes.len() {
            bail!("Windows CPU topology ends with a truncated record header");
        }
        let relationship = u32::from_ne_bytes(
            bytes[offset..offset + 4]
                .try_into()
                .context("read Windows CPU topology relationship")?,
        );
        let record_bytes = usize::try_from(u32::from_ne_bytes(
            bytes[offset + 4..header_end]
                .try_into()
                .context("read Windows CPU topology record size")?,
        ))
        .context("Windows CPU topology record size does not fit in usize")?;
        let record_end = offset
            .checked_add(record_bytes)
            .context("Windows CPU topology record end overflow")?;
        if relationship != RELATION_PROCESSOR_CORE
            || record_bytes < GROUP_MASK_OFFSET + std::mem::size_of::<usize>() + 8
            || record_end > bytes.len()
        {
            bail!("Windows returned an invalid processor-core record");
        }
        let group_count_offset = offset + RECORD_HEADER_BYTES + 22;
        let group_count = u16::from_ne_bytes(
            bytes[group_count_offset..group_count_offset + 2]
                .try_into()
                .context("read Windows processor group count")?,
        );
        if group_count != 1 {
            bail!("Windows processor core does not have exactly one processor group");
        }
        let mask_offset = offset + GROUP_MASK_OFFSET;
        let mask = usize::from_ne_bytes(
            bytes[mask_offset..mask_offset + std::mem::size_of::<usize>()]
                .try_into()
                .context("read Windows processor core mask")?,
        );
        let group_offset = mask_offset + std::mem::size_of::<usize>();
        let group = u16::from_ne_bytes(
            bytes[group_offset..group_offset + 2]
                .try_into()
                .context("read Windows processor group")?,
        );
        if mask == 0 {
            bail!("Windows returned an empty processor-core mask");
        }
        let sibling_ids = (0..usize::BITS)
            .filter(|bit| mask & (1usize << *bit) != 0)
            .map(|bit| {
                u32::from(group)
                    .checked_mul(64)
                    .and_then(|base| base.checked_add(bit))
                    .context("Windows logical CPU identifier overflow")
            })
            .collect::<Result<Vec<_>>>()?;
        let core_id = *sibling_ids
            .first()
            .context("Windows processor-core mask contains no logical processors")?;
        for id in &sibling_ids {
            let group_local_id = u16::try_from(*id % 64)
                .context("Windows processor-group logical CPU id overflow")?;
            logical_cpus.push(CpuLogicalProcessor {
                id: *id,
                socket_id: None,
                numa_node_id: observe_windows_numa_node(group, group_local_id),
                core_id: Some(core_id),
                smt_sibling_ids: sibling_ids.clone(),
                processor_group: Some(group),
                group_logical_cpu_id: Some(group_local_id),
            });
        }
        offset = record_end;
    }
    logical_cpus.sort_by_key(|cpu| cpu.id);
    if logical_cpus.is_empty() || logical_cpus.windows(2).any(|pair| pair[0].id == pair[1].id) {
        bail!("Windows CPU topology is empty or repeats a logical processor");
    }
    Ok(CpuTopology { logical_cpus })
}

#[cfg(windows)]
fn observe_windows_numa_node(group: u16, group_local_id: u16) -> Option<u32> {
    let processor = WindowsProcessorNumber {
        group,
        number: u8::try_from(group_local_id).ok()?,
        reserved: 0,
    };
    let mut node_id = 0u16;
    if unsafe { GetNumaProcessorNodeEx(&processor, &mut node_id) } == 0 {
        None
    } else {
        Some(u32::from(node_id))
    }
}

#[cfg(windows)]
fn observe_allowed_cpu_ids(topology: &CpuTopology) -> Result<BTreeSet<u32>> {
    if let Some(allowed) = observe_current_job_cpu_affinity(topology)? {
        return Ok(allowed);
    }

    let process = unsafe { GetCurrentProcess() };
    let mut group_count = 1u16;
    let mut process_groups = [0u16; 1];
    if unsafe {
        GetProcessGroupAffinity(process, &mut group_count, process_groups.as_mut_ptr())
    } == 0
    {
        if group_count > 1 {
            bail!("multi-group Windows CPU affinity is unsupported by this probe");
        }
        return Err(std::io::Error::last_os_error()).context("read Windows process groups");
    }
    if group_count != 1 {
        bail!("multi-group Windows CPU affinity is unsupported by this probe");
    }
    let mut primary_group_affinity = WindowsGroupAffinity::default();
    if unsafe { GetThreadGroupAffinity(GetCurrentThread(), &mut primary_group_affinity) } == 0 {
        return Err(std::io::Error::last_os_error()).context("read Windows thread processor group");
    }
    let mut process_mask = 0usize;
    let mut system_mask = 0usize;
    if unsafe {
        GetProcessAffinityMask(
            process,
            &mut process_mask,
            &mut system_mask,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error()).context("read Windows process affinity mask");
    }
    if process_groups[0] != primary_group_affinity.group {
        bail!("Windows process and sampling thread use different primary groups");
    }
    if process_mask == 0 || process_mask & !system_mask != 0 {
        bail!("Windows returned an invalid process affinity mask");
    }
    let allowed_mask = process_mask & primary_group_affinity.mask & system_mask;
    if allowed_mask == 0 {
        bail!("Windows process and primary-thread affinity have no common CPU");
    }
    let allowed = (0..usize::BITS)
        .filter(|bit| allowed_mask & (1usize << *bit) != 0)
        .map(|bit| {
            u32::from(primary_group_affinity.group)
                .checked_mul(64)
                .and_then(|base| base.checked_add(bit))
                .context("Windows allowed CPU identifier overflow")
        })
        .collect::<Result<BTreeSet<_>>>()?;
    let topology_ids = topology
        .logical_cpus
        .iter()
        .map(|cpu| cpu.id)
        .collect::<BTreeSet<_>>();
    if !allowed.is_subset(&topology_ids) {
        bail!("Windows process affinity references a CPU outside current topology");
    }
    Ok(allowed)
}

#[cfg(windows)]
fn observe_current_job_cpu_affinity(
    topology: &CpuTopology,
) -> Result<Option<BTreeSet<u32>>> {
    const JOB_OBJECT_GROUP_INFORMATION_EX: i32 = 14;

    let process = unsafe { GetCurrentProcess() };
    let mut in_job = 0i32;
    if unsafe { IsProcessInJob(process, std::ptr::null_mut(), &mut in_job) } == 0 {
        return Err(std::io::Error::last_os_error()).context("check Windows worker job membership");
    }
    if in_job == 0 {
        return Ok(None);
    }

    let topology_groups = topology
        .logical_cpus
        .iter()
        .filter_map(|cpu| cpu.processor_group)
        .collect::<BTreeSet<_>>();
    if topology_groups.is_empty() {
        bail!("Windows job affinity requires processor-group topology");
    }
    let mut affinities = vec![WindowsGroupAffinity::default(); topology_groups.len()];
    let buffer_bytes = affinities
        .len()
        .checked_mul(std::mem::size_of::<WindowsGroupAffinity>())
        .and_then(|bytes| u32::try_from(bytes).ok())
        .context("Windows job affinity buffer size overflow")?;
    let mut returned_bytes = 0u32;
    if unsafe {
        QueryInformationJobObject(
            std::ptr::null_mut(),
            JOB_OBJECT_GROUP_INFORMATION_EX,
            affinities.as_mut_ptr().cast(),
            buffer_bytes,
            &mut returned_bytes,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error())
            .context("read Windows worker job processor-group affinity");
    }
    let entry_bytes = std::mem::size_of::<WindowsGroupAffinity>();
    if returned_bytes == 0
        || returned_bytes > buffer_bytes
        || returned_bytes as usize % entry_bytes != 0
    {
        bail!("Windows job returned an invalid processor-group affinity size");
    }
    affinities.truncate(returned_bytes as usize / entry_bytes);
    Ok(Some(cpu_ids_for_group_affinities(&affinities, topology)?))
}

#[cfg(windows)]
fn cpu_ids_for_group_affinities(
    affinities: &[WindowsGroupAffinity],
    topology: &CpuTopology,
) -> Result<BTreeSet<u32>> {
    let mut allowed = BTreeSet::new();
    let mut seen_groups = BTreeSet::new();
    for affinity in affinities {
        if affinity.mask == 0 || !seen_groups.insert(affinity.group) {
            bail!("Windows job affinity has an empty or repeated processor group");
        }
        let mut topology_mask = 0usize;
        for cpu in topology
            .logical_cpus
            .iter()
            .filter(|cpu| cpu.processor_group == Some(affinity.group))
        {
            let group_local_id = cpu
                .group_logical_cpu_id
                .context("Windows CPU topology is missing a group-local identifier")?;
            if u32::from(group_local_id) >= usize::BITS {
                bail!("Windows group-local CPU identifier exceeds the affinity mask width");
            }
            let bit = 1usize << group_local_id;
            topology_mask |= bit;
            if affinity.mask & bit != 0 {
                allowed.insert(cpu.id);
            }
        }
        if topology_mask & affinity.mask != affinity.mask {
            bail!("Windows job affinity references a CPU outside current topology");
        }
    }
    if allowed.is_empty() {
        bail!("Windows job affinity has no CPU in the observed topology");
    }
    Ok(allowed)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn observe_cpu_topology() -> Result<CpuTopology> {
    bail!("CPU topology sampling is unsupported on this operating system")
}

#[cfg(not(any(target_os = "linux", windows)))]
fn observe_allowed_cpu_ids(_topology: &CpuTopology) -> Result<BTreeSet<u32>> {
    bail!("allowed CPU sampling is unsupported on this operating system")
}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
#[allow(dead_code)]
struct WindowsProcessorNumber {
    group: u16,
    number: u8,
    reserved: u8,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WindowsGroupAffinity {
    mask: usize,
    group: u16,
    reserved: [u16; 3],
}

#[cfg(windows)]
#[link(name = "kernel32")]
#[allow(non_snake_case)]
unsafe extern "system" {
    fn GetLogicalProcessorInformationEx(
        relationship: u32,
        buffer: *mut std::ffi::c_void,
        returned_length: *mut u32,
    ) -> i32;
    fn GetCurrentThread() -> *mut std::ffi::c_void;
    fn GetThreadGroupAffinity(
        thread: *mut std::ffi::c_void,
        group_affinity: *mut WindowsGroupAffinity,
    ) -> i32;
    fn GetNumaProcessorNodeEx(
        processor: *const WindowsProcessorNumber,
        node_number: *mut u16,
    ) -> i32;
    fn GetCurrentProcess() -> *mut std::ffi::c_void;
    fn IsProcessInJob(
        process: *mut std::ffi::c_void,
        job: *mut std::ffi::c_void,
        result: *mut i32,
    ) -> i32;
    fn QueryInformationJobObject(
        job: *mut std::ffi::c_void,
        information_class: i32,
        information: *mut std::ffi::c_void,
        information_length: u32,
        returned_length: *mut u32,
    ) -> i32;
    fn GetProcessAffinityMask(
        process: *mut std::ffi::c_void,
        process_affinity_mask: *mut usize,
        system_affinity_mask: *mut usize,
    ) -> i32;
    fn GetProcessGroupAffinity(
        process: *mut std::ffi::c_void,
        group_count: *mut u16,
        group_array: *mut u16,
    ) -> i32;
}

struct MemoryObservation {
    total_bytes: u64,
    available_bytes: u64,
}

#[cfg(target_os = "linux")]
fn observe_memory() -> Result<MemoryObservation> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").context("read /proc/meminfo")?;
    let parse_kib = |name: &str| -> Result<u64> {
        let line = meminfo
            .lines()
            .find(|line| line.starts_with(name))
            .with_context(|| format!("/proc/meminfo does not expose {name}"))?;
        let kib = line
            .split_whitespace()
            .nth(1)
            .with_context(|| format!("{name} is missing its value"))?
            .parse::<u64>()
            .with_context(|| format!("parse {name}"))?;
        kib.checked_mul(1024).with_context(|| format!("{name} overflow"))
    };
    let memory = MemoryObservation {
        total_bytes: parse_kib("MemTotal:")?,
        available_bytes: parse_kib("MemAvailable:")?,
    };
    validate_memory(memory)
}

#[cfg(windows)]
fn observe_memory() -> Result<MemoryObservation> {
    use windows_sys::Win32::System::SystemInformation::{
        GlobalMemoryStatusEx, MEMORYSTATUSEX,
    };

    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return Err(std::io::Error::last_os_error()).context("GlobalMemoryStatusEx");
    }
    validate_memory(MemoryObservation {
        total_bytes: status.ullTotalPhys,
        available_bytes: status.ullAvailPhys,
    })
}

#[cfg(not(any(target_os = "linux", windows)))]
fn observe_memory() -> Result<MemoryObservation> {
    bail!("host memory sampling is unsupported on this operating system")
}

fn validate_memory(memory: MemoryObservation) -> Result<MemoryObservation> {
    if memory.total_bytes == 0 || memory.available_bytes > memory.total_bytes {
        bail!("host memory sample is outside its valid range");
    }
    Ok(memory)
}

fn nvidia_smi_timeout(previous_devices: Option<&[GpuDeviceSnapshot]>) -> Duration {
    if previous_devices.is_some() {
        NVIDIA_SAMPLE_TIMEOUT
    } else {
        NVIDIA_INITIAL_SAMPLE_TIMEOUT
    }
}

/// During discovery, earlier UUIDs must not consume the entire budget of later
/// probes. Keep a single absolute deadline across all devices for live sampling.
fn nvml_device_deadline(
    scan_started: Instant,
    device_started: Instant,
    previous_devices: Option<&[GpuDeviceSnapshot]>,
) -> Instant {
    if previous_devices.is_some() {
        return scan_started + NVIDIA_NVML_SAMPLE_TIMEOUT;
    }
    (device_started + NVIDIA_NVML_SAMPLE_TIMEOUT)
        .min(scan_started + NVIDIA_NVML_INITIAL_SCAN_TIMEOUT)
}

/// A previous inventory from this node and boot selects the live sampling
/// budget. Its device facts are consulted only when NVML gives no observation.
fn discover_nvidia_gpus(previous_devices: Option<&[GpuDeviceSnapshot]>) -> Result<Vec<GpuDeviceSnapshot>> {
    const QUERY_WITH_MIG_MODE: &str =
        "uuid,pci.bus_id,name,memory.total,utilization.gpu,temperature.gpu,mig.mode.current";
    const LEGACY_QUERY: &str =
        "uuid,pci.bus_id,name,memory.total,utilization.gpu,temperature.gpu";

    let deadline = Instant::now() + nvidia_smi_timeout(previous_devices);
    let (output, includes_mig_mode) = match query_nvidia_smi(QUERY_WITH_MIG_MODE, deadline) {
        Ok(output) => (output, true),
        Err(mig_query_error) if Instant::now() < deadline => {
            let output = query_nvidia_smi(LEGACY_QUERY, deadline)
                .with_context(|| format!("MIG-aware nvidia-smi query failed: {mig_query_error:#}"))?;
            (output, false)
        }
        Err(error) => return Err(error.into()),
    };
    let stdout = String::from_utf8(output).context("nvidia-smi output is not UTF-8")?;
    let mut devices = parse_nvidia_smi_output(&stdout, includes_mig_mode)?;
    if std::env::var("FULLMAG_HOST_LEDGER_PROFILE").as_deref() == Ok("group-ledger-v1") {
        let selected_uuids: Vec<String> = if let Ok(list) =
            std::env::var("FULLMAG_DEV_CUDA_DEVICE_UUIDS")
        {
            list.split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect()
        } else if let Ok(single) = std::env::var("FULLMAG_DEV_CUDA_DEVICE_UUID") {
            let trimmed = single.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_string()]
            }
        } else {
            Vec::new()
        };
        if !selected_uuids.is_empty() {
            devices = select_pinned_dev_cuda_devices(&devices, &selected_uuids)?;
        }
    }
    let mig_enabled = if includes_mig_mode {
        nvidia_smi_mig_enabled_uuids(&stdout)
    } else {
        BTreeSet::new()
    };
    // NVML is a separate, bounded evidence path. Do not spend the remaining
    // nvidia-smi budget on a child probe: a slow SMI query must not turn a
    // valid physical GPU into an unobserved partition.
    let nvml_started = Instant::now();
    for device in &mut devices {
        if matches!(
            &device.partition,
            Reported::Available {
                value: GpuPartition::Unknown
            }
        ) {
            let report = crate::nvml_gpu_partition::full_device_probe_until(
                &device.uuid,
                nvml_device_deadline(nvml_started, Instant::now(), previous_devices),
            );
            match report.outcome {
                crate::nvml_gpu_partition::FullDeviceProbeOutcome::FullDevice => {
                    device.partition = Reported::Available {
                        value: GpuPartition::FullDevice,
                    };
                }
                crate::nvml_gpu_partition::FullDeviceProbeOutcome::NotFullDevice => {}
                crate::nvml_gpu_partition::FullDeviceProbeOutcome::Inconclusive(reason) => {
                    eprintln!(
                        "[fullmag-runtime-control] NVML GPU partition probe inconclusive: uuid={} reason={} attempts={} timed_out={}",
                        device.uuid,
                        reason.as_str(),
                        report.attempts,
                        report.timed_out,
                    );
                    if reason.is_retryable() && !mig_enabled.contains(&device.uuid) {
                        retain_unconfirmed_full_device_partition(device, previous_devices);
                    }
                }
            }
        }
    }
    Ok(devices)
}

fn select_pinned_dev_cuda_devices(
    devices: &[GpuDeviceSnapshot],
    selected_uuids: &[String],
) -> Result<Vec<GpuDeviceSnapshot>> {
    let mut seen_uuids = BTreeSet::new();
    let mut ordered_devices = Vec::with_capacity(selected_uuids.len());
    for (ordinal, target_uuid) in selected_uuids.iter().enumerate() {
        let canonical_key = target_uuid.to_ascii_lowercase();
        if !seen_uuids.insert(canonical_key) {
            bail!(
                "the pinned DEV CUDA UUID {target_uuid} is duplicated in the selected NVIDIA inventory"
            );
        }
        let mut matches: Vec<GpuDeviceSnapshot> = devices
            .iter()
            .filter(|device| target_uuid.eq_ignore_ascii_case(&device.uuid))
            .cloned()
            .collect();
        if matches.len() != 1 {
            bail!(
                "the pinned DEV CUDA UUID {target_uuid} is missing or ambiguous in the NVIDIA inventory"
            );
        }
        let mut device = matches.remove(0);
        device.uuid = target_uuid.clone();
        // CUDA_VISIBLE_DEVICES exposes the pinned UUID list at ordinals 0..N.
        device.local_ordinal = Observation::Available {
            value: u32::try_from(ordinal).context("GPU ordinal does not fit in u32")?,
        };
        ordered_devices.push(device);
    }
    // ComputeNodeSnapshot requires the physical GPU inventory to be sorted
    // and unique by full UUID while preserving each GPU's CUDA_VISIBLE_DEVICES ordinal.
    ordered_devices.sort_by(|left, right| left.uuid.cmp(&right.uuid));
    Ok(ordered_devices)
}

/// UUIDs for which nvidia-smi positively reported MIG mode as enabled. That
/// report is evidence against a full device even when NVML gives none.
fn nvidia_smi_mig_enabled_uuids(output: &str) -> BTreeSet<String> {
    output
        .lines()
        .filter_map(|line| {
            let columns = line.split(',').map(str::trim).collect::<Vec<_>>();
            (columns.len() == 7 && columns[6].eq_ignore_ascii_case("enabled"))
                .then(|| columns[0].to_owned())
        })
        .collect()
}

/// An inconclusive NVML probe is an absent observation, not a partition
/// change. When the previous sample of this boot proved the same UUID at the
/// same PCI id to be a full device, the partition is reported unavailable
/// with that identity as last-known: the inventory digest is unchanged, so
/// the sample stays publishable, while GPU admission, which requires a
/// current `full_device`, stays closed until a probe confirms it again.
/// A positive non-full result, a new device or a changed binding is never
/// retained and keeps failing publication closed.
fn retain_unconfirmed_full_device_partition(
    device: &mut GpuDeviceSnapshot,
    previous_devices: Option<&[GpuDeviceSnapshot]>,
) {
    let proven_full_device = previous_devices.unwrap_or_default().iter().any(|previous| {
        previous.uuid == device.uuid
            && previous.pci_id.known_value().is_some()
            && previous.pci_id.known_value() == device.pci_id.known_value()
            && previous.partition.known_value() == Some(&GpuPartition::FullDevice)
    });
    if proven_full_device {
        device.partition = Reported::Unavailable {
            reason: UnavailableReason::ProbeFailed,
            last_known: Some(GpuPartition::FullDevice),
        };
    }
}

fn query_nvidia_smi(
    query: &str,
    deadline: Instant,
) -> std::result::Result<Vec<u8>, NvidiaProbeUnavailable> {
    let query_arg = format!("--query-gpu={query}");
    let mut command = Command::new("nvidia-smi");
    remove_local_compute_operator_token(&mut command);
    let mut child = command
        .args([query_arg.as_str(), "--format=csv,noheader,nounits"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(NvidiaProbeUnavailable::launch)?;
    loop {
        if child
            .try_wait()
            .map_err(NvidiaProbeUnavailable::poll)?
            .is_some()
        {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(NvidiaProbeUnavailable::timeout());
        }
        thread::sleep(Duration::from_millis(25));
    }
    let output = child
        .wait_with_output()
        .map_err(NvidiaProbeUnavailable::collect)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(NvidiaProbeUnavailable::exited(output.status, stderr));
    }
    Ok(output.stdout)
}

fn parse_nvidia_smi_output(output: &str, includes_mig_mode: bool) -> Result<Vec<GpuDeviceSnapshot>> {
    let mut devices = output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
        .map(|(ordinal, line)| {
            let columns = line.split(',').map(str::trim).collect::<Vec<_>>();
            let expected_columns = if includes_mig_mode { 7 } else { 6 };
            if columns.len() != expected_columns {
                bail!("nvidia-smi returned an unexpected GPU row shape");
            }
            if columns[0].is_empty()
                || !columns[0]
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            {
                bail!("nvidia-smi returned an invalid GPU UUID");
            }
            let ordinal = u32::try_from(ordinal).context("GPU ordinal does not fit in u32")?;
            let partition = if includes_mig_mode && columns[6].eq_ignore_ascii_case("disabled") {
                GpuPartition::FullDevice
            } else {
                // An enabled MIG parent or an unsupported/unknown report is not
                // safe to allocate as one exclusive physical device.
                GpuPartition::Unknown
            };
            Ok(GpuDeviceSnapshot {
                uuid: columns[0].to_owned(),
                pci_id: reported_text(columns[1]),
                name: reported_text(columns[2]),
                local_ordinal: Observation::Available { value: ordinal },
                vram_bytes: reported_mib(columns[3])?,
                utilization_percent: observed_percent(columns[4])?,
                temperature_millicelsius: observed_temperature(columns[5])?,
                partition: Reported::Available { value: partition },
                topology: Reported::Unavailable {
                    reason: UnavailableReason::NotReported,
                    last_known: None,
                },
                runtime_compatibility: Reported::Unavailable {
                    reason: UnavailableReason::NotReported,
                    last_known: None,
                },
            })
        })
        .collect::<Result<Vec<_>>>()?;
    if devices.is_empty() {
        bail!("nvidia-smi reported no NVIDIA devices");
    }
    devices.sort_by(|left, right| left.uuid.cmp(&right.uuid));
    Ok(devices)
}

fn reported_text(value: &str) -> Reported<String> {
    if value.is_empty() || is_unavailable_text(value) {
        Reported::Unavailable {
            reason: UnavailableReason::NotReported,
            last_known: None,
        }
    } else {
        Reported::Available {
            value: value.to_owned(),
        }
    }
}

fn reported_mib(value: &str) -> Result<Reported<u64>> {
    match parse_optional_u64(value, "GPU memory")? {
        Some(mib) => Ok(Reported::Available {
            value: mib
                .checked_mul(NVIDIA_MEMORY_MIB)
                .context("GPU memory byte count overflow")?,
        }),
        None => Ok(Reported::Unavailable {
            reason: UnavailableReason::NotReported,
            last_known: None,
        }),
    }
}

fn observed_percent(value: &str) -> Result<Observation<u8>> {
    match parse_optional_u64(value, "GPU utilization")? {
        Some(percent) if percent <= 100 => Ok(Observation::Available {
            value: u8::try_from(percent).context("GPU utilization does not fit in u8")?,
        }),
        Some(_) => bail!("nvidia-smi returned GPU utilization above 100 percent"),
        None => Ok(Observation::Unavailable {
            reason: UnavailableReason::NotReported,
        }),
    }
}

fn observed_temperature(value: &str) -> Result<Observation<i32>> {
    if is_unavailable_text(value) {
        return Ok(Observation::Unavailable {
            reason: UnavailableReason::NotReported,
        });
    }
    let celsius = value
        .trim()
        .parse::<f64>()
        .context("parse GPU temperature from nvidia-smi")?;
    if !celsius.is_finite() || celsius < 0.0 {
        bail!("nvidia-smi returned an invalid GPU temperature");
    }
    let milli = (celsius * 1000.0).round();
    if !milli.is_finite() || milli > f64::from(i32::MAX) {
        bail!("GPU temperature does not fit in i32 millicelsius");
    }
    Ok(Observation::Available {
        value: milli as i32,
    })
}

fn parse_optional_u64(value: &str, field: &str) -> Result<Option<u64>> {
    if is_unavailable_text(value) {
        return Ok(None);
    }
    value
        .parse::<u64>()
        .map(Some)
        .with_context(|| format!("parse {field} from nvidia-smi"))
}

fn is_unavailable_text(value: &str) -> bool {
    matches!(value.trim(), "N/A" | "[N/A]" | "-" | "Not Supported")
}

fn gpu_failure_reason(error: &anyhow::Error) -> UnavailableReason {
    if error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }) || error.to_string().contains("reported no NVIDIA devices")
    {
        UnavailableReason::SourceUnavailable
    } else if error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
    }) {
        UnavailableReason::PermissionDenied
    } else {
        UnavailableReason::ProbeFailed
    }
}

/// Nanoseconds since boot from `CLOCK_BOOTTIME`, which includes suspend and
/// is never stepped by wall-clock synchronization.
#[cfg(target_os = "linux")]
pub fn current_boot_monotonic_ns() -> Result<u64> {
    let mut value = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `value` is a valid, writable timespec for the duration of the call.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut value) } != 0 {
        return Err(std::io::Error::last_os_error()).context("read Linux CLOCK_BOOTTIME");
    }
    let seconds = u64::try_from(value.tv_sec).context("CLOCK_BOOTTIME seconds are negative")?;
    let nanoseconds =
        u64::try_from(value.tv_nsec).context("CLOCK_BOOTTIME nanoseconds are negative")?;
    seconds
        .checked_mul(1_000_000_000)
        .and_then(|value| value.checked_add(nanoseconds))
        .context("CLOCK_BOOTTIME overflow")
}

/// Milliseconds since boot scaled to nanoseconds; the tick counter is never
/// adjusted by wall-clock synchronization.
#[cfg(windows)]
pub fn current_boot_monotonic_ns() -> Result<u64> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;

    unsafe { GetTickCount64() }
        .checked_mul(1_000_000)
        .context("Windows tick count overflow")
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn current_boot_monotonic_ns() -> Result<u64> {
    bail!("boot-relative monotonic time is unsupported on this operating system")
}

#[cfg(target_os = "linux")]
pub fn current_host_boot_id(_now: DateTime<Utc>) -> Result<String> {
    let boot_id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .context("read Linux boot identity")?;
    let boot_id = boot_id.trim();
    if boot_id.is_empty()
        || !boot_id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        bail!("Linux boot identity is malformed");
    }
    Ok(format!("linux-boot-{boot_id}"))
}

#[cfg(windows)]
pub fn current_host_boot_id(now: DateTime<Utc>) -> Result<String> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;

    // Windows exposes uptime directly through this API. The derived boot time
    // stays stable across service restarts; a wall-clock correction can only
    // conservatively create a new identity and reset inventory revisions.
    let uptime_millis = i64::try_from(unsafe { GetTickCount64() })
        .context("Windows uptime does not fit in i64 milliseconds")?;
    let boot_time_seconds = now
        .timestamp_millis()
        .checked_sub(uptime_millis)
        .context("Windows boot-time estimate overflow")?
        .div_euclid(1000);
    Ok(format!("windows-boot-{boot_time_seconds}"))
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn current_host_boot_id(_now: DateTime<Utc>) -> Result<String> {
    bail!("host boot identity sampling is unsupported on this operating system")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu_status(cuda_runtime: bool, ceed: bool) -> fullmag_runner::NativeFemGpuStatus {
        fullmag_runner::NativeFemGpuStatus {
            built_with_mfem_stack: true,
            built_with_cuda_runtime: cuda_runtime,
            built_with_ceed: ceed,
            reason_cpu: String::new(),
            cpu_available: true,
            available: false,
            visible_cuda_device_count: 0,
            requested_gpu_index: -1,
            resolved_gpu_index: -1,
            memory_free_bytes: 0,
            memory_total_bytes: 0,
            reason_gpu: String::new(),
        }
    }

    #[test]
    fn slurm_cpu_only_mfem_is_scoped_to_the_verified_allocation() {
        let cpu_only = cpu_status(false, false);
        assert!(validate_cpu_abi(&cpu_only, true, true).is_ok());
        assert!(validate_cpu_abi(&cpu_only, true, false).is_err());
        let full = cpu_status(true, true);
        for verified in [false, true] {
            assert!(validate_cpu_abi(&full, true, verified).is_ok());
            assert!(validate_cpu_abi(&cpu_status(true, false), true, verified).is_err());
            assert!(validate_cpu_abi(&cpu_status(false, true), true, verified).is_err());
        }
    }

    #[test]
    fn slurm_cpu_requires_native_mfem_and_no_visible_gpu() {
        let status = cpu_status(false, false);
        assert!(validate_cpu_abi(&status, false, true).is_err());
        use fullmag_runner::NativeFemGpuStatus;
        for invalid in [
            NativeFemGpuStatus { built_with_mfem_stack: false, ..status.clone() },
            NativeFemGpuStatus { cpu_available: false, ..status.clone() },
            NativeFemGpuStatus { available: true, ..status.clone() },
            NativeFemGpuStatus { visible_cuda_device_count: 1, ..status.clone() },
            NativeFemGpuStatus { resolved_gpu_index: 0, ..status },
        ] {
            assert!(validate_cpu_abi(&invalid, true, true).is_err());
        }
    }

    fn warm_probe_fixture() -> (ComputeNodeSnapshot, HostRuntimeReadiness) {
        let now = Utc::now();
        let uuid = "GPU-00000000-0000-4000-8000-000000000001".to_owned();
        let snapshot = ComputeNodeSnapshot::new(
            ComputeNodeSnapshotData {
                node_id: "node-warm".into(),
                boot_id: "boot-warm".into(),
                runtime_owner_id: "runtime-owner".into(),
                owner_epoch: 1,
                host_owner_id: Some("host-owner".into()),
                host_owner_epoch: Some(1),
                inventory_revision: 1,
                capabilities_revision: 1,
                cpu: CpuSnapshot {
                    topology: Reported::Available {
                        value: CpuTopology {
                            logical_cpus: vec![CpuLogicalProcessor {
                                id: 0,
                                socket_id: Some(0),
                                numa_node_id: Some(0),
                                core_id: Some(0),
                                smt_sibling_ids: vec![0],
                                processor_group: None,
                                group_logical_cpu_id: None,
                            }],
                        },
                    },
                    os_constraints: CpuOsConstraints {
                        allowed_logical_cpu_ids: Reported::Available {
                            value: BTreeSet::from([0]),
                        },
                        quota: Reported::Available {
                            value: CpuQuota::Unlimited,
                        },
                    },
                    effective_capacity_millis: Observation::Available { value: 1000 },
                    load_percent: Observation::Unavailable {
                        reason: UnavailableReason::NotReported,
                    },
                },
                memory: MemorySnapshot {
                    total_bytes: Observation::Available { value: 1024 },
                    available_bytes: Observation::Available { value: 512 },
                },
                gpus: Reported::Available {
                    value: vec![GpuDeviceSnapshot {
                        uuid: uuid.clone(),
                        pci_id: Reported::Available {
                            value: "0000:01:00.0".into(),
                        },
                        name: Reported::Available {
                            value: "Fixture GPU".into(),
                        },
                        local_ordinal: Observation::Available { value: 0 },
                        vram_bytes: Reported::Available { value: 4096 },
                        utilization_percent: Observation::Available { value: 0 },
                        temperature_millicelsius: Observation::Available { value: 40000 },
                        partition: Reported::Available {
                            value: GpuPartition::FullDevice,
                        },
                        topology: Reported::Available {
                            value: fullmag_session::compute_node_snapshot::GpuTopology {
                                numa_node_id: Some(0),
                                pci_root_id: Some("0000:00:00.0".into()),
                            },
                        },
                        runtime_compatibility: Reported::Available {
                            value: vec!["fem.gpu".into()],
                        },
                    }],
                },
                capabilities: Reported::Available {
                    value: vec!["fem.gpu".into()],
                },
                sample: ComputeNodeSample::new(SampleSource::HostOs, now.clone(), None, now.clone()),
                enforcement: EnforcementSnapshot {
                    cpu_affinity: EnforcementStatus::Unavailable,
                    cpu_quota: EnforcementStatus::Supported,
                    memory_cap: EnforcementStatus::Advisory,
                    gpu_visibility: EnforcementStatus::Supported,
                    storage_quota: EnforcementStatus::Advisory,
                },
            },
            now,
        )
        .unwrap();
        let readiness = HostRuntimeReadiness {
            schema_version: fullmag_session::host_resource_ledger::HOST_RUNTIME_READINESS_SCHEMA_V1
                .into(),
            status: "ready".into(),
            source_kind: "native_fem_gpu_abi".into(),
            source_snapshot_sha256: "a".repeat(64),
            runtime_identity_sha256: "b".repeat(64),
            capabilities: vec!["fem.gpu".into()],
            gpu_runtime_compatibility: [(uuid, vec!["fem.gpu".into()])]
                .into_iter()
                .collect(),
            gpu_visibility: EnforcementStatus::Supported,
            inventory_sha256: Some(snapshot.inventory_sha256.clone()),
            capabilities_sha256: Some(snapshot.computed_capabilities_sha256().unwrap()),
        };
        (snapshot, readiness)
    }

    #[test]
    fn sample_timestamp_retry_only_applies_to_the_same_node_and_boot() {
        let previous = Utc::now();
        assert!(sample_timestamp_is_non_advancing(
            Some(("node", "boot", &previous)),
            ("node", "boot", &previous),
        ));
        let before = previous - chrono::Duration::milliseconds(1);
        assert!(sample_timestamp_is_non_advancing(
            Some(("node", "boot", &previous)),
            ("node", "boot", &before),
        ));
        let after = previous + chrono::Duration::milliseconds(1);
        assert!(!sample_timestamp_is_non_advancing(
            Some(("node", "boot", &previous)),
            ("node", "boot", &after),
        ));
        assert!(!sample_timestamp_is_non_advancing(
            Some(("node", "boot", &previous)),
            ("node", "new-boot", &before),
        ));
        assert!(!sample_timestamp_is_non_advancing(
            None,
            ("node", "boot", &before),
        ));
    }

    #[test]
    fn timestamp_retry_reprobes_equal_and_backwards_samples_until_advance() {
        let previous = Utc::now();
        let before = previous - chrono::Duration::milliseconds(1);
        let after = previous + chrono::Duration::milliseconds(1);
        let mut candidates = std::collections::VecDeque::from([
            previous.clone(),
            before,
            after.clone(),
        ]);
        let mut captures = 0;
        let mut waits = 0;
        let start = Instant::now();
        let clock = std::cell::Cell::new(start);

        let result = retry_sample_until_timestamp_advances(
            || {
                captures += 1;
                candidates
                    .pop_front()
                    .ok_or_else(|| anyhow::anyhow!("candidate sequence exhausted"))
            },
            |candidate| {
                sample_timestamp_is_non_advancing(
                    Some(("node", "boot", &previous)),
                    ("node", "boot", candidate),
                )
                .then(|| "timestamp did not advance".to_owned())
            },
            || clock.get(),
            |duration| {
                waits += 1;
                clock.set(clock.get() + duration);
            },
        )
        .expect("the advancing sample should be returned");

        assert_eq!(result, after);
        assert_eq!(captures, 3);
        assert_eq!(waits, 2);
    }

    #[test]
    fn timestamp_retry_times_out_without_sleeping() {
        let start = Instant::now();
        let clock = std::cell::Cell::new(start);
        let mut captures = 0;
        let mut waits = 0;

        let error = retry_sample_until_timestamp_advances(
            || {
                captures += 1;
                Ok::<_, anyhow::Error>(0_u8)
            },
            |_| Some("timestamp did not advance".to_owned()),
            || clock.get(),
            |_| {
                waits += 1;
                clock.set(start + SAMPLE_TIMESTAMP_RETRY_WINDOW);
            },
        )
        .expect_err("a permanently non-advancing sample must fail closed");

        assert!(error.to_string().contains("retry window elapsed"));
        assert_eq!(captures, 2);
        assert_eq!(waits, 1);
    }

    #[test]
    fn timestamp_retry_propagates_capture_error_without_waiting() {
        let mut waits = 0;

        let error = retry_sample_until_timestamp_advances(
            || Err::<u8, _>(anyhow::anyhow!("probe failed")),
            |_| panic!("retry reason must not run after a capture error"),
            Instant::now,
            |_: Duration| waits += 1,
        )
        .expect_err("capture errors must be returned immediately");

        assert!(error.to_string().contains("probe failed"));
        assert_eq!(waits, 0);
    }

    #[cfg(all(windows, target_pointer_width = "64"))]
    #[test]
    fn windows_job_affinity_reports_exact_cpu_ids_across_groups() {
        let topology = CpuTopology {
            logical_cpus: vec![
                CpuLogicalProcessor {
                    id: 0,
                    socket_id: None,
                    numa_node_id: None,
                    core_id: None,
                    smt_sibling_ids: vec![0],
                    processor_group: Some(0),
                    group_logical_cpu_id: Some(0),
                },
                CpuLogicalProcessor {
                    id: 63,
                    socket_id: None,
                    numa_node_id: None,
                    core_id: None,
                    smt_sibling_ids: vec![63],
                    processor_group: Some(0),
                    group_logical_cpu_id: Some(63),
                },
                CpuLogicalProcessor {
                    id: 64,
                    socket_id: None,
                    numa_node_id: None,
                    core_id: None,
                    smt_sibling_ids: vec![64],
                    processor_group: Some(1),
                    group_logical_cpu_id: Some(0),
                },
            ],
        };
        let affinities = [
            WindowsGroupAffinity {
                mask: 1 | (1usize << 63),
                group: 0,
                reserved: [0; 3],
            },
            WindowsGroupAffinity {
                mask: 1,
                group: 1,
                reserved: [0; 3],
            },
        ];
        assert_eq!(
            cpu_ids_for_group_affinities(&affinities, &topology).unwrap(),
            BTreeSet::from([0, 63, 64])
        );
        assert!(cpu_ids_for_group_affinities(
            &[WindowsGroupAffinity {
                mask: 0b10,
                group: 1,
                reserved: [0; 3],
            }],
            &topology,
        )
        .is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_cpu_id_list_expands_ranges_and_rejects_ambiguous_sets() {
        assert_eq!(
            parse_cpu_id_list("0-2,5,8-9").unwrap(),
            [0, 1, 2, 5, 8, 9].into_iter().collect()
        );
        assert!(parse_cpu_id_list("0-2,2-3").is_err());
        assert!(parse_cpu_id_list("5-3").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_cgroup_v2_quota_preserves_fractional_capacity() {
        assert_eq!(
            parse_linux_v2_cpu_quota("50000 100000\n").unwrap(),
            CpuQuota::Limited {
                capacity_millis: 500
            }
        );
        assert_eq!(
            parse_linux_v2_cpu_quota("max 100000").unwrap(),
            CpuQuota::Unlimited
        );
        assert!(parse_linux_v2_cpu_quota("50000 0").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn exact_cpu_set_and_quota_bound_effective_capacity() {
        let allowed = [0, 1, 2, 3].into_iter().collect();
        assert_eq!(
            effective_cpu_capacity_millis(
                Ok(1000),
                &Ok(allowed),
                &Ok(CpuQuota::Limited {
                    capacity_millis: 1500
                }),
            )
            .unwrap(),
            1500
        );
        assert_eq!(
            effective_cpu_capacity_millis(
                Ok(2000),
                &Ok([0, 1].into_iter().collect()),
                &Ok(CpuQuota::Limited {
                    capacity_millis: 500
                }),
            )
            .unwrap(),
            500
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_cgroup_subtree_mount_does_not_hide_parent_cpu_quota() {
        let directory = tempfile::tempdir().unwrap();
        let full = directory.path().join("full");
        let subtree = directory.path().join("subtree");
        std::fs::create_dir_all(full.join("workers/control")).unwrap();
        std::fs::create_dir_all(subtree.join("control")).unwrap();
        std::fs::write(full.join("cpu.max"), "400000 100000\n").unwrap();
        for path in [
            full.join("workers"),
            full.join("workers/control"),
            subtree.clone(),
            subtree.join("control"),
        ] {
            std::fs::write(path.join("cpu.max"), "max 100000\n").unwrap();
        }
        let full_mount = format!(
            "31 20 0:28 / {} ro - cgroup2 cgroup rw\n", full.display(),
        );
        let subtree_mount = format!(
            "32 20 0:28 /workers {} rw - cgroup2 cgroup rw\n", subtree.display(),
        );
        for mountinfo in [
            format!("{full_mount}{subtree_mount}"),
            format!("{subtree_mount}{full_mount}"),
        ] {
            assert_eq!(
                observe_linux_cpu_quota("0::/workers/control\n", &mountinfo).unwrap(),
                CpuQuota::Limited { capacity_millis: 4000 },
            );
        }
    }

    #[test]
    fn unknown_cpu_quota_does_not_publish_fallback_capacity() {
        let fallback: Result<u64> = Ok(2000);
        let allowed: Result<BTreeSet<u32>> = Ok([0, 1].into_iter().collect());
        let quota: Result<CpuQuota> = Err(anyhow::anyhow!("quota sampling is unsupported"));

        assert!(effective_cpu_capacity_millis(fallback, &allowed, &quota).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_mountinfo_paths_decode_escaped_spaces_and_respect_mount_roots() {
        assert_eq!(
            decode_mountinfo_path("/sys/fs/cgroup/cpu\\040set").unwrap(),
            "/sys/fs/cgroup/cpu set"
        );
        assert_eq!(
            linux_cgroup_mount_path(
                std::path::Path::new("/tenant/job"),
                std::path::Path::new("/tenant"),
                std::path::Path::new("/sys/fs/cgroup"),
            )
            .unwrap(),
            std::path::PathBuf::from("/sys/fs/cgroup/job")
        );
    }

    #[test]
    fn gpu_temperature_accepts_decimal_and_integral_degrees() {
        assert_eq!(observed_temperature("52.90").unwrap(),
                   Observation::Available { value: 52_900 });
        assert_eq!(observed_temperature("71").unwrap(),
                   Observation::Available { value: 71_000 });
    }

    #[test]
    fn gpu_temperature_rejects_invalid_reports_and_preserves_unavailable() {
        for value in ["NaN", "inf", "-1", "2147484", "invalid"] {
            assert!(observed_temperature(value).is_err(), "{value}");
        }
        assert_eq!(observed_temperature("N/A").unwrap(),
                   Observation::Unavailable { reason: UnavailableReason::NotReported });
    }

    #[test]
    fn nvidia_smi_only_extends_initial_discovery() {
        assert_eq!(nvidia_smi_timeout(None), Duration::from_secs(5));
        assert_eq!(nvidia_smi_timeout(Some(&[])), Duration::from_secs(2));
        // Host initialization may run three independent scans before its 60 s deadline.
        assert!((nvidia_smi_timeout(None) + NVIDIA_NVML_INITIAL_SCAN_TIMEOUT) * 3
            < Duration::from_secs(60));
    }

    #[test]
    fn nvml_initial_inventory_does_not_starve_later_gpus() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        // Three serial child processes take two seconds each on a busy host.
        for ms in [0, 2_000, 4_000] {
            let deadline = nvml_device_deadline(start, at(ms), None);
            assert!(at(ms + 2_000) < deadline);
            assert_eq!(deadline, at(ms + 5_000));
        }
        // Keep the entire scan bounded even for a long list or a stalled driver.
        assert_eq!(nvml_device_deadline(start, at(11_000), None), at(12_000));
        assert!(nvml_device_deadline(start, at(12_100), None) <= at(12_100));
    }

    #[test]
    fn nvml_recurring_inventory_shares_the_original_deadline() {
        let start = Instant::now();
        for elapsed in [0, 2, 4, 6] {
            let now = start + Duration::from_secs(elapsed);
            assert_eq!(
                nvml_device_deadline(start, now, Some(&[])),
                start + Duration::from_secs(5)
            );
        }
    }

    #[test]
    fn nvidia_rows_preserve_stable_identity_and_mark_unknown_partition() {
        let devices = parse_nvidia_smi_output(
            concat!(
                "GPU-b,pci-0000:02:00.0,NVIDIA B,8192,63,71,Enabled\n",
                "GPU-a,pci-0000:01:00.0,NVIDIA A,4096,N/A,N/A,N/A\n",
            ),
            true,
        )
        .unwrap();
        assert_eq!(devices[0].uuid, "GPU-a");
        assert_eq!(devices[0].local_ordinal, Observation::Available { value: 1 });
        assert_eq!(
            devices[0].partition,
            Reported::Available {
                value: GpuPartition::Unknown
            }
        );
        assert_eq!(
            devices[0].utilization_percent,
            Observation::Unavailable {
                reason: UnavailableReason::NotReported
            }
        );
        assert_eq!(devices[1].vram_bytes, Reported::Available { value: 8192 * NVIDIA_MEMORY_MIB });
        assert_eq!(devices[1].temperature_millicelsius, Observation::Available { value: 71_000 });
    }

    #[test]
    fn pinned_dev_cuda_devices_are_sorted_by_uuid_while_preserving_cuda_visible_ordinals() {
        let devices = parse_nvidia_smi_output(
            concat!(
                "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f,pci-0000:01:00.0,NVIDIA GeForce RTX 3080,10240,0,40,Disabled\n",
                "GPU-29800bbf-865d-2464-c143-8caef386f74a,pci-0000:02:00.0,NVIDIA GeForce RTX 2080 Ti,11264,0,38,Disabled\n",
                "GPU-51cf02ae-8254-00fd-d535-c0b492a42a1f,pci-0000:03:00.0,NVIDIA GeForce RTX 2080 Ti,11264,0,39,Disabled\n",
                "GPU-00000000-0000-0000-0000-000000000000,pci-0000:04:00.0,NVIDIA Excluded,8192,0,35,Disabled\n",
            ),
            true,
        )
        .unwrap();
        let selected_uuids = vec![
            "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f".to_owned(),
            "GPU-29800bbf-865d-2464-c143-8caef386f74a".to_owned(),
            "GPU-51cf02ae-8254-00fd-d535-c0b492a42a1f".to_owned(),
        ];

        let pinned = select_pinned_dev_cuda_devices(&devices, &selected_uuids).unwrap();
        let observed: Vec<(&str, Observation<u32>)> = pinned
            .iter()
            .map(|device| (device.uuid.as_str(), device.local_ordinal.clone()))
            .collect();
        assert_eq!(
            observed,
            vec![
                (
                    "GPU-29800bbf-865d-2464-c143-8caef386f74a",
                    Observation::Available { value: 1 },
                ),
                (
                    "GPU-51cf02ae-8254-00fd-d535-c0b492a42a1f",
                    Observation::Available { value: 2 },
                ),
                (
                    "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f",
                    Observation::Available { value: 0 },
                ),
            ]
        );
        assert!(pinned.windows(2).all(|pair| pair[0].uuid < pair[1].uuid));

        let duplicate_error = select_pinned_dev_cuda_devices(
            &devices,
            &[
                "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f".to_owned(),
                "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f".to_owned(),
            ],
        )
        .unwrap_err();
        assert!(duplicate_error.to_string().contains("duplicated"));

        let missing_error = select_pinned_dev_cuda_devices(
            &devices,
            &["GPU-ffffffff-ffff-ffff-ffff-ffffffffffff".to_owned()],
        )
        .unwrap_err();
        assert!(missing_error.to_string().contains("missing or ambiguous"));
    }

    #[test]
    fn dev_gpu_inventory_sorts_physical_ids_without_moving_cuda_ordinals() {
        let devices = parse_nvidia_smi_output(
            concat!(
                "GPU-b,02:00.0,B,8192,63,71,Disabled\n",
                "GPU-c,03:00.0,C,6144,8,66,Disabled\n",
                "GPU-a,01:00.0,A,4096,22,55,Disabled\n",
                "GPU-d,04:00.0,D,8192,0,45,Disabled\n",
            ),
            true,
        )
        .unwrap();
        let selected = ["GPU-c", "GPU-a", "GPU-b"].map(String::from);
        let visible = select_pinned_dev_cuda_devices(&devices, &selected).unwrap();
        assert_eq!(visible.len(), 3);
        for (index, ordinal) in [1, 2, 0].into_iter().enumerate() {
            let mut expected = devices[index].clone();
            expected.local_ordinal = Observation::Available { value: ordinal };
            assert_eq!(visible[index], expected);
        }
        let gpu = select_pinned_dev_cuda_devices(&devices, &["GPU-c".into()]).unwrap();
        assert_eq!(gpu[0].uuid, "GPU-c");
        assert_eq!(gpu[0].local_ordinal, Observation::Available { value: 0 });
    }

    #[test]
    fn dev_gpu_inventory_rejects_repeated_missing_and_ambiguous_ids() {
        let mut devices = parse_nvidia_smi_output("GPU-a,01:00.0,A,4096,0,45,Disabled\n", true).unwrap();
        for selection in [vec!["GPU-a", "GPU-a"], vec!["GPU-a", "gpu-A"], vec!["GPU-x"]] {
            let pins = selection.into_iter().map(String::from).collect::<Vec<_>>();
            assert!(select_pinned_dev_cuda_devices(&devices, &pins).is_err());
        }
        devices.push(devices[0].clone());
        assert!(select_pinned_dev_cuda_devices(&devices, &["GPU-a".into()]).is_err());
    }

    #[test]
    fn disabled_mig_mode_is_the_only_full_device_report() {
        let devices = parse_nvidia_smi_output(
            "GPU-a,pci-0000:01:00.0,NVIDIA A,4096,0,42,Disabled\n",
            true,
        )
        .unwrap();

        assert_eq!(
            devices[0].partition,
            Reported::Available {
                value: GpuPartition::FullDevice
            }
        );
    }

    #[test]
    fn legacy_nvidia_query_preserves_telemetry_without_claiming_partition() {
        let devices = parse_nvidia_smi_output(
            "GPU-a,pci-0000:01:00.0,NVIDIA A,4096,0,42\n",
            false,
        )
        .unwrap();

        assert_eq!(
            devices[0].partition,
            Reported::Available {
                value: GpuPartition::Unknown
            }
        );
    }

    #[test]
    fn absent_nvml_observation_retains_only_a_proven_full_device_partition() {
        let row = "GPU-a,pci-0000:01:00.0,NVIDIA A,4096,0,42,N/A\n";
        let unresolved = parse_nvidia_smi_output(row, true).unwrap().remove(0);
        let mut proven = unresolved.clone();
        proven.partition = Reported::Available {
            value: GpuPartition::FullDevice,
        };
        let retained = Reported::Unavailable {
            reason: UnavailableReason::ProbeFailed,
            last_known: Some(GpuPartition::FullDevice),
        };

        let mut device = unresolved.clone();
        retain_unconfirmed_full_device_partition(&mut device, Some(std::slice::from_ref(&proven)));
        assert_eq!(device.partition, retained);
        // A retained partition chains, and the inventory identity is unchanged.
        let mut chained = proven.clone();
        chained.partition = retained.clone();
        let mut device = unresolved.clone();
        retain_unconfirmed_full_device_partition(&mut device, Some(std::slice::from_ref(&chained)));
        assert_eq!(device.partition, retained);
        assert_eq!(device.partition.known_value(), proven.partition.known_value());

        // No previous sample, a never-proven device, another UUID or another
        // PCI binding keep the unknown partition that fails publication.
        for previous in [
            None,
            Some(vec![unresolved.clone()]),
            Some(vec![GpuDeviceSnapshot {
                uuid: "GPU-b".into(),
                ..proven.clone()
            }]),
            Some(vec![GpuDeviceSnapshot {
                pci_id: reported_text("pci-0000:02:00.0"),
                ..proven.clone()
            }]),
        ] {
            let mut device = unresolved.clone();
            retain_unconfirmed_full_device_partition(&mut device, previous.as_deref());
            assert_eq!(
                device.partition,
                Reported::Available {
                    value: GpuPartition::Unknown
                }
            );
        }
    }

    #[test]
    fn explicit_mig_enabled_report_is_evidence_against_a_full_device() {
        let enabled = nvidia_smi_mig_enabled_uuids(concat!(
            "GPU-b,pci-0000:02:00.0,NVIDIA B,8192,63,71,Enabled\n",
            "GPU-a,pci-0000:01:00.0,NVIDIA A,4096,N/A,N/A,N/A\n",
            "GPU-c,pci-0000:03:00.0,NVIDIA C,4096,0,42,Disabled\n",
        ));
        assert_eq!(enabled, BTreeSet::from(["GPU-b".to_owned()]));
        assert!(nvidia_smi_mig_enabled_uuids("GPU-a,pci-0000:01:00.0,NVIDIA A,4096,0,42\n").is_empty());
    }

    #[test]
    fn empty_or_malformed_gpu_discovery_is_not_reported_as_no_gpu() {
        assert!(parse_nvidia_smi_output("", true).is_err());
        assert!(parse_nvidia_smi_output("GPU-x,only-two-fields", false).is_err());
    }

    #[test]
    fn only_typed_nvidia_probe_failures_are_warm_recoverable() {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;

        let timeout = anyhow::Error::new(NvidiaProbeUnavailable::timeout());
        assert!(nvidia_probe_unavailable(&timeout).is_some());
        assert_eq!(nvidia_probe_reason(&timeout), UnavailableReason::ProbeFailed);

        let missing_command = anyhow::Error::new(NvidiaProbeUnavailable::launch(
            std::io::Error::new(std::io::ErrorKind::NotFound, "nvidia-smi"),
        ));
        assert_eq!(
            nvidia_probe_reason(&missing_command),
            UnavailableReason::SourceUnavailable
        );

        assert!(nvidia_probe_unavailable(&anyhow::Error::new(
            NvidiaProbeUnavailable::launch(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "nvidia-smi access denied",
            )),
        ))
        .is_none());
        assert!(nvidia_probe_unavailable(&anyhow::Error::new(
            NvidiaProbeUnavailable::poll(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "nvidia-smi access denied",
            )),
        ))
        .is_none());
        assert!(nvidia_probe_unavailable(&anyhow::Error::new(
            NvidiaProbeUnavailable::collect(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "nvidia-smi access denied",
            )),
        ))
        .is_none());

        let exited = anyhow::Error::new(NvidiaProbeUnavailable::exited(
            std::process::ExitStatus::from_raw(1),
            "nvidia-smi reported a driver error".into(),
        ));
        assert!(nvidia_probe_unavailable(&exited).is_none());

        let malformed = anyhow::anyhow!("nvidia-smi returned an unexpected GPU row shape");
        assert!(nvidia_probe_unavailable(&malformed).is_none());
    }

    #[test]
    fn typed_timeout_keeps_fresh_cpu_and_marks_gpu_unavailable_with_last_known_identity() {
        let (previous, readiness) = warm_probe_fixture();
        assert_eq!(
            previous.sample.freshness_at(Utc::now()),
            fullmag_session::compute_node_snapshot::SampleFreshness::Current
        );
        assert!(previous.cpu.effective_capacity_millis.value().is_some());

        let timeout = anyhow::Error::new(NvidiaProbeUnavailable::timeout());
        let (gpus, capabilities, gpu_visibility) =
            warm_gpu_probe_projection(&timeout, Some(&previous), &readiness).unwrap();
        assert!(matches!(
            capabilities,
            Reported::Available { ref value } if value == &readiness.capabilities
        ));
        assert_eq!(gpu_visibility, EnforcementStatus::Supported);
        match gpus {
            Reported::Unavailable {
                reason: UnavailableReason::ProbeFailed,
                last_known: Some(value),
            } => assert_eq!(Some(&value), previous.gpus.known_value()),
            other => panic!("warm timeout must retain only explicitly last-known GPU identity: {other:?}"),
        }
    }

    #[test]
    fn typed_timeout_without_previous_gpu_inventory_fails_closed() {
        let (_previous, readiness) = warm_probe_fixture();
        let timeout = anyhow::Error::new(NvidiaProbeUnavailable::timeout());
        let error = warm_gpu_probe_projection(&timeout, None, &readiness).unwrap_err();
        assert!(
            format!("{error:#}").contains("requires a previous GPU inventory"),
            "cold-start transient GPU failure must remain an admission error: {error:#}"
        );
        assert!(error.to_string().contains("exceeded its bounded sampling timeout"));

        let missing = anyhow::Error::new(NvidiaProbeUnavailable::launch(
            std::io::Error::new(std::io::ErrorKind::NotFound, "missing executable"),
        ));
        let error = warm_gpu_probe_projection(&missing, None, &readiness).unwrap_err();
        assert!(error.to_string().contains("launch nvidia-smi: missing executable"));
    }

    #[test]
    fn nvidia_sample_timeout_accommodates_cold_wsl2_startup_while_remaining_bounded() {
        assert!(
            NVIDIA_SAMPLE_TIMEOUT >= Duration::from_secs(10),
            "NVIDIA_SAMPLE_TIMEOUT ({NVIDIA_SAMPLE_TIMEOUT:?}) must be at least 10s to tolerate cold container/WSL2 nvidia-smi startup"
        );
        assert!(
            NVIDIA_SAMPLE_TIMEOUT <= Duration::from_secs(30),
            "NVIDIA_SAMPLE_TIMEOUT ({NVIDIA_SAMPLE_TIMEOUT:?}) must remain strictly bounded"
        );
        assert!(
            NVIDIA_NVML_SAMPLE_TIMEOUT >= Duration::from_secs(5)
                && NVIDIA_NVML_SAMPLE_TIMEOUT <= Duration::from_secs(30),
            "NVIDIA_NVML_SAMPLE_TIMEOUT ({NVIDIA_NVML_SAMPLE_TIMEOUT:?}) must remain bounded"
        );
    }
}
