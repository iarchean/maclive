# MacLive 产品规格与技术架构蓝图

> **产品定位**：面向 macOS 的下一代原生直播聚合与观看工具。基于 **GPUI (Rust) + `libmpv` + QuickJS 插件体系**，提供低功耗硬件解码播放、120Hz 丝滑弹幕与动态表情聊天室、按平台分流代理以及热更新插件生态，并保留外部唤起 IINA/mpv 的逃生舱能力。

---

## 1. 核心决策总表（Architecture Decision Records）

| 编号 | 决策域 | 最终结论 | 关键考量 |
| :--- | :--- | :--- | :--- |
| **ADR-01** | 产品形态 | **内置一体机 + 外部 IINA/mpv 逃生舱** | 默认应用内无缝观看/弹幕/聊天室；右键支持外部唤起 IINA/mpv |
| **ADR-02** | UI 与语言栈 | **GPUI (Rust)** | Metal 120Hz 原生渲染、低功耗，与 `libmpv` FFI 及插件沙箱无缝契合；开发期启用 `runtime_shaders` 无需完整 Xcode |
| **ADR-03** | 平台策略 | **macOS 优先（Apple Silicon 为主），核心 Crate 平台无关** | 深度榨干 macOS 原生能力，同时保持核心业务逻辑可移植 |
| **ADR-04** | 播放器与分发 | **`libmpv`（开发期 Homebrew，发布期随 `.app` 打包 dylib）** | 通吃 FLV/HLS/HEVC/AV1，`VideoToolbox` 硬解，用户开箱即用 |
| **ADR-05** | 插件运行时 | **嵌入式 QuickJS (`rquickjs`) + Rust 原生宿主 API** | 支持 TS/JS 编写、直接跑斗鱼动态混淆 JS；网络/WS/解压由 Rust 承接 |
| **ADR-06** | 插件分发更新 | **内置基础官方插件 + 远程 JSON 插件源热更新 & 第三方安装** | 开箱即用 + 平台接口变动时免发主程序版本极速修复 |
| **ADR-07** | 弹幕与聊天室 | **V1 只读观看（画面弹幕 + 侧边聊天室 + 过滤/合并 + SC 高亮）** | 插件接口预留 `sendMessage` 扩展位，后期按需开放发言 |
| **ADR-08** | 账号与登录 | **macOS Keychain + 声明式登录（纯 API 扫码 + 手动粘贴 Cookie）** | 避免引入重型 WebView；优先满足 B站扫码解锁原画/完整弹幕 |
| **ADR-09** | 窗口与交互 | **单主窗三栏可折叠 + 右键新窗口多开 + Menu Bar 监控 + `Cmd+K`** | 单窗内宫格多画同看（2x2）排入 V1.5 |
| **ADR-10** | 网络与代理 | **自动继承 macOS 系统代理 + 按插件独立配置代理/直连** | 解决 Twitch/YouTube 与 B站/斗鱼同屏混用，同时透传给插件和 `libmpv` |
| **ADR-11** | 研发节奏 | **Phase 0 POC 先行 → MVP 首发 B站 + Twitch → 补齐 YouTube + 斗鱼** | 先用最小 POC 踩平 GPUI+mpv 渲染与 QuickJS 沙箱两大风险 |
| **ADR-12** | V1.0 高优体验 | **原生 PiP & 置顶浮窗、7TV/BTTV/B站动态表情、一键录制、系统媒体键/Now Playing** | 补齐 macOS 一流桌面客户端的细节体验 |

---

## 2. 整体系统架构

