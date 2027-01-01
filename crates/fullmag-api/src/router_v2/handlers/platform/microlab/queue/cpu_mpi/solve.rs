//! Restricted CPU MPI solve. The reservation and solve identities are always explicit.
use super::reservations::{valid_attempt, valid_id, valid_job};
use super::valid_rank_count;
use serde::{Deserialize, Serialize};
mod model_v2;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Engine {
    Fdm,
    Fem,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BoxModel {
    schema: String,
    engine: Engine,
    cells: [u32; 3],
    spacing_m: [f64; 3],
    steps: u32,
    dt_s: f64,
    ms_a_m: f64,
    aex_j_m: f64,
    alpha: f64,
    gamma0_m_a_s: f64,
    m0: [f64; 3],
    field_a_m: [f64; 3],
    demag: bool,
}

fn between(x: f64, lo: f64, hi: f64) -> bool {
    x.is_finite() && (lo..=hi).contains(&x)
}

impl BoxModel {
    fn valid(&self) -> bool {
        let count = self
            .cells
            .iter()
            .try_fold(1u64, |n, &c| n.checked_mul(u64::from(c)));
        let limit = match self.engine {
            Engine::Fdm => 1_048_576,
            Engine::Fem => 131_072,
        };
        let norm = self.m0.iter().map(|x| x * x).sum::<f64>().sqrt();
        self.schema == "fullmag.cpu_mpi.box.v1"
            && self.cells.iter().all(|c| (1..=512).contains(c))
            && count.is_some_and(|n| n <= limit)
            && self.spacing_m.iter().all(|&x| between(x, 1e-12, 1e-3))
            && (1..=100_000).contains(&self.steps)
            && between(self.dt_s, 1e-21, 1e-9)
            && self.ms_a_m.is_finite()
            && self.ms_a_m > 0.0
            && self.ms_a_m <= 1e8
            && between(self.aex_j_m, 0.0, 1e-6)
            && between(self.alpha, 0.0, 10.0)
            && self.gamma0_m_a_s.is_finite()
            && self.gamma0_m_a_s > 0.0
            && self.gamma0_m_a_s <= 1e9
            && norm.is_finite()
            && (norm - 1.0).abs() <= 1e-10
            && self.field_a_m.iter().all(|&x| between(x, -1e9, 1e9))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Model {
    Box(BoxModel),
    Extended(model_v2::Model),
}

impl Model {
    fn valid(&self) -> bool {
        match self {
            Self::Box(model) => model.valid(),
            Self::Extended(model) => model.valid(),
        }
    }

    fn engine(&self) -> Engine {
        match self {
            Self::Box(model) => model.engine,
            Self::Extended(model) => model.engine,
        }
    }

    fn time(&self) -> f64 {
        match self {
            Self::Box(model) => model.dt_s * f64::from(model.steps),
            Self::Extended(model) => model.time(),
        }
    }

    fn steps(&self) -> u32 {
        match self {
            Self::Box(model) => model.steps,
            Self::Extended(model) => model.steps(),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Identity {
    request_id: String,
    task_id: u64,
    expected_attempt_id: String,
    expected_slurm_job_id: String,
    solve_id: String,
}

impl Identity {
    fn valid(&self) -> bool {
        valid_id(&self.request_id)
            && self.task_id > 0
            && valid_attempt(&self.expected_attempt_id)
            && valid_job(&Some(self.expected_slurm_job_id.clone()))
            && valid_id(&self.solve_id)
    }
    fn matches(&self, other: &Self) -> bool {
        self.request_id == other.request_id
            && self.task_id == other.task_id
            && self.expected_attempt_id == other.expected_attempt_id
            && self.expected_slurm_job_id == other.expected_slurm_job_id
            && self.solve_id == other.solve_id
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Solve {
    request_id: String,
    task_id: u64,
    expected_attempt_id: String,
    expected_slurm_job_id: String,
    solve_id: String,
    model: Model,
}

impl Solve {
    fn identity(&self) -> Identity {
        Identity {
            request_id: self.request_id.clone(),
            task_id: self.task_id,
            expected_attempt_id: self.expected_attempt_id.clone(),
            expected_slurm_job_id: self.expected_slurm_job_id.clone(),
            solve_id: self.solve_id.clone(),
        }
    }
    pub(in super::super) fn valid(&self) -> bool {
        self.identity().valid() && self.model.valid()
    }
    pub(in super::super) fn accepts(&self, reply: &Receipt) -> bool {
        self.valid()
            && self.identity().matches(&reply.identity())
            && self.model.engine() == reply.engine
            && reply.valid()
            && reply.summary.as_ref().is_none_or(|s| {
                s.steps == self.model.steps()
                    && (s.time_s - self.model.time()).abs()
                        <= (self.model.time() * 1e-9).max(1e-30)
            })
    }
}

impl Identity {
    pub(in super::super) fn valid_status(&self) -> bool {
        self.valid()
    }
    pub(in super::super) fn accepts(&self, reply: &Receipt) -> bool {
        self.valid() && self.matches(&reply.identity()) && reply.valid()
    }
}

// Uploads are bound to the same solve identity as the subsequent command.
// Each chunk is canonical base64 and has a fixed, bounded position.
const CHUNK_BYTES: u64 = 45_000;
const MAX_PAYLOAD_BYTES: u64 = 40 * 1_048_576;

fn valid_digest(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct StageModel {
    request_id: String,
    task_id: u64,
    expected_attempt_id: String,
    expected_slurm_job_id: String,
    solve_id: String,
    payload_sha256: String,
    payload_bytes: u64,
    offset: u64,
    data_b64: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct StageReceipt {
    request_id: String,
    task_id: u64,
    expected_attempt_id: String,
    expected_slurm_job_id: String,
    solve_id: String,
    payload_sha256: String,
    payload_bytes: u64,
    offset: u64,
    accepted_bytes: u64,
}

impl StageModel {
    fn identity(&self) -> Identity {
        Identity {
            request_id: self.request_id.clone(),
            task_id: self.task_id,
            expected_attempt_id: self.expected_attempt_id.clone(),
            expected_slurm_job_id: self.expected_slurm_job_id.clone(),
            solve_id: self.solve_id.clone(),
        }
    }

    fn chunk_len(&self) -> Option<u64> {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        if !self.identity().valid() || !valid_digest(&self.payload_sha256)
            || !(1..=MAX_PAYLOAD_BYTES).contains(&self.payload_bytes)
            || self.offset >= self.payload_bytes || self.offset % CHUNK_BYTES != 0
            || self.data_b64.len() > 60_000
        {
            return None;
        }
        let bytes = STANDARD.decode(&self.data_b64).ok()?;
        let expected = CHUNK_BYTES.min(self.payload_bytes - self.offset);
        (bytes.len() as u64 == expected && STANDARD.encode(&bytes) == self.data_b64)
            .then_some(expected)
    }

    pub(in super::super) fn valid(&self) -> bool {
        self.chunk_len().is_some()
    }

    pub(in super::super) fn accepts(&self, reply: &StageReceipt) -> bool {
        let identity = Identity {
            request_id: reply.request_id.clone(),
            task_id: reply.task_id,
            expected_attempt_id: reply.expected_attempt_id.clone(),
            expected_slurm_job_id: reply.expected_slurm_job_id.clone(),
            solve_id: reply.solve_id.clone(),
        };
        self.identity().matches(&identity)
            && self.payload_sha256 == reply.payload_sha256
            && self.payload_bytes == reply.payload_bytes
            && self.offset == reply.offset
            && self.chunk_len() == Some(reply.accepted_bytes)
    }
}

#[derive(PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Running,
    Succeeded,
    Failed,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Summary {
    steps: u32,
    time_s: f64,
    solve_seconds: f64,
    peak_rss_kib: u64,
    energy_j: f64,
    mean_m: [f64; 3],
    max_unit_error: f64,
}

fn required_summary<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Summary>, D::Error> {
    Option::<Summary>::deserialize(d)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Receipt {
    request_id: String,
    task_id: u64,
    expected_attempt_id: String,
    expected_slurm_job_id: String,
    solve_id: String,
    engine: Engine,
    state: State,
    nodes: u32,
    ranks: u32,
    #[serde(deserialize_with = "required_summary")]
    summary: Option<Summary>,
}

impl Receipt {
    fn identity(&self) -> Identity {
        Identity {
            request_id: self.request_id.clone(),
            task_id: self.task_id,
            expected_attempt_id: self.expected_attempt_id.clone(),
            expected_slurm_job_id: self.expected_slurm_job_id.clone(),
            solve_id: self.solve_id.clone(),
        }
    }
    fn valid(&self) -> bool {
        self.identity().valid()
            && valid_rank_count(self.nodes, self.ranks)
            && ((self.state == State::Succeeded) == self.summary.is_some())
            && self.summary.as_ref().is_none_or(|s| {
                (1..=100_000).contains(&s.steps)
                    && s.time_s.is_finite()
                    && s.time_s > 0.0
                    && s.solve_seconds.is_finite()
                    && s.solve_seconds >= 0.0
                    && s.peak_rss_kib > 0
                    && s.energy_j.is_finite()
                    && s.mean_m.iter().all(|&x| between(x, -1.000001, 1.000001))
                    && s.max_unit_error.is_finite()
                    && s.max_unit_error >= 0.0
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{compatible, Command, Reply};
    use serde_json::{json, Value};

    fn request() -> Value {
        json!({
            "operation":"solve_cpu_mpi", "request_id":"9ed25cb0-eda3-45a1-88c9-eab60fa246b7",
            "task_id":17, "expected_attempt_id":"attempt_1", "expected_slurm_job_id":"1234",
            "solve_id":"190b68ad-9a58-4e8d-a47c-6eaa9b96fb74",
            "model":{"schema":"fullmag.cpu_mpi.box.v1", "engine":"fdm", "cells":[8,4,2],
                "spacing_m":[5e-9,5e-9,5e-9], "steps":10, "dt_s":1e-13, "ms_a_m":800000.,
                "aex_j_m":1.3e-11, "alpha":0.5, "gamma0_m_a_s":221100., "m0":[1.,0.,0.],
                "field_a_m":[0.,0.,1000.], "demag":true}
        })
    }

    fn reply() -> Value {
        json!({
            "operation":"solve_cpu_mpi", "request_id":"9ed25cb0-eda3-45a1-88c9-eab60fa246b7",
            "task_id":17, "expected_attempt_id":"attempt_1", "expected_slurm_job_id":"1234",
            "solve_id":"190b68ad-9a58-4e8d-a47c-6eaa9b96fb74", "engine":"fdm", "state":"succeeded",
            "nodes":2, "ranks":4, "summary":{"steps":10, "time_s":1e-12, "solve_seconds":0.3,
                "peak_rss_kib":12345, "energy_j":-1e-20, "mean_m":[1.,0.,0.], "max_unit_error":1e-15}
        })
    }

    #[test]
    fn validates_solve_and_status_identity_and_result() {
        let cmd: Command = serde_json::from_value(request()).unwrap();
        let Command::SolveCpuMpi(ref solve) = cmd else {
            panic!("wrong operation")
        };
        assert!(solve.valid());
        let result: Reply = serde_json::from_value(reply()).unwrap();
        assert!(compatible(&cmd, &result, "user"));
        for (path, value) in [
            ("/solve_id", json!("d69e1e9d-9e45-48db-9ef7-066c7f5a67ba")),
            ("/expected_slurm_job_id", json!("1235")),
            ("/engine", json!("fem")),
            ("/summary/steps", json!(11)),
            ("/summary/time_s", json!(1e-10)),
            ("/ranks", json!(3)),
            ("/state", json!("running")),
        ] {
            let mut changed = reply();
            *changed.pointer_mut(path).unwrap() = value;
            let result: Reply = serde_json::from_value(changed).unwrap();
            assert!(!compatible(&cmd, &result, "user"), "{path}");
        }
        let mut status = request();
        status.as_object_mut().unwrap().remove("model");
        status["operation"] = json!("status_cpu_mpi_solve");
        let cmd: Command = serde_json::from_value(status).unwrap();
        let mut result = reply();
        result["operation"] = json!("status_cpu_mpi_solve");
        result["state"] = json!("running");
        result["summary"] = Value::Null;
        assert!(compatible(
            &cmd,
            &serde_json::from_value(result).unwrap(),
            "user"
        ));
    }

    #[test]
    fn rejects_invalid_models_and_unknown_fields() {
        for (path, value) in [
            ("/model/cells", json!([512, 512, 512])),
            ("/model/cells", json!([0, 2, 2])),
            ("/model/spacing_m/0", json!(1e-13)),
            ("/model/steps", json!(100001)),
            ("/model/dt_s", json!(0.0)),
            ("/model/ms_a_m", json!(0.0)),
            ("/model/alpha", json!(-0.1)),
            ("/model/gamma0_m_a_s", json!(0.0)),
            ("/model/m0", json!([0., 0., 0.])),
            ("/model/field_a_m/0", json!(1e10)),
            ("/expected_slurm_job_id", json!("0")),
            ("/solve_id", json!("bad")),
        ] {
            let mut value0 = request();
            *value0.pointer_mut(path).unwrap() = value;
            let Command::SolveCpuMpi(solve) = serde_json::from_value(value0).unwrap() else {
                panic!()
            };
            assert!(!solve.valid(), "{path}");
        }
        let mut extra = request();
        extra["model"]["script"] = json!("anything");
        assert!(serde_json::from_value::<Command>(extra).is_err());
        let mut missing = reply();
        missing.as_object_mut().unwrap().remove("summary");
        assert!(serde_json::from_value::<Reply>(missing).is_err());
    }

    #[test]
    fn solve_status_accepts_only_supported_node_and_rank_pairs() {
        let solve: Command = serde_json::from_value(request()).unwrap();
        let mut status = request();
        status.as_object_mut().unwrap().remove("model");
        status["operation"] = json!("status_cpu_mpi_solve");
        let status: Command = serde_json::from_value(status).unwrap();
        for nodes in 0u32..=16 {
            for ranks in 0u32..=32 {
                let allowed = (1..=15).contains(&nodes) && ranks == nodes
                    || matches!((nodes, ranks), (2, 4) | (3, 6));
                for (command, operation) in [
                    (&solve, "solve_cpu_mpi"),
                    (&status, "status_cpu_mpi_solve"),
                ] {
                    let mut value = reply();
                    value["operation"] = json!(operation);
                    value["nodes"] = json!(nodes);
                    value["ranks"] = json!(ranks);
                    let response: Reply = serde_json::from_value(value).unwrap();
                    assert_eq!(
                        compatible(command, &response, "user"),
                        allowed,
                        "{operation}: {nodes} nodes, {ranks} ranks"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod spatial_tests {
    use super::*;
    use serde_json::{json, Value};

    fn model(engine: &str) -> Value {
        let fdm = engine == "fdm";
        json!({
            "schema":"fullmag.cpu_mpi.model.v2", "engine":engine, "integrator":"rk45",
            "cells":if fdm { json!([8,4,2]) } else { json!([0,0,0]) },
            "spacing_m":if fdm { json!([5e-9,5e-9,5e-9]) } else { json!([0,0,0]) },
            "steps":10, "dt_s":1e-13, "alpha":0.5, "gamma0_m_a_s":221100.,
            "field_a_m":[0.,0.,1000.], "demag":true, "atol":1e-6, "rtol":1e-4,
            "dt_min":1e-15, "dt_max":1e-12, "safety":0.9, "growth_limit":2.,
            "shrink_limit":0.2, "nvertices":if fdm { 0 } else { 4 },
            "ntets":if fdm { 0 } else { 1 }, "payload_sha256":"a".repeat(64),
            "payload_bytes":if fdm { 40*64 } else { 48*5 }
        })
    }

    #[test]
    fn spatial_descriptors_validate_geometry_controls_and_content_identity() {
        for engine in ["fdm", "fem"] {
            let input = model(engine);
            assert!(serde_json::from_value::<Model>(input.clone()).unwrap().valid());
            for (key, value) in [
                ("payload_bytes", json!(1)), ("payload_sha256", json!("A".repeat(64))),
                ("dt_min", json!(1e-12)), ("safety", json!(1.1)),
                ("growth_limit", json!(1)), ("shrink_limit", json!(0)),
            ] {
                let mut changed = input.clone();
                changed[key] = value;
                assert!(!serde_json::from_value::<Model>(changed).unwrap().valid(), "{key}");
            }
            let mut rk4 = input.clone();
            rk4["integrator"] = json!("rk4");
            assert!(!serde_json::from_value::<Model>(rk4.clone()).unwrap().valid());
            for key in ["atol", "rtol", "dt_min", "dt_max", "safety", "growth_limit", "shrink_limit"] {
                rk4[key] = json!(0);
            }
            assert!(serde_json::from_value::<Model>(rk4).unwrap().valid());
        }
    }

    #[test]
    fn stage_receipts_bind_identity_and_exact_chunk() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let request = json!({
            "request_id":"9ed25cb0-eda3-45a1-88c9-eab60fa246b7", "task_id":17,
            "expected_attempt_id":"attempt_1", "expected_slurm_job_id":"1234",
            "solve_id":"190b68ad-9a58-4e8d-a47c-6eaa9b96fb74",
            "payload_sha256":"a".repeat(64), "payload_bytes":45003, "offset":45000,
            "data_b64":STANDARD.encode([1,2,3])
        });
        let stage: StageModel = serde_json::from_value(request.clone()).unwrap();
        assert!(stage.valid());
        let mut response = request.clone();
        response.as_object_mut().unwrap().remove("data_b64");
        response["accepted_bytes"] = json!(3);
        assert!(stage.accepts(&serde_json::from_value(response.clone()).unwrap()));
        response["task_id"] = json!(18);
        assert!(!stage.accepts(&serde_json::from_value(response).unwrap()));
        for (key, value) in [("offset", json!(1)), ("data_b64", json!("AA==")),
                             ("payload_sha256", json!("0")), ("payload_bytes", json!(0))] {
            let mut bad = request.clone();
            bad[key] = value;
            assert!(!serde_json::from_value::<StageModel>(bad).unwrap().valid(), "{key}");
        }
    }
}
