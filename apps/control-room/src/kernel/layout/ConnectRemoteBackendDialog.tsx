"use client";

import { useState, useSyncExternalStore } from "react";
import { CheckCircle2, Eye, EyeOff, Globe, Loader2, Server, ShieldAlert, X } from "lucide-react";

import {
  getBridgedDesktopOrigin,
  parseRemoteBackendUrl,
  previewRemoteSessionStatusUrl,
  subscribeBridgedDesktopOrigin,
} from "@/kernel/api/apiRuntimeTarget";
import { homeView } from "@/kernel/layout/homeView";
import { instanceTabs } from "@/kernel/layout/instanceTabs";
import { sessionPreviewSelection } from "@/kernel/layout/sessionPreviewSelection";
import type { MicroLabClient } from "@/kernel/resources/useMicroLabSession";
import { MicroLabRemoteLauncher } from "@/modules/start/public";
import { useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import {
  deriveRemoteBackendLabel,
  remoteBackends,
  testRemoteBackendConnection,
  type RemoteBackendKind,
  type RemoteBackendTestResult,
} from "@/kernel/remote/remoteBackends";
import { Button } from "@/shared/ui/Button";
import { Checkbox } from "@/shared/ui/Checkbox";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";
import { Input } from "@/shared/ui/Input";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";

export interface ConnectRemoteBackendDialogProps {
  readonly microLab?: MicroLabClient;
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}

export function ConnectRemoteBackendDialog(props: ConnectRemoteBackendDialogProps) {
  const microLabEnabled = useMicroLabEnabled();
  if (props.open && microLabEnabled && props.microLab?.available()) {
    return <RemoteLauncher client={props.microLab} onOpenChange={props.onOpenChange} />;
  }
  return (
    <ConnectRemoteBackendDialogForm
      key={microLabEnabled ? "enabled" : "disabled"}
      {...props}
      microLabEnabled={microLabEnabled}
    />
  );
}

function RemoteLauncher({ client, onOpenChange }: {
  client: MicroLabClient;
  onOpenChange: (open: boolean) => void;
}) {
  const [manual, setManual] = useState(false);
  if (manual) return <ConnectRemoteBackendDialogForm open microLabEnabled onOpenChange={onOpenChange} />;
  return (
    <Dialog open onOpenChange={onOpenChange}>
      <DialogContent className="fm-remote-launcher">
        <DialogHeader>
          <span className="fm-ml-logo"><Server size={19} aria-hidden="true" /></span>
          <div>
            <DialogTitle>Remote · MicroLab</DialogTitle>
            <DialogDescription>Run Fullmag on MicroLab</DialogDescription>
          </div>
          <Button type="button" variant="ghost" size="sm" onClick={() => setManual(true)}>
            Connect to an existing server
          </Button>
          <DialogClose asChild><Button type="button" variant="ghost" size="icon" aria-label="Close">
            <X size={17} aria-hidden="true" />
          </Button></DialogClose>
        </DialogHeader>
        <div className="fm-dialog__body">
          <MicroLabRemoteLauncher client={client} onBackground={() => onOpenChange(false)} />
        </div>
      </DialogContent>
    </Dialog>
  );
}

function RemoteApiTokenField({
  authToken,
  onChange,
}: {
  readonly authToken: string;
  readonly onChange: (value: string) => void;
}) {
  const [showToken, setShowToken] = useState(false);
  return (
    <label className="flex flex-col gap-1.5" htmlFor="fm-remote-backend-token">
      <span className="text-fm-xs font-medium text-fm-secondary">
        Fullmag API token (Bearer, optional)
      </span>
      <div className="flex items-center gap-1.5">
        <Input
          autoComplete="off"
          className="flex-1"
          id="fm-remote-backend-token"
          placeholder="Paste FULLMAG_API_AUTH_TOKEN if required"
          type={showToken ? "text" : "password"}
          value={authToken}
          onChange={(event) => onChange(event.target.value)}
        />
        <Button
          aria-label={showToken ? "Hide auth token" : "Show auth token"}
          onClick={() => setShowToken((prev) => !prev)}
          size="icon"
          type="button"
          variant="ghost"
        >
          {showToken ? <EyeOff aria-hidden="true" size={14} /> : <Eye aria-hidden="true" size={14} />}
        </Button>
      </div>
      <span className="text-[11px] text-fm-muted">
        Kept in <code>sessionStorage</code> for this browser tab only — never saved to <code>localStorage</code> or URLs.
      </span>
    </label>
  );
}

function RemoteTestStatus({ testResult }: { readonly testResult: RemoteBackendTestResult }) {
  return (
    <div
      className={`flex items-start gap-2 rounded-md border px-3 py-2 text-fm-xs ${
        testResult.ok
          ? "border-teal-500/40 bg-teal-500/10 text-teal-200"
          : "border-red-500/40 bg-red-500/10 text-red-200"
      }`}
      role={testResult.ok ? "status" : "alert"}
    >
      {testResult.ok ? (
        <CheckCircle2 aria-hidden="true" className="mt-0.5 shrink-0 text-teal-400" size={15} />
      ) : (
        <ShieldAlert aria-hidden="true" className="mt-0.5 shrink-0 text-red-400" size={15} />
      )}
      <div className="flex flex-col gap-0.5">
        {testResult.ok ? (
          <>
            <strong>Connected ({testResult.latencyMs} ms)</strong>
            <span>
              {testResult.sessionCount === 0
                ? "Backend reachable · no active simulations yet."
                : `Backend reachable · ${testResult.sessionCount} active simulation${testResult.sessionCount === 1 ? "" : "s"}.`}
            </span>
          </>
        ) : (
          <>
            <strong>Connection failed ({testResult.latencyMs} ms)</strong>
            <span>{testResult.error}</span>
          </>
        )}
      </div>
    </div>
  );
}

function getRemoteFormState(
  baseUrl: string,
  effectiveKind: RemoteBackendKind,
  bridgedDesktopOrigin: string | null,
  hasAuthToken: boolean,
  useCredentials: boolean,
) {
  const options = { bridgedDesktopOrigin, hasAuthToken, useCredentials };
  const hasUrl = baseUrl.trim().length > 0;
  const parsedUrl = hasUrl ? parseRemoteBackendUrl(baseUrl, options) : null;
  return {
    placeholder: bridgedDesktopOrigin ? "http://localhost:8081" : "https://your-fullmag-server.example/api",
    preview: previewRemoteSessionStatusUrl(baseUrl, options),
    error: parsedUrl && !parsedUrl.ok ? parsedUrl.error : null,
    suggestedLabel: hasUrl ? deriveRemoteBackendLabel(baseUrl, effectiveKind) : "",
    valid: parsedUrl?.ok === true,
  };
}

function ConnectRemoteBackendDialogForm({
  open,
  onOpenChange,
  microLabEnabled,
}: ConnectRemoteBackendDialogProps & { readonly microLabEnabled: boolean }) {
  const [kind, setKind] = useState<RemoteBackendKind>("direct");
  const effectiveKind = microLabEnabled ? kind : "direct";
  const [baseUrl, setBaseUrl] = useState("");
  const [authToken, setAuthToken] = useState("");
  const [useCredentials, setUseCredentials] = useState(false);
  const [label, setLabel] = useState("");
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<RemoteBackendTestResult | null>(null);
  const [submitError, setSubmitError] = useState<string | null>(null);

  const handleKindChange = (next: string) => {
    const nextKind: RemoteBackendKind =
      next === "microlab" && microLabEnabled ? "microlab" : "direct";
    setKind(nextKind);
    setUseCredentials(nextKind === "microlab");
    setTestResult(null);
    setSubmitError(null);
  };

  const handleTest = async () => {
    setTesting(true);
    setTestResult(null);
    setSubmitError(null);
    try {
      const result = await testRemoteBackendConnection({
        baseUrl,
        kind: effectiveKind,
        authToken,
        useCredentials,
      });
      setTestResult(result);
    } finally {
      setTesting(false);
    }
  };

  const handleConnect = () => {
    setSubmitError(null);
    try {
      const created = remoteBackends.connect({
        kind: effectiveKind,
        baseUrl,
        authToken,
        useCredentials,
        label,
      });
      instanceTabs.activate(null);
      sessionPreviewSelection.select(null);
      homeView.close();
      remoteBackends.activate(created.id);
      onOpenChange(false);
      // Reset transient form state after connecting
      setTestResult(null);
      setSubmitError(null);
    } catch (error) {
      setSubmitError(error instanceof Error ? error.message : "Unable to connect to remote backend.");
    }
  };

  const bridgedDesktopOrigin = useSyncExternalStore(
    subscribeBridgedDesktopOrigin,
    getBridgedDesktopOrigin,
    () => null,
  );
  const url = getRemoteFormState(
    baseUrl,
    effectiveKind,
    bridgedDesktopOrigin,
    authToken.trim().length > 0,
    useCredentials,
  );
  const canSubmit = url.valid && !testing;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-lg">
        <DialogHeader>
          <div className="flex items-center gap-2">
            <Globe aria-hidden="true" className="text-teal-400" size={18} />
            <DialogTitle>Connect Remote Backend</DialogTitle>
          </div>
          <DialogDescription>
            {effectiveKind === "microlab"
              ? "Connect to an existing Fullmag server in MicroLab. Use a Fullmag API token here. Sign in to MicroLab separately."
              : "Connect to a Fullmag API server over HTTP or HTTPS and WebSocket."}
          </DialogDescription>
        </DialogHeader>

        <form
          className="flex flex-col gap-4 py-2"
          onSubmit={(event) => {
            event.preventDefault();
            handleConnect();
          }}
        >
          {microLabEnabled ? (
            <div className="flex flex-col gap-1.5">
              <span className="text-fm-xs font-medium text-fm-secondary">Connection mode</span>
              <SegmentedControl
                aria-label="Remote backend connection mode"
                options={[
                  { label: "MicroLab", value: "microlab" },
                  { label: "Direct TCP/IP (HTTP/HTTPS)", value: "direct" },
                ]}
                value={effectiveKind}
                onValueChange={handleKindChange}
              />
            </div>
          ) : null}

          <label className="flex flex-col gap-1.5" htmlFor="fm-remote-backend-url">
            <span className="text-fm-xs font-medium text-fm-secondary">Backend URL</span>
            <Input
              autoFocus
              id="fm-remote-backend-url"
              placeholder={url.placeholder}
              type="url"
              value={baseUrl}
              onChange={(event) => {
                setBaseUrl(event.target.value);
                setTestResult(null);
                setSubmitError(null);
              }}
            />
            <span className="break-all font-mono text-[11px] text-fm-muted">
              REST preview: {url.preview}
            </span>
            {url.error ? (
              <span className="text-fm-xs text-red-400" role="alert">
                {url.error}
              </span>
            ) : null}
          </label>

          <RemoteApiTokenField
            authToken={authToken}
            onChange={(value) => {
              setAuthToken(value);
              setTestResult(null);
            }}
          />

          <label className="flex items-center gap-2 text-fm-xs text-fm-primary">
            <Checkbox
              checked={useCredentials}
              onChange={(event) => {
                setUseCredentials(event.target.checked);
                setTestResult(null);
              }}
            />
            <span>Send OAuth cookies (<code>credentials: &quot;include&quot;</code>)</span>
          </label>

          <label className="flex flex-col gap-1.5" htmlFor="fm-remote-backend-label">
            <span className="text-fm-xs font-medium text-fm-secondary">Tab Label (optional)</span>
            <Input
              id="fm-remote-backend-label"
              maxLength={64}
              placeholder={url.suggestedLabel || "e.g. backend_1 · HPC GPU"}
              value={label}
              onChange={(event) => setLabel(event.target.value)}
            />
          </label>

          {testResult ? <RemoteTestStatus testResult={testResult} /> : null}

          {submitError ? (
            <p className="m-0 text-fm-xs text-red-400" role="alert">
              {submitError}
            </p>
          ) : null}

          <DialogFooter className="flex flex-wrap items-center justify-between gap-2 pt-2">
            <Button
              disabled={!canSubmit}
              onClick={() => void handleTest()}
              size="sm"
              type="button"
              variant="secondary"
            >
              {testing ? (
                <>
                  <Loader2 aria-hidden="true" className="animate-spin" size={14} />
                  Testing…
                </>
              ) : (
                <>
                  <Server aria-hidden="true" size={14} />
                  Test Connection
                </>
              )}
            </Button>
            <div className="flex items-center gap-2">
              <DialogClose asChild>
                <Button size="sm" type="button" variant="ghost">
                  Cancel
                </Button>
              </DialogClose>
              <Button disabled={!canSubmit} size="sm" type="submit">
                Connect &amp; Open Remote Tab
              </Button>
            </div>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
