"use client";

import {
  CircleCheck,
  Info,
  OctagonX,
  TriangleAlert,
  X,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useSyncExternalStore,
  type FocusEvent,
  type KeyboardEvent,
  type SyntheticEvent,
} from "react";
import { createPortal } from "react-dom";

import { cn } from "@/shared/utils/className";

import {
  runToastExitTransition,
  supportsNativePopover,
} from "./toastMotion";
import {
  EMPTY_TOAST_SNAPSHOT,
  completeToastDismissWithSeq,
  createToastStore,
  getToastClosingSeq,
  registerToastHost,
  toast,
  toastStore,
  useToastSnapshot,
  type CreateToastStoreOptions,
  type ToastActionSpec,
  type ToastAnnouncement,
  type ToastOptions,
  type ToastPauseReason,
  type ToastRecord,
  type ToastSource,
  type ToastStore,
  type ToastStoreSnapshot,
  type ToastVariant,
} from "./toastStore";

const NARROW_VIEWPORT_QUERY = "(max-width: 759px)";
const DESKTOP_MAX_VISIBLE = 3;
const NARROW_MAX_VISIBLE = 2;

const MODAL_ARIA_SELECTOR =
  '[role="dialog"][aria-modal="true"]:not([data-state="closed"]), [role="alertdialog"]:not([data-state="closed"])';
const RADIX_OPEN_DIALOG_SELECTOR = '[role="dialog"][data-state="open"]';
const RADIX_MODAL_OVERLAY_SELECTOR =
  '[data-slot="dialog-overlay"][data-state="open"], [data-slot="sheet-overlay"][data-state="open"], [data-slot="alert-dialog-overlay"][data-state="open"], .fm-command-palette__overlay[data-state="open"]';
const RADIX_SCROLL_LOCKED_POPUP_SELECTOR =
  '[role="listbox"][data-state="open"], [role="menu"][data-state="open"], [role="dialog"][data-state="open"], [role="alertdialog"][data-state="open"], [data-radix-popper-content-wrapper]';

type DocumentWithAriaNotify = Document & {
  ariaNotify?: (text: string) => void;
};

type PopoverHTMLElement = HTMLElement & {
  showPopover?: () => void;
  hidePopover?: () => void;
};

interface ActiveExitTransition {
  readonly closingSeq: number;
  readonly cancel: () => void;
}

const subscribeNoop = () => () => {};
const getClientMounted = () => true;
const getServerMounted = () => false;

function subscribeNarrowViewport(onStoreChange: () => void): () => void {
  if (
    typeof window === "undefined" ||
    typeof window.matchMedia !== "function"
  ) {
    return () => {};
  }
  const mql = window.matchMedia(NARROW_VIEWPORT_QUERY);
  const handleChange = () => onStoreChange();
  if (typeof mql.addEventListener === "function") {
    mql.addEventListener("change", handleChange);
    return () => mql.removeEventListener("change", handleChange);
  }
  return () => {};
}

function getIsNarrowViewport(): boolean {
  if (
    typeof window === "undefined" ||
    typeof window.matchMedia !== "function"
  ) {
    return false;
  }
  return window.matchMedia(NARROW_VIEWPORT_QUERY).matches;
}

function getServerNarrowViewport(): boolean {
  return false;
}

function getSupportsNativePopoverClient(): boolean {
  return supportsNativePopover();
}

function getSupportsNativePopoverServer(): boolean {
  return false;
}

function supportsAriaNotify(): boolean {
  return (
    typeof document !== "undefined" &&
    "ariaNotify" in document &&
    typeof (document as DocumentWithAriaNotify).ariaNotify === "function"
  );
}

function getSupportsAriaNotifyServer(): boolean {
  return false;
}

