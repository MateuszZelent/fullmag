import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { OtherInstances } from "./OtherInstances";

describe("OtherInstances", () => {
  it("renders nothing without other instances", () => {
    expect(renderToStaticMarkup(<OtherInstances instances={[]} onOpen={vi.fn()} />)).toBe("");
  });

  it("lists each instance with its session, status and port", () => {
    const html = renderToStaticMarkup(
      <OtherInstances
        instances={[
          { port: 3206, session: { name: "fullmag-python-live", status: "awaiting_command" } },
          { port: 3210, session: null },
        ]}
        onOpen={vi.fn()}
      />,
    );
    expect(html).toContain("Other instances on this computer");
    expect(html).toContain("fullmag-python-live");
    expect(html).toContain("awaiting_command");
    expect(html).toContain("Port 3206");
    expect(html).toContain("No open session");
    expect(html).toContain('data-instance-port="3210"');
    expect(html.match(/Open in tab/g)).toHaveLength(2);
  });

  it("renders a 3D thumbnail when the peer instance exposes one", () => {
    const html = renderToStaticMarkup(
      <OtherInstances
        instances={[
          {
            port: 3206,
            session: {
              sessionId: "peer-1",
              name: "Peer nanodisk",
              status: "running",
              hasThumbnail: true,
              thumbnailUrl: "http://127.0.0.1:3206/v2/sessions/peer-1/thumbnail?v=g-9",
            },
          },
        ]}
        onOpen={vi.fn()}
      />,
    );
    expect(html).toContain("http://127.0.0.1:3206/v2/sessions/peer-1/thumbnail?v=g-9");
    expect(html).toContain("Peer nanodisk");
  });
});
