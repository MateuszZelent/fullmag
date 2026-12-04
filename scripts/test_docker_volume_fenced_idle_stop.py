"""Stop-only admission after a fenced liveness failure with the native owner still READY."""
import copy
import hashlib
from pathlib import Path
from types import SimpleNamespace
import unittest

from docker_build_control import BuildControlError, canonical
import docker_dev
import docker_volume_fenced_idle_stop as stop


def raw(value):
    return canonical(value) + b"\n"


def digest(data):
    return hashlib.sha256(data).hexdigest()


class FencedIdleStopTests(unittest.TestCase):
    def setUp(self):
        image = "sha256:" + "7"*64
        config = "3"*64
        self.dev = dict(schema="fullmag.docker-build-operation.v1", phase="development",
                        state="failed-confirmed", attempt="1"*32, finished_at=1,
                        inputs=dict(source_root="/source", image_id=image), compose_project="project",
                        control_volume="volume", state_root="/state", backend_container="a"*64, frontend_container="b"*64)
        self.it = dict(self.dev, phase="iteration", state="succeeded", attempt="2"*32,
                       inputs=dict(self.dev["inputs"], config_sha256=config, attempt=self.dev["attempt"]),
                       started_at=2, finished_at=3, config_sha256=config, backend_started_at="second-backend",
                       frontend_started_at="second-frontend", source_commit="5"*40, source_snapshot_sha256="6"*64,
                       source_digest="8"*64, backend_build_receipt_sha256="9"*64)
        self.rows = {k: {"Id":self.it[k+"_container"],"Image":image,
                         "State":{"StartedAt":"second-"+k,"Running":True,"OOMKilled":False,"Restarting":False,"Paused":False,
                                  "Health":{"Status":("unhealthy" if k == "backend" else "healthy")}}}
                     for k in ("backend","frontend")}
        self.records = {}
        for v in (self.dev,self.it):
            self.records[v["phase"]+"/current.json"] = raw(v)
            self.records[v["phase"]+"/attempts/"+v["attempt"]+"/terminal.json"] = raw(v)
        self.control = SimpleNamespace(project="project",volume="volume",namespace="",read_bytes=self.records.__getitem__)
        self.pins = [digest(raw(self.dev)), self.it["attempt"], digest(raw(self.it)), "c"*64,"d"*64,"4"*64]
        self.args = SimpleNamespace(attempt=self.dev["attempt"],config_sha256=config,source_root=Path("/source"),
                                    fenced_idle_pins=self.pins,stop_only=True)
        self.api = "9399ef35-89d6-4aa6-b93a-5d9323f7508a"
        reason = {"code":"live_probe_failed","message":"The live native service could not be verified."}
        cause = ("runtime observation stayed degraded for 121s: API identity probe failed during supervision: "
                 "API runtime-service liveness is not ready: state=observation_unknown, reason.code=live_probe_failed, "
                 "reason.message="+reason["message"])
        self.process = dict(schema="fullmag.docker-process-tree.v1",state="failed_outcome_retained",api_pid=42,
                            api_diagnostic_only=True,error=cause,api_liveness={"schema_version":"application_service_status.v1",
                            "configured":True,"state":"observation_unknown","reason":reason})
        self.fence = dict(schema="fullmag.api-runtime-failure-fence.v1",stage="runtime_supervision",
                          api_instance_id=self.api,api_pid=42,reason=cause)
        self.views = dict(health=(200,self.api,{"status":"degraded","active_session":False}),
                          session=(404,self.api,{"code":"not_found","error":"no active local live workspace"}),
                          runtime=(200,self.api,{"schema_version":"application_service_status.v1","configured":True,
                                   "state":"not_ready","reason":{"code":"runtime_unavailable"}}))

    def authority(self):
        return stop.authority(self.control, self.args, self.dev, self.rows)

    def test_used_iteration_pins_the_current_pair(self):
        self.assertEqual(self.authority()["source_snapshot_sha256"],self.it["source_snapshot_sha256"])
        for key in ("Id","Image","StartedAt"):
            self.setUp()
            row = self.rows["backend"]
            (row["State"] if key == "StartedAt" else row)[key]="other"
            with self.subTest(key=key),self.assertRaises(BuildControlError):
                self.authority()

    def test_changed_terminal_or_oom_refuses_the_stop(self):
        self.records["iteration/current.json"] = raw(dict(self.it,attempt="9"*32))
        with self.assertRaises(BuildControlError): self.authority()
        self.setUp()
        self.rows["frontend"]["State"]["OOMKilled"] = True
        with self.assertRaises(BuildControlError): self.authority()
        self.setUp()
        self.args.fenced_idle_pins[0] = "f"*64
        with self.assertRaises(BuildControlError): self.authority()

    def test_requires_exclusive_explicit_stop_only(self):
        parsed=docker_dev._parser().parse_args(["restart-idle-volume","--attempt",self.args.attempt,
            "--config-sha256",self.args.config_sha256,"--source-root","/source","--port","3201"])
        self.assertIsNone(stop.options(parsed,stop_only=False))
        with self.assertRaises(BuildControlError): stop.options(self.args,stop_only=False)
        self.assertEqual(tuple(stop.options(self.args,stop_only=True)),tuple(self.pins))
        for flag in ("capture_terminal_observation","quiesce_api","allow_prepared_session",
                     "capture_native_terminal","capture_prelaunch_failure","saved_authoring_checkpoint"):
            opts=copy.copy(self.args)
            setattr(opts,flag,True)
            with self.subTest(flag=flag),self.assertRaises(BuildControlError):
                stop.options(opts,stop_only=True)

    def test_fence_and_both_idle_witnesses_must_match(self):
        stop.check_api(self.process,self.fence,self.views)
        for label, fn in (
            ("other fence pid",lambda:self.fence.update(api_pid=43)),
            ("other reason",lambda:self.fence.update(reason="an earlier failure")),
            ("other API",lambda:self.views.update(session=(404,"other",self.views["session"][2]))),
            ("unproven idle",lambda:self.views["health"][2].pop("active_session")),
            ("live study",lambda:self.views["health"][2].update(active_session=True)),
            ("stale health",lambda:self.views.update(session=(200,self.api,{"solver":{"state":"running"}}))),
            ("wrong failure",lambda:self.process["api_liveness"]["reason"].update(code="owner_invalid")),
            ("unfenced admission",lambda:self.views["runtime"][2].update(state="ready")),
        ):
            self.setUp()
            fn()
            with self.subTest(label=label),self.assertRaises(ValueError):
                stop.check_api(self.process,self.fence,self.views)

    def test_live_runs_pending_transactions_or_reservations_fail(self):
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as temp:
            path=Path(temp)
            dirs=[path/name for name in ("runs","temp","recovery")]
            for directory in dirs: directory.mkdir()
            ledger={"schema_version":"host_resource_ledger.v4","policy":{"host_id":"group"},"reservations":[]}
            stop.check_idle_store(path,ledger,"group")
            for directory in dirs:
                marker=directory/"active"
                marker.mkdir()
                with self.subTest(name=directory.name),self.assertRaises(ValueError):
                    stop.check_idle_store(path,ledger,"group")
                marker.rmdir()
            for fields in ({"reservations":[{"state":"active"}]},{"pending_transactions":[{"id":"p"}]},
                           {"policy":{"host_id":"foreign"}}):
                with self.subTest(fields=fields),self.assertRaises(ValueError):
                    stop.check_idle_store(path,{**ledger,**fields},"group")

    def test_signal_is_sent_once_only_to_the_pinned_container(self):
        from unittest.mock import patch

        original = self.rows["backend"]
        terminal = copy.deepcopy(original)
        terminal["State"].update(Running=False, Status="exited", ExitCode=1)
        with patch.object(stop, "docker_text", return_value=original["Id"] + "\n") as docker:
            inspections = iter([original, terminal])
            self.assertEqual(stop._signal_and_wait(original, lambda: next(inspections), expected_exit=1),
                             terminal["State"])
            docker.assert_called_once_with("kill", "--signal", "TERM", original["Id"], timeout=10)
        terminal["State"]["ExitCode"] = 137
        with patch.object(stop, "docker_text", return_value=original["Id"] + "\n") as docker:
            inspections = iter([original, terminal])
            with self.assertRaises(BuildControlError):
                stop._signal_and_wait(original, lambda: next(inspections), expected_exit=1)
            docker.assert_called_once()

    def test_drain_belongs_to_the_pre_stop_api_and_native_owner(self):
        owner={"owner_token":"fixture","pid":50,"children":[{"role":"compute","pid":51},{"role":"preparation","pid":52}]}
        original={**self.process,"service_owner":owner}
        terminal=dict(owner,state="drained",children=[dict(c,status="exited_success") for c in owner["children"]])
        drained=dict(original,state="drained",api_exit_code=-15,terminal_service_owner=terminal)
        stop.validate_drain(raw(original),drained)
        for diff in ({"terminal_service_owner":{**terminal,"pid":80}},{"service_owner":{**owner,"pid":80}},
                     {"api_pid":80},{"state":"shutdown_unknown"},{"api_exit_code":-9}):
            with self.subTest(diff=list(diff)),self.assertRaises(BuildControlError):
                stop.validate_drain(raw(original),{**drained,**diff})


if __name__ == "__main__":
    unittest.main()
