// MacLive Official Douyin & TikTok Plugin
// Supports:
// - Douyin Live: live.douyin.com/<web_rid>, douyin:<id>, dy:<id>
// - Douyin Short Video: douyin.com/video/<id>, iesdouyin.com/share/video/<id>, v.douyin.com/<code>
// - TikTok Live: tiktok.com/@<user>/live, tiktok:<user>, tt:<user>
// - TikTok Short Video: tiktok.com/@<user>/video/<id>, vm.tiktok.com/<code>, vt.tiktok.com/<code>
// - Hot recommendations switcher in Plugin Detail page (抖音 / TikTok / 全部)

const UA =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const MOBILE_UA =
  "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1";

const ENTER_BASE_PARAMS =
  "aid=6383&app_name=douyin_web&live_id=1&device_platform=web&language=zh-CN" +
  "&enter_from=web_live&cookie_enabled=true&screen_width=1920&screen_height=1080" +
  "&browser_language=zh-CN&browser_platform=MacIntel&browser_name=Chrome&browser_version=131.0.0.0";

const QUALITY_SCORE_MAP = {
  origin: 10000,
  uhd: 4000,
  hd: 2500,
  sd: 1500,
  ld: 800,
  md: 600,
};

const QUALITY_LABEL_MAP = {
  origin: "原画",
  uhd: "蓝光",
  hd: "超清",
  sd: "高清",
  ld: "标清",
  md: "流畅",
};

const LEGACY_TIERS = [
  { key: "ORIGIN", label: "原画", quality: 10000 },
  { key: "FULL_HD1", label: "蓝光", quality: 4000 },
  { key: "HD1", label: "超清", quality: 2500 },
  { key: "SD1", label: "高清", quality: 1500 },
  { key: "SD2", label: "标清", quality: 800 },
];

let cachedTtwid = "";
let cachedTtwidAt = 0;
const shortResolveCache = {};
const payloadCache = {};

function randomHexNonce() {
  const chars = "0123456789abcdef";
  let out = "0675";
  for (let i = 0; i < 17; i++) {
    out += chars[Math.floor(Math.random() * chars.length)];
  }
  return out;
}

function extractTtwidFromCookies(setCookies) {
  if (!Array.isArray(setCookies)) return "";
  for (const raw of setCookies) {
    const m = /(?:^|;\s*)ttwid=([^;]+)/.exec(String(raw));
    if (m && m[1]) return m[1];
  }
  return "";
}

