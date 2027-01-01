//! Durable, verified retrieval of a completed shared-runner execution.
//!
//! Each block is stored and synced before it is considered resumable. Files are
//! assembled in a private staging tree, and the complete result directory is
//! published with a no-clobber rename only after provenance and solver outputs
//! have been checked. MicroLab is acknowledged only after that publication.

#[cfg(not(unix))]
pub(super) struct Delivery<'a> {
    pub(super) runner_id: &'a str,
    pub(super) execution_id: &'a str,
    pub(super) delivery_id: &'a str,
    pub(super) client_instance_id: &'a str,
    pub(super) manifest_sha256: &'a str,
    pub(super) input_sha256: &'a str,
    pub(super) ack_request_id: &'a str,
    pub(super) snapshot: &'a serde_json::Value,
    pub(super) stage_directory: &'a std::path::Path,
}

#[cfg(not(unix))]
pub(super) const fn supported_platform() -> bool {
    false
}

#[cfg(not(unix))]
pub(super) async fn receive(
    _client: &super::Client<'_>,
    _request: Delivery<'_>,
) -> Result<(Vec<super::super::PoolOutputFile>, serde_json::Value), String> {
    Err(
        "Shared-runner execution is unavailable on this platform. Use a Linux Fullmag client."
            .into(),
    )
}

