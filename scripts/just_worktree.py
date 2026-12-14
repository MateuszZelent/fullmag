"""Pass the three worktree administration recipes to their locked entrypoints."""

from pathlib import Path
import shlex
import sys

import fullmag_storage
import worktree_lifecycle


SCRIPTS = Path(__file__).resolve().parent


def dispatch(recipe: str) -> int:
    # Parse just's quote() output as data. A purpose may contain quotes or shell syntax.
    args = shlex.split(recipe)
    if len(args) < 11 or args[0] not in ("python", "python3"):
        raise ValueError("Invalid worktree command")
    script, action = Path(args[1]), args[2]
    if args[3:11:2] != ["--repo-root", "--task-id", "--owner", "--purpose"]:
        raise ValueError("Invalid worktree arguments")
    if Path(args[4]).resolve() != SCRIPTS.parent:
        raise ValueError("Worktree recipe must target its own checkout")
    suffix = args[11:]
    if action == "close" and script == SCRIPTS / "worktree_lifecycle.py":
        if suffix not in ([], ["--remove-worktree"]):
            raise ValueError("Invalid worktree close options")
        return worktree_lifecycle.main(args[2:])
    if script != SCRIPTS / "fullmag_storage.py" or action not in ("register", "finish"):
        raise ValueError("Invalid worktree entrypoint")
    if action == "finish":
        if len(suffix) < 2 or suffix[0] != "--state":
            raise ValueError("Worktree finish requires an explicit state")
        suffix = suffix[2:]
        if len(suffix) >= 2 and suffix[0] == "--retirement-resume":
            suffix = suffix[2:]
        if suffix == ["--cleanup-ephemera"]:
            suffix = []
    if suffix:
        raise ValueError("Invalid worktree registration or finish options")
    return fullmag_storage.main(args[2:])


if __name__ == "__main__":
    try:
        sys.exit(dispatch(sys.argv[1]))
    except ValueError as error:
        print(f"[fullmag just] {error}", file=sys.stderr)
        sys.exit(2)
