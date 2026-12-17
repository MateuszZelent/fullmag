"""Launch the extracted Tauri app under Xvfb and close its window normally."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading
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
    expected = Path(env["XDG_DATA_HOME"]) / "fullmag"
    if Path(env["FULLMAG_STATE_ROOT"]) != expected:
        raise RuntimeError("The packaged app is writing runtime state outside the user profile")
    if Path(env["FULLMAG_WORKSPACE_STATE_DIR"]) != expected:
        raise RuntimeError("The desktop and API disagree on the workspace database")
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
    engines = json.loads(body)["engines"]
    expected = [("fdm", "cpu", "cpu-reference")]
    if (root / "runtimes/fdm-cuda").is_dir():
        _, inventory = fetch("/v2/platform/gpus")
        targets = json.loads(inventory)["compiled_cuda_architectures"]
        if targets != ["80-real", "80-virtual"]:
            raise RuntimeError(f"Incorrect compiled CUDA targets in the desktop API: {targets}")
        expected.extend([("fdm", "gpu", "fdm-cuda"), ("fem", "cpu", "fem-cpu-native"),
                         ("fem", "gpu", "fem-gpu")])
    for backend, device, family in expected:
        # The start screen lists public production engines and labels experimental ones separately.
        fields = dict(backend=backend, device=device, mode="strict", precision="double",
                      runtime_family=family, public=backend == "fdm",
                      stability="production" if backend == "fdm" else "experimental")
        statuses = [e["status"] for e in engines if fields.items() <= e.items()]
        allowed = {"available", "missing_driver"} if device == "gpu" else {"available"}
        if len(statuses) != 1 or statuses[0] not in allowed:
            raise RuntimeError(f"Incorrect Control Room capability for {family}: {statuses}")


def check_external_ui(root: Path, home: str, env: dict) -> None:
    """An arbitrary loopback server must have no access to the user's workspace."""
    reports = queue.Queue()

    class TestPage(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path != "/workspace/":
                self.send_error(404)
                return
            body = b"""<!DOCTYPE html><title>Fullmag</title>
            <script>
            (async () => {
                const commands = {
                    workspace_list: {query: {kind: "script"}},
                    desktop_window: {action: "attach"},
                    desktop_updates: {request: {kind: "startup"}},
                };
                const result = {};
                for (const [command, args] of Object.entries(commands)) {
                    try {
                        await window.__TAURI__.core.invoke(command, args);
                        result[command] = "granted";
                    } catch (error) {
                        result[command] = String(error);
                    }
                }
                await fetch("/result", {method: "POST", body: JSON.stringify(result)});
            })();
            </script>"""
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(body)

        def do_POST(self):
            if self.path != "/result":
                self.send_error(404)
                return
            size = int(self.headers["Content-Length"])
            reports.put(self.rfile.read(min(size, 4096)).decode())
            self.send_response(204)
            self.end_headers()

    with ThreadingHTTPServer(("127.0.0.1", 0), TestPage) as server:
        url = f"http://127.0.0.1:{server.server_port}/workspace/"
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            ui = subprocess.Popen([root / "bin/fullmag-ui"], env=dict(env, FULLMAG_UI_URL=url), cwd=home)
            try:
                result = json.loads(reports.get(timeout=40))
                for command in ("workspace_list", "desktop_window", "desktop_updates"):
                    if f"{command} not allowed by ACL" not in result.get(command, ""):
                        raise RuntimeError(f"Expected an external UI ACL refusal for {command}, got {result!r}")
                print("Verified that an external loopback UI cannot access the workspace, frame or updates")
            finally:
                # The external test page has no owned API or work to save.
                if ui.poll() is None:
                    ui.terminate()
                    ui.wait(timeout=10)
        finally:
            server.shutdown()
            worker.join(timeout=5)


def smoke(root: Path) -> None:
    root = root.resolve(strict=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("FULLMAG_", "PYTHON"))}
    connection = display.Display()
    with tempfile.TemporaryDirectory(prefix="fm-desktop-") as home:
        env.update(HOME=home, XDG_DATA_HOME=home + "/data", XDG_CACHE_HOME=home + "/cache",
                   XDG_CONFIG_HOME=home + "/config",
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
            # GTK removes the system decorations only after the actual Control Room
            # renderer attaches its window controls. Xvfb has no window manager.
            motif = connection.intern_atom("_MOTIF_WM_HINTS")
            deadline = time.monotonic() + 40
            while time.monotonic() < deadline:
                hints = window.get_full_property(motif, X.AnyPropertyType)
                if hints and len(hints.value) >= 3 and hints.value[0] & 2 and hints.value[2] == 0:
                    break
                time.sleep(0.25)
            else:
                raise RuntimeError("The packaged workspace did not attach its desktop window controls")
            print("Verified the packaged renderer attached the custom desktop frame")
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
        check_external_ui(root, home, env)


if __name__ == "__main__":
    smoke(Path(sys.argv[1]))
