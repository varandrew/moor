# MCP 管理类工具竞品调研（2026-10）

> 状态：内部决策稿 · 基线：Moor v0.9.0（2026-10-23） · 调研日：2026-10-24
> 目的：找出竞品有、Moor 没有的能力，按可执行优先级排出 v0.10 / v0.11 两个版本。
> 读者：维护者本人。本文直接写弱点，不做对外叙事打磨。

---

## 0. 一页结论

**1. 「过滤工具」正在商品化，但网关没有因此失去价值。**
Claude API 的原生 tool search 已能在数百个工具里按需加载，官方文档写死了退化阈值：「超过 30–50 个可用工具后选型准确率下降」。但它每次请求仍然要把全部工具定义放进 `tools` 数组，负载不减；而且这是 Anthropic API 的特性，**MCP 规范里没有 tool search / defer_loading**，非 Claude 客户端仍需网关侧过滤。结论：我们 v0.9 做的策展不会白做，但它从「差异化」降级为「入场券」，不能再当作对外卖点。

**2. 真正的缺口是四件事：凭据、身份、供应链证据、观测出口。**
19 个开源样本里，工具级策展只有 8 家做、审计只有 4 家做，而 OAuth 有 10 家、可观测 7 家、多用户/SSO 6 家。业内反复被引用的原话是「MCP 相对 skills/CLI 真正值钱的能力，是把 auth 流程隔离在 agent 上下文之外」。Moor 目前零 OAuth、零 keychain、`/mcp` 零身份——这是本次调研里最硬的短板。

**3. v0.10 有一个空位，不用动用抢位规则。**
原计划里的「错误码透传与诊断分级」已在 v0.9 随 #84 交付（`-32001/-32002/-32003` + 下游 code/data 透传）。空出的名额给 **OAuth 上游授权**。真正欠着未交付的 P0 是「首启连通自检」，顺延到 v0.11。

**4. 桌面这一类没有被验证的强者，但同构对手正在向控制面深入。**
MCPHub Desktop 149★、2024-12 后停更；ToolPort 是同构度最高的对手（Rust + Tauri、keychain、4 个元工具、四种 headless 模式），已交付工具定义变更隔离、描述/结果注入检测，并开始提供团队配置与策略共享。Moor 的供应链安全不是无人占位，而是需要追赶最接近的对手。

**5. X 证据受访问限制，不能据此判断声量。**
x.com 搜索需登录，nitter/xcancel/lightbrd 不可用，500 条 MCP 相关 HN 评论里 x.com 链接数为 0。本报告**没有一条直接来自 X 的引用**，因此不评估 X 声量——这是覆盖限制，不是「X 上没有讨论」。

---

## 1. 方法与边界

### 1.1 范围

按约定，主矩阵覆盖四类可直接类比的工具，企业网关与客户端内置管理只作「生态压力」旁注：

| 类别                  | 是否入主矩阵 | 理由                         |
| --------------------- | ------------ | ---------------------------- |
| ① 单端点聚合网关      | 是           | 与 Moor 同一问题域           |
| ② 桌面 GUI 管理器     | 是           | 与 Moor 同一形态             |
| ③ 注册表 / 安装器 CLI | 是           | 安装与版本管理是用户预期来源 |
| ④ 开发者调试器        | 是           | 执行面与可验证性             |
| ⑤ 企业 / 托管网关     | 否（旁注）   | 多租户与 SSO 不在单机定位内  |
| ⑥ 客户端内置管理      | 否（旁注）   | 竞争压力来自能力，不来自产品 |

### 1.2 入选标准

**≥200 star，或近 3 个月有发布且有社区讨论。** 主矩阵按「与 Moor 用户的重合度」排序，不按 star 排序——star 反映关注度，不反映谁在抢我们的用户。

### 1.3 证据分级

| 级别  | 含义                               | 用法                     |
| ----- | ---------------------------------- | ------------------------ |
| **A** | 读过源码或官方规范文档，行为可核验 | 可作为结论               |
| **B** | 官方 README / 发布说明 / 文档站    | 可作为结论               |
| **C** | 落地页、二手转述、单一 HN 帖子     | 只作信号，不单独支撑结论 |

### 1.4 已知限制

- **X 不可达**（登录墙 + 镜像站下线）；Reddit 403；PulseMCP 被 Cloudflare 拦。替代来源：HN 原话、厂商官方文档、GitHub 源码。
- star 数与发布日期为 2026-10-24 单点快照；优先使用 GitHub API，受限时用仓库页与 atom feed 交叉核对。
- **没有安装任何竞品**（按约定）。行为判断来自源码静态阅读与文档；README 中的性能数字不等于复测结果。
- 频次统计基于 19 个开源样本，是启发式排序，不是严谨抽样。

---

## 2. 市场结构：2026 年发生了什么

### 2.1 部分托管中间层在收缩

- **Smithery** 被 Arcade.dev 收购，2026-10-31 关停 proxy、managed identity、CLI/API，只留公共 registry。
- **Klavis** 从 MCP 集成平台转向 agent 训练数据。
- **Docker MCP Gateway 是反例而非收缩证据**：仓库公开，且作为 `docker-mcp` CLI 插件内置在 Docker Desktop 4.59+；本地 catalog、容器与 secrets 仍在持续交付。

含义：把「托管网关」当作长期依赖的用户正在被教育，**本地 + 可导出 + 不锁定**的价值相对上升。这与 Moor 的单机定位是顺风，不是逆风。

### 2.2 客户端原生 tool search 把「降噪」变成默认能力

[Claude 官方 Tool Search 文档](https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool)（A 级）：

