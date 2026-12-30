"use client";

import {
  Cpu,
  ExternalLink,
  Eye,
  EyeOff,
  HardDriveDownload,
  KeyRound,
  Layers,
  RotateCcw,
  ShieldCheck,
} from "lucide-react";
import { useId, useRef, useState, type FormEvent } from "react";

import { useMicroLabSession, type MicroLabClient } from "@/kernel/resources/useMicroLabSession";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Checkbox } from "@/shared/ui/Checkbox";
import { DisabledReason } from "@/shared/ui/DisabledReason";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@/shared/ui/InputGroup";

import { MicroLabAccessAction } from "./MicroLabAccess";

export const MICROLAB_CLI_TOKENS_URL =
  "https://amucontainers.orion.zfns.eu.org/dashboard/settings/cli-tokens";

export interface MicroLabTokenFormProps {
  readonly client: MicroLabClient;
  readonly compact?: boolean;
}

const clientInstanceKeys = new WeakMap<MicroLabClient, number>();
let nextClientInstanceKey = 1;

function getClientInstanceKey(client: MicroLabClient): number {
  let key = clientInstanceKeys.get(client);
  if (!key) {
    key = nextClientInstanceKey++;
    clientInstanceKeys.set(client, key);
  }
  return key;
}

export function MicroLabTokenForm(props: MicroLabTokenFormProps) {
  return <MicroLabTokenFormInner key={getClientInstanceKey(props.client)} {...props} />;
}

function MicroLabTokenFormInner({ client, compact = false }: MicroLabTokenFormProps) {
  const {
    pending,
    error,
    device,
    hostTokenSaved,
    signIn,
    resumeWithHostToken,
    forgetHostToken,
  } = useMicroLabSession(client);
  const id = useId();
  const inputRef = useRef<HTMLInputElement>(null);
  const canPersistOnHost = Boolean(client.resumeTarget?.());
  const [tokenDraft, setTokenDraft] = useState("");
  const [touched, setTouched] = useState(false);
  const [revealed, setRevealed] = useState(false);
  const [rememberOverride, setRememberOverride] = useState<boolean | null>(null);
  const rememberOnHost = rememberOverride ?? device?.preferences?.remember_on_host ?? canPersistOnHost;

  const savedOnHost = Boolean(device?.host_token_saved || hostTokenSaved);
  const needsForget = savedOnHost && !rememberOnHost;
  const busy = pending !== null;
  const trimmedToken = tokenDraft.trim();
  const trimmedEmpty = trimmedToken.length === 0;
  const formatInvalid =
    touched && !trimmedEmpty && !/^[A-Za-z0-9_-]{16,512}$/.test(trimmedToken);
  const isInvalid = Boolean(error) || formatInvalid;

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy || needsForget) return;
    const rawValue = tokenDraft || inputRef.current?.value || "";
    setTokenDraft("");
    setTouched(false);
    setRevealed(false);
    if (inputRef.current) {
      inputRef.current.value = "";
    }
    if (!rawValue) return;
    void signIn(rawValue, canPersistOnHost ? { rememberOnHost } : undefined);
  }

  const submitButton = (
    <Button
      className="fm-ml-auth-form__submit"
      disabled={busy || trimmedEmpty || needsForget}
      type="submit"
      variant="primary"
    >
      {pending === "login"
        ? "Signing in…"
        : pending === "logout"
          ? "Signing out…"
          : "Sign in"}
    </Button>
  );

  return (
    <div className="fm-ml-auth-box" data-compact={compact ? "true" : undefined}>
      {savedOnHost && (
        <div className="fm-ml-host-vault" role="region" aria-label="Saved host token">
          <div className="fm-ml-host-vault__copy">
            <div className="fm-ml-host-vault__head">
              <Badge variant="accent">
                <ShieldCheck aria-hidden="true" size={12} />
                Host token saved
              </Badge>
            </div>
            <p className="fm-ml-host-vault__desc">
              Resume your saved login or sign in with a new token to replace it.
            </p>
          </div>
          <div className="fm-ml-host-vault__actions">
            <Button
              disabled={busy}
              onClick={() => void resumeWithHostToken()}
              size="sm"
              type="button"
              variant="primary"
            >
              <RotateCcw aria-hidden="true" data-icon="inline-start" />
              {pending === "login" ? "Resuming…" : "Resume with saved host token"}
            </Button>
            <MicroLabAccessAction forget disabled={busy} onConfirm={forgetHostToken} />
          </div>
        </div>
      )}

      <form
        aria-label="Sign in to MicroLab"
        autoComplete="off"
        className="fm-start-account__form fm-ml-auth-form"
        noValidate
        onSubmit={handleSubmit}
      >
        <div className="fm-start-account__row fm-ml-auth-form__head">
          <label className="fm-start-account__label" htmlFor={`${id}-token`}>
            <KeyRound aria-hidden="true" size={14} />
            MicroLab CLI token
          </label>
          <a
            className="fm-start-link fm-ml-auth-form__token-link"
            href={MICROLAB_CLI_TOKENS_URL}
            rel="noopener noreferrer"
            target="_blank"
          >
            Generate token in MicroLab <ExternalLink aria-hidden="true" size={13} />
          </a>
        </div>

        <div className="fm-start-account__fields fm-ml-auth-form__fields">
          <InputGroup className="fm-ml-auth-form__input-group">
            <InputGroupAddon align="inline-start">
              <KeyRound aria-hidden="true" size={14} />
            </InputGroupAddon>
            <InputGroupInput
              aria-describedby={
                error || formatInvalid ? `${id}-help ${id}-error` : `${id}-help`
              }
              aria-invalid={isInvalid || undefined}
              autoCapitalize="none"
              autoComplete="off"
              autoCorrect="off"
              disabled={busy}
              id={`${id}-token`}
              onBlur={() => {
                if (tokenDraft.length > 0) setTouched(true);
              }}
              onChange={(event) => setTokenDraft(event.target.value)}
              placeholder="Paste your CLI token"
              ref={inputRef}
              spellCheck={false}
              type={revealed ? "text" : "password"}
              value={tokenDraft}
            />
            <InputGroupAddon align="inline-end">
              <InputGroupButton
                aria-describedby={`${id}-reveal-warning`}
                aria-label={revealed ? "Hide CLI token" : "Show CLI token"}
                aria-pressed={revealed}
                disabled={busy}
                onClick={() => setRevealed((prev) => !prev)}
                title={revealed ? "Hide CLI token" : "Show CLI token"}
              >
                {revealed ? (
                  <EyeOff aria-hidden="true" size={14} />
                ) : (
                  <Eye aria-hidden="true" size={14} />
                )}
              </InputGroupButton>
            </InputGroupAddon>
          </InputGroup>
          <span className="sr-only" id={`${id}-reveal-warning`}>
            Displays your CLI token as plain text on screen.
          </span>

          {!busy && trimmedEmpty && !needsForget ? (
            <DisabledReason
              className="fm-ml-auth-form__submit-wrap"
              reason="Paste your MicroLab CLI token to sign in."
            >
              {submitButton}
            </DisabledReason>
          ) : (
            submitButton
          )}
        </div>

        {canPersistOnHost && (
          <label className="fm-ml-auth-form__remember" htmlFor={`${id}-remember`}>
            <Checkbox
              aria-describedby={`${id}-help`}
              checked={rememberOnHost}
              disabled={busy}
              id={`${id}-remember`}
              onChange={(event) => {
                setRememberOverride(event.target.checked);
              }}
            />
            <span>Remember encrypted token on this trusted host</span>
          </label>
        )}

        <p aria-live="polite" className="fm-start-account__note" id={`${id}-help`}>
          {needsForget
            ? "To sign in temporarily, select Forget saved host token first."
            : "Use a token from amucontainers.orion.zfns.eu.org. Remote tabs can reopen while your sign-in is valid."}
        </p>
      </form>

      {(error || formatInvalid) && (
        <p className="fm-ml-auth-form__error" id={`${id}-error`} role="alert">
          {error ?? "Enter a valid CLI token (16–512 letters, digits, hyphens, or underscores)."}
        </p>
      )}
    </div>
  );
}