function isVisibleModalElement(element: Element): boolean {
  if (
    typeof element.hasAttribute === "function" &&
    element.hasAttribute("hidden")
  ) {
    return false;
  }
  if (
    typeof element.getAttribute === "function" &&
    (element.getAttribute("aria-hidden") === "true" ||
      element.getAttribute("data-state") === "closed")
  ) {
    return false;
  }
  return true;
}

function isElementMarkedInertOrHidden(
  element: Element | null | undefined,
): boolean {
  if (!element) return false;
  if (
    typeof element.hasAttribute === "function" &&
    element.hasAttribute("inert")
  ) {
    return true;
  }
  if (
    typeof element.getAttribute === "function" &&
    (element.getAttribute("data-aria-hidden") === "true" ||
      element.getAttribute("aria-hidden") === "true")
  ) {
    return true;
  }
  return false;
}

function isVisibleRadixPopup(element: Element): boolean {
  if (!isVisibleModalElement(element)) {
    return false;
  }
  if (
    typeof element.hasAttribute === "function" &&
    element.hasAttribute("data-radix-popper-content-wrapper")
  ) {
    const firstChild = element.firstElementChild;
    if (firstChild && !isVisibleModalElement(firstChild)) {
      return false;
    }
  }
  return true;
}

function hasBodyScrollLock(doc: Document): boolean {
  const body = doc.body;
  return Boolean(
    body &&
      typeof body.hasAttribute === "function" &&
      body.hasAttribute("data-scroll-locked"),
  );
}

function hasBodyRadixModalMarkers(doc: Document): boolean {
  if (hasBodyScrollLock(doc)) {
    return true;
  }
  const body = doc.body;
  if (!body) return false;
  const children = body.children;
  if (children && typeof children.length === "number") {
    for (let index = 0; index < children.length; index += 1) {
      const child = children[index];
      if (
        child &&
        typeof child.getAttribute === "function" &&
        child.getAttribute("data-aria-hidden") === "true"
      ) {
        return true;
      }
    }
  }
  return false;
}

/**
 * Detects whether an active modal layer or modal popup is currently open:
 * - `.fm-toast-viewport` itself has been marked inert/hidden by an active modal
 *   layer (e.g. Radix `hideOthers()` / `inertOthers()` stamping
 *   `aria-hidden="true"`, `data-aria-hidden="true"`, or `inert`)
 * - Native `<dialog>` opened via `showModal()` (`dialog:modal`)
 * - Explicit ARIA modal dialog / alertdialog (`aria-modal="true"` / `role="alertdialog"`)
 * - Modal Radix popups (`Select`, `DropdownMenu`, `ContextMenu`, `Dialog`,
 *   `Sheet`, modal `Popover`) when `body[data-scroll-locked]` is active
 *   alongside an open listbox/menu/dialog/alertdialog/popper wrapper
 * - Radix `<Dialog>` / `<Sheet>` / Command Palette (`[role="dialog"][data-state="open"]`
 *   paired with an open modal overlay or Radix's `body[data-scroll-locked]` /
 *   `body > [data-aria-hidden="true"]` inert markers — excluding non-modal
 *   Popovers, Tooltips, and HoverCards).
 */
