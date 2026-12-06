// Bilibili Live official plugin (Phase 1 MVP: WBI Danmaku + Anchor Name + QR Login)
(function () {
  const DEFAULT_HEADERS = {
    Referer: "https://live.bilibili.com/",
    Origin: "https://live.bilibili.com",
    "User-Agent":
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
  };

  const MIXIN_KEY_ENC_TAB = [
    46, 47, 18, 2, 53, 8, 23, 32, 15, 50, 10, 31, 58, 3, 45, 35, 27, 43, 5, 49,
    33, 9, 42, 19, 29, 28, 14, 39, 12, 38, 41, 13, 37, 48, 7, 16, 24, 55, 40,
    61, 26, 17, 0, 1, 60, 51, 30, 4, 22, 25, 54, 21, 56, 59, 6, 63, 57, 62, 11,
    36, 20, 34, 44, 52,
  ];

  async function getWbiMixinKey(ctx, headers) {
    const resp = await ctx.http.fetch({
      url: "https://api.bilibili.com/x/web-interface/nav",
      headers,
    });
    const json = JSON.parse(resp.bodyText);
    const wbi = (json && json.data && json.data.wbi_img) || {};
    const imgUrl = String(wbi.img_url || "");
    const subUrl = String(wbi.sub_url || "");
    const imgKey = imgUrl.slice(imgUrl.lastIndexOf("/") + 1).split(".")[0];
    const subKey = subUrl.slice(subUrl.lastIndexOf("/") + 1).split(".")[0];
    const raw = imgKey + subKey;
    let out = "";
    for (let i = 0; i < 32; i++) {
      out += raw[MIXIN_KEY_ENC_TAB[i]] || "";
    }
    return out;
  }

  function signWbiParams(params, mixinKey, ctx) {
    const p = Object.assign({}, params, {
      wts: String(Math.floor(Date.now() / 1000)),
    });
    const keys = Object.keys(p).sort();
    const parts = keys.map((k) => {
      const val = String(p[k]).replace(/[!'()*]/g, "");
      return `${encodeURIComponent(k)}=${encodeURIComponent(val)}`;
    });
    const query = parts.join("&");
    const wRid = ctx.crypto.md5Hex(query + mixinKey);
    return `${query}&w_rid=${wRid}`;
  }

  function normalizeCookie(raw) {
    if (!raw) return "";
    let s = String(raw).replace(/[\r\n]+/g, " ").trim();
    if (/^cookie\s*:/i.test(s)) {
      s = s.replace(/^cookie\s*:/i, "").trim();
    }
    return s;
  }

  function buildHeaders(ctx) {
    const h = Object.assign({}, DEFAULT_HEADERS);
    const cookie = normalizeCookie(ctx.auth.getCookie("bilibili.com"));
    if (cookie) {
      h.Cookie = cookie;
    }
    return h;
  }

  function encodeUtf8(str) {
    const bytes = [];
    for (let i = 0; i < str.length; i++) {
      let c = str.charCodeAt(i);
      if (c < 0x80) {
        bytes.push(c);
      } else if (c < 0x800) {
        bytes.push(0xc0 | (c >> 6), 0x80 | (c & 0x3f));
      } else if (c >= 0xd800 && c <= 0xdbff && i + 1 < str.length) {
        const c2 = str.charCodeAt(++i);
        const cp = 0x10000 + (((c & 0x3ff) << 10) | (c2 & 0x3ff));
        bytes.push(
          0xf0 | (cp >> 18),
          0x80 | ((cp >> 12) & 0x3f),
          0x80 | ((cp >> 6) & 0x3f),
          0x80 | (cp & 0x3f)
        );
      } else {
        bytes.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 0x3f), 0x80 | (c & 0x3f));
      }
    }
    return new Uint8Array(bytes);
  }

  function decodeUtf8(bytes) {
    let out = "";
    let i = 0;
    while (i < bytes.length) {
      const b0 = bytes[i++];
      if (b0 < 0x80) {
        out += String.fromCharCode(b0);
      } else if ((b0 & 0xe0) === 0xc0 && i < bytes.length) {
        const b1 = bytes[i++];
        out += String.fromCharCode(((b0 & 0x1f) << 6) | (b1 & 0x3f));
      } else if ((b0 & 0xf0) === 0xe0 && i + 1 < bytes.length) {
        const b1 = bytes[i++];
        const b2 = bytes[i++];
        out += String.fromCharCode(
          ((b0 & 0x0f) << 12) | ((b1 & 0x3f) << 6) | (b2 & 0x3f)
        );
      } else if ((b0 & 0xf8) === 0xf0 && i + 2 < bytes.length) {
        const b1 = bytes[i++];
        const b2 = bytes[i++];
        const b3 = bytes[i++];
        const cp =
          (((b0 & 0x07) << 18) |
            ((b1 & 0x3f) << 12) |
            ((b2 & 0x3f) << 6) |
            (b3 & 0x3f)) -
          0x10000;
        out += String.fromCharCode(0xd800 | (cp >> 10), 0xdc00 | (cp & 0x3ff));
      }
    }
    return out;
  }

  function packBiliPacket(op, bodyBytes) {
    const headerLen = 16;
    const totalLen = headerLen + bodyBytes.length;
    const buf = new Uint8Array(totalLen);
    const dv = new DataView(buf.buffer);
    dv.setUint32(0, totalLen, false);
    dv.setUint16(4, headerLen, false);
    dv.setUint16(6, 1, false);
    dv.setUint32(8, op, false);
    dv.setUint32(12, 1, false);
    buf.set(bodyBytes, headerLen);
    return buf;
  }

  function unpackBiliPackets(bytes, ctx, emit) {
    let offset = 0;
    const dv = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    while (offset + 16 <= bytes.length) {
      const totalLen = dv.getUint32(offset, false);
      const headerLen = dv.getUint16(offset + 4, false);
      const protoVer = dv.getUint16(offset + 6, false);
      const op = dv.getUint32(offset + 8, false);
      if (totalLen < headerLen || offset + totalLen > bytes.length) break;

      const body = bytes.subarray(offset + headerLen, offset + totalLen);
      if (op === 5) {
        if (protoVer === 2) {
          try {
            const inner = ctx.compress.zlibDecompress(body);
            unpackBiliPackets(inner, ctx, emit);
          } catch (e) {
            ctx.log("warn", "zlib decompress failed: " + e);
          }
        } else if (protoVer === 3) {
          try {
            const inner = ctx.compress.brotliDecompress(body);
            unpackBiliPackets(inner, ctx, emit);
          } catch (e) {
            ctx.log("warn", "brotli decompress failed: " + e);
          }
        } else {
          try {
            const msg = JSON.parse(decodeUtf8(body));
            handleBiliCommand(msg, emit);
          } catch (_) {}
        }
      }
      offset += totalLen;
    }
  }

  function handleBiliCommand(msg, emit) {
    const cmd = String(msg.cmd || "");
    if (cmd.startsWith("DANMU_MSG") && Array.isArray(msg.info)) {
      const text = String(msg.info[1] || "");
      const user = Array.isArray(msg.info[2]) ? String(msg.info[2][1] || "") : "";
      const colorNum = Array.isArray(msg.info[0])
        ? Number(msg.info[0][3] || 0xffffff)
        : 0xffffff;
      const color = "#" + colorNum.toString(16).padStart(6, "0");
      const mode = Array.isArray(msg.info[0]) ? Number(msg.info[0][1] || 1) : 1;
      const kind = mode === 5 ? "top" : mode === 4 ? "bottom" : "scroll";

      // Check for Bilibili sticker/emote object in info[0][13]
      const segments = [];
      const sticker = Array.isArray(msg.info[0]) ? msg.info[0][13] : null;
      if (sticker && typeof sticker === "object" && sticker.url) {
        segments.push({
          type: "emote",
          id: String(sticker.emoticon_unique || text || "bili-emote"),
          name: text || "表情",
          url: String(sticker.url).replace(/^http:\/\//, "https://"),
          animated: String(sticker.url).endsWith(".gif"),
          width: Number(sticker.width) || 36,
          height: Number(sticker.height) || 36,
        });
      } else if (text) {
        // Parse inline room emots from info[0][15].extra if present
        let emotsMap = null;
        try {
          const meta15 = Array.isArray(msg.info[0]) ? msg.info[0][15] : null;
          if (meta15 && typeof meta15.extra === "string") {
            const extraJson = JSON.parse(meta15.extra);
            if (extraJson && extraJson.emots && typeof extraJson.emots === "object") {
              emotsMap = extraJson.emots;
            }
          }
        } catch (_) {}

        if (emotsMap && Object.keys(emotsMap).length > 0) {
          const keys = Object.keys(emotsMap).sort((a, b) => b.length - a.length);
          let cursor = 0;
          let buf = "";
          while (cursor < text.length) {
            let matchedKey = null;
            for (const k of keys) {
              if (text.startsWith(k, cursor)) {
                matchedKey = k;
                break;
              }
            }
            if (matchedKey) {
              if (buf) {
                segments.push({ type: "text", text: buf });
                buf = "";
              }
              const e = emotsMap[matchedKey];
              segments.push({
                type: "emote",
                id: String(e.emoticon_unique || matchedKey),
                name: matchedKey,
                url: String(e.url || "").replace(/^http:\/\//, "https://"),
                animated: false,
                width: 24,
                height: 24,
              });
              cursor += matchedKey.length;
            } else {
              buf += text[cursor++];
            }
          }
          if (buf) segments.push({ type: "text", text: buf });
        } else {
          segments.push({ type: "text", text });
        }
      }

      if (segments.length > 0) {
        emit({
          kind,
          sender: user || "B站观众",
          color,
          segments,
          timestampMs: Date.now(),
        });
      }
    } else if (cmd === "SUPER_CHAT_MESSAGE" && msg.data) {
      emit({
        kind: "superchat",
        sender: (msg.data.user_info && msg.data.user_info.uname) || "SC",
        color: msg.data.background_bottom_color || "#E17B24",
        priceLabel: "¥" + (msg.data.price || 0),
        segments: [{ type: "text", text: String(msg.data.message || "") }],
        timestampMs: Date.now(),
      });
    }
  }

  function extractCookiePairs(setCookies, fallbackUrl) {
    const map = new Map();
    if (Array.isArray(setCookies)) {
      for (const raw of setCookies) {
        const first = String(raw).split(";")[0].trim();
        const eq = first.indexOf("=");
        if (eq > 0) {
          const k = first.slice(0, eq).trim();
          const v = first.slice(eq + 1).trim();
          if (k && v) map.set(k, v);
        }
      }
    }
    // Bilibili qrcode/poll also embeds auth tokens in json.data.url query params;
    // fill any missing keys (especially SESSDATA/DedeUserID/bili_jct) from it.
    if (fallbackUrl && typeof fallbackUrl === "string") {
      const qIdx = fallbackUrl.indexOf("?");
      if (qIdx >= 0) {
        const allowedKeys = new Set([
          "DedeUserID",
          "DedeUserID__ckMd5",
          "SESSDATA",
          "bili_jct",
          "buvid3",
          "sid",
        ]);
        const query = fallbackUrl.slice(qIdx + 1);
        for (const part of query.split("&")) {
          const eq = part.indexOf("=");
          if (eq <= 0) continue;
          const k = part.slice(0, eq).trim();
          if (!allowedKeys.has(k) || map.has(k)) continue;
          let v = part.slice(eq + 1).trim();
          try {
            v = decodeURIComponent(v);
          } catch (_) {}
          if (v) map.set(k, v);
        }
      }
    }
    return Array.from(map.entries())
      .map(([k, v]) => `${k}=${v}`)
      .join("; ");
  }

  let cachedBuvid3 = "";
  const b23ResolveCache = {};
  const vodViewCache = {};

  async function ensureBiliVodHeaders(ctx) {
    const h = {
      Referer: "https://www.bilibili.com/",
      Origin: "https://www.bilibili.com",
      "User-Agent": DEFAULT_HEADERS["User-Agent"],
    };
    let cookie = normalizeCookie(ctx.auth.getCookie("bilibili.com"));
    if (!cookie || !/buvid3=[^;\s]+/i.test(cookie)) {
      if (!cachedBuvid3) {
        try {
          const spiResp = await ctx.http.fetch({
            url: "https://api.bilibili.com/x/frontend/finger/spi",
            headers: h,
          });
          const spiJson = JSON.parse(spiResp.bodyText || "{}");
          if (spiJson?.data?.b_3) {
            cachedBuvid3 = String(spiJson.data.b_3);
          }
        } catch (_) {}
      }
      if (cachedBuvid3) {
        cookie = cookie ? `${cookie}; buvid3=${cachedBuvid3}` : `buvid3=${cachedBuvid3}`;
      }
    }
    if (cookie) h.Cookie = cookie;
    return h;
  }

  function parseBiliTargetUrl(urlStr) {
    const liveM = /live\.bilibili\.com\/(?:blanc\/|h5\/|neptune\/)?(\d+)/i.exec(urlStr);
    if (liveM) return liveM[1];
    const vidM =
      /(?:www\.|m\.)?bilibili\.com\/(?:[a-z]{2}(?:-[A-Za-z0-9]+)?\/)?video\/(BV[A-Za-z0-9]+|av\d+)/i.exec(
        urlStr
      );
    if (vidM) {
      const pM = /[?&]p=(\d+)/i.exec(urlStr);
      return `vod:${vidM[1]}${pM ? `:p${pM[1]}` : ""}`;
    }
    const bvidParam = /(?:www\.|m\.)?bilibili\.com\/[^#\s]*[?&]bvid=(BV[A-Za-z0-9]+)/i.exec(urlStr);
    if (bvidParam) {
      const pM = /[?&]p=(\d+)/i.exec(urlStr);
      return `vod:${bvidParam[1]}${pM ? `:p${pM[1]}` : ""}`;
    }
    return null;
  }

  async function resolveB23Short(shortSpec, ctx) {
    if (b23ResolveCache[shortSpec]) return b23ResolveCache[shortSpec];
    const initialUrl = shortSpec.includes("/")
      ? `https://${shortSpec}`
      : `https://b23.tv/${shortSpec}`;
    let currentUrl = initialUrl;
    let lastLoc = "";
    for (let hop = 0; hop < 4; hop++) {
      const resp = await ctx.http.fetch({
        url: currentUrl,
        method: "GET",
        headers: { "User-Agent": DEFAULT_HEADERS["User-Agent"] },
        followRedirects: false,
      });
      const loc = resp.headers["location"] || resp.headers["Location"] || "";
      if (!loc) break;
      lastLoc = loc;
      const parsed = parseBiliTargetUrl(loc);
      if (parsed) {
        b23ResolveCache[shortSpec] = parsed;
        return parsed;
      }
      if (/^https?:\/\//i.test(loc)) {
        currentUrl = loc;
      } else {
        break;
      }
    }
    throw new Error(`无法解析 B站短链: ${initialUrl}${lastLoc ? ` -> ${lastLoc}` : ""}`);
  }

  function parseVodTarget(roomId) {
    // Format: "vod:BV1xxx" or "vod:BV1xxx:p2" or "vod:av12345"
    const rest = roomId.slice(4);
    const parts = rest.split(":");
    const vid = parts[0];
    let page = 1;
    if (parts[1] && /^p(\d+)$/i.test(parts[1])) {
      page = Math.max(1, parseInt(parts[1].slice(1), 10) || 1);
    }
    return { vid, page };
  }

  async function fetchBiliVodView(roomId, ctx) {
    const cached = vodViewCache[roomId];
    if (cached && Date.now() - cached.at < 5000) return cached.data;
    const { vid, page } = parseVodTarget(roomId);
    const headers = await ensureBiliVodHeaders(ctx);
    const query = /^av(\d+)$/i.test(vid)
      ? `aid=${encodeURIComponent(vid.slice(2))}`
      : `bvid=${encodeURIComponent(vid)}`;
    const resp = await ctx.http.fetch({
      url: `https://api.bilibili.com/x/web-interface/view?${query}`,
      headers,
    });
    const json = JSON.parse(resp.bodyText || "{}");
    if (!json || json.code !== 0 || !json.data) {
      throw new Error(`获取 B站视频信息失败: ${json?.message || vid}`);
    }
    const d = json.data;
    const pages = Array.isArray(d.pages) ? d.pages : [];
    const targetPage = pages[page - 1] || pages[0] || {};
    const cid = targetPage.cid || d.cid;
    const result = { d, cid, page, bvid: d.bvid || vid, headers };
    vodViewCache[roomId] = { data: result, at: Date.now() };
    return result;
  }

  async function getBiliVodRoomInfo(roomId, ctx) {
    const { d, page, bvid } = await fetchBiliVodView(roomId, ctx);
    const owner = d.owner || {};
    const pageSuffix = page > 1 ? ` (P${page})` : "";
    return {
      platform: "bilibili",
      roomId: page > 1 ? `vod:${bvid}:p${page}` : `vod:${bvid}`,
      title: `${d.title || bvid}${pageSuffix}`,
      anchorName: owner.name || "B站UP主",
      anchorAvatar: owner.face || null,
      coverUrl: d.pic || null,
      category: d.tname || "B站视频",
      status: "replay",
      viewerCount: typeof d.stat?.view === "number" ? d.stat.view : null,
      url:
        page > 1
          ? `https://www.bilibili.com/video/${bvid}?p=${page}`
          : `https://www.bilibili.com/video/${bvid}`,
    };
  }

  async function getBiliVodStreams(roomId, ctx) {
    const { cid, bvid, headers } = await fetchBiliVodView(roomId, ctx);
    const streamHeaders = {
      Referer: `https://www.bilibili.com/video/${bvid}`,
      Origin: "https://www.bilibili.com",
      "User-Agent": DEFAULT_HEADERS["User-Agent"],
    };
    if (headers.Cookie) streamHeaders.Cookie = headers.Cookie;

    const sources = [];
    // 1. Primary: DASH (1080P/4K video + lossless audio paired via audioUrl)
    try {
      const dashUrl = `https://api.bilibili.com/x/player/playurl?bvid=${encodeURIComponent(
        bvid
      )}&cid=${encodeURIComponent(cid)}&qn=120&fnval=16&fourk=1`;
      const resp = await ctx.http.fetch({ url: dashUrl, headers });
      const json = JSON.parse(resp.bodyText || "{}");
      const data = json?.data;
      const dash = data?.dash;
      if (json?.code === 0 && dash && Array.isArray(dash.video) && dash.video.length > 0) {
        const descMap = {};
        if (Array.isArray(data.accept_quality) && Array.isArray(data.accept_description)) {
          for (let i = 0; i < data.accept_quality.length; i++) {
            descMap[Number(data.accept_quality[i])] = String(data.accept_description[i] || "");
          }
        }
        const audios = Array.isArray(dash.audio) ? dash.audio.slice() : [];
        audios.sort((a, b) => (Number(b.bandwidth) || 0) - (Number(a.bandwidth) || 0));
        const bestAudioUrl =
          audios[0]?.baseUrl || audios[0]?.base_url || audios[0]?.backupUrl?.[0] || undefined;

        // Deduplicate by quality id:
        // - For 4K+ (qid >= 120), prefer HEVC (codecid=12) on Apple Silicon VideoToolbox
        //   (20-25% lower bitrate than 20Mbps Level 5.2 H.264, faster buffering, 0 drops).
        // - For <=1080P, prefer AVC (codecid=7) then HEVC (codecid=12).
        const bestById = new Map();
        for (const v of dash.video) {
          const qid = Number(v.id) || 0;
          const vUrl = v.baseUrl || v.base_url || v.backupUrl?.[0];
          if (!qid || !vUrl) continue;
          const isAvc = Number(v.codecid) === 7;
          const isHevc = Number(v.codecid) === 12;
          const codecPriority =
            qid >= 120
              ? isHevc
                ? 200000000
                : isAvc
                  ? 100000000
                  : 0
              : isAvc
                ? 200000000
                : isHevc
                  ? 100000000
                  : 0;
          const score = codecPriority + (Number(v.bandwidth) || 0);
          const cur = bestById.get(qid);
          if (!cur || score > cur.score) {
            bestById.set(qid, { v, vUrl, score });
          }
        }

        const fallbackLabels = {
          127: "8K 超高清",
          126: "杜比视界",
          125: "HDR 真彩",
          120: "4K 超清",
          116: "1080P60",
          112: "1080P+",
          80: "1080P",
          64: "720P",
          32: "480P",
          16: "360P",
        };
        const sortedIds = Array.from(bestById.keys()).sort((a, b) => b - a);
        for (const qid of sortedIds) {
          const { v, vUrl } = bestById.get(qid);
          const codec = Number(v.codecid) === 12 ? "hevc" : Number(v.codecid) === 13 ? "av1" : "avc";
          const label = (descMap[qid] || fallbackLabels[qid] || `${v.height || qid}P`)
            .replace(/^超清\s*/, "")
            .replace(/^高清\s*/, "")
            .replace(/^清晰\s*/, "")
            .replace(/^流畅\s*/, "");
          sources.push({
            id: `bili-vod-dash-${qid}`,
            label: label || `${v.height || qid}P`,
            quality: qid * 100,
            lineName: "DASH",
            protocol: "dash",
            codec,
            url: vUrl,
            audioUrl: bestAudioUrl,
            headers: streamHeaders,
            requiresLogin: false,
          });
        }
      }
    } catch (e) {
      ctx.log("warn", `Bilibili VOD DASH fetch failed: ${e}`);
    }

    // 2. Fallback: muxed HTML5 MP4 durl
    if (sources.length === 0) {
      try {
        const mp4Url = `https://api.bilibili.com/x/player/playurl?bvid=${encodeURIComponent(
          bvid
        )}&cid=${encodeURIComponent(cid)}&qn=80&fnval=1&platform=html5&high_quality=1`;
        const resp = await ctx.http.fetch({ url: mp4Url, headers });
        const json = JSON.parse(resp.bodyText || "{}");
        const durl = json?.data?.durl;
        if (json?.code === 0 && Array.isArray(durl) && durl[0]?.url) {
          const qn = Number(json.data.quality) || 64;
          sources.push({
            id: `bili-vod-mp4-${qn}`,
            label: qn >= 80 ? "1080P" : qn >= 64 ? "720P" : "480P",
            quality: qn * 100,
            lineName: "MP4",
            protocol: "other",
            codec: "avc",
            url: durl[0].url,
            headers: streamHeaders,
            requiresLogin: false,
          });
        }
      } catch (e) {
        ctx.log("warn", `Bilibili VOD MP4 fallback failed: ${e}`);
      }
    }

    return sources;
  }

  globalThis.__maclivePlugin = {
    id: "com.maclive.plugin.bilibili",

    match(input) {
      const trimmed = String(input || "").trim();
      if (/^\d+$/.test(trimmed)) return trimmed;
      const prefixLive = /^(?:bili|bilibili):(\d+)$/i.exec(trimmed);
      if (prefixLive) return prefixLive[1];
      const prefixVod = /^(?:bili|bilibili):(BV[A-Za-z0-9]+|av\d+)$/i.exec(trimmed);
      if (prefixVod) return `vod:${prefixVod[1]}`;
      const bareBv = /^(BV[A-Za-z0-9]{10,12})$/.exec(trimmed);
      if (bareBv) return `vod:${bareBv[1]}`;
      const direct = parseBiliTargetUrl(trimmed);
      if (direct) return direct;
      const shortM =
        /(?:^|\/\/)(b23\.tv|bili2233\.cn|b22\.top|bili22\.cn|bili23\.cn|bili33\.cn|acg\.tv)\/([A-Za-z0-9_-]+)/i.exec(
          trimmed
        );
      if (shortM) {
        const host = shortM[1].toLowerCase();
        const code = shortM[2];
        if (/^(?:BV[A-Za-z0-9]{10,12}|av\d+)$/i.test(code)) {
          return `vod:${code}`;
        }
        return host === "b23.tv" ? `b23:${code}` : `b23:${host}/${code}`;
      }
      return null;
    },

    async getRoomInfo(roomId, ctx) {
      if (String(roomId).startsWith("b23:")) {
        roomId = await resolveB23Short(String(roomId).slice(4), ctx);
      }
      if (String(roomId).startsWith("vod:")) {
        return getBiliVodRoomInfo(String(roomId), ctx);
      }
      const headers = buildHeaders(ctx);
      const initResp = await ctx.http.fetch({
        url: `https://api.live.bilibili.com/room/v1/Room/room_init?id=${encodeURIComponent(
          roomId
        )}`,
        headers,
      });
      const initJson = JSON.parse(initResp.bodyText);
      const realId = String(
        (initJson && initJson.data && initJson.data.room_id) || roomId
      );

      // Prefer get_info_by_id which includes both room_info and anchor_info.base_info.uname
      try {
        const webResp = await ctx.http.fetch({
          url: `https://api.live.bilibili.com/xlive/web-room/v1/index/getInfoByRoom?room_id=${encodeURIComponent(
            realId
          )}`,
          headers,
        });
        const webJson = JSON.parse(webResp.bodyText);
        if (webJson && webJson.code === 0 && webJson.data && webJson.data.room_info) {
          const ri = webJson.data.room_info;
          const ai = (webJson.data.anchor_info && webJson.data.anchor_info.base_info) || {};
          const liveStatus =
            ri.live_status === 1
              ? "live"
              : ri.live_status === 2
              ? "replay"
              : "offline";
          return {
            platform: "bilibili",
            roomId: String(ri.room_id || realId),
            title: ri.title || `Bilibili Room ${realId}`,
            anchorName: ai.uname || String(ri.uid || realId),
            anchorAvatar: ai.face || null,
            coverUrl: ri.cover || ri.keyframe || null,
            category: ri.area_name || ri.parent_area_name || null,
            status: liveStatus,
            viewerCount: typeof ri.online === "number" ? ri.online : null,
            url: `https://live.bilibili.com/${ri.room_id || realId}`,
          };
        }
      } catch (_) {}

      const infoResp = await ctx.http.fetch({
        url: `https://api.live.bilibili.com/room/v1/Room/get_info?room_id=${encodeURIComponent(
          realId
        )}`,
        headers,
      });
      const infoJson = JSON.parse(infoResp.bodyText);
      const d = (infoJson && infoJson.data) || {};
      const liveStatus =
        d.live_status === 1 ? "live" : d.live_status === 2 ? "replay" : "offline";

      let anchorName = String(d.uid || realId);
      let anchorAvatar = null;
      if (d.uid) {
        try {
          const masterResp = await ctx.http.fetch({
            url: `https://api.live.bilibili.com/live_user/v1/Master/info?uid=${encodeURIComponent(
              d.uid
            )}`,
            headers,
          });
          const masterJson = JSON.parse(masterResp.bodyText);
          if (masterJson && masterJson.data && masterJson.data.info) {
            anchorName = masterJson.data.info.uname || anchorName;
            anchorAvatar = masterJson.data.info.face || null;
          }
        } catch (_) {}
      }

      return {
        platform: "bilibili",
        roomId: realId,
        title: d.title || `Bilibili Room ${realId}`,
        anchorName,
        anchorAvatar,
        coverUrl: d.user_cover || d.keyframe || null,
        category: d.area_name || null,
        status: liveStatus,
        viewerCount: typeof d.online === "number" ? d.online : null,
        url: `https://live.bilibili.com/${realId}`,
      };
    },

    async getStreams(roomId, opts, ctx) {
      if (String(roomId).startsWith("b23:")) {
        roomId = await resolveB23Short(String(roomId).slice(4), ctx);
      }
      if (String(roomId).startsWith("vod:")) {
        return getBiliVodStreams(String(roomId), ctx);
      }
      const headers = buildHeaders(ctx);
      const requestedQn = (opts && opts.preferredQuality) || "10000";
      const fetchForQn = async (qn) => {
        const url = `https://api.live.bilibili.com/xlive/web-room/v2/index/getRoomPlayInfo?room_id=${encodeURIComponent(
          roomId
        )}&protocol=0,1&format=0,1,2&codec=0,1&qn=${qn}&platform=web&ptype=8&dolby=5&panorama=1`;
        const resp = await ctx.http.fetch({ url, headers });
        const json = JSON.parse(resp.bodyText);
        return json && json.data && json.data.playurl_info && json.data.playurl_info.playurl;
      };

      const playurl = await fetchForQn(requestedQn);
      if (!playurl || !Array.isArray(playurl.stream)) {
        return [];
      }

      const qnDescMap = {
        30000: "杜比",
        20000: "4K",
        10000: "原画",
        400: "蓝光",
        250: "超清",
        150: "高清",
        80: "流畅",
      };
      if (Array.isArray(playurl.g_qn_desc)) {
        for (const item of playurl.g_qn_desc) {
          if (item && item.qn && item.desc) {
            qnDescMap[item.qn] = item.desc;
          }
        }
      }

      const cookie = normalizeCookie(ctx.auth.getCookie("bilibili.com"));
      const isLoggedIn = Boolean(cookie && /SESSDATA=[^;\s]+/i.test(cookie));
      const streamHeaders = {
        Referer: "https://live.bilibili.com/",
        "User-Agent": DEFAULT_HEADERS["User-Agent"],
      };
      if (cookie) {
        streamHeaders.Cookie = cookie;
      }

      // Pick the cleanest stream matching `targetQn` (strongly prioritizing an exact
      // current_qn match so fmp4/hevc tiers like 蓝光/原画/4K are never discarded in favor
      // of a fallback flv tier).
      const pickBestFromPlayurl = (pu, targetQn) => {
        if (!pu || !Array.isArray(pu.stream)) return null;
        let best = null;
        let bestScore = -1;
        const acceptQnSet = new Set();
        for (const stream of pu.stream) {
          const protoName = stream.protocol_name === "http_hls" ? "hls" : "flv";
          for (const fmt of stream.format || []) {
            for (const codec of fmt.codec || []) {
              if (Array.isArray(codec.accept_qn)) {
                for (const q of codec.accept_qn) {
                  if (Number(q) > 0) acceptQnSet.add(Number(q));
                }
              }
              const ui = (codec.url_info || [])[0];
              if (!ui || !codec.base_url) continue;
              const curQn = Number(codec.current_qn || 0);
              let score = 0;
              if (targetQn && curQn === targetQn) {
                score += 1000;
              } else if (!targetQn) {
                score += Math.min(curQn, 50000) / 100;
              }
              if (fmt.format_name === "flv") score += 30;
              else if (fmt.format_name === "fmp4") score += 20;
              else if (fmt.format_name === "ts") score += 10;
              if (codec.codec_name === "avc") score += 15;
              else if (codec.codec_name === "hevc") score += 5;
              if (score > bestScore) {
                bestScore = score;
                best = {
                  qn: curQn,
                  protocol: protoName,
                  codec: codec.codec_name || "avc",
                  url: `${ui.host}${codec.base_url}${ui.extra}`,
                };
              }
            }
          }
        }
        return best ? Object.assign(best, { acceptQns: Array.from(acceptQnSet) }) : null;
      };

      const primary = pickBestFromPlayurl(playurl, Number(requestedQn) || 0);
      if (!primary) return [];

      const byQn = new Map();
      byQn.set(primary.qn, {
        id: `bili-qn-${primary.qn}`,
        label: qnDescMap[primary.qn] || `QN ${primary.qn}`,
        quality: primary.qn,
        lineName: null,
        protocol: primary.protocol,
        codec: primary.codec,
        url: primary.url,
        headers: streamHeaders,
        requiresLogin: false,
      });

      const acceptQns = Array.from(
        new Set(primary.acceptQns.length ? primary.acceptQns : [primary.qn])
      ).sort((a, b) => b - a);

      const qnsToFetch = [];
      for (const qn of acceptQns) {
        if (byQn.has(qn)) continue;
        const label = qnDescMap[qn] || `QN ${qn}`;
        if (qn > primary.qn && !isLoggedIn) {
          // Higher tier locked behind Bilibili login when anonymous
          byQn.set(qn, {
            id: `bili-qn-${qn}-locked`,
            label,
            quality: qn,
            lineName: null,
            protocol: "flv",
            codec: "avc",
            url: "",
            headers: streamHeaders,
            requiresLogin: true,
          });
        } else {
          // Fetch all remaining tiers (both higher & lower when logged in, or lower when anonymous)
          qnsToFetch.push(qn);
        }
      }

      if (qnsToFetch.length > 0) {
        await Promise.all(
          qnsToFetch.map(async (qn) => {
            try {
              const subPu = await fetchForQn(String(qn));
              const subBest = pickBestFromPlayurl(subPu, qn);
              if (subBest && subBest.qn === qn) {
                byQn.set(qn, {
                  id: `bili-qn-${qn}`,
                  label: qnDescMap[qn] || `QN ${qn}`,
                  quality: qn,
                  lineName: null,
                  protocol: subBest.protocol,
                  codec: subBest.codec,
                  url: subBest.url,
                  headers: streamHeaders,
                  requiresLogin: false,
                });
              }
            } catch (_) {}
          })
        );
      }

      const result = Array.from(byQn.values()).sort((a, b) => b.quality - a.quality);
      ctx.log(
        "info",
        `Bilibili getStreams room=${roomId} loggedIn=${isLoggedIn} tiers=[${result
          .map((s) => `${s.label}(${s.requiresLogin ? "locked" : s.protocol + "/" + s.codec})`)
          .join(",")}]`
      );
      return result;
    },

    async createDanmakuSession(roomId, emit, ctx) {
      if (String(roomId).startsWith("b23:")) {
        try {
          roomId = await resolveB23Short(String(roomId).slice(4), ctx);
        } catch (_) {}
      }
      if (String(roomId).startsWith("vod:")) {
        return { async close() {} };
      }
      const headers = buildHeaders(ctx);
      let wsUrl = "wss://broadcastlv.chat.bilibili.com:443/sub";
      let token = "";
      let buvid3 = "";
      try {
        const spiResp = await ctx.http.fetch({
          url: "https://api.bilibili.com/x/frontend/finger/spi",
          headers,
        });
        const spiJson = JSON.parse(spiResp.bodyText);
        if (spiJson && spiJson.data && spiJson.data.b_3) {
          buvid3 = String(spiJson.data.b_3);
          if (!headers.Cookie) {
            headers.Cookie = `buvid3=${buvid3}`;
          }
        }
      } catch (e) {
        ctx.log("warn", "finger/spi fetch failed: " + e);
      }

      try {
        const mixinKey = await getWbiMixinKey(ctx, headers);
        const signedQuery = signWbiParams(
          { id: String(roomId), type: "0", web_location: "444.8" },
          mixinKey,
          ctx
        );
        const infoResp = await ctx.http.fetch({
          url: `https://api.live.bilibili.com/xlive/web-room/v1/index/getDanmuInfo?${signedQuery}`,
          headers,
        });
        const infoJson = JSON.parse(infoResp.bodyText);
        ctx.log(
          "info",
          `getDanmuInfo code=${infoJson && infoJson.code} hasToken=${Boolean(
            infoJson && infoJson.data && infoJson.data.token
          )}`
        );
        if (infoJson && infoJson.data) {
          token = infoJson.data.token || "";
          const hosts = infoJson.data.host_list || [];
          if (hosts.length > 0) {
            wsUrl = `wss://${hosts[0].host}:${hosts[0].wss_port || 443}/sub`;
          }
        }
      } catch (e) {
        ctx.log("warn", "getDanmuInfo failed, falling back to default host: " + e);
      }

      ctx.log("info", `connecting Bilibili danmaku WS: ${wsUrl}`);
      const ws = await ctx.ws.connect(wsUrl, {
        Origin: "https://live.bilibili.com",
        "User-Agent": DEFAULT_HEADERS["User-Agent"],
      });

      let uid = 0;
      const cookieStr = ctx.auth.getCookie("bilibili.com") || "";
      const uidMatch = /DedeUserID=(\d+)/.exec(cookieStr);
      if (uidMatch) {
        uid = Number(uidMatch[1]) || 0;
      }

      const authPayload = JSON.stringify({
        uid,
        roomid: Number(roomId),
        protover: 3,
        buvid: buvid3,
        platform: "web",
        type: 2,
        key: token,
      });
      await ws.sendBinary(packBiliPacket(7, encodeUtf8(authPayload)));

      let closed = false;

      (async () => {
        while (!closed) {
          await ctx.sleep(28000);
          if (closed) break;
          try {
            await ws.sendBinary(packBiliPacket(2, encodeUtf8("[object Object]")));
          } catch (_) {
            break;
          }
        }
      })();

      (async () => {
        while (!closed) {
          const msg = await ws.recv();
          if (msg.kind === "closed") {
            ctx.log("warn", "Bilibili danmaku WS closed");
            break;
          }
          if (msg.kind === "binary") {
            unpackBiliPackets(msg.data, ctx, emit);
          }
        }
      })();

      return {
        async close() {
          closed = true;
          await ws.close();
        },
      };
    },

    async sendMessage(roomId, content, ctx) {
      const cookie = ctx.auth.getCookie("bilibili.com") || "";
      const csrfMatch = /bili_jct=([^;]+)/.exec(cookie);
      if (!cookie || !csrfMatch) {
        throw new Error("发送 B站弹幕请先在设置中扫码登录 B站账号");
      }
      const csrf = csrfMatch[1].trim();
      const rnd = Math.floor(Date.now() / 1000);
      const body =
        `bubble=0&msg=${encodeURIComponent(String(content))}&color=16777215&mode=1&fontsize=25` +
        `&rnd=${rnd}&roomid=${encodeURIComponent(String(roomId))}&csrf=${encodeURIComponent(
          csrf
        )}&csrf_token=${encodeURIComponent(csrf)}`;
      const headers = buildHeaders(ctx);
      headers["Content-Type"] = "application/x-www-form-urlencoded";
      const resp = await ctx.http.fetch({
        url: "https://api.live.bilibili.com/msg/send",
        method: "POST",
        headers,
        body,
      });
      const json = JSON.parse(resp.bodyText);
      if (!json || json.code !== 0) {
        throw new Error(`发送失败: ${(json && (json.message || json.msg)) || resp.status}`);
      }
    },

    loginFlow: {
      type: "qr_code",
      async start(ctx) {
        const resp = await ctx.http.fetch({
          url: "https://passport.bilibili.com/x/passport-login/web/qrcode/generate",
          headers: DEFAULT_HEADERS,
        });
        const json = JSON.parse(resp.bodyText);
        if (!json || json.code !== 0 || !json.data) {
          throw new Error("failed to generate Bilibili QR code");
        }
        return {
          sessionId: String(json.data.qrcode_key),
          qrUrl: String(json.data.url),
          hint: "请使用哔哩哔哩 App 扫码登录，解锁 1080p 原画与完整弹幕昵称",
        };
      },
      async poll(sessionId, ctx) {
        const resp = await ctx.http.fetch({
          url: `https://passport.bilibili.com/x/passport-login/web/qrcode/poll?qrcode_key=${encodeURIComponent(
            sessionId
          )}`,
          headers: DEFAULT_HEADERS,
        });
        const json = JSON.parse(resp.bodyText);
        const code = json && json.data ? json.data.code : -1;
        if (code === 0) {
          const cookie = extractCookiePairs(
            resp.setCookies,
            json && json.data ? json.data.url : ""
          );
          return {
            state: "confirmed",
            message: "B站登录成功，已保存本地安全凭据",
            domain: "bilibili.com",
            cookie,
          };
        } else if (code === 86090) {
          return { state: "scanned", message: "已扫码，请在手机上点击确认" };
        } else if (code === 86038) {
          return { state: "expired", message: "二维码已过期，请重新生成" };
        }
        return { state: "pending", message: "等待扫码..." };
      },
    },

    async getHotRooms(limit, ctx) {
      const pageSize = Math.max(1, Math.min(30, Number(limit) || 12));
      const resp = await ctx.http.fetch({
        url: `https://api.live.bilibili.com/room/v3/area/getRoomList?platform=web&sort_type=online&page=1&page_size=${pageSize}`,
        headers: buildHeaders(ctx),
      });
      const json = JSON.parse(resp.bodyText);
      const list = (json && json.data && Array.isArray(json.data.list) && json.data.list) || [];
      return list.slice(0, pageSize).map((item) => {
        const rid = String(item.roomid || "");
        return {
          platform: "bilibili",
          roomId: rid,
          title: String(item.title || `B站直播间 ${rid}`),
          anchorName: String(item.uname || rid),
          anchorAvatar: item.face || null,
          coverUrl: item.cover || item.system_cover || null,
          category: item.area_name || item.parent_name || null,
          status: "live",
          viewerCount: typeof item.online === "number" ? item.online : null,
          url: `https://live.bilibili.com/${rid}`,
        };
      });
    },
  };
})();
