"use client";

import { useEffect, useRef } from "react";

import { toastStore, type ToastStore } from "@/shared/ui/toastStore";

import { API_UNAVAILABLE_MESSAGE } from "../api/ControlRoomApi";
import type { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import {
  mapMeshTopologyRenderedToToast,
  mapResourceLoadFailedToToast,
} from "./notificationToastMapper";

export interface KernelNotificationBridgeProps {
  readonly bus: EventBus<KernelEventMap>;
  readonly store?: ToastStore;
  readonly connectionStatusVisible?: boolean;
  readonly runtimeStatusVisible?: boolean;
}

/**
 * Headless shell-level bridge that maps kernel mesh and resource-failure events
 * into the canonical `toastStore` across every shell mode (Home, reconnect,
 * read-only Analyze, and live session).
 */
export function KernelNotificationBridge({
  bus,
  store = toastStore,
  connectionStatusVisible = false,
  runtimeStatusVisible = false,
}: KernelNotificationBridgeProps): null {
  const runtimeToastId = useRef<string | null>(null);
  useEffect(() => {
    // A resource can fail before the first platform health response arrives.
    if (runtimeStatusVisible && runtimeToastId.current !== null) {
      store.dismiss(runtimeToastId.current);
      runtimeToastId.current = null;
    }
    const offMesh = bus.on("mesh:topology-rendered", (payload) => {
      store.notify(mapMeshTopologyRenderedToToast(payload));
    });
    const offResource = bus.on("resource:load-failed", (payload) => {
      // The connection banner already reports this outage and owns recovery.
      if (
        connectionStatusVisible &&
        payload.errorName === "ControlRoomApiError" &&
        payload.cause === API_UNAVAILABLE_MESSAGE
      ) {
        return;
      }
      const runtimeUnavailable =
        payload.status === 503 &&
        payload.errorName === "ControlRoomApiError" &&
        payload.errorCode === "runtime_unavailable";
      if (runtimeUnavailable && runtimeStatusVisible) return;
      const toastId = store.notify(mapResourceLoadFailedToToast(payload));
      if (runtimeUnavailable) runtimeToastId.current = toastId;
    });
    return () => {
      offMesh();
      offResource();
    };
  }, [bus, store, connectionStatusVisible, runtimeStatusVisible]);

  return null;
}
