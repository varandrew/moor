---
"moor": patch
---

修复部分远程 MCP 服务器（如 Tavily）的 SSE 事件边界解析：支持 CRLF、LF、CR 混合换行，避免 `tools/list` 返回完整数据却被误判为流提前关闭。
