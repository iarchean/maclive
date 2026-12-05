# MacLive

面向 macOS 的下一代原生直播聚合与观看工具，基于 **GPUI (Rust) + `libmpv` (VideoToolbox) + QuickJS 热插拔插件体系**。

详见完整架构蓝图：[docs/architecture.md](docs/architecture.md)。

## 核心特性

- **四大首发平台插件**（QuickJS 沙箱热插拔，无需重编主程序即可更新平台协议）：
  - **哔哩哔哩** (`plugins/bilibili`)：FLV/HLS(AVC/HEVC) 多线路、WBI 签名实时弹幕、B站贴纸/表情、二维码扫码登录（写入 macOS Keychain）、弹幕发送
  - **Twitch** (`plugins/twitch`)：GQL + Usher 全档位 HLS、7TV/BTTV/FFZ 与原生动态表情、IRC WebSocket 实时聊天与发送
  - **YouTube Live** (`plugins/youtube`)：HLS 多档位、Innertube 实时聊天轮询、SuperChat 高亮与表情
  - **斗鱼** (`plugins/douyu`)：QuickJS 直接执行动态 `ub98484234` 签名、多 CDN 线路切换与 STT 二进制弹幕
  - **虎牙** (`plugins/huya`)：自签 `wsSecret` 防盗链、蓝光/原画多 CDN 线路、HEVC 档位与 Tars WebSocket 弹幕
- **原生低功耗播放与多画体验**：
  - `libmpv` + Apple Silicon `VideoToolbox` 硬解 -> NV12 IOSurface `CVPixelBuffer` -> GPUI Metal 合成
  - **本地 `StreamProxy`**：自动注入 Referer/Cookie、按插件独立代理分流（跟随 macOS 系统代理 / 直连 / 自定义代理）
  - **2×2 单窗多画同看**（独立播放器实例 + 单路音频独奏切换）与 **独立多窗口新开**
  - **一键无转码直播录制**（`~/Movies/MacLive/`）与 **外部 `IINA.app` 逃生舱**
- **macOS 原生桌面体验**：
  - `Cmd + K` 全局速开（支持粘贴链接、检索关注与最近观看）、`Cmd + R` 刷新开播状态、`Cmd + T` 跨桌面置顶摸鱼浮窗（16:9 锁定）、`Space` 暂停、`D` 弹幕开关
  - macOS **Menu Bar 状态栏常驻**（实时显示在线关注数）与 **开播系统通知**
  - 弹幕关键词 / 正则 / 用户屏蔽、刷屏聚合（`666 ×N`）、本地表情缓存
  - **远程 JSON 插件源热更新**（支持 `sha256` 校验与原子安装）
  - **关注列表 JSON 导出与 IINA+ 书签一键导入**

## 快速运行与打包

```bash
# 运行全部单元测试
cargo test --workspace

# 启动完整桌面端（支持可选命令行参数直接打开任意平台链接）
cargo run -p maclive-app
cargo run -p maclive-app -- https://live.bilibili.com/24158116
cargo run -p maclive-app -- https://www.twitch.tv/esl_dota2

# 构建独立 macOS .app 包（输出至 dist/MacLive.app）
chmod +x scripts/bundle-macos.sh
./scripts/bundle-macos.sh release
```