async function ensureDouyinCookieHeader(ctx, forceRefresh) {
  const userCookie = (ctx.auth.getCookie("douyin.com") || "").trim();
  if (userCookie && /(?:^|;\s*)ttwid=[^;]+/.test(userCookie)) {
    if (/(?:^|;\s*)__ac_nonce=/.test(userCookie)) {
      return userCookie;
    }
    return `${userCookie}; __ac_nonce=${randomHexNonce()}`;
  }

  const now = Date.now();
  if (forceRefresh || !cachedTtwid || now - cachedTtwidAt > 25 * 60 * 1000) {
    try {
      const resp = await ctx.http.fetch({
        url: "https://live.douyin.com/",
        method: "GET",
        headers: {
          "User-Agent": UA,
          Accept: "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        },
      });
      const ttwid = extractTtwidFromCookies(resp.setCookies);
      if (ttwid) {
        cachedTtwid = ttwid;
        cachedTtwidAt = now;
      }
    } catch (e) {
      ctx.log("warn", `douyin ttwid bootstrap failed: ${e}`);
    }
  }

  const parts = [];
  if (userCookie) parts.push(userCookie);
  if (cachedTtwid) parts.push(`ttwid=${cachedTtwid}`);
  parts.push(`__ac_nonce=${randomHexNonce()}`);
  return parts.join("; ");
}

function buildTikTokHeaders(ctx, referer) {
  const h = {
    "User-Agent": UA,
    Referer: referer || "https://www.tiktok.com/",
    "Accept-Language": "en-US,en;q=0.9",
  };
  const cookie = (ctx.auth.getCookie("tiktok.com") || "").trim();
  if (cookie) h.Cookie = cookie;
  return h;
}

async function resolveDouyinShortCode(code, ctx) {
  const cached = shortResolveCache[code];
  if (cached && Date.now() - cached.at < 10 * 60 * 1000) {
    return cached.target;
  }

  let currentUrl = `https://v.douyin.com/${code}/`;
  for (let hop = 0; hop < 4; hop++) {
    const resp = await ctx.http.fetch({
      url: currentUrl,
      method: "GET",
      headers: { "User-Agent": MOBILE_UA },
      followRedirects: false,
    });
    const loc = resp.headers["location"] || resp.headers["Location"] || "";
    if (!loc) break;

    const webRidMatch = /live\.douyin\.com\/(\d+)/.exec(loc);
    if (webRidMatch) {
      const target = { kind: "dy_live", id: webRidMatch[1] };
      shortResolveCache[code] = { target, at: Date.now() };
      return target;
    }
    const reflowMatch = /reflow\/(\d+)/.exec(loc) || /[?&]room_id=(\d+)/.exec(loc);
    if (reflowMatch) {
      const target = { kind: "dy_reflow", id: reflowMatch[1] };
      shortResolveCache[code] = { target, at: Date.now() };
      return target;
    }
    const videoMatch =
      /(?:video|note|slides)\/(\d{10,22})/.exec(loc) || /[?&]modal_id=(\d{10,22})/.exec(loc);
    if (videoMatch) {
      const target = { kind: "dy_video", id: videoMatch[1] };
      shortResolveCache[code] = { target, at: Date.now() };
      return target;
    }

    if (loc.startsWith("http://") || loc.startsWith("https://")) {
      currentUrl = loc;
    } else {
      break;
    }
  }

  throw new Error(`无法解析抖音短链: https://v.douyin.com/${code}/`);
}

async function fetchDouyinReflowRoom(realRoomId, ctx) {
  const url =
    `https://webcast.amemv.com/webcast/room/reflow/info/?type_id=0&live_id=1` +
    `&room_id=${encodeURIComponent(realRoomId)}&sec_user_id=&version_code=99.99.99&app_id=1128`;
  const resp = await ctx.http.fetch({
    url,
    method: "GET",
    headers: {
      "User-Agent": UA,
      Referer: "https://webcast.amemv.com/",
    },
  });
  const json = JSON.parse(resp.bodyText || "{}");
  const room = json?.data?.room;
  if (!room) {
    throw new Error(`抖音直播间 ${realRoomId} 信息为空或已失效`);
  }
  return {
    kind: "live",
    platform: "douyin",
    room,
    user: room.owner || {},
    webRid: room.owner?.web_rid || realRoomId,
    referer: "https://live.douyin.com/",
  };
}

async function fetchDouyinWebEnterRoom(webRid, ctx) {
  const url = `https://live.douyin.com/webcast/room/web/enter/?${ENTER_BASE_PARAMS}&web_rid=${encodeURIComponent(webRid)}`;

  for (let attempt = 0; attempt < 2; attempt++) {
    const cookie = await ensureDouyinCookieHeader(ctx, attempt > 0);
    const resp = await ctx.http.fetch({
      url,
      method: "GET",
      headers: {
        "User-Agent": UA,
        Referer: `https://live.douyin.com/${webRid}`,
        Cookie: cookie,
      },
    });
    if (!resp.bodyText || resp.bodyText.trim().length === 0) {
      continue;
    }
    let json;
    try {
      json = JSON.parse(resp.bodyText);
    } catch (_) {
      continue;
    }
    if (json && json.status_code === 0 && json.data) {
      const room = Array.isArray(json.data.data) ? json.data.data[0] : null;
      const user = json.data.user || {};
      if (room) {
        return {
          kind: "live",
          platform: "douyin",
          room,
          user,
          webRid,
          referer: "https://live.douyin.com/",
        };
      }
      if (user && (user.nickname || user.id_str)) {
        return {
          kind: "live",
          platform: "douyin",
          room: {
            status: 4,
            title: `${user.nickname || "抖音主播"}的直播间`,
            owner: user,
          },
          user,
          webRid,
          referer: "https://live.douyin.com/",
        };
      }
    }
  }

  throw new Error(`无法获取抖音直播间 ${webRid} 信息，请检查房间号是否正确`);
}

function extractJsonObjectAfter(text, marker) {
  const idx = text.indexOf(marker);
  if (idx < 0) return null;
  const start = text.indexOf("{", idx + marker.length);
  if (start < 0) return null;
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let i = start; i < text.length; i++) {
    const ch = text[i];
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
    } else {
      if (ch === '"') {
        inString = true;
      } else if (ch === "{") {
        depth++;
      } else if (ch === "}") {
        depth--;
        if (depth === 0) {
          try {
            return JSON.parse(text.slice(start, i + 1));
          } catch (_) {
            return null;
          }
        }
      }
    }
  }
  return null;
}

