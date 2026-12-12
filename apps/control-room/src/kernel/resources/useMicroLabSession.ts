"use client";

import { useEffect, useSyncExternalStore } from "react";

import { ControlRoomApiError, type ControlRoomApi } from "../api/ControlRoomApi";
import type { MicroLabIdentityResource } from "../api/apiTypes";

export type MicroLabClient = ControlRoomApi["microLab"];

interface AccountState {
  readonly account: (MicroLabIdentityResource & { readonly expiryLabel: string }) | null;
  readonly pending: "login" | "check" | "logout" | null;
  readonly error: string | null;
}

const signedOut: AccountState = { account: null, pending: null, error: null };
const expired = "Your MicroLab session expired. Sign in again.";
const formatHint = "Enter the CLI token from MicroLab settings.";

function failureMessage(error: unknown, checking = false): string {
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
    if (error.status === 404) return "This Fullmag API does not support MicroLab sign-in.";
  }
  return checking
    ? "Could not verify access. Check your connection and try again."
    : "Could not sign in. Check your connection and try again.";
}

// One private handle per API client. Never publish it in React snapshots or the
// shared resource cache, which can be inspected and persisted by diagnostics.
class AccountSession {
  #handle: string | null = null;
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
    for (const notify of this.#listeners) notify();
  }

  #clear(error: string | null, pending: AccountState["pending"] = null) {
    clearTimeout(this.#expiryTimer);
    this.#handle = null;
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
    this.#handle = handle;
    const expiryLabel = new Date(expires_at_ms).toLocaleString(undefined, {
      dateStyle: "medium",
      timeStyle: "short",
    });
    this.#publish({ account: { user_id, username, expires_at_ms, expiryLabel }, pending: null, error: null });
    this.#scheduleExpiry();
  }

  signIn = async (value: string) => {
    if (this.#state.pending || this.#handle) return;
    const token = value.trim();
    if (!/^[A-Za-z0-9_-]{16,512}$/.test(token)) {
      this.#clear(formatHint);
      return;
    }
    this.#publish({ ...signedOut, pending: "login" });
    try {
      const result = await this.client.signIn(token);
      this.#accept(result.session_handle, result);
    } catch (error) {
      this.#clear(failureMessage(error));
    }
  };

  check = async () => {
    const handle = this.#handle;
    const account = this.#state.account;
    if (!handle || !account || this.#state.pending) return;
    if (account.expires_at_ms <= Date.now()) {
      this.#clear(expired);
      return;
    }
    this.#publish({ account, pending: "check", error: null });
    try {
      const verified = await this.client.check(handle);
      if (this.#handle !== handle) return;
      if (verified.user_id !== account.user_id) {
        this.#clear("MicroLab account changed. Sign in again.");
        return;
      }
      this.#accept(handle, verified);
    } catch (error) {
      if (this.#handle !== handle) return;
      const message = failureMessage(error, true);
      // A Fullmag bearer rejection happens before the MicroLab route runs.
      if (error instanceof ControlRoomApiError && error.code !== "unauthorized" &&
          [401, 403, 409].includes(error.status)) {
        this.#clear(message);
      } else {
        this.#publish({ account, pending: null, error: message });
      }
    }
  };

  signOut = async () => {
    const handle = this.#handle;
    if (!handle) return;
    this.#clear(null, "logout");
    try {
      await this.client.signOut(handle);
      this.#clear(null);
    } catch {
      this.#clear("Signed out locally. Fullmag could not confirm removal of the server session.");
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
