"use client";

import { useEffect } from "react";

import { toastStore, type ToastStore } from "@/shared/ui/toastStore";

import type { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import {
  mapMeshTopologyRenderedToToast,
  mapResourceLoadFailedToToast,
} from "./notificationToastMapper";

export interface KernelNotificationBridgeProps {
  readonly bus: EventBus<KernelEventMap>;
  readonly store?: ToastStore;
}

/**
 * Headless shell-level bridge that maps kernel mesh and resource-failure events
 * into the canonical `toastStore` across every shell mode (Home, reconnect,
 * read-only Analyze, and live session).
 */
export function KernelNotificationBridge({
  bus,
  store = toastStore,
}: KernelNotificationBridgeProps): null {
  useEffect(() => {
    const offMesh = bus.on("mesh:topology-rendered", (payload) => {
      store.notify(mapMeshTopologyRenderedToToast(payload));
    });
    const offResource = bus.on("resource:load-failed", (payload) => {
      store.notify(mapResourceLoadFailedToToast(payload));
    });
    return () => {
      offMesh();
      offResource();
    };
  }, [bus, store]);

  return null;
}
