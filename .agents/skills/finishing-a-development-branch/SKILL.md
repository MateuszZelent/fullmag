---
name: finishing-a-development-branch
description: Use when implementation is complete, all tests pass, and you need to decide how to integrate the work
---

# Finishing a Development Branch

## Fullmag Repository Contract (Overrides Generic Defaults Below)

Disk space on WSL2 and Docker Desktop is tightly constrained. Leaving merged or abandoned worktrees, exited containers, private Docker volumes, or ephemeral builds/runs on disk quickly fills the filesystem. Follow [`AGENTS.md`](../../../AGENTS.md) as the authoritative workflow:

- **Default authorized closeout for implementation tasks is the FULL cycle** (do NOT stop at "code ready" or "Keep the worktree" after PR merge unless the user explicitly requested keeping it):
  1. Run required checks/tests (frontend: `typecheck`, `eslint`, Vitest, browser WebGL QA when viewport changed; backend/scripts: contract tests & managed Docker gates).
  2. Commit cleanly on the task branch, push, open PR targeting `master`, and wait for all required CI checks to pass.
  3. Merge the PR on GitHub and delete the remote branch.
  4. Sync `master`: if the main checkout is clean on `master`, fast-forward it; if another session has uncommitted work there, leave its working tree untouched and run `git fetch origin master` only.
  5. **Stop and remove ALL containers of this task's Docker Compose group** (`fullmag-worktree-<worktree_id>`, including `Exited` and helper containers) — **never touch other worktree groups or unrelated host containers** (e.g. non-Fullmag Docker/WSL2 services).
  6. **Retire private Docker state & clean ephemeral host artifacts** for this worktree:
     ```bash
     just worktree-finish "<task-id>" "<owner>" "<merge SHA and summary>" completed
     ```
     (Runs `fullmag_storage.py finish --state completed --cleanup-ephemera`: retires private Docker cache/package volumes, removes unused per-worktree `fullmag/fullmag-worktree-<worktree_id>-*` image tags, and removes `storage/builds/<id>`, `storage/runtimes/<id>`, `storage/runs/<id>`, `storage/tmp/<id>`, and `apps/control-room/.next*` — while preserving `storage/user-data`, `storage/results`, and `fullmag-shared-*`.)
  7. **Remove the worktree cleanly (NO `--force`) and delete the merged local branch**:
     ```bash
     git -C "<main-checkout>" worktree remove "<project-root>/worktrees/<task-id>"
     git -C "<main-checkout>" branch -d "<task-branch>"
     ```
  8. **Verify cleanliness & disk headroom**: confirm zero remaining containers/volumes for `fullmag-worktree-<worktree_id>`, worktree removed, and report free disk space (warn if `< 20 GiB` free or `>= 90%` used).
- **Cancelled / abandoned tasks MUST also clean up**: stop/remove that worktree's Compose containers, run `just worktree-cleanup-ephemera`, retire/remove its private Docker volumes and worktree directory, and record final state in `storage/index` so dead artifacts never accumulate.

## Overview

**Core principle:** Verify tests → Detect environment → Present options → Execute choice → Clean up.

**Announce at start:** "I'm using the finishing-a-development-branch skill to complete this work."

## Step 1: Verify Tests

Run the project's full test suite (`npm test` / `cargo test` / `pytest` / `go test ./...`).

**If tests fail**, report the failures and stop — the menu comes after a green suite:

```
Tests failing (<N> failures). Must fix before completing:

[Show failures]
```

**If tests pass:** continue to Step 2.

## Step 2: Detect Environment

```bash
GIT_DIR=$(cd "$(git rev-parse --git-dir)" 2>/dev/null && pwd -P)
GIT_COMMON=$(cd "$(git rev-parse --git-common-dir)" 2>/dev/null && pwd -P)
# Capture now, while still inside the workspace — Step 5 changes directory
# before cleanup (Step 6) needs this value
WORKTREE_PATH=$(git rev-parse --show-toplevel)
```

This determines which menu to show and how cleanup works:

| State | Menu | Cleanup |
|-------|------|---------|
| `GIT_DIR == GIT_COMMON` (normal repo) | Standard 3 options | No worktree to clean up |
| `GIT_DIR != GIT_COMMON`, named branch | Standard 3 options | Provenance-based (see Step 6) |
| `GIT_DIR != GIT_COMMON`, detached HEAD | Reduced 2 options (no merge) | Externally managed — leave in place |

## Step 3: Determine Base Branch

The base branch is whatever this work forked from — usually named in the
plan, the conversation, or the branch's upstream. If it is not already
known, ask: "This branch split from <your best guess> - is that correct?"
Confirm before merging: merging into the wrong base is expensive to undo.

## Step 4: Present Options

**Normal repo and named-branch worktree — present exactly these 3 options:**

```
Implementation complete. What would you like to do?

1. Merge back to <base-branch> locally
2. Push and create a Pull Request
3. Keep the branch as-is (I'll handle it later)

Which option?
```

**Detached HEAD — present exactly these 2 options:**

```
Implementation complete. You're on a detached HEAD (externally managed workspace).

1. Push as new branch and create a Pull Request
2. Keep as-is (I'll handle it later)

Which option?
```

