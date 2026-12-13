import {
  Check,
  Copy,
  KeyRound,
  Moon,
  Plus,
  ShieldCheck,
  Sun,
  Trash2,
  X,
} from "lucide-react";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { useCallback, useEffect, useRef, useState } from "react";

import type {
  ApiTokenRecord,
  ApiTokenScope,
  EnvironmentRecord,
  WorkerType,
} from "@testlab/contracts";
import { ApiClientError, testlabApi } from "../api/client";
import { rememberLoginRoute } from "../model/portalRoutes";
import { buildGitHubOAuthStartHref } from "../model/v2Helpers";
import { Brand } from "./Brand";
import { PortalDialog } from "./PortalDialog";
import { ConfirmDialog } from "./ConfirmDialog";
import type { PortalTheme } from "../hooks/useTheme";

export interface GitHubAuthGateProps {
  readonly theme: PortalTheme;
  readonly onToggleTheme: () => void;
  readonly publicOrigin: string | null;
  readonly githubRepo?: string | null;
  readonly errorMessage?: string | null;
}

export function GitHubAuthGate(props: GitHubAuthGateProps) {
  const loginHref =
    typeof window !== "undefined"
      ? buildGitHubOAuthStartHref(`${window.location.pathname}${window.location.search}`)
      : "/api/auth/github/start";
  return (
    <main className="tl-auth-gate" data-testid="github-auth-gate">
      <div className="tl-auth-card">
        <div className="tl-auth-card__top">
          <h1 className="tl-auth-title"><Brand /></h1>
          <button
            type="button"
            className="tl-icon-btn"
            aria-label={props.theme === "dark" ? "Przełącz na motyw jasny" : "Przełącz na motyw ciemny"}
            onClick={props.onToggleTheme}
          >
            {props.theme === "dark" ? <Sun size={16} aria-hidden="true" /> : <Moon size={16} aria-hidden="true" />}
          </button>
        </div>

        <div>
          <h2 className="tl-auth-welcome">Zaloguj się do portalu walidacji</h2>
          <p className="tl-auth-copy">
            Użyj konta GitHub z dostępem do repozytorium{" "}
            <code>{props.githubRepo ?? "MateuszZelent/fullmag"}</code>, aby otworzyć badania, wyniki i kolejkę zespołu.
          </p>
        </div>

        {props.errorMessage ? (
          <div className="tl-alert tl-alert--danger" role="alert">
            {props.errorMessage}
          </div>
        ) : null}

        <a
          href={loginHref}
          onClick={() => rememberLoginRoute(window.location.search)}
          className="fm-button fm-button--primary tl-auth-cta"
          data-testid="github-login-button"
        >
          <ShieldCheck size={16} aria-hidden="true" />
          <span>Zaloguj się przez GitHub</span>
        </a>

        <div className="tl-auth-meta">
          <span>Hub zespołu</span> <code>{props.publicOrigin ?? window.location.origin}</code>
        </div>
      </div>
    </main>
  );
}

type TokenPresetId =
  | "worker-solver"
  | "worker-ui"
  | "ci-ingest"
  | "reporter"
  | "operator"
  | "provisioner";

interface TokenPresetDef {
  readonly id: TokenPresetId;
  readonly label: string;
  readonly description: string;
  readonly scopes: readonly ApiTokenScope[];
  readonly workerType: WorkerType | null;
  readonly defaultWorkerPrefix: string | null;
  readonly defaultEnvs: readonly string[];
}

