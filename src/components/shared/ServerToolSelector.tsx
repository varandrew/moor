import { useQuery } from "@tanstack/react-query";
import type { Server, ToolDetail } from "@moor/types";
import { api } from "@/lib/api/client";
import { routes } from "@/lib/api-routes";
import { serverKeys } from "@/lib/query-keys";
import { useTranslation } from "@/contexts/LocaleContext";
import { Checkbox } from "@/components/ui/checkbox";

export interface ServerToolSelection {
  serverId: string;
  toolName: string;
}

export function serverToolKey(tool: ServerToolSelection) {
  return JSON.stringify([tool.serverId, tool.toolName]);
}

export function ServerToolSelector({
  server,
  selected,
  onToggle,
  display = "toolName",
}: {
  server: Server;
  selected: Set<string>;
  onToggle: (tool: ServerToolSelection) => void;
  display?: "toolName" | "exposedName";
}) {
  const { t } = useTranslation();
  const { data: tools = [], isLoading } = useQuery<ToolDetail[]>({
    queryKey: serverKeys.tools(server.id),
    queryFn: () => api<ToolDetail[]>(routes.servers.tools(server.id)),
  });

  return (
    <details className="rounded-xl border border-[var(--fg-08)] bg-surface-200 px-4 py-3">
      <summary className="cursor-pointer font-headline text-sm font-medium text-cursor-dark">
        {server.name}
      </summary>
      <div className="mt-3 space-y-2">
        {isLoading && <p className="text-xs text-[var(--fg-45)]">{t("Loading...")}</p>}
        {!isLoading && tools.length === 0 && (
          <p className="text-xs text-[var(--fg-45)]">{t("No discovered tools")}</p>
        )}
        {tools.map((tool) => {
          const input = { serverId: server.id, toolName: tool.toolName };
          const key = serverToolKey(input);
          const label = display === "exposedName" ? tool.exposedName : tool.toolName;
          return (
            <label key={key} className="flex items-center gap-2 text-sm text-cursor-dark">
              <Checkbox
                checked={selected.has(key)}
                onCheckedChange={() => onToggle(input)}
                aria-label={`${server.name} ${label}`}
              />
              <span>{label}</span>
            </label>
          );
        })}
      </div>
    </details>
  );
}