export function detectActiveModalDialog(
  doc: Document | undefined = typeof document !== "undefined"
    ? document
    : undefined,
  viewportEl?: Element | null,
): boolean {
  if (!doc) return false;

  let resolvedViewport: Element | null | undefined = viewportEl;
  if (
    resolvedViewport === undefined &&
    typeof doc.querySelector === "function"
  ) {
    try {
      resolvedViewport = doc.querySelector(".fm-toast-viewport");
    } catch {
      resolvedViewport = null;
    }
  }
  if (isElementMarkedInertOrHidden(resolvedViewport)) {
    return true;
  }

  if (typeof doc.querySelector === "function") {
    try {
      const nativeModal = doc.querySelector("dialog:modal");
      if (nativeModal && isVisibleModalElement(nativeModal)) {
        return true;
      }
    } catch {
      // JSDOM / minimal test DOMs do not implement `:modal`.
    }
  }

  if (typeof doc.querySelectorAll === "function") {
    try {
      const ariaModals = doc.querySelectorAll(MODAL_ARIA_SELECTOR);
      for (const modal of ariaModals) {
        if (isVisibleModalElement(modal)) {
          return true;
        }
      }
    } catch {
      // Minimal test DOMs may not parse attribute `:not(...)` selectors.
    }

    if (hasBodyScrollLock(doc)) {
      try {
        const modalPopups = doc.querySelectorAll(
          RADIX_SCROLL_LOCKED_POPUP_SELECTOR,
        );
        for (const popup of modalPopups) {
          if (isVisibleRadixPopup(popup)) {
            return true;
          }
        }
      } catch {
        // Ignore selector syntax issues on minimal test DOMs.
      }
    }

    try {
      const openRadixDialogs = doc.querySelectorAll(RADIX_OPEN_DIALOG_SELECTOR);
      let hasVisibleRadixDialog = false;
      for (const dialog of openRadixDialogs) {
        if (isVisibleModalElement(dialog)) {
          hasVisibleRadixDialog = true;
          break;
        }
      }

      if (hasVisibleRadixDialog) {
        if (hasBodyRadixModalMarkers(doc)) {
          return true;
        }
        const overlays = doc.querySelectorAll(RADIX_MODAL_OVERLAY_SELECTOR);
        for (const overlay of overlays) {
          if (isVisibleModalElement(overlay)) {
            return true;
          }
        }
      }
    } catch {
      // Ignore selector syntax issues on minimal test DOMs.
    }
  }

  return false;
}

function isElementConnected(element: HTMLElement): boolean {
  if (typeof element.isConnected === "boolean") {
    return element.isConnected;
  }
  return element.parentNode !== null;
}

function renderVariantIcon(variant: ToastVariant) {
  switch (variant) {
    case "success":
      return <CircleCheck size={16} aria-hidden="true" />;
    case "warning":
      return <TriangleAlert size={16} aria-hidden="true" />;
    case "error":
      return <OctagonX size={16} aria-hidden="true" />;
    case "info":
    default:
      return <Info size={16} aria-hidden="true" />;
  }
}

export interface ToastCardProps {
  readonly record: ToastRecord;
  readonly onRequestDismiss: (id: string) => void;
  readonly onPauseTimer?: (id: string, reason: ToastPauseReason) => void;
  readonly onResumeTimer?: (id: string, reason: ToastPauseReason) => void;
  readonly onSetExpanded?: (id: string, expanded: boolean) => void;
  readonly cardRef?: (element: HTMLElement | null) => void;
  readonly className?: string;
}

