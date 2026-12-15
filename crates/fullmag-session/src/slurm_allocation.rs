//! A single-node Slurm allocation is owned by slurmstepd. Never create,
//! mutate or delete children in its cgroup. The ledger assigns whole CPUs
//! inside the job's effective cpuset and each worker verifies its affinity.
//! This is an allocation limit, not a delegated per-worker cpu.max quota.

use std::collections::BTreeSet;

use anyhow::{ensure, Context, Result};

use crate::host_resource_ledger::HostResourceLedgerPolicy;

const PREFIX: &str = "slurm-job-";

/// A Slurm caller selects exactly one resource profile. Unset means local.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Device {
    Cpu,
    Gpu,
}

fn parse_device(cpu: bool, gpu: bool) -> Result<Option<Device>> {
    match (cpu, gpu) {
        (false, false) => Ok(None),
        (true, false) => Ok(Some(Device::Cpu)),
        (false, true) => Ok(Some(Device::Gpu)),
        (true, true) => anyhow::bail!("conflicting Slurm CPU and GPU profiles"),
    }
}

pub fn requested_device() -> Result<Option<Device>> {
    let flag = |name| match std::env::var(name) {
        Ok(v) if v == "1" => Ok(true),
        Ok(v) if v == "0" => Ok(false),
        Err(std::env::VarError::NotPresent) => Ok(false),
        _ => anyhow::bail!("{name} must be 0 or 1"),
    };
    parse_device(
        flag("FULLMAG_SERVE_SLURM_CPU")?,
        flag("FULLMAG_SERVE_SLURM_GPU")?,
    )
}

struct Allocation {
    device: Device,
    id: String,
    cpuset: BTreeSet<u32>,
    cpu_millis: u64,
    memory_bytes: u64,
}

#[cfg(any(target_os = "linux", test))]
fn membership<'a>(input: &'a str, job: &str) -> Result<(&'a str, bool)> {
    ensure!(
        !job.is_empty() && job.len() <= 20 && job.bytes().all(|c| c.is_ascii_digit()),
        "invalid Slurm job number"
    );
    let (path, unified) = input
        .lines()
        .find_map(|line| {
            let mut parts = line.splitn(3, ':');
            parts.next()?;
            let controllers = parts.next()?;
            let path = parts.next()?;
            controllers
                .split(',')
                .any(|controller| controller == "cpuset")
                .then_some((path, false))
        })
        .or_else(|| {
            input
                .lines()
                .find_map(|line| line.strip_prefix("0::").map(|path| (path, true)))
        })
        .context("no cpuset controller for the Slurm job")?;
    let component = format!("job_{job}");
    let parts: Vec<_> = path.split('/').skip(1).collect();
    ensure!(
        path.starts_with('/')
            && parts.iter().all(|part| !matches!(*part, "" | "." | ".."))
            && parts
                .iter()
                .filter(|part| part.starts_with("job_"))
                .copied()
                .eq([component.as_str()])
            && parts.iter().any(|part| part.starts_with("step_")),
        "current kernel cgroup does not identify this Slurm job and step"
    );
    Ok((path, unified))
}

#[cfg(any(target_os = "linux", test))]
fn parse_ids(input: &str) -> Result<BTreeSet<u32>> {
    let mut ids = BTreeSet::new();
    for range in input.trim().split(',') {
        let (start, end) = range.split_once('-').unwrap_or((range, range));
        let (first, last) = (start.parse::<u32>()?, end.parse::<u32>()?);
        ensure!(
            first <= last && last < 1_048_576,
            "invalid effective cpuset"
        );
        ids.extend(first..=last);
    }
    ensure!(!ids.is_empty(), "empty Slurm cpuset");
    Ok(ids)
}

