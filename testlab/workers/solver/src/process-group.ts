import type { ChildProcess } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";

// Both adapters spawn a dedicated process group on POSIX. A closed pipe or a
// dead supervisor need not mean its descendants have released their device.
export function bindGroupCancellation(child: ChildProcess, abort: AbortSignal): void {
  if (!child.pid) return;
  const pid = child.pid;
  const send = (signal: NodeJS.Signals) => {
    try {
      if (process.platform === "win32") child.kill(signal);
      else process.kill(-pid, signal);
    } catch {
      // Check the group independently after close. Never signal a reused PID.
    }
  };
  let force: NodeJS.Timeout | undefined;
  const cancel = () => {
    send("SIGTERM");
    force = setTimeout(() => send("SIGKILL"), 2500);
    force.unref();
  };
  const dispose = () => {
    clearTimeout(force);
    abort.removeEventListener("abort", cancel);
  };
  child.once("close", dispose);
  child.once("error", dispose);
  if (abort.aborted) cancel();
  else abort.addEventListener("abort", cancel, { once: true });
}

export async function drainNativeGroup(pid: number | undefined, successful: boolean): Promise<boolean> {
  if (!pid) return false;
  if (process.platform === "win32") return successful;
  const state = () => {
    try {
      process.kill(-pid, 0);
      return "running";
    } catch (error) {
      return (error as NodeJS.ErrnoException).code === "ESRCH" ? "empty" : "unknown";
    }
  };
  for (const signal of ["SIGTERM", "SIGKILL"] as const) {
    const current = state();
    if (current !== "running") return current === "empty";
    try { process.kill(-pid, signal); } catch { return state() === "empty"; }
    for (let i = 0; i < 20; i++) {
      await delay(50);
      const next = state();
      if (next !== "running") return next === "empty";
    }
  }
  return state() === "empty";
}
