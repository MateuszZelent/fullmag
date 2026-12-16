"""Launch the extracted Tauri app under Xvfb and close its window normally."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import urllib.request

import psutil
from Xlib import X, Xatom, display, error
from Xlib.protocol import event


def main_window(connection, pid):
    pid_atom = connection.intern_atom("_NET_WM_PID")
    for window in connection.screen().root.query_tree().children:
        try:
            owner = window.get_full_property(pid_atom, Xatom.CARDINAL)
            if (owner and owner.value[0] == pid and window.get_wm_name() == "Fullmag"
                    and window.get_attributes().map_state == X.IsViewable):
                return window
        except error.BadWindow:
            continue
    return None


def check_api(root, api):
    env = api.environ()
    if env["FULLMAG_API_BIND_IP"] != "127.0.0.1":
        raise RuntimeError("The desktop API is not bound to loopback")
    base = "http://127.0.0.1:" + str(int(env["FULLMAG_API_PORT"]))
    instance = env["FULLMAG_API_INSTANCE_ID"]
    client = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def fetch(path):
        with client.open(base + path, timeout=5) as response:
            if response.status != 200 or response.url != base + path:
                raise RuntimeError(f"Unexpected response for {path}")
            return response.headers, response.read()

    headers, body = fetch("/healthz")
    if headers.get("x-fullmag-api-instance") != instance or json.loads(body)["status"] != "ok":
        raise RuntimeError("The desktop window has no healthy local API")
    _, workspace = fetch("/workspace/?fullmag_api_instance=" + instance)
    if workspace != (root / ".fullmag/local/web/workspace/index.html").read_bytes():
        raise RuntimeError("The desktop API did not serve the packaged workspace")
    _, body = fetch("/v2/platform/capabilities")
    expected = dict(backend="fdm", device="cpu", precision="double", public=True,
                    runtime_family="cpu-reference", status="available")
    if not any(expected.items() <= entry.items() for entry in json.loads(body)["engines"]):
        raise RuntimeError("The packaged FDM CPU engine is unavailable in Control Room")


def smoke(root: Path) -> None:
    root = root.resolve(strict=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("FULLMAG_", "PYTHON"))}
    connection = display.Display()
    with tempfile.TemporaryDirectory(prefix="fm-desktop-") as home:
        env.update(HOME=home, XDG_DATA_HOME=home + "/data", XDG_CACHE_HOME=home + "/cache",
                   XDG_CONFIG_HOME=home + "/config", FULLMAG_STATE_ROOT=home + "/state",
                   FULLMAG_WORKSPACE_STATE_DIR=home + "/workspace", FULLMAG_STATE_DIR=home + "/user",
                   GDK_BACKEND="x11", LIBGL_ALWAYS_SOFTWARE="1")
        ui = subprocess.Popen([root / "bin/fullmag-ui"], env=env, cwd=home)
        api = None
        try:
            deadline = time.monotonic() + 60
            while time.monotonic() < deadline:
                if ui.poll() is not None:
                    raise RuntimeError(f"Tauri exited before startup with status {ui.returncode}")
                children = psutil.Process(ui.pid).children()
                for child in children:
                    try:
                        if child.exe() == str(root / "bin/fullmag-api"):
                            api = child
                    except psutil.NoSuchProcess:
                        continue
                window = main_window(connection, ui.pid)
                if window and api:
                    break
                time.sleep(0.25)
            else:
                raise RuntimeError("Missing Tauri window or packaged API")
            check_api(root, api)
            window.send_event(event.ClientMessage(
                window=window, client_type=connection.intern_atom("WM_PROTOCOLS"),
                data=(32, [connection.intern_atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0]),
            ))
            connection.sync()
            if ui.wait(timeout=20) != 0:
                raise RuntimeError("Tauri did not close normally")
            try:
                api.wait(timeout=5)
            except psutil.TimeoutExpired as exc:
                raise RuntimeError("Closing the Tauri window left fullmag-api running") from exc
            print("Verified the Tauri window, packaged workspace, FDM capabilities and API shutdown")
        finally:
            connection.close()
            if ui.poll() is None:
                ui.kill()
                ui.wait(timeout=5)
            if api and api.is_running():
                api.kill()
                api.wait(timeout=5)


if __name__ == "__main__":
    smoke(Path(sys.argv[1]))