```mermaid
flowchart TD
    subgraph App["maclive-app (入口 / 生命周期 / 窗口编排)"]
        UI["maclive-ui (GPUI 视图: 侧边栏 / 舞台 / 弹幕 / 聊天室 / Cmd+K)"]
        MacOS["maclive-macos (Keychain / Menu Bar / PiP / Media Keys / 系统代理 / 通知)"]
    end

    subgraph Engine["平台无关核心层"]
        Core["maclive-core (关注/SQLite / 开播轮询 / 账号管理 / 代理路由 / 配置)"]
        Player["maclive-player (libmpv 封装 / VideoToolbox / stream-record / IINA 唤起)"]
        Proxy["StreamProxy (本地 HTTP 代理: Headers 注入 / 按插件分流 / 断流重试)"]
        Danmaku["maclive-danmaku (事件总线 / 轨道防重叠 / 过滤聚合 / 动态表情缓存)"]
        Plugin["maclive-plugin (rquickjs 沙箱 / Host API / manifest 权限 / 远程热更新)"]
    end

    subgraph Plugins["plugins/ (TypeScript -> 单文件 JS)"]
        P1["plugin-bilibili"]
        P2["plugin-twitch"]
        P3["plugin-youtube"]
        P4["plugin-douyu"]
    end

    UI <--> Core
    UI <--> MacOS
    Core <--> Plugin
    Core <--> Proxy
    Proxy --> Player
    Player --> UI
    Plugin --> Danmaku
    Danmaku --> UI
    Plugin --> P1 & P2 & P3 & P4
```

### Cargo Workspace 目录结构

```text
maclive/
├── Cargo.toml                      # Workspace 根配置
├── docs/
│   └── architecture.md             # 本文档
├── crates/
│   ├── maclive-core/               # 领域模型、SQLite 存储、开播轮询、代理策略、配置
│   ├── maclive-plugin/             # rquickjs 运行时、Host API 注入、权限校验、插件管理器
│   ├── maclive-player/             # libmpv 绑定、IOSurface/CVPixelBuffer 桥接、本地 StreamProxy、录制
│   ├── maclive-danmaku/            # 统一弹幕模型、轨道碰撞引擎、过滤/去重聚合、动态表情缓存
│   ├── maclive-macos/              # objc2 桥接：Keychain、Menu Bar、PiP/置顶、Now Playing、系统代理
│   ├── maclive-ui/                 # GPUI 组件：主窗三栏、播放控制条、弹幕画布、聊天室、Cmd+K
│   └── maclive-app/                # 二进制入口、资源打包、日志
├── plugins/                        # 官方插件源码（TypeScript）
│   ├── sdk/                        # @maclive/plugin-sdk 类型定义
│   ├── bilibili/                   # 哔哩哔哩直播插件
│   ├── twitch/                     # Twitch 直播插件（含 7TV/BTTV/FFZ 表情）
│   ├── youtube/                    # YouTube Live 插件
│   ├── douyu/                      # 斗鱼直播插件
│   └── huya/                       # 虎牙直播插件
└── scripts/
    └── bundle-macos.sh             # 打包 .app、收集并修正 libmpv.dylib @rpath
```

---

## 3. 核心子系统技术设计

### 3.1 `libmpv` + GPUI 零拷贝渲染与本地流代理（`maclive-player`）

1. **视频帧零拷贝管线（macOS Metal）**：
   ```text
   libmpv (hwdec=videotoolbox)
     -> CGL Offscreen FBO (CGLTexImageIOSurface2D)
       -> IOSurface-backed CVPixelBuffer (BGRA)
         -> gpui::surface(pixel_buffer) / Window::paint_surface()
           -> GPUI Metal Compositor (自然叠加 120Hz 弹幕与悬浮控制条)
   ```
   - 同时保留 `MPV_RENDER_API_TYPE_SW -> CVPixelBuffer` 软渲染兜底路径，确保任何显卡/调试环境下均可验证与回退。
2. **本地 `StreamProxy`（`127.0.0.1:<port>`）**：
   - 自动注入插件返回的 `Referer` / `User-Agent` / `Cookie`。
   - 按插件策略选择直连、系统代理或自定义代理，彻底规避 `libmpv` 复杂代理与动态 Header 痛点。
   - 点击「在 IINA 中打开」时直接将本地代理 URL 传给 `open -a IINA` / `iina-cli`。
3. **一键直播录制**：
   - 复用 `libmpv` 原生 `stream-record` 属性（零转码直录，几乎零额外 CPU 占用）。

