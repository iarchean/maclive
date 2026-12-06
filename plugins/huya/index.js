// Huya Live official plugin: profileRoom API + regenerated wsSecret anti-code (FLV/HLS, AVC/HEVC, multi-CDN)
// + Tars-over-WebSocket danmaku + hot room list.
(function () {
  const PC_UA =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
  // Huya's desktop client SDK UA: the CDN accepts self-signed anti-codes for this client type.
  const STREAM_UA = "HYSDK(Windows, 30000002)_APP(pc_exe&7030003&official)_SDK(trans&2.29.0.5493)";
  const DANMAKU_WS = "wss://cdnws.api.huya.com";
  // WebSocketCommand{iCmdType=EWSCmd_HeartBeat, vData=[]}, pre-encoded.
  const HEARTBEAT = [0x00, 0x14, 0x1d, 0x00, 0x0c, 0x2c, 0x36, 0x00, 0x4c];

  const CDN_NAMES = {
    AL: "阿里云",
    TX: "腾讯云",
    HW: "华为云",
    HS: "火山引擎",
    WS: "网宿",
    BD: "百度云",
  };

  // ---------- small helpers (QuickJS has no atob / URLSearchParams / TextDecoder) ----------

  function parseQuery(qs) {
    const out = {};
    for (const part of String(qs || "").split("&")) {
      if (!part) continue;
      const eq = part.indexOf("=");
      const k = eq >= 0 ? part.slice(0, eq) : part;
      const v = eq >= 0 ? part.slice(eq + 1) : "";
      try {
        out[decodeURIComponent(k)] = decodeURIComponent(v.replace(/\+/g, " "));
      } catch (_) {
        out[k] = v;
      }
    }
    return out;
  }

  function buildQuery(obj) {
    return Object.keys(obj)
      .filter((k) => obj[k] !== undefined && obj[k] !== null && obj[k] !== "")
      .map((k) => `${encodeURIComponent(k)}=${encodeURIComponent(String(obj[k]))}`)
      .join("&");
  }

  const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  function base64DecodeToString(s) {
    const clean = String(s).replace(/[^A-Za-z0-9+/]/g, "");
    const bytes = [];
    let buf = 0;
    let bits = 0;
    for (const ch of clean) {
      buf = (buf << 6) | B64.indexOf(ch);
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        bytes.push((buf >> bits) & 0xff);
      }
    }
    return decodeUtf8(bytes);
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
        bytes.push(0xf0 | (cp >> 18), 0x80 | ((cp >> 12) & 0x3f), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
      } else {
        bytes.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 0x3f), 0x80 | (c & 0x3f));
      }
    }
    return bytes;
  }

  function decodeUtf8(bytes) {
    let out = "";
    let i = 0;
    while (i < bytes.length) {
      const b0 = bytes[i++];
      if (b0 < 0x80) {
        out += String.fromCharCode(b0);
      } else if ((b0 & 0xe0) === 0xc0 && i < bytes.length) {
        out += String.fromCharCode(((b0 & 0x1f) << 6) | (bytes[i++] & 0x3f));
      } else if ((b0 & 0xf0) === 0xe0 && i + 1 < bytes.length) {
        const b1 = bytes[i++];
        const b2 = bytes[i++];
        out += String.fromCharCode(((b0 & 0x0f) << 12) | ((b1 & 0x3f) << 6) | (b2 & 0x3f));
      } else if ((b0 & 0xf8) === 0xf0 && i + 2 < bytes.length) {
        const b1 = bytes[i++];
        const b2 = bytes[i++];
        const b3 = bytes[i++];
        const cp = (((b0 & 0x07) << 18) | ((b1 & 0x3f) << 12) | ((b2 & 0x3f) << 6) | (b3 & 0x3f)) - 0x10000;
        out += String.fromCharCode(0xd800 | (cp >> 10), 0xdc00 | (cp & 0x3ff));
      }
    }
    return out;
  }

  function toHttps(u) {
    return String(u || "").replace(/^http:\/\//i, "https://");
  }

  // ---------- Tars (JCE) minimal codec ----------

  class TarsWriter {
    constructor() {
      this.bytes = [];
    }
    head(tag, type) {
      if (tag < 15) {
        this.bytes.push((tag << 4) | type);
      } else {
        this.bytes.push(0xf0 | type, tag);
      }
    }
    int(tag, n) {
      n = Number(n) || 0;
      if (n === 0) {
        this.head(tag, 12);
      } else if (n >= -128 && n <= 127) {
        this.head(tag, 0);
        this.bytes.push(n & 0xff);
      } else if (n >= -32768 && n <= 32767) {
        this.head(tag, 1);
        this.bytes.push((n >> 8) & 0xff, n & 0xff);
      } else if (n >= -2147483648 && n <= 2147483647) {
        this.head(tag, 2);
        this.bytes.push((n >>> 24) & 0xff, (n >>> 16) & 0xff, (n >>> 8) & 0xff, n & 0xff);
      } else {
        this.head(tag, 3);
        const hi = Math.floor(n / 4294967296);
        const lo = n - hi * 4294967296;
        this.bytes.push(
          (hi >>> 24) & 0xff, (hi >>> 16) & 0xff, (hi >>> 8) & 0xff, hi & 0xff,
          (lo >>> 24) & 0xff, (lo >>> 16) & 0xff, (lo >>> 8) & 0xff, lo & 0xff
        );
      }
    }
    bool(tag, b) {
      this.int(tag, b ? 1 : 0);
    }
    string(tag, s) {
      const b = encodeUtf8(String(s || ""));
      if (b.length <= 255) {
        this.head(tag, 6);
        this.bytes.push(b.length);
      } else {
        this.head(tag, 7);
        const n = b.length;
        this.bytes.push((n >>> 24) & 0xff, (n >>> 16) & 0xff, (n >>> 8) & 0xff, n & 0xff);
      }
      for (const x of b) this.bytes.push(x);
    }
    byteList(tag, arr) {
      this.head(tag, 13);
      this.head(0, 0);
      this.int(0, arr.length);
      for (const x of arr) this.bytes.push(x);
    }
    list(tag, items, writeItem) {
      this.head(tag, 9);
      this.int(0, items.length);
      for (const it of items) writeItem(this, it);
    }
    toBytes() {
      return new Uint8Array(this.bytes);
    }
  }

  // Decodes a Tars field sequence into { tag: value }. Structs become nested objects,
  // simple byte lists become plain arrays of bytes, lists become arrays.
  class TarsReader {
    constructor(bytes) {
      this.b = bytes;
      this.p = 0;
    }
    readHead() {
      const x = this.b[this.p++];
      const type = x & 0x0f;
      let tag = x >> 4;
      if (tag === 15) tag = this.b[this.p++];
      return { tag, type };
    }
    readUInt(n) {
      let v = 0;
      for (let i = 0; i < n; i++) v = v * 256 + this.b[this.p++];
      return v;
    }
    readSigned(n) {
      const v = this.readUInt(n);
      const max = Math.pow(2, 8 * n);
      return v >= max / 2 ? v - max : v;
    }
    readValue(type) {
      switch (type) {
        case 0: return this.readSigned(1);
        case 1: return this.readSigned(2);
        case 2: return this.readSigned(4);
        case 3: return this.readSigned(8);
        case 4: this.p += 4; return 0;
        case 5: this.p += 8; return 0;
        case 6: {
          const n = this.b[this.p++];
          const s = decodeUtf8(this.b.slice(this.p, this.p + n));
          this.p += n;
          return s;
        }
        case 7: {
          const n = this.readUInt(4);
          const s = decodeUtf8(this.b.slice(this.p, this.p + n));
          this.p += n;
          return s;
        }
        case 8: {
          const n = this.readField().value;
          const m = [];
          for (let i = 0; i < n; i++) {
            const k = this.readField().value;
            const v = this.readField().value;
            m.push([k, v]);
          }
          return m;
        }
        case 9: {
          const n = this.readField().value;
          const arr = [];
          for (let i = 0; i < n; i++) arr.push(this.readField().value);
          return arr;
        }
        case 10: return this.readStruct(true);
        case 11: return null;
        case 12: return 0;
        case 13: {
          this.readHead();
          const n = this.readField().value;
          const out = Array.from(this.b.slice(this.p, this.p + n));
          this.p += n;
          return out;
        }
        default:
          throw new Error(`tars: unknown type ${type}`);
      }
    }
    readField() {
      const h = this.readHead();
      return { tag: h.tag, type: h.type, value: this.readValue(h.type) };
    }
    readStruct(nested) {
      const obj = {};
      while (this.p < this.b.length) {
        const f = this.readField();
        if (f.type === 11) {
          if (nested) break;
          continue;
        }
        obj[f.tag] = f.value;
      }
      return obj;
    }
  }

  function decodeTars(bytes) {
    try {
      return new TarsReader(bytes).readStruct(false);
    } catch (_) {
      return null;
    }
  }

  // ---------- Huya API ----------

  function apiHeaders(ctx) {
    const h = { "User-Agent": PC_UA, Referer: "https://www.huya.com/" };
    const cookie = ctx.auth.getCookie("huya.com");
    if (cookie) h.Cookie = String(cookie).replace(/^cookie\s*:/i, "").trim();
    return h;
  }

  async function resolveRoomNumber(roomId, ctx) {
    const rid = String(roomId);
    if (/^\d+$/.test(rid)) return rid;
    // Vanity host (e.g. huya.com/lpl): read profileRoom from the room page.
    const resp = await ctx.http.fetch({
      url: `https://www.huya.com/${encodeURIComponent(rid)}`,
      headers: apiHeaders(ctx),
    });
    const m = /"profileRoom"\s*:\s*"?(\d+)/.exec(resp.bodyText || "");
    if (!m || m[1] === "0") throw new Error(`虎牙房间不存在: ${rid}`);
    return m[1];
  }

  async function fetchProfileRoom(roomId, ctx) {
    const rid = await resolveRoomNumber(roomId, ctx);
    const resp = await ctx.http.fetch({
      url: `https://mp.huya.com/cache.php?m=Live&do=profileRoom&roomid=${rid}`,
      headers: apiHeaders(ctx),
    });
    const json = JSON.parse(resp.bodyText);
    if (!json || json.status !== 200 || !json.data || typeof json.data !== "object") {
      throw new Error(`虎牙房间信息获取失败: ${(json && json.message) || resp.status}`);
    }
    return { rid, data: json.data };
  }

  function roomInfoFromProfile(rid, d) {
    const live = d.liveData || {};
    const prof = d.profileInfo || {};
    const st = String(d.realLiveStatus || d.liveStatus || "").toUpperCase();
    const status = st === "ON" ? "live" : st === "REPLAY" ? "replay" : st === "OFF" ? "offline" : "unknown";
    const realRid = String(prof.profileRoom || live.profileRoom || rid);
    return {
      platform: "huya",
      roomId: realRid,
      title: String(live.introduction || live.roomName || `虎牙房间 ${realRid}`),
      anchorName: String(prof.nick || live.nick || realRid),
      anchorAvatar: prof.avatar180 || live.avatar180 || null,
      coverUrl: live.screenshot || null,
      category: live.gameFullName || null,
      status,
      viewerCount: Number(live.userCount || live.totalCount) || null,
      url: `https://www.huya.com/${realRid}`,
    };
  }

  // Huya serves a short-lived anti-code with the room profile; the CDN rejects it after a few
  // hundred KB unless we re-sign it ourselves with a random client uid (same as Huya's PC client).
  function signAntiCode(antiCode, streamName, ctx) {
    const q = parseQuery(antiCode);
    if (!q.fm) return null;
    const ctype = "tars_mp";
    const t = "102";
    const uid = 1400000000000 + Math.floor(Math.random() * 99999999999);
    const now = Date.now();
    const seqid = uid + now;
    const wsTime = Math.floor(now / 1000 + 21600).toString(16);
    const prefix = base64DecodeToString(q.fm).split("_")[0];
    const hash = ctx.crypto.md5Hex(`${seqid}|${ctype}|${t}`);
    const wsSecret = ctx.crypto.md5Hex(`${prefix}_${uid}_${streamName}_${hash}_${wsTime}`);
    return {
      wsSecret,
      wsTime,
      seqid,
      ctype,
      ver: "1",
      fs: q.fs || "bgct",
      t,
      u: uid,
      uuid: Math.floor((now % 1e10) * 1e3 + Math.random() * 1e3) % 4294967295,
      sdk_sid: now,
    };
  }

  function buildStreams(d, opts, ctx) {
    const stream = d.stream || {};
    const live = d.liveData || {};
    const lines = Array.isArray(stream.baseSteamInfoList) ? stream.baseSteamInfoList : [];
    if (lines.length === 0) return [];

    // Tier list: bitRateInfo (includes 原画/蓝光 tiers) falls back to stream.flv.rateArray.
    let tiers = [];
    try {
      tiers = typeof live.bitRateInfo === "string" ? JSON.parse(live.bitRateInfo) : live.bitRateInfo || [];
    } catch (_) {}
    if (!Array.isArray(tiers) || tiers.length === 0) {
      tiers = (stream.flv && stream.flv.rateArray) || [];
    }
    if (!Array.isArray(tiers) || tiers.length === 0) {
      tiers = [{ sDisplayName: "原画", iBitRate: 0, iHEVCBitRate: -1 }];
    }

    const optCodec = opts && opts.preferredCodec && opts.preferredCodec !== "auto" ? opts.preferredCodec : null;
    const wantHevc = (optCodec || String(ctx.config.get("prefer_codec") || "avc").trim().toLowerCase()) === "hevc";
    const wantHls = opts && opts.preferredProtocol === "hls";
    const maxBit = Number(live.bitRate) || 0;

    // Sort CDN lines by Huya's own PC priority (higher first), skip duplicates.
    const seen = new Set();
    const sortedLines = lines
      .filter((l) => l && l.sStreamName && (l.sFlvUrl || l.sHlsUrl))
      .sort((a, b) => (Number(b.iPCPriorityRate) || 0) - (Number(a.iPCPriorityRate) || 0))
      .filter((l) => {
        const key = `${l.sCdnType}|${l.sStreamName}`;
        if (seen.has(key)) return false;
        seen.add(key);
        return true;
      });

    const headers = { "User-Agent": STREAM_UA };
    const sources = [];
    // Keep top CDN line for every tier + up to 2 backup CDN lines for the highest tier
    // so the player quality selector stays concise while still offering CDN failover.
    for (let ti = 0; ti < tiers.length; ti++) {
      const tier = tiers[ti];
      const bit = Number(tier.iBitRate) || 0;
      const quality = bit > 0 ? bit : Math.max(maxBit, 10000) + 1;
      const hevcOk = Number(tier.iHEVCBitRate) > 0;
      const codec = wantHevc && hevcOk ? "hevc" : "avc";
      const linesForTier = ti === 0 ? sortedLines.slice(0, 3) : sortedLines.slice(0, 1);
      for (const line of linesForTier) {
        const useHls = (wantHls || !line.sFlvUrl) && line.sHlsUrl;
        const base = useHls ? line.sHlsUrl : line.sFlvUrl;
        const suffix = useHls ? line.sHlsUrlSuffix || "m3u8" : line.sFlvUrlSuffix || "flv";
        const anti = useHls ? line.sHlsAntiCode : line.sFlvAntiCode;
        const params = signAntiCode(anti, line.sStreamName, ctx);
        if (!params) continue;
        params.codec = codec === "hevc" ? "265" : "264";
        if (bit > 0) params.ratio = bit;
        const cdn = String(line.sCdnType || "");
        sources.push({
          id: `huya-${cdn}-${bit}-${codec}`,
          label: String(tier.sDisplayName || (bit > 0 ? `${bit}K` : "原画")),
          quality,
          lineName: CDN_NAMES[cdn] ? `${CDN_NAMES[cdn]} (${cdn})` : cdn || "默认线路",
          protocol: useHls ? "hls" : "flv",
          codec,
          url: `${toHttps(base)}/${line.sStreamName}.${suffix}?${buildQuery(params)}`,
          headers,
        });
      }
    }
    sources.sort((a, b) => b.quality - a.quality);
    return sources;
  }

  // ---------- danmaku ----------

  function colorHex(n) {
    const v = Number(n);
    if (!Number.isFinite(v) || v <= 0 || v === 0xffffff) return "#FFFFFF";
    return "#" + (v & 0xffffff).toString(16).padStart(6, "0").toUpperCase();
  }

  function handlePush(uri, msgBytes, emit) {
    if (uri !== 1400) return; // MessageNotice (chat)
    const m = decodeTars(msgBytes);
    if (!m) return;
    const sender = (m[0] && m[0][2]) || "虎牙观众";
    const content = typeof m[3] === "string" ? m[3] : "";
    if (!content) return;
    const fmt = m[6] || {};
    emit({
      kind: "scroll",
      sender: String(sender),
      color: colorHex(fmt[0]),
      segments: [{ type: "text", text: content }],
      timestampMs: Date.now(),
    });
  }

  function handleFrame(bytes, emit) {
    const cmd = decodeTars(bytes);
    if (!cmd) return;
    const type = cmd[0];
    const data = cmd[1];
    if (!Array.isArray(data)) return;
    if (type === 7) {
      // EWSCmdS2C_MsgPushReq -> WSPushMessage{ePushType, iUri, sMsg}
      const push = decodeTars(data);
      if (push && Array.isArray(push[2])) handlePush(Number(push[1]), push[2], emit);
    } else if (type === 22) {
      // EWSCmdS2C_MsgPushReq_V2 -> WSPushMessage_V2{sGroupId, vMsgItem<WSMsgItem{iUri, sMsg}>}
      const push = decodeTars(data);
      const items = (push && Array.isArray(push[1]) && push[1]) || [];
      for (const it of items) {
        if (it && Array.isArray(it[1])) handlePush(Number(it[0]), it[1], emit);
      }
    }
  }

  globalThis.__maclivePlugin = {
    id: "com.maclive.plugin.huya",

    match(input) {
      const s = String(input || "").trim();
      const pref = /^huya:([A-Za-z0-9_-]+)$/i.exec(s);
      if (pref) return pref[1];
      const share = /(?:^|\/\/)liveshare\.huya\.com\/iframe\/([A-Za-z0-9_-]+)/i.exec(s);
      if (share) return share[1];
      const m =
        /^(?:https?:\/\/)?(?:www\.|m\.)?huya\.com\/([A-Za-z0-9_-]+)\/?(?:[?#].*)?$/i.exec(s);
      if (m) {
        const reserved = /^(g|l|video|cache|index|search|myfollow|e|info|act|download)$/i;
        if (!reserved.test(m[1])) return m[1];
      }
      return null;
    },

    async getRoomInfo(roomId, ctx) {
      const { rid, data } = await fetchProfileRoom(roomId, ctx);
      return roomInfoFromProfile(rid, data);
    },

    async getStreams(roomId, opts, ctx) {
      const { data } = await fetchProfileRoom(roomId, ctx);
      const st = String(data.realLiveStatus || data.liveStatus || "").toUpperCase();
      if (st !== "ON") return [];
      const sources = buildStreams(data, opts || {}, ctx);
      ctx.log("info", `Huya getStreams room=${roomId} sources=${sources.length}`);
      return sources;
    },

    async resolve(roomId, ctx, opts) {
      const { rid, data } = await fetchProfileRoom(roomId, ctx);
      const room = roomInfoFromProfile(rid, data);
      const streams = room.status === "live" ? buildStreams(data, opts || {}, ctx) : [];
      ctx.log("info", `Huya resolve room=${room.roomId} status=${room.status} sources=${streams.length}`);
      return { room, streams };
    },

    async createDanmakuSession(roomId, emit, ctx) {
      const { data } = await fetchProfileRoom(roomId, ctx);
      const line = ((data.stream && data.stream.baseSteamInfoList) || [])[0] || {};
      const prof = data.profileInfo || {};
      const live = data.liveData || {};
      const yyid = Number(prof.yyid || live.yyid) || 0;
      const tid = Number(line.lChannelId || data.chTopId || live.channel) || 0;
      const sid = Number(line.lSubChannelId || data.subChId || live.liveChannel) || 0;
      const presenterUid = Number(line.lPresenterUid || prof.uid || live.uid) || 0;

      const ws = await ctx.ws.connect(DANMAKU_WS, { Origin: "https://www.huya.com", "User-Agent": PC_UA });

      // Legacy join: WSUserInfo{lUid=yyid, bAnonymous, sGuid, sToken, lTid, lSid, lGroupId, lGroupType}
      const user = new TarsWriter();
      user.int(0, yyid);
      user.bool(1, true);
      user.string(2, "");
      user.string(3, "");
      user.int(4, tid);
      user.int(5, sid);
      user.int(6, 0);
      user.int(7, 0);
      const join = new TarsWriter();
      join.int(0, 1);
      join.byteList(1, user.bytes);
      await ws.sendBinary(join.toBytes());

      // Group register: WSRegisterGroupReq{vGroupId=["live:<uid>","chat:<uid>"], sToken}
      if (presenterUid) {
        const reg = new TarsWriter();
        reg.list(0, [`live:${presenterUid}`, `chat:${presenterUid}`], (w, g) => w.string(0, g));
        reg.string(1, "");
        const cmd = new TarsWriter();
        cmd.int(0, 16);
        cmd.byteList(1, reg.bytes);
        await ws.sendBinary(cmd.toBytes());
      }
      ctx.log("info", `connected Huya danmaku yyid=${yyid} tid=${tid} sid=${sid} uid=${presenterUid}`);

      let closed = false;
      (async () => {
        while (!closed) {
          await ctx.sleep(60000);
          if (closed) break;
          try {
            await ws.sendBinary(HEARTBEAT);
          } catch (_) {
            break;
          }
        }
      })();

      (async () => {
        while (!closed) {
          const msg = await ws.recv();
          if (msg.kind === "closed") {
            ctx.log("warn", "Huya danmaku WS closed");
            break;
          }
          if (msg.kind !== "binary") continue;
          try {
            handleFrame(msg.data, emit);
          } catch (e) {
            ctx.log("debug", "Huya danmaku decode error: " + e);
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

    async getHotRooms(limit, ctx) {
      const n = Math.max(1, Math.min(60, Number(limit) || 12));
      const resp = await ctx.http.fetch({
        url: "https://www.huya.com/cache.php?m=LiveList&do=getLiveListByPage&tagAll=0&page=1",
        headers: apiHeaders(ctx),
      });
      const json = JSON.parse(resp.bodyText);
      const list = (json && json.data && Array.isArray(json.data.datas) && json.data.datas) || [];
      return list.slice(0, n).map((it) => {
        const rid = String(it.profileRoom || it.privateHost || "");
        return {
          platform: "huya",
          roomId: rid,
          title: String(it.introduction || it.roomName || `虎牙房间 ${rid}`),
          anchorName: String(it.nick || rid),
          anchorAvatar: it.avatar180 || null,
          coverUrl: it.screenshot || null,
          category: it.gameFullName || null,
          status: "live",
          viewerCount: Number(it.totalCount) || null,
          url: `https://www.huya.com/${rid}`,
        };
      });
    },
  };
})();
