"""Launch the extracted Tauri app under Xvfb and close its window normally."""
from contextlib import closing, contextmanager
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
from Xlib import X, display, error
from Xlib.ext import xtest


def x_values(connection, window, name):
    prop = window.get_full_property(connection.intern_atom(name), X.AnyPropertyType)
    return list(prop.value) if prop else []


@contextmanager
def work_area(connection, env):
    """Run only on the fresh Xvfb display created by the release workflow."""
    root = connection.screen().root
    if x_values(connection, root, "_NET_SUPPORTING_WM_CHECK") or root.query_tree().children:
        raise RuntimeError("The desktop smoke test requires an empty Xvfb display")
    with subprocess.Popen(["fluxbox", "-no-slit"], env=env, cwd=env["HOME"],
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as wm:
        try:
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline and wm.poll() is None:
                area = x_values(connection, root, "_NET_WORKAREA")[:4]
                if len(area) == 4 and 0 < area[3] < root.get_geometry().height:
                    yield area
                    return
                time.sleep(0.1)
            raise RuntimeError("The test desktop did not reserve space for its taskbar")
        finally:
            if wm.poll() is None:
                wm.terminate()
                try:
                    wm.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    wm.kill()


def main_window(connection, pid):
    root = connection.screen().root
    for xid in x_values(connection, root, "_NET_CLIENT_LIST"):
        try:
            window = connection.create_resource_object("window", xid)
            if (x_values(connection, window, "_NET_WM_PID") == [pid] and window.get_wm_name() == "Fullmag"
                    and window.get_attributes().map_state == X.IsViewable):
                return window
        except error.BadWindow:
            continue
    return None


def check_frame(connection, window, area):
    root = connection.screen().root
    deadline = time.monotonic() + 12
    while True:
        hints = x_values(connection, window, "_MOTIF_WM_HINTS")
        states = {connection.get_atom_name(key) for key in x_values(connection, window, "_NET_WM_STATE")}
        pos = root.translate_coords(window, 0, 0)
        size = window.get_geometry()
        rect = [pos.x, pos.y, size.width, size.height]
        if (len(hints) >= 3 and hints[0] & 2 and hints[2] == 0 and rect == area
                and {"_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ"} <= states
                and "_NET_WM_STATE_FULLSCREEN" not in states):
            print(f"Verified the borderless maximized window covers exactly the work area {area}")
            return
        if time.monotonic() >= deadline:
            raise RuntimeError(f"Expected a maximized client in {area}, got {rect}, hints={hints}, states={states}")
        time.sleep(0.2)


def close_with_title_bar(connection, window, ui, area):
    # This is the test's own initially empty, 1x Xvfb screen. GTK may map
    # a borderless window before WebKit has mounted the title bar.
    root = connection.screen().root
    left, top, width, _ = area
    clicks = 0
    deadline = time.monotonic() + 40
    while ui.poll() is None and time.monotonic() < deadline:
        try:
            if main_window(connection, ui.pid) != window:
                break
            hints = x_values(connection, window, "_MOTIF_WM_HINTS")
            if len(hints) < 3 or not (hints[0] & 2) or hints[2] != 0:
                raise RuntimeError("The system title bar replaced the custom controls")
            if x_values(connection, root, "_NET_ACTIVE_WINDOW") == [window.id]:
                # The close button is the last 36px control, inside a 23px inset.
                xtest.fake_input(connection, X.MotionNotify, x=left + width - 41, y=top + 21)
                connection.sync()
                pointer = window.query_pointer()
                if pointer.win_x != width - 41 or pointer.win_y != 21:
                    raise RuntimeError("The maximized client moved before the close action")
                xtest.fake_input(connection, X.ButtonPress, 1)
                xtest.fake_input(connection, X.ButtonRelease, 1)
                clicks += 1
                connection.sync()
        except error.BadWindow:
            # The previous close click may destroy the window between X requests.
            # Still require a click and a normal process exit below.
            if not clicks:
                raise
            break
        try:
            ui.wait(timeout=1)
        except subprocess.TimeoutExpired:
            pass
    if clicks == 0 or ui.wait(timeout=10) != 0:
        raise RuntimeError("Tauri did not exit normally through the title bar")


def check_workspace_routes(web: Path, instance: str, fetch) -> None:
    """Check actual HTTP fallback responses for the same URLs as the ACL and browser tests."""
    source = Path(__file__).resolve().parents[2]
    fixture = source / "apps/control-room/src/kernel/layout/tabRoutes.desktop.json"
    routes = json.loads(fixture.read_text(encoding="utf-8"))
    shell = (web / "index.html").read_bytes()
    if not routes or not shell:
        raise RuntimeError("The desktop navigation fixture or entry point is empty")
    for route in routes:
        separator = "&" if "?" in route else "?"
        headers, body = fetch(f"{route}{separator}fullmag_api_instance={instance}")
        if (headers.get("x-fullmag-api-instance") != instance
                or headers.get_content_type() != "text/html" or body != shell):
            raise RuntimeError(f"Incorrect packaged Control Room fallback for {route}")
    print(f"Verified {len(routes)} pinned desktop routes on the packaged API")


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
    check_workspace_routes(root / ".fullmag/local/web", instance, fetch)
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
    with tempfile.TemporaryDirectory(prefix="fm-desktop-") as home, closing(display.Display()) as connection:
        env.update(HOME=home, XDG_DATA_HOME=home + "/data", XDG_CACHE_HOME=home + "/cache",
                   XDG_CONFIG_HOME=home + "/config",
                   GDK_BACKEND="x11", GDK_SCALE="1", GDK_DPI_SCALE="1", LIBGL_ALWAYS_SOFTWARE="1",
                   MESA_SHADER_CACHE_DISABLE="true")
        with work_area(connection, env) as area:
            check_owned_ui(root, home, env, connection, area)
        check_external_ui(root, home, env)


def check_owned_ui(root, home, env, connection, area):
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
        check_frame(connection, window, area)
        close_with_title_bar(connection, window, ui, area)
        try:
            api.wait(timeout=5)
        except psutil.TimeoutExpired as exc:
            raise RuntimeError("Closing the Tauri window left fullmag-api running") from exc
        print("Verified the Tauri window, packaged workspace, FDM capabilities and API shutdown")
    finally:
        if ui.poll() is None:
            ui.kill()
            ui.wait(timeout=5)
        if api and api.is_running():
            api.kill()
            api.wait(timeout=5)


if __name__ == "__main__":
    smoke(Path(sys.argv[1]))
