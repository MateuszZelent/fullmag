//! Unified host GPU inventory combining nvidia-smi telemetry, CUDA Driver API
//! ordinal visibility, compiled CUDA architecture compatibility, node policy,
//! and active reservations (ADR 0090).

use crate::gpu_reservations::{
    normalize_gpu_uuid, now_unix_ms, GpuReservationRecord, GpuReservationRegistry,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::process::{Command, Stdio};

const MIB: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuEligibilityStatus {
    Available,
    ReservedByCurrentOwner,
    ReservedByOther,
    BusyActiveCompute,
    IncompatibleArchitecture,
    ExcludedByPolicy,
    MaskedByEnvironment,
    InsufficientVram,
}

impl GpuEligibilityStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::ReservedByCurrentOwner => "reserved_by_current_owner",
            Self::ReservedByOther => "reserved_by_other",
            Self::BusyActiveCompute => "busy_active_compute",
            Self::IncompatibleArchitecture => "incompatible_architecture",
            Self::ExcludedByPolicy => "excluded_by_policy",
            Self::MaskedByEnvironment => "masked_by_environment",
            Self::InsufficientVram => "insufficient_vram",
        }
    }

    pub fn is_selectable(self) -> bool {
        matches!(self, Self::Available | Self::ReservedByCurrentOwner)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuInventoryDevice {
    pub uuid: String,
    pub host_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cuda_ordinal: Option<u32>,
    pub name: String,
    pub pci_bus_id: String,
    pub compute_capability: String,
    pub compute_capability_major: u32,
    pub compute_capability_minor: u32,
    pub memory_total_bytes: u64,
    pub memory_free_bytes: u64,
    pub memory_used_bytes: u64,
    pub utilization_gpu_percent: f64,
    pub utilization_memory_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature_c: Option<f64>,
    pub arch_compatible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch_compatibility_reason: Option<String>,
    pub policy_allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reservation: Option<GpuReservationRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuInventorySnapshot {
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub sample_time_unix_ms: u64,
    #[serde(default)]
    pub compiled_cuda_architectures: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cuda_visible_devices_mask: Option<String>,
    #[serde(default)]
    pub devices: Vec<GpuInventoryDevice>,
    #[serde(default)]
    pub active_reservations: Vec<GpuReservationRecord>,
}

#[derive(Debug, Clone, Default)]
pub struct GpuInventoryOptions {
    /// Additional active reservations (e.g. from HostResourceLedger compute workers).
    pub external_reservations: Vec<GpuReservationRecord>,
    /// Optional operator allowlist of physical GPU UUIDs (from NodePolicy).
    pub allowed_policy_uuids: Option<BTreeSet<String>>,
    /// Optional explicit compiled CUDA targets override (defaults to env detection).
    pub compiled_cuda_architectures: Option<Vec<String>>,
}

/// Discover all physical host GPUs via nvidia-smi and join with CUDA Driver API
/// visibility, compiled architecture compatibility, policy, and reservations.
pub fn discover_host_gpus(
    registry: &GpuReservationRegistry,
    options: &GpuInventoryOptions,
) -> GpuInventorySnapshot {
    let _ = registry.reconcile_pending_releases();
    discover_host_gpus_with_reservations(registry.list_active().unwrap_or_default(), options)
}

/// Join an already verified reservation snapshot to the hardware inventory.
/// Callers handling registry errors must not probe again and default to no leases.
pub fn discover_host_gpus_with_reservations(
    mut active_reservations: Vec<GpuReservationRecord>,
    options: &GpuInventoryOptions,
) -> GpuInventorySnapshot {
    let sample_time_unix_ms = now_unix_ms();
    let compiled_cuda_architectures = options
        .compiled_cuda_architectures
        .clone()
        .unwrap_or_else(detect_compiled_cuda_architectures);
    let cuda_visible_devices_mask = std::env::var("CUDA_VISIBLE_DEVICES")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let mut reservation_by_uuid: BTreeMap<String, GpuReservationRecord> = BTreeMap::new();
    // External reservations (active compute allocations from HostResourceLedger)
    // take precedence for visibility if both exist on the same GPU.
    for record in &active_reservations {
        reservation_by_uuid
            .entry(record.gpu_uuid.clone())
            .or_insert_with(|| record.clone());
    }
    for ext in &options.external_reservations {
        if let Some(norm) = normalize_gpu_uuid(&ext.gpu_uuid) {
            let mut normalized = ext.clone();
            normalized.gpu_uuid = norm.clone();
            reservation_by_uuid.insert(norm, normalized.clone());
            if !active_reservations
                .iter()
                .any(|r| r.reservation_id == normalized.reservation_id)
            {
                active_reservations.push(normalized);
            }
        }
    }

    let cuda_visible_uuids = discover_cuda_visible_uuids().ok();
    let cuda_ordinal_by_uuid: BTreeMap<String, u32> = cuda_visible_uuids
        .as_ref()
        .map(|uuids| {
            uuids
                .iter()
                .enumerate()
                .map(|(idx, uuid)| (uuid.clone(), idx as u32))
                .collect()
        })
        .unwrap_or_default();

    match query_nvidia_smi() {
        Ok(raw_devices) => {
            let mut devices = Vec::with_capacity(raw_devices.len());
            for raw in raw_devices {
                let cuda_ordinal = if cuda_visible_uuids.is_some() {
                    cuda_ordinal_by_uuid.get(&raw.uuid).copied()
                } else {
                    // Driver API unavailable (e.g. host without libcuda loaded): fall back to
                    // host_index only when CUDA_VISIBLE_DEVICES is unset.
                    if cuda_visible_devices_mask.is_none() {
                        Some(raw.host_index)
                    } else {
                        None
                    }
                };
                let (arch_compatible, arch_compatibility_reason) = check_arch_compatibility(
                    raw.compute_capability_major,
                    raw.compute_capability_minor,
                    &compiled_cuda_architectures,
                );
                let policy_allowed = options
                    .allowed_policy_uuids
                    .as_ref()
                    .map_or(true, |allowed| allowed.contains(&raw.uuid));
                let reservation = reservation_by_uuid.get(&raw.uuid).cloned();
                devices.push(GpuInventoryDevice {
                    uuid: raw.uuid,
                    host_index: raw.host_index,
                    cuda_ordinal,
                    name: raw.name,
                    pci_bus_id: raw.pci_bus_id,
                    compute_capability: raw.compute_capability,
                    compute_capability_major: raw.compute_capability_major,
                    compute_capability_minor: raw.compute_capability_minor,
                    memory_total_bytes: raw.memory_total_bytes,
                    memory_free_bytes: raw.memory_free_bytes,
                    memory_used_bytes: raw.memory_used_bytes,
                    utilization_gpu_percent: raw.utilization_gpu_percent,
                    utilization_memory_percent: raw.utilization_memory_percent,
                    temperature_c: raw.temperature_c,
                    arch_compatible,
                    arch_compatibility_reason,
                    policy_allowed,
                    reservation,
                });
            }
            let status = if devices.is_empty() {
                "unavailable".to_string()
            } else {
                "available".to_string()
            };
            let reason = if devices.is_empty() {
                Some("No NVIDIA GPUs detected by nvidia-smi.".to_string())
            } else {
                None
            };
            GpuInventorySnapshot {
                status,
                reason,
                sample_time_unix_ms,
                compiled_cuda_architectures,
                cuda_visible_devices_mask,
                devices,
                active_reservations,
            }
        }
        Err(err) => GpuInventorySnapshot {
            status: "unavailable".to_string(),
            reason: Some(err),
            sample_time_unix_ms,
            compiled_cuda_architectures,
            cuda_visible_devices_mask,
            devices: Vec::new(),
            active_reservations,
        },
    }
}

/// A desktop release has fixed CUDA targets, independent of the user's environment.
pub fn detect_compiled_cuda_architectures() -> Vec<String> {
    if let Some(targets) = option_env!("FULLMAG_DESKTOP_CUDA_TARGETS") {
        return parse_compiled_arch_list(targets);
    }
    for key in [
        "FULLMAG_DEV_CUDA_ARCHITECTURES",
        "FULLMAG_CUDA_ARCHITECTURES",
        "FULLMAG_FDM_CUDA_ARCHITECTURES",
    ] {
        if let Ok(raw) = std::env::var(key) {
            let parsed = parse_compiled_arch_list(&raw);
            if !parsed.is_empty() {
                return parsed;
            }
        }
    }
    Vec::new()
}

pub fn parse_compiled_arch_list(raw: &str) -> Vec<String> {
    let mut targets = Vec::new();
    for token in raw.split(|c: char| c == ';' || c == ',' || c.is_whitespace()) {
        let trimmed = token.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
            continue;
        }
        if !targets.iter().any(|existing| existing == trimmed) {
            targets.push(trimmed.to_string());
        }
    }
    targets
}

/// Evaluate whether a GPU with compute capability `(major, minor)` can execute
/// kernels compiled for `compiled_targets`.
///
/// - Real SASS targets (`86-real`, `sm_86`, `86`) require an exact SM match.
/// - Virtual PTX targets (`80-virtual`, `compute_80`) are forward-compatible
///   (`device_sm >= target_sm`), never backward-compatible.
/// - An empty target list means no explicit build-arch filter is advertised, so
///   devices are treated as compatible here (actual runtime checks still apply).
pub fn check_arch_compatibility(
    major: u32,
    minor: u32,
    compiled_targets: &[String],
) -> (bool, Option<String>) {
    if compiled_targets.is_empty() {
        return (true, None);
    }
    let device_sm = major * 10 + minor;
    for raw in compiled_targets {
        let lower = raw.trim().to_ascii_lowercase();
        if let Some(num) = lower
            .strip_suffix("-virtual")
            .or_else(|| lower.strip_prefix("compute_"))
        {
            if let Ok(target_sm) = num.parse::<u32>() {
                if device_sm >= target_sm {
                    return (true, None);
                }
            }
        } else if let Some(num) = lower
            .strip_suffix("-real")
            .or_else(|| lower.strip_prefix("sm_"))
            .or(Some(lower.as_str()))
        {
            if let Ok(target_sm) = num.parse::<u32>() {
                if device_sm == target_sm {
                    return (true, None);
                }
            }
        }
    }
    (
        false,
        Some(format!(
            "Device sm_{major}{minor} is incompatible with compiled CUDA target(s): {}",
            compiled_targets.join(", ")
        )),
    )
}

#[derive(Debug, Clone)]
struct RawNvidiaSmiDevice {
    host_index: u32,
    uuid: String,
    name: String,
    pci_bus_id: String,
    memory_total_bytes: u64,
    memory_free_bytes: u64,
    memory_used_bytes: u64,
    utilization_gpu_percent: f64,
    utilization_memory_percent: f64,
    temperature_c: Option<f64>,
    compute_capability: String,
    compute_capability_major: u32,
    compute_capability_minor: u32,
}

fn query_nvidia_smi() -> Result<Vec<RawNvidiaSmiDevice>, String> {
    let mut command = Command::new("nvidia-smi");
    command.env_remove("FULLMAG_LOCAL_COMPUTE_OPERATOR_TOKEN");
    let output = command
        .args([
            "--query-gpu=index,uuid,name,pci.bus_id,memory.total,memory.free,memory.used,utilization.gpu,utilization.memory,temperature.gpu,compute_cap",
            "--format=csv,noheader,nounits",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("failed to launch nvidia-smi: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("nvidia-smi exited with status {}", output.status)
        } else {
            format!("nvidia-smi failed: {stderr}")
        });
    }

    let stdout = String::from_utf8(output.stdout)
        .map_err(|e| format!("nvidia-smi produced invalid UTF-8: {e}"))?;
    parse_nvidia_smi_csv(&stdout)
}

fn parse_nvidia_smi_csv(stdout: &str) -> Result<Vec<RawNvidiaSmiDevice>, String> {
    let mut devices = Vec::new();
    for line in stdout.lines().filter(|line| !line.trim().is_empty()) {
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if parts.len() != 11 {
            return Err(format!("unexpected nvidia-smi CSV row ({} cols): '{line}'", parts.len()));
        }
        let host_index: u32 = parts[0]
            .parse()
            .map_err(|e| format!("invalid GPU index '{}': {e}", parts[0]))?;
        let uuid = normalize_gpu_uuid(parts[1])
            .ok_or_else(|| format!("invalid GPU UUID '{}'", parts[1]))?;
        let name = parts[2].to_string();
        let pci_bus_id = parts[3].to_string();
        let mem_total_mib: f64 = parts[4].parse::<f64>().unwrap_or(0.0).max(0.0);
        let mem_free_mib: f64 = parts[5].parse::<f64>().unwrap_or(0.0).max(0.0);
        let mem_used_mib: f64 = parts[6].parse::<f64>().unwrap_or(0.0).max(0.0);
        let utilization_gpu_percent: f64 = parts[7]
            .parse::<f64>()
            .unwrap_or(0.0)
            .clamp(0.0, 100.0);
        let utilization_memory_percent: f64 = parts[8]
            .parse::<f64>()
            .unwrap_or(0.0)
            .clamp(0.0, 100.0);
        let temperature_c: Option<f64> = parts[9].parse().ok();
        let compute_capability = parts[10].to_string();
        let (cc_major, cc_minor) = parse_compute_cap(&compute_capability)?;
        devices.push(RawNvidiaSmiDevice {
            host_index,
            uuid,
            name,
            pci_bus_id,
            memory_total_bytes: (mem_total_mib * MIB as f64).round() as u64,
            memory_free_bytes: (mem_free_mib * MIB as f64).round() as u64,
            memory_used_bytes: (mem_used_mib * MIB as f64).round() as u64,
            utilization_gpu_percent,
            utilization_memory_percent,
            temperature_c,
            compute_capability,
            compute_capability_major: cc_major,
            compute_capability_minor: cc_minor,
        });
    }
    Ok(devices)
}

fn parse_compute_cap(raw: &str) -> Result<(u32, u32), String> {
    let mut split = raw.trim().split('.');
    let major: u32 = split
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("invalid compute capability '{raw}'"))?;
    let minor: u32 = split
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("invalid compute capability '{raw}'"))?;
    Ok((major, minor))
}