Present the menu exactly as written — concise, with every option coming
from the list above. Discarding the work happens only in response to your
human partner explicitly asking for it (see "If your human partner asks to
discard the work" below). Wait for their answer; the integration decision
is theirs.

## Step 5: Execute Choice

### Option 1: Merge Locally

```bash
# Get main repo root for CWD safety
MAIN_ROOT=$(git -C "$(git rev-parse --git-common-dir)/.." rev-parse --show-toplevel)
cd "$MAIN_ROOT"

# Merge first — verify success before removing anything
git checkout <base-branch>
git pull
git merge <feature-branch>

# Verify tests on merged result
<test command>
```

If tests fail on the merged result: stop, leave the worktree and branch in
place, and investigate — nothing has been pushed, so the merge is local
and recoverable.

Once the merged result is green: clean up the worktree (Step 6), then
delete the branch:

```bash
git branch -d <feature-branch>
```

### Option 2: Push and Create PR

```bash
git push -u origin <feature-branch>
# From a detached HEAD, name the new branch on the remote:
# git push origin HEAD:refs/heads/<new-branch>
```

Then create the pull/merge request against <base-branch> with the forge's
tooling — its CLI if one is available, or the creation URL most forges
print when you push — following the repo's PR template and conventions if
present, and report the URL to your human partner.

Keep the worktree — your human partner iterates on PR feedback there.

### Option 3: Keep As-Is

Report: "Keeping branch <name>. Worktree preserved at <path>."

### If your human partner asks to discard the work

This path exists only as a response to an explicit request to throw the
work away. Confirm first:

```
This will permanently delete:
- Branch <name>
- All commits: <commit-list>
- Worktree at <path>

Type 'discard' to confirm.
```

Wait for that exact confirmation. When it arrives:

```bash
MAIN_ROOT=$(git -C "$(git rev-parse --git-common-dir)/.." rev-parse --show-toplevel)
cd "$MAIN_ROOT"
```

Then clean up the worktree (Step 6) and force-delete the branch:

```bash
git branch -D <feature-branch>
```

## Step 6: Cleanup Workspace

**Runs for Option 1 and confirmed discards.** Options 2 and 3 always
preserve the worktree. Both callers have already changed directory to the
main repo root — worktree removal must run from outside the worktree —
and use the `GIT_DIR`/`GIT_COMMON`/`WORKTREE_PATH` values captured in
Step 2, from before that directory change.

**If `GIT_DIR == GIT_COMMON`:** Normal repo, no worktree to clean up. Done.

**If `WORKTREE_PATH` is under `.worktrees/` or `worktrees/`:** Superpowers
created this worktree — we own cleanup:

For a Fullmag Docker development group, first run its qualified
`worktree-finish ... completed` operation from a retained checkout after the
merge, drain, and consumer checks. Before removing the Git worktree, perform an
independent post-cleanup Docker inventory using both the registered
source/storage identity and historical/current Compose project IDs and volume
labels. A retained group must have only its verified current package and one
direct rollback, with no older eligible backup generations; a completed unused
group must have no private backend build/package or frontend namespace. An
empty cleanup receipt is insufficient if the independent inventory still finds
owned bytes. Record physical Docker-backing-filesystem and C: measurements
before/after separately. Preserve shared dependencies, user results/sessions,
control/provenance, and active pins. Follow the
[Fullmag Docker retention contract](../../../docs/guides/shared-build-storage.md);
if a foreign consumer, marker, or unsupported identity blocks the cleanup,
leave it intact and mark the closeout `blocked` with exact targets and next
step.

```bash
git worktree remove "$WORKTREE_PATH"
git worktree prune  # Self-healing: clean up any stale registrations
```

**If removal is refused** (`contains modified or untracked files`): the
worktree holds files that exist nowhere else — uncommitted plans, notes,
or scratch work. Never `--force` on your own initiative. Show your human
partner what is at stake and ask:

```bash
git -C "$WORKTREE_PATH" status --porcelain -uall
```

```
Worktree removal refused — these files were never committed:

<file list>

1. Commit them to <branch> before cleanup
2. Move them into <main repo root>
3. Delete them (unrecoverable)

Which?
```

Carry out the choice, then remove the worktree.

**Otherwise:** The host environment owns this workspace — leave it in
place. If your platform provides a workspace-exit tool, use it.

## Quick Reference

| Option | Merge | Push | Keep Worktree | Cleanup Branch |
|--------|-------|------|---------------|----------------|
| 1. Merge locally | yes | - | - | yes |
| 2. Create PR | - | yes | yes | - |
| 3. Keep as-is | - | - | yes | - |
| Discard (explicit request only) | - | - | - | yes (force) |

## Common Rationalizations

| Excuse | Reality |
|--------|---------|
| "Tests passed earlier this session" | Run the suite on the tree you are about to integrate. A green run only proves the tree it ran on. |
| "They obviously want it merged" | Integration is your human partner's decision. Present the menu and wait. |
| "They seem done with this feature — I'll offer to discard it" | The menu is complete as written. Discard happens only when your human partner asks for it in so many words. |
| "'Yeah, get rid of it' counts as confirmation" | Only the typed word `discard` authorizes deletion. |
| "The PR is up, so the worktree is clutter now" | PR feedback gets fixed in that worktree. It stays until the work lands. |
| "This other worktree looks stale — I'll clean it too" | Clean up only worktrees under `.worktrees/` or `worktrees/`. Everything else belongs to the host. |
| "Removal refused — `--force` is just finishing the cleanup" | The refusal means files exist only in that worktree. `--force` destroys them permanently. Show your human partner and ask. |
| "The merged-result failure is probably flaky" | A failing merged result stops everything. Branch and worktree stay put while you investigate. |
| "The base branch is obviously main" | Confirm the fork point or ask. Merging into the wrong base is expensive to undo. |
| "The push was rejected — force-push will fix it" | A rejected push means the remote moved. Investigate; force-push only on your human partner's explicit request. |
