"use client";

import { useEffect, useSyncExternalStore } from "react";

import { ControlRoomApiError, type ControlRoomApi } from "../api/ControlRoomApi";
import type { MicroLabIdentityResource, MicroLabWorkspaceResource } from "../api/apiTypes";
import { MicroLabQueue } from "./microLabQueue";
import { microLabModule } from "../remote/microLabModule";

export type MicroLabClient = ControlRoomApi["microLab"];

interface AccountState {
  readonly account: (MicroLabIdentityResource & { readonly expiryLabel: string }) | null;
  readonly pending: "login" | "check" | "workspace" | "logout" | null;
  readonly workspace?: MicroLabWorkspaceResource;
  readonly error: string | null;
}

const signedOut: AccountState = { account: null, pending: null, error: null };
const expired = "Your MicroLab session expired. Sign in again.";
const formatHint = "Enter the CLI token from MicroLab settings.";

function failureMessage(error: unknown, operation: "login" | "check" | "workspace" = "login"): string {
  const checking = operation !== "login";
  if (error instanceof ControlRoomApiError) {
    if (error.code === "unauthorized") return "Check your connection to the Fullmag API and try again.";
    if (error.code === "API_INSTANCE_MISMATCH") return "The Fullmag API restarted. Reopen Fullmag to sign in.";
    if (error.code === "microlab_two_fa_setup_required") {
      return "Complete two-factor setup in MicroLab, then sign in again.";
    }
    if (error.code === "microlab_user_inactive") return "This MicroLab account is inactive.";
    if (error.status === 401) return checking ? expired : "Sign-in was rejected. Check your MicroLab CLI token.";
    if (error.status === 403) return "Access denied. Check your account in MicroLab.";
    if (error.status === 400 && !checking) return formatHint;
    if (error.status === 429) return "Too many requests. Wait a moment and try again.";
    if (error.status === 404) return operation === "workspace"
      ? "This Fullmag API cannot list MicroLab sessions and tasks."
      : "This Fullmag API does not support MicroLab sign-in.";
  }
  if (operation === "workspace") return "Could not load sessions and tasks. Check your connection and refresh.";
  return checking
    ? "Could not verify access. Check your connection and try again."
    : "Could not sign in. Check your connection and try again.";
}

// One private handle per API client. Never publish it in React snapshots or the
// shared resource cache, which can be inspected and persisted by diagnostics.
class AccountSession {
  #handle: string | null = null;
  queue: MicroLabQueue | null = null;
  #revision = 0;
  #unsubscribe?: () => void;
  #state = signedOut;
  #listeners = new Set<() => void>();
  #expiryTimer?: ReturnType<typeof setTimeout>;

  constructor(private readonly client: MicroLabClient) {}

  subscribe = (notify: () => void) => {
    this.#listeners.add(notify);
    return () => { this.#listeners.delete(notify); };
  };

  snapshot = () => this.#state;

  #publish(state: AccountState) {
    this.#state = state;
    if (state.pending || state.account) {
      this.#unsubscribe ??= microLabModule.subscribe(this.#onModuleChange);
    } else {
      this.#unsubscribe?.();
      this.#unsubscribe = undefined;
    }
    for (const notify of this.#listeners) notify();
  }

  // Settings may be closed when another tab disables the module.
  #onModuleChange = () => {
    if (microLabModule.getSnapshot()) return;
    const handle = this.#handle;
    this.#clear(null);
    if (handle) void this.client.signOut(handle).catch(() => undefined);
  };

  #clear(error: string | null, pending: AccountState["pending"] = null) {
    this.#revision++;
    clearTimeout(this.#expiryTimer);
    this.#handle = null;
    this.queue?.close();
    this.queue = null;
    this.#publish({ account: null, error, pending });
  }

