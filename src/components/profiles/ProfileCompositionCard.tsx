import { useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Boxes } from "lucide-react";
import type { MembershipMode, ProfileDetail, Server, ToolDetail } from "@moor/types";
import { api } from "@/lib/api/client";
import { routes } from "@/lib/api-routes";
import { serverKeys } from "@/lib/query-keys";
import { useToolGroups } from "@/hooks/useToolGroups";
import { useProfileGovernance, type ToolSelection } from "@/hooks/useProfileGovernance";
import { useTranslation } from "@/contexts/LocaleContext";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

function keyOf(tool: ToolSelection) {
  return `${tool.serverId}\u0000${tool.toolName}`;
}

function ManualServerTools({
  server,
  selected,
  onToggle,
}: {
  server: Server;
  selected: Set<string>;
  onToggle: (tool: ToolSelection) => void;
}) {
  const { data: tools = [] } = useQuery<ToolDetail[]>({
    queryKey: serverKeys.tools(server.id),
    queryFn: () => api<ToolDetail[]>(routes.servers.tools(server.id)),
  });
  return (
    <details className="rounded-lg border border-[var(--fg-08)] px-3 py-2">
      <summary className="cursor-pointer text-sm text-cursor-dark">{server.name}</summary>
      <div className="mt-2 space-y-2">
        {tools.map((tool) => {
          const item = { serverId: server.id, toolName: tool.toolName };
          return (
            <label key={keyOf(item)} className="flex items-center gap-2 text-xs text-cursor-dark">
              <Checkbox
                checked={selected.has(keyOf(item))}
                onCheckedChange={() => onToggle(item)}
                aria-label={`${server.name} ${tool.toolName}`}
              />
              {tool.toolName}
            </label>
          );
        })}
      </div>
    </details>
  );
}

export function ProfileCompositionCard({ profile }: { profile: ProfileDetail }) {
  const { t } = useTranslation();
  const { groups } = useToolGroups();
  const { setComposition, busy } = useProfileGovernance(profile.id);
  const [mode, setMode] = useState<MembershipMode>(profile.membershipMode ?? "legacy");
  const [groupIds, setGroupIds] = useState<string[]>(profile.toolGroupIds ?? []);
  const [manualTools, setManualTools] = useState<ToolSelection[]>(profile.manualTools ?? []);
  const [error, setError] = useState(false);
  const { data: servers = [] } = useQuery<Server[]>({
    queryKey: serverKeys.list(),
    queryFn: () => api<Server[]>(routes.servers.list()),
  });

  useEffect(() => {
    setMode(profile.membershipMode ?? "legacy");
    setGroupIds(profile.toolGroupIds ?? []);
    setManualTools(profile.manualTools ?? []);
  }, [profile]);

  const selected = new Set(manualTools.map(keyOf));
  const toggleManual = (tool: ToolSelection) => {
    const key = keyOf(tool);
    setManualTools((previous) =>
      previous.some((item) => keyOf(item) === key)
        ? previous.filter((item) => keyOf(item) !== key)
        : [...previous, tool],
    );
  };
  const save = async () => {
    setError(false);
    const saved = await setComposition(mode, groupIds, manualTools);
    if (!saved) setError(true);
  };

  return (
    <Card>
      <CardHeader className="pb-3">
        <CardTitle className="text-base flex items-center gap-2">
          <Boxes className="h-4 w-4 text-[var(--fg-40)]" />
          {t("Tool Membership")}
        </CardTitle>
      </CardHeader>
      <CardContent className="space-y-4">
        <Select value={mode} onValueChange={(value) => setMode(value as MembershipMode)}>
          <SelectTrigger aria-label={t("Tool Membership")}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="legacy">{t("All enabled server tools")}</SelectItem>
            <SelectItem value="composed">{t("Manual tools and Tool Groups")}</SelectItem>
          </SelectContent>
        </Select>
        {mode === "composed" && (
          <>
            <div className="space-y-2">
              <p className="text-xs font-medium text-[var(--fg-50)]">{t("Tool Groups")}</p>
              {groups.map((group) => (
                <label key={group.id} className="flex items-center gap-2 text-sm text-cursor-dark">
                  <Checkbox
                    checked={groupIds.includes(group.id)}
                    onCheckedChange={() =>
                      setGroupIds((previous) =>
                        previous.includes(group.id)
                          ? previous.filter((id) => id !== group.id)
                          : [...previous, group.id],
                      )
                    }
                    aria-label={group.name}
                  />
                  {group.name}
                </label>
              ))}
            </div>
            <div className="space-y-2">
              <p className="text-xs font-medium text-[var(--fg-50)]">{t("Manual tools")}</p>
              {servers.map((server) => (
                <ManualServerTools
                  key={server.id}
                  server={server}
                  selected={selected}
                  onToggle={toggleManual}
                />
              ))}
            </div>
          </>
        )}
        {error && <p className="text-xs text-error-warm">{t("Failed to save Tool Membership")}</p>}
        <Button size="sm" onClick={() => void save()} disabled={busy}>
          {t("Save Tool Membership")}
        </Button>
      </CardContent>
    </Card>
  );
}
