//! Supervised, sequential Python process for one live texture subscription.
//! Private files carry large frames. A bounded acknowledgement controls reuse.
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use serde_json::{json, Value};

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

    pub(crate) fn run(
        &mut self,
        input: Value,
        checkpoint: Option<Value>,
        analysis_id: &str,
        sequence: u64,
        cancelled: impl Fn() -> bool,
    ) -> Result<Value, String> {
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
        let request = File::create(request_path).map_err(|e| e.to_string())?;
        serde_json::to_writer(request, &json!({
            "snapshot": input, "state": checkpoint, "analysis_id": analysis_id, "sequence": sequence
        })).map_err(|e| e.to_string())?;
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
        serde_json::from_reader(File::open(output_path).map_err(|e| e.to_string())?)
            .map_err(|e| format!("Invalid live texture worker response: {e}"))
    }
}

impl Drop for LiveTextureProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
