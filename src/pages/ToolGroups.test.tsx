import { describe, expect, it } from "vite-plus/test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderToStaticMarkup } from "react-dom/server";
import { ToolGroups } from "./ToolGroups";

describe("ToolGroups", () => {
  it("renders the management page and loading state", () => {
    const queryClient = new QueryClient();
    const markup = renderToStaticMarkup(
      <QueryClientProvider client={queryClient}>
        <ToolGroups />
      </QueryClientProvider>,
    );
    expect(markup).toContain("Tool Groups");
    expect(markup).toContain("Create Tool Group");
    expect(markup).toContain("Loading...");
  });
});
