//! CPU MPI sizing and explicit resource reservations are separate from solver dispatch.
pub(super) mod reservations;
pub(super) mod solve;
use super::Partition;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    PcssRunner,
    PcssReserved,
    PcssPerCompute,
    Headless,
    #[serde(rename = "remote-controlled")]
    RemoteControlled,
    Remote,
    Pool,
}

// The field order is canonical for the wire digest (sorted ASCII keys).
#[derive(PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Allocation {
    fabric: String,
    memory_mib_per_node: u32,
    nodes: u32,
    ranks_per_node: u32,
    schema: String,
    threads_per_rank: u32,
}

#[derive(PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    mode: Mode,
    project_id: Option<u64>,
    partition: Partition,
    #[serde(default)]
    num_gpus: u32,
    allocation: Allocation,
    #[serde(default = "one")]
    max_workers: u32,
}

fn one() -> u32 {
    1
}

fn valid_topology(nodes: u32, ranks_per_node: u32) -> bool {
    (1..=15).contains(&nodes)
        && (ranks_per_node == 1 || (matches!(nodes, 2 | 3) && ranks_per_node == 2))
}

fn valid_rank_count(nodes: u32, ranks: u32) -> bool {
    nodes != 0 && ranks % nodes == 0 && valid_topology(nodes, ranks / nodes)
}

#[derive(PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Budget {
    ranks: u32,
    solver_cpus: u32,
    allocated_cpus: u32,
    allocated_cpus_per_node: u32,
    memory_mib: u32,
    slurm_cpus_per_task: u32,
    concurrent_nodes: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Response {
    mode: Mode,
    project_id: Option<u64>,
    partition: Partition,
    allocation: Allocation,
    allocation_sha256: String,
    max_workers: u32,
    budget: Budget,
    can_submit: bool,
    reasons: Vec<String>,
}

impl Request {
    fn budget(&self) -> Option<Budget> {
        let a = &self.allocation;
        let (max_cpus, max_gib) = if self.mode == Mode::Remote {
            (48, 700)
        } else {
            (128, 1024)
        };
        if self.num_gpus != 0
            || self.partition == Partition::Proxima
            || self.project_id == Some(0)
            || (self.project_id.is_none() && !matches!(self.mode, Mode::PcssRunner | Mode::PcssReserved | Mode::PcssPerCompute))
            || !(1..=32).contains(&self.max_workers)
            || (self.max_workers != 1 && self.mode != Mode::Pool)
            || a.schema != "fullmag.microlab.cpu_mpi.v1"
            || a.fabric != "infiniband_required"
            || !valid_topology(a.nodes, a.ranks_per_node)
            || !(1..=128).contains(&a.threads_per_rank)
            || !(24 * 1024..=max_gib * 1024).contains(&a.memory_mib_per_node)
            || a.memory_mib_per_node % 1024 != 0
        {
            return None;
        }
        // Every operand is bounded before multiplication, including pool fan-out.
        let solver = a.ranks_per_node * a.threads_per_rank;
        let reserved = solver + 4;
        if !(10..=max_cpus).contains(&reserved) {
            return None;
        }
        Some(Budget {
            ranks: a.nodes * a.ranks_per_node,
            solver_cpus: a.nodes * solver,
            allocated_cpus: a.nodes * reserved,
            allocated_cpus_per_node: reserved,
            memory_mib: a.nodes * a.memory_mib_per_node,
            slurm_cpus_per_task: reserved / a.ranks_per_node,
            concurrent_nodes: a.nodes * self.max_workers,
        })
    }

    pub(super) fn valid(&self) -> bool {
        self.budget().is_some()
    }

    pub(super) fn accepts(&self, reply: &Response) -> bool {
        let Some(budget) = self.budget() else {
            return false;
        };
        let Ok(bytes) = serde_json::to_vec(&self.allocation) else {
            return false;
        };
        self.mode == reply.mode
            && self.project_id == reply.project_id
            && self.partition == reply.partition
            && self.max_workers == reply.max_workers
            && self.allocation == reply.allocation
            && reply.allocation_sha256 == format!("{:x}", Sha256::digest(bytes))
            && budget == reply.budget
            && !reply.can_submit
            && reply.reasons == ["MPI_RUNTIME_UNQUALIFIED"]
    }
}

#[cfg(test)]
mod tests {
    use super::super::{compatible, Command, Reply};
    use serde_json::{json, Value};