#[cfg(target_os = "linux")]
fn observe(pid: Option<u32>) -> Result<Allocation> {
    use std::{env, fs, os::unix::fs::MetadataExt};
    let device = requested_device()?.context("Slurm service was not selected")?;
    let job = env::var("SLURM_JOB_ID").context("missing SLURM_JOB_ID")?;
    let current = fs::read_to_string("/proc/self/cgroup")?;
    let (path, unified) = membership(&current, &job)?;
    if let Some(pid) = pid {
        ensure!(
            membership(&fs::read_to_string(format!("/proc/{pid}/cgroup"))?, &job)?
                == (path, unified),
            "worker does not belong to the supervisor's Slurm step"
        );
    }
    let (root, kind, file) = if unified {
        ("/sys/fs/cgroup", "cgroup2", "cpuset.cpus.effective")
    } else {
        ("/sys/fs/cgroup/cpuset", "cgroup", "cpuset.cpus")
    };
    let mounts = fs::read_to_string("/proc/self/mountinfo")?;
    ensure!(
        mounts.lines().any(
            |line| line.split_once(" - ").is_some_and(|(left, right)| left
                .split_whitespace()
                .nth(4)
                == Some(root)
                && right.split_whitespace().next() == Some(kind))
        ),
        "Slurm cpuset filesystem is not visible"
    );
    let dir = std::path::Path::new(root).join(&path[1..]);
    ensure!(dir.canonicalize()? == dir, "unexpected link in job cgroup");
    let meta = fs::metadata(&dir)?;
    let cpuset = parse_ids(&fs::read_to_string(dir.join(file))?)?;
    let cpus = env::var("SLURM_CPUS_PER_TASK")?.parse::<u64>()?;
    let memory = env::var("SLURM_MEM_PER_NODE")?.parse::<u64>()?;
    ensure!(
        cpus >= 4 && cpus <= cpuset.len() as u64 && memory > 1024,
        "insufficient or inconsistent Slurm allocation"
    );
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    let key = format!(
        "{boot}:{path}:{}:{}:{cpuset:?}:{cpus}:{memory}",
        meta.dev(),
        meta.ino()
    );
    let digest = crate::hex_sha256(key.as_bytes());
    Ok(Allocation {
        device,
        id: format!("{PREFIX}{job}-{}", &digest[..32]),
        cpuset,
        cpu_millis: cpus.checked_mul(1000).context("invalid Slurm CPU count")?,
        memory_bytes: memory
            .checked_mul(1 << 20)
            .context("invalid Slurm memory limit")?,
    })
}

#[cfg(not(target_os = "linux"))]
fn observe(_: Option<u32>) -> Result<Allocation> {
    anyhow::bail!("the Slurm service requires a Linux cpuset")
}

/// The identifier changes across boots, jobs, steps, inode reuse or cpuset changes.
pub fn host_id() -> Result<String> {
    Ok(observe(None)?.id)
}

fn check_policy(policy: &HostResourceLedgerPolicy, job: &Allocation) -> Result<()> {
    ensure!(
        policy.requires_runtime_readiness()
            && policy.is_cpu_only_runtime_profile() == (job.device == Device::Cpu)
            && policy.host_id == job.id
            && !policy.allowed_cpu_ids.is_empty()
            && policy.allowed_cpu_ids.is_subset(&job.cpuset)
            && policy.total_budget.cpu_millis <= job.cpu_millis
            && policy.total_budget.memory_bytes <= job.memory_bytes,
        "host policy differs from the active Slurm allocation"
    );
    Ok(())
}

/// False only for a different host profile. A stale Slurm identity is an error.
pub fn matches_host(policy: &HostResourceLedgerPolicy, pid: Option<u32>) -> Result<bool> {
    if !policy.host_id.starts_with(PREFIX) {
        return Ok(false);
    }
    check_policy(policy, &observe(pid)?)?;
    Ok(true)
}

