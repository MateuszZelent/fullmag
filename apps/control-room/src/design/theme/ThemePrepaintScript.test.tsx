import { isValidElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

const insertedCallbacks: Array<() => ReactNode> = [];

vi.mock("next/navigation", () => ({
  useServerInsertedHTML: (callback: () => ReactNode) => {
    insertedCallbacks.push(callback);
  },
}));

import { ThemePrepaintScript } from "./ThemePrepaintScript";
import { THEME_BOOTSTRAP_SCRIPT } from "./themePreference";

describe("ThemePrepaintScript", () => {
  it("renders null in the React tree and injects the blocking prepaint script once via useServerInsertedHTML", () => {
    insertedCallbacks.length = 0;

    const markup = renderToStaticMarkup(<ThemePrepaintScript />);
    expect(markup).toBe("");
    expect(insertedCallbacks).toHaveLength(1);

    const firstInjection = insertedCallbacks[0]?.();
    expect(isValidElement(firstInjection)).toBe(true);
    if (isValidElement<{ id?: string; dangerouslySetInnerHTML?: { __html: string } }>(firstInjection)) {
      expect(firstInjection.type).toBe("script");
      expect(firstInjection.props.id).toBe("fm-theme-prepaint");
      expect(firstInjection.props.dangerouslySetInnerHTML?.__html).toBe(THEME_BOOTSTRAP_SCRIPT);
    }

    expect(insertedCallbacks[0]?.()).toBeNull();
  });
});