### 3.2 QuickJS 插件系统规范（`maclive-plugin`）

#### 宿主原生 API（注入至插件 `ctx`）
- `ctx.http.fetch(req)`：受 `manifest.permissions.network` 域名白名单约束，自动应用该插件的代理规则与 Cookie。
- `ctx.ws.connect(url, opts)`：Rust `tokio-tungstenite` 维护底层长连接与心跳/重连，支持二进制与文本帧。
- `ctx.compress.{zlibDecompress, brotliDecompress, gzipDecompress}(bytes)`：原生高速解压（B站弹幕刚需）。
- `ctx.crypto.{md5, sha256, hmacSha256}`：原生加密辅助。
- `ctx.storage.{get, set}`：插件私有 KV 存储。
- `ctx.auth.{getCookie, getToken}`：只读访问白名单域名下的 Keychain 凭据。

#### 标准插件接口契约（`@maclive/plugin-sdk`）

```ts
export interface LivePlugin {
  match(input: string): string | null;
  getRoomInfo(roomId: string, ctx: PluginContext): Promise<RoomInfo>;
  getLiveStatusBatch?(roomIds: string[], ctx: PluginContext): Promise<Record<string, LiveStatus>>;
  getStreams(roomId: string, opts: StreamOptions, ctx: PluginContext): Promise<StreamSource[]>;
  createDanmakuSession(
    roomId: string,
    emit: (event: DanmakuEvent) => void,
    ctx: PluginContext
  ): Promise<DanmakuSession>;
  loginFlow?: {
    type: "qr_code" | "cookie_hint";
    start(ctx: PluginContext): Promise<{ qrUrl?: string; sessionId: string; hint?: string }>;
    poll?(sessionId: string, ctx: PluginContext): Promise<LoginPollResult>;
  };
  search?(keyword: string, ctx: PluginContext): Promise<RoomInfo[]>;
  sendMessage?(roomId: string, content: string, ctx: PluginContext): Promise<void>;
}
```

### 3.3 弹幕与动态表情管线（`maclive-danmaku`）
- 统一 `DanmakuEvent` 模型，消息正文拆分为 `Vec<MessageSegment>`（`Text` / `Emote`），同时服务于视频画面弹幕与侧边聊天室。
- 独立 `EmoteCache`（内存 LRU + 磁盘缓存），后台解码 7TV/BTTV/FFZ 与 B站动态表情（GIF/WebP/PNG）。
- 轨道碰撞调度 + 重复刷屏聚合（如 `草 ×24`）+ 关键词/正则/用户屏蔽。

### 3.4 macOS 原生能力（`maclive-macos`）
- Keychain 凭据存储（`Security.framework`）
- 系统代理探测（`SCDynamicStoreCopyProxies`）
- Menu Bar 常驻（`NSStatusItem`）与开播通知（`UNUserNotificationCenter`）
- 原生 PiP / 摸鱼置顶浮窗（`NSFloatingWindowLevel` + 锁定宽高比）
- 媒体键与控制中心（`MPRemoteCommandCenter` / `MPNowPlayingInfoCenter`）

---

## 4. 分阶段路线图

- **Phase 0（当前）**：POC-1（GPUI + `libmpv` 硬解渲染至 `CVPixelBuffer` + 弹幕叠加）与 POC-2（`rquickjs` 沙箱 + Host API + 真实直播间拉流与弹幕闭环）。
- **Phase 1 (MVP)**：完整 Workspace + 三栏主窗 + `Cmd+K` + 本地 SQLite 关注 + 分流代理 + 首发 **B站 & Twitch** 插件 + 录制 + IINA 逃生舱。
- **Phase 2 (V1.0)**：补齐 **YouTube & 斗鱼** 插件 + 动态表情 + 过滤聚合 + Menu Bar/通知/PiP/媒体键 + 远程插件源热更新 + `.app` 内置 `libmpv.dylib` 打包。
- **Phase 3 (V1.5)**：单窗多画同看（2x2）、可选开放弹幕发言、关注导入导出/同步。
