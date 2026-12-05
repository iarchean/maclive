# MacLive 插件开发与 PR 提交规范

MacLive 的插件系统与宿主完全解耦。**提交一个新站点插件 PR，只需要新增以下 2 个文件**：

```text
plugins/<slug>/
├── manifest.json   # 插件元数据、权限白名单、可选 badge 与 settingsSchema
└── index.js        # QuickJS 沙盒入口（赋值 globalThis.__maclivePlugin）
```

## 请不要修改以下文件
- ❌ `crates/**`（Rust 宿主代码会自动加载 `plugins/*/`，单测也会自动扫描校验）
- ❌ `scripts/bundle-macos.sh`（自动发现所有包含 `manifest.json` 的插件目录）
- ❌ `web/**`（官网插件市场自动读取 `manifest.json` 里的 `badge` 配色，无需改前端代码）
- ❌ `plugins/registry.json`（由 CI 在合并时运行 `python3 scripts/build-web.py` 自动生成并计算 SHA-256，避免并发 PR 冲突）

## `manifest.json` 最小字段
```json
{
  "id": "com.example.plugin.mysite",
  "name": "示例直播",
  "author": "YourName",
  "description": "一句话简介",
  "version": "0.1.0",
  "apiVersion": 1,
  "entry": "index.js",
  "domains": ["www.mysite.com"],
  "urlPatterns": ["*://www.mysite.com/*"],
  "badge": { "text": "示", "color": "#38bdf8", "colorEnd": "#2563eb" },
  "permissions": {
    "network": ["www.mysite.com", "api.mysite.com"],
    "cookies": [],
    "websocket": []
  },
  "capabilities": ["room", "stream"]
}
```

## 本地验证
```sh
python3 scripts/build-web.py
cargo test --offline -p maclive-plugin
```
类型定义见 [`plugins/sdk/index.d.ts`](./sdk/index.d.ts) 或 `https://maclive.archeanz.com/sdk/index.d.ts`。
