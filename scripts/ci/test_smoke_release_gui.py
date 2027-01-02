"""Exercise the X11 close race without requiring a desktop on the test host."""
import importlib.util
from pathlib import Path
import subprocess
import sys
from types import ModuleType, SimpleNamespace
import unittest
from unittest.mock import Mock, patch


def load_smoke():
    class BadWindow(Exception):
        pass

    xlib = ModuleType("Xlib")
    xlib.X = SimpleNamespace(MotionNotify=1, ButtonPress=2, ButtonRelease=3)
    xlib.display = SimpleNamespace()
    xlib.error = SimpleNamespace(BadWindow=BadWindow)
    ext = ModuleType("Xlib.ext")
    ext.xtest = SimpleNamespace(fake_input=Mock())
    spec = importlib.util.spec_from_file_location("smoke_release_gui_tested", Path(__file__).with_name("smoke_release_gui.py"))
    module = importlib.util.module_from_spec(spec)
    with patch.dict(sys.modules, {"Xlib": xlib, "Xlib.ext": ext, "psutil": ModuleType("psutil")}):
        spec.loader.exec_module(module)
    return module


class CloseRaceTest(unittest.TestCase):
    def setUp(self):
        self.smoke = load_smoke()
        self.window = Mock(id=42)
        self.connection = Mock()
        self.ui = Mock(pid=123)
        self.ui.poll.return_value = None
        self.smoke.main_window = Mock(return_value=self.window)
        self.smoke.x_values = Mock(side_effect=lambda _c, _w, name: [2, 0, 0] if name == "_MOTIF_WM_HINTS" else [42])

    def test_window_destroyed_after_click_still_requires_normal_exit(self):
        self.window.query_pointer.side_effect = [SimpleNamespace(win_x=159, win_y=21), self.smoke.error.BadWindow()]
        self.ui.wait.side_effect = [subprocess.TimeoutExpired("ui", 1), 0]
        self.smoke.close_with_title_bar(self.connection, self.window, self.ui, [0, 0, 200, 100])
        self.assertEqual(self.ui.wait.call_count, 2)

    def test_destroyed_window_before_click_is_a_failure(self):
        self.window.query_pointer.side_effect = self.smoke.error.BadWindow()
        with self.assertRaises(self.smoke.error.BadWindow):
            self.smoke.close_with_title_bar(self.connection, self.window, self.ui, [0, 0, 200, 100])

    def test_abnormal_exit_is_a_failure(self):
        self.window.query_pointer.side_effect = [SimpleNamespace(win_x=159, win_y=21), self.smoke.error.BadWindow()]
        self.ui.wait.side_effect = [subprocess.TimeoutExpired("ui", 1), 1]
        with self.assertRaises(RuntimeError):
            self.smoke.close_with_title_bar(self.connection, self.window, self.ui, [0, 0, 200, 100])


if __name__ == "__main__":
    unittest.main()
