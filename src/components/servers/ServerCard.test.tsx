import { describe, expect, it, vi } from "vite-plus/test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import { renderToStaticMarkup } from "react-dom/server";
import type { Server } from "@moor/types";
import { LocaleContext } from "@/contexts/LocaleContext";
import { ServerCardError } from "./ServerCard";

const data = vi.hoisted(() => {
  const snapshot: {
    state: string;
    authorizationUrl: string | null;
    errorCode: string | null;
    errorMessage: string | null;
  } = { state: "not_required", authorizationUrl: null, errorCode: null, errorMessage: null };
  return { snapshot };
});

vi.mock("@/hooks/useServerAuthorization", () => ({
  useServerAuthorization: () => ({
    authorization: data.snapshot,
    start: async () => "https://as.example/authorize?state=s",
  }),
}));

const useSnapshot = (overrides: Partial<typeof data.snapshot>) => {
  data.snapshot = {
    state: "not_required",
    authorizationUrl: null,
    errorCode: null,
    errorMessage: null,
    ...overrides,
  };
};

const server: Server = {
  id: "server-1",
  name: "Tavily",
  connectionType: "http",
  status: "error",
  autoStart: false,
  url: "https://mcp.example/mcp",
  errorMessage: "Authorization required (HTTP 401)\nHTTP request failed: 401 Unauthorized",
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
};

function renderError() {
  return renderToStaticMarkup(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <LocaleContext.Provider value="en">
          <ServerCardError server={server} />
        </LocaleContext.Provider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("ServerCardError", () => {
  it("keeps the raw diagnostic when authorization is not involved", () => {
    useSnapshot({});
    const markup = renderError();
    expect(markup).toContain("Authorization required (HTTP 401)");
    expect(markup).not.toContain(">Authorize<");
  });

  it("offers in-place authorization instead of a bare start failure", () => {
    useSnapshot({ state: "required" });
    const markup = renderError();
    expect(markup).toContain(">Authorization required<");
    expect(markup).toContain(">Authorize<");
  });

  it("shows why authorization failed and still offers a retry", () => {
    useSnapshot({ state: "error", errorMessage: "Dynamic client registration was rejected" });
    const markup = renderError();
    expect(markup).toContain("Dynamic client registration was rejected");
    expect(markup).not.toContain(">Authorization required<");
    expect(markup).toContain(">Authorize<");
  });

  it("offers the pending link while waiting for the browser", () => {
    useSnapshot({
      state: "authorizing",
      authorizationUrl: "https://as.example/authorize?state=s",
    });
    const markup = renderError();
    expect(markup).toContain("Waiting for browser");
    expect(markup).toContain("Copy authorization link");
    expect(markup).not.toContain(">Authorize<");
  });

  it("asks to start the server once the rejected grant has been replaced", () => {
    useSnapshot({ state: "authorized" });
    const markup = renderError();
    expect(markup).toContain("Authorized. Start the server to connect.");
    expect(markup).not.toContain("Authorization required");
  });
});
