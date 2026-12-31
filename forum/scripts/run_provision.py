#!/usr/bin/env python3
"""Configure the running app container from the operator's private forum file."""

import argparse
import errno
import os
from pathlib import Path
import stat
import subprocess

from render_app_yml import parse_env_text


def provision(path: Path) -> None:
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except OSError as exc:
        if exc.errno == errno.ELOOP:
            raise ValueError("Use a private regular file, not a symlink.") from exc
        raise
    with os.fdopen(fd, "r", encoding="utf-8") as handle:
        mode = os.fstat(handle.fileno()).st_mode
        if not stat.S_ISREG(mode) or mode & 0o077:
            raise ValueError("Use a private regular file (chmod 600) for forum settings.")
        config = parse_env_text(handle.read(), str(path))
    values = {
        "ORCID_ENV": config.get("ORCID_ENV", "production"),
        "ORCID_CLIENT_ID": config.get("ORCID_CLIENT_ID", ""),
        "ORCID_CLIENT_SECRET": config.get("ORCID_CLIENT_SECRET", ""),
        "REQUIRE_TUTORIAL_APPROVAL": config.get("REQUIRE_TUTORIAL_APPROVAL", "false"),
        "ENABLE_DOCS_EMBED": config.get("ENABLE_DOCS_EMBED", "false"),
        "ENABLE_AI_MODERATION": config.get("ENABLE_AI_MODERATION", "false"),
    }
    for key in ("ORCID_CLIENT_ID", "ORCID_CLIENT_SECRET"):
        value = values[key].strip().lower()
        if not value or value == "todo" or any(
            marker in value for marker in ("change-me", "changeme", "replace-me", "example.org", "example.com", "example.net")
        ):
            raise ValueError(f"Configure {key} before starting provisioning.")
    if values["ORCID_ENV"] not in ("production", "sandbox"):
        raise ValueError("Choose production or sandbox for ORCID_ENV.")
    for key in ("REQUIRE_TUTORIAL_APPROVAL", "ENABLE_DOCS_EMBED", "ENABLE_AI_MODERATION"):
        if values[key].lower() not in ("true", "false"):
            raise ValueError(f"Set {key} to true or false.")

    # Named --env arguments read values from the Docker CLI's environment.
    command = ["docker", "exec", "--user", "discourse", "--workdir", "/var/www/discourse"]
    for key in values:
        command.extend(["--env", key])
    command.extend(["app", "bundle", "exec", "rails", "runner", "/shared/fullmag/scripts/provision.rb"])
    subprocess.run(command, env={**os.environ, **values}, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--env-file", type=Path, required=True)
    provision(parser.parse_args().env_file)