async function fetchDouyinVideo(awemeId, ctx) {
  const shareUrl = `https://www.iesdouyin.com/share/video/${encodeURIComponent(awemeId)}/`;
  const resp = await ctx.http.fetch({
    url: shareUrl,
    method: "GET",
    headers: {
      "User-Agent": MOBILE_UA,
      Accept: "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
    },
  });

  const routerData = extractJsonObjectAfter(resp.bodyText || "", "window._ROUTER_DATA");
  let item = null;
  if (routerData && routerData.loaderData) {
    for (const key of Object.keys(routerData.loaderData)) {
      const entry = routerData.loaderData[key];
      const list = entry?.videoInfoRes?.item_list;
      if (Array.isArray(list) && list.length > 0) {
        item = list[0];
        break;
      }
    }
  }

  if (!item || !item.video) {
    throw new Error(`无法解析抖音视频 ${awemeId}（可能已删除、设为私密或需要登录）`);
  }

  const author = item.author || {};
  const video = item.video || {};
  const title = (item.desc || "").trim() || `抖音视频 ${awemeId}`;
  const anchorName = author.nickname || "抖音作者";
  const anchorAvatar = author.avatar_thumb?.url_list?.[0] || undefined;
  const coverUrl =
    video.origin_cover?.url_list?.[0] || video.cover?.url_list?.[0] || undefined;
  const playCount = Number(item.statistics?.play_count || item.statistics?.digg_count || 0) || undefined;

  const streams = [];
  const seen = {};
  const vidHeaders = {
    "User-Agent": MOBILE_UA,
    Referer: "https://www.iesdouyin.com/",
  };

  const addVideoUrl = (rawUrl, label, quality, codec) => {
    if (!rawUrl || typeof rawUrl !== "string") return;
    const clean = rawUrl.replace("/playwm/", "/play/").trim();
    if (!clean || seen[clean]) return;
    seen[clean] = true;
    streams.push({
      id: `dyvid-${streams.length + 1}`,
      label,
      quality,
      lineName: "MP4",
      protocol: "other",
      codec: codec || "avc",
      url: clean,
      headers: vidHeaders,
    });
  };

  if (Array.isArray(video.bit_rate) && video.bit_rate.length > 0) {
    const sorted = video.bit_rate
      .slice()
      .sort((a, b) => (Number(b.bit_rate) || 0) - (Number(a.bit_rate) || 0));
    for (const br of sorted) {
      const u = br?.play_addr?.url_list?.[0];
      if (!u) continue;
      const h = Number(br?.play_addr?.height) || 0;
      const label = br.gear_name
        ? h >= 1080
          ? "1080P"
          : h >= 720
            ? "720P"
            : h >= 540
              ? "540P"
              : "原画"
        : "高清";
      const codec = br.is_h265 === 1 ? "hevc" : "avc";
      addVideoUrl(u, label, h > 0 ? h * 10 : Math.floor((Number(br.bit_rate) || 1000000) / 1000), codec);
    }
  }

  const mainUrl = video.play_addr?.url_list?.[0];
  if (mainUrl) {
    addVideoUrl(mainUrl, streams.length === 0 ? "原画" : "默认", streams.length === 0 ? 10000 : 1000, "avc");
  }

  return {
    kind: "vod",
    roomInfo: {
      platform: "douyin",
      roomId: `dyvid:${awemeId}`,
      title,
      anchorName,
      anchorAvatar,
      coverUrl,
      category: "抖音短视频",
      status: "replay",
      viewerCount: playCount,
      url: `https://www.douyin.com/video/${awemeId}`,
    },
    streams,
  };
}

async function fetchTikTokLive(uniqueId, ctx) {
  const cleanUser = String(uniqueId || "").replace(/^@/, "").trim();
  const url = `https://www.tiktok.com/api-live/user/room/?aid=1988&sourceType=54&uniqueId=${encodeURIComponent(cleanUser)}`;
  const resp = await ctx.http.fetch({
    url,
    method: "GET",
    headers: buildTikTokHeaders(ctx, `https://www.tiktok.com/@${cleanUser}/live`),
  });
  let json;
  try {
    json = JSON.parse(resp.bodyText || "{}");
  } catch (_) {
    throw new Error(`TikTok 直播间 @${cleanUser} 返回数据异常`);
  }

  const data = json?.data || {};
  const user = data.user || {};
  const liveRoom = data.liveRoom || {};
  if (!user.uniqueId && !liveRoom.status && !liveRoom.title) {
    throw new Error(`未找到 TikTok 主播 @${cleanUser} 或其未开通直播`);
  }

  // Normalize TikTok liveRoom into the shared ByteDance pull_data structure
  const pullData =
    liveRoom.streamData?.pull_data ||
    liveRoom.hevcStreamData?.pull_data ||
    null;

  return {
    kind: "live",
    platform: "tiktok",
    room: {
      status: liveRoom.status === 2 ? 2 : 4,
      title: liveRoom.title || `${user.nickname || cleanUser} LIVE`,
      owner: {
        nickname: user.nickname || cleanUser,
        avatar_thumb: { url_list: [user.avatarMedium || user.avatarLarger || user.avatarThumb].filter(Boolean) },
      },
      cover: { url_list: [liveRoom.coverUrl || liveRoom.squareCoverImg].filter(Boolean) },
      room_view_stats: { display_value: liveRoom.liveRoomStats?.userCount || 0 },
      stream_url: {
        live_core_sdk_data: pullData ? { pull_data: pullData } : undefined,
      },
    },
    user: { nickname: user.nickname || cleanUser },
    webRid: `ttlive:${cleanUser}`,
    displayUrl: `https://www.tiktok.com/@${cleanUser}/live`,
    referer: "https://www.tiktok.com/",
  };
}

