"""Apply read-file restrictions inside bubblewrap, then exec the unmodified CLI."""
import json
import os
from pathlib import Path
import resource
import stat
import sys


def main():
    # The manifest is a private descriptor materialized by bubblewrap, not a project file.
    manifest = json.loads(Path("/tmp/agy-scope.json").read_bytes())
    program = sys.argv[1:]
    rules = ["/usr/bin/setpriv", "--no-new-privs", "--landlock-access", "fs:read-file"]

    def grant(path):
        rules.append("--landlock-rule=path-beneath:read-file:" + os.path.relpath(path))

    for system in manifest["system"]:
        grant(system)
    for index in manifest["indexes"]:
        grant(index)
    for name, fingerprint in manifest["sources"].items():
        path = Path(name)
        st = path.lstat()
        if (not stat.S_ISREG(st.st_mode) or st.st_nlink != 1
                or path.resolve(strict=True) != path
                or [st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns] != fingerprint):
            raise SystemExit("A source changed before launch. No question sent.")
        grant(path)
    # setpriv holds one descriptor per rule until Landlock is enforced. Only
    # the setup process needs that many. Restore its original limit before agy.
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    needed = len(rules) + 32
    if soft != resource.RLIM_INFINITY and soft < needed:
        if hard != resource.RLIM_INFINITY and hard < needed:
            raise SystemExit("Too many files for the process limit. No question sent.")
        resource.setrlimit(resource.RLIMIT_NOFILE, (needed, hard))
        program = ["/usr/bin/prlimit", f"--nofile={soft}:", "--", *program]
    # No fallback: unsupported Landlock or excessive argument length prevents exec.
    os.execv(rules[0], [*rules, "--", *program])


if __name__ == "__main__":
    main()