pub fn job_placement(
    policy: &HostResourceLedgerPolicy,
    ids: &BTreeSet<u32>,
    cpu_millis: u64,
) -> Result<bool> {
    if !matches_host(policy, None)? {
        return Ok(false);
    }
    ensure!(
        !ids.is_empty()
            && ids.is_subset(&policy.allowed_cpu_ids)
            && cpu_millis == ids.len() as u64 * 1000
            && cpu_millis <= policy.total_budget.cpu_millis,
        "Slurm workers require an exact whole-CPU placement"
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slurm_cpu_and_gpu_never_fall_back_to_each_other() {
        assert_eq!(parse_device(false, false).unwrap(), None);
        assert_eq!(parse_device(true, false).unwrap(), Some(Device::Cpu));
        assert_eq!(parse_device(false, true).unwrap(), Some(Device::Gpu));
        assert!(parse_device(true, true).is_err());
    }

    #[test]
    fn changed_step_and_overcommitted_placements_are_refused() {
        let mut job = Allocation {
            device: Device::Gpu,
            id: "slurm-job-105-abc".to_string(),
            cpuset: BTreeSet::from([1, 2, 8, 9]),
            cpu_millis: 4000,
            memory_bytes: 8 << 30,
        };
        let mut policy = HostResourceLedgerPolicy {
            schema_version: crate::host_resource_ledger::HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V2
                .into(),
            host_id: job.id.clone(),
            topology_sha256: "ab".repeat(32),
            revision: 1,
            owner_epoch: 1,
            total_budget: crate::FmsResourceBudget {
                cpu_millis: 4000,
                memory_bytes: 7 << 30,
                gpu_memory_bytes: 0,
                storage_bytes: 1024,
            },
            gpu_vram_bytes_by_uuid: Default::default(),
            allowed_cpu_ids: job.cpuset.clone(),
        };
        check_policy(&policy, &job).unwrap();
        job.device = Device::Cpu;
        assert!(check_policy(&policy, &job).is_err());
        policy.schema_version = crate::host_resource_ledger::HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V3.into();
        check_policy(&policy, &job).unwrap();
        job.device = Device::Gpu;
        assert!(check_policy(&policy, &job).is_err());
        job.device = Device::Cpu;
        policy.allowed_cpu_ids.insert(0);
        assert!(check_policy(&policy, &job).is_err());
        policy.allowed_cpu_ids.remove(&0);
        policy.total_budget.cpu_millis = 5000;
        assert!(check_policy(&policy, &job).is_err());
        policy.total_budget.cpu_millis = 4000;
        policy.total_budget.memory_bytes = 9 << 30;
        assert!(check_policy(&policy, &job).is_err());
        policy.total_budget.memory_bytes = 7 << 30;
        policy.host_id.push('1');
        assert!(check_policy(&policy, &job).is_err());
        policy.host_id = "ordinary-managed-host".into();
        assert!(!job_placement(&policy, &job.cpuset, 4000).unwrap());
    }

    #[test]
    fn exact_job_component_and_controller_are_required() {
        let path = "/system.slice/slurmstepd.scope/job_109/step_batch/task_0";
        let unified = format!("0::{path}");
        assert_eq!(membership(&unified, "109").unwrap(), (path, true));
        let hybrid = format!("0::/\n3:cpu,cpuset:{path}");
        assert_eq!(membership(&hybrid, "109").unwrap(), (path, false));
        for bad in [
            "0::/",
            "0::/job_109/../step_0",
            "0::/job_109/step_0/job_23",
            "0::/job_1090/step_batch",
            "1:cpu:/job_109/step_0",
            "0::/job_109",
        ] {
            assert!(membership(bad, "109").is_err());
        }
        assert!(membership(&unified, "109/step_batch").is_err());
    }

    #[test]
    fn effective_cpu_ranges_are_not_a_contiguous_host_ordinal() {
        assert_eq!(
            parse_ids("0,8-10,15\n").unwrap(),
            BTreeSet::from([0, 8, 9, 10, 15])
        );
        for bad in ["", "4-2", "1-4294967295", "0-2,", "cpu0"] {
            assert!(parse_ids(bad).is_err());
        }
    }
}
