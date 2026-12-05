(() => {
  const REGISTRY_URL = `${window.location.origin}/registry.json`;
  const CANONICAL_REGISTRY_URL = "https://maclive.archeanz.com/registry.json";

  const CAP_LABELS = {
    room: "房间信息",
    stream: "直播/视频流",
    danmaku: "实时弹幕",
    emotes: "自定义表情",
    login_qr: "扫码登录",
    send_message: "发送弹幕",
    hot_rooms: "热门推荐",
  };

  const FALLBACK_GRADIENTS = [
    ["#3b82f6", "#1d4ed8"],
    ["#0ea5e9", "#0369a1"],
    ["#f97316", "#ea580c"],
    ["#9146ff", "#6d28d9"],
    ["#fb7299", "#e11d48"],
    ["#10b981", "#047857"],
    ["#f59e0b", "#d97706"],
  ];

  function resolvePluginBadge(p) {
    if (p.badge && typeof p.badge === "object") {
      const c1 = String(p.badge.color || "#3b82f6");
      const c2 = String(p.badge.colorEnd || c1);
      const text = String(p.badge.text || (p.name || "P").slice(0, 1)).slice(0, 2);
      return { bg: `linear-gradient(135deg, ${c1}, ${c2})`, text };
    }
    const key = String(p.slug || p.id || "p");
    let h = 0;
    for (let i = 0; i < key.length; i++) h = (h * 31 + key.charCodeAt(i)) >>> 0;
    const [c1, c2] = FALLBACK_GRADIENTS[h % FALLBACK_GRADIENTS.length];
    return {
      bg: `linear-gradient(135deg, ${c1}, ${c2})`,
      text: (p.name || key).slice(0, 1).toUpperCase(),
    };
  }

  let allPlugins = [];
  let activeFilter = "all";
  let searchQuery = "";
  let toastTimer = null;

  const $ = (id) => document.getElementById(id);

  function showToast(msg) {
    const el = $("toast");
    if (!el) return;
    el.textContent = msg;
    el.classList.add("show");
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove("show"), 2600);
  }

  async function copyText(text, label) {
    try {
      await navigator.clipboard.writeText(text);
      showToast(label || "已复制到剪贴板");
    } catch (_) {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.appendChild(ta);
      ta.select();
      document.execCommand("copy");
      document.body.removeChild(ta);
      showToast(label || "已复制到剪贴板");
    }
  }

  function escapeHtml(s) {
    return String(s ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  function formatBytes(n) {
    const num = Number(n) || 0;
    if (num < 1024) return `${num} B`;
    return `${(num / 1024).toFixed(1)} KB`;
  }

  // Hero Live / VOD interactive toggle
  function initHeroPreview() {
    const tabs = document.querySelectorAll(".mode-tab");
    const titleEl = $("preview-title");
    const dmEl = $("preview-danmaku");
    const badgeEl = $("preview-badge");
    const tLeft = $("preview-time-left");
    const tRight = $("preview-time-right");
    const fill = $("preview-fill");
    const hlBtn = $("preview-hl");
    const dmBtn = $("preview-dm-btn");
    const qual = $("preview-quality");

    tabs.forEach((tab) => {
      tab.addEventListener("click", () => {
        tabs.forEach((t) => t.classList.remove("active"));
        tab.classList.add("active");
        const mode = tab.dataset.mode;
        if (mode === "vod") {
          titleEl.textContent = "【4K 重制】Bilibili / YouTube / 抖音短视频 — 音画分离 DASH";
          dmEl.style.opacity = "0.18";
          badgeEl.innerHTML =
            "<strong>DASH Video + Audio</strong><span>独立音轨同步 · 全片拖拽 Seek</span>";
          tLeft.textContent = "01:42";
          fill.style.width = "48%";
          tRight.textContent = "03:32";
          hlBtn.style.display = "none";
          dmBtn.style.display = "none";
          qual.textContent = "4K 2160p ▾";
        } else {
          titleEl.textContent = "ESL Dota 2 · DreamLeague S30 — 1080p60 · 18.4k 人观看";
          dmEl.style.opacity = "1";
          badgeEl.innerHTML =
            "<strong>VideoToolbox Zero-Copy</strong><span>NV12 IOSurface → Metal · 120Hz</span>";
          tLeft.textContent = "04:18";
          fill.style.width = "100%";
          tRight.innerHTML = '<span class="live-dot"></span> LIVE';
          hlBtn.style.display = "inline-flex";
          dmBtn.style.display = "inline-flex";
          qual.textContent = "原画 60fps ▾";
        }
      });
    });
  }

  function buildDeepLink(plugin) {
    return `maclive://install?id=${encodeURIComponent(plugin.id)}&registry=${encodeURIComponent(CANONICAL_REGISTRY_URL)}`;
  }

  function triggerPluginInstall(plugin) {
    const deepLink = buildDeepLink(plugin);
    window.location.href = deepLink;
    copyText(
      CANONICAL_REGISTRY_URL,
      `已尝试唤起 MacLive 安装「${plugin.name}」（同时已复制官方源地址）`
    );
  }

  function renderPlugins() {
    const grid = $("plugin-grid");
    if (!grid) return;

    const q = searchQuery.trim().toLowerCase();
    const filtered = allPlugins.filter((p) => {
      const caps = Array.isArray(p.capabilities) ? p.capabilities : [];
      if (activeFilter !== "all" && !caps.includes(activeFilter)) {
        return false;
      }
      if (!q) return true;
      const haystack = [
        p.name,
        p.id,
        p.slug,
        p.author,
        p.description,
        ...(p.domains || []),
        ...(p.urlPatterns || []),
      ]
        .join(" ")
        .toLowerCase();
      return haystack.includes(q);
    });

    if (filtered.length === 0) {
      grid.innerHTML = `<div class="panel" style="grid-column:1/-1;text-align:center;color:var(--text-secondary);">没有匹配「${escapeHtml(searchQuery)}」的插件。</div>`;
      return;
    }

    grid.innerHTML = filtered
      .map((p) => {
        const theme = resolvePluginBadge(p);
        const caps = (p.capabilities || [])
          .filter((c) => CAP_LABELS[c])
          .map((c) => `<span class="cap-tag">${escapeHtml(CAP_LABELS[c])}</span>`)
          .join("");
        const domains = (p.domains || [])
          .slice(0, 3)
          .map((d) => `<span class="domain-tag">${escapeHtml(d)}</span>`)
          .join("");
        const shaShort = p.entrySha256 ? p.entrySha256.slice(0, 10) : "verified";

        return `
          <article class="plugin-card" data-id="${escapeHtml(p.id)}">
            <div class="plugin-top">
              <div class="plugin-identity">
                <div class="plugin-avatar" style="background:${theme.bg}">${escapeHtml(theme.text)}</div>
                <div style="min-width:0;">
                  <div class="plugin-name">
                    <span>${escapeHtml(p.name)}</span>
                    <span class="version-badge">v${escapeHtml(p.version)}</span>
                  </div>
                  <div class="plugin-id">${escapeHtml(p.id)} · ${escapeHtml(p.author || "Community")}</div>
                </div>
              </div>
            </div>
            <p class="plugin-desc">${escapeHtml(p.description || "暂无简介")}</p>
            <div class="tag-row">${caps}${domains}</div>
            <div class="plugin-footer">
              <span class="sha-chip" title="SHA-256: ${escapeHtml(p.entrySha256 || "")}">
                ✓ ${escapeHtml(shaShort)} · ${formatBytes(p.sizeBytes)}
              </span>
              <div class="plugin-actions">
                <button class="btn btn-ghost js-audit" data-id="${escapeHtml(p.id)}" type="button">权限与源码</button>
                <button class="btn btn-primary js-install" data-id="${escapeHtml(p.id)}" type="button">安装</button>
              </div>
            </div>
          </article>
        `;
      })
      .join("");

    grid.querySelectorAll(".js-audit").forEach((btn) => {
      btn.addEventListener("click", () => {
        const plugin = allPlugins.find((x) => x.id === btn.dataset.id);
        if (plugin) openAuditModal(plugin);
      });
    });

    grid.querySelectorAll(".js-install").forEach((btn) => {
      btn.addEventListener("click", () => {
        const plugin = allPlugins.find((x) => x.id === btn.dataset.id);
        if (plugin) triggerPluginInstall(plugin);
      });
    });
  }

  function openAuditModal(p) {
    const modal = $("audit-modal");
    $("audit-title").textContent = `${p.name} v${p.version}`;
    $("audit-sub").textContent = `${p.id} · by ${p.author || "Community"} · API v${p.apiVersion}`;

    const perms = p.permissions || {};
    const renderChips = (arr, emptyText) =>
      Array.isArray(arr) && arr.length > 0
        ? arr.map((x) => `<span class="perm-chip">${escapeHtml(x)}</span>`).join("")
        : `<span style="font-size:12.5px;color:var(--text-tertiary);">${emptyText}</span>`;

    const settingsHtml =
      Array.isArray(p.settingsSchema) && p.settingsSchema.length > 0
        ? `<div class="modal-section">
            <h4>插件配置项</h4>
            <div class="perm-list">${p.settingsSchema
              .map((s) => `<span class="perm-chip">${escapeHtml(s.label)} (${escapeHtml(s.kind)})</span>`)
              .join("")}</div>
          </div>`
        : "";

    $("audit-body").innerHTML = `
      <div class="modal-section">
        <h4>匹配的 URL 模式</h4>
        <div class="perm-list">${renderChips(p.urlPatterns, "无")}</div>
      </div>
      <div class="modal-section">
        <h4>网络请求白名单 (permissions.network)</h4>
        <div class="perm-list">${renderChips(perms.network, "无外网请求")}</div>
      </div>
      <div class="modal-section">
        <h4>Cookie 作用域 (permissions.cookies)</h4>
        <div class="perm-list">${renderChips(perms.cookies, "不读取 Cookie")}</div>
      </div>
      <div class="modal-section">
        <h4>WebSocket 白名单 (permissions.websocket)</h4>
        <div class="perm-list">${renderChips(perms.websocket, "无 WebSocket")}</div>
      </div>
      ${settingsHtml}
      <div class="modal-section">
        <h4>SHA-256 完整性校验</h4>
        <div class="perm-chip" style="word-break:break-all;color:var(--green);">${escapeHtml(p.entrySha256 || "未提供")}</div>
      </div>
    `;

    $("audit-manifest-link").href = `/plugins/${encodeURIComponent(p.slug)}/manifest.json`;
    $("audit-script-link").href = `/plugins/${encodeURIComponent(p.slug)}/index.js`;
    $("audit-install-btn").onclick = () => triggerPluginInstall(p);

    modal.classList.add("open");
  }

  function closeAuditModal() {
    $("audit-modal").classList.remove("open");
  }

  async function loadRegistry() {
    const stats = $("registry-stats");
    try {
      const resp = await fetch(REGISTRY_URL, { cache: "no-cache" });
      if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
      const data = await resp.json();
      allPlugins = Array.isArray(data.plugins) ? data.plugins : [];
      if (stats) {
        stats.textContent = `共 ${allPlugins.length} 个官方/社区插件 · 更新于 ${data.updatedAt || "最新"}`;
      }
      renderPlugins();
    } catch (e) {
      if (stats) stats.textContent = `加载注册表失败：${e.message}`;
    }
  }

  // Live Manifest Validator
  const SAMPLE_MANIFEST = JSON.stringify(
    {
      id: "com.example.plugin.huya",
      name: "虎牙直播",
      author: "YourName",
      description: "虎牙高清直播流与实时弹幕",
      version: "0.1.0",
      apiVersion: 1,
      entry: "index.js",
      domains: ["www.huya.com", "m.huya.com"],
      urlPatterns: ["*://www.huya.com/*", "*://m.huya.com/*"],
      permissions: {
        network: ["www.huya.com", "m.huya.com", "*.huya.com"],
        cookies: ["huya.com"],
        websocket: ["cdnws.api.huya.com"],
      },
      capabilities: ["room", "stream", "hot_rooms"],
      settingsSchema: [
        {
          key: "prefer_codec",
          label: "优先编码",
          kind: "select",
          defaultValue: "avc",
          options: [
            { value: "avc", label: "H.264" },
            { value: "hevc", label: "HEVC" },
          ],
        },
      ],
    },
    null,
    2
  );

  function validateManifestText(raw) {
    const out = $("validator-output");
    if (!out) return;
    let obj;
    try {
      obj = JSON.parse(raw);
    } catch (e) {
      out.className = "validator-result err";
      out.textContent = `JSON 语法错误：${e.message}`;
      return;
    }

    const errors = [];
    const warnings = [];
    for (const k of ["id", "name", "version", "entry"]) {
      if (typeof obj[k] !== "string" || !obj[k].trim()) {
        errors.push(`缺少必填字符串字段 "${k}"`);
      }
    }
    if (obj.id && !/^[a-z0-9._-]+$/i.test(obj.id)) {
      errors.push(`"id" 仅允许字母、数字、点、横杠与下划线`);
    }
    if (obj.apiVersion !== 1) {
      errors.push(`"apiVersion" 必须为 1（当前为 ${JSON.stringify(obj.apiVersion)}）`);
    }
    if (!obj.permissions || !Array.isArray(obj.permissions.network)) {
      errors.push(`"permissions.network" 必须为域名白名单数组`);
    } else if (obj.permissions.network.includes("*")) {
      warnings.push(`不建议在 permissions.network 中使用全局通配符 "*"，请限定具体站点域名`);
    }
    if (!Array.isArray(obj.urlPatterns) || obj.urlPatterns.length === 0) {
      warnings.push(`建议填写 "urlPatterns"（如 "*://example.com/*"），以便 MacLive 自动识别未安装插件的链接`);
    }
    if (Array.isArray(obj.settingsSchema)) {
      for (const f of obj.settingsSchema) {
        if (!f || !f.key || !f.label) {
          errors.push(`settingsSchema 中的每一项都必须包含 "key" 和 "label"`);
        }
        if (f && f.kind === "select" && (!Array.isArray(f.options) || f.options.length < 2)) {
          errors.push(`settingsSchema "${f.key}" 为 select 类型时，options 至少需要 2 个选项`);
        }
      }
    }

    if (errors.length > 0) {
      out.className = "validator-result err";
      out.innerHTML = `<strong>校验未通过（${errors.length} 项错误）：</strong><br />• ${errors
        .map(escapeHtml)
        .join("<br />• ")}`;
    } else {
      out.className = "validator-result ok";
      const warnHtml =
        warnings.length > 0
          ? `<br /><span style="color:#fde68a;">建议：${warnings.map(escapeHtml).join("；")}</span>`
          : "";
      out.innerHTML = `<strong>✓ Manifest 校验通过</strong> · 插件 <code>${escapeHtml(
        obj.id
      )}</code> v${escapeHtml(obj.version)} 已符合 MacLive API v1 规范。${warnHtml}`;
    }
  }

  // Bind UI events
  initHeroPreview();
  loadRegistry();

  $("btn-copy-registry")?.addEventListener("click", () =>
    copyText(CANONICAL_REGISTRY_URL, "已复制官方注册表地址")
  );
  $("hero-copy-registry")?.addEventListener("click", () =>
    copyText(CANONICAL_REGISTRY_URL, "已复制官方注册表地址，可粘贴到 MacLive 插件市场")
  );
  $("btn-copy-sdk")?.addEventListener("click", () =>
    copyText($("sdk-sample")?.textContent || "", "已复制 SDK v2 插件模板")
  );

  $("plugin-search")?.addEventListener("input", (e) => {
    searchQuery = e.target.value || "";
    renderPlugins();
  });

  $("filter-pills")?.querySelectorAll(".pill").forEach((pill) => {
    pill.addEventListener("click", () => {
      $("filter-pills").querySelectorAll(".pill").forEach((p) => p.classList.remove("active"));
      pill.classList.add("active");
      activeFilter = pill.dataset.filter || "all";
      renderPlugins();
    });
  });

  $("audit-close")?.addEventListener("click", closeAuditModal);
  $("audit-modal")?.addEventListener("click", (e) => {
    if (e.target === $("audit-modal")) closeAuditModal();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") closeAuditModal();
  });

  const manifestInput = $("manifest-input");
  if (manifestInput) {
    manifestInput.value = SAMPLE_MANIFEST;
    validateManifestText(SAMPLE_MANIFEST);
    manifestInput.addEventListener("input", () => validateManifestText(manifestInput.value));
  }
  $("btn-load-sample-manifest")?.addEventListener("click", () => {
    if (manifestInput) {
      manifestInput.value = SAMPLE_MANIFEST;
      validateManifestText(SAMPLE_MANIFEST);
      showToast("已重置示例 manifest.json");
    }
  });
})();
