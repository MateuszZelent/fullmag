import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { homeView } from "../layout/homeView";
import { installSimulationPreparationTestDom } from "../layout/simulationPreparationTestDom.test-support";
import type { SessionResourceIdentity } from "../resources/sessionResourceIdentity";
import type { KernelApi } from "../types";

const mockCapture = vi.fn();

vi.mock("@/modules/viewport-3d/public", () => ({
  captureRegisteredViewport3DThumbnail: () => mockCapture(),
}));

import { SessionThumbnailConnector } from "./SessionThumbnailConnector";

function makeIdentity(sessionId: string, epoch: string): SessionResourceIdentity {
  return {
    apiInstanceId: "api-1",
    requestScopeEpoch: `api-1:${epoch}`,
    sessionEpoch: epoch,
    sessionId,
  };
}

function makeKernel(
  uploadThumbnail: ReturnType<typeof vi.fn>,
  invalidate: ReturnType<typeof vi.fn>,
): KernelApi {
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
    homeView.resetForTests();
    mockCapture.mockReset();
  });

  afterEach(() => {
    homeView.resetForTests();
  });

  it("does not capture or upload while staying in the workspace", async () => {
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

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(<SessionThumbnailConnector kernel={kernel} sessionIdentity={identity} />);
      });
      await act(async () => {
        root.render(
          <SessionThumbnailConnector
            kernel={makeKernel(upload, invalidate)}
            sessionIdentity={identity}
          />,
        );
      });
      expect(mockCapture).not.toHaveBeenCalled();
      expect(upload).not.toHaveBeenCalled();
      expect(invalidate).not.toHaveBeenCalled();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("does not capture when mounted directly in Home", async () => {
    const dom = installSimulationPreparationTestDom();
    homeView.open("home");
    const upload = vi.fn();
    const invalidate = vi.fn();
    const kernel = makeKernel(upload, invalidate);

    mockCapture.mockResolvedValue({
      colouring: "none",
      height: 200,
      pngBase64: "DIRECT_HOME_FRAME",
      width: 320,
    });

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          <SessionThumbnailConnector
            kernel={kernel}
            sessionIdentity={makeIdentity("s-1", "s-1@1")}
          />,
        );
      });
      expect(mockCapture).not.toHaveBeenCalled();
      expect(upload).not.toHaveBeenCalled();
      expect(invalidate).not.toHaveBeenCalled();
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("captures on Home transition, deduplicates identical frames, and re-uploads changed frames", async () => {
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

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(<SessionThumbnailConnector kernel={kernel} sessionIdentity={identity} />);
      });
      expect(mockCapture).not.toHaveBeenCalled();

      // Transition false -> true uploads once and invalidates sessions.
      await act(async () => {
        homeView.open("home");
      });
      expect(mockCapture).toHaveBeenCalledOnce();
      expect(upload).toHaveBeenCalledOnce();
      expect(upload).toHaveBeenCalledWith(
        { colouring: "hsl-sphere", png_base64: "FRAME_ONE_PNG" },
        expect.objectContaining({ sessionScopeKey: expect.stringContaining("session=s-1") }),
      );
      expect(invalidate).toHaveBeenCalledOnce();

      // Returning to workspace and reopening Home with the exact same PNG skips re-upload.
      await act(async () => {
        homeView.close();
      });
      await act(async () => {
        homeView.open("home");
      });
      expect(mockCapture).toHaveBeenCalledTimes(2);
      expect(upload).toHaveBeenCalledOnce();
      expect(invalidate).toHaveBeenCalledOnce();

      // Changing the PNG frame triggers a new upload.
      mockCapture.mockResolvedValue({
        colouring: "hsl-sphere",
        height: 200,
        pngBase64: "FRAME_TWO_PNG",
        width: 320,
      });
      await act(async () => {
        homeView.close();
      });
      await act(async () => {
        homeView.open("home");
      });
      expect(mockCapture).toHaveBeenCalledTimes(3);
      expect(upload).toHaveBeenCalledTimes(2);
      expect(upload).toHaveBeenLastCalledWith(
        { colouring: "hsl-sphere", png_base64: "FRAME_TWO_PNG" },
        expect.objectContaining({ sessionScopeKey: expect.stringContaining("session=s-1") }),
      );
      expect(invalidate).toHaveBeenCalledTimes(2);
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });

  it("isolates frame fingerprints across session changes", async () => {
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

    const container = dom.document.createElement("div");
    const root = createRoot(container as unknown as Element);
    try {
      await act(async () => {
        root.render(
          <SessionThumbnailConnector
            kernel={kernel}
            sessionIdentity={makeIdentity("s-1", "s-1@1")}
          />,
        );
      });

      await act(async () => {
        homeView.open("home");
      });
      expect(mockCapture).toHaveBeenCalledOnce();
      expect(upload).toHaveBeenCalledOnce();

      // Switch to a different session and open Home again — must upload even with identical frame.
      await act(async () => {
        homeView.close();
      });
      await act(async () => {
        root.render(
          <SessionThumbnailConnector
            kernel={kernel}
            sessionIdentity={makeIdentity("s-2", "s-2@2")}
          />,
        );
      });
      await act(async () => {
        homeView.open("home");
      });
      expect(upload).toHaveBeenCalledTimes(2);
      expect(upload).toHaveBeenLastCalledWith(
        { colouring: "none", png_base64: "HOME_VIEW_FRAME" },
        expect.objectContaining({ sessionScopeKey: expect.stringContaining("session=s-2") }),
      );
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
