import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api, apiDelete, apiPost, apiPut } from "@/lib/api/client";
import { routes } from "@/lib/api-routes";
import { toolGroupKeys } from "@/lib/query-keys";
import { getErrorMessage } from "@/lib/utils";
import type { ToolGroup, ToolGroupInput } from "@moor/types";

export function useToolGroups() {
  const queryClient = useQueryClient();
  const {
    data: groups = [],
    isLoading: loading,
    error,
  } = useQuery<ToolGroup[]>({
    queryKey: toolGroupKeys.list(),
    queryFn: ({ signal }) => api<ToolGroup[]>(routes.toolGroups.list(), { signal }),
  });

  const refresh = () => queryClient.invalidateQueries({ queryKey: toolGroupKeys.list() });
  const create = useMutation({
    mutationFn: (input: ToolGroupInput) => apiPost<ToolGroup>(routes.toolGroups.create(), input),
    onSuccess: refresh,
  });
  const update = useMutation({
    mutationFn: ({ id, input }: { id: string; input: ToolGroupInput }) =>
      apiPut<ToolGroup>(routes.toolGroups.update(id), input),
    onSuccess: refresh,
  });
  const remove = useMutation({
    mutationFn: (id: string) => apiDelete(routes.toolGroups.delete(id)),
    onSuccess: refresh,
  });

  return {
    groups,
    loading,
    error: error ? getErrorMessage(error) : null,
    createGroup: create.mutateAsync,
    updateGroup: update.mutateAsync,
    deleteGroup: remove.mutateAsync,
    saving: create.isPending || update.isPending,
    deleting: remove.isPending,
  };
}
