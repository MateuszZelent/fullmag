"use client";

import type { ApiConnectionErrorDetails } from "./AppMenuBarHeaderModel";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";

export function ApiConnectionErrorDialog({
  details,
  onOpenChange,
  onRetry,
  open,
}: {
  details: ApiConnectionErrorDetails | null;
  onOpenChange: (open: boolean) => void;
  onRetry: () => void;
  open: boolean;
}) {
  if (!details) return null;

  const request = details.lastRequest;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        aria-describedby="fm-api-connection-error-description"
        aria-label="API connection error details"
      >
        <DialogHeader>
          <DialogTitle>API connection error</DialogTitle>
          <DialogDescription id="fm-api-connection-error-description">
            The session status resource failed. The exact frontend error and
            request target are shown below.
          </DialogDescription>
        </DialogHeader>
        <div className="fm-dialog__body">
          <dl className="fm-dialog__details">
            <div className="fm-dialog__details-row">
              <dt className="fm-dialog__details-label">Resource</dt>
              <dd className="fm-dialog__details-value">
                {details.resourceKey}
              </dd>
            </div>
            <div className="fm-dialog__details-row">
              <dt className="fm-dialog__details-label">Request</dt>
              <dd className="fm-dialog__details-value">
                GET {details.requestUrl}
              </dd>
            </div>
            <div className="fm-dialog__details-row">
              <dt className="fm-dialog__details-label">API base</dt>
              <dd className="fm-dialog__details-value">{details.apiBase}</dd>
            </div>
            <div className="fm-dialog__details-row">
              <dt className="fm-dialog__details-label">Contract</dt>
              <dd className="fm-dialog__details-value">
                expected {details.expectedContractVersion}
              </dd>
            </div>
            <div className="fm-dialog__details-row">
              <dt className="fm-dialog__details-label">HTTP status</dt>
              <dd className="fm-dialog__details-value">
                {details.httpStatus ?? request?.status ?? "not available"}
              </dd>
            </div>
            {request ? (
              <div className="fm-dialog__details-row">
                <dt className="fm-dialog__details-label">Request id</dt>
                <dd className="fm-dialog__details-value">
                  {request.requestId}
                </dd>
              </div>
            ) : null}
          </dl>
          <pre className="fm-dialog__error">
            {details.errorStack ?? `${details.errorName}: ${details.errorMessage}`}
          </pre>
        </div>
        <DialogFooter>
          <DialogClose asChild>
            <Button size="sm" type="button" variant="ghost">
              Close
            </Button>
          </DialogClose>
          <Button size="sm" type="button" onClick={onRetry}>
            Retry
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
