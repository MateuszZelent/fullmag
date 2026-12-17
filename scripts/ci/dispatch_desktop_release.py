"""Queue one native desktop build in GitHub Actions, without publishing it."""
import argparse
import json
import subprocess
import sys


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=("both", "linux", "windows"))
    args = parser.parse_args()
    payload = {
        "ref": "master",
        "inputs": {"platform": args.platform, "solver_profile": "native-mpi", "publish": False},
    }
    # This API version returns the run created by this request. Looking up
    # the latest run can point at someone else's concurrent dispatch.
    try:
        result = subprocess.run(
            [
                "gh", "api", "--method", "POST",
                "repos/{owner}/{repo}/actions/workflows/release.yml/dispatches",
                "--header", "X-GitHub-Api-Version: 2026-03-10",
                "--input", "-",
            ],
            input=json.dumps(payload),
            stdout=subprocess.PIPE,
            text=True,
            timeout=60,
        )
    except FileNotFoundError:
        sys.exit("Install GitHub CLI (gh) and sign in with 'gh auth login'.")
    except subprocess.TimeoutExpired:
        sys.exit("Dispatch timed out. Check Actions > release before retrying.")
    if result.returncode:
        return result.returncode
    try:
        url = json.loads(result.stdout)["html_url"]
        if not isinstance(url, str) or not url:
            raise ValueError
    except (ValueError, KeyError, TypeError):
        sys.exit("GitHub accepted the dispatch without a run URL. Check Actions > release before retrying.")
    print(f"Queued native-mpi for {args.platform} from master (publish=false).")
    print(url)
    return 0


if __name__ == "__main__":
    sys.exit(main())