async function fetchTikTokVideo(rawTarget, ctx) {
  let targetUrl = rawTarget;
  if (/^\d{10,22}$/.test(rawTarget)) {
    targetUrl = `https://www.tiktok.com/@tiktok/video/${rawTarget}`;
  } else if (!rawTarget.startsWith("http://") && !rawTarget.startsWith("https://")) {
    targetUrl = `https://www.tiktok.com/${rawTarget.replace(/^\/+/, "")}`;
  }

  const apiUrl = `https://www.tikwm.com/api/?url=${encodeURIComponent(targetUrl)}&hd=1`;
  const resp = await ctx.http.fetch({
    url: apiUrl,
    method: "GET",
    headers: {
      "User-Agent": UA,
      Accept: "application/json",
    },
  });
  let json;
  try {
    json = JSON.parse(resp.bodyText || "{}");
  } catch (_) {
    throw new Error(`TikTok 视频解析失败：返回格式异常`);
  }
  const d = json?.data;
  if (json?.code !== 0 || !d || (!d.hdplay && !d.play)) {
    throw new Error(`无法解析 TikTok 视频：${json?.msg || "视频不可用或需登录"}`);
  }

  const vidId = String(d.id || d.video_id || rawTarget);
  const author = d.author || {};
  const handle = author.unique_id || "tiktok";
  const anchorName = author.nickname || handle;
  const title = (d.title || "").trim() || `TikTok @${handle}`;
  const streams = [];
  const headers = { "User-Agent": UA };

  if (d.hdplay) {
    streams.push({
      id: "ttvid-hd",
      label: "高清 HD",
      quality: 10800,
      lineName: "MP4",
      protocol: "other",
      codec: "avc",
      url: d.hdplay,
      headers,
    });
  }
  if (d.play && d.play !== d.hdplay) {
    streams.push({
      id: "ttvid-sd",
      label: streams.length === 0 ? "原画" : "标清",
      quality: streams.length === 0 ? 7200 : 4800,
      lineName: "MP4",
      protocol: "other",
      codec: "avc",
      url: d.play,
      headers,
    });
  }

  return {
    kind: "vod",
    roomInfo: {
      platform: "tiktok",
      roomId: `ttvid:${vidId}`,
      title,
      anchorName,
      anchorAvatar: author.avatar || undefined,
      coverUrl: d.cover || d.origin_cover || undefined,
      category: "TikTok 短视频",
      status: "replay",
      viewerCount: Number(d.play_count || 0) || undefined,
      url: `https://www.tiktok.com/@${handle}/video/${vidId}`,
    },
    streams,
  };
}

