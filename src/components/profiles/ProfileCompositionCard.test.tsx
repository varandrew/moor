import { describe, expect, it } from "vite-plus/test";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderToStaticMarkup } from "react-dom/server";
import { ProfileCompositionCard } from "./ProfileCompositionCard";
import type { ProfileDetail } from "@moor/types";

const profile: ProfileDetail = {
  id: "profile-1",
  name: "Research",
  isActive: false,
  exposureMode: "direct",
  riskPolicy: "advisory",
  membershipMode: "legacy",
  toolGroupIds: [],
  manualTools: [],
  createdAt: "2026-01-01",
  updatedAt: "2026-01-01",
  servers: [],
};

describe("ProfileCompositionCard", () => {
  it("keeps legacy membership as the explicit default", () => {
    const markup = renderToStaticMarkup(
      <QueryClientProvider client={new QueryClient()}>
        <ProfileCompositionCard profile={profile} />
      </QueryClientProvider>,
    );
    expect(markup).toContain("Tool Membership");
    expect(markup).not.toContain(">Manual tools</p>");
  });

  it("shows manual tools and group composition in composed mode", () => {
    const markup = renderToStaticMarkup(
      <QueryClientProvider client={new QueryClient()}>
        <ProfileCompositionCard profile={{ ...profile, membershipMode: "composed" }} />
      </QueryClientProvider>,
    );
    expect(markup).toContain(">Manual tools</p>");
    expect(markup).toContain("Save Tool Membership");
  });
});