#[cfg(unix)]
mod implementation {
    use super::super::super::super::result_access;
    use super::super::super::PoolOutputFile;
    use super::super::Client;
    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};
    use std::{
        collections::{BTreeMap, BTreeSet},
        ffi::{CStr, CString, OsStr},
        fs::File,
        io::{Read, Write},
        os::fd::{AsRawFd, FromRawFd},
        os::unix::fs::MetadataExt,
        path::{Path, PathBuf},
    };
    use uuid::Uuid;

    const BLOCK_BYTES: usize = 4 * 1024 * 1024;
    const MAX_MANIFEST_BYTES: usize = 8 * 1024 * 1024;
    const MAX_ENTRIES: usize = 16_384;
    const MAX_PARTS: usize = 65_536;
    const MAX_MAGNETIZATION_BYTES: u64 = 128 * 1024 * 1024;
    const MAX_RECEIPT_PAGES: usize = 1024;

    pub(in super::super) struct Delivery<'a> {
        pub(in super::super) runner_id: &'a str,
        pub(in super::super) execution_id: &'a str,
        pub(in super::super) delivery_id: &'a str,
        pub(in super::super) client_instance_id: &'a str,
        pub(in super::super) manifest_sha256: &'a str,
        pub(in super::super) input_sha256: &'a str,
        pub(in super::super) ack_request_id: &'a str,
        pub(in super::super) snapshot: &'a Value,
        pub(in super::super) stage_directory: &'a Path,
    }

    #[derive(Clone, Debug)]
    struct OutputFile {
        path: String,
        size: u64,
        sha256: String,
        parts: Vec<String>,
    }

    #[derive(Clone, Debug)]
    struct CheckedManifest {
        files: Vec<OutputFile>,
        directories: Vec<String>,
        provenance: Value,
    }

    fn io_error(error: std::io::Error) -> String {
        format!("Runner delivery filesystem operation failed: {error}")
    }

    fn valid_sha(value: &str) -> bool {
        value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    fn sha256(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn validate_uuid(value: &str) -> Result<(), String> {
        let parsed =
            Uuid::parse_str(value).map_err(|_| "Invalid runner delivery identity.".to_string())?;
        if parsed.to_string() != value {
            return Err("Runner delivery identities must use canonical UUID form.".into());
        }
        Ok(())
    }

    fn py_string(value: &str, out: &mut String) {
        use std::fmt::Write as _;
        out.push('"');
        for ch in value.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\u{08}' => out.push_str("\\b"),
                '\t' => out.push_str("\\t"),
                '\n' => out.push_str("\\n"),
                '\u{0c}' => out.push_str("\\f"),
                '\r' => out.push_str("\\r"),
                c if c <= '\u{1f}' => {
                    let _ = write!(out, "\\u{:04x}", c as u32);
                }
                c if c.is_ascii() => out.push(c),
                c if (c as u32) <= 0xffff => {
                    let _ = write!(out, "\\u{:04x}", c as u32);
                }
                c => {
                    let n = c as u32 - 0x10000;
                    let high = 0xd800 + (n >> 10);
                    let low = 0xdc00 + (n & 0x3ff);
                    let _ = write!(out, "\\u{high:04x}\\u{low:04x}");
                }
            }
        }
        out.push('"');
    }

    fn py_float(value: f64) -> Result<String, String> {
        if !value.is_finite() {
            return Err("Non-finite number in runner manifest.".into());
        }
        if value == 0.0 {
            return Ok(if value.is_sign_negative() {
                "-0.0"
            } else {
                "0.0"
            }
            .into());
        }
        let negative = value.is_sign_negative();
        let raw = value.abs().to_string();
        let (mantissa, explicit_exp) = raw
            .split_once(['e', 'E'])
            .map_or((raw.as_str(), 0_i32), |(m, e)| {
                (m, e.parse::<i32>().unwrap_or(0))
            });
        let decimal_at = mantissa.find('.').unwrap_or(mantissa.len()) as i32;
        let mut digits: String = mantissa.chars().filter(|c| *c != '.').collect();
        let leading = digits.bytes().take_while(|b| *b == b'0').count();
        digits.drain(..leading);
        let exponent = decimal_at + explicit_exp - leading as i32 - 1;
        while digits.len() > 1 && digits.ends_with('0') {
            digits.pop();
        }
        let mut out = String::new();
        if negative {
            out.push('-');
        }
        if exponent < -4 || exponent >= 16 {
            out.push(digits.as_bytes()[0] as char);
            if digits.len() > 1 {
                out.push('.');
                out.push_str(&digits[1..]);
            }
            use std::fmt::Write as _;
            let _ = write!(out, "e{exponent:+03}");
        } else {
            let point = exponent + 1;
            if point <= 0 {
                out.push_str("0.");
                out.push_str(&"0".repeat((-point) as usize));
                out.push_str(&digits);
            } else if point as usize >= digits.len() {
                out.push_str(&digits);
                out.push_str(&"0".repeat(point as usize - digits.len()));
                out.push_str(".0");
            } else {
                let p = point as usize;
                out.push_str(&digits[..p]);
                out.push('.');
                out.push_str(&digits[p..]);
            }
        }
        Ok(out)
    }

    /// Match Python's `json.dumps(sort_keys=True, separators=(',', ':'))` wire hash.
    fn python_canonical_json(value: &Value) -> Result<Vec<u8>, String> {
        fn write(value: &Value, out: &mut String) -> Result<(), String> {
            match value {
                Value::Null => out.push_str("null"),
                Value::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
                Value::Number(n) => {
                    if let Some(i) = n.as_i64() {
                        out.push_str(&i.to_string());
                    } else if let Some(u) = n.as_u64() {
                        out.push_str(&u.to_string());
                    } else {
                        out.push_str(&py_float(n.as_f64().ok_or("Invalid manifest number.")?)?);
                    }
                }
                Value::String(s) => py_string(s, out),
                Value::Array(items) => {
                    out.push('[');
                    for (i, item) in items.iter().enumerate() {
                        if i != 0 {
                            out.push(',');
                        }
                        write(item, out)?;
                    }
                    out.push(']');
                }
                Value::Object(map) => {
                    out.push('{');
                    let sorted: BTreeMap<_, _> = map.iter().collect();
                    for (i, (key, item)) in sorted.into_iter().enumerate() {
                        if i != 0 {
                            out.push(',');
                        }
                        py_string(key, out);
                        out.push(':');
                        write(item, out)?;
                    }
                    out.push('}');
                }
            }
            Ok(())
        }
        let mut out = String::new();
        write(value, &mut out)?;
        Ok(out.into_bytes())
    }

    fn path_parts(value: &str) -> Result<Vec<&str>, String> {
        if value.is_empty() || value.len() > 4096 {
            return Err("Invalid path in runner manifest.".into());
        }
        let parts: Vec<_> = value.split('/').collect();
        if parts.len() > 64
            || parts.iter().any(|part| {
                part.is_empty()
                    || *part == "."
                    || *part == ".."
                    || part.len() > 255
                    || part.contains('\\')
                    || part.chars().any(char::is_control)
            })
        {
            return Err("Unsafe relative path in runner manifest.".into());
        }
        Ok(parts)
    }

    fn allowed_file(path: &str) -> Result<(), String> {
        let parts = path_parts(path)?;
        if matches!(path, "input.json" | "stage.py" | "previous.json") {
            return Ok(());
        }
        if parts.first() == Some(&"results.zarr") && parts.len() > 1 {
            return Ok(());
        }
        Err("Runner manifest contains output outside its result namespace.".into())
    }

    fn allowed_directory(path: &str) -> Result<(), String> {
        let parts = path_parts(path)?;
        if parts.first() == Some(&"results.zarr") {
            return Ok(());
        }
        Err("Runner manifest contains a directory outside results.zarr.".into())
    }

    fn check_manifest(value: &Value, request: &Delivery<'_>) -> Result<CheckedManifest, String> {
        let encoded = python_canonical_json(value)?;
        if encoded.len() > MAX_MANIFEST_BYTES || sha256(&encoded) != request.manifest_sha256 {
            return Err("MicroLab manifest digest does not match the execution receipt.".into());
        }
        if value["schema"] != "fullmag.runner_output.v1"
            || value["execution_id"] != request.execution_id
            || value["run_id"] != request.snapshot["run_id"]
            || value["input_sha256"] != request.input_sha256
            || value["requested"] != request.snapshot["execution"]
            || value["resolved"]["device"] != request.snapshot["resolved_device"]
            || value["resolved"]["backend"] != request.snapshot["execution"]["method"]
            || value["resolved"]["precision"] != request.snapshot["execution"]["precision"]
            || value["resolved"]["mode"] != "strict"
            || !value["resolved"]["fallback"].is_null()
            || value["solver_run_id"].as_str().is_none_or(str::is_empty)
            || !value["script_sha256"].as_str().is_some_and(valid_sha)
        {
            return Err(
                "MicroLab manifest does not match requested execution, input or solver lane."
                    .into(),
            );
        }
        let entries = value["files"]
            .as_array()
            .ok_or("Runner manifest has no file list.")?;
        let dirs = value["directories"]
            .as_array()
            .ok_or("Runner manifest has no directory list.")?;
        if entries.len() + dirs.len() > MAX_ENTRIES {
            return Err("Runner manifest has too many entries.".into());
        }
        let meshes = request.snapshot["meshes"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut files = Vec::with_capacity(entries.len());
        let mut names = BTreeSet::new();
        let mut part_count = 0_usize;
        let mut byte_count = 0_u64;
        for entry in entries {
            let path = entry["path"]
                .as_str()
                .ok_or("Invalid runner file path.")?
                .to_owned();
            if !meshes.iter().any(|mesh| mesh["name"] == path) {
                allowed_file(&path)?;
            } else if path_parts(&path)?.len() != 1 {
                return Err("Invalid mesh input filename.".into());
            }
            let size = entry["size"].as_u64().ok_or("Invalid runner file size.")?;
            let hash = entry["sha256"]
                .as_str()
                .filter(|s| valid_sha(s))
                .ok_or("Invalid runner file digest.")?
                .to_owned();
            let part_hashes = entry["parts"]
                .as_array()
                .ok_or("Invalid runner file blocks.")?;
            let expected = size.div_ceil(BLOCK_BYTES as u64) as usize;
            if part_hashes.len() != expected || !names.insert(path.clone()) {
                return Err("Inconsistent or duplicate runner file entry.".into());
            }
            let parts = part_hashes
                .iter()
                .map(|p| {
                    p.as_str()
                        .filter(|s| valid_sha(s))
                        .map(str::to_owned)
                        .ok_or_else(|| "Invalid runner block digest.".to_string())
                })
                .collect::<Result<Vec<_>, _>>()?;
            part_count = part_count.saturating_add(parts.len());
            byte_count = byte_count
                .checked_add(size)
                .ok_or("Runner output size overflow.")?;
            files.push(OutputFile {
                path,
                size,
                sha256: hash,
                parts,
            });
        }
        let requested_budget = request.snapshot["budget_bytes"].as_u64().unwrap_or(0);
        let predecessor_budget = request.snapshot["predecessor"]["size"]
            .as_u64()
            .unwrap_or(0);
        let mesh_budget = meshes
            .iter()
            .try_fold(0_u64, |sum, mesh| sum.checked_add(mesh["size"].as_u64()?))
            .ok_or("Invalid mesh budget.")?;
        let total_budget = requested_budget
            .checked_add(mesh_budget)
            .and_then(|n| n.checked_add(predecessor_budget))
            .and_then(|n| n.checked_add(3 * 1024 * 1024))
            .unwrap_or(0);
        if part_count > MAX_PARTS || byte_count > total_budget {
            return Err("Runner output exceeds its reserved transfer budget.".into());
        }
        let mut directories = Vec::with_capacity(dirs.len());
        for entry in dirs {
            let path = entry
                .as_str()
                .ok_or("Invalid runner directory path.")?
                .to_owned();
            allowed_directory(&path)?;
            if !names.insert(path.clone()) {
                return Err("Ambiguous runner output directory.".into());
            }
            directories.push(path);
        }
        directories.sort();
        let directory_names: BTreeSet<_> = directories.iter().map(String::as_str).collect();
        for path in names
            .iter()
            .filter(|path| path.starts_with("results.zarr/"))
        {
            let parts = path_parts(path)?;
            for depth in 1..parts.len() {
                let parent = parts[..depth].join("/");
                if parent == "results.zarr" || parent.starts_with("results.zarr/") {
                    if !directory_names.contains(parent.as_str()) {
                        return Err("Runner manifest omits a required result directory.".into());
                    }
                }
            }
        }
        let index: BTreeMap<_, _> = files.iter().map(|f| (f.path.as_str(), f)).collect();
        for mesh in meshes {
            let item = index
                .get(mesh["name"].as_str().ok_or("Invalid mesh name.")?)
                .ok_or("Missing mesh input in runner result.")?;
            if mesh["sha256"] != item.sha256 || mesh["size"] != item.size {
                return Err("Mesh input changed during execution.".into());
            }
        }
        if !["results.zarr/fullmag-run.json", "stage.py", "input.json"]
            .iter()
            .all(|p| index.contains_key(p))
            || index["input.json"].sha256 != request.input_sha256
            || index["stage.py"].sha256 != value["script_sha256"].as_str().unwrap_or("")
            || index["stage.py"].size == 0
            || index["results.zarr/fullmag-run.json"].size == 0
        {
            return Err("Runner manifest is missing bound solver provenance.".into());
        }
        if request.snapshot["require_final"] == true {
            let final_state = index
                .get("results.zarr/artifacts/m_final.json")
                .ok_or("Runner result has no final magnetization.")?;
            if final_state.size == 0 || final_state.size > MAX_MAGNETIZATION_BYTES {
                return Err("Final magnetization has an invalid size.".into());
            }
        }
        if let Some(predecessor) = request.snapshot["predecessor"].as_object() {
            let initial = index
                .get("results.zarr/artifacts/m_initial.json")
                .ok_or("Runner result has no initial magnetization for continuation.")?;
            let previous = index
                .get("previous.json")
                .ok_or("Runner result is missing its predecessor copy.")?;
            if initial.size == 0
                || initial.size > MAX_MAGNETIZATION_BYTES
                || previous.sha256
                    != predecessor
                        .get("sha256")
                        .and_then(Value::as_str)
                        .unwrap_or("")
            {
                return Err("Runner predecessor identity or size is invalid.".into());
            }
        }
        let provenance = json!({
            "execution_id":request.execution_id,
            "delivery_id":request.delivery_id,
            "run_id":value["run_id"],
            "solver_run_id":value["solver_run_id"],
            "input_sha256":value["input_sha256"],
            "script_sha256":value["script_sha256"],
            "requested":value["requested"],
            "resolved":value["resolved"],
            "manifest_sha256":request.manifest_sha256,
        });
        Ok(CheckedManifest {
            files,
            directories,
            provenance,
        })
    }

    fn c_name(name: &str) -> Result<CString, String> {
        if name.is_empty()
            || name.contains('/')
            || name.contains('\\')
            || name == "."
            || name == ".."
            || name.chars().any(char::is_control)
        {
            return Err("Unsafe filesystem component in runner delivery.".into());
        }
        CString::new(name).map_err(|_| "Invalid filesystem component in runner delivery.".into())
    }

    fn anchored(
        root: &Path,
        relative: &str,
        create: bool,
    ) -> Result<crate::data_root::AnchoredServerDir, String> {
        let parts = if relative.is_empty() {
            Vec::new()
        } else {
            path_parts(relative)?
        };
        let names = parts.iter().map(|p| OsStr::new(p)).collect::<Vec<_>>();
        crate::data_root::open_anchored_dir_nofollow(root, &names, create).map_err(|e| e.message)
    }

    fn open_at(
        dir: &crate::data_root::AnchoredServerDir,
        name: &str,
        flags: i32,
        mode: u32,
    ) -> Result<File, String> {
        let cname = c_name(name)?;
        let fd = unsafe {
            libc::openat(
                dir.dir_fd.as_raw_fd(),
                cname.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                mode as libc::mode_t,
            )
        };
        if fd < 0 {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let meta = file.metadata().map_err(io_error)?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err("Runner result entry is not a private regular file.".into());
        }
        Ok(file)
    }

    fn open_beneath(root: &Path, relative: &str) -> Result<File, String> {
        let parts = path_parts(relative)?;
        let parent = parts[..parts.len() - 1].join("/");
        let dir = anchored(root, &parent, false)?;
        open_at(
            &dir,
            parts[parts.len() - 1],
            libc::O_RDONLY | libc::O_NONBLOCK,
            0,
        )
    }

    fn hash_beneath(root: &Path, relative: &str) -> Result<(u64, String), String> {
        let mut file = open_beneath(root, relative)?;
        let before = file.metadata().map_err(io_error)?;
        if !before.is_file() || before.nlink() != 1 {
            return Err("Unexpected link or non-file in runner output.".into());
        }
        let mut hash = Sha256::new();
        let mut size = 0_u64;
        let mut buffer = vec![0_u8; 1024 * 1024];
        loop {
            let count = file.read(&mut buffer).map_err(io_error)?;
            if count == 0 {
                break;
            }
            size = size
                .checked_add(count as u64)
                .ok_or("Runner file size overflow.")?;
            hash.update(&buffer[..count]);
        }
        let after = file.metadata().map_err(io_error)?;
        if size != before.len()
            || before.ino() != after.ino()
            || before.mtime() != after.mtime()
            || before.mtime_nsec() != after.mtime_nsec()
        {
            return Err("Runner file changed while hashing.".into());
        }
        Ok((size, format!("{:x}", hash.finalize())))
    }

    pub(in super::super::super) fn read_beneath(
        root: &Path,
        relative: &str,
        limit: u64,
    ) -> Result<Vec<u8>, String> {
        let file = open_beneath(root, relative)?;
        let size = file.metadata().map_err(io_error)?.len();
        if size > limit {
            return Err("Runner delivery file exceeds its limit.".into());
        }
        let mut bytes = Vec::with_capacity(size as usize);
        file.take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        if bytes.len() as u64 != size {
            return Err("Runner delivery file changed while being read.".into());
        }
        Ok(bytes)
    }

    fn dir_entry_kind(
        dir: &crate::data_root::AnchoredServerDir,
        name: &str,
    ) -> Result<Option<u32>, String> {
        let cname = c_name(name)?;
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::fstatat(
                dir.dir_fd.as_raw_fd(),
                cname.as_ptr(),
                &mut stat,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc == 0 {
            return Ok(Some(stat.st_mode as u32 & libc::S_IFMT as u32));
        }
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(io_error(error))
        }
    }

    #[cfg(target_os = "linux")]
    fn directory_names(dir: &crate::data_root::AnchoredServerDir) -> Result<Vec<String>, String> {
        let fd = unsafe { libc::fcntl(dir.dir_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if fd < 0 {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        let stream = unsafe { libc::fdopendir(fd) };
        if stream.is_null() {
            let error = std::io::Error::last_os_error();
            unsafe { libc::close(fd) };
            return Err(io_error(error));
        }
        let result = (|| {
            let mut names = Vec::new();
            loop {
                unsafe { *libc::__errno_location() = 0 };
                let entry = unsafe { libc::readdir(stream) };
                if entry.is_null() {
                    let error = unsafe { *libc::__errno_location() };
                    if error != 0 {
                        return Err(io_error(std::io::Error::from_raw_os_error(error)));
                    }
                    break;
                }
                let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }
                    .to_str()
                    .map_err(|_| "Runner output contains a non-UTF-8 path.")?;
                if name != "." && name != ".." {
                    names.push(name.to_owned());
                }
            }
            names.sort();
            Ok(names)
        })();
        unsafe { libc::closedir(stream) };
        result
    }

    #[cfg(not(target_os = "linux"))]
    fn directory_names(_dir: &crate::data_root::AnchoredServerDir) -> Result<Vec<String>, String> {
        Err("Shared-runner result validation is supported only on Linux.".into())
    }

    fn validate_result_tree(
        root: &Path,
        manifest: &CheckedManifest,
        allow_checkpoint: bool,
    ) -> Result<(), String> {
        fn scan(
            root: &Path,
            relative: &str,
            files: &mut BTreeMap<&str, u64>,
            directories: &mut BTreeSet<&str>,
            allow_checkpoint: bool,
        ) -> Result<(), String> {
            let dir = anchored(root, relative, false)?;
            for name in directory_names(&dir)? {
                let kind = dir_entry_kind(&dir, &name)?
                    .ok_or("Runner result entry disappeared during validation.")?;
                let path = if relative.is_empty() {
                    name.clone()
                } else {
                    format!("{relative}/{name}")
                };
                if kind == libc::S_IFDIR as u32 {
                    if !directories.remove(path.as_str()) {
                        return Err("Unlisted or duplicate directory in runner result tree.".into());
                    }
                    scan(root, &path, files, directories, allow_checkpoint)?;
                } else if kind == libc::S_IFREG as u32 {
                    let file = open_at(&dir, &name, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
                    let length = file.metadata().map_err(io_error)?.len();
                    if path == "checkpoint.json" && allow_checkpoint {
                        if length > MAX_MANIFEST_BYTES as u64 {
                            return Err("Oversized runner checkpoint.".into());
                        }
                    } else if files.remove(path.as_str()) != Some(length) {
                        return Err("Unlisted, duplicate or wrong-sized runner result file.".into());
                    }
                } else {
                    return Err("Runner result tree contains a symlink or special file.".into());
                }
            }
            Ok(())
        }

        let mut files = manifest
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.size))
            .collect();
        let mut directories = manifest.directories.iter().map(String::as_str).collect();
        scan(root, "", &mut files, &mut directories, allow_checkpoint)?;
        if !files.is_empty() || !directories.is_empty() {
            return Err(
                "Runner result tree does not match the complete manifest inventory.".into(),
            );
        }
        Ok(())
    }

    fn mkdir_at(
        dir: &crate::data_root::AnchoredServerDir,
        name: &str,
        mode: u32,
    ) -> Result<(), String> {
        let cname = c_name(name)?;
        let rc =
            unsafe { libc::mkdirat(dir.dir_fd.as_raw_fd(), cname.as_ptr(), mode as libc::mode_t) };
        if rc == 0 || std::io::Error::last_os_error().kind() == std::io::ErrorKind::AlreadyExists {
            Ok(())
        } else {
            Err(io_error(std::io::Error::last_os_error()))
        }
    }

    fn sync_dir(dir: &crate::data_root::AnchoredServerDir) -> Result<(), String> {
        if unsafe { libc::fsync(dir.dir_fd.as_raw_fd()) } != 0 {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn write_new_file(
        dir: &crate::data_root::AnchoredServerDir,
        name: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        let mut file = open_at(
            dir,
            name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            0o600,
        )?;
        file.write_all(bytes).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        sync_dir(dir)
    }

    fn read_file(
        dir: &crate::data_root::AnchoredServerDir,
        name: &str,
        limit: u64,
    ) -> Result<Vec<u8>, String> {
        let mut file = open_at(dir, name, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
        let size = file.metadata().map_err(io_error)?.len();
        if size > limit {
            return Err("Runner delivery file exceeds its limit.".into());
        }
        let mut bytes = Vec::with_capacity(size as usize);
        file.read_to_end(&mut bytes).map_err(io_error)?;
        if bytes.len() as u64 != size {
            return Err("Runner delivery file changed while being read.".into());
        }
        Ok(bytes)
    }

    fn remove_file_at(dir: &crate::data_root::AnchoredServerDir, name: &str) -> Result<(), String> {
        let cname = c_name(name)?;
        if unsafe { libc::unlinkat(dir.dir_fd.as_raw_fd(), cname.as_ptr(), 0) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(io_error(error));
            }
        }
        sync_dir(dir)
    }

    fn rename_noreplace(
        from_dir: &crate::data_root::AnchoredServerDir,
        from_name: &str,
        to_dir: &crate::data_root::AnchoredServerDir,
        to_name: &str,
    ) -> Result<(), String> {
        let from = c_name(from_name)?;
        let to = c_name(to_name)?;
        #[cfg(target_os = "linux")]
        let rc = unsafe {
            libc::renameat2(
                from_dir.dir_fd.as_raw_fd(),
                from.as_ptr(),
                to_dir.dir_fd.as_raw_fd(),
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        #[cfg(target_os = "macos")]
        let rc = unsafe {
            libc::renameatx_np(
                from_dir.dir_fd.as_raw_fd(),
                from.as_ptr(),
                to_dir.dir_fd.as_raw_fd(),
                to.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let rc = {
            if dir_entry_kind(to_dir, to_name)?.is_some() {
                return Err("Runner output already exists.".into());
            }
            unsafe {
                libc::renameat(
                    from_dir.dir_fd.as_raw_fd(),
                    from.as_ptr(),
                    to_dir.dir_fd.as_raw_fd(),
                    to.as_ptr(),
                )
            }
        };
        if rc != 0 {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        sync_dir(to_dir)?;
        sync_dir(from_dir)?;
        Ok(())
    }

    async fn get_manifest(client: &Client<'_>, request: &Delivery<'_>) -> Result<Value, String> {
        let path = format!(
            "/{}/executions/{}/manifest?delivery_id={}&client_instance_id={}",
            request.runner_id,
            request.execution_id,
            request.delivery_id,
            request.client_instance_id
        );
        client.get(&path).await
    }

    async fn check_remote_receipt(
        client: &Client<'_>,
        request: &Delivery<'_>,
    ) -> Result<bool, String> {
        let mut offset = 0_u64;
        for _ in 0..MAX_RECEIPT_PAGES {
            let detail = client
                .get(&format!("/{}?offset={offset}&limit=128", request.runner_id))
                .await?;
            if detail["runner_id"] != request.runner_id {
                return Err("MicroLab runner identity changed.".into());
            }
            let steps = detail["steps"]
                .as_array()
                .ok_or("MicroLab runner response has no execution list.")?;
            if let Some(step) = steps
                .iter()
                .find(|step| step["execution_id"] == request.execution_id)
            {
                if step["state"] != "completed"
                    || step["delivery_id"] != request.delivery_id
                    || step["manifest_sha256"] != request.manifest_sha256
                    || step["client_instance_id"] != request.client_instance_id
                {
                    return Err(
                        "MicroLab execution delivery identity does not match this client.".into(),
                    );
                }
                return Ok(step["delivery"] == "acknowledged");
            }
            let Some(next_offset) = detail["next_offset"].as_u64() else {
                return Err("MicroLab execution is no longer available.".into());
            };
            if next_offset <= offset {
                return Err("MicroLab runner pagination did not advance.".into());
            }
            offset = next_offset;
        }
        Err("Runner receipt history exceeds the safe reconciliation limit.".into())
    }

    fn sidecar_path(target: &Path, request: &Delivery<'_>) -> Result<PathBuf, String> {
        let parent = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or("Runner output has no parent directory.")?;
        let name = target
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or("Runner output has an invalid name.")?;
        Ok(parent.join(format!(
            ".{name}.fullmag-delivery-{}-{}.json",
            request.execution_id, request.delivery_id
        )))
    }

    fn persist_manifest_sidecar(
        path: &Path,
        manifest: &Value,
        request: &Delivery<'_>,
    ) -> Result<(), String> {
        let parent = path
            .parent()
            .ok_or("Runner sidecar has no parent directory.")?;
        let name = path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or("Invalid runner sidecar name.")?;
        let root = anchored(parent, "", false)?;
        let canonical = python_canonical_json(manifest)?;
        if canonical.len() > MAX_MANIFEST_BYTES || sha256(&canonical) != request.manifest_sha256 {
            return Err("MicroLab manifest digest or size is invalid.".into());
        }
        let encoded = serde_json::to_vec(manifest).map_err(|_| "Cannot store runner manifest.")?;
        match dir_entry_kind(&root, name)? {
            None => write_new_file(&root, name, &encoded),
            Some(kind) if kind == libc::S_IFREG as u32 => {
                let existing = read_file(&root, name, MAX_MANIFEST_BYTES as u64)?;
                let stored: Value = serde_json::from_slice(&existing)
                    .map_err(|_| "Stored runner manifest is invalid.")?;
                if sha256(&python_canonical_json(&stored)?) == request.manifest_sha256 {
                    Ok(())
                } else {
                    Err("Stored runner manifest belongs to a different delivery.".into())
                }
            }
            _ => Err("Runner manifest sidecar is not a regular file.".into()),
        }
    }

    fn read_manifest_sidecar(path: &Path, request: &Delivery<'_>) -> Result<Value, String> {
        let parent = path
            .parent()
            .ok_or("Runner sidecar has no parent directory.")?;
        let name = path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or("Invalid runner sidecar name.")?;
        let root = anchored(parent, "", false)?;
        let bytes = read_file(&root, name, MAX_MANIFEST_BYTES as u64)?;
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|_| "Stored runner manifest is invalid.")?;
        if sha256(&python_canonical_json(&value)?) != request.manifest_sha256 {
            return Err("Stored manifest hash does not match the runner delivery.".into());
        }
        Ok(value)
    }

    fn ensure_work_tree(parent: &Path, name: &str) -> Result<PathBuf, String> {
        let root = anchored(parent, "", false)?;
        match dir_entry_kind(&root, name)? {
            None => {
                mkdir_at(&root, name, 0o700)?;
                sync_dir(&root)?;
            }
            Some(kind) if kind == libc::S_IFDIR as u32 => {}
            _ => return Err("Runner staging path is not a directory.".into()),
        }
        Ok(parent.join(name))
    }

    fn ensure_dir(
        root: &Path,
        relative: &str,
    ) -> Result<crate::data_root::AnchoredServerDir, String> {
        anchored(root, relative, true)
    }

    fn verify_existing_result(
        target: &Path,
        manifest: &CheckedManifest,
        manifest_value: &Value,
        request: &Delivery<'_>,
    ) -> Result<Vec<PoolOutputFile>, String> {
        let root_parent = target
            .parent()
            .ok_or("Runner output has no parent directory.")?;
        let target_name = target
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or("Invalid runner output directory name.")?;
        let root = anchored(root_parent, target_name, false)?;
        validate_result_tree(&root.path, manifest, true)?;
        let mut outputs = Vec::with_capacity(manifest.files.len());
        for record in &manifest.files {
            let (size, sha) = hash_beneath(&root.path, &record.path)?;
            if size != record.size || sha != record.sha256 {
                return Err("Published runner result no longer matches its manifest.".into());
            }
            outputs.push(PoolOutputFile {
                path: record.path.clone(),
                size,
                sha256: Some(sha),
            });
        }
        let input = read_beneath(
            &root.path,
            "input.json",
            request.snapshot["budget_bytes"].as_u64().unwrap_or(0),
        )?;
        verify_input(&input, request)?;
        let script = read_beneath(
            &root.path,
            "stage.py",
            request.snapshot["budget_bytes"].as_u64().unwrap_or(0),
        )?;
        if sha256(&script) != manifest_value["script_sha256"].as_str().unwrap_or("") {
            return Err("Published stage script does not match its provenance.".into());
        }
        verify_solver_report(&root.path, manifest_value)?;
        verify_magnetization(&root.path, request)?;
        Ok(outputs)
    }

    fn verify_input(bytes: &[u8], request: &Delivery<'_>) -> Result<(), String> {
        if sha256(bytes) != request.input_sha256 {
            return Err("Runner input checksum does not match the accepted snapshot.".into());
        }
        let parsed: Value =
            serde_json::from_slice(bytes).map_err(|_| "Runner input snapshot is invalid.")?;
        if &parsed != request.snapshot {
            return Err("Runner input snapshot differs from the submitted scene.".into());
        }
        Ok(())
    }

    fn verify_solver_report(root: &Path, manifest: &Value) -> Result<(), String> {
        let report: Value = serde_json::from_slice(&read_beneath(
            root,
            "results.zarr/fullmag-run.json",
            16 * 1024 * 1024,
        )?)
        .map_err(|_| "Fullmag run report is invalid.")?;
        if report["schema"] != "fullmag.run_manifest.v1"
            || report["status"] != "completed"
            || report["run_id"] != manifest["solver_run_id"]
            || report["source"]["sha256"] != manifest["script_sha256"]
            || report["resolved"] != manifest["resolved"]
        {
            return Err(
                "Fullmag run report does not prove the manifest's completed solver execution."
                    .into(),
            );
        }
        Ok(())
    }

    #[derive(serde::Deserialize)]
    struct StateIdentity {
        schema_version: String,
        backend: String,
        layout_sha256: String,
        sample_count: usize,
    }

    #[derive(serde::Deserialize)]
    struct Magnetization {
        values: Vec<[f64; 3]>,
        state_identity: StateIdentity,
    }

    fn load_magnetization(
        root: &Path,
        relative: &str,
        expected_backend: &str,
    ) -> Result<Magnetization, String> {
        let artifact: Magnetization =
            serde_json::from_slice(&read_beneath(root, relative, MAX_MAGNETIZATION_BYTES)?)
                .map_err(|_| "Magnetization artifact is invalid.")?;
        let id = &artifact.state_identity;
        if id.schema_version != "magnetization_state.v1"
            || id.backend != expected_backend
            || id.sample_count == 0
            || id.sample_count != artifact.values.len()
            || !valid_sha(&id.layout_sha256)
            || artifact.values.iter().flatten().any(|x| !x.is_finite())
        {
            return Err(
                "Magnetization state identity or values are invalid for the requested solver."
                    .into(),
            );
        }
        Ok(artifact)
    }

    fn verify_magnetization(root: &Path, request: &Delivery<'_>) -> Result<(), String> {
        if request.snapshot["require_final"] != true && request.snapshot["predecessor"].is_null() {
            return Ok(());
        }
        let backend = request.snapshot["execution"]["method"]
            .as_str()
            .ok_or("Requested solver method is missing.")?;
        if request.snapshot["require_final"] == true {
            load_magnetization(root, "results.zarr/artifacts/m_final.json", backend)?;
        }
        if request.snapshot["predecessor"].is_null() {
            return Ok(());
        }
        let previous_meta = request.snapshot["predecessor"]
            .as_object()
            .ok_or("Invalid predecessor identity.")?;
        let previous_hash = hash_beneath(root, "previous.json")?.1;
        if previous_hash
            != previous_meta
                .get("sha256")
                .and_then(Value::as_str)
                .unwrap_or("")
        {
            return Err("Previous magnetization does not match the accepted predecessor.".into());
        }
        let previous = load_magnetization(root, "previous.json", backend)?;
        let initial = load_magnetization(root, "results.zarr/artifacts/m_initial.json", backend)?;
        let same_identity = |a: &StateIdentity, b: &StateIdentity| {
            a.schema_version == b.schema_version
                && a.backend == b.backend
                && a.layout_sha256 == b.layout_sha256
                && a.sample_count == b.sample_count
        };
        if !same_identity(&previous.state_identity, &initial.state_identity) {
            return Err(
                "Magnetization layout changed between the previous and initial state.".into(),
            );
        }
        let tolerance = if request.snapshot["execution"]["precision"] == "single" {
            2e-6
        } else {
            1e-12
        };
        if previous
            .values
            .iter()
            .flatten()
            .zip(initial.values.iter().flatten())
            .any(|(a, b)| (a - b).abs() > tolerance * a.abs().max(b.abs()).max(1.0))
        {
            return Err(
                "Solver initial magnetization does not match the accepted predecessor values."
                    .into(),
            );
        }
        Ok(())
    }

    fn prepare_payload(work: &Path, manifest: &CheckedManifest) -> Result<PathBuf, String> {
        let payload = work.join("payload");
        let _ = ensure_work_tree(work, "payload")?;
        for dir in &manifest.directories {
            let _ = ensure_dir(&payload, dir)?;
        }
        Ok(payload)
    }

    async fn persist_part(
        client: &Client<'_>,
        request: &Delivery<'_>,
        work: &Path,
        file_index: usize,
        part_index: usize,
        hash: &str,
        expected_len: usize,
    ) -> Result<(), String> {
        let chunks = ensure_dir(work, &format!("chunks/{file_index}"))?;
        let name = part_index.to_string();
        if let Some(kind) = dir_entry_kind(&chunks, &name)? {
            if kind != libc::S_IFREG as u32 {
                return Err("Runner partial block is not a regular file.".into());
            }
            let bytes = read_file(&chunks, &name, BLOCK_BYTES as u64)?;
            if bytes.len() == expected_len && sha256(&bytes) == hash {
                return Ok(());
            }
            remove_file_at(&chunks, &name)?;
        }
        let path = format!("/{}/executions/{}/files/{file_index}/parts/{part_index}?delivery_id={}&client_instance_id={}", request.runner_id, request.execution_id, request.delivery_id, request.client_instance_id);
        let (bytes, header_hash) = client.part(&path).await?;
        if bytes.len() != expected_len || header_hash != hash || sha256(&bytes) != hash {
            return Err("MicroLab returned a runner block with an invalid size or digest.".into());
        }
        write_new_file(&chunks, &name, &bytes)
    }

    fn materialize_file(
        work: &Path,
        payload: &Path,
        record: &OutputFile,
        index: usize,
    ) -> Result<(), String> {
        let rel = &record.path;
        let parts = path_parts(rel)?;
        let filename = parts.last().ok_or("Invalid result filename.")?;
        let parent_rel = parts[..parts.len() - 1].join("/");
        let target_parent = ensure_dir(payload, &parent_rel)?;
        if materialized_file_matches(payload, record)? {
            return Ok(());
        }
        if dir_entry_kind(&target_parent, filename)?.is_some() {
            return Err("Existing runner payload differs from the manifest.".into());
        }
        // An empty Zarr lock file has a digest but no parts. The block
        // downloader never creates a chunks directory for that record.
        if record.parts.is_empty() {
            if record.size != 0 || record.sha256 != sha256(b"") {
                return Err("Invalid empty runner output in manifest.".into());
            }
            return write_new_file(&target_parent, filename, b"");
        }
        let chunks = anchored(work, &format!("chunks/{index}"), false)?;
        let temp_name = format!(".file-{index}.assembling");
        if dir_entry_kind(&target_parent, &temp_name)?.is_some() {
            remove_file_at(&target_parent, &temp_name)?;
        }
        let mut target = open_at(
            &target_parent,
            &temp_name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            0o600,
        )?;
        let mut hash = Sha256::new();
        let mut total = 0_u64;
        for part in 0..record.parts.len() {
            let part_name = part.to_string();
            let bytes = read_file(&chunks, &part_name, BLOCK_BYTES as u64)?;
            if sha256(&bytes) != record.parts[part] {
                return Err("Persisted runner block changed during assembly.".into());
            }
            total = total
                .checked_add(bytes.len() as u64)
                .ok_or("Runner output size overflow.")?;
            target.write_all(&bytes).map_err(io_error)?;
            hash.update(&bytes);
        }
        if total != record.size || format!("{:x}", hash.finalize()) != record.sha256 {
            return Err("Assembled runner output does not match the manifest.".into());
        }
        target.sync_all().map_err(io_error)?;
        drop(target);
        rename_noreplace(&target_parent, &temp_name, &target_parent, filename)?;
        Ok(())
    }

    fn materialized_file_matches(payload: &Path, record: &OutputFile) -> Result<bool, String> {
        let parts = path_parts(&record.path)?;
        let filename = parts.last().ok_or("Invalid result filename.")?;
        let parent_rel = parts[..parts.len() - 1].join("/");
        let parent = anchored(payload, &parent_rel, false)?;
        match dir_entry_kind(&parent, filename)? {
            None => Ok(false),
            Some(kind) if kind == libc::S_IFREG as u32 => {
                let (size, digest) = hash_beneath(payload, &record.path)?;
                if size != record.size || digest != record.sha256 {
                    return Err("Existing runner payload differs from the manifest.".into());
                }
                Ok(true)
            }
            Some(_) => Err("Runner payload path is not a regular file.".into()),
        }
    }

    fn remove_partial_blocks(work: &Path, manifest: &CheckedManifest) -> Result<(), String> {
        let work_root = anchored(work, "", false)?;
        let Some(kind) = dir_entry_kind(&work_root, "chunks")? else {
            return Ok(());
        };
        if kind != libc::S_IFDIR as u32 {
            return Err("Runner partial block root is not a directory.".into());
        }
        let chunks_root = anchored(work, "chunks", false)?;
        for (index, record) in manifest.files.iter().enumerate() {
            if record.parts.is_empty() {
                continue;
            }
            let directory_name = index.to_string();
            let Some(kind) = dir_entry_kind(&chunks_root, &directory_name)? else {
                return Err("A durable runner block directory is missing.".into());
            };
            if kind != libc::S_IFDIR as u32 {
                return Err("Runner partial block entry is not a directory.".into());
            }
            let block_dir = anchored(work, &format!("chunks/{directory_name}"), false)?;
            for (part_index, expected_hash) in record.parts.iter().enumerate() {
                let name = part_index.to_string();
                let Some(kind) = dir_entry_kind(&block_dir, &name)? else {
                    continue;
                };
                if kind != libc::S_IFREG as u32 {
                    return Err("Runner partial block is not a regular file.".into());
                }
                let bytes = read_file(&block_dir, &name, BLOCK_BYTES as u64)?;
                let offset = part_index * BLOCK_BYTES;
                let expected_len = (record.size as usize)
                    .saturating_sub(offset)
                    .min(BLOCK_BYTES);
                if bytes.len() != expected_len || sha256(&bytes) != *expected_hash {
                    return Err("Runner partial block changed before cleanup.".into());
                }
                let cname = c_name(&name)?;
                if unsafe { libc::unlinkat(block_dir.dir_fd.as_raw_fd(), cname.as_ptr(), 0) } != 0 {
                    return Err(io_error(std::io::Error::last_os_error()));
                }
            }
            if !directory_names(&block_dir)?.is_empty() {
                return Err("Runner partial block directory contains an unlisted entry.".into());
            }
            let cname = c_name(&directory_name)?;
            if unsafe {
                libc::unlinkat(
                    chunks_root.dir_fd.as_raw_fd(),
                    cname.as_ptr(),
                    libc::AT_REMOVEDIR,
                )
            } != 0
            {
                return Err(io_error(std::io::Error::last_os_error()));
            }
            sync_dir(&chunks_root)?;
        }
        if !directory_names(&chunks_root)?.is_empty() {
            return Err("Runner partial block root contains an unlisted entry.".into());
        }
        let cname = c_name("chunks")?;
        if unsafe {
            libc::unlinkat(
                work_root.dir_fd.as_raw_fd(),
                cname.as_ptr(),
                libc::AT_REMOVEDIR,
            )
        } != 0
        {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        sync_dir(&work_root)
    }

    fn sync_tree(root: &Path, manifest: &CheckedManifest) -> Result<(), String> {
        for record in &manifest.files {
            let file = open_beneath(root, &record.path)?;
            result_access::publish(&file).map_err(io_error)?;
            file.sync_all().map_err(io_error)?;
        }
        for dir in manifest.directories.iter().rev() {
            let nested = anchored(root, dir, false)?;
            result_access::publish(&nested.dir_fd).map_err(io_error)?;
            sync_dir(&nested)?;
        }
        let root = anchored(root, "", false)?;
        result_access::publish(&root.dir_fd).map_err(io_error)?;
        sync_dir(&root)
    }

    /// Atomically expose a complete MPI Zarr store after local verification.
    pub(in super::super::super) fn publish_mpi_store(
        staging: &Path,
        parent: &Path,
    ) -> Result<(), String> {
        // A private staging directory can mask the operator's inherited ACL.
        // Restore access only to the new Zarr tree. The lease stays private.
        fn sync_store(root: &Path, relative: &str) -> Result<(), String> {
            let dir = anchored(root, relative, false)?;
            for name in directory_names(&dir)? {
                match dir_entry_kind(&dir, &name)? {
                    Some(kind) if kind == libc::S_IFDIR as u32 => {
                        sync_store(root, &format!("{relative}/{name}"))?;
                    }
                    Some(kind) if kind == libc::S_IFREG as u32 => {
                        let file = open_at(&dir, &name, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
                        result_access::publish(&file).map_err(io_error)?;
                        file.sync_all().map_err(io_error)?;
                    }
                    _ => return Err("Invalid entry in MPI results.".into()),
                }
            }
            result_access::publish(&dir.dir_fd).map_err(io_error)?;
            sync_dir(&dir)
        }
        let from = anchored(staging, "", false)?;
        let to = anchored(parent, "", false)?;
        sync_store(staging, "results.zarr")?;
        rename_noreplace(&from, "results.zarr", &to, "results.zarr")?;
        sync_dir(&to)
    }

    fn publish_payload(parent: &Path, payload: &Path, target_name: &str) -> Result<(), String> {
        let work_parent = payload.parent().ok_or("Runner payload has no parent.")?;
        let from = anchored(work_parent, "", false)?;
        let to = anchored(parent, "", false)?;
        rename_noreplace(&from, "payload", &to, target_name)
    }

    async fn acknowledge(client: &Client<'_>, request: &Delivery<'_>) -> Result<(), String> {
        let reply = client
            .post(
                &format!("/{}/ack", request.runner_id),
                json!({
                    "request_id":request.ack_request_id,
                    "execution_id":request.execution_id,
                    "delivery_id":request.delivery_id,
                    "client_instance_id":request.client_instance_id,
                    "manifest_sha256":request.manifest_sha256,
                }),
            )
            .await?;
        if reply["acknowledged"] != true
            || reply["runner_id"] != request.runner_id
            || reply["execution_id"] != request.execution_id
            || reply["delivery_id"] != request.delivery_id
            || reply["manifest_sha256"] != request.manifest_sha256
        {
            return Err("MicroLab did not confirm the exact runner result acknowledgement.".into());
        }
        Ok(())
    }

    pub(in super::super) async fn receive(
        client: &Client<'_>,
        request: Delivery<'_>,
    ) -> Result<(Vec<PoolOutputFile>, Value), String> {
        for id in [
            request.runner_id,
            request.execution_id,
            request.delivery_id,
            request.client_instance_id,
            request.ack_request_id,
        ] {
            validate_uuid(id)?;
        }
        if !super::supported_platform() {
            return Err(
                "Shared-runner result delivery is supported only by Linux Fullmag clients.".into(),
            );
        }
        if !valid_sha(request.manifest_sha256) || !valid_sha(request.input_sha256) {
            return Err("Invalid runner delivery digest.".into());
        }
        let target = request.stage_directory;
        let parent = target
            .parent()
            .filter(|p| p.is_absolute())
            .ok_or("Runner stage directory must have an absolute parent.")?;
        let target_name = target
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or("Runner stage directory has an invalid name.")?;
        c_name(target_name)?;
        let sidecar = sidecar_path(target, &request)?;
        let already_acknowledged = check_remote_receipt(client, &request).await?;
        let manifest_value = if already_acknowledged || sidecar.exists() {
            read_manifest_sidecar(&sidecar, &request)?
        } else {
            let value = get_manifest(client, &request).await?;
            persist_manifest_sidecar(&sidecar, &value, &request)?;
            value
        };
        let manifest = check_manifest(&manifest_value, &request)?;
        let output_files = if let Some(kind) =
            dir_entry_kind(&anchored(parent, "", false)?, target_name)?
        {
            if kind != libc::S_IFDIR as u32 {
                return Err("Runner stage target already exists and is not a directory.".into());
            }
            let verified = verify_existing_result(target, &manifest, &manifest_value, &request)?;
            // Recovery may encounter a result published by an older client.
            sync_tree(target, &manifest)?;
            verified
        } else {
            let work_name = format!(
                ".fullmag-delivery-{}-{}",
                request.execution_id, request.delivery_id
            );
            let work = ensure_work_tree(parent, &work_name)?;
            let marker = json!({"execution_id":request.execution_id,"delivery_id":request.delivery_id,"manifest_sha256":request.manifest_sha256,"input_sha256":request.input_sha256});
            let marker_bytes =
                serde_json::to_vec(&marker).map_err(|_| "Cannot encode runner transfer marker.")?;
            let work_anchor = anchored(parent, &work_name, false)?;
            if dir_entry_kind(&work_anchor, "transfer.json")?.is_none() {
                write_new_file(&work_anchor, "transfer.json", &marker_bytes)?;
            } else if serde_json::from_slice::<Value>(&read_file(
                &work_anchor,
                "transfer.json",
                4096,
            )?)
            .map_err(|_| "Runner transfer marker is invalid.")?
                != marker
            {
                return Err(
                    "Runner staging tree belongs to a different execution or manifest.".into(),
                );
            }
            let payload = prepare_payload(&work, &manifest)?;
            let mut downloads = Vec::new();
            for (index, record) in manifest.files.iter().enumerate() {
                if materialized_file_matches(&payload, record)? {
                    continue;
                }
                for (part_index, part_hash) in record.parts.iter().enumerate() {
                    let offset = part_index * BLOCK_BYTES;
                    let expected_len = (record.size as usize)
                        .saturating_sub(offset)
                        .min(BLOCK_BYTES);
                    downloads.push((index, part_index, part_hash.clone(), expected_len));
                }
            }
            for (index, part, digest, length) in downloads {
                persist_part(client, &request, &work, index, part, &digest, length).await?;
            }
            for (index, record) in manifest.files.iter().enumerate() {
                materialize_file(&work, &payload, record, index)?;
            }
            remove_partial_blocks(&work, &manifest)?;
            for record in &manifest.files {
                let (size, digest) = hash_beneath(&payload, &record.path)?;
                if size != record.size || digest != record.sha256 {
                    return Err("Runner output failed its final content verification.".into());
                }
            }
            verify_input(
                &read_beneath(
                    &payload,
                    "input.json",
                    request.snapshot["budget_bytes"].as_u64().unwrap_or(0),
                )?,
                &request,
            )?;
            let script = read_beneath(
                &payload,
                "stage.py",
                request.snapshot["budget_bytes"].as_u64().unwrap_or(0),
            )?;
            if sha256(&script) != manifest_value["script_sha256"].as_str().unwrap_or("") {
                return Err("Runner script checksum does not match its provenance.".into());
            }
            verify_solver_report(&payload, &manifest_value)?;
            verify_magnetization(&payload, &request)?;
            validate_result_tree(&payload, &manifest, false)?;
            sync_tree(&payload, &manifest)?;
            if let Some(kind) = dir_entry_kind(&anchored(parent, "", false)?, target_name)? {
                if kind != libc::S_IFDIR as u32 {
                    return Err("Runner output target was occupied during publication.".into());
                }
                verify_existing_result(target, &manifest, &manifest_value, &request)?
            } else {
                publish_payload(parent, &payload, target_name)?;
                let verified =
                    verify_existing_result(target, &manifest, &manifest_value, &request)?;
                // No payload or blocks remain. Let the host traverse the empty
                // staging directory on the next launch; keep the marker private.
                result_access::publish(&work_anchor.dir_fd).map_err(io_error)?;
                sync_dir(&work_anchor)?;
                verified
            }
        };
        let sidecar_name = sidecar
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or("Invalid runner manifest name.")?;
        let file = open_at(
            &anchored(parent, "", false)?,
            sidecar_name,
            libc::O_RDONLY | libc::O_NONBLOCK,
            0,
        )?;
        result_access::publish(&file).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        acknowledge(client, &request).await?;
        Ok((output_files, manifest.provenance))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn expected_file(path: &str, bytes: &[u8]) -> OutputFile {
            OutputFile {
                path: path.into(),
                size: bytes.len() as u64,
                sha256: sha256(bytes),
                parts: if bytes.is_empty() {
                    Vec::new()
                } else {
                    vec![sha256(bytes)]
                },
            }
        }

        #[test]
        fn canonical_json_matches_python_ascii_and_compact_encoding() {
            let value = json!({"z": "é/😀", "a": [true, null, "\n", 1]});
            assert_eq!(
                String::from_utf8(python_canonical_json(&value).unwrap()).unwrap(),
                r#"{"a":[true,null,"\n",1],"z":"\u00e9/\ud83d\ude00"}"#
            );
        }

        #[test]
        fn python_float_format_uses_python_exponent_thresholds() {
            assert_eq!(py_float(0.00001).unwrap(), "1e-05");
            assert_eq!(py_float(-1.25e-9).unwrap(), "-1.25e-09");
            assert_eq!(py_float(1e-10).unwrap(), "1e-10");
            assert_eq!(py_float(1e-120).unwrap(), "1e-120");
            assert_eq!(py_float(0.0001).unwrap(), "0.0001");
            assert_eq!(py_float(1e16).unwrap(), "1e+16");
            assert_eq!(py_float(1.0).unwrap(), "1.0");
            assert_eq!(py_float(-0.0).unwrap(), "-0.0");
        }

        #[test]
        fn rejects_paths_outside_the_result_root_and_reserved_checkpoint() {
            for value in [
                "../input.json",
                "/etc/passwd",
                "results.zarr/../../bad",
                "C:\\bad",
                "checkpoint.json",
                ".fullmag/secrets",
            ] {
                assert!(allowed_file(value).is_err(), "accepted {value}");
            }
            assert!(allowed_file("results.zarr/artifacts/m_final.json").is_ok());
            assert!(allowed_file("stage.py").is_ok());
            assert!(allowed_directory("results.zarr/artifacts").is_ok());
            assert!(allowed_directory("checkpoint.json").is_err());
        }

        #[test]
        fn manifest_requires_every_ancestor_directory() {
            let input_sha = sha256(b"x");
            let script_sha = sha256(b"y");
            let block_sha = sha256(b"x");
            let snapshot = json!({
                "run_id":"run",
                "execution":{"method":"fdm","precision":"double","device":"cpu"},
                "resolved_device":"cpu",
                "require_final":false,
                "predecessor":null,
                "budget_bytes":1048576
            });
            let manifest = json!({
                "schema":"fullmag.runner_output.v1",
                "execution_id":"00000000-0000-0000-0000-000000000002",
                "run_id":"run",
                "input_sha256":input_sha,
                "requested":{"method":"fdm","precision":"double","device":"cpu"},
                "resolved":{"device":"cpu","backend":"fdm","precision":"double","mode":"strict","fallback":null},
                "solver_run_id":"solver",
                "script_sha256":script_sha,
                "files":[
                    {"path":"input.json","size":1,"sha256":input_sha,"parts":[block_sha]},
                    {"path":"stage.py","size":1,"sha256":script_sha,"parts":[sha256(b"y")]},
                    {"path":"results.zarr/fullmag-run.json","size":1,"sha256":sha256(b"z"),"parts":[sha256(b"z")]},
                    {"path":"results.zarr/artifacts/extra.json","size":1,"sha256":sha256(b"w"),"parts":[sha256(b"w")]}
                ],
                "directories":["results.zarr"]
            });
            let manifest_sha = sha256(&python_canonical_json(&manifest).unwrap());
            let request = Delivery {
                runner_id: "00000000-0000-0000-0000-000000000001",
                execution_id: "00000000-0000-0000-0000-000000000002",
                delivery_id: "00000000-0000-0000-0000-000000000003",
                client_instance_id: "00000000-0000-0000-0000-000000000004",
                manifest_sha256: &manifest_sha,
                input_sha256: &input_sha,
                ack_request_id: "00000000-0000-0000-0000-000000000005",
                snapshot: &snapshot,
                stage_directory: Path::new("/tmp/output"),
            };
            let mut wrong_device = manifest.clone();
            wrong_device["resolved"]["device"] = json!("gpu");
            let wrong_manifest_sha = sha256(&python_canonical_json(&wrong_device).unwrap());
            let wrong_request = Delivery {
                runner_id: request.runner_id,
                execution_id: request.execution_id,
                delivery_id: request.delivery_id,
                client_instance_id: request.client_instance_id,
                manifest_sha256: &wrong_manifest_sha,
                input_sha256: request.input_sha256,
                ack_request_id: request.ack_request_id,
                snapshot: request.snapshot,
                stage_directory: request.stage_directory,
            };
            let error = check_manifest(&wrong_device, &wrong_request).unwrap_err();
            assert!(error.contains("requested execution"));

            let error = check_manifest(&manifest, &request).unwrap_err();
            assert!(error.contains("required result directory"));

            let mut snapshot = snapshot.clone();
            snapshot["meshes"] = json!([{"name":"mesh-0.npz","size":1,"sha256":sha256(b"m")}]);
            let verify = |value: &Value| {
                let digest = sha256(&python_canonical_json(value).unwrap());
                check_manifest(
                    value,
                    &Delivery {
                        manifest_sha256: &digest,
                        snapshot: &snapshot,
                        ..request
                    },
                )
            };
            let mut manifest = manifest;
            manifest["directories"] = json!(["results.zarr", "results.zarr/artifacts"]);
            assert!(verify(&manifest).unwrap_err().contains("Missing mesh"));
            manifest["files"].as_array_mut().unwrap().push(json!({
                "path":"mesh-0.npz","size":1,"sha256":sha256(b"m"),"parts":[sha256(b"m")]
            }));
            verify(&manifest).unwrap();
            manifest["files"][4]["sha256"] = json!(sha256(b"x"));
            assert!(verify(&manifest)
                .unwrap_err()
                .contains("Mesh input changed"));
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn empty_zarr_files_have_no_chunk_directory_and_remain_verified_on_resume() {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let payload = root.join("payload");
            std::fs::create_dir(&payload).unwrap();
            let name = "results.zarr/.fullmag-run-manifest.writer.lock";
            let mut record = expected_file(name, b"");
            record.sha256 = sha256(b"unexpected");
            assert!(materialize_file(root, &payload, &record, 2).is_err());
            assert!(!payload.join(name).exists());
            record.sha256 = sha256(b"");
            materialize_file(root, &payload, &record, 2).unwrap();
            materialize_file(root, &payload, &record, 2).unwrap();
            assert_eq!(std::fs::read(payload.join(name)).unwrap(), b"");
            assert!(!root.join("chunks").exists());
            std::fs::write(payload.join(name), b"changed").unwrap();
            assert!(materialize_file(root, &payload, &record, 2).is_err());
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn validates_the_complete_output_tree_and_allows_only_checkpoint_metadata() {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            std::fs::create_dir(root.join("results.zarr")).unwrap();
            let records = vec![
                expected_file("input.json", b"input"),
                expected_file("stage.py", b"print('ok')"),
                expected_file("results.zarr/fullmag-run.json", b"{}"),
            ];
            for record in &records {
                let path = root.join(&record.path);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(
                    path,
                    if record.path == "input.json" {
                        b"input".as_slice()
                    } else if record.path == "stage.py" {
                        b"print('ok')".as_slice()
                    } else {
                        b"{}".as_slice()
                    },
                )
                .unwrap();
            }
            let manifest = CheckedManifest {
                files: records,
                directories: vec!["results.zarr".into()],
                provenance: json!({}),
            };
            validate_result_tree(root, &manifest, false).unwrap();
            std::fs::write(root.join("checkpoint.json"), b"{}").unwrap();
            validate_result_tree(root, &manifest, true).unwrap();
            std::fs::write(root.join("unlisted.txt"), b"unexpected").unwrap();
            assert!(validate_result_tree(root, &manifest, true).is_err());
            std::fs::remove_file(root.join("unlisted.txt")).unwrap();
            std::fs::remove_file(root.join("checkpoint.json")).unwrap();
            std::os::unix::fs::symlink("/etc/passwd", root.join("results.zarr/link")).unwrap();
            assert!(validate_result_tree(root, &manifest, false).is_err());
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn atomic_publish_never_replaces_an_existing_result_directory() {
            let temp = tempfile::tempdir().unwrap();
            std::fs::create_dir(temp.path().join("payload")).unwrap();
            std::fs::create_dir(temp.path().join("result")).unwrap();
            std::fs::write(temp.path().join("result/keep.txt"), b"keep").unwrap();
            let root = anchored(temp.path(), "", false).unwrap();
            assert!(rename_noreplace(&root, "payload", &root, "result").is_err());
            assert_eq!(
                std::fs::read(temp.path().join("result/keep.txt")).unwrap(),
                b"keep"
            );
            assert!(temp.path().join("payload").is_dir());
        }

        #[test]
        fn manifest_requires_m_final_when_handoff_is_requested() {
            let input_sha = "1".repeat(64);
            let script_sha = "2".repeat(64);
            let report_sha = "3".repeat(64);
            let block_sha = sha256(b"x");
            let snapshot = json!({
                "run_id":"run",
                "execution":{"method":"fdm","precision":"double","device":"cpu"},
                "resolved_device":"cpu",
                "require_final":true,
                "predecessor":null,
                "budget_bytes":1048576
            });
            let manifest = json!({
                "schema":"fullmag.runner_output.v1",
                "execution_id":"00000000-0000-0000-0000-000000000002",
                "run_id":"run",
                "input_sha256":input_sha,
                "requested":{"method":"fdm","precision":"double","device":"cpu"},
                "resolved":{"device":"cpu","backend":"fdm","precision":"double","mode":"strict","fallback":null},
                "solver_run_id":"solver",
                "script_sha256":script_sha,
                "files":[
                    {"path":"input.json","size":1,"sha256":input_sha,"parts":[block_sha]},
                    {"path":"stage.py","size":1,"sha256":script_sha,"parts":[block_sha]},
                    {"path":"results.zarr/fullmag-run.json","size":1,"sha256":report_sha,"parts":[block_sha]}
                ],
                "directories":["results.zarr"]
            });
            let manifest_sha = sha256(&python_canonical_json(&manifest).unwrap());
            let request = Delivery {
                runner_id: "00000000-0000-0000-0000-000000000001",
                execution_id: "00000000-0000-0000-0000-000000000002",
                delivery_id: "00000000-0000-0000-0000-000000000003",
                client_instance_id: "00000000-0000-0000-0000-000000000004",
                manifest_sha256: &manifest_sha,
                input_sha256: &input_sha,
                ack_request_id: "00000000-0000-0000-0000-000000000005",
                snapshot: &snapshot,
                stage_directory: Path::new("/tmp/output"),
            };
            let error = check_manifest(&manifest, &request).unwrap_err();
            assert!(error.contains("final magnetization"));

            // A spectrum can start from an earlier result without returning a
            // new state. The original and loaded vectors must still agree.
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let artifacts = root.join("results.zarr/artifacts");
            std::fs::create_dir_all(&artifacts).unwrap();
            let mut state = json!({
                "state_identity": { "schema_version": "magnetization_state.v1", "backend": "fdm",
                    "layout_sha256": "a".repeat(64), "sample_count": 1 },
                "values": [[1.0, 0.0, 0.0]]
            });
            let bytes = serde_json::to_vec(&state).unwrap();
            std::fs::write(root.join("previous.json"), &bytes).unwrap();
            std::fs::write(artifacts.join("m_initial.json"), &bytes).unwrap();
            let mut continued = snapshot.clone();
            continued["require_final"] = json!(false);
            continued["predecessor"] = json!({"sha256": sha256(&bytes)});
            let spectrum = Delivery {
                snapshot: &continued,
                ..request
            };
            verify_magnetization(root, &spectrum).unwrap();
            state["values"] = json!([[0.0, 1.0, 0.0]]);
            std::fs::write(artifacts.join("m_initial.json"), state.to_string()).unwrap();
            assert!(verify_magnetization(root, &spectrum).is_err());
        }
    }
}

#[cfg(unix)]
pub(in super::super) use implementation::{publish_mpi_store, read_beneath};

#[cfg(unix)]
pub(super) use implementation::{receive, Delivery};

#[cfg(unix)]
pub(super) const fn supported_platform() -> bool {
    cfg!(target_os = "linux")
}