  #scheduleExpiry = () => {
    clearTimeout(this.#expiryTimer);
    if (!this.#state.account) return;
    const remaining = this.#state.account.expires_at_ms - Date.now();
    if (remaining <= 0) {
      this.#clear(expired);
      return;
    }
    this.#expiryTimer = setTimeout(this.#scheduleExpiry, Math.min(remaining, 2_147_483_647));
  };

  #accept(handle: string, { user_id, username, expires_at_ms }: MicroLabIdentityResource) {
    if (typeof handle !== "string" || !handle || typeof username !== "string" || !username.trim() ||
        !Number.isSafeInteger(user_id) || user_id <= 0 || !Number.isSafeInteger(expires_at_ms) ||
        !Number.isFinite(new Date(expires_at_ms).getTime()) || expires_at_ms <= Date.now()) {
      this.#clear(expired);
      return;
    }
    if (this.#handle !== handle) {
      this.queue?.close();
      this.queue = new MicroLabQueue(this.client, handle);
    }
    this.#handle = handle;
    const expiryLabel = new Date(expires_at_ms).toLocaleString(undefined, {
      dateStyle: "medium",
      timeStyle: "short",
    });
    this.#publish({ account: { user_id, username, expires_at_ms, expiryLabel }, pending: null, error: null });
    this.#scheduleExpiry();
  }

  signIn = async (value: string) => {
    if (!microLabModule.getSnapshot() || this.#state.pending || this.#handle) return;
    const token = value.trim();
    if (!/^[A-Za-z0-9_-]{16,512}$/.test(token)) {
      this.#clear(formatHint);
      return;
    }
    const revision = ++this.#revision;
    this.#publish({ ...signedOut, pending: "login" });
    try {
      const result = await this.client.signIn(token);
      if (revision !== this.#revision) {
        void this.client.signOut(result.session_handle).catch(() => undefined);
        return;
      }
      this.#accept(result.session_handle, result);
    } catch (error) {
      if (revision === this.#revision) this.#clear(failureMessage(error));
    }
  };

  check = () => this.#read("check");
  refreshWorkspace = () => this.#read("workspace");

  async #read(operation: "check" | "workspace") {
    const handle = this.#handle;
    const account = this.#state.account;
    if (!microLabModule.getSnapshot() || !handle || !account || this.#state.pending) return;
    if (account.expires_at_ms <= Date.now()) {
      this.#clear(expired);
      return;
    }
    const revision = this.#revision;
    this.#publish({ account, pending: operation, error: null, workspace: this.#state.workspace });
    try {
      if (operation === "workspace") {
        const workspace = await this.client.workspace(handle);
        if (revision !== this.#revision) return;
        this.#publish({ account, pending: null, error: null, workspace });
        return;
      }
      const verified = await this.client.check(handle);
      if (revision !== this.#revision) return;
      if (verified.user_id !== account.user_id) {
        this.#clear("MicroLab account changed. Sign in again.");
        return;
      }
      this.#accept(handle, verified);
    } catch (error) {
      if (revision !== this.#revision) return;
      const message = failureMessage(error, operation);
      // A Fullmag bearer rejection happens before the MicroLab route runs.
      if (error instanceof ControlRoomApiError && error.code !== "unauthorized" &&
          [401, 403, 409].includes(error.status)) {
        this.#clear(message);
      } else {
        this.#publish({ account, pending: null, error: message });
      }
    }
  }

  signOut = async () => {
    const handle = this.#handle;
    if (!handle) return;
    this.#clear(null, "logout");
    const revision = this.#revision;
    try {
      await this.client.signOut(handle);
      if (revision === this.#revision) this.#clear(null);
    } catch {
      if (revision === this.#revision) {
        this.#clear("Signed out locally. Fullmag could not confirm removal of the server session.");
      }
    }
  };
}

const sessions = new WeakMap<MicroLabClient, AccountSession>();

function forClient(client: MicroLabClient) {
  let session = sessions.get(client);
  if (!session) {
    session = new AccountSession(client);
    sessions.set(client, session);
  }
  return session;
}

export function useMicroLabSession(client: MicroLabClient) {
  const session = forClient(client);
  const state = useSyncExternalStore(session.subscribe, session.snapshot, () => signedOut);
  useEffect(() => { void session.check(); }, [session]);
  return { ...state, signIn: session.signIn, check: session.check, signOut: session.signOut };
}

export function useMicroLabWorkspace(client: MicroLabClient) {
  const session = forClient(client);
  const state = useSyncExternalStore(session.subscribe, session.snapshot, () => signedOut);
  const ready = state.account !== null && state.pending !== "check";
  useEffect(() => {
    if (!ready) return;
    void session.refreshWorkspace();
    const onVisibilityChange = () => {
      if (document.visibilityState === "visible") void session.refreshWorkspace();
    };
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => document.removeEventListener("visibilitychange", onVisibilityChange);
  }, [ready, session]);
  return { ...state, refresh: session.refreshWorkspace, queue: session.queue };
}
