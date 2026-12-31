//! Private staging and atomic publication in the persistent user data volume.
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::{
    data_root::{open_anchored_dir_nofollow, AnchoredServerDir},
    error::ApiError,
    field_store::serialize_field_vector_binary_v2,
    schemas::fdm_bloch::{FdmBlochJob, FdmBlochRequest, FdmBlochResult, FdmBlochState},
};

const DIRECTORY: &str = "fdm-bloch";
const MANIFEST_LIMIT: u64 = 512 * 1024;
const MAX_CELLS: usize = 65_536;
const COMPONENTS: usize = 6;

pub(super) struct Pending {
    stage: tempfile::TempDir,
    root: PathBuf,
}

impl Pending {
    pub(super) fn new(base: &Path, request: &FdmBlochRequest) -> Result<Self, ApiError> {
        let root = open_anchored_dir_nofollow(base, &[OsStr::new(DIRECTORY)], true)?.path;
        let stage = tempfile::Builder::new().prefix(".staging-").tempdir_in(&root)?;
        let pending = Self { stage, root };
        let request = serde_json::to_vec(request).map_err(|e| ApiError::internal(e.to_string()))?;
        fs::write(pending.request_path(), request)?;
        Ok(pending)
    }

    pub(super) fn request_path(&self) -> PathBuf {
        self.stage.path().join("request.json")
    }

    pub(super) fn output(&self) -> PathBuf {
        self.stage.path().join("output")
    }

    pub(super) fn check(&self, request: &FdmBlochRequest) -> Result<(), ApiError> {
        let dir = open_anchored_dir_nofollow(self.stage.path(), &[OsStr::new("output")], false)?;
        let (result, byte_len) = manifest(&dir)?;
        if result.samples.len() != request.sample_count()?
            || result.samples[0].modes.len() != request.count as usize
        {
            return Err(ApiError::conflict("Incomplete Bloch analysis"));
        }
        let _ = open_regular(&dir, "provenance.json")?;
        for sample in result.samples {
            for mode in sample.modes {
                let name = mode_name(sample.sample_index, mode.mode_index);
                if open_regular(&dir, &name)?.metadata()?.len() != byte_len {
                    return Err(ApiError::conflict("Bloch mode length does not match the grid"));
                }
            }
        }
        Ok(())
    }

    pub(super) fn publish(self, id: &str) -> Result<(), ApiError> {
        let target = self.root.join(id);
        if target.try_exists()? {
            return Err(ApiError::conflict("Bloch result already exists"));
        }
        fs::rename(self.request_path(), self.output().join("request.json"))?;
        fs::rename(self.output(), target)?;
        Ok(())
    }
}

fn mode_name(sample: u32, mode: u32) -> String {
    format!("mode-{sample}-{mode}.bin")
}

fn open_regular(dir: &AnchoredServerDir, name: &str) -> Result<File, ApiError> {
    // All names are fixed literals or formatted from two unsigned indices.
    #[cfg(unix)]
    let file = {
        use std::os::fd::{AsRawFd, FromRawFd};
        let name = std::ffi::CString::new(name).map_err(|_| ApiError::bad_request("Invalid name"))?;
        // SAFETY: the directory and NUL-terminated name stay alive through openat.
        let fd = unsafe {
            libc::openat(
                dir.dir_fd.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(ApiError::conflict("Missing or unreadable Bloch artifact"));
        }
        // SAFETY: openat returned a new descriptor and ownership passes to File.
        unsafe { File::from_raw_fd(fd) }
    };
    #[cfg(not(unix))]
    let file = {
        let path = dir.path.join(name);
        if crate::data_root::is_symlink_or_reparse(&fs::symlink_metadata(&path)?) {
            return Err(ApiError::conflict("Bloch artifact cannot be a symbolic link"));
        }
        File::open(path)?
    };
    if !file.metadata()?.is_file() {
        return Err(ApiError::conflict("Expected a regular Bloch artifact"));
    }
    Ok(file)
}

fn manifest(dir: &AnchoredServerDir) -> Result<(FdmBlochResult, u64), ApiError> {
    let mut bytes = Vec::new();
    open_regular(dir, "manifest.json")?.take(MANIFEST_LIMIT + 1).read_to_end(&mut bytes)?;
    let invalid = || ApiError::conflict("Invalid Bloch result manifest");
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err(invalid());
    }
    let result: FdmBlochResult = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let cells = result.grid.iter().try_fold(1usize, |n, &axis| n.checked_mul(axis as usize));
    let cells = cells.filter(|&n| n > 0 && n <= MAX_CELLS).ok_or_else(invalid)?;
    let n_modes = result.samples.first().ok_or_else(invalid)?.modes.len();
    if !(1..=32).contains(&n_modes)
        || result.samples.len() > 65
        || result.samples.len() * n_modes > 256
        || result.cell_m.iter().any(|&dx| dx <= 0.0)
        || result.max_residual < 0.0
        || result.source_hash.is_empty()
    {
        return Err(invalid());
    }
    for (i, sample) in result.samples.iter().enumerate() {
        if sample.sample_index as usize != i || sample.modes.len() != n_modes {
            return Err(invalid());
        }
        for (j, mode) in sample.modes.iter().enumerate() {
            if mode.mode_index as usize != j
                || mode.quantity_id != format!("bloch-{i}-{j}")
                || mode.frequency_hz <= 0.0
                || mode.residual < 0.0
                || !(0.0..=1.00000001).contains(&mode.overlap)
            {
                return Err(invalid());
            }
        }
    }
    Ok((result, (cells * COMPONENTS * std::mem::size_of::<f64>()) as u64))
}

fn published_dir(base: &Path, id: &str) -> Result<AnchoredServerDir, ApiError> {
    super::validate_job_id(id)?;
    open_anchored_dir_nofollow(base, &[OsStr::new(DIRECTORY), OsStr::new(id)], false)
        .map_err(|_| ApiError::not_found("No published Bloch result for this job"))
}

pub(crate) fn read_result(base: &Path, id: &str) -> Result<FdmBlochJob, ApiError> {
    let (result, _) = manifest(&published_dir(base, id)?)?;
    Ok(FdmBlochJob {
        job_id: id.to_owned(),
        state: FdmBlochState::Succeeded,
        message: "CPU FP64 Bloch analysis complete".into(),
        result: Some(result),
    })
}

pub(crate) fn read_mode(
    base: &Path,
    id: &str,
    sample: u32,
    mode: u32,
) -> Result<Vec<u8>, ApiError> {
    let dir = published_dir(base, id)?;
    let (result, byte_len) = manifest(&dir)?;
    let info = result.samples.get(sample as usize)
        .and_then(|s| s.modes.get(mode as usize))
        .ok_or_else(|| ApiError::not_found("Bloch sample or mode not found"))?;
    let mut bytes = Vec::with_capacity(byte_len as usize);
    open_regular(&dir, &mode_name(sample, mode))?.take(byte_len + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != byte_len {
        return Err(ApiError::conflict("Bloch mode length does not match the grid"));
    }
    let values: Vec<_> = bytes.chunks_exact(8)
        .map(|x| f64::from_le_bytes(x.try_into().expect("8-byte chunk")))
        .collect();
    serialize_field_vector_binary_v2(&info.quantity_id, COMPONENTS, result.grid, &values)
        .map_err(ApiError::conflict)
}
