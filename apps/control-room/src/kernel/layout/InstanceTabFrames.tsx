"use client";

import { useEffect, useRef, useState, type ComponentPropsWithRef } from "react";

import { Button } from "@/shared/ui/Button";

import { useInstanceDiscovery } from "../resources/instanceDiscoveryResources";
import {
  INSTANCE_TAB_FRAME_NAME,
  instanceOrigin,
  instanceTabs,
  isPeerInstancePort,
  useInstanceTabs,
  usePageLocation,
} from "./instanceTabs";
import {
  answerInstanceTabReady,
  postInstanceTabFramesVisibility,
  postInstanceTabVisibility,
} from "./instanceTabVisibility";

// Only discovery can admit a new document. A missed probe must not destroy
// an already mounted editor. A different API process at that port gets a
// fresh document, including a fresh API client, even though its URL is equal.
function InstanceDocument({
  apiId, title, ...props
}: ComponentPropsWithRef<"iframe"> & { apiId: string | null; title: string }) {
  const [mountedId, setMountedId] = useState(apiId);
  if (apiId !== null && apiId !== mountedId) setMountedId(apiId);
  return mountedId ? <iframe key={mountedId} title={title} {...props} /> : null;
}

/**
 * Other instances' own Control Rooms, each in a frame of its own origin, so the
 * UI always matches the version of that instance's API (ADR 0069). A frame is
 * created when its tab comes to the front and stays mounted (hidden by
 * visibility) to keep its view state and WebGL context, up to
 * `MAX_MOUNTED_FRAMES` most recently used frames. A hidden frame's document
 * stays visible to itself, so each frame is told whether its tab is in front
 * and pauses its viewport and resource loads while it is not.
 */
export function InstanceTabFrames() {
  const tabs = useInstanceTabs();
  const discovery = useInstanceDiscovery();
  const location = usePageLocation();
  const activePort = tabs.activePort;
  const known = new Map((discovery.data?.instances ?? []).map((instance) => [instance.port, instance]));
  // LRU order changes on every switch. Moving a live iframe in the DOM can
  // reload it, so render in stable tab order and use LRU for eviction only.
  const framed = location === null
    ? []
    : tabs.openPorts.filter((port) =>
        tabs.framedPorts.includes(port) && isPeerInstancePort(port, location) && !known.get(port)?.is_self);
  const visiblePort = activePort !== null && framed.includes(activePort) && known.has(activePort)
    ? activePort
    : null;
  const waiting = discovery.data === null && discovery.status !== "error";
  const frames = useRef(new Map<number, HTMLIFrameElement>());
  const activeRef = useRef(visiblePort);
  const framedKey = framed.join(",");

  useEffect(() => {
    activeRef.current = visiblePort;
    if (location === null) return;
    postInstanceTabFramesVisibility(frames.current, (port) => instanceOrigin(port, location), visiblePort);
  }, [visiblePort, framedKey, location]);

  // A frame asks once its listener is installed, which may be after `load`.
  useEffect(() => {
    if (location === null) return undefined;
    const answerReady = (event: MessageEvent) =>
      answerInstanceTabReady(
        event,
        frames.current,
        (port) => instanceOrigin(port, location),
        activeRef.current,
      );
    window.addEventListener("message", answerReady);
    return () => window.removeEventListener("message", answerReady);
  }, [location]);

  return (
    <div
      className="fm-instance-frames"
      data-active-port={activePort ?? undefined}
      data-state={activePort === null ? "hidden" : "visible"}
    >
      {location === null ? null : framed.map((port) => (
        <InstanceDocument
          apiId={known.get(port)?.api_instance_id ?? null}
          allow="fullscreen; clipboard-read; clipboard-write"
          className="fm-instance-frames__frame"
          data-active={port === visiblePort || undefined}
          data-instance-port={port}
          key={port}
          name={INSTANCE_TAB_FRAME_NAME}
          onLoad={(event) =>
            postInstanceTabVisibility(
              event.currentTarget,
              instanceOrigin(port, location),
              port === activeRef.current,
            )
          }
          ref={(frame) => {
            if (frame) frames.current.set(port, frame);
            return () => {
              frames.current.delete(port);
            };
          }}
          src={`${instanceOrigin(port, location)}/workspace`}
          title={`Fullmag instance on port ${port}`}
        />
      ))}
      {activePort !== null && visiblePort === null ? (
        <div className="fm-instance-frames__unavailable" role="status">
          <p>{waiting ? `Looking for Fullmag on port ${activePort}…` : `No Fullmag instance answers on port ${activePort}.`}</p>
          <Button onClick={() => instanceTabs.close(activePort)} type="button" variant="secondary">
            Close tab
          </Button>
        </div>
      ) : null}
    </div>
  );
}
