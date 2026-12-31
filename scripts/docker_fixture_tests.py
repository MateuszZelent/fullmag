"""Run interpreted fixtures without inheriting the live group's default identity."""
from contextlib import contextmanager
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import docker_dev_host
import docker_startup_script


@contextmanager
def isolated_defaults():
    # The read-only bind has no usable host .git directory. Its process receipt
    # belongs to the running API. Explicit per-test environments, repositories
    # and receipt paths must still pass through the real validators.
    with (
        tempfile.TemporaryDirectory() as root,
        patch.object(docker_dev_host, "main_checkout_root", return_value=Path(root)),
        patch.object(docker_startup_script, "DEFAULT_BACKEND_RECEIPT_PATHS", ()),
    ):
        yield


if __name__ == "__main__":
    with isolated_defaults():
        unittest.main(module=None)
