//! Supervised, sequential Python process for one live texture subscription.
//! Private files carry large frames. A bounded acknowledgement controls reuse.
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::texture_jobs::TextureJobSupervisorPolicy;

// Apply the address-space limit before importing NumPy or SciPy.
const DRIVER: &str = r#"
import resource, sys
_, hard = resource.getrlimit(resource.RLIMIT_AS)
limit = int(sys.argv[3])
resource.setrlimit(resource.RLIMIT_AS, (limit if hard == resource.RLIM_INFINITY else min(limit, hard), hard))
from fullmag.analysis.textures.live import main
main()
"#;
const OK: &str = "FULLMAG_TEXTURE_WORKER_OK";
const ERROR: &str = "FULLMAG_TEXTURE_WORKER_ERROR";
const MAGNETIZATION_SCHEMA: &str = "fullmag.live_texture_magnetization.v1";
const MAX_MAGNETIZATION_BYTES: usize = 512 * 1024 * 1024;

/// Write the little-endian wire representation without allocating a second
/// frame. The fixed filename is private to this supervised process.
fn write_magnetization(path: &Path, values: &[f64]) -> Result<Value, String> {
    let byte_length = values
        .len()
        .checked_mul(8)
        .ok_or("Magnetization size overflow")?;
    if values.is_empty() || values.len() % 3 != 0 || byte_length > MAX_MAGNETIZATION_BYTES {
        return Err("Invalid live magnetization size".into());
    }
    if values.iter().any(|v| !v.is_finite()) {
        return Err("Live magnetization contains non-finite values".into());
    }
    let mut file = BufWriter::new(File::create(path).map_err(|e| e.to_string())?);
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    for chunk in values.chunks(buffer.len() / 8) {
        let bytes = &mut buffer[..chunk.len() * 8];
        for (value, dst) in chunk.iter().zip(bytes.chunks_exact_mut(8)) {
            dst.copy_from_slice(&value.to_le_bytes());
        }
        hash.update(&*bytes);
        file.write_all(bytes).map_err(|e| e.to_string())?;
    }
    file.flush().map_err(|e| e.to_string())?;
    Ok(json!({
        "schema": MAGNETIZATION_SCHEMA, "dtype": "f64_le",
        "count": values.len(), "byte_length": byte_length,
        "sha256": format!("{:x}", hash.finalize()),
    }))
}

/// Metadata may contain one boolean per grid cell. Coalesce JSON tokens into
/// bounded writes and surface a failed final flush before notifying Python.
fn write_texture_request(writer: impl Write, request: &Value) -> Result<(), String> {
    let mut buffered = BufWriter::with_capacity(64 * 1024, writer);
    serde_json::to_writer(&mut buffered, request).map_err(|e| e.to_string())?;
    buffered.flush().map_err(|e| e.to_string())
}

