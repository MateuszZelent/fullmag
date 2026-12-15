"use client";

import { CircleCheck, ExternalLink, KeyRound, LogOut, RefreshCw } from "lucide-react";
import { useId, useLayoutEffect, useRef, type FormEvent } from "react";

import { microLabModule, useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import { useMicroLabSession, type MicroLabClient } from "@/kernel/resources/useMicroLabSession";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { Switch } from "@/shared/ui/Switch";

const CLI_TOKENS_URL = "https://amucontainers.orion.zfns.eu.org/dashboard/settings/cli-tokens";

export function MicroLabAccountSettings({ client }: { readonly client?: MicroLabClient }) {
  const enabled = useMicroLabEnabled();
  return (
    <section aria-labelledby="fm-microlab-title" className="fm-start-section fm-start-account">
      <div className="fm-start-section__head">
        <h2 className="fm-start-section__title" id="fm-microlab-title">Integrations</h2>
      </div>
      <div className="fm-start-setting">
        <label htmlFor="fm-microlab-enabled">Enable MicroLab</label>
        <Switch
          checked={enabled}
          id="fm-microlab-enabled"
          onCheckedChange={microLabModule.setEnabled}
        />
      </div>
      {enabled && (client?.available() ? (
        <MicroLabAccountPanel client={client} />
      ) : (
        <p className="fm-start-account__note">Open the local Fullmag workspace to sign in to MicroLab.</p>
      ))}
    </section>
  );
}

export function MicroLabAccountPanel({ client }: { readonly client: MicroLabClient }) {
  const { account, pending, error, signIn, check, signOut } = useMicroLabSession(client);
  const id = useId();
  const input = useRef<HTMLInputElement>(null);

  // React can reuse the password field across two different API clients.
  useLayoutEffect(() => {
    if (input.current) input.current.value = "";
  }, [client]);

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!input.current || pending) return;
    const value = input.current.value;
    input.current.value = "";
    void signIn(value);
  }

  return (
    <div className="fm-start-account__panel">
      {account ? (
        <ConnectedAccount
          account={account}
          checking={pending === "check" || pending === "workspace"}
          error={error}
          check={check}
          signOut={signOut}
        />
      ) : (
        <form autoComplete="off" className="fm-start-account__form" onSubmit={submit}>
          <div className="fm-start-account__row">
            <label className="fm-start-account__label" htmlFor={`${id}-token`}>
              <KeyRound aria-hidden="true" />
              MicroLab CLI token
            </label>
            <a className="fm-start-link" href={CLI_TOKENS_URL} rel="noopener noreferrer" target="_blank">
              Generate token in MicroLab <ExternalLink aria-hidden="true" />
            </a>
          </div>
          <div className="fm-start-account__fields">
            <Input
              aria-describedby={error ? `${id}-help ${id}-error` : `${id}-help`}
              autoCapitalize="none"
              autoComplete="off"
              disabled={pending !== null}
              id={`${id}-token`}
              placeholder="Paste your CLI token"
              ref={input}
              required
              spellCheck={false}
              type="password"
            />
            <Button disabled={pending !== null} type="submit" variant="primary">
              {pending === "login" ? "Signing in…" : pending === "logout" ? "Signing out…" : "Sign in"}
            </Button>
          </div>
          <p className="fm-start-account__note" id={`${id}-help`}>
            Use a token from amucontainers.orion.zfns.eu.org. Remote tabs can reopen while your sign-in is valid.
            {client.resumeTarget?.() && <> For all trusted Windows or WSL Docker builds, run <code>just microlab-login</code> in your terminal, then reload. Use <code>just microlab-forget</code> to remove the saved token.</>}
          </p>
        </form>
      )}
      {error && <p id={`${id}-error`} role="alert">{error}</p>}
    </div>
  );
}

type Session = ReturnType<typeof useMicroLabSession>;

function ConnectedAccount({ account, checking, error, check, signOut }: {
  readonly account: NonNullable<Session["account"]>;
  readonly checking: boolean;
  readonly error: string | null;
  readonly check: Session["check"];
  readonly signOut: Session["signOut"];
}) {
  return (
    <div className="fm-start-account__row">
      <div className="fm-start-account__identity" role="status">
        <div className="fm-start-account__label">
          {!error && !checking && <CircleCheck aria-hidden="true" />}
          <strong>{account.username}</strong>
        </div>
        <p className="fm-start-account__note">
          {checking ? "Checking access…" : error ? "Access unconfirmed" : "Signed in"} · Expires{" "}
          <time dateTime={new Date(account.expires_at_ms).toISOString()}>
            {account.expiryLabel}
          </time>
        </p>
      </div>
      <div className="fm-start-account__actions">
        <Button disabled={checking} onClick={() => void check()} size="sm" type="button">
          <RefreshCw aria-hidden="true" data-icon="inline-start" />
          {checking ? "Checking…" : "Check access"}
        </Button>
        <Button onClick={() => void signOut()} size="sm" type="button" variant="ghost">
          <LogOut aria-hidden="true" data-icon="inline-start" />
          Sign out
        </Button>
      </div>
    </div>
  );
}
