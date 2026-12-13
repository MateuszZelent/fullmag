import { AlertTriangle, CheckCircle2, CircleAlert, Info, X } from "lucide-react";
import { useCallback, useEffect, useState } from "react";

export type NoticeTone = "ok" | "warn" | "info" | "danger";
export interface BannerNoticeMessage {
  readonly tone: NoticeTone;
  readonly text: string;
  readonly retry?: () => void;
}
type Message = BannerNoticeMessage;

export function usePortalNotice() {
  const [notice, setNotice] = useState<Message | null>(null);
  const notify = useCallback((text: string | null, tone: NoticeTone = "ok", retry?: () => void) => {
    setNotice(text ? { text, tone, retry } : null);
  }, []);
  const reportProblem = useCallback((text: string, retry?: () => void) => {
    setNotice({ text, tone: "danger", retry });
  }, []);
  useEffect(() => {
    if (!notice || notice.retry || notice.tone === "danger" || notice.tone === "warn") return;
    const timer = window.setTimeout(() => setNotice(null), 6500);
    return () => window.clearTimeout(timer);
  }, [notice]);
  return { notice, notify, reportProblem };
}

const icons = { ok: CheckCircle2, info: Info, danger: CircleAlert, warn: AlertTriangle };

export function PortalNotice({ notice, onDismiss }: {
  readonly notice: Message;
  readonly onDismiss?: () => void;
}) {
  const Icon = icons[notice.tone];
  return (
    <div className={`tl-notice tl-alert tl-alert--${notice.tone}`} data-testid="portal-notice"
      role={notice.tone === "danger" ? "alert" : "status"}>
      <Icon aria-hidden="true" size={18} />
      <span>{notice.text}</span>
      {notice.retry && (
        <button type="button" className="fm-button fm-button--secondary" onClick={notice.retry}>
          Spróbuj ponownie
        </button>
      )}
      {onDismiss && (
        <button type="button" className="fm-button fm-button--ghost" onClick={onDismiss} aria-label="Zamknij komunikat">
          <X size={16} aria-hidden="true" />
        </button>
      )}
    </div>
  );
}