/// Read each reply in blocks. serde_json's reader otherwise performs a
/// syscall per byte on a bare File, even for an already resident result.
fn read_texture_response(reader: impl Read, budget: usize) -> Result<Value, String> {
    let mut bytes = Vec::new();
    reader.take((budget as u64).saturating_add(1))
        .read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > budget {
        return Err("Live texture worker response exceeds its budget".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid live texture worker response: {e}"))
}

pub(crate) struct LiveTextureProcess {
    child: Child,
    replies: Receiver<String>,
    directory: tempfile::TempDir,
    policy: TextureJobSupervisorPolicy,
}

impl LiveTextureProcess {
    pub(crate) fn spawn(root: &Path) -> Result<Self, String> {
        let policy = TextureJobSupervisorPolicy::default();
        let directory = tempfile::Builder::new()
            .prefix("fullmag-live-textures-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let stderr =
            File::create(directory.path().join("stderr.log")).map_err(|e| e.to_string())?;
        let python = std::env::var("FULLMAG_PYTHON")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "python3".into());
        let mut paths = vec![root.join("packages/fullmag-py/src")];
        if let Some(existing) = std::env::var_os("PYTHONPATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        let pythonpath = std::env::join_paths(paths).map_err(|e| e.to_string())?;
        let mut child = Command::new(python);
        crate::compute_operator_env::remove_local_compute_operator_token(&mut child);
        child
            .arg("-B")
            .arg("-c")
            .arg(DRIVER)
            .arg("--serve")
            .arg(directory.path())
            .arg(policy.max_worker_memory_bytes.to_string())
            .env("PYTHONPATH", pythonpath)
            .env("OPENBLAS_NUM_THREADS", "1")
            .env("OMP_NUM_THREADS", "1")
            .env("MKL_NUM_THREADS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr));
        let mut child = child
            .spawn()
            .map_err(|e| format!("Start live texture worker: {e}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or("Missing live texture worker stdout")?;
        let (sender, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if (line == OK || line == ERROR) && sender.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            replies,
            directory,
            policy,
        })
    }

    fn failure(&mut self, message: &str) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let mut stderr = String::new();
        if let Ok(file) = File::open(self.directory.path().join("stderr.log")) {
            let _ = file.take(8192).read_to_string(&mut stderr);
        }
        if stderr.trim().is_empty() {
            message.to_string()
        } else {
            format!("{message}: {}", stderr.trim())
        }
    }

    #[allow(dead_code)]
    pub(crate) fn run(
        &mut self,
        input: Value,
        checkpoint: Option<Value>,
        analysis_id: &str,
        sequence: u64,
        cancelled: impl Fn() -> bool,
    ) -> Result<Value, String> {
        self.run_request(input, None, checkpoint, analysis_id, sequence, cancelled)
    }

    pub(crate) fn run_binary(
        &mut self,
        input: Value,
        magnetization: &[f64],
        checkpoint: Option<Value>,
        analysis_id: &str,
        sequence: u64,
        cancelled: impl Fn() -> bool,
    ) -> Result<Value, String> {
        self.run_request(
            input,
            Some(magnetization),
            checkpoint,
            analysis_id,
            sequence,
            cancelled,
        )
    }

    fn run_request(
        &mut self,
        input: Value,
        magnetization: Option<&[f64]>,
        checkpoint: Option<Value>,
        analysis_id: &str,
        sequence: u64,
        cancelled: impl Fn() -> bool,
    ) -> Result<Value, String> {
        if cancelled() {
            return Err(self.failure("Live texture subscription cancelled"));
        }
        if magnetization.is_some()
            && (input.get("latest_magnetization").is_some()
                || input.get("magnetization").is_some()
                || !matches!(
                    input.get("kind").and_then(Value::as_str),
                    Some("active_session_snapshot" | "active_fem_snapshot")
                ))
        {
            return Err("Binary magnetization requires metadata-only active snapshot".into());
        }
        let dir = self.directory.path();
        let request_path = dir.join("request.json");
        let output_path = dir.join("output.json");
        let error_path = dir.join("error.json");
        for path in [&output_path, &error_path] {
            match fs::remove_file(path) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.to_string()),
            }
        }
        let descriptor = magnetization
            .map(|values| write_magnetization(&dir.join("magnetization.f64le"), values))
            .transpose()?;
        let mut request_data = json!({"analysis_id": analysis_id, "sequence": sequence});
        // Move large masks and the preceding checkpoint without re-encoding.
        request_data["snapshot"] = input;
        request_data["state"] = checkpoint.unwrap_or(Value::Null);
        if let Some(descriptor) = descriptor {
            request_data["magnetization_binary"] = descriptor;
        }
        let request = File::create(request_path).map_err(|e| e.to_string())?;
        write_texture_request(request, &request_data)?;
        if cancelled() {
            return Err(self.failure("Live texture subscription cancelled"));
        }
        let write = self
            .child
            .stdin
            .as_mut()
            .ok_or("Missing live texture worker stdin")?
            .write_all(b"process\n");
        if let Err(e) = write {
            return Err(self.failure(&format!("Send live texture request: {e}")));
        }
        let deadline = Instant::now() + self.policy.timeout;
        loop {
            if cancelled() {
                return Err(self.failure("Live texture subscription cancelled"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(self.failure("Live texture worker timed out"));
            }
            match self
                .replies
                .recv_timeout(remaining.min(Duration::from_millis(50)))
            {
                Ok(reply) if reply == OK => break,
                Ok(_) => {
                    let detail = fs::read(&error_path)
                        .ok()
                        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                        .and_then(|v| v["error"].as_str().map(str::to_owned))
                        .unwrap_or_else(|| "Python analysis failed".into());
                    return Err(self.failure(&detail));
                }
                Err(RecvTimeoutError::Timeout) => (),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(self.failure("Live texture worker exited"))
                }
            }
        }
        let meta = fs::metadata(&output_path).map_err(|e| e.to_string())?;
        if meta.len() > self.policy.max_stdout_bytes as u64 {
            return Err(self.failure("Live texture worker response exceeds its budget"));
        }
        read_texture_response(
            File::open(output_path).map_err(|e| e.to_string())?,
            self.policy.max_stdout_bytes,
        )
    }
}

impl Drop for LiveTextureProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_response_batches_reads_and_rechecks_the_actual_size() {
        struct Counted<'a> {
            remaining: &'a [u8],
            reads: usize,
        }
        impl Read for Counted<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.reads += 1;
                self.remaining.read(buf)
            }
        }
        let reply = json!({"tracks": vec![0.25_f64; 32_768]});
        let data = serde_json::to_vec(&reply).unwrap();
        let mut reader = Counted { remaining: &data, reads: 0 };
        assert_eq!(read_texture_response(&mut reader, data.len()).unwrap(), reply);
        assert!(reader.reads < 64, "{} reads for one reply", reader.reads);
        assert!(read_texture_response(&data[..], data.len() - 1).unwrap_err().contains("budget"));
        assert!(read_texture_response(&data[..data.len() - 1], data.len()).is_err());
    }

    #[test]
    fn texture_request_batches_large_masks_and_checks_final_flush() {
        #[derive(Default)]
        struct Sink {
            data: Vec<u8>,
            writes: usize,
            fail_flush: bool,
        }

        impl Write for Sink {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.writes += 1;
                self.data.extend_from_slice(data);
                Ok(data.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                if self.fail_flush {
                    return Err(std::io::Error::other("flush failed"));
                }
                Ok(())
            }
        }

        let request = json!({"snapshot": {"active_mask": vec![true; 512 * 512]}});
        let mut sink = Sink::default();
        write_texture_request(&mut sink, &request).unwrap();
        assert_eq!(sink.data, serde_json::to_vec(&request).unwrap());
        assert!(sink.writes < 32, "{} writes for one mask", sink.writes);
        sink.fail_flush = true;
        assert_eq!(write_texture_request(&mut sink, &Value::Null).unwrap_err(), "flush failed");
    }

    #[test]
    fn magnetization_wire_format_matches_python_fixture() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("magnetization.f64le");
        let descriptor = write_magnetization(&path, &[0.0, -1.0, 2.0, 3.5, 0.0, 1.0]).unwrap();
        assert_eq!(descriptor["schema"], MAGNETIZATION_SCHEMA);
        assert_eq!(descriptor["dtype"], "f64_le");
        assert_eq!(descriptor["count"], 6);
        assert_eq!(descriptor["byte_length"], 48);
        assert_eq!(
            descriptor["sha256"],
            "1cef371f5d4781a23649947c87fa3f3dc22885a99e8cc898449d0ae73d661eba"
        );
        let expected: Vec<u8> = [0.0f64, -1.0, 2.0, 3.5, 0.0, 1.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        assert_eq!(fs::read(path).unwrap(), expected);
    }

    #[test]
    fn invalid_magnetization_does_not_replace_existing_frame() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("magnetization.f64le");
        fs::write(&path, b"previous").unwrap();
        for values in [&[0.0, 1.0][..], &[0.0, f64::NAN, 1.0][..], &[][..]] {
            assert!(write_magnetization(&path, values).is_err());
            assert_eq!(fs::read(&path).unwrap(), b"previous");
        }
    }
}
