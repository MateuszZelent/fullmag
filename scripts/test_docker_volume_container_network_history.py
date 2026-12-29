"""Offline checks for a retained same-store container recovery."""
import hashlib
import json
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from docker_build_control import BuildControlError, canonical
import docker_volume_container_network_history as history


class ContainerNetworkHistoryTests(unittest.TestCase):
    def fixture(self):
        uid = "49f13636-f574-42fc-a5c3-af1f38d245f5"
        old, failed = "a"*32, "b"*32
        project, volume, engine = "fullmag-master", "volume", "engine"
        source = "/project"
        identity = dict(source_root=source, project_id="project", worktree_id="tree", checkout_kind="worktree")
        control = SimpleNamespace(project=project, volume=volume, identity=identity, namespace="")
        compose = {"name": project, "services": {"backend": {}, "frontend": {}},
                   "networks": {"fullmag": {"name": "network"}}}
        docs = {}
        def put(path, obj):
            raw = canonical(obj) + b"\n"
            docs[path] = raw
            return hashlib.sha256(raw).hexdigest()
        def canonsha(obj): return hashlib.sha256(canonical(obj)).hexdigest()
        root = "runtime-services/container-recovery/" + uid + "/"
        oldroot = "development/attempts/" + old + "/"
        ids = ["1"*64, "2"*64]
        image = "sha256:" + "3"*64
        raw_paths = dict(owner="runtime-control/runtime-services/OWNER.json",
                         process_receipt="runtime-control/runtime-service/process-tree.json",
                         launch="runtime-control/runtime-services/LAUNCH.json",
                         config="runtime-control/runtime-service/docker-all.json")
        pins = {}
        for key, path in raw_paths.items():
            pins[key + "_sha256"] = put(path, {"original": key})
        prior_compose = {"name": project, "networks": {"fullmag": {"name": "network"}}}
        put(oldroot+"compose.json", prior_compose)
        previous = dict(schema="fullmag.docker-build-operation.v1", phase="development", state="succeeded",
                        attempt=old, compose_project=project, control_volume=volume, config_sha256=canonsha(prior_compose),
                        backend_container=ids[0], frontend_container=ids[1],
                        state_root="/state", inputs={"source_root":source,"image_id":image})
        oldsha = put(oldroot+"terminal.json", previous)
        docs["development/current.json"] = docs["development/verified.json"] = docs[oldroot+"terminal.json"]
        put("backend/runtime-provenance.json", {"schema":"fullmag.docker-all-image.v1", "state":"succeeded"})
        proof = dict(schema="proof", docker_engine_id_sha256=hashlib.sha256(engine.encode()).hexdigest(),
                     raw_records={key:dict(path=path, sha256=pins[key+"_sha256"],
                       raw_utf8=docs[path].decode()) for key,path in raw_paths.items()})
        proofsha = put(root+"abrupt-stop-proof.json", proof)
        auth = dict(schema_version="fullmag.docker-container-recovery-operator-authorization.v2",
                    request_id=uid, source_root=source, compose_project=project, development_attempt=old,
                    compose_config_sha256=canonsha(prior_compose), backend_container_id=ids[0],
                    frontend_container_id=ids[1], old_image_id=image,
                    abrupt_stop_proof=root+"abrupt-stop-proof.json", abrupt_stop_proof_sha256=proofsha, **pins)
        authsha = put(root+"operator.json", auth)
        manifest = dict(schema="fullmag.docker-container-recovery-manifest.v1", request_id=uid,
                        compose_project=project, source_root=source,
                        docker_engine_id_sha256=hashlib.sha256(engine.encode()).hexdigest(),
                        prior_ready_owner_proof_sha256=proofsha)
        mansha = put(root+"manifest.json", manifest)
        att = dict(schema_version="docker_namespace_teardown_attestation.v1", result="authoritative_teardown",
                   manifest_sha256=mansha, docker_engine_id_sha256=hashlib.sha256(engine.encode()).hexdigest())
        req = dict(schema_version="runtime_service_container_recovery_request.v1", request_id=uid,
                   docker_manifest_sha256=mansha)
        reqsha = put(root+"request.json", req)
        att["request_sha256"] = reqsha
        attsha = put(root+"attestation.json", att)
        authnative = dict(schema_version="fullmag.docker-container-recovery-authorization.v1", request_id=uid,
                          compose_project=project, source_root=source, backend_container_id=ids[0],
                          frontend_container_id=ids[1], old_image_id=image,
                          config_sha256=pins["config_sha256"], owner_sha256=pins["owner_sha256"],
                          launch_sha256=pins["launch_sha256"], prior_stop_journal_sha256=proofsha,
                          native_request_path="/opt/fullmag/control/"+root+"request.json",
                          attestation_path="/opt/fullmag/control/"+root+"attestation.json",
                          manifest_path="/opt/fullmag/control/"+root+"manifest.json",
                          manifest_sha256=mansha, operator_authorization_sha256=authsha,
                          attestation_sha256=attsha, native_request_sha256=reqsha)
        native_sha = put(root+"authorization.json", authnative)
        base = dict(schema="fullmag.docker-container-recovery-transition.v1", request_id=uid,
                    manifest_sha256=mansha, request_sha256=reqsha, network_name="network", old_container_ids=ids)
        psha=put(root+"prepared.json", dict(base, state="prepared-before-removal",old_image_id=image,
                                          stop_journal_sha256=proofsha, process_receipt_sha256=pins["process_receipt_sha256"],
                                          owner_sha256=pins["owner_sha256"], config_sha256=pins["config_sha256"],
                                          launch_sha256=pins["launch_sha256"]))
        absence_sha=put(root+"absence.json",dict(base,state="old-containers-absent",network_state="empty",
                                               prepared_sha256=psha))
        original = dict(schema="fullmag.docker-build-operation.v1", phase="development",
                        state="outcome-unknown-resources-retained", attempt=failed,
                        compose_project=project, control_volume=volume, state_root="/state",
                        inputs={"source_root":source,"image_id":image,
                                "container_recovery":{"authorization_sha256":authsha,"old_container_ids":ids,
                                  "old_image_id":image,"prior_ready_owner_proof_sha256":proofsha,
                                  "stop_journal_sha256":proofsha}},
                        container_recovery=dict(schema="fullmag.container-recovery.v1", request_id=uid,
                            authorization_sha256=native_sha, attestation_sha256=attsha, manifest_sha256=mansha,
                            request_sha256=reqsha,stop_journal_sha256=proofsha,removed_container_ids=ids),
                        recovery_absence_sha256=absence_sha, recovery_prepared_sha256=psha,
                        recovery_manifest_sha256=mansha, recovery_request_sha256=reqsha,
                        error="Network network Removing\nNetwork network Removed\nfailed to create network")
        # Native authorization and proof validators are covered by their own suites.
        args=dict(request_id=uid,failed_attempt=failed,original=original,
                  publications={"development/current.json":docs["development/current.json"],
                     "development/verified.json":docs["development/verified.json"],
                     "development/attempts/"+failed+"/terminal.json":None,
                     **{p:docs[p] for p in raw_paths.values()},
                     "backend/runtime-provenance.json":docs["backend/runtime-provenance.json"]},
                  attempts=[(old,"d"),(failed,"d")],engine_id=engine,compose=compose,network_name="network")
        docs["development/attempts/"+failed+"/receipt.json"] = canonical(original)+b"\n"
        docs["development/attempts/"+failed+"/compose.json"] = canonical(compose)+b"\n"
        return control, docs, args

    def run_history(self, control, docs, args):
        def read(_control, path, optional=False):
            if optional: return docs.get(path)
            if path not in docs: raise BuildControlError("missing")
            return docs[path]
        with patch.object(history, "read_raw", side_effect=read), \
             patch("docker_volume_container_recovery.validate_abrupt_stop_proof"), \
             patch("docker_volume_container_recovery.validate_request", side_effect=lambda value: value), \
             patch("docker_volume_container_recovery._assert_request_matches_abrupt_retained_pins"):
            return history.validate_container_recovery_history(control, **args)

    def test_retains_exact_chain_and_prior_pointers(self):
        c, docs, args = self.fixture()
        result = self.run_history(c, docs, args)
        self.assertEqual(result["schema"], "fullmag.docker-container-recovery-network-failure-history.v1")
        self.assertEqual(result["historical_network_state"], "empty")
        self.assertTrue(result["network_absence_confirmed"])
        self.assertNotIn("development/attempts/" + args["failed_attempt"] + "/terminal.json",
                         result["retained_records"])
        self.assertEqual(result["retained_records"]["development/current.json"],
                         hashlib.sha256(docs["development/current.json"]).hexdigest())

    def test_refuses_changed_owner_or_authorization_or_network(self):
        for suffix in ("runtime-control/runtime-services/OWNER.json", "/operator.json", "/absence.json",
                       "/manifest.json", "development/verified.json"):
            with self.subTest(suffix=suffix):
                c, docs, args = self.fixture()
                path = next(p for p in docs if p.endswith(suffix))
                docs[path] += b" "
                if path in args["publications"]: args["publications"][path] = docs[path]
                with self.assertRaises(BuildControlError): self.run_history(c, docs, args)

    def test_refuses_other_engine_network_or_attempt(self):
        for key,value in (("engine_id","other"),("network_name","other"),("request_id","not-a-uuid"),
                          ("attempts",[("c"*32,"d"),("b"*32,"d")])):
            with self.subTest(key=key):
                c, docs, args = self.fixture()
                args[key] = value
                with self.assertRaises(BuildControlError): self.run_history(c, docs, args)

    def test_refuses_unconfirmed_or_foreign_network_removal(self):
        for error in ("failed to create network", "Network foreign Removing\nNetwork foreign Removed",
                      "Network network Removing\nNetwork network Creating"):
            with self.subTest(error=error):
                c, docs, args = self.fixture()
                args["original"]["error"] = error
                with self.assertRaisesRegex(BuildControlError, "removal"):
                    self.run_history(c, docs, args)

    def test_refuses_duplicate_json_keys(self):
        c, docs, args = self.fixture()
        path = next(p for p in docs if p.endswith("/manifest.json"))
        docs[path] = b'{"schema":"first","schema":"second"}'
        with self.assertRaisesRegex(BuildControlError, "duplicate"):
            self.run_history(c, docs, args)

    def test_refuses_unconfirmed_network_or_replaced_current(self):
        c, docs, args = self.fixture()
        args["publications"]["development/current.json"] = b"{}"
        with self.assertRaises(BuildControlError): self.run_history(c, docs, args)
        c, docs, args = self.fixture()
        args["original"]["container_recovery"]["request_id"] = "00000000-0000-0000-0000-000000000000"
        with self.assertRaises(BuildControlError): self.run_history(c, docs, args)


if __name__ == "__main__":
    unittest.main()