const TOKEN_PRESETS: readonly TokenPresetDef[] = [
  {
    id: "worker-solver",
    label: "Runner solvera (Docker)",
    description: "Zdalna stacja uruchamiająca scenariusze solver_headless (CPU / GPU) oraz testy repo_command.",
    scopes: ["worker:solver"],
    workerType: "runner-solver",
    defaultWorkerPrefix: "runner-solver-",
    defaultEnvs: [
      "env-solver-cpu",
      "env-solver-gpu",
      "env-fullmag-solver",
      "env-fullmag-solver-gpu",
      "env-fullmag-repo-unit",
    ],
  },
  {
    id: "worker-ui",
    label: "Runner UI / Playwright",
    description: "Zdalna stacja uruchamiająca scenariusze przeglądarkowe Control Room.",
    scopes: ["worker:ui"],
    workerType: "runner-ui",
    defaultWorkerPrefix: "runner-ui-",
    defaultEnvs: ["env-app-ui", "env-fullmag-ui"],
  },
  {
    id: "ci-ingest",
    label: "CI Ingest (GitHub Actions / zewnętrzny runner)",
    description: "Wyłącznie przesyłanie raportów testowych z CI (POST /api/ingest/runs) bez uprawnień modyfikacji katalogu.",
    scopes: ["ci:ingest"],
    workerType: null,
    defaultWorkerPrefix: null,
    defaultEnvs: [],
  },
  {
    id: "reporter",
    label: "Reporter / CLI (odczyt i zgłaszanie)",
    description: "Skrypty lokalne i CLI sprawdzające cache commitów i wysyłające raporty.",
    scopes: ["reporter"],
    workerType: null,
    defaultWorkerPrefix: null,
    defaultEnvs: [],
  },
  {
    id: "operator",
    label: "Operator API (pełny dostęp)",
    description: "Automatyzacja kolejkowania, zestawów, harmonogramów i zgłaszania Issues.",
    scopes: ["operator"],
    workerType: null,
    defaultWorkerPrefix: null,
    defaultEnvs: [],
  },
  {
    id: "provisioner",
    label: "Hostowy Provisioner",
    description: "Usługa lokalnego provisionera checkoutów Fullmaga na hoście.",
    scopes: ["provisioner"],
    workerType: null,
    defaultWorkerPrefix: null,
    defaultEnvs: [],
  },
];

function slugifyMachine(input: string): string {
  const s = input
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return s || "stacja-1";
}