async function resolveTikTokShortUrl(shortUrl, ctx) {
  const cached = shortResolveCache[shortUrl];
  if (cached && Date.now() - cached.at < 10 * 60 * 1000) {
    return cached.target;
  }

  let currentUrl = shortUrl;
  for (let hop = 0; hop < 4; hop++) {
    try {
      const resp = await ctx.http.fetch({
        url: currentUrl,
        method: "GET",
        headers: { "User-Agent": MOBILE_UA },
        followRedirects: false,
      });
      const loc = resp.headers["location"] || resp.headers["Location"] || "";
      if (!loc) break;

      const liveM = /tiktok\.com\/@([A-Za-z0-9._-]+)\/live(?:[/?#]|$)/i.exec(loc);
      if (liveM) {
        const target = { kind: "tt_live", id: liveM[1] };
        shortResolveCache[shortUrl] = { target, at: Date.now() };
        return target;
      }
      const vidM = /tiktok\.com\/@([A-Za-z0-9._-]+)\/video\/(\d+)/i.exec(loc);
      if (vidM) {
        const target = {
          kind: "tt_video",
          id: `https://www.tiktok.com/@${vidM[1]}/video/${vidM[2]}`,
        };
        shortResolveCache[shortUrl] = { target, at: Date.now() };
        return target;
      }
      const mVid = /m\.tiktok\.com\/v\/(\d+)/i.exec(loc);
      if (mVid) {
        const target = { kind: "tt_video", id: mVid[1] };
        shortResolveCache[shortUrl] = { target, at: Date.now() };
        return target;
      }

      if (/^https?:\/\//i.test(loc)) {
        currentUrl = loc;
      } else {
        break;
      }
    } catch (_) {
      break;
    }
  }

  // Fallback: let tikwm resolve the short URL directly as a video
  return { kind: "tt_video", id: shortUrl };
}

async function loadPayload(roomId, ctx) {
  const cached = payloadCache[roomId];
  if (cached && Date.now() - cached.at < 3000) {
    return cached.payload;
  }

  let payload;
  if (roomId.startsWith("short:")) {
    const target = await resolveDouyinShortCode(roomId.slice(6), ctx);
    if (target.kind === "dy_live") {
      payload = await fetchDouyinWebEnterRoom(target.id, ctx);
    } else if (target.kind === "dy_reflow") {
      payload = await fetchDouyinReflowRoom(target.id, ctx);
    } else {
      payload = await fetchDouyinVideo(target.id, ctx);
    }
  } else if (roomId.startsWith("ttshort:")) {
    const target = await resolveTikTokShortUrl(roomId.slice(8), ctx);
    if (target.kind === "tt_live") {
      payload = await fetchTikTokLive(target.id, ctx);
    } else {
      payload = await fetchTikTokVideo(target.id, ctx);
    }
  } else if (roomId.startsWith("reflow:")) {
    payload = await fetchDouyinReflowRoom(roomId.slice(7), ctx);
  } else if (roomId.startsWith("dyvid:")) {
    payload = await fetchDouyinVideo(roomId.slice(6), ctx);
  } else if (roomId.startsWith("ttlive:")) {
    payload = await fetchTikTokLive(roomId.slice(7), ctx);
  } else if (roomId.startsWith("ttvid:")) {
    payload = await fetchTikTokVideo(roomId.slice(6), ctx);
  } else {
    payload = await fetchDouyinWebEnterRoom(roomId, ctx);
  }

  payloadCache[roomId] = { payload, at: Date.now() };
  return payload;
}

function parseViewerCount(room) {
  const dv = Number(room?.room_view_stats?.display_value);
  if (Number.isFinite(dv) && dv > 0) return Math.floor(dv);
  const uc = Number(room?.user_count);
  if (Number.isFinite(uc) && uc > 0) return Math.floor(uc);
  const str = String(room?.user_count_str || "").trim();
  if (str) {
    const wan = /^([\d.]+)\s*万/.exec(str);
    if (wan) return Math.floor(parseFloat(wan[1]) * 10000);
    const num = parseInt(str.replace(/,/g, ""), 10);
    if (Number.isFinite(num) && num > 0) return num;
  }
  return undefined;
}

function buildLiveRoomInfo(inputRoomId, payload) {
  const { room, user, webRid, platform, displayUrl } = payload;
  const owner = room.owner || user || {};
  const status = room.status === 2 ? "live" : room.status === 4 ? "offline" : "unknown";
  const defaultAnchor = platform === "tiktok" ? "TikTok Creator" : "抖音主播";
  const anchorName = owner.nickname || user.nickname || defaultAnchor;
  const title = room.title || `${anchorName}的直播间`;
  const anchorAvatar =
    owner.avatar_thumb?.url_list?.[0] ||
    user.avatar_thumb?.url_list?.[0] ||
    undefined;
  const coverUrl = room.cover?.url_list?.[0] || undefined;
  const displayId = webRid || inputRoomId;

  return {
    platform: platform || "douyin",
    roomId: displayId,
    title,
    anchorName,
    anchorAvatar,
    coverUrl,
    status,
    viewerCount: parseViewerCount(room),
    url: displayUrl || `https://live.douyin.com/${displayId}`,
  };
}

function buildLiveStreams(payload, opts) {
  const { room, referer, platform } = payload;
  if (room.status !== 2) return [];

  const preferHls = opts && opts.preferredProtocol === "hls";
  const streamHeaders = {
    "User-Agent": UA,
    Referer: referer || "https://live.douyin.com/",
  };

  const sources = [];
  const seenUrls = {};
  const idPrefix = platform === "tiktok" ? "tt" : "dy";

  const pullData = room.stream_url?.live_core_sdk_data?.pull_data;
  if (pullData && pullData.stream_data) {
    let parsedData = null;
    try {
      parsedData = JSON.parse(pullData.stream_data)?.data || null;
    } catch (_) {
      parsedData = null;
    }

    if (parsedData && typeof parsedData === "object") {
      const rawQualities = Array.isArray(pullData.options?.qualities)
        ? pullData.options.qualities.slice()
        : Object.keys(parsedData).map((k) => ({
            sdk_key: k,
            name: QUALITY_LABEL_MAP[k] || k.toUpperCase(),
            level: QUALITY_SCORE_MAP[k] ? Math.round(QUALITY_SCORE_MAP[k] / 1000) : 1,
          }));

      rawQualities.sort((a, b) => {
        const sa = QUALITY_SCORE_MAP[a.sdk_key] ?? (Number(a.level) || 0) * 1000;
        const sb = QUALITY_SCORE_MAP[b.sdk_key] ?? (Number(b.level) || 0) * 1000;
        return sb - sa;
      });

      for (const q of rawQualities) {
        if (!q || !q.sdk_key || q.sdk_key === "ao" || q.disable === 1) continue;
        const main = parsedData[q.sdk_key]?.main;
        if (!main) continue;

        const flvUrl = typeof main.flv === "string" && main.flv.trim() ? main.flv.trim() : "";
        const hlsUrl = typeof main.hls === "string" && main.hls.trim() ? main.hls.trim() : "";
        const chosen = preferHls
          ? hlsUrl
            ? { url: hlsUrl, protocol: "hls" }
            : flvUrl
              ? { url: flvUrl, protocol: "flv" }
              : null
          : flvUrl
            ? { url: flvUrl, protocol: "flv" }
            : hlsUrl
              ? { url: hlsUrl, protocol: "hls" }
              : null;

        if (!chosen || seenUrls[chosen.url]) continue;
        seenUrls[chosen.url] = true;

        const score =
          QUALITY_SCORE_MAP[q.sdk_key] ??
          Math.max(500, (Number(q.level) || 1) * 1500);
        const vcodec = String(q.v_codec || "").toLowerCase();
        const codec = vcodec.includes("265") || vcodec.includes("hevc") ? "hevc" : "avc";

        sources.push({
          id: `${idPrefix}-${q.sdk_key}-${chosen.protocol}`,
          label: q.name || QUALITY_LABEL_MAP[q.sdk_key] || q.sdk_key.toUpperCase(),
          quality: score,
          lineName: chosen.protocol === "flv" ? "FLV" : "HLS",
          protocol: chosen.protocol,
          codec,
          url: chosen.url,
          headers: streamHeaders,
        });
      }
    }
  }

  if (sources.length === 0 && room.stream_url) {
    const flvMap = room.stream_url.flv_pull_url || {};
    const hlsMap = room.stream_url.hls_pull_url_map || {};

    for (const tier of LEGACY_TIERS) {
      const flvUrl = typeof flvMap[tier.key] === "string" ? flvMap[tier.key].trim() : "";
      const hlsUrl = typeof hlsMap[tier.key] === "string" ? hlsMap[tier.key].trim() : "";
      const chosen = preferHls
        ? hlsUrl
          ? { url: hlsUrl, protocol: "hls" }
          : flvUrl
            ? { url: flvUrl, protocol: "flv" }
            : null
        : flvUrl
          ? { url: flvUrl, protocol: "flv" }
          : hlsUrl
            ? { url: hlsUrl, protocol: "hls" }
            : null;

      if (!chosen || seenUrls[chosen.url]) continue;
      seenUrls[chosen.url] = true;

      sources.push({
        id: `${idPrefix}-legacy-${tier.key.toLowerCase()}-${chosen.protocol}`,
        label: tier.label,
        quality: tier.quality,
        lineName: chosen.protocol === "flv" ? "FLV" : "HLS",
        protocol: chosen.protocol,
        codec: "avc",
        url: chosen.url,
        headers: streamHeaders,
      });
    }
  }

  return sources;
}

function extractBalancedJsonArray(text, startIdx) {
  if (startIdx < 0 || text[startIdx] !== "[") return null;
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let i = startIdx; i < text.length; i++) {
    const ch = text[i];
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
    } else {
      if (ch === '"') {
        inString = true;
      } else if (ch === "[") {
        depth++;
      } else if (ch === "]") {
        depth--;
        if (depth === 0) {
          return text.slice(startIdx, i + 1);
        }
      }
    }
  }
  return null;
}