export function ToastCard({
  record,
  onRequestDismiss,
  onPauseTimer,
  onResumeTimer,
  onSetExpanded,
  cardRef,
  className,
}: ToastCardProps) {
  const handleKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onRequestDismiss(record.id);
    }
  };

  const handlePointerEnter = () => {
    onPauseTimer?.(record.id, "hover");
  };

  const handlePointerLeave = () => {
    onResumeTimer?.(record.id, "hover");
  };

  const handleFocus = () => {
    onPauseTimer?.(record.id, "focus");
  };

  const handleBlur = (event: FocusEvent<HTMLElement>) => {
    const nextFocused = event.relatedTarget as Node | null;
    if (!nextFocused || !event.currentTarget.contains(nextFocused)) {
      onResumeTimer?.(record.id, "focus");
    }
  };

  const handleDetailsToggle = (event: SyntheticEvent<HTMLDetailsElement>) => {
    onSetExpanded?.(record.id, event.currentTarget.open);
  };

  const handleActionClick = () => {
    const action = record.action;
    if (!action) return;
    action.onClick();
    if (action.dismissOnClick !== false) {
      onRequestDismiss(record.id);
    }
  };

  return (
    <article
      ref={cardRef}
      className={cn("fm-toast", className)}
      data-toast-id={record.id}
      data-variant={record.variant}
      data-toast-source={record.source}
      data-command-id={record.commandId}
      data-command-status={record.commandStatus}
      data-closing={record.closing ? "" : undefined}
      data-expanded={record.technical ? String(record.expanded) : undefined}
      tabIndex={-1}
      onKeyDown={handleKeyDown}
      onPointerEnter={handlePointerEnter}
      onPointerLeave={handlePointerLeave}
      onFocus={handleFocus}
      onBlur={handleBlur}
    >
      <span className="fm-toast__icon" aria-hidden="true">
        {renderVariantIcon(record.variant)}
      </span>
      <div className="fm-toast__body">
        <strong className="fm-toast__title">
          {record.title}
          {record.repeatCount > 1 ? (
            <span className="fm-toast__repeat">{` ×${record.repeatCount}`}</span>
          ) : null}
        </strong>
        {record.description ? (
          <p className="fm-toast__description">{record.description}</p>
        ) : null}
        {record.technical ? (
          <details
            className="fm-toast__technical"
            open={record.expanded}
            onToggle={handleDetailsToggle}
          >
            <summary>Technical details</summary>
            <code>{record.technical}</code>
          </details>
        ) : null}
      </div>
      <div className="fm-toast__actions">
        {record.action ? (
          <button
            type="button"
            className="fm-toast__action"
            aria-label={
              record.action.altText
                ? `${record.action.label} — ${record.action.altText}`
                : undefined
            }
            onClick={handleActionClick}
          >
            {record.action.label}
          </button>
        ) : null}
        <button
          type="button"
          className="fm-toast__close"
          aria-label={`Dismiss ${record.title}`}
          onClick={() => onRequestDismiss(record.id)}
        >
          <X size={14} aria-hidden="true" />
        </button>
      </div>
    </article>
  );
}

export interface ToastHostProps {
  readonly store?: ToastStore;
  readonly className?: string;
}

/**
 * Unified top-layer toast host (`popover="manual"` with fixed-position portal
 * fallback), centralized screen-reader announcer, modal suppression observer,
 * and keyboard focus lifecycle manager. Mount once at the workspace root.
 */