function formatIsoShort(iso: string | null): string {
  if (!iso) return "nigdy";
  try {
    return new Date(iso).toLocaleString("pl-PL", {
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return iso;
  }
}

export interface ApiTokensModalProps {
  readonly isAdmin: boolean;
  readonly environments: readonly EnvironmentRecord[];
  readonly publicOrigin: string | null;
  readonly onClose: () => void;
}

export function ApiTokensModal(props: ApiTokensModalProps) {
  const readOnly = usePortalReadOnly();
  const availablePresets = props.isAdmin
    ? TOKEN_PRESETS
    : TOKEN_PRESETS.filter((p) => p.id === "reporter");

  const [tokens, setTokens] = useState<ApiTokenRecord[]>([]);
  const [loading, setLoading] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [presetId, setPresetId] = useState<TokenPresetId>(
    props.isAdmin ? "worker-solver" : "reporter",
  );
  const [label, setLabel] = useState("");
  const [workerId, setWorkerId] = useState("");
  const [selectedEnvs, setSelectedEnvs] = useState<string[]>([
    ...TOKEN_PRESETS[0]!.defaultEnvs,
  ]);
  const [mintedResult, setMintedResult] = useState<{
    plaintext: string;
    token: ApiTokenRecord;
  } | null>(null);
  const [copiedField, setCopiedField] = useState<"token" | "env" | null>(null);

  const [revoking, setRevoking] = useState<ApiTokenRecord | null>(null);
  const [confirmClose, setConfirmClose] = useState(false);
  const [revokePending, setRevokePending] = useState(false);
  const mintedRef = useRef<HTMLDivElement>(null);
  const errorRef = useRef<HTMLDivElement>(null);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const activePreset =
    availablePresets.find((p) => p.id === presetId) ?? availablePresets[0]!;

  useEffect(() => {
    if (!props.isAdmin && presetId !== "reporter") {
      setPresetId("reporter");
      setWorkerId("");
      setSelectedEnvs([]);
    }
  }, [props.isAdmin, presetId]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
    };
  }, []);

  const loadTokens = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const list = await testlabApi.listApiTokens();
      setTokens(list);
    } catch (err) {
      setError(
        err instanceof ApiClientError
          ? err.message
          : "Nie udało się pobrać listy tokenów API.",
      );
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { void loadTokens(); }, [loadTokens]);
  useEffect(() => {
    if (error) errorRef.current?.focus();
    else if (mintedResult) mintedRef.current?.focus();
  }, [mintedResult, error]);

  function dismiss() {
    if (submitting || revokePending) return;
    if (mintedResult) setConfirmClose(true);
    else props.onClose();
  }

  const handleSelectPreset = (nextId: TokenPresetId) => {
    setPresetId(nextId);
    const def = TOKEN_PRESETS.find((p) => p.id === nextId);
    if (!def) return;
    if (def.defaultWorkerPrefix) {
      setWorkerId(`${def.defaultWorkerPrefix}${slugifyMachine(label || "stacja-1")}`);
    } else {
      setWorkerId("");
    }
    setSelectedEnvs([...def.defaultEnvs]);
  };

  const toggleEnv = (envId: string) => {
    setSelectedEnvs((prev) =>
      prev.includes(envId) ? prev.filter((e) => e !== envId) : [...prev, envId],
    );
  };

  const handleCreate = async (event: React.FormEvent) => {
    event.preventDefault();
    if (readOnly || submitting || mintedResult || revokePending) return;
    const trimmedLabel = label.trim();
    if (!trimmedLabel) {
      setError("Podaj czytelną etykietę stacji lub klienta (np. stacja-gpu-anna).");
      return;
    }

    const effectiveWorkerId = activePreset.workerType
      ? (workerId.trim() || `${activePreset.defaultWorkerPrefix ?? "worker-"}${slugifyMachine(trimmedLabel)}`)
      : null;

    setSubmitting(true);
    setError(null);
    try {
      const created = await testlabApi.createApiToken({
        label: trimmedLabel,
        scopes: [...activePreset.scopes],
        worker_id: effectiveWorkerId,
        worker_type: activePreset.workerType,
        allowed_environment_ids: activePreset.workerType ? selectedEnvs : [],
      });
      setMintedResult({ plaintext: created.token_plaintext, token: created.token });
      setLabel("");
      await loadTokens();
    } catch (err) {
      setError(
        err instanceof ApiClientError
          ? err.message
          : "Nie udało się wygenerować tokenu API.",
      );
    } finally {
      setSubmitting(false);
    }
  };

  const handleRevoke = async (tokenId: string) => {
    setRevoking(null);
    setRevokePending(true);
    setError(null);
    try {
      await testlabApi.revokeApiToken(tokenId);
      await loadTokens();
    } catch (err) {
      setError(
        err instanceof ApiClientError
          ? err.message
          : "Nie udało się unieważnić tokenu.",
      );
    } finally {
      setRevokePending(false);
    }
  };

  const hubOrigin = props.publicOrigin ?? window.location.origin;

  const buildRemoteEnvSnippet = (plaintext: string, tok: ApiTokenRecord): string => {
    if (tok.worker_type === "runner-ui") {
      return [
        `FULLMAGVALID_HUB_URL=${hubOrigin}`,
        `FMV_NODE_ID=<hostname-stacji-roboczej>`,
        `FMV_UI_WORKER_ID=${tok.worker_id ?? "runner-ui-remote"}`,
        `FMV_UI_WORKER_TOKEN=${plaintext}`,
        `FMV_UI_ENVS=${tok.allowed_environment_ids.join(",") || "env-app-ui,env-fullmag-ui"}`,
      ].join("\n");
    }
    if (tok.worker_type === "runner-solver") {
      return [
        `FULLMAGVALID_HUB_URL=${hubOrigin}`,
        `FMV_NODE_ID=<hostname-stacji-roboczej>`,
        `FMV_SOLVER_WORKER_ID=${tok.worker_id ?? "runner-solver-remote"}`,
        `FMV_SOLVER_WORKER_TOKEN=${plaintext}`,
        `FMV_SOLVER_ENVS=${tok.allowed_environment_ids.join(",") || "env-solver-cpu,env-solver-gpu,env-fullmag-solver"}`,
      ].join("\n");
    }
    if (tok.scopes.includes("ci:ingest")) {
      return [
        `FULLMAGVALID_INGEST_URL=${hubOrigin.replace(/\/+$/, "")}/api/ingest/runs`,
        `FULLMAGVALID_CI_INGEST_TOKEN=${plaintext}`,
      ].join("\n");
    }
    return [
      `FULLMAGVALID_HUB_URL=${hubOrigin}`,
      `FULLMAGVALID_API_TOKEN=${plaintext}`,
    ].join("\n");
  };

  const copyText = async (text: string, field: "token" | "env") => {
    try {
      await navigator.clipboard.writeText(text);
      setCopiedField(field);
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
      copyTimerRef.current = setTimeout(() => setCopiedField(null), 1800);
    } catch {
      setError("Schowek jest niedostępny. Zaznacz i skopiuj tekst ręcznie.");
    }
  };

  return (
    <PortalDialog className="tl-management" label="Stacje robocze i tokeny API" testId="api-tokens-modal" onDismiss={dismiss}>
      <div className="tl-tokens-dialog">
        <div className="tl-tokens-dialog__head">
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <KeyRound size={16} aria-hidden="true" />
            <div>
              <h2 className="tl-surface-card__title" style={{ margin: 0 }}>
                Stacje robocze i tokeny API
              </h2>
              <p className="tl-surface-card__subtitle" style={{ margin: 0 }}>
                Każda stacja korzysta z osobnego, odwoływalnego tokenu <code>fmv_...</code> przechowywanego wyłącznie jako skrót SHA-256.
              </p>
            </div>
          </div>

          <button
            type="button"
            className="tl-icon-btn"
            aria-label="Zamknij okno tokenów"
            data-initial-focus={readOnly ? "" : undefined}
            onClick={dismiss}
            disabled={submitting || revokePending}
          >
            <X size={16} aria-hidden="true" />
          </button>
        </div>

        <div className="tl-tokens-dialog__body">
          {error ? (
            <div ref={errorRef} tabIndex={-1} className="tl-alert tl-alert--danger" role="alert">
              {error}
            </div>
          ) : null}

          {mintedResult ? (
            <div ref={mintedRef} tabIndex={-1} className="tl-minted-box" data-testid="minted-token-reveal">
              <div className="tl-minted-box__head">
                <strong>Wygenerowano nowy token dla „{mintedResult.token.label}”</strong>
                <span className="tl-pill tl-pill--warn">Wyświetlany tylko raz</span>
              </div>
              <p style={{ margin: "4px 0 8px", fontSize: 12, color: "var(--fm-text-secondary)" }}>
                Skopiuj token teraz — po zamknięciu tego okna nie będzie już możliwości jego odczytu z serwera.
              </p>
              <div className="tl-minted-secret-row">
                <code className="tl-minted-secret">{mintedResult.plaintext}</code>
                <button
                  type="button"
                  className="fm-button fm-button--primary"
                  style={{ minHeight: 28, paddingInline: 10, fontSize: 12 }}
                  onClick={() => void copyText(mintedResult.plaintext, "token")}
                >
                  {copiedField === "token" ? <Check size={13} /> : <Copy size={13} />}
                  <span>{copiedField === "token" ? "Skopiowano" : "Kopiuj token"}</span>
                </button>
              </div>
              <div style={{ marginTop: 10 }}>
                <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: 4 }}>
                  <span style={{ fontSize: 11, fontWeight: 600, color: "var(--fm-text-muted)" }}>
                    Gotowa konfiguracja do <code>testlab/deploy/remote-runner/.env</code>:
                  </span>
                  <button
                    type="button"
                    className="fm-button fm-button--secondary"
                    style={{ minHeight: 24, paddingInline: 8, fontSize: 11 }}
                    onClick={() =>
                      void copyText(
                        buildRemoteEnvSnippet(mintedResult.plaintext, mintedResult.token),
                        "env",
                      )
                    }
                  >
                    {copiedField === "env" ? <Check size={12} /> : <Copy size={12} />}
                    <span>{copiedField === "env" ? "Skopiowano .env" : "Kopiuj .env"}</span>
                  </button>
                </div>
                <pre className="tl-code-block" style={{ margin: 0, fontSize: 11 }}>
                  {buildRemoteEnvSnippet(mintedResult.plaintext, mintedResult.token)}
                </pre>
              </div>
            </div>
          ) : null}

          {readOnly ? (
            <p>Masz dostęp tylko do odczytu. Możesz sprawdzić i unieważnić swoje dotychczasowe tokeny.</p>
          ) : (
            <form className="tl-tokens-form" hidden={Boolean(mintedResult)} inert={submitting || revokePending} onSubmit={(e) => void handleCreate(e)}>
              <div className="tl-tokens-form__grid">
                <label className="tl-field">
                  <span className="tl-label">Typ klienta / rola</span>
                  <select
                    className="tl-select"
                    data-initial-focus=""
                    value={presetId}
                    onChange={(e) => handleSelectPreset(e.target.value as TokenPresetId)}
                  >
                    {availablePresets.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.label}
                      </option>
                    ))}
                  </select>
                </label>

                <label className="tl-field">
                  <span className="tl-label">Etykieta stacji / tokenu</span>
                  <input
                    type="text"
                    className="tl-input"
                    placeholder="np. stacja-gpu-anna"
                    value={label}
                    onChange={(e) => {
                      const nextLabel = e.target.value;
                      setLabel(nextLabel);
                      if (activePreset.defaultWorkerPrefix) {
                        setWorkerId(`${activePreset.defaultWorkerPrefix}${slugifyMachine(nextLabel)}`);
                      }
                    }}
                  />
                </label>

                {activePreset.workerType ? (
                  <label className="tl-field">
                    <span className="tl-label">Identyfikator workera (worker_id)</span>
                    <input
                      type="text"
                      className="tl-input"
                      placeholder="runner-solver-stacja-1"
                      value={workerId}
                      onChange={(e) => setWorkerId(e.target.value)}
                    />
                  </label>
                ) : null}
              </div>

              <p style={{ margin: "6px 0 0", fontSize: 12, color: "var(--fm-text-muted)" }}>
                {activePreset.description}
              </p>

              {activePreset.workerType && props.environments.length > 0 ? (
                <div style={{ marginTop: 10 }}>
                  <span className="tl-label" style={{ display: "block", marginBottom: 6 }}>
                    Dozwolone środowiska dla tej stacji:
                  </span>
                  <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                    {props.environments.map((env) => {
                      const checked = selectedEnvs.includes(env.environment_id);
                      return (
                        <button
                          key={env.environment_id}
                          type="button"
                          className={`tl-pill ${checked ? "tl-pill--ok" : ""}`}
                          aria-pressed={checked}
                          onClick={() => toggleEnv(env.environment_id)}
                        >
                          {checked ? "✓ " : ""}
                          {env.environment_id}
                        </button>
                      );
                    })}
                  </div>
                </div>
              ) : null}

              <div style={{ marginTop: 12, display: "flex", justifyContent: "flex-end" }}>
                <button
                  type="submit"
                  className="fm-button fm-button--primary"
                  disabled={submitting}
                  data-testid="mint-token-submit"
                >
                  <Plus size={14} aria-hidden="true" />
                  <span>{submitting ? "Generowanie…" : "Wygeneruj token"}</span>
                </button>
              </div>
            </form>
          )}

          <div style={{ marginTop: 14 }}>
            <h3 className="tl-section-kicker">
              Zarejestrowane tokeny ({tokens.length})
            </h3>
            {loading ? (
              <p style={{ fontSize: 12, color: "var(--fm-text-muted)" }}>Wczytywanie tokenów…</p>
            ) : tokens.length === 0 ? (
              <p style={{ fontSize: 12, color: "var(--fm-text-muted)" }}>
                Brak wygenerowanych tokenów.{!readOnly && " Utwórz pierwszy token dla zdalnej stacji powyżej."}
              </p>
            ) : (
              <div className="tl-table-region" tabIndex={0} role="region" aria-label="Zarejestrowane tokeny">
                <table className="tl-table">
                  <thead>
                    <tr>
                      <th>Etykieta / prefiks</th>
                      <th>Zakresy</th>
                      <th>Worker / środowiska</th>
                      <th>Ostatnie użycie</th>
                      <th>Status</th>
                      <th>Akcja</th>
                    </tr>
                  </thead>
                  <tbody>
                    {tokens.map((tok) => {
                      const revoked = Boolean(tok.revoked_at);
                      return (
                        <tr key={tok.token_id}>
                          <td>
                            <div style={{ fontWeight: 600 }}>{tok.label}</div>
                            <code style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                              {tok.token_prefix}…
                            </code>
                          </td>
                          <td>
                            <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
                              {tok.scopes.map((sc) => (
                                <span key={sc} className="tl-pill tl-pill--mono">
                                  {sc}
                                </span>
                              ))}
                            </div>
                          </td>
                          <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
                            <div>{tok.worker_id ?? "—"}</div>
                            {tok.allowed_environment_ids.length > 0 ? (
                              <div style={{ color: "var(--fm-text-muted)" }}>
                                {tok.allowed_environment_ids.join(", ")}
                              </div>
                            ) : null}
                          </td>
                          <td style={{ fontSize: 11 }}>
                            <div>{formatIsoShort(tok.last_used_at)}</div>
                            <div style={{ color: "var(--fm-text-muted)" }}>
                              utw. {formatIsoShort(tok.created_at)}
                            </div>
                          </td>
                          <td>
                            <span className={`tl-pill ${revoked ? "tl-pill--danger" : "tl-pill--ok"}`}>
                              {revoked ? "Unieważniony" : "Aktywny"}
                            </span>
                          </td>
                          <td>
                            {!revoked ? (
                              <button
                                type="button"
                                className="fm-button fm-button--danger"
                                style={{ minHeight: 24, paddingInline: 8, fontSize: 11 }}
                                aria-label={"Unieważnij token „" + tok.label + "”"}
                                disabled={submitting || revokePending}
                                onClick={() => setRevoking(tok)}
                              >
                                <Trash2 size={11} aria-hidden="true" />
                                <span>Unieważnij</span>
                              </button>
                            ) : (
                              "—"
                            )}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      </div>
      {revoking && (
        <ConfirmDialog open destructive title={"Unieważnić token „" + revoking.label + "”?"}
          message="Klient korzystający z tego tokenu utraci dostęp do Hubu. Aby przywrócić dostęp, trzeba wygenerować nowy token."
          confirmLabel="Unieważnij" onCancel={() => setRevoking(null)} onConfirm={() => void handleRevoke(revoking.token_id)} />
      )}
      {confirmClose && (
        <ConfirmDialog open destructive title="Zamknąć podgląd tokenu?"
          message="Po zamknięciu nie będzie już można odczytać tego tokenu. Upewnij się, że jego kopia jest bezpiecznie zapisana."
          confirmLabel="Zamknij podgląd" cancelLabel="Wróć do tokenu" onCancel={() => setConfirmClose(false)} onConfirm={props.onClose} />
      )}
    </PortalDialog>
  );
}