    const TWO: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/specs/fixtures/microlab/cpu_mpi_2x2.json"
    ));
    const THREE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/specs/fixtures/microlab/cpu_mpi_3x2.json"
    ));

    #[test]
    fn sizing_matches_microlab_and_rejects_modified_plans() {
        for fixture in [TWO, THREE] {
            let v: Value = serde_json::from_str(fixture).unwrap();
            let request: Command = serde_json::from_value(v["request"].clone()).unwrap();
            let reply: Reply = serde_json::from_value(v["reply"].clone()).unwrap();
            assert!(compatible(&request, &reply, "user"));
            assert_eq!(serde_json::to_value(&request).unwrap(), v["request"]);
            assert_eq!(serde_json::to_value(&reply).unwrap(), v["reply"]);
            for (field, value) in [
                ("/can_submit", json!(true)),
                ("/budget/allocated_cpus", json!(16)),
                ("/allocation_sha256", json!("stale")),
                ("/allocation/fabric", json!("auto")),
                ("/mode", json!("remote")),
                ("/project_id", json!(2)),
                ("/reasons", json!([])),
            ] {
                let mut changed = v["reply"].clone();
                *changed.pointer_mut(field).unwrap() = value;
                let reply: Reply = serde_json::from_value(changed).unwrap();
                assert!(!compatible(&request, &reply, "user"));
            }
            assert!(!compatible(
                &request,
                &Reply::Enqueue { ids: vec![1] },
                "user"
            ));
        }
    }

    #[test]
    fn reject_invalid_shape_before_forwarding_and_keep_single_host_compatible() {
        let v: Value = serde_json::from_str(TWO).unwrap();
        for (field, value) in [
            ("/allocation/nodes", json!(16)),
            ("/allocation/schema", json!("v2")),
            ("/allocation/threads_per_rank", json!(u32::MAX)),
            ("/allocation/memory_mib_per_node", json!(24577)),
            ("/partition", json!("proxima")),
            ("/num_gpus", json!(1)),
            ("/max_workers", json!(2)),
        ] {
            let mut changed = v["request"].clone();
            *changed.pointer_mut(field).unwrap() = value;
            let Command::PlanCpuMpi(request) = serde_json::from_value(changed).unwrap() else {
                panic!("unexpected queue command");
            };
            assert!(!request.valid());
        }
        let mut changed = v["request"].clone();
        changed["allocation"]["extra_args"] = json!("--mpi=none");
        assert!(serde_json::from_value::<Command>(changed).is_err());
        let old = json!({"operation":"catalog"});
        let cmd: Command = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(cmd).unwrap(), old);
    }

    #[test]
    fn all_modes_accept_only_supported_layouts_and_exact_budgets() {
        use sha2::{Digest, Sha256};
        let fixture: Value = serde_json::from_str(TWO).unwrap();
        for mode in [
            "pcss_runner",
            "pcss_per_compute",
            "pcss_reserved",
            "headless",
            "remote-controlled",
            "remote",
            "pool",
        ] {
            for (nodes, ranks_per_node) in (1..=15).map(|n| (n, 1)).chain([(2, 2), (3, 2)]) {
                let mut value = fixture["request"].clone();
                value["mode"] = json!(mode);
                value["project_id"] = if mode == "pcss_runner" {
                    Value::Null
                } else {
                    json!(42)
                };
                value["max_workers"] = json!(if mode == "pool" { 2 } else { 1 });
                value["allocation"]["nodes"] = json!(nodes);
                value["allocation"]["ranks_per_node"] = json!(ranks_per_node);
                let cmd: Command = serde_json::from_value(value.clone()).unwrap();
                let Command::PlanCpuMpi(ref request) = cmd else {
                    panic!("wrong command")
                };
                let budget = request.budget().expect("supported layout");
                assert_eq!(budget.ranks, nodes * ranks_per_node);
                assert_eq!(budget.concurrent_nodes, nodes * request.max_workers);
                assert_eq!(budget.allocated_cpus, nodes * (ranks_per_node * 8 + 4));
                let digest = format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(&request.allocation).unwrap())
                );
                let mut result = fixture["reply"].clone();
                for key in ["mode", "project_id", "max_workers", "allocation"] {
                    result[key] = value[key].clone();
                }
                result["allocation_sha256"] = json!(digest);
                result["budget"] = serde_json::to_value(budget).unwrap();
                let reply: Reply = serde_json::from_value(result).unwrap();
                assert!(
                    compatible(&cmd, &reply, "user"),
                    "{mode} {nodes}x{ranks_per_node}"
                );
            }
        }
        for (nodes, ranks) in [
            (0, 1),
            (16, 1),
            (1, 2),
            (5, 2),
            (10, 2),
            (15, 2),
            (2, 3),
            (3, 3),
            (10, 0),
        ] {
            let mut value = fixture["request"].clone();
            value["allocation"]["nodes"] = json!(nodes);
            value["allocation"]["ranks_per_node"] = json!(ranks);
            let Command::PlanCpuMpi(request) = serde_json::from_value(value).unwrap() else {
                panic!()
            };
            assert!(!request.valid(), "{nodes}x{ranks}");
        }
    }
}