export function ToastHost({
  store = toastStore,
  className,
}: ToastHostProps) {
  const mounted = useSyncExternalStore(
    subscribeNoop,
    getClientMounted,
    getServerMounted,
  );
  const isNarrow = useSyncExternalStore(
    subscribeNarrowViewport,
    getIsNarrowViewport,
    getServerNarrowViewport,
  );
  const nativePopover = useSyncExternalStore(
    subscribeNoop,
    getSupportsNativePopoverClient,
    getSupportsNativePopoverServer,
  );
  const hasAriaNotify = useSyncExternalStore(
    subscribeNoop,
    supportsAriaNotify,
    getSupportsAriaNotifyServer,
  );

  const snapshot = useToastSnapshot(store);
  const viewportRef = useRef<HTMLElement | null>(null);
  const politeRegionRef = useRef<HTMLDivElement | null>(null);
  const assertiveRegionRef = useRef<HTMLDivElement | null>(null);
  const lastExternalFocusRef = useRef<HTMLElement | null>(null);
  const cardElementsRef = useRef<Map<string, HTMLElement>>(new Map());
  const exitCleanupsRef = useRef<Map<string, ActiveExitTransition>>(new Map());
  const lastAnnouncementRef = useRef<ToastAnnouncement | null>(null);
  const lastAriaNotifySeqRef = useRef<number>(
    snapshot.items.length === 0 ? (snapshot.announcement?.seq ?? 0) : 0,
  );

  const maxVisible = isNarrow ? NARROW_MAX_VISIBLE : DESKTOP_MAX_VISIBLE;
  const visible = useMemo(
    () =>
      snapshot.modalSuppressed
        ? ([] as readonly ToastRecord[])
        : snapshot.items.slice(-maxVisible),
    [maxVisible, snapshot.items, snapshot.modalSuppressed],
  );
  const hiddenCount = snapshot.modalSuppressed
    ? 0
    : Math.max(0, snapshot.items.length - visible.length);
  const shouldBeOpen = !snapshot.modalSuppressed && visible.length > 0;
  const showOverflowBar =
    shouldBeOpen && (hiddenCount > 0 || snapshot.items.length >= 2);

  // Register host so timed dismissals animate via `[data-closing]`.
  useEffect(() => {
    if (!mounted) return;
    return registerToastHost(store);
  }, [mounted, store]);

  // Set native `popover="manual"` attribute imperatively via ref to avoid React
  // IDL attribute mismatches and polyfill accessor shadowing.
  useLayoutEffect(() => {
    if (!mounted) return;
    const el = viewportRef.current;
    if (!el) return;
    if (nativePopover) {
      if (el.getAttribute("popover") !== "manual") {
        el.setAttribute("popover", "manual");
      }
    } else if (el.hasAttribute("popover")) {
      el.removeAttribute("popover");
    }
  }, [mounted, nativePopover]);

  // Synchronously cancel stale exit transitions during commit whenever a toast
  // is revived (`closing: true -> false`), re-closed with a new `closingSeq`,
  // or removed before its prior animation settled.
  useLayoutEffect(() => {
    if (!mounted) return;
    for (const [id, active] of [...exitCleanupsRef.current.entries()]) {
      const currentSeq = getToastClosingSeq(store, id);
      if (currentSeq === null || currentSeq !== active.closingSeq) {
        active.cancel();
        exitCleanupsRef.current.delete(id);
      }
    }
  }, [mounted, snapshot.items, store]);

  // Synchronize native top-layer popover visibility. `visible` still contains
  // closing items until `completeDismiss`, so `hidePopover()` runs only after
  // active exit animations finish (or immediately on modal suppression).
  useLayoutEffect(() => {
    if (!mounted || !nativePopover) return;
    const el = viewportRef.current as PopoverHTMLElement | null;
    if (!el) return;

    let isOpen = false;
    if (typeof el.matches === "function") {
      try {
        isOpen = el.matches(":popover-open");
      } catch {
        isOpen = false;
      }
    }

    if (shouldBeOpen) {
      if (!isOpen && typeof el.showPopover === "function") {
        try {
          el.showPopover();
        } catch {
          // Ignore detached or concurrent top-layer transition errors.
        }
      }
    } else if (isOpen && typeof el.hidePopover === "function") {
      try {
        el.hidePopover();
      } catch {
        // Ignore detached or already-closed top-layer errors.
      }
    }
  }, [mounted, nativePopover, shouldBeOpen]);

  // Observe modal layers on `document.body` to suppress top-layer toasts while
  // dialogs or modal popups make background DOM inert (including Radix Dialog,
  // Sheet, Command Palette, Select, DropdownMenu, and ContextMenu).
  useEffect(() => {
    if (!mounted || typeof document === "undefined" || !document.body) return;

    const syncModalState = () => {
      store.setModalSuppressed(
        detectActiveModalDialog(document, viewportRef.current),
      );
    };

    syncModalState();

    if (typeof MutationObserver !== "function") {
      return () => {
        store.setModalSuppressed(false);
      };
    }

    const observer = new MutationObserver(syncModalState);
    observer.observe(document.body, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: [
        "open",
        "data-state",
        "aria-modal",
        "role",
        "hidden",
        "aria-hidden",
        "data-aria-hidden",
        "inert",
        "data-scroll-locked",
      ],
    });

    return () => {
      observer.disconnect();
      store.setModalSuppressed(false);
    };
  }, [mounted, store]);

  // Pause timers while the tab is hidden and resume when visible again.
  useEffect(() => {
    if (!mounted || typeof document === "undefined") return;

    const syncVisibility = () => {
      const hidden = document.visibilityState === "hidden";
      for (const item of store.getSnapshot().items) {
        if (hidden) {
          store.pauseTimer(item.id, "visibility");
        } else {
          store.resumeTimer(item.id, "visibility");
        }
      }
    };

    syncVisibility();

    if (typeof document.addEventListener !== "function") return;
    document.addEventListener("visibilitychange", syncVisibility);

    return () => {
      document.removeEventListener("visibilitychange", syncVisibility);
      for (const item of store.getSnapshot().items) {
        store.resumeTimer(item.id, "visibility");
      }
    };
  }, [mounted, store]);

  // Ensure any toast added while the tab is already hidden is also paused.
  useEffect(() => {
    if (!mounted || typeof document === "undefined") return;
    if (document.visibilityState !== "hidden") return;
    for (const item of snapshot.items) {
      store.pauseTimer(item.id, "visibility");
    }
  }, [mounted, snapshot.items, store]);

  // Track last focused element outside the toast viewport for clean focus
  // restoration when the final focused toast is dismissed.
  useEffect(() => {
    if (
      !mounted ||
      typeof document === "undefined" ||
      typeof document.addEventListener !== "function"
    ) {
      return;
    }

    const initialActive = document.activeElement;
    const viewport = viewportRef.current;
    if (
      typeof HTMLElement !== "undefined" &&
      initialActive instanceof HTMLElement &&
      initialActive !== document.body &&
      initialActive !== document.documentElement &&
      (!viewport || !viewport.contains(initialActive))
    ) {
      lastExternalFocusRef.current = initialActive;
    }

    const handleDocumentFocusIn = (event: Event) => {
      const target = event.target;
      const currentViewport = viewportRef.current;
      if (
        typeof HTMLElement !== "undefined" &&
        target instanceof HTMLElement &&
        target !== document.body &&
        target !== document.documentElement &&
        (!currentViewport || !currentViewport.contains(target))
      ) {
        lastExternalFocusRef.current = target;
      }
    };

    document.addEventListener("focusin", handleDocumentFocusIn);
    return () => {
      document.removeEventListener("focusin", handleDocumentFocusIn);
    };
  }, [mounted]);

  // Drive exit animations for any toast entering `closing === true`.
  useEffect(() => {
    if (!mounted) return;
    const visibleIds = new Set(
      snapshot.modalSuppressed
        ? []
        : snapshot.items.slice(-maxVisible).map((item) => item.id),
    );

    for (const item of snapshot.items) {
      if (!item.closing) continue;
      const closingSeq = getToastClosingSeq(store, item.id);
      if (closingSeq === null) continue;

      const existing = exitCleanupsRef.current.get(item.id);
      if (existing && existing.closingSeq === closingSeq) continue;
      if (existing) {
        existing.cancel();
        exitCleanupsRef.current.delete(item.id);
      }

      if (snapshot.modalSuppressed || !visibleIds.has(item.id)) {
        completeToastDismissWithSeq(store, item.id, closingSeq);
        continue;
      }

      const cardEl = cardElementsRef.current.get(item.id) ?? null;
      let completedSync = false;
      const cancel = runToastExitTransition(cardEl, () => {
        completedSync = true;
        const tracked = exitCleanupsRef.current.get(item.id);
        if (tracked && tracked.closingSeq === closingSeq) {
          exitCleanupsRef.current.delete(item.id);
        }
        completeToastDismissWithSeq(store, item.id, closingSeq);
      });
      if (!completedSync) {
        exitCleanupsRef.current.set(item.id, { closingSeq, cancel });
      }
    }
  }, [mounted, maxVisible, snapshot.items, snapshot.modalSuppressed, store]);

  // Clean up any in-flight exit timers on unmount.
  useEffect(() => {
    const cleanups = exitCleanupsRef.current;
    return () => {
      for (const active of cleanups.values()) {
        active.cancel();
      }
      cleanups.clear();
    };
  }, []);

  // Announce via native `document.ariaNotify()` when supported, or imperatively
  // drive the ref-only fallback live-region divs (zero React text children so
  // repeated clear+reinsert never corrupts React Text fibers).
  useEffect(() => {
    if (!mounted) return;
    const current = snapshot.announcement;
    const politeNode = politeRegionRef.current;
    const assertiveNode = assertiveRegionRef.current;

    if (!current) {
      if (politeNode) politeNode.textContent = "";
      if (assertiveNode) assertiveNode.textContent = "";
      lastAnnouncementRef.current = null;
      return;
    }

    if (hasAriaNotify) {
      if (politeNode) politeNode.textContent = "";
      if (assertiveNode) assertiveNode.textContent = "";
      if (current.seq !== lastAriaNotifySeqRef.current) {
        lastAriaNotifySeqRef.current = current.seq;
        const doc = document as DocumentWithAriaNotify;
        try {
          doc.ariaNotify?.(current.text);
        } catch {
          // Ignore host/browser ariaNotify edge errors.
        }
      }
      lastAnnouncementRef.current = current;
      return;
    }

    const previous = lastAnnouncementRef.current;
    lastAnnouncementRef.current = current;

    const targetNode =
      current.priority === "assertive" ? assertiveNode : politeNode;
    const otherNode =
      current.priority === "assertive" ? politeNode : assertiveNode;

    if (otherNode) {
      otherNode.textContent = "";
    }
    if (!targetNode) return;

    const isIdenticalRepeat =
      previous !== null &&
      previous.seq !== current.seq &&
      previous.priority === current.priority &&
      previous.text === current.text;

    if (isIdenticalRepeat) {
      targetNode.textContent = "";
      if (typeof requestAnimationFrame === "function") {
        const frameId = requestAnimationFrame(() => {
          if (isElementConnected(targetNode)) {
            targetNode.textContent = current.text;
          }
        });
        return () => {
          if (typeof cancelAnimationFrame === "function") {
            cancelAnimationFrame(frameId);
          }
        };
      }
    }

    targetNode.textContent = current.text;
  }, [mounted, hasAriaNotify, snapshot.announcement]);

  const restoreExternalFocus = useCallback(() => {
    const previous = lastExternalFocusRef.current;
    if (
      previous &&
      isElementConnected(previous) &&
      typeof previous.focus === "function"
    ) {
      previous.focus();
    }
  }, []);

  const moveFocusOnDismiss = useCallback(
    (dismissingId: string) => {
      if (typeof document === "undefined") return;
      const cardEl = cardElementsRef.current.get(dismissingId);
      const activeEl = document.activeElement;
      const focusInsideDismissingCard = Boolean(
        cardEl && activeEl && cardEl.contains(activeEl as Node),
      );
      if (!focusInsideDismissingCard) return;

      const activeVisible = visible.filter((item) => !item.closing);
      const currentIndex = activeVisible.findIndex(
        (item) => item.id === dismissingId,
      );
      const neighbor =
        currentIndex >= 0
          ? (activeVisible[currentIndex + 1] ??
            activeVisible[currentIndex - 1])
          : undefined;

      if (neighbor) {
        const neighborCard = cardElementsRef.current.get(neighbor.id);
        const closeButton =
          typeof neighborCard?.querySelector === "function"
            ? neighborCard.querySelector<HTMLElement>(".fm-toast__close")
            : null;
        if (closeButton && typeof closeButton.focus === "function") {
          closeButton.focus();
          return;
        }
        if (neighborCard && typeof neighborCard.focus === "function") {
          neighborCard.focus();
          return;
        }
      }

      restoreExternalFocus();
    },
    [restoreExternalFocus, visible],
  );

  const handleRequestDismiss = useCallback(
    (id: string) => {
      moveFocusOnDismiss(id);
      store.beginDismiss(id);
    },
    [moveFocusOnDismiss, store],
  );

  const handleDismissAll = useCallback(() => {
    const viewport = viewportRef.current;
    const activeEl =
      typeof document !== "undefined" ? document.activeElement : null;
    if (viewport && activeEl && viewport.contains(activeEl as Node)) {
      restoreExternalFocus();
    }
    store.dismissAll();
  }, [restoreExternalFocus, store]);

  const handlePauseTimer = useCallback(
    (id: string, reason: ToastPauseReason) => {
      store.pauseTimer(id, reason);
    },
    [store],
  );

  const handleResumeTimer = useCallback(
    (id: string, reason: ToastPauseReason) => {
      store.resumeTimer(id, reason);
    },
    [store],
  );

  const handleSetExpanded = useCallback(
    (id: string, expanded: boolean) => {
      store.setExpanded(id, expanded);
    },
    [store],
  );

  const handleViewportFocusCapture = useCallback(
    (event: FocusEvent<HTMLElement>) => {
      const related = event.relatedTarget;
      if (
        typeof HTMLElement !== "undefined" &&
        related instanceof HTMLElement &&
        related !== document.body &&
        related !== document.documentElement &&
        !event.currentTarget.contains(related)
      ) {
        lastExternalFocusRef.current = related;
      }
    },
    [],
  );

  if (!mounted || typeof document === "undefined" || !document.body) {
    return null;
  }

  const hasFallbackAnnouncement =
    !hasAriaNotify && snapshot.announcement !== null;

  return createPortal(
    <>
      <div className="fm-visually-hidden" data-toast-announcer="">
        {hasFallbackAnnouncement ? <p>Screen reader announcements</p> : null}
        <div
          ref={politeRegionRef}
          role="status"
          aria-live="polite"
          aria-atomic="true"
        />
        <div
          ref={assertiveRegionRef}
          role="alert"
          aria-live="assertive"
          aria-atomic="true"
        />
      </div>

      <section
        ref={viewportRef}
        role="region"
        aria-label="Notifications"
        className={cn("fm-toast-viewport", className)}
        data-placement={isNarrow ? "top" : "bottom-end"}
        data-popover-mode={nativePopover ? "native" : "fallback"}
        data-open={shouldBeOpen ? "" : undefined}
        hidden={!nativePopover && !shouldBeOpen ? true : undefined}
        onFocusCapture={handleViewportFocusCapture}
      >
        {showOverflowBar ? (
          <div className="fm-toast-overflow">
            {hiddenCount > 0 ? (
              <span className="fm-toast-overflow__count">
                {`+${hiddenCount} more`}
              </span>
            ) : null}
            <button
              type="button"
              className="fm-toast-overflow__dismiss-all"
              onClick={handleDismissAll}
            >
              Dismiss all
            </button>
          </div>
        ) : null}

        <ul className="fm-toast-list" role="list">
          {visible.map((item) => (
            <li
              key={item.id}
              className="fm-toast-item"
              data-closing={item.closing ? "" : undefined}
            >
              <ToastCard
                record={item}
                cardRef={(node) => {
                  if (node) {
                    cardElementsRef.current.set(item.id, node);
                  } else {
                    cardElementsRef.current.delete(item.id);
                  }
                }}
                onRequestDismiss={handleRequestDismiss}
                onPauseTimer={handlePauseTimer}
                onResumeTimer={handleResumeTimer}
                onSetExpanded={handleSetExpanded}
              />
            </li>
          ))}
        </ul>
      </section>
    </>,
    document.body,
  );
}

export {
  EMPTY_TOAST_SNAPSHOT,
  createToastStore,
  toast,
  toastStore,
  useToastSnapshot,
};
export type {
  CreateToastStoreOptions,
  ToastActionSpec,
  ToastAnnouncement,
  ToastOptions,
  ToastPauseReason,
  ToastRecord,
  ToastSource,
  ToastStore,
  ToastStoreSnapshot,
  ToastVariant,
};
