"""Supervised, bounded-output housekeeping after a DEV backend becomes ready."""
from __future__ import annotations

import datetime
import json
import math
import random
import stat
import time
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import uuid

ENABLE_ENV = "FULLMAG_AUTO_CACHE_MAINTENANCE"
SCHEMA = "fullmag.automatic-cache-maintenance.v1"
MAX_OUTPUT = 1024 * 1024


def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat()


class Maintenance:
    """Own exactly one child; failures never replace the API/native drain."""

    def __init__(self, receipt_path, writer, ready_receipt):
        if ready_receipt.get("state") != "ready" or not isinstance(ready_receipt.get("api_pid"), int):
            raise RuntimeError("Automatic maintenance requires the ready API receipt")
        unit = os.environ.get("FULLMAG_BACKEND_CACHE_UNIT_KEY", "")
        if re.fullmatch(r"[a-f0-9]{64}", unit) is None:
            raise RuntimeError("Automatic maintenance requires the managed cache unit")
        self.path = Path(receipt_path).with_name("cache-maintenance.json")
        self.writer = writer
        self.process = None
        self.tail = bytearray()
        self.done = False
        self.receipt = {"schema": SCHEMA, "state": "scheduled", "attempt": uuid.uuid4().hex,
                        "started_at": now(), "api_pid": ready_receipt["api_pid"], "unit_key": unit,
                        "trigger": "container-ready"}

        self.lock_fd = None
        self.stopped = False
        self.receipt.update(ticket=uuid.uuid4().hex, retries=0, oldest_request=time.time())

    def publish(self):
        self.writer(self.path, self.receipt, "automatic cache maintenance receipt")

    def release(self):
        if self.lock_fd is not None:
            os.close(self.lock_fd)
            self.lock_fd = None

    def resume(self):
        try:
            fd = os.open(self.path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        except FileNotFoundError:
            return False
        with os.fdopen(fd, "rb") as stream:
            info = os.fstat(fd)
            if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size > 2 * MAX_OUTPUT:
                raise RuntimeError("Unsafe maintenance receipt")
            previous = json.loads(stream.read(2 * MAX_OUTPUT + 1))
        if (not isinstance(previous, dict) or previous.get("schema") != SCHEMA
                or previous.get("unit_key") != self.receipt["unit_key"]):
            raise RuntimeError("Unrecognized maintenance receipt")
        state = previous.get("state")
        if state == "succeeded":
            return False
        if state not in {"scheduled", "running", "deferred-busy", "failed", "interrupted"}:
            raise RuntimeError("Unknown previous maintenance outcome")
        if "ticket" in previous:
            if (not re.fullmatch("[a-f0-9]{32}", str(previous["ticket"]))
                    or type(previous.get("retries")) is not int or previous["retries"] < 0
                    or not math.isfinite(previous["oldest_request"])):
                raise RuntimeError("Invalid maintenance ticket")
            for key in ("ticket", "retries", "oldest_request"):
                self.receipt[key] = previous[key]
        self.receipt["previous_state"] = state
        if state == "deferred-busy" and "retry_at" in previous:
            due = previous["retry_at"]
            if not math.isfinite(due):
                raise RuntimeError("Invalid retry deadline")
            self.receipt.update(state=state, retry_at=min(due, time.time() + 360))
            digest = previous.get("retry_current")
            if isinstance(digest, str) and re.fullmatch("[a-f0-9]{64}", digest):
                self.receipt["retry_current"] = digest
            self.done = True
            return True
        return False

    def start(self):
        import fcntl
        self.lock_fd = os.open(self.path.parent, os.O_DIRECTORY | os.O_NOFOLLOW | os.O_RDONLY)
        try:
            try:
                fcntl.flock(self.lock_fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as error:
                raise RuntimeError("Maintenance supervisor already active") from error
            if self.resume():
                self.publish()
                self.poll()
            else:
                self.launch()
            return self
        except BaseException:
            self.release()
            raise

    def launch(self):
        self.done = False
        self.tail.clear()
        self.process = None
        for key in ("pid", "exit_code", "result", "finished_at", "reason", "retry_at"):
            self.receipt.pop(key, None)
        self.receipt.update(attempt=uuid.uuid4().hex, started_at=now(), state="scheduled")
        self.publish()
        retry = self.receipt.get("retry_current")
        command = [sys.executable, "-B", "/opt/fullmag/backend_auto_maintenance.py", "--worker"]
        if retry:
            command.append(retry)
        try:
            self.process = subprocess.Popen(
                command,
                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                close_fds=True, start_new_session=True,
            )
            os.set_blocking(self.process.stdout.fileno(), False)
            self.receipt.update(state="running", pid=self.process.pid)
            self.publish()
        except Exception:
            # Never orphan a child when durable publication or pipe setup fails.
            if self.process is not None:
                try:
                    self.stop()
                except Exception:
                    pass
            raise
        return self

    def read_output(self):
        for _ in range(16):
            try:
                chunk = os.read(self.process.stdout.fileno(), 65536)
            except BlockingIOError:
                break
            if not chunk:
                break
            self.tail.extend(chunk)
            if len(self.tail) > MAX_OUTPUT:
                del self.tail[:-MAX_OUTPUT]

    def finish(self, code, *, interrupted=False):
        self.done = True
        self.receipt.update(exit_code=code, finished_at=now())
        try:
            result = json.loads(bytes(self.tail).splitlines()[-1])
        except (ValueError, IndexError):
            result = None
        valid = isinstance(result, dict) and result.get("schema") == "fullmag.package-maintenance.v1"
        shared = (result.get("shared_cache") or {}) if valid else {}
        shared_state = shared.get("state") if isinstance(shared, dict) else "invalid"
        deferred = valid and (shared_state == "deferred-busy" or result.get("state") == "deferred-busy")
        if interrupted:
            self.receipt.update(state="interrupted")
        elif code == 75 or (code == 0 and deferred):
            retries = self.receipt["retries"]
            delay = (5, 15, 45, 120, 300)[min(retries, 4)]
            current = time.time()
            self.receipt.update(state="deferred-busy", retries=retries + 1,
                                reason="shared cache busy" if deferred else "group build lock is held",
                                overdue=current - self.receipt["oldest_request"] >= 900,
                                retry_at=current + min(300, delay * random.uniform(1, 1.2)))
            if deferred:
                self.receipt.update(result=result)
                digest = result.get("current_receipt_sha256")
                if isinstance(digest, str) and re.fullmatch("[a-f0-9]{64}", digest):
                    self.receipt["retry_current"] = digest
        elif (code == 0 and valid and result.get("state") == "succeeded"
              and shared_state in (None, "succeeded", "no-op")):
            self.receipt.update(state="succeeded", result=result)
        else:
            self.receipt.update(state="failed", diagnostic=bytes(self.tail[-4096:]).decode(errors="replace"))
        self.process.stdout.close()
        self.publish()
        if self.receipt["state"] != "deferred-busy":
            self.release()

    def poll(self):
        if self.stopped:
            return
        if self.done:
            if self.receipt["state"] == "deferred-busy" and time.time() >= self.receipt["retry_at"]:
                self.launch()
            return
        if self.process is None:
            return
        self.read_output()
        code = self.process.poll()
        if code is not None:
            self.read_output()
            self.finish(code)

    def stop(self):
        self.stopped = True
        try:
            self._stop()
        finally:
            self.release()

    def _stop(self):
        if self.done or self.process is None:
            return
        # Pipe/receipt errors must never prevent terminating our child.
        if self.process.poll() is not None:
            try:
                self.read_output()
            finally:
                self.finish(self.process.returncode)
            return
        try:
            os.killpg(self.process.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        try:
            code = self.process.wait(timeout=1)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(self.process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                code = self.process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                self.receipt.update(state="shutdown-unconfirmed", finished_at=now())
                self.publish()
                raise RuntimeError("Automatic maintenance child termination is unconfirmed")
        try:
            self.read_output()
        finally:
            self.finish(code, interrupted=True)


def start(receipt_path, writer, ready_receipt):
    if os.environ.get(ENABLE_ENV, "0") != "1" or os.environ.get("FULLMAG_DOCKER_ROLE") != "backend":
        return None
    return Maintenance(receipt_path, writer, ready_receipt).start()


if __name__ == "__main__":
    if (sys.argv[1:2] != ["--worker"] or len(sys.argv) not in (2, 3)
            or (len(sys.argv) == 3 and not re.fullmatch("[a-f0-9]{64}", sys.argv[2]))):
        raise SystemExit("Only the image-owned maintenance worker is supported")
    os.nice(19)
    command = [sys.executable, "-B", "/opt/fullmag/backend_dev.py", "maintain-packages", "--automatic"]
    if len(sys.argv) == 3:
        command.extend(["--retry-current", sys.argv[2]])
    os.execv(sys.executable, command)
