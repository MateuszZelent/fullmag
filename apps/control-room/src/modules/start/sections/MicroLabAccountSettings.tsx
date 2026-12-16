"use client";

import { CircleCheck, LogOut, RefreshCw, ShieldCheck, Trash2 } from "lucide-react";
import { useId, useState } from "react";

import { microLabModule, useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import { useMicroLabSession, type MicroLabClient } from "@/kernel/resources/useMicroLabSession";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Switch } from "@/shared/ui/Switch";

import { MicroLabTokenForm } from "./MicroLabAuthCard";

export function MicroLabAccountSettings({ client }: { readonly client?: MicroLabClient }) {
  const enabled = useMicroLabEnabled();
  const sectionId = useId();
  const titleId = `${sectionId}-title`;
  const switchId = `${sectionId}-enabled`;
  const labelId = `${sectionId}-enabled-label`;
  const hintId = `${sectionId}-enabled-hint`;
  const [settingError, setSettingError] = useState<string | null>(null);

  async function setEnabled(next: boolean) {
    setSettingError(null);
    try {
      if (client?.available()) await microLabModule.setEnabledFromClient(next, client);
      else microLabModule.setEnabled(next);
    } catch {
      setSettingError("MicroLab settings changed in another local Fullmag build. Refresh and try again.");
    }
  }

  return (
    <section aria-labelledby={titleId} className="fm-start-section fm-start-account">
      <div className="fm-start-section__head fm-start-account__head">
        <h2 className="fm-start-section__title" id={titleId}>Integrations</h2>
        {enabled && client?.available() ? (
          <AccountStatusBadge client={client} />
        ) : (
          <Badge variant="secondary">{enabled ? "Local only" : "Disabled"}</Badge>
        )}
      </div>
      <div className="fm-start-setting fm-start-account__toggle-row">
        <div className="fm-start-account__toggle-copy">
          <label htmlFor={switchId} id={labelId}>Enable MicroLab</label>
          <span className="fm-start-account__toggle-hint" id={hintId}>
            Expose the MicroLab Compute Hub, remote GPU sessions, and headless Slurm sweeps.
          </span>
        </div>
        <Switch
          aria-describedby={hintId}
          aria-labelledby={labelId}
          checked={enabled}
          id={switchId}
          onCheckedChange={(next) => void setEnabled(next)}
        />
      </div>
      {settingError && <p className="fm-ml-auth-form__error" role="alert">{settingError}</p>}
      {client?.available() && <MicroLabProfileSettings client={client} />}
      {enabled && (client?.available() ? (
        <MicroLabAccountPanel client={client} />
      ) : (
        <p className="fm-start-account__note">Open the local Fullmag workspace to sign in to MicroLab.</p>
      ))}
    </section>
  );
}

function MicroLabProfileSettings({ client }: { readonly client: MicroLabClient }) {
  const { device, updateProfilePreferences } = useMicroLabSession(client);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const preferences = device?.preferences;
  if (!preferences) return null;

  async function update(patch: { readonly remember_on_host?: boolean; readonly auto_sign_in?: boolean }) {
    setPending(true);
    setError(null);
    try {
      await updateProfilePreferences(patch);
    } catch {
      setError("MicroLab preferences changed elsewhere or the shared profile is unavailable. Refresh and try again.");
    } finally {
      setPending(false);
    }
  }

  return (
    <div aria-label="Shared Windows-user MicroLab settings" className="fm-start-account__profile-settings" role="group">
      <label className="fm-start-setting fm-start-account__toggle-row">
        <span className="fm-start-account__toggle-copy">
          <span className="fm-start-account__label">Remember encrypted token on this host</span>
          <span className="fm-start-account__toggle-hint">
            Available to trusted Fullmag builds for this Windows user.
          </span>
        </span>
        <Switch
          checked={preferences.remember_on_host}
          disabled={pending}
          onCheckedChange={(remember_on_host) => void update({ remember_on_host })}
        />
      </label>
      <label className="fm-start-setting fm-start-account__toggle-row">
        <span className="fm-start-account__toggle-copy">
          <span className="fm-start-account__label">Sign in automatically</span>
          <span className="fm-start-account__toggle-hint">
            Resume saved access when a local Fullmag build opens.
          </span>
        </span>
        <Switch
          checked={preferences.auto_sign_in}
          disabled={pending || !preferences.remember_on_host || !device?.host_token_saved}
          onCheckedChange={(auto_sign_in) => void update({ auto_sign_in })}
        />
      </label>
      {error && <p className="fm-ml-auth-form__error" role="alert">{error}</p>}
    </div>
  );
}

function AccountStatusBadge({ client }: { readonly client: MicroLabClient }) {
  const { account, paused, connectionHealth, hostTokenSaved, device } = useMicroLabSession(client);
  if (account) {
    if (paused) return <Badge variant="warning">Sync paused</Badge>;
    if (connectionHealth === "degraded") return <Badge variant="warning">Degraded</Badge>;
    return <Badge variant="success">Connected</Badge>;
  }
  if (hostTokenSaved || device?.host_token_saved) {
    return <Badge variant="accent">Host token saved</Badge>;
  }
  return <Badge variant="default">Signed out</Badge>;
}

export function MicroLabAccountPanel({ client }: { readonly client: MicroLabClient }) {
  const {
    account,
    pending,
    error,
    hostTokenSaved,
    device,
    check,
    signOut,
    forgetHostToken,
  } = useMicroLabSession(client);

  if (!account) {
    return (
      <div className="fm-start-account__panel">
        <MicroLabTokenForm client={client} compact />
      </div>
    );
  }

  const savedOnHost = Boolean(hostTokenSaved || device?.host_token_saved);

  return (
    <div className="fm-start-account__panel">
      <ConnectedAccount
        account={account}
        checking={pending === "check" || pending === "workspace"}
        error={error}
        savedOnHost={savedOnHost}
        check={check}
        forgetHostToken={forgetHostToken}
        signOut={signOut}
      />
      {error && (
        <p className="fm-ml-auth-form__error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

type Session = ReturnType<typeof useMicroLabSession>;

function ConnectedAccount({
  account,
  checking,
  error,
  savedOnHost,
  check,
  forgetHostToken,
  signOut,
}: {
  readonly account: NonNullable<Session["account"]>;
  readonly checking: boolean;
  readonly error: string | null;
  readonly savedOnHost: boolean;
  readonly check: Session["check"];
  readonly forgetHostToken: Session["forgetHostToken"];
  readonly signOut: Session["signOut"];
}) {
  return (
    <div className="fm-start-account__row fm-start-account__connected">
      <div className="fm-start-account__identity" role="status">
        <div className="fm-start-account__label">
          {!error && !checking && <CircleCheck aria-hidden="true" size={15} />}
          <strong>{account.username}</strong>
          {savedOnHost && (
            <Badge variant="accent">
              <ShieldCheck aria-hidden="true" size={11} />
              Host token saved
            </Badge>
          )}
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
        {savedOnHost && (
          <Button
            disabled={checking}
            onClick={() => void forgetHostToken()}
            size="sm"
            type="button"
            variant="ghost"
          >
            <Trash2 aria-hidden="true" data-icon="inline-start" />
            Forget saved host token
          </Button>
        )}
        <Button onClick={() => void signOut()} size="sm" type="button" variant="ghost">
          <LogOut aria-hidden="true" data-icon="inline-start" />
          Sign out
        </Button>
      </div>
    </div>
  );
}