export interface MicroLabAuthCardProps {
  readonly client?: MicroLabClient;
  readonly onSettings?: () => void;
}

export function MicroLabAuthCard({ client, onSettings }: MicroLabAuthCardProps) {
  const available = Boolean(client?.available());

  return (
    <section aria-labelledby="fm-ml-onboarding-title" className="fm-ml-onboarding-wrap">
      <header className="fm-prefs-head">
        <h1>MicroLab</h1>
        {onSettings && <Button onClick={onSettings} size="sm" type="button" variant="ghost">Account settings</Button>}
      </header>
      <div className="fm-ml-auth-card">
        <div className="fm-ml-auth-card__pitch">
          <div className="fm-ml-emblem"><Cpu aria-hidden="true" size={25} /></div>
          <h2 className="fm-ml-auth-card__title" id="fm-ml-onboarding-title">PCSS MicroLab</h2>
          <p className="fm-ml-auth-card__lead">Use Proxima GPUs and CPU nodes for simulations and parameter sweeps.</p>
          <ul className="fm-ml-auth-card__features">
            <li className="fm-ml-auth-card__feature" data-domain="visualization">
              <span className="fm-ml-auth-card__feature-icon" aria-hidden="true"><Cpu size={16} /></span>
              <div><strong>Interactive sessions</strong><p>Control a remote simulation from the workspace.</p></div>
            </li>
            <li className="fm-ml-auth-card__feature" data-domain="study">
              <span className="fm-ml-auth-card__feature-icon" aria-hidden="true"><Layers size={16} /></span>
              <div><strong>Parallel sweeps</strong><p>Split a field sweep across Slurm workers.</p></div>
            </li>
            <li className="fm-ml-auth-card__feature" data-domain="physics">
              <span className="fm-ml-auth-card__feature-icon" aria-hidden="true"><HardDriveDownload size={16} /></span>
              <div><strong>Result sync</strong><p>Copy verified Zarr results to a local folder.</p></div>
            </li>
          </ul>
        </div>

        <div className="fm-ml-auth-card__pane">
          <div className="fm-ml-auth-card__pane-head">
            <h3>Sign in to MicroLab</h3>
            <p>
              Sign in through the local FullMag server. Remote workspaces do not receive your token.
            </p>
          </div>

          {available && client ? (
            <MicroLabTokenForm client={client} />
          ) : (
            <div className="fm-ml-auth-card__unavailable" role="status">
              <p>Open the local Fullmag workspace to sign in to MicroLab.</p>
            </div>
          )}
        </div>
      </div>
    </section>
  );
}