function parseHotRoomsFromSsrHtml(html) {
  const chunks = [];
  const marker = 'self.__pace_f.push([1,"';
  let pos = 0;
  while (pos < html.length) {
    const start = html.indexOf(marker, pos);
    if (start < 0) break;
    let i = start + marker.length;
    let escaped = false;
    let end = -1;
    while (i < html.length) {
      const ch = html[i];
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        end = i;
        break;
      }
      i++;
    }
    if (end < 0) break;
    const rawStr = html.slice(start + marker.length, end);
    try {
      chunks.push(JSON.parse(`"${rawStr}"`));
    } catch (_) {
      // ignore malformed chunk
    }
    pos = end + 1;
  }
  const fullRsc = chunks.join("");
  if (!fullRsc) return [];

  const roomsDataIdx = fullRsc.indexOf('"roomsData"');
  if (roomsDataIdx < 0) return [];
  const dataKeyIdx = fullRsc.indexOf('"data":[', roomsDataIdx);
  if (dataKeyIdx < 0) return [];

  const arrStart = dataKeyIdx + '"data":'.length;
  const arrText = extractBalancedJsonArray(fullRsc, arrStart);
  if (!arrText) return [];

  let arr;
  try {
    arr = JSON.parse(arrText);
  } catch (_) {
    return [];
  }
  if (!Array.isArray(arr)) return [];

  const out = [];
  const seen = {};
  for (const item of arr) {
    const webRid = String(item?.web_rid || "").trim();
    const room = item?.room;
    if (!webRid || !room || seen[webRid]) continue;
    seen[webRid] = true;

    const owner = room.owner || {};
    const anchorName = owner.nickname || "抖音主播";
    out.push({
      platform: "douyin",
      roomId: webRid,
      title: room.title || `${anchorName}的直播间`,
      anchorName,
      anchorAvatar: item.avatar || owner.avatar_thumb?.url_list?.[0] || undefined,
      coverUrl: item.cover || room.cover?.url_list?.[0] || undefined,
      category: item.tag_name || item.game_tag || "抖音直播",
      status: "live",
      viewerCount: parseViewerCount(room),
      url: `https://live.douyin.com/${webRid}`,
    });
  }
  return out;
}

