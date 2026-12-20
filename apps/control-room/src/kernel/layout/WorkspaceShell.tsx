"use client";

import {
  lazy,
  Suspense,
  useContext,
  useEffect,
  useSyncExternalStore,
  type CSSProperties,
} from "react";

import { KernelContext } from "../KernelContext";
import { useSetLocalActivitySuspended } from "../KernelProvider";
import { remoteBackends, useRemoteBackends } from "../remote/remoteBackends";
import { useRestoreMicroLab } from "../resources/useMicroLabSession";
import { useHomeViewOpen } from "./homeView";
import { InstanceTabFrames } from "./InstanceTabFrames";
import { InstanceTabStrip } from "./InstanceTabStrip";
import { useEmbeddedInstanceTab, useInstanceTabs } from "./instanceTabs";
import { RemoteBackendWorkspaceHost } from "./RemoteBackendWorkspaceHost";
import { ScriptImportBanner } from "./ScriptImportBanner";
import { useSessionPreviewSelection } from "./sessionPreviewSelection";
import { TabRouteSync } from "./TabRouteSync";
import { WorkspaceFullscreenButton } from "./WorkspaceFullscreenButton";
import { useWorkspaceFullscreen } from "./workspaceFullscreenPreference";
import { WorkspaceShellClient } from "./WorkspaceShellClient";
import { workspaceSurfaceForViewportModule } from "./workspaceSessionMode";

const SessionPreviewShell = lazy(() => import("./SessionPreviewShell"));
const ConnectRemoteBackendDialog = lazy(() =>
  import("./ConnectRemoteBackendDialog").then((mod) => ({
    default: mod.ConnectRemoteBackendDialog,
  })),
);

const subscribeNever = () => () => undefined;

export function WorkspaceShell() {
  const kernel = useContext(KernelContext);
  const activeViewportId = useSyncExternalStore(
    (onStoreChange) =>
      kernel ? kernel.layout.subscribe(onStoreChange) : subscribeNever(),
    () => kernel?.layout.get().activeViewportMainModuleId ?? "viewport-3d",
    () => "viewport-3d",
  );
  const workspaceSurface = workspaceSurfaceForViewportModule(activeViewportId);

  // Inside another instance's tab the host page owns Home and the tab strip.
  const embedded = useEmbeddedInstanceTab();
  const microLab = embedded ? undefined : kernel?.api?.microLab;
  useRestoreMicroLab(microLab);
  const { activePort } = useInstanceTabs();
  const remoteState = useRemoteBackends();
  const homeOpen = useHomeViewOpen();
  const workspaceFullscreen = useWorkspaceFullscreen();
  const activeRemote = !embedded && remoteState.activeRemoteId !== null
    ? (remoteState.connections.find((conn) => conn.id === remoteState.activeRemoteId) ?? null)
    : null;
  const remoteInFront = activeRemote !== null;
  const setLocalActivitySuspended = useSetLocalActivitySuspended();
  useEffect(() => {
    if (!setLocalActivitySuspended) return;
    setLocalActivitySuspended(remoteInFront);
    return () => {
      setLocalActivitySuspended(false);
    };
  }, [remoteInFront, setLocalActivitySuspended]);
  const instanceInFront = !embedded && !remoteInFront && activePort !== null;
  const previewId = useSessionPreviewSelection();
  const visiblePreview = instanceInFront || remoteInFront ? null : previewId;
  const fullscreenActive =
    workspaceFullscreen &&
    !homeOpen &&
    !instanceInFront &&
    !remoteInFront &&
    visiblePreview === null;
  const surfaceStyle = {
    "--fm-workspace-surface": workspaceSurface,
  } as CSSProperties;
  return (
    <div
      className="fm-workspace-frame"
      data-workspace-fullscreen={fullscreenActive ? "true" : undefined}
      data-workspace-surface={workspaceSurface}
      style={surfaceStyle}
    >
      {embedded ? null : <TabRouteSync />}
      {embedded ? null : <InstanceTabStrip />}
      <ScriptImportBanner />
      <div className="fm-instance-stage">
        {remoteInFront ? (
          <RemoteBackendWorkspaceHost key={activeRemote.id} connection={activeRemote} />
        ) : (
          /* The workspace stays mounted and laid out under another instance's
             tab, but cannot take focus or input while it is covered. Unmounting
             when a remote tab is active guarantees zero background WebGL/WS burn. */
          <main
            className={
              visiblePreview
                ? "fm-workspace-shell invisible"
                : "fm-workspace-shell"
            }
            data-workspace-surface={workspaceSurface}
            inert={instanceInFront || visiblePreview !== null || undefined}
            style={surfaceStyle}
          >
            <WorkspaceShellClient />
          </main>
        )}
        {visiblePreview && (
          <div className="absolute inset-0 z-[var(--fm-z-panel)] bg-fm-app">
            <Suspense
              fallback={
                <p role="status" className="px-4 py-2">
                  Loading model preview…
                </p>
              }
            >
              <SessionPreviewShell
                key={visiblePreview}
                sessionId={visiblePreview}
              />
            </Suspense>
          </div>
        )}
        {embedded && fullscreenActive ? (
          <div className="fm-workspace-fullscreen-exit">
            <WorkspaceFullscreenButton variant="floating" />
          </div>
        ) : null}
        {embedded || remoteInFront ? null : <InstanceTabFrames />}
      </div>
      {!embedded && remoteState.dialogOpen ? (
        <Suspense fallback={null}>
          <ConnectRemoteBackendDialog
            microLab={microLab}
            open={remoteState.dialogOpen}
            onOpenChange={remoteBackends.setDialogOpen}
          />
        </Suspense>
      ) : null}
    </div>
  );
}
