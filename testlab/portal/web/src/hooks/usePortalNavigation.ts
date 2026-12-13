import { useCallback, useEffect, useRef, useState } from "react";

import { readRoute, routeSearch, type PortalRoute } from "../model/portalRoutes";

type Action = () => void;
export function usePortalNavigation(options: {
  ready: boolean;
  dirty: boolean;
  busy: boolean;
  blocked: Action;
  canStay: (route: PortalRoute) => boolean;
  visit: (route: PortalRoute, restored?: boolean) => void;
}) {
  const latest = useRef(options);
  latest.current = options;
  const [leaving, setLeaving] = useState(false);
  const pending = useRef<Action | null>(null);
  const index = useRef(0);

  const guard = useCallback((action: Action) => {
    const { dirty, busy, blocked } = latest.current;
    if (busy) {
      blocked();
    } else if (dirty) {
      pending.current = action;
      setLeaving(true);
    } else {
      action();
    }
  }, []);

  const write = useCallback((route: PortalRoute, replace = false) => {
    const search = routeSearch(route, window.location.search);
    if (search === window.location.search) return;
    if (!replace) index.current += 1;
    const state = { ...window.history.state, portalIndex: index.current };
    const path = window.location.pathname + search;
    if (replace) window.history.replaceState(state, "", path);
    else window.history.pushState(state, "", path);
  }, []);

  const navigate = useCallback((route: PortalRoute) => {
    const visit = () => latest.current.visit(route);
    if (!latest.current.busy && latest.current.canStay(route)) visit();
    else guard(visit);
  }, [guard]);

  useEffect(() => {
    if (!options.ready) return;
    const { history, location } = window;
    index.current = history.state?.portalIndex ?? 0;
    history.replaceState({ ...history.state, portalIndex: index.current }, "", location.href);
    latest.current.visit(readRoute(location.search), true);
    let afterRestore: Action | undefined;
    let approved: number | undefined;
    const onPop = (event: PopStateEvent) => {
      if (afterRestore) {
        const callback = afterRestore;
        afterRestore = undefined;
        callback();
        return;
      }
      const target = event.state?.portalIndex ?? 0;
      const delta = target - index.current;
      const route = readRoute(location.search);
      const { visit, dirty, busy, canStay } = latest.current;
      if (!delta) return;
      if (target !== approved && (busy || (dirty && !canStay(route)))) {
        // Put both URL and history pointer back until the user decides.
        afterRestore = () => guard(() => {
          approved = target;
          history.go(delta);
        });
        history.go(-delta);
        return;
      }
      approved = undefined;
      index.current = target;
      visit(route, true);
    };
    window.addEventListener("popstate", onPop);
    return () => window.removeEventListener("popstate", onPop);
  }, [options.ready, guard]);

  useEffect(() => {
    if (!options.dirty && !options.busy) return;
    const warn = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = true;
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [options.dirty, options.busy]);

  return {
    write, guard, navigate,
    confirmation: {
      open: leaving, destructive: true,
      title: "Porzucić niezapisane zmiany?",
      message: "Po opuszczeniu edycji utracisz zmiany w bieżącym szkicu.",
      confirmLabel: "Porzuć zmiany", cancelLabel: "Wróć do edycji",
      onCancel() {
        pending.current = null;
        setLeaving(false);
      },
      onConfirm() {
        const action = pending.current;
        pending.current = null;
        setLeaving(false);
        if (latest.current.busy) latest.current.blocked();
        else action?.();
      },
    },
  };
}
