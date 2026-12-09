export interface ToolGroupTool {
  serverId: string;
  toolName: string;
  serverName: string;
  exposedName: string;
}

export interface ToolGroup {
  id: string;
  name: string;
  tools: ToolGroupTool[];
  createdAt: string;
  updatedAt: string;
}

export interface ToolGroupToolInput {
  serverId: string;
  toolName: string;
}

export interface ToolGroupInput {
  name: string;
  tools: ToolGroupToolInput[];
}