/// Query CUDA-visible device UUIDs in ordinal order without creating a CUDA context.
pub fn discover_cuda_visible_uuids() -> Result<Vec<String>, String> {
    #[cfg(unix)]
    {
        use std::ffi::{c_void, CStr, CString};

        type CuInit = unsafe extern "system" fn(u32) -> i32;
        type CuDeviceGetCount = unsafe extern "system" fn(*mut i32) -> i32;
        type CuDeviceGet = unsafe extern "system" fn(*mut i32, i32) -> i32;
        type CuDeviceGetUuidV2 = unsafe extern "system" fn(*mut [u8; 16], i32) -> i32;

        let lib_name = CString::new("libcuda.so.1").unwrap();
        let handle = unsafe { libc::dlopen(lib_name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            return Err("libcuda.so.1 unavailable".into());
        }
        struct LibGuard(*mut c_void);
        impl Drop for LibGuard {
            fn drop(&mut self) {
                unsafe {
                    libc::dlclose(self.0);
                }
            }
        }
        let _guard = LibGuard(handle);

        let load_sym = |name: &str| -> Result<*mut c_void, String> {
            let cname = CString::new(name).unwrap();
            unsafe {
                let _ = libc::dlerror();
                let ptr = libc::dlsym(handle, cname.as_ptr());
                let err = libc::dlerror();
                if !err.is_null() || ptr.is_null() {
                    let detail = if err.is_null() {
                        "null symbol".to_string()
                    } else {
                        CStr::from_ptr(err).to_string_lossy().into_owned()
                    };
                    return Err(format!("missing CUDA driver symbol {name}: {detail}"));
                }
                Ok(ptr)
            }
        };

        let cu_init: CuInit = unsafe { std::mem::transmute(load_sym("cuInit")?) };
        let cu_count: CuDeviceGetCount =
            unsafe { std::mem::transmute(load_sym("cuDeviceGetCount")?) };
        let cu_get: CuDeviceGet = unsafe { std::mem::transmute(load_sym("cuDeviceGet")?) };
        let cu_uuid: CuDeviceGetUuidV2 =
            unsafe { std::mem::transmute(load_sym("cuDeviceGetUuid_v2")?) };

        if unsafe { cu_init(0) } != 0 {
            return Err("cuInit failed".into());
        }
        let mut count: i32 = 0;
        if unsafe { cu_count(&mut count) } != 0 || count < 0 || count > 256 {
            return Err("cuDeviceGetCount failed".into());
        }
        let mut uuids = Vec::with_capacity(count as usize);
        for ordinal in 0..count {
            let mut dev: i32 = -1;
            if unsafe { cu_get(&mut dev, ordinal) } != 0 {
                return Err(format!("cuDeviceGet({ordinal}) failed"));
            }
            let mut bytes = [0u8; 16];
            if unsafe { cu_uuid(&mut bytes, dev) } != 0 {
                return Err(format!("cuDeviceGetUuid_v2({ordinal}) failed"));
            }
            uuids.push(format!("GPU-{}", uuid::Uuid::from_bytes(bytes).hyphenated()));
        }
        Ok(uuids)
    }
    #[cfg(not(unix))]
    {
        Err("CUDA Driver API discovery requires unix libcuda.so.1".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arch_compatibility_distinguishes_real_and_virtual_targets() {
        let targets_86 = vec!["86-real".to_string()];
        assert!(check_arch_compatibility(8, 6, &targets_86).0);
        let (compat_75, reason) = check_arch_compatibility(7, 5, &targets_86);
        assert!(!compat_75);
        assert!(reason.unwrap().contains("sm_75"));

        let multi = vec!["75-real".to_string(), "86-real".to_string()];
        assert!(check_arch_compatibility(7, 5, &multi).0);
        assert!(check_arch_compatibility(8, 6, &multi).0);
        assert!(!check_arch_compatibility(8, 9, &multi).0);

        let ptx = vec!["80-virtual".to_string()];
        assert!(!check_arch_compatibility(7, 5, &ptx).0);
        assert!(check_arch_compatibility(8, 6, &ptx).0);
        assert!(check_arch_compatibility(9, 0, &ptx).0);
    }

    #[test]
    fn parses_three_gpu_heterogeneous_nvidia_smi_csv() {
        let csv = "\
0, GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f, NVIDIA GeForce RTX 3080, 00000000:09:00.0, 10240, 9574, 480, 0, 1, 34, 8.6
1, GPU-29800bbf-865d-2464-c143-8caef386f74a, NVIDIA GeForce RTX 2080 Ti, 00000000:41:00.0, 11264, 11027, 0, 0, 0, 31, 7.5
2, GPU-51cf02ae-8254-00fd-d535-c0b492a42a1f, NVIDIA GeForce RTX 2080 Ti, 00000000:42:00.0, 11264, 9029, 1999, 12, 8, 42, 7.5
";
        let devices = parse_nvidia_smi_csv(csv).unwrap();
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].compute_capability_major, 8);
        assert_eq!(devices[0].compute_capability_minor, 6);
        assert_eq!(devices[1].name, "NVIDIA GeForce RTX 2080 Ti");
        assert_eq!(devices[2].utilization_gpu_percent, 12.0);
        assert_eq!(devices[2].temperature_c, Some(42.0));
    }

    #[test]
    fn discover_host_gpus_reconciles_durable_pending_owner_releases() {
        use crate::gpu_reservations::{GpuReservationOwnerKind, GpuReservationRequest};

        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("gpu-reservations.v1.json");
        let registry = GpuReservationRegistry::open(&ledger_path);
        let gpu_a = "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f";
        registry
            .reserve(GpuReservationRequest {
                gpu_uuid: gpu_a.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-retired-inventory".into(),
                owner_label: "Retired".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        assert_eq!(
            registry
                .mark_owner_release_pending(
                    GpuReservationOwnerKind::Session,
                    "session-retired-inventory",
                    None,
                )
                .unwrap(),
            true
        );

        // Reopen from disk (simulating a separate scheduler / CLI / restarted API process).
        let reopened = GpuReservationRegistry::open(&ledger_path);
        assert_eq!(reopened.list_active().unwrap().len(), 1);

        let snapshot = discover_host_gpus(&reopened, &GpuInventoryOptions::default());
        assert!(
            snapshot.active_reservations.is_empty(),
            "discover_host_gpus must reconcile durable pending releases before reporting active reservations"
        );
        assert!(reopened.list_active().unwrap().is_empty());
        assert!(!reopened.has_pending_owner_release(
            GpuReservationOwnerKind::Session,
            "session-retired-inventory"
        ));
    }
}
