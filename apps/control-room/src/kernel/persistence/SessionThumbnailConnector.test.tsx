import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { homeView } from "../layout/homeView";
import { installSimulationPreparationTestDom } from "../layout/simulationPreparationTestDom.test-support";
import type { SessionResourceIdentity } from "../resources/sessionResourceIdentity";
import type { KernelApi } from "../types";

const mockCapture = vi.fn();
let mockSelectorValue: { sessionKey: string; revisionToken: string } | null = null;

vi.mock("@/modules/viewport-3d/public", () => ({
  captureRegisteredViewport3DThumbnail: () => mockCapture(),
}));

vi.mock("../resources/useSessionStatus", () => ({
  useSessionStatusSelector: () => mockSelectorValue,
}));

import {
  SESSION_THUMBNAIL_DEBOUNCE_MS,
  SessionThumbnailConnector,
} from "./SessionThumbnailConnector";

function makeIdentity(sessionId: string, epoch: string): SessionResourceIdentity {
  return {
    apiInstanceId: "api-1",
    requestScopeEpoch: `api-1:${epoch}`,
    sessionEpoch: epoch,
    sessionId,
  };
}

function makeKernel(uploadThumbnail: ReturnType<typeof vi.fn>, invalidate: ReturnType<typeof vi.fn>): KernelApi {
  return {
    api: {
      sessions: {
        uploadThumbnail,
      },
    },
    resources: {
      invalidate,
    },
  } as unknown as KernelApi;
}

describe("SessionThumbnailConnector", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    homeView.resetForTests();
    mockCapture.mockReset();
    mockSelectorValue = null;
  });

  afterEach(() => {
    homeView.resetForTests();
    vi.useRealTimers();
  });

  it("debounces captures after a visual revision change and deduplicates identical frames", async () => {
    const dom = installSimulationPreparationTestDom();
    const upload = vi.fn(async () => ({
      bytes: 12,
      colouring: "hsl-sphere",
      sha256: "abc",
      thumbnail_revision: "v-abc",
    }));
    const invalidate = vi.fn();
    const kernel = makeKernel(upload, invalidate);
    const identity = makeIdentity("s-1", "s-1@1");

    mockCapture.mockResolvedValue({
      colouring: "hsl-sphere",
      height: 200,
      pngBase64: "FRAME_ONE_PNG",
      width: 320,
    });
    mockSelectorValue = { sessionKey: "s-1\u0000s-1@1", revisionToken: "1:0:0:0:0" };

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(<SessionThumbnailConnector kernel={kernel} sessionIdentity={identity} />);
      });
      expect(mockCapture).not.toHaveBeenCalled();

      await act(async () => {
        await vi.advanceTimersByTimeAsync(SESSION_THUMBNAIL_DEBOUNCE_MS);
      });
      expect(mockCapture).toHaveBeenCalledOnce();
      expect(upload).toHaveBeenCalledOnce();
      expect(upload).toHaveBeenCalledWith(
        { colouring: "hsl-sphere", png_base64: "FRAME_ONE_PNG" },
        expect.objectContaining({ sessionScopeKey: expect.stringContaining("session=s-1") }),
      );
      expect(invalidate).toHaveBeenCalledOnce();

      // Another revision producing the exact same PNG frame does not re-upload.
      mockSelectorValue = { sessionKey: "s-1\u0000s-1@1", revisionToken: "2:0:0:0:0" };
      await act(async () => {
        root.render(<SessionThumbnailConnector kernel={kernel} sessionIdentity={identity} />);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(SESSION_THUMBNAIL_DEBOUNCE_MS);
      });
      expect(mockCapture).toHaveBeenCalledTimes(2);
      expect(upload).toHaveBeenCalledOnce();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("captures immediately when opening Home and isolates uploads across session changes", async () => {
    const dom = installSimulationPreparationTestDom();
    const upload = vi.fn(async () => ({
      bytes: 12,
      colouring: "none",
      sha256: "def",
      thumbnail_revision: "v-def",
    }));
    const invalidate = vi.fn();
    const kernel = makeKernel(upload, invalidate);

    mockCapture.mockResolvedValue({
      colouring: "none",
      height: 200,
      pngBase64: "HOME_VIEW_FRAME",
      width: 320,
    });
    mockSelectorValue = { sessionKey: "s-1\u0000s-1@1", revisionToken: "1:0:0:0:0" };

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          <SessionThumbnailConnector kernel={kernel} sessionIdentity={makeIdentity("s-1", "s-1@1")} />,
        );
      });

      // Immediately open Home before debounce elapses.
      await act(async () => {
        homeView.open("home");
      });
      expect(mockCapture).toHaveBeenCalledOnce();
      expect(upload).toHaveBeenCalledOnce();

      // Switch to a different session and open Home again — must upload even with identical frame.
      await act(async () => {
        homeView.close();
      });
      mockSelectorValue = { sessionKey: "s-2\u0000s-2@2", revisionToken: "1:0:0:0:0" };
      await act(async () => {
        root.render(
          <SessionThumbnailConnector kernel={kernel} sessionIdentity={makeIdentity("s-2", "s-2@2")} />,
        );
      });
      await act(async () => {
        homeView.open("home");
      });
      expect(upload).toHaveBeenCalledTimes(2);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
