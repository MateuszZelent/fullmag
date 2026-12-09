import { useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";

import {
  getEigenmodeListFocusIndex,
  getEigenmodePageWindow,
} from "./eigensolveModeListNavigation";

export function useEigenmodeListNavigation<Mode extends { readonly id: string }>(
  modes: readonly Mode[],
  selectedModeId: string | null,
  pageSize: number,
  scopeKey: string,
) {
  const [rovingModeId, setRovingModeId] = useState<string | null>(null);
  const [manualPage, setManualPage] = useState<{
    readonly scopeKey: string;
    readonly selectedModeId: string | null;
    readonly pageIndex: number;
  } | null>(null);
  const modeButtons = useRef(new Map<string, HTMLButtonElement>());
  const pendingFocusModeId = useRef<string | null>(null);

  const currentManualPage =
    manualPage?.scopeKey === scopeKey && manualPage.selectedModeId === selectedModeId
      ? manualPage
      : null;
  if (manualPage && !currentManualPage) {
    setManualPage(null);
  }
  const selectedIndex = modes.findIndex((mode) => mode.id === selectedModeId);
  const page = getEigenmodePageWindow(
    modes.length,
    currentManualPage?.pageIndex ?? Math.floor(Math.max(0, selectedIndex) / pageSize),
    pageSize,
  );
  const pageModes = modes.slice(page.start, page.end);
  const rovingFocusModeId = pageModes.some((mode) => mode.id === rovingModeId)
    ? rovingModeId
    : pageModes.find((mode) => mode.id === selectedModeId)?.id ?? pageModes[0]?.id ?? null;

  useLayoutEffect(() => {
    const modeId = pendingFocusModeId.current;
    if (modeId) {
      pendingFocusModeId.current = null;
      modeButtons.current.get(modeId)?.focus();
    }
  }, [page.pageIndex, scopeKey]);

  function requestPage(pageIndex: number) {
    setManualPage({ scopeKey, selectedModeId, pageIndex });
  }

  function registerModeButton(modeId: string, button: HTMLButtonElement | null) {
    if (button) modeButtons.current.set(modeId, button);
    else modeButtons.current.delete(modeId);
  }

  function onModeKeyDown(event: KeyboardEvent<HTMLButtonElement>, pageOffset: number) {
    const nextIndex = getEigenmodeListFocusIndex(page.start + pageOffset, modes.length, event.key);
    if (nextIndex === null) return;
    event.preventDefault();
    const nextMode = modes[nextIndex];
    if (!nextMode) return;

    setRovingModeId(nextMode.id);
    const nextPage = Math.floor(nextIndex / pageSize);
    if (nextPage === page.pageIndex) {
      modeButtons.current.get(nextMode.id)?.focus();
    } else {
      pendingFocusModeId.current = nextMode.id;
      requestPage(nextPage);
    }
  }

  return {
    page,
    pageModes,
    rovingFocusModeId,
    setRovingModeId,
    registerModeButton,
    onModeKeyDown,
    requestPage,
  };
}
