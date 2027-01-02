use super::Request;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Reserve {
    request_id: String,
    duration_minutes: u32,
    spec: Request,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Release {
    request_id: String,
    task_id: u64,
    expected_attempt_id: String,
    expected_slurm_job_id: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Checkout {
    commit: String,
    release: String,
    sif_sha256: String,
}

impl Checkout {
    fn valid(&self) -> bool {
        fn hex(value: &str, len: usize) -> bool {
            value.len() == len
                && value
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        }
        hex(&self.commit, 40)
            && hex(&self.sif_sha256, 64)
            && self
                .release
                .strip_prefix(&self.commit[..12])
                .and_then(|suffix| suffix.strip_prefix('-'))
                .is_some_and(|suffix| hex(suffix, 20))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Task {
    task_id: u64,
    attempt_id: String,
    slurm_job_id: Option<String>,
    status: String,
    control_host: Option<String>,
    allocated_hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fullmag_checkout: Option<Checkout>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Receipt {
    request_id: String,
    duration_minutes: u32,
    spec: Request,
    allocation_sha256: String,
    can_submit: bool,
    reservations: Vec<Task>,
}

pub(in super::super) fn valid_id(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|id| !id.is_nil() && id.to_string() == value)
}

pub(super) fn valid_attempt(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}

pub(super) fn valid_job(job: &Option<String>) -> bool {
    job.as_deref().is_none_or(|s| {
        (1..=19).contains(&s.len()) && !s.starts_with('0') && s.bytes().all(|c| c.is_ascii_digit())
    })
}

impl Reserve {
    pub(in super::super) fn valid(&self) -> bool {
        valid_id(&self.request_id)
            && (1..=10080).contains(&self.duration_minutes)
            && self.spec.valid()
    }

    pub(in super::super) fn accepts(&self, reply: &Receipt) -> bool {
        self.valid()
            && self.spec == reply.spec
            && self.duration_minutes == reply.duration_minutes
            && reply.matches(&self.request_id)
    }
}

impl Release {
    pub(in super::super) fn valid(&self) -> bool {
        valid_id(&self.request_id)
            && self.task_id > 0
            && valid_attempt(&self.expected_attempt_id)
            && valid_job(&self.expected_slurm_job_id)
    }

    pub(in super::super) fn accepts(&self, reply: &Receipt) -> bool {
        self.valid()
            && reply.matches(&self.request_id)
            && reply.reservations.iter().any(|r| {
                r.task_id == self.task_id
                    && r.attempt_id == self.expected_attempt_id
                    && r.slurm_job_id == self.expected_slurm_job_id
            })
    }
}

impl Task {
    fn valid(&self, nodes: usize) -> bool {
        if self.task_id == 0
            || !valid_attempt(&self.attempt_id)
            || !valid_job(&self.slurm_job_id)
            || !valid_attempt(&self.status)
            || self
                .fullmag_checkout
                .as_ref()
                .is_some_and(|checkout| !checkout.valid())
        {
            return false;
        }
        let Some(control) = &self.control_host else {
            // RUNNING in Slurm may precede the host acknowledgement.
            return self.allocated_hosts.is_empty();
        };
        let mut names = BTreeSet::new();
        self.slurm_job_id.is_some()
            && self.allocated_hosts.len() == nodes
            && self.allocated_hosts.contains(control)
            && self.allocated_hosts.iter().all(|s| {
                (1..=253).contains(&s.len())
                    && s.as_bytes()[0].is_ascii_alphanumeric()
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
                    && names.insert(s.split('.').next().unwrap_or_default().to_ascii_lowercase())
            })
    }
}

impl Receipt {
    pub(in super::super) fn matches(&self, id: &str) -> bool {
        let Ok(allocation) = serde_json::to_vec(&self.spec.allocation) else {
            return false;
        };
        let mut tasks = BTreeSet::new();
        let mut jobs = BTreeSet::new();
        self.request_id == id
            && valid_id(id)
            && !self.can_submit
            && (1..=10080).contains(&self.duration_minutes)
            && self.spec.valid()
            && self.allocation_sha256 == format!("{:x}", Sha256::digest(allocation))
            && self.reservations.len() == self.spec.max_workers as usize
            && self.reservations.iter().all(|r| {
                r.valid(self.spec.allocation.nodes as usize)
                    && tasks.insert(r.task_id)
                    && r.slurm_job_id.as_ref().is_none_or(|job| jobs.insert(job))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{compatible, Command, Reply};
    use serde_json::{json, Value};

    #[test]
    fn checkout_provenance_is_optional_and_validated() {
        let fixture: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/specs/fixtures/microlab/cpu_mpi_reservation.json"
        )))
        .unwrap();
        let request: Command = serde_json::from_value(fixture["request"].clone()).unwrap();
        let mut reply = fixture["reply"].clone();
        let checkout = json!({"commit": "a".repeat(40),
            "release": format!("{}-{}", "a".repeat(12), "b".repeat(20)), "sif_sha256": "c".repeat(64)});
        reply["reservations"][0]["fullmag_checkout"] = checkout.clone();
        assert!(compatible(
            &request,
            &serde_json::from_value(reply.clone()).unwrap(),
            "user"
        ));
        reply["reservations"][0]["fullmag_checkout"]["release"] =
            json!("d".repeat(12) + "-" + &"b".repeat(20));
        assert!(!compatible(
            &request,
            &serde_json::from_value(reply).unwrap(),
            "user"
        ));
    }

    #[test]
    fn one_reservation_per_worker_bound_to_attempt_and_placement() {
        let fixture: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/specs/fixtures/microlab/cpu_mpi_reservation.json"
        )))
        .unwrap();
        let request: Command = serde_json::from_value(fixture["request"].clone()).unwrap();
        let reply: Reply = serde_json::from_value(fixture["reply"].clone()).unwrap();
        assert!(compatible(&request, &reply, "user"));
        assert_eq!(serde_json::to_value(&request).unwrap(), fixture["request"]);
        for (field, value) in [
            ("/reservations/0/control_host", json!("outsider")),
            ("/reservations/0/allocated_hosts/0", json!("node02.local")),
            ("/reservations/0/slurm_job_id", Value::Null),
            ("/reservations/0/attempt_id", json!("")),
            ("/duration_minutes", json!(5)),
            ("/spec/mode", json!("headless")),
            ("/allocation_sha256", json!("other")),
            ("/request_id", json!("wrong")),
            ("/can_submit", json!(true)),
            ("/reservations", json!([])),
        ] {
            let mut changed = fixture["reply"].clone();
            *changed.pointer_mut(field).unwrap() = value;
            let response = serde_json::from_value(changed).unwrap();
            assert!(!compatible(&request, &response, "user"), "{field}");
        }
        let id = &fixture["request"]["request_id"];
        for action in ["status_cpu_mpi", "release_cpu_mpi"] {
            let mut changed = fixture["reply"].clone();
            changed["operation"] = json!(action);
            let response = serde_json::from_value(changed).unwrap();
            let mut value = json!({"operation": action, "request_id": id});
            if action == "release_cpu_mpi" {
                value["task_id"] = json!(17);
                value["expected_attempt_id"] =
                    fixture["reply"]["reservations"][0]["attempt_id"].clone();
                value["expected_slurm_job_id"] = json!("1234");
            }
            assert!(compatible(
                &serde_json::from_value(value.clone()).unwrap(),
                &response,
                "user"
            ));
            if action == "release_cpu_mpi" {
                value["expected_slurm_job_id"] = json!("987");
                assert!(!compatible(
                    &serde_json::from_value(value).unwrap(),
                    &response,
                    "user"
                ));
            }
        }
    }

    #[test]
    fn placement_requires_every_distinct_host_for_large_allocations() {
        let hosts: Vec<String> = (1..=15).map(|i| format!("node{i:02}")).collect();
        let value = json!({"task_id": 17, "attempt_id": "attempt_1", "slurm_job_id": "1234",
            "status": "RUNNING", "control_host": hosts[0], "allocated_hosts": hosts});
        let task: super::Task = serde_json::from_value(value.clone()).unwrap();
        assert!(task.valid(15));
        assert!(!task.valid(10));
        let mut duplicate = value.clone();
        duplicate["allocated_hosts"][14] = json!("node01.example");
        let task: super::Task = serde_json::from_value(duplicate).unwrap();
        assert!(!task.valid(15));
        let mut missing = value;
        missing["allocated_hosts"].as_array_mut().unwrap().pop();
        let task: super::Task = serde_json::from_value(missing).unwrap();
        assert!(!task.valid(15));
    }
}
