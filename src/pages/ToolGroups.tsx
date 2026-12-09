import { useEffect, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Boxes, Pencil, Plus, Trash2 } from "lucide-react";
import type {
  Server,
  ToolDetail,
  ToolGroup,
  ToolGroupInput,
  ToolGroupToolInput,
} from "@moor/types";
import { api } from "@/lib/api/client";
import { routes } from "@/lib/api-routes";
import { serverKeys } from "@/lib/query-keys";
import { useToolGroups } from "@/hooks/useToolGroups";
import { useTranslation } from "@/contexts/LocaleContext";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Checkbox } from "@/components/ui/checkbox";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { PageHeader } from "@/components/shared/PageHeader";
import { PageLoading } from "@/components/shared/PageLoading";
import { ErrorBanner } from "@/components/shared/ErrorBanner";
import { getErrorMessage } from "@/lib/utils";

function toolKey(tool: ToolGroupToolInput) {
  return JSON.stringify([tool.serverId, tool.toolName]);
}

function ServerTools({
  server,
  selected,
  onToggle,
}: {
  server: Server;
  selected: Set<string>;
  onToggle: (tool: ToolGroupToolInput) => void;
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
          const key = toolKey(input);
          return (
            <label key={key} className="flex items-center gap-2 text-sm text-cursor-dark">
              <Checkbox
                checked={selected.has(key)}
                onCheckedChange={() => onToggle(input)}
                aria-label={tool.exposedName}
              />
              <span>{tool.exposedName}</span>
            </label>
          );
        })}
      </div>
    </details>
  );
}

function ToolGroupEditor({
  group,
  servers,
  saving,
  onSave,
  onCancel,
}: {
  group: ToolGroup | null;
  servers: Server[];
  saving: boolean;
  onSave: (input: ToolGroupInput) => Promise<void>;
  onCancel: () => void;
}) {
  const { t } = useTranslation();
  const [name, setName] = useState(group?.name ?? "");
  const [selected, setSelected] = useState<Set<string>>(
    () => new Set((group?.tools ?? []).map((tool) => toolKey(tool))),
  );
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setName(group?.name ?? "");
    setSelected(new Set((group?.tools ?? []).map((tool) => toolKey(tool))));
    setError(null);
  }, [group]);

  const selectedTools = useMemo<ToolGroupToolInput[]>(
    () => Array.from(selected, (key) => JSON.parse(key) as ToolGroupToolInput),
    [selected],
  );
  const toggle = (tool: ToolGroupToolInput) => {
    const key = toolKey(tool);
    setSelected((previous) => {
      const next = new Set(previous);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };
  const save = async () => {
    setError(null);
    try {
      await onSave({ name: name.trim(), tools: selectedTools });
    } catch (cause) {
      setError(getErrorMessage(cause));
    }
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle>{group ? t("Edit Tool Group") : t("Create Tool Group")}</CardTitle>
      </CardHeader>
      <CardContent className="space-y-4">
        {error && <ErrorBanner message={error} />}
        <Input
          value={name}
          onChange={(event) => setName(event.target.value)}
          placeholder={t("Tool Group name")}
          aria-label={t("Tool Group name")}
        />
        <div className="space-y-2">
          {servers.map((server) => (
            <ServerTools key={server.id} server={server} selected={selected} onToggle={toggle} />
          ))}
        </div>
        <div className="flex gap-2">
          <Button onClick={() => void save()} disabled={saving || !name.trim()}>
            {t("Save")}
          </Button>
          <Button variant="outline" onClick={onCancel} disabled={saving}>
            {t("Cancel")}
          </Button>
        </div>
      </CardContent>
    </Card>
  );
}

export function ToolGroups() {
  const { t } = useTranslation();
  const { groups, loading, error, createGroup, updateGroup, deleteGroup, saving } = useToolGroups();
  const [editing, setEditing] = useState<ToolGroup | null>(null);
  const [creating, setCreating] = useState(false);
  const [deleting, setDeleting] = useState<ToolGroup | null>(null);
  const { data: servers = [] } = useQuery<Server[]>({
    queryKey: serverKeys.list(),
    queryFn: () => api<Server[]>(routes.servers.list()),
  });

  const save = async (input: ToolGroupInput) => {
    if (editing) await updateGroup({ id: editing.id, input });
    else await createGroup(input);
    setEditing(null);
    setCreating(false);
  };

  return (
    <div className="space-y-6 animate-fade-in-up">
      <PageHeader
        title={t("Tool Groups")}
        subtitle={t("Reuse named sets of tools across profiles")}
        action={
          <Button
            onClick={() => {
              setEditing(null);
              setCreating(true);
            }}
          >
            <Plus className="h-4 w-4" />
            {t("Create Tool Group")}
          </Button>
        }
      />
      {error && <ErrorBanner message={error} />}
      {loading && <PageLoading />}
      {(creating || editing) && (
        <ToolGroupEditor
          key={editing?.id ?? "new"}
          group={editing}
          servers={servers}
          saving={saving}
          onSave={save}
          onCancel={() => {
            setEditing(null);
            setCreating(false);
          }}
        />
      )}
      {!loading && groups.length === 0 && !creating && (
        <Card>
          <CardContent className="flex items-center gap-3 p-6 text-sm text-[var(--fg-50)]">
            <Boxes className="h-5 w-5" />
            {t("No Tool Groups yet")}
          </CardContent>
        </Card>
      )}
      <div className="grid gap-4 lg:grid-cols-2">
        {groups.map((group) => (
          <Card key={group.id}>
            <CardHeader className="flex flex-row items-center justify-between space-y-0">
              <div>
                <CardTitle>{group.name}</CardTitle>
                <p className="mt-1 text-xs text-[var(--fg-45)]">
                  {t("{count} tools", { count: group.tools.length })}
                </p>
              </div>
              <div className="flex gap-1">
                <Button
                  variant="ghost"
                  size="icon"
                  onClick={() => setEditing(group)}
                  aria-label={t("Edit {name}", { name: group.name })}
                >
                  <Pencil className="h-4 w-4" />
                </Button>
                <Button
                  variant="ghost"
                  size="icon"
                  onClick={() => setDeleting(group)}
                  aria-label={t("Delete {name}", { name: group.name })}
                >
                  <Trash2 className="h-4 w-4" />
                </Button>
              </div>
            </CardHeader>
            <CardContent className="space-y-1 text-sm text-[var(--fg-55)]">
              {group.tools.map((tool) => (
                <div key={toolKey(tool)}>
                  {tool.serverName} / {tool.exposedName}
                </div>
              ))}
            </CardContent>
          </Card>
        ))}
      </div>
      <AlertDialog open={deleting !== null} onOpenChange={(open) => !open && setDeleting(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("Delete Tool Group?")}</AlertDialogTitle>
            <AlertDialogDescription>
              {t("This removes only the group. Servers and tools are not affected.")}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("Cancel")}</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                if (deleting) void deleteGroup(deleting.id);
                setDeleting(null);
              }}
            >
              {t("Delete")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
