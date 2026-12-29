import { Button } from "@/shared/ui/Button";

export function RefreshWarning({ label, retry }: { label: string; retry?: () => void }) {
  if (!retry) return null;
  return (
    <div className="fm-start-notice fm-start-notice--warning" role="alert">
      {label}
      <Button type="button" size="sm" variant="secondary" onClick={retry}>Retry</Button>
    </div>
  );
}
