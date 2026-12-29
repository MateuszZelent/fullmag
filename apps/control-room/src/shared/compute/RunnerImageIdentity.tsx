import { runnerImageCommit, runnerImageIdentity } from "@/kernel/api/microLabRunners";

export function RunnerImageIdentity({
  image,
  compact = false,
}: {
  readonly image: { readonly release?: unknown; readonly sif_sha256?: unknown } | null | undefined;
  readonly compact?: boolean;
}) {
  const identity = runnerImageIdentity(image);
  if (!identity) {
    return (
      <p className="fm-runner-image fm-runner-image--unavailable" role="alert">
        MicroLab did not confirm the active Shared Engine release and complete SIF SHA-256. Check availability again before using this runner.
      </p>
    );
  }
  const commit = runnerImageCommit(identity.release);
  return (
    <details className={`fm-runner-image${compact ? " fm-runner-image--compact" : ""}`}>
      <summary>
        <span>Shared Engine image</span>
        <code title={identity.release}>{identity.release}</code>
      </summary>
      <dl>
        <div><dt>Release</dt><dd><code>{identity.release}</code></dd></div>
        {commit && <div><dt>Build commit</dt><dd><code>{commit}</code></dd></div>}
        <div className="fm-runner-image__digest">
          <dt>SIF SHA-256</dt><dd><code>{identity.sif_sha256}</code></dd>
        </div>
      </dl>
    </details>
  );
}