async function fetchDouyinHotRooms(maxItems, ctx) {
  const cookie = await ensureDouyinCookieHeader(ctx, false);
  const urls = [
    "https://live.douyin.com/categorynew/1_1",
    "https://live.douyin.com/categorynew/4_720",
  ];
  const collected = [];
  const seen = {};
  for (const url of urls) {
    if (collected.length >= maxItems) break;
    try {
      const resp = await ctx.http.fetch({
        url,
        method: "GET",
        headers: {
          "User-Agent": UA,
          Referer: "https://live.douyin.com/",
          Cookie: cookie,
        },
      });
      const items = parseHotRoomsFromSsrHtml(resp.bodyText || "");
      for (const room of items) {
        if (seen[room.roomId]) continue;
        seen[room.roomId] = true;
        collected.push(room);
        if (collected.length >= maxItems) break;
      }
    } catch (e) {
      ctx.log("warn", `douyin getHotRooms failed for ${url}: ${e}`);
    }
  }
  return collected;
}

async function fetchTikTokHotItems(maxItems, region, ctx) {
  const safeRegion = /^[A-Z]{2}$/.test(String(region || "").toUpperCase())
    ? String(region).toUpperCase()
    : "US";
  const url = `https://www.tikwm.com/api/feed/list?region=${safeRegion}&count=${Math.min(maxItems, 20)}`;
  try {
    const resp = await ctx.http.fetch({
      url,
      method: "GET",
      headers: { "User-Agent": UA, Accept: "application/json" },
    });
    const json = JSON.parse(resp.bodyText || "{}");
    const list = Array.isArray(json?.data) ? json.data : [];
    const out = [];
    for (const it of list) {
      const vidId = String(it?.video_id || it?.id || "").trim();
      if (!vidId) continue;
      const author = it.author || {};
      const handle = author.unique_id || "tiktok";
      const anchorName = author.nickname || handle;
      const title = (it.title || "").trim() || `TikTok @${handle}`;
      out.push({
        platform: "tiktok",
        roomId: `ttvid:${vidId}`,
        title,
        anchorName,
        anchorAvatar: author.avatar || undefined,
        coverUrl: it.cover || it.origin_cover || undefined,
        category: `TikTok · ${safeRegion}`,
        status: "replay",
        viewerCount: Number(it.play_count || 0) || undefined,
        url: `https://www.tiktok.com/@${handle}/video/${vidId}`,
      });
      if (out.length >= maxItems) break;
    }
    return out;
  } catch (e) {
    ctx.log("warn", `tiktok hot feed failed: ${e}`);
    return [];
  }
}