> "The tool search tool lets Claude work with hundreds or thousands of tools by discovering and loading them on demand."
> "Claude's ability to pick the right tool **degrades once you exceed 30–50 available tools**."
> "You still send every tool's full definition in the `tools` array on every request."

三条合起来的意思是：**选型问题被客户端接走了，负载问题没有**。Moor 的置顶 + 元工具在 Claude Code 这类客户端里会和客户端自己的搜索重叠；但对 Codex、Cursor 之外的客户端，以及「请求体积」这个维度，网关侧收敛仍然有效。

### 2.3 价值向两端集中

- **发现层**：官方 MCP Registry 仍 preview，约 9.6k servers（C 级，厂商博客二手）；Glama / mcp.so / PulseMCP 在做目录与排名。
- **控制面**：认证、审计、策略、合规——Glama、Obot、Cloudflare、Composio、TrueFoundry 的第一卖点全是这一层。

Moor 现在站在中间：有控制面的骨架（Profile、策略、审计），缺控制面的肌肉（凭据、身份、出口）。

---

## 3. 竞品矩阵（按与 Moor 的重合度排序）

| #   | 工具                                                               | 类别       | ★      | 最近发布             | 一句话                                                                             |
| --- | ------------------------------------------------------------------ | ---------- | ------ | -------------------- | ---------------------------------------------------------------------------------- |
| 1   | [ToolPort](https://github.com/btsouth/toolport)                    | 桌面网关   | 236    | v2.3.0 · 2026-10-21  | Rust + Tauri 本地网关，keychain + 4 元工具 + 变更隔离/注入检测                     |
| 2   | [1MCP](https://github.com/1mcp-app/agent)                          | 网关       | 524    | v0.39.3 · 2026-10-15 | 单 endpoint + 惰性加载（`tool_list`/`tool_schema`/`tool_invoke`）+ 服务器级 preset |
| 3   | [ravitemer/mcp-hub](https://github.com/ravitemer/mcp-hub)          | 网关       | 523    | v4.2.1 · 2025-08-22  | `server__tool` 命名空间 + prompts/resources 代理 + 出站 OAuth                      |
| 4   | [MCPHub](https://github.com/samanhappy/mcphub)                     | 网关       | 2,578  | v1.1.9 · 2026-10-23  | 自托管控制面：语义路由、per-user 凭据、OAuth 双模                                  |
| 5   | [Docker MCP Gateway](https://github.com/docker/mcp-gateway)        | 网关       | 1,613  | v0.44.2 · 2026-10-21 | catalog + 容器隔离 + Docker secrets + 工具级筛选                                   |
| 6   | [MCPJungle](https://github.com/mcpjungle/MCPJungle)                | 网关       | 1,309  | 0.4.6 · 2026-08-02   | 团队网关，enterprise 模式 token 级默认拒绝 + Tool Groups                           |
| 7   | [MetaMCP](https://github.com/metatool-ai/metamcp)                  | 网关       | 2,722  | v2.4.22 · 2025-12-19 | namespace/endpoint 多租户 + 工具开关 + OAuth/SSO                                   |
| 8   | [Obot](https://github.com/obot-platform/obot)                      | 治理       | 1,120  | v0.27.0 · 2026-10-20 | vMCP profile + catalog 快照 pin + tool search                                      |
| 9   | [Supergateway](https://github.com/supercorp-ai/supergateway)       | 转换       | 2,927  | v4.2.0 · 2026-10-15  | stdio↔SSE/HTTP + `--tools` 白名单 + 多 server 合并                                 |
| 10  | [TBXark/mcp-proxy](https://github.com/TBXark/mcp-proxy)            | 网关       | 741    | v1.1.0 · 2026-09-15  | 下游 OAuth 令牌代持与刷新                                                          |
| 11  | [mcpm.sh](https://github.com/pathintegral-institute/mcpm.sh)       | 安装器     | 1,014  | v2.15.0 · 2026-05-22 | 全局装一次 + profile 分组 + 注入多客户端                                           |
| 12  | [Smithery CLI](https://github.com/arcadeai-labs/smithery-cli)      | 注册表 CLI | 849    | v1.2.0 · 2026-05-31  | registry 搜索 + 按意图找工具 + `--json`                                            |
| 13  | [MCP Inspector](https://github.com/modelcontextprotocol/inspector) | 调试器     | 11,135 | 2.12.0 · 2026-10-21  | 官方 Web/CLI/TUI/mcpdo 调试器，密钥默认进 keychain                                 |
| 14  | [MCPJam](https://github.com/MCPJam/inspector)                      | 调试/评测  | 2,280  | v3.16.2 · 2026-10-20 | Playground + JSON-RPC trace + 跨 client eval                                       |
| 15  | [mcp-use](https://github.com/mcp-use/mcp-use)                      | 框架       | 10,805 | 2.11.2 · 2026-10-21  | 自带 Inspector + `--tunnel` 公网实测                                               |
| 16  | [ContextForge](https://github.com/IBM/mcp-context-forge)           | 联邦网关   | 4,686  | v1.1.0 · 2026-10-20  | 虚拟服务器 + RBAC + OTel + A2A/REST 联邦                                           |
| 17  | [agentgateway](https://github.com/agentgateway/agentgateway)       | 代理       | 5,531  | v1.6.0 · 2026-10-02  | MCP federation + CEL 策略 + LLM 预算                                               |

**未入主矩阵但值得记录**：MCPHub Desktop（149★，2024-12 停更）；mcp-get（501★，已 archive）；MCP-SuperAssistant（2,616★，实为 Chrome 扩展）；[MikkoParkkola/mcp-gateway](https://github.com/MikkoParkkola/mcp-gateway)（低星但高度同构：单 Rust binary、元工具、按需发现、rug-pull 隔离；v4 起为 PolyForm Noncommercial，列入观察但不计入 19 个开源样本）。

### 3.1 生态压力旁注（不入排期，但影响叙事）

- **企业侧**：ContextForge / Obot / agentgateway 把 RBAC、SSO、OTel 做成标配；Cloudflare 用 portal + Code Mode（把工具收敛成 search + execute 两个）。它们证明了「控制面」值钱，但也说明这块的入场费是基础设施。
- **客户端侧**：Claude 原生 tool search、Cursor 的 defer、OpenAI 同类能力。它们的每一次更新都在压缩「只做过滤」的产品空间。
- **同构对手侧**：ToolPort Teams 已支持共享 server 配置与策略、凭据留在本机；它验证的是控制面需求，不改变 Moor 当前不进入团队协作的边界。

### 3.2 桌面这一类的真相

- MCPHub Desktop 已停更，当前也未发现达到主矩阵门槛的新原生桌面管理器；这说明**桌面形态尚未形成充分竞争**，不等于已经验证或否定其留存。
- ToolPort 是最接近的对手，但它自己的 README 承认：「Claude Code、Codex、Cursor 已经会 defer 工具，所以 Auto 模式对它们给全量列表」；其 benchmark 宣称对 Claude Code 自带搜索**差 33–43%**、约 800–1,200 个工具才转正，未做独立复测，只作厂商口径。
- 因此我们的差异化不能只是「比它更会省 token」，也不能笼统声称「它没有控制面」。更准确的组合是：**本地声明式风险策略 + 可信审计 + 凭据治理 + 跨客户端只读配置管理**；其中 ToolPort 已在变更隔离与注入检测上领先。

---

## 4. Parity：我们 vs 竞品

图例：✓ 具备 · ◐ 部分 · ✗ 缺失。竞品列取样本内最强者的能力，不代表普遍水平。

| 能力                       | Moor v0.9                      | 竞品最强                | 差距性质     |
| -------------------------- | ------------------------------ | ----------------------- | ------------ |
| 单端点聚合 + 命名空间      | ✓                              | ✓ 12/19                 | 持平         |
| 分组 / 虚拟服务器          | ✓ 单 Active Profile            | ✓ 多 endpoint           | 有意收窄     |
| 工具级策展（置顶 + 按需）  | ✓                              | ◐ 8/19                  | 领先         |
| 风险分级 + 阻断            | ✓ 声明式、零阻塞               | ✓ ToolPort Ask/Strict   | 路线差异     |
| 审计 / 调用历史            | ✓ 含拒绝、来源                 | ✓ 4/19                  | 深度优势     |
| 密钥引用 / 钥匙串          | ◐ 仅 header `{env:}`，明文入库 | ✓ 5/19                  | **落后**     |
| OAuth 上游授权             | ✗                              | ✓ 10/19                 | **落后**     |
| 调用者身份                 | ✗                              | ✓ 6/19                  | **落后**     |
| Prompts / Resources 代理   | ✗                              | ✓ 10/19                 | 已否决       |
| 可观测导出（OTel / SIEM）  | ✗                              | ✓ 7/19                  | **落后**     |
| 注册表 / 一键安装 / 版本锁 | ✗                              | ✓ 6/19                  | **落后**     |
| 配置导入 / 片段生成        | ✓ 11 客户端，只读              | ✓ 4/19                  | 领先         |
| 配置漂移检测               | ✗                              | ✗（样本内未见成熟实现） | **空白**     |
| Playground / 调用工具      | ✗                              | ✓ 4/19                  | 已规划       |
| Headless / CLI             | ✗                              | ✓ 4/19                  | 落后         |
| 沙箱隔离                   | ✗                              | ✓ 3/19                  | 落后（依赖） |
| 多用户 / SSO / RBAC        | ✗                              | ✓ 6/19                  | 已否决       |
| 自动更新                   | ✗                              | —（未统计）             | 已规划       |

读法：**不是全面落后，是凭据、身份、供应链证据与出口四类缺口**；配置漂移仍是样本内空白。风险阻断不是 Moor 独有，差异在声明式零阻塞与本地审计的组合。

---

## 5. 缺失功能清单（L1 完全缺失 / L2 有能力未暴露）

> 只收录**未规划**的缺口。已规划项见第 6 节，已否决项见第 7 节。

### G1 · OAuth 上游授权与令牌刷新

- **功能内容**：对需要 OAuth 的远程 MCP server 完成授权码 + PKCE，令牌存系统钥匙串，过期自动刷新，删除 server 时撤销；一次授权供所有已连接 agent 复用，agent 永远看不到 token。
- **解决什么问题**：现状只能手填 Bearer header，token 过期后 agent 静默失败；用户还可能被迫在每个客户端重复授权。10/19 样本将上游 OAuth 做成标准能力，说明这不是个别产品需求。
- **出现在**：10/19 开源样本（MetaMCP、Docker、MCPHub、Obot、ContextForge、agentgateway、TBXark、ravitemer、Inspector、MCPJam）；商业侧 Glama/Obot/Composio/TrueFoundry 的第一卖点。**证据 A**：`ravitemer/mcp-hub` 的 `src/utils/oauth-provider.js` 实现了 SDK 的 OAuthClientProvider、loopback 回调、PKCE verifier 持久化。
- **我们的现状**：零。`{env:}` 只解析 header 值，且解析失败会静默丢 header；headers 明文入库。

### G2 · 调用者身份（per-agent token）

- **功能内容**：给 `/mcp` 增加可选 token，按 agent 命名、记录 last_used；审计写入 token 归属；**不做**不同 token 看到不同工具集。
- **解决什么问题**：现在 `/mcp` 只校验 Host，本机任何进程都能调工具；审计里的 agent 名是调用方自报，不可信。没有可信身份，就无法把一次调用稳定归属到具体 agent。
- **出现在**：[MCPJungle](https://github.com/mcpjungle/MCPJungle) enterprise 模式默认拒绝并签发 client token、[MetaMCP](https://github.com/metatool-ai/metamcp) API key、[Obot](https://github.com/obot-platform/obot) vMCP per-user 授权；[1MCP](https://github.com/1mcp-app/agent) 的 session owner 也提供相邻的归属机制（均为**证据 B**）。
- **我们的现状**：无。`agent_info` 取自请求方自报的 `User-Agent`（`src-tauri/src/sidecar/mcp/transport/streamable_http_server.rs`），`/mcp` 仅做 Host 校验。

### G3 · 工具定义变更检测（防 rug pull）

- **功能内容**：发现工具时对 schema 做规范化哈希；下次发现若变化，记录 diff 并告警（UI 标记 + SSE + 可选系统通知）；保留历史版本供对比。
- **解决什么问题**：部署前的扫描覆盖不了部署后的变化。上游若改写工具描述或参数，agent 仍会照旧信任；变更历史与告警让这类 rug pull 可发现、可追责。
- **出现在**：[ToolPort](https://github.com/btsouth/toolport) 明确提供工具定义 pin、变更标记，Strict 模式还会隔离变更工具（**证据 B**，官方 README）；Glama 落地页也宣称「Alerts when a server changes its tool definitions」，但文档不可达，**证据 C，已宣称未证实**。
- **我们的现状**：无。`replace_tools_for_server` 发现时整表覆盖，没有 hash、diff 或历史版本（`src-tauri/src/sidecar/db/tool_discovery_repo.rs`）。这是**追赶同构对手**，不是市场空白。

### G4 · 配置漂移检测（只读）

- **功能内容**：读取已支持的 11 个客户端配置，与 Moor 目录做只读 diff：缺失 / 多余 / 字段不一致，给出可直接粘贴的修复片段；不做写回。
- **解决什么问题**：「每个客户端存配置的方式都不同，没有版本锁，也没法知道服务器是否健康」。我们的 Scan 只做一次性导入，导完之后漂移就看不见了。
- **出现在**：本样本内未见成熟实现（mcpm 只注入不检测，ToolPort 不检测）。这是**样本内空白区**，不是追赶项，不外推为整个市场无人实现。
- **我们的现状**：Scan / preview / execute 都有，缺「持续比对」这一层。

### G5 · 观测导出（JSONL / OTLP）

- **功能内容**：审计按 JSONL 导出（供 SIEM 摄取）；可选 OTLP/HTTP 推送（日志或 span），不要求用户先装 collector。
- **解决什么问题**：「我答不上来它们昨晚到底干了什么、花了我多少钱」。7/19 样本有可观测能力，但都是服务端重方案。
- **出现在**：ContextForge / agentgateway / MCPJungle（OTel）、Glama（审计 JSON 导出，证据 C）、Docker（tracing）。
- **我们的现状**：审计数据齐全（脱敏深度 8、`via`、`refusal`、duration），但只能在本机 UI 看，出不去。

### G6 · 注册表浏览 + 一键安装 + 版本锁

- **功能内容**：消费官方 MCP Registry 的 `server.json` 或目录元数据，预览将要写入的配置；版本 pin + 显式升级。
- **解决什么问题**：「我不想手写 JSON，也不想为 5 个 client 各写一遍」。这是 mcpm / Smithery / Docker 的核心卖点。
- **出现在**：6/19。
- **我们的现状**：无，且**撞依赖红线**——一键安装通常要 npm / uvx / docker。可做的最小集是「只读目录 + 生成片段」，不执行安装。

### G7 · Headless / CLI

- **功能内容**：无 GUI 的 `moor mcp list/call`，以及 headless 网关模式。
- **解决什么问题**：WSL2、容器、CI 里用不了桌面应用；ToolPort 用同一套 Rust 网关覆盖 stdio / Streamable HTTP / OpenAPI / Docker 四种模式。
- **出现在**：ToolPort（证据 A：`docs/headless.md`）、[1MCP](https://github.com/1mcp-app/agent) CLI mode（`instructions` / `inspect` / `run`）、mcpm `inspect`、Smithery `--json`。
- **我们的现状**：桌面独占。WSL2 问题（#60/#73）是我们 issue 里反复出现的一类。

### G8 · 沙箱 / 容器隔离

- **功能内容**：把 stdio server 放进容器或 OS 沙箱运行，限制文件系统与网络。
- **解决什么问题**：本机直接跑不可信代码，一个恶意 server 等于本机沦陷（Docker 官方原话）。
- **出现在**：Docker（容器）、Obot、agentgateway。**证据 A**（`clientpool.go` 的 `docker run --rm -i --network none --security-opt no-new-privileges`）。
- **我们的现状**：同用户进程。**撞依赖红线**。

### G9 · 隧道 / 公网可达

- **功能内容**：临时公网 URL，让 ChatGPT / Claude 网页版访问本地网关。
- **解决什么问题**：网页版 AI 访问不到 localhost；现在的 LAN 开关只解决局域网。
- **出现在**：mcp-use `--tunnel`（证据 B）。
- **我们的现状**：只有 `allowLanMcpAccess`。**撞依赖红线**（需要 cloudflared / ngrok）。

### G10 · 语义检索

- **功能内容**：用 embedding 或 rerank 替代关键词 AND 匹配。
- **解决什么问题**：工具名与描述不含用户词汇时搜不到（例：用户搜「发邮件」，工具叫 `send_message`）。
- **出现在**：MCPHub 的 Smart Routing、Smithery 的 `tool find`。
- **我们的现状**：关键词 AND + server 过滤。原决策认为第一版关键词够用，待验证。

### G11 · 工具结果注入防火墙

- **功能内容**：检测工具返回内容里夹带的指令，拦截或告警。
- **解决什么问题**：工具结果可以携带恶意指令，诱导 agent 执行下一步操作。
- **出现在**：[ToolPort](https://github.com/btsouth/toolport) 检测工具描述与结果中的隐藏指令，Strict 模式阻断检测到的注入（**证据 B**）；Composio Firewall 也提供相邻商业能力（**证据 C**）。
- **我们的现状**：无。风险策略只管「调用前」，不管「结果里」；该能力在开源与商业产品中均已有实现。

### G12 · 限流与成本可见性

- **功能内容**：per-tool 速率限制、token 用量与成本统计。
- **解决什么问题**：失控循环与成本不透明。
- **出现在**：MetaMCP（per-endpoint/per-user 双层限流）、Cloudflare/Glama（成本）。
- **我们的现状**：无。单用户场景价值有限。

### 低频缺口（不单列，记录备查）

| 缺口                                | 出现于               | 备注                                   |
| ----------------------------------- | -------------------- | -------------------------------------- |
| sampling / roots / elicitation 透传 | Supergateway、MCPJam | 样本内仅 2 家，需求未验证              |
| 模板服务器（按上下文实例化）        | 1MCP                 | 桌面单用户可用「Profile 绑定 cwd」替代 |
| 跨 client eval / 回归门禁           | MCPJam               | 面向 MCP 开发者，不是我们的主用户      |
| mock server / 延迟基准              | 无                   | 空白，但需求不明                       |

---

## 6. 已规划项（不计入缺口，避免重复发现）

| 能力                                                | 出处                     | 状态                                            |
| --------------------------------------------------- | ------------------------ | ----------------------------------------------- |
| 密钥引用化（`{keychain:}`、`{env:}` 扩到 url/args） | product-directions P1 #7 | 未交付                                          |
| 工具 Playground（schema 表单 + 原始 JSON）          | P1 #8                    | 未交付                                          |
| Profile 快速切换（托盘 + 快捷键）                   | P1 #9                    | 未交付                                          |
| Moorfile 导出 / 导入                                | P1 #10                   | 未交付                                          |
| 崩溃自愈 + in-flight 快速失败                       | P1 #5                    | 未交付                                          |
| 首启连通自检（Connect Check）                       | **P0 #4，v0.9 未交付**   | 欠账；已有 per-server 健康探活可复用            |
| 自动更新 + 签名                                     | P2 #14                   | 未交付                                          |
| 同 server 并发改造                                  | P2 #11                   | 未交付                                          |
| 前端错误面 / 交互修补                               | P2 #12/#13               | 未交付                                          |
| 日志分页 / 导出 / 时间筛选                          | P2 #16                   | 时间筛选 UI 已有；分页与导出未暴露              |
| 错误码透传与诊断分级                                | P1 #6                    | **v0.9 已交付**（#84 + `-32001/-32002/-32003`） |

最后一行是本次调研的意外收获：它腾出了 v0.10 的一个名额。

---

## 7. 已否决项（记录原决策、证据、重启条件）

竞品有、但我们明确不做。**不进排期**，但保留证据与重启条件，避免下次重新调研。

| 方向                     | 原决策                                        | 竞品证据                                                    | 重启条件                                                        |
| ------------------------ | --------------------------------------------- | ----------------------------------------------------------- | --------------------------------------------------------------- |
| Prompts / Resources 聚合 | D10：编码 Agent 场景使用率低                  | 10/19 有，ravitemer 用 `CAPABILITY_TYPES` 表统一代理        | 出现 ≥3 个用户明确要求，或主流客户端把 prompts 作为一等入口     |
| 多用户 / SSO / RBAC      | D4：单机本地，共享靠可导出 Profile 包         | 6/19 有；MCPJungle enterprise 默认拒绝                      | Moor 转向团队/托管，且愿意承担鉴权与多租户成本                  |
| 配置写回客户端           | AD-10：只产片段不写回                         | 4/19 有（mcpm 注入、ToolPort 40+ 其他 agents）              | 做到「受管条目 + 自动备份 + 可回滚」三件套之后                  |
| 实时审批弹窗             | D2：声明式零阻塞，不做交互审批                | ToolPort Ask、Preloop / Composio / Permit                   | 客户端支持长超时或被拦截调用可异步恢复                          |
| 多端点 / 按 Agent 路由   | 与「单端点、单 Active Profile」的核心简化冲突 | Glama 每 connection profile 一个 URL；MCPJungle Tool Groups | 用户明确需要同一时刻不同 agent 看不同工具集，且愿意承担配置成本 |
| 语义检索（第一版）       | 关键词够用，向量需 embedding 依赖             | MCPHub Smart Routing                                        | 关键词搜索的「搜不到」反馈 ≥10 次                               |

> 注：G2（per-agent token）**不在此列**。它是身份与审计归属，不改变暴露内容，也不引入路由。

---

## 8. 体验债（L3，不占功能排期）

这些不是「竞品有我们没有」，而是「我们有但不够好」。单独列出，避免和功能缺口抢名额。

| #   | 问题                                           | 证据                                                     | 备注                              |
| --- | ---------------------------------------------- | -------------------------------------------------------- | --------------------------------- |
| 1   | 首启连不上只能靠猜（Connect Check 欠账）       | issue #40、#49、#73；已有 per-server 健康探活            | 建议 v0.11 首位补，复用现有检查   |
| 2   | 同 server 调用完全串行，慢工具头阻塞           | P2 #11                                                   | 已有计划                          |
| 3   | 崩溃置 Error 不自愈，in-flight 干等 30s        | P1 #5                                                    | 已有计划                          |
| 4   | 端口 fallback 后用户要手动改客户端配置         | issue #59                                                | 可做「端口固定 + 提示一键改片段」 |
| 5   | macOS 下误判 npx 不在 PATH                     | issue #49                                                | 环境探测                          |
| 6   | 前端部分页面不渲染 error / 无限 spinner        | P2 #12                                                   | 已有计划                          |
| 7   | Profile 删除无确认、无重命名                   | P2 #13                                                   | 已有计划                          |
| 8   | Global MCP Endpoint 的 Active badge 无条件显示 | `src/pages/Dashboard.tsx`；Active Profile 卡已是真实数据 | 低                                |
| 9   | 无自动更新，用户停在旧版本                     | P2 #14                                                   | 已有计划                          |

---

## 9. 优先级排序

### 9.1 评分规则

按约定权重：**用户价值 40% + 差异化 30% + 契合度 20% + 成本 10%（反向）**。每项 1–5 分，成本 5 分代表最便宜。

- **用户价值**：对 U2（工具囤积者）> U3（谨慎型）> U4（开发者）的覆盖，叠加痛点频次。
- **差异化**：竞品普遍有、我们无，且能支撑「本地 MCP 控制面」叙事。已被客户端原生能力覆盖的项降分。
- **契合度**：单机桌面、4–6 周主题版本、单人开发、不引入运行时依赖。
- **成本**：S ≤ 3 天 / M 1–1.5 周 / L 3 周以上；成本越高分越低。

### 9.2 评分表

| 缺口                | 价值 | 差异 | 契合 | 成本 | 加权    | 排位 |
| ------------------- | ---- | ---- | ---- | ---- | ------- | ---- |
| G1 OAuth 上游授权   | 5    | 5    | 4    | 3    | **4.6** | 1    |
| G2 调用者身份       | 4    | 4    | 5    | 4    | **4.2** | 2    |
| G3 工具定义变更检测 | 4    | 3    | 4    | 3    | **3.6** | 5    |
| G4 配置漂移检测     | 4    | 4    | 5    | 3    | **4.1** | 3    |
| G5 观测导出         | 3    | 4    | 5    | 4    | **3.8** | 4    |
| G11 结果注入防火墙  | 3    | 4    | 3    | 2    | 3.2     | 6    |
| G6 注册表 / 安装    | 4    | 3    | 2    | 1    | 3.0     | 7    |
| G9 隧道             | 3    | 3    | 3    | 3    | 3.0     | 8    |
| G7 Headless / CLI   | 3    | 3    | 3    | 2    | 2.9     | 9    |
| G10 语义检索        | 3    | 2    | 4    | 3    | 2.9     | 10   |
| G8 沙箱隔离         | 4    | 3    | 1    | 1    | 2.8     | 11   |
| G12 限流 / 成本     | 2    | 2    | 4    | 4    | 2.6     | 12   |

### 9.3 排序理由（关键取舍）

1. **OAuth 第一，不是因为它最便宜，而是因为它是样本中最普遍、我们零基础、且直接决定远程 server 可用性的能力。** 用户装了 Notion / Linear / GitHub 这类远程 server 后，第一个卡点就是授权；卡住之后我们所有策展与审计都无从谈起。
2. **身份第二，因为它最便宜地修掉一个安全叙事漏洞。** 现在 `/mcp` 无 token，审计不可信；加 token 是 S–M 级成本，却让「可解释」从口号变成可验证。边界必须锁死：只做身份，不做路由。
3. **配置漂移第三，因为它是样本内空白，且我们已有全部原料。** 11 个客户端的解析器都在 `clients.rs` / `scanner.rs` 里，只差一个只读 diff 和 UI。
4. **观测导出第四，因为价值真实但受众窄。** 单用户很少接 SIEM；先做 JSONL 导出（S），OTLP 视反馈再上。
5. **工具定义变更检测降至第五，因为 ToolPort 与观察项 MikkoParkkola/mcp-gateway 都已交付，差异化假设不再成立。** 它仍能把「审计」升级成「供应链证据」，且与现有发现流程契合，但这是追赶而非先占位；实现也不只是多算一个哈希，还包括历史、diff、事件与 UI。
6. **注册表、沙箱、隧道被压后，原因是依赖红线**——它们分别要求 npm/uvx、Docker/OS 沙箱、外部隧道服务；按约定「不静默引入」，只能进观察区。**Headless 被压则不同**：它不引入运行时，纯粹是桌面定位与版本容量问题，属可逆的取舍。
7. **语义检索降级，因为客户端原生搜索已经覆盖了大部分「找不到」场景**，而向量检索会带来 embedding 依赖与冷启动成本。

---

## 10. 实现规划

### 10.1 v0.10「凭据」——4 项 + 1 个弹性项

主题：让远程 server 真正可用，并让「敢用」有依据。不引入任何新运行时。

| #   | 项                            | 成本            | 依赖            | 验收                                                             |
| --- | ----------------------------- | --------------- | --------------- | ---------------------------------------------------------------- |
| 1   | OAuth 上游授权                | M–L（1.5–2 周） | 无              | 对一个 OAuth server 完成授权、刷新、撤销全流程；token 只在钥匙串 |
| 2   | Secret 引用化 + 钥匙串        | M（1 周）       | `keyring` crate | DB 内不再出现明文 token/header；旧数据迁移后仍可连接             |
| 3   | 崩溃自愈 + in-flight 快速失败 | M（1 周）       | 无              | 子进程退出后 30s 内自愈；排队调用立即失败而非干等                |
| 4   | 工具 Playground               | M（1–1.5 周）   | 无              | 按 schema 生成表单 + 原始 JSON；结果与审计联动                   |
| 5   | Profile 快速切换（弹性）      | S（2–3 天）     | 无              | 托盘菜单可切换；切换后 SSE 推送 `profile:activated`              |

**OAuth 落地思路**

- 新增 `sidecar/services/oauth.rs`：受保护资源元数据发现（RFC 9728）→ AS 元数据（RFC 8414）→ 动态客户端注册（RFC 7591，失败则回退手填 client_id/secret）→ 授权码 + PKCE S256 → loopback 回调（随机端口）。
- 令牌存储：`keyring`（macOS Keychain / Windows Credential Manager / Linux Secret Service），DB 只存 `token_ref` 与过期时间。
- 注入点：`mcp/transport/http_client.rs` 现有 header 解析处，优先取钥匙串，其次 `{env:}`；401 时刷新一次再重试，失败则标记 `auth_required` 并在 UI 显示「需要重新授权」。
- 数据模型：`mcp_server_auth(server_id, issuer, client_id, scopes, token_ref, expires_at, refresh_ref)`。
- 前端：ServerDetail 增加「授权 / 重新授权 / 撤销」与状态 chip；浏览器用 `tauri-plugin-opener` 打开，回调由本地 HTTP 路由接收。
- 风险：部分 server 不支持 DCR；Linux 无 Secret Service 时先明确标记该平台不支持安全托管，文件存储方案须另行安全评审，**不得静默回落明文**；刷新需按 `server_id` 加锁避免并发重复刷新。实现前按 `keyring` 与 opener 插件官方文档确认平台行为和 API。

**身份与其余项的落地要点**

- Secret 引用化沿用 `http_client.rs` 的 `resolve_header_value_with_process_env`，把 `{keychain:NAME}` 作为新的解析分支；`{env:}` 扩展到 url / args；解析失败改为显式错误（现在是静默丢 header）。
- 崩溃自愈在 `ServerManager` 状态机加 `restarting`，指数退避，`pending` 调用立即 reject；沿用现有 `server_log.rs` 记录每次尝试。
- Playground 复用 `tool_discoveries` 的 schema 渲染表单，调用走现有 `call_tool`；`ToolCallVia` 增加 `Playground` 变体，审计记录 `via=playground`。
- Connect Check 复用 `/api/servers/{id}/check-health`、`useServerHealth` 与 `ServerHealth`，新增的是跨层诊断编排和报告，不重复实现 server 健康探活。

### 10.2 v0.11「身份与供应链」——4 项 + 溢出队列

| #   | 项                   | 成本          | 依赖             | 验收                                                    |
| --- | -------------------- | ------------- | ---------------- | ------------------------------------------------------- |
| 1   | per-agent token      | S–M（3–5 天） | 无               | 开启后无 token 返回 401；审计显示 token label；默认关闭 |
| 2   | 配置漂移检测         | M（1 周）     | 无               | 11 客户端只读比对，给出缺失/多余/不一致与修复片段       |
| 3   | 观测导出             | M（1 周）     | 无               | JSONL 导出；可选 OTLP/HTTP 推送，含脱敏                 |
| 4   | 工具定义变更检测     | S–M（3–5 天） | 无               | schema 变化触发事件与 UI 标记；可查看 diff              |
| 5   | 首启连通自检（溢出） | S–M（3–5 天） | 复用现有健康探活 | 五项检查 + 可粘贴诊断报告                               |
| 6   | Moorfile（溢出）     | S（2–3 天）   | 无               | 版本化 JSON，密钥占位符，导入校验                       |

**落地要点**

- **token**：`agent_tokens(id, label, hash, created_at, last_used_at)`；中间件在 Host 校验之后比对；未开启时行为与 v0.9 完全一致（逃生阀）。审计 `agent_info` 优先取 token label，取不到再退回自报值并标记 `unverified`。
- **schema 变更**：`tool_discoveries` 增加 `schema_hash`、`schema_updated_at`；发现流程里对 `inputSchema` 规范化（键排序、去空白）后哈希；变化时写 `tool_schema_changes` 并推 `tool:schema_changed`。
- **漂移**：新增 `config/drift.rs`，复用 `scanner.rs` 的解析结果，与 `mcp_servers` 逐字段比对；端点 `/api/import/drift` 只读，不落盘。
- **导出**：`services/audit_export.rs` 复用现有脱敏管线（`audit_redaction.rs`），JSONL 流式输出；OTLP 用 OTLP/HTTP JSON，避免引入 collector 与重依赖。

### 10.3 观察区（不排期，设触发条件）

| 方向                           | 触发条件                                                |
| ------------------------------ | ------------------------------------------------------- |
| 注册表浏览 / 一键安装 / 版本锁 | 允许引入 npm/uvx/docker 之一，或只做「目录 + 片段生成」 |
| Headless / CLI                 | WSL2/CI 类 issue 占比上升，或 ToolPort 拿到明显增长     |
| 沙箱隔离                       | 出现真实供应链事故，或 OS 级沙箱方案在 Tauri 下验证可行 |
| 隧道                           | 网页版 AI 成为主用户场景                                |
| 语义检索                       | 关键词搜索的「搜不到」反馈 ≥10 次                       |
| 结果注入防火墙                 | 出现真实工具注入案例，或客户端开始支持结果审核钩子      |

### 10.4 与既有决策的对照

| 决策                       | 影响                                                      |
| -------------------------- | --------------------------------------------------------- |
| D1 默认策展                | 不变。但对外叙事从「省 token」改为「按场景收敛 + 可解释」 |
| D2 声明式零阻塞            | 不变。OAuth 是凭据流程，不是交互审批                      |
| D4 单机本地                | 不变。G2 只做身份，不做多用户                             |
| D7 客户端冻结 11 个        | 不变。不追 ToolPort 的 40+ 其他 agents                    |
| D9 4–6 周/版本             | 不变。v0.10 装 5 项已接近上限                             |
| D10 不做 prompts/resources | 不变（已否决区）                                          |
| 抢位规则                   | **未触发**：v0.10 用的是错误码交付后空出的名额            |

---

## 11. 风险与反方意见

| 风险                                       | 说明                                                   | 对策                                                                              |
| ------------------------------------------ | ------------------------------------------------------ | --------------------------------------------------------------------------------- |
| 押注 OAuth 但用户主要在跑本地 stdio server | 如果远程 server 占比不高，OAuth 的收益会低于预期       | 先做最小闭环（单 server 授权 + 刷新），用授权次数与失败率验证；不一次性做完整 AS  |
| 身份功能对单用户是过度设计                 | 本机回环模型下，token 只是「防误调」不是「防攻击」     | 默认关闭、单开关、零配置；只在开启后改变行为                                      |
| schema 变更检测误报                        | 描述文案变动也会触发                                   | 只对 `inputSchema` 做哈希；描述单独标记为「低置信变更」                           |
| 漂移检测变成隐形写回                       | 用户看到 diff 后会要求「一键修复」                     | 只给片段，不给写入；写回仍需 ADR                                                  |
| JSONL/OTLP 导出泄露敏感数据                | 审计已脱敏，但导出是新的出口                           | 复用同一脱敏管线；导出前显示样本行                                                |
| ToolPort 先发优势                          | 它已覆盖 40+ 其他 agents、headless、变更隔离与注入检测 | 不在客户端数量上竞争；用「声明式策略 + 可信审计 + 凭据 + 只读配置管理」组合差异化 |
| 依赖红线下无法做安装，增长入口受限         | 注册表是竞品主要获客路径                               | 接受。用「目录只读 + 片段生成」做半程，等用户规模再评估                           |
| 方向文档沿用 v0.8.3 代码证据               | 其中工具刷新、listChanged、Dashboard 等描述已过时      | 本报告以 v0.9 代码复核为准，不回写旧行号                                          |

---

## 12. 附录

### A. 数据来源与快照时间

- GitHub star / release：2026-10-24 单点快照，主矩阵 17 项均由 GitHub API 复核；Docker release 经 releases 列表补确。
- 开源样本：19 个工具（含未入主矩阵的 3 个）。MikkoParkkola/mcp-gateway 是额外的非商业许可观察项，不计入频次。
- 商业产品与舆情：官方文档、HN 原话、厂商落地页（C 级）。X 原帖未获取，不参与流行度评分。
- Moor 基线：`package.json` 0.9.0、`CHANGELOG.md`、`git` HEAD `fd8aeae`，并复核 `clients.rs`、`auth.rs`、`http_client.rs`、`tool_discovery_repo.rs`、`streamable_http_server.rs` 及健康探活相关代码。

### B. 未核实项

1. Glama 的 per-tool ACL / 托管 OAuth 2.1 / SIEM 导出 / 工具定义告警：落地页逐字命中，但 `/docs` 全 404，未证实上线。
2. 官方 MCP Registry 的 server 数量（约 9.6k）来自厂商博客二手，未见原始调查。
3. 1MCP 的鉴权机制（Bearer / OAuth）只看到文档链接，未读正文；本报告只引用已核实的 session owner 与 CLI 能力。
4. 所有竞品行为均来自静态阅读，未安装或运行验证；ToolPort benchmark 等性能数字只作厂商口径。
5. X / Reddit / PulseMCP 不可达，相关声量缺失。

### C. 与 [`product-directions-2026q4.md`](../specs/product-directions-2026q4.md) 的差异

| 原文档                    | 本次调研                              |
| ------------------------- | ------------------------------------- |
| P0 四项含「首启连通自检」 | 实际未交付，移入 v0.11 溢出队列       |
| P1 #6 错误码透传          | v0.9 已交付，腾出 v0.10 名额          |
| P1 #7 Secret 引用化       | 升级为「钥匙串引用」，与 OAuth 同版本 |
| 未提及 OAuth / 身份       | 新增，且为 v0.10 / v0.11 主线         |
| 「策展」是差异化          | 降级为入场券，叙事需调整              |

### D. 关键功能的一手来源

- 工具定义变更、隔离与注入检测：[ToolPort README](https://github.com/btsouth/toolport)、[MikkoParkkola/mcp-gateway README](https://github.com/MikkoParkkola/mcp-gateway)（B；观察项另有 PolyForm Noncommercial 许可限制）。
- 上游 OAuth 实现：[ravitemer/mcp-hub `oauth-provider.js`](https://github.com/ravitemer/mcp-hub/blob/master/src/utils/oauth-provider.js)（A）；其余产品归属见各自官方 README（B）。
- 调用者身份：[MCPJungle](https://github.com/mcpjungle/MCPJungle)、[MetaMCP](https://github.com/metatool-ai/metamcp)、[1MCP](https://github.com/1mcp-app/agent)（B）。
- 工具级筛选：[Docker MCP Gateway](https://github.com/docker/mcp-gateway)、[MetaMCP](https://github.com/metatool-ai/metamcp)（B），已从未核实项移除。
- 观测与调试：[ContextForge](https://github.com/IBM/mcp-context-forge)、[MCP Inspector](https://github.com/modelcontextprotocol/inspector)、[MCPJam](https://github.com/MCPJam/inspector)（B）。
- 客户端原生搜索：[Claude Tool Search 官方文档](https://platform.claude.com/docs/en/agents-and-tools/tool-use/tool-search-tool)（A）。

---

_本文所有竞品推断均标注证据等级；C 级证据不进入排期理由。_