globalThis.__maclivePlugin = {
  id: "com.maclive.plugin.douyin",

  match(input) {
    const s = String(input || "").trim();
    if (!s) return null;

    // Explicit prefixes
    let m = /^(?:douyin|dy):(\d+)$/i.exec(s);
    if (m) return m[1];

    m = /^(?:tiktok|tt):@?([A-Za-z0-9._-]+)$/i.exec(s);
    if (m) return `ttlive:${m[1]}`;

    // TikTok Live
    m = /(?:^|\/\/)(?:www\.|m\.)?tiktok\.com\/@([A-Za-z0-9._-]+)\/live(?:[/?#]|$)/i.exec(s);
    if (m) return `ttlive:${m[1]}`;

    // TikTok Short Video & short links (auto-resolves to either Live OR Short Video)
    m = /(?:^|\/\/)(?:www\.|m\.)?tiktok\.com\/@([A-Za-z0-9._-]+)\/video\/(\d+)/i.exec(s);
    if (m) return `ttvid:https://www.tiktok.com/@${m[1]}/video/${m[2]}`;

    m = /(?:^|\/\/)m\.tiktok\.com\/v\/(\d+)/i.exec(s);
    if (m) return `ttvid:${m[1]}`;

    m = /(?:^|\/\/)((?:vm|vt)\.tiktok\.com\/[A-Za-z0-9_-]+\/?)/i.exec(s);
    if (m) return `ttshort:https://${m[1]}`;

    m = /(?:^|\/\/)((?:www\.|m\.)?tiktok\.com\/t\/[A-Za-z0-9_-]+\/?)/i.exec(s);
    if (m) return `ttshort:https://${m[1]}`;

    // Douyin Live
    m = /(?:^|\/\/)live\.douyin\.com\/(\d+)(?:[/?#]|$)/i.exec(s);
    if (m) return m[1];

    m = /(?:^|\/\/)(?:www\.|m\.)?douyin\.com\/(?:follow|root)\/live\/(\d+)(?:[/?#]|$)/i.exec(s);
    if (m) return m[1];

    m = /(?:^|\/\/)[^/\s]*amemv\.com\/(?:douyin\/)?webcast\/reflow\/(\d+)/i.exec(s);
    if (m) return `reflow:${m[1]}`;

    // Douyin Short Video
    m = /(?:^|\/\/)(?:www\.|m\.)?(?:douyin|iesdouyin)\.com\/(?:share\/)?(?:video|note)\/(\d{10,22})/i.exec(s);
    if (m) return `dyvid:${m[1]}`;

    m = /(?:^|\/\/)(?:www\.|m\.)?douyin\.com\/[^#\s]*[?&]modal_id=(\d{10,22})/i.exec(s);
    if (m) return `dyvid:${m[1]}`;

    // Douyin short share links (auto-resolves to either Live room OR Short Video!)
    m = /(?:^|\/\/)v\.douyin\.com\/([A-Za-z0-9_-]+)/i.exec(s);
    if (m) return `short:${m[1]}`;

    return null;
  },

  async getRoomInfo(roomId, ctx) {
    const payload = await loadPayload(String(roomId), ctx);
    if (payload.kind === "vod") {
      return payload.roomInfo;
    }
    return buildLiveRoomInfo(String(roomId), payload);
  },

  async getStreams(roomId, opts, ctx) {
    const payload = await loadPayload(String(roomId), ctx);
    if (payload.kind === "vod") {
      return payload.streams;
    }
    return buildLiveStreams(payload, opts || {});
  },

  async getHotRooms(limit, ctx) {
    const maxItems = Math.max(1, Math.min(Number(limit) || 12, 30));
    const mode = (ctx.config.get("region_mode") || "douyin").trim().toLowerCase();
    const ttRegion = (ctx.config.get("tiktok_region") || "US").trim().toUpperCase();

    if (mode === "tiktok") {
      return fetchTikTokHotItems(maxItems, ttRegion, ctx);
    }
    if (mode === "both") {
      const half = Math.ceil(maxItems / 2);
      const [dy, tt] = await Promise.all([
        fetchDouyinHotRooms(half, ctx),
        fetchTikTokHotItems(half, ttRegion, ctx),
      ]);
      const merged = [];
      const n = Math.max(dy.length, tt.length);
      for (let i = 0; i < n && merged.length < maxItems; i++) {
        if (i < dy.length) merged.push(dy[i]);
        if (i < tt.length && merged.length < maxItems) merged.push(tt[i]);
      }
      return merged;
    }
    return fetchDouyinHotRooms(maxItems, ctx);
  },
};
