// Douyu Live official plugin (Phase 2 V1.0: Dynamic QuickJS ub98484234 Signing + Multi-CDN + STT WebSocket Danmaku)
(function () {
  const USER_AGENT =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
  const DEFAULT_DID = "10000000000000000000000000001501";

  const DOUYU_COLORS = {
    "1": "#FF2E2E",
    "2": "#1E87F0",
    "3": "#7AC84B",
    "4": "#FF7F00",
    "5": "#9B39F4",
    "6": "#FF69B4",
  };

  function normalizeCookie(raw) {
    if (!raw) return "";
    let s = String(raw).replace(/[\r\n]+/g, " ").trim();
    if (/^cookie\s*:/i.test(s)) {
      s = s.replace(/^cookie\s*:/i, "").trim();
    }
    return s;
  }

  function mergeSetCookies(cookieMap, setCookies) {
    if (!Array.isArray(setCookies)) return;
    for (const raw of setCookies) {
      const first = String(raw).split(";")[0].trim();
      const eq = first.indexOf("=");
      if (eq > 0) {
        const k = first.slice(0, eq).trim();
        const v = first.slice(eq + 1).trim();
        if (k && v && v !== "deleted") {
          cookieMap.set(k, v);
        }
      }
    }
  }

  function serializeCookies(cookieMap) {
    return Array.from(cookieMap.entries())
      .map(([k, v]) => `${k}=${v}`)
      .join("; ");
  }

  function extractDidFromCookie(cookie) {
    const m = /(?:^|;\s*)dy_did=([^;\s]+)/i.exec(cookie || "");
    return m && m[1] ? m[1] : DEFAULT_DID;
  }

  function resolveUrl(baseUrl, target) {
    if (!target) return "";
    const t = String(target).trim();
    if (/^https?:\/\//i.test(t)) return t;
    if (t.startsWith("//")) return "https:" + t;
    const m = /^(https?:\/\/[^/]+)/i.exec(baseUrl || "https://passport.douyu.com");
    const origin = m ? m[1] : "https://passport.douyu.com";
    if (t.startsWith("/")) return origin + t;
    return origin + "/" + t;
  }

  function extractEmbeddedRedirectUrls(bodyText, baseUrl) {
    const out = [];
    if (!bodyText || typeof bodyText !== "string") return out;
    // 1. JSON / JSONP `"url": "..."`
    const jsonUrlRe = /"url"\s*:\s*"((?:https?:|\/\/|\/)[^"]+)"/gi;
    let m;
    while ((m = jsonUrlRe.exec(bodyText)) !== null) {
      const cleaned = m[1].replace(/\\\//g, "/");
      const full = resolveUrl(baseUrl, cleaned);
      if (full && full.includes("douyu.")) out.push(full);
    }
    // 2. HTML <script src="..."> (Douyu cross-domain setCookie scripts)
    const scriptRe = /<script[^>]+src=["']([^"']+douyu\.[^"']+)["']/gi;
    while ((m = scriptRe.exec(bodyText)) !== null) {
      out.push(resolveUrl(baseUrl, m[1]));
    }
    // 3. JS location.href = "..."
    const locRe = /location(?:\.href)?\s*=\s*["']([^"']+douyu\.[^"']+)["']/gi;
    while ((m = locRe.exec(bodyText)) !== null) {
      out.push(resolveUrl(baseUrl, m[1]));
    }
    return Array.from(new Set(out));
  }

  function buildHeaders(ctx) {
    const h = {
      "User-Agent": USER_AGENT,
      Referer: "https://www.douyu.com/",
      Origin: "https://www.douyu.com",
    };
    const cookie = normalizeCookie(ctx.auth.getCookie("douyu.com"));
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

  function packSttPacket(bodyStr) {
    const body = encodeUtf8(bodyStr);
    const packetLen = 4 + 2 + 2 + body.length + 1;
    const totalLen = 4 + packetLen;
    const buf = new Uint8Array(totalLen);
    const dv = new DataView(buf.buffer);
    dv.setUint32(0, packetLen, true);
    dv.setUint32(4, packetLen, true);
    dv.setUint16(8, 689, true); // client -> server
    dv.setUint16(10, 0, true);
    buf.set(body, 12);
    buf[totalLen - 1] = 0;
    return buf;
  }

  function parseSttMessage(raw) {
    const map = {};
    for (const part of raw.split("/")) {
      if (!part) continue;
      const idx = part.indexOf("@=");
      if (idx <= 0) continue;
      const k = part.slice(0, idx).replace(/@S/g, "/").replace(/@A/g, "@");
      const v = part.slice(idx + 2).replace(/@S/g, "/").replace(/@A/g, "@");
      map[k] = v;
    }
    return map;
  }

  function unpackSttFrames(bytes, onMsg) {
    let offset = 0;
    const dv = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    while (offset + 12 <= bytes.length) {
      const len = dv.getUint32(offset, true);
      if (len < 8 || offset + 4 + len > bytes.length) break;
      const bodyEnd = offset + 4 + len;
      let textEnd = bodyEnd;
      if (textEnd > offset + 12 && bytes[textEnd - 1] === 0) {
        textEnd--;
      }
      const text = decodeUtf8(bytes.subarray(offset + 12, textEnd));
      onMsg(parseSttMessage(text));
      offset = bodyEnd;
    }
  }

  /**
   * Executes Douyu's dynamic encryption script (`ub98484234`) directly inside QuickJS
   * using our Rust-hosted MD5 implementation for `CryptoJS.MD5`.
   */
  function computeDouyuSign(encJs, roomId, did, tt, ctx) {
    const cryptoShim = {
      MD5(str) {
        const digest = ctx.crypto.md5Hex(String(str));
        return {
          toString() {
            return digest;
          },
        };
      },
    };
    const wrapped = `
      const CryptoJS = __cryptoShim;
      const window = {};
      const document = {};
      ${encJs}
      if (typeof ub98484234 !== 'function') {
        throw new Error('ub98484234 not defined by Douyu script');
      }
      return ub98484234(__rid, __did, __tt);
    `;
    const fn = new Function("__cryptoShim", "__rid", "__did", "__tt", wrapped);
    return String(fn(cryptoShim, String(roomId), String(did), String(tt)));
  }

  async function fetchRealRoomMeta(roomId, ctx) {
    const resp = await ctx.http.fetch({
      url: `https://www.douyu.com/betard/${encodeURIComponent(roomId)}`,
      headers: buildHeaders(ctx),
    });
    const json = JSON.parse(resp.bodyText);
    return (json && json.room) || json || {};
  }

  globalThis.__maclivePlugin = {
    id: "com.maclive.plugin.douyu",

    match(input) {
      const s = String(input || "").trim();
      const pref = /^douyu:(\d+)$/i.exec(s);
      if (pref) return pref[1];
      const ridParam = /douyu\.com\/[^#\s]*[?&]rid=(\d+)/i.exec(s);
      if (ridParam) return ridParam[1];
      const pathMatch =
        /(?:^|\/\/)(?:www\.|m\.)?douyu\.com\/(?:beta\/|room\/share\/)?(\d+)(?:[/?#]|$)/i.exec(s);
      if (pathMatch) return pathMatch[1];
      return null;
    },

    async getRoomInfo(roomId, ctx) {
      const r = await fetchRealRoomMeta(roomId, ctx);
      const realId = String(r.room_id || roomId);
      const isLive = Number(r.show_status) === 1 && Number(r.videoLoop || 0) === 0;
      const isReplay = Number(r.show_status) === 1 && Number(r.videoLoop || 0) === 1;
      const hot =
        (r.room_biz_all && Number(r.room_biz_all.hot)) || Number(r.online) || null;

      return {
        platform: "douyu",
        roomId: realId,
        title: String(r.room_name || `斗鱼房间 ${realId}`),
        anchorName: String(r.nickname || realId),
        anchorAvatar: r.owner_avatar || null,
        coverUrl: r.room_pic || null,
        category: r.cate2_name || r.second_lvl_name || null,
        status: isLive ? "live" : isReplay ? "replay" : "offline",
        viewerCount: hot,
        url: `https://www.douyu.com/${realId}`,
      };
    },

    async getStreams(roomId, _opts, ctx) {
      const rawCookie = normalizeCookie(ctx.auth.getCookie("douyu.com"));
      const did = extractDidFromCookie(rawCookie);
      const hasAuth = Boolean(rawCookie && /acf_auth=[^;\s]+/i.test(rawCookie));
      const effectiveCookie = rawCookie
        ? /(?:^|;\s*)dy_did=/i.test(rawCookie)
          ? rawCookie
          : `${rawCookie}; dy_did=${did}`
        : `dy_did=${did}`;

      const headers = {
        "User-Agent": USER_AGENT,
        Referer: "https://www.douyu.com/",
        Origin: "https://www.douyu.com",
        Cookie: effectiveCookie,
      };
      const meta = await fetchRealRoomMeta(roomId, ctx);
      const realId = String(meta.room_id || roomId);
      const roomHeaders = Object.assign({}, headers, {
        Referer: `https://www.douyu.com/${realId}`,
        "X-Requested-With": "XMLHttpRequest",
      });

      const encResp = await ctx.http.fetch({
        url: `https://www.douyu.com/swf_api/homeH5Enc?rids=${encodeURIComponent(realId)}`,
        headers: roomHeaders,
      });
      const encJson = JSON.parse(encResp.bodyText);
      const encJs =
        encJson && encJson.data && encJson.data["room" + realId];
      if (!encJs) {
        ctx.log("warn", `Douyu homeH5Enc missing script for room ${realId}`);
        return [];
      }

      const tt = Math.floor(Date.now() / 1000);
      const signedParams = computeDouyuSign(encJs, realId, did, tt, ctx);

      const fetchPlay = async (cdn, rate) => {
        const body = `${signedParams}&cdn=${encodeURIComponent(cdn)}&rate=${rate}&ver=Douyu_223061205&iar=0&ive=0&hevc=0&fa=0`;
        const resp = await ctx.http.fetch({
          url: `https://www.douyu.com/lapi/live/getH5Play/${encodeURIComponent(realId)}`,
          method: "POST",
          headers: Object.assign({}, roomHeaders, {
            "Content-Type": "application/x-www-form-urlencoded",
          }),
          body,
        });
        const json = JSON.parse(resp.bodyText);
        if (!json || json.error !== 0) {
          ctx.log(
            "info",
            `Douyu getH5Play room=${realId} rate=${rate} cdn=${cdn || "auto"} err=${
              json && json.error
            } msg=${json && json.msg}`
          );
          return null;
        }
        return json.data;
      };

      const first = await fetchPlay("", 0);
      if (!first || !first.rtmp_url || !first.rtmp_live) {
        return [];
      }

      const sources = [];
      const streamHeaders = {
        Referer: `https://www.douyu.com/${realId}`,
        "User-Agent": USER_AGENT,
      };
      if (effectiveCookie) {
        streamHeaders.Cookie = effectiveCookie;
      }
      const addSource = (label, quality, cdnName, d, requiresLogin = false) => {
        const fullUrl =
          d && d.rtmp_url && d.rtmp_live ? `${d.rtmp_url}/${d.rtmp_live}` : "";
        if (!requiresLogin && !fullUrl) return;
        const proto = fullUrl.includes(".m3u8") ? "hls" : "flv";
        sources.push({
          id: `douyu-${sources.length + 1}`,
          label,
          quality,
          lineName: cdnName,
          protocol: proto,
          codec: "avc",
          url: fullUrl,
          headers: streamHeaders,
          requiresLogin,
        });
      };

      const curRate = Number(first.rate ?? 0);
      const rates = Array.isArray(first.multirates) ? first.multirates : [];
      const rateIdOf = (r) => {
        if (r && r.rate !== undefined && r.rate !== null) return Number(r.rate);
        if (r && r.type !== undefined && r.type !== null) return Number(r.type);
        return NaN;
      };
      const rateBitOf = (r) => {
        const b = Number((r && r.bit) || 0);
        if (b > 0) return b;
        return rateIdOf(r) === 0 ? 20000 : 4000;
      };
      const curRateObj = rates.find((x) => rateIdOf(x) === curRate);
      const curName = (curRateObj && curRateObj.name) || (curRate === 0 ? "原画" : `清晰度 ${curRate}`);
      const curBit = curRateObj ? rateBitOf(curRateObj) : 10000;
      addSource(curName, curBit, first.rtmp_cdn || "默认线路", first, false);

      // Fetch remaining quality tiers in parallel (retrying with auto CDN if primary CDN misses a rate)
      const otherRates = rates.filter((r) => {
        const id = rateIdOf(r);
        return !Number.isNaN(id) && id !== curRate;
      });
      const fetched = await Promise.all(
        otherRates.map(async (r) => {
          const rRate = rateIdOf(r);
          const label = r.name || `清晰度 ${rRate}`;
          const bit = rateBitOf(r);
          try {
            let alt = await fetchPlay(first.rtmp_cdn || "", rRate);
            if (!alt || !alt.rtmp_url || !alt.rtmp_live || Number(alt.rate) !== rRate) {
              const autoAlt = await fetchPlay("", rRate);
              if (autoAlt && autoAlt.rtmp_url && autoAlt.rtmp_live) {
                alt = autoAlt;
              }
            }
            if (alt && alt.rtmp_url && alt.rtmp_live && Number(alt.rate) === rRate) {
              return {
                label,
                bit,
                cdn: alt.rtmp_cdn || first.rtmp_cdn || "默认线路",
                d: alt,
                locked: false,
              };
            }
          } catch (_) {}
          if (bit > curBit) {
            return { label, bit, cdn: null, d: null, locked: true };
          }
          return null;
        })
      );

      for (const item of fetched) {
        if (!item) continue;
        addSource(item.label, item.bit, item.cdn, item.d, item.locked);
      }

      sources.sort((a, b) => b.quality - a.quality);
      ctx.log(
        "info",
        `Douyu getStreams room=${realId} hasAuth=${hasAuth} curRate=${curRate} tiers=[${sources
          .map((s) => `${s.label}(${s.requiresLogin ? "locked" : s.protocol})`)
          .join(",")}]`
      );
      return sources;
    },

    async createDanmakuSession(roomId, emit, ctx) {
      const meta = await fetchRealRoomMeta(roomId, ctx).catch(() => ({}));
      const realId = String(meta.room_id || roomId);
      const ws = await ctx.ws.connect("wss://danmuproxy.douyu.com:8506/", {
        Origin: "https://www.douyu.com",
        "User-Agent": USER_AGENT,
      });

      await ws.sendBinary(
        packSttPacket(
          `type@=loginreq/roomid@=${realId}/dfl@=/username@=/uid@=/ver@=20190610/aver@=218101901/ct@=0/`
        )
      );
      await ws.sendBinary(packSttPacket(`type@=joingroup/rid@=${realId}/gid@=-9999/`));
      ctx.log("info", `connected Douyu STT danmaku for room ${realId}`);

      let closed = false;

      // 45s mrkl heartbeat
      (async () => {
        while (!closed) {
          await ctx.sleep(45000);
          if (closed) break;
          try {
            await ws.sendBinary(packSttPacket("type@=mrkl/"));
          } catch (_) {
            break;
          }
        }
      })();

      // Recv loop
      (async () => {
        let loggedLogin = false;
        while (!closed) {
          const msg = await ws.recv();
          if (msg.kind === "closed") {
            ctx.log("warn", "Douyu STT WS closed");
            break;
          }
          if (msg.kind !== "binary") continue;
          unpackSttFrames(msg.data, (kv) => {
            if (!loggedLogin && kv.type) {
              loggedLogin = true;
              ctx.log("info", `Douyu STT first frame type=${kv.type}`);
            }
            if (kv.type === "chatmsg" && kv.txt) {
              emit({
                id: kv.cid || undefined,
                kind: "scroll",
                sender: kv.nn || "斗鱼观众",
                color: DOUYU_COLORS[kv.col] || "#FFFFFF",
                segments: [{ type: "text", text: kv.txt }],
                timestampMs: Date.now(),
              });
            }
          });
        }
      })();

      return {
        async close() {
          closed = true;
          await ws.close();
        },
      };
    },

    loginFlow: {
      type: "qr_code",
      async start(ctx) {
        const resp = await ctx.http.fetch({
          url: "https://passport.douyu.com/scan/generateCode",
          method: "POST",
          headers: {
            "User-Agent": USER_AGENT,
            Referer: "https://passport.douyu.com/member/login",
            Origin: "https://passport.douyu.com",
            "Content-Type": "application/x-www-form-urlencoded",
          },
          body: "client_id=1",
        });
        const json = JSON.parse(resp.bodyText);
        if (!json || json.error !== 0 || !json.data || !json.data.code) {
          throw new Error(
            `斗鱼二维码生成失败: ${(json && (json.msg || json.error)) || resp.status}`
          );
        }
        const code = String(json.data.code);
        const qrUrl = String(
          json.data.url || `https://passport.douyu.com/scan/check?code=${encodeURIComponent(code)}`
        );
        return {
          sessionId: code,
          qrUrl,
          hint: "请使用手机斗鱼 App 扫码登录，解锁高清/原画清晰度",
        };
      },
      async poll(sessionId, ctx) {
        const passportHeaders = {
          "User-Agent": USER_AGENT,
          Referer: "https://passport.douyu.com/member/login",
          Origin: "https://passport.douyu.com",
          "X-Requested-With": "XMLHttpRequest",
          Cookie: `dy_did=${DEFAULT_DID}`,
        };
        const resp = await ctx.http.fetch({
          url: `https://passport.douyu.com/lapi/passport/qrcode/check?time=${Date.now()}&code=${encodeURIComponent(
            sessionId
          )}`,
          headers: passportHeaders,
        });
        const json = JSON.parse(resp.bodyText);
        const err = json && typeof json.error === "number" ? json.error : -99;
        if (err === 0) {
          const cookieMap = new Map();
          cookieMap.set("dy_did", DEFAULT_DID);
          mergeSetCookies(cookieMap, resp.setCookies);

          const hasAuthCookie = () =>
            cookieMap.has("acf_auth") || cookieMap.has("acf_uid") || cookieMap.has("acf_stk");

          // Follow the login callback URL (and any 302 or JSONP/HTML follow-up URLs)
          // manually with followRedirects=false so Set-Cookie headers on every hop are preserved.
          const visited = new Set();
          const queue = [];
          const rawUrl = json.data && json.data.url ? String(json.data.url) : "";
          if (rawUrl) {
            const resolved = resolveUrl("https://passport.douyu.com", rawUrl);
            queue.push(resolved);
            if (!resolved.includes("callback=")) {
              const sep = resolved.includes("?") ? "&" : "?";
              queue.push(`${resolved}${sep}callback=appClient_json_callback&_=${Date.now()}`);
            }
          }

          let hops = 0;
          while (queue.length > 0 && hops < 8) {
            const curUrl = queue.shift();
            if (!curUrl || visited.has(curUrl)) continue;
            visited.add(curUrl);
            hops++;

            const hopHeaders = {
              "User-Agent": USER_AGENT,
              Referer: "https://passport.douyu.com/member/login",
              Origin: "https://passport.douyu.com",
              Cookie: serializeCookies(cookieMap),
            };
            try {
              const cbResp = await ctx.http.fetch({
                url: curUrl,
                headers: hopHeaders,
                followRedirects: false,
              });
              mergeSetCookies(cookieMap, cbResp.setCookies);
              ctx.log(
                "info",
                `Douyu QR hop=${hops} status=${cbResp.status} setCookies=${
                  (cbResp.setCookies || []).length
                } keys=[${Array.from(cookieMap.keys()).join(",")}]`
              );
              const loc = cbResp.headers && cbResp.headers.location;
              if (cbResp.status >= 300 && cbResp.status < 400 && loc) {
                const next = resolveUrl(curUrl, loc);
                if (next && !visited.has(next)) {
                  queue.unshift(next);
                }
              } else if (!hasAuthCookie()) {
                for (const u of extractEmbeddedRedirectUrls(cbResp.bodyText, curUrl)) {
                  if (!visited.has(u)) queue.push(u);
                }
              }
              if (hasAuthCookie() && cbResp.status >= 200 && cbResp.status < 300) {
                break;
              }
            } catch (e) {
              ctx.log("warn", "Douyu QR callback hop failed: " + e);
            }
          }

          if (!hasAuthCookie()) {
            ctx.log(
              "warn",
              `Douyu QR confirmed but missing acf_auth; keys=[${Array.from(cookieMap.keys()).join(
                ","
              )}]`
            );
            return {
              state: "expired",
              message: "扫码回调未返回斗鱼认证凭据（acf_auth），请重试或点击「导入 Cookie」",
            };
          }

          const cookie = serializeCookies(cookieMap);
          return {
            state: "confirmed",
            message: "斗鱼登录成功，已保存本地安全凭据",
            domain: "douyu.com",
            cookie,
          };
        } else if (err === -1) {
          return { state: "expired", message: "二维码已过期，请重新生成" };
        } else if (err === 1 || err === 2 || (json.data && json.data.status === 1)) {
          return { state: "scanned", message: "已扫码，请在手机斗鱼 App 上点击确认" };
        }
        return { state: "pending", message: "等待斗鱼 App 扫码..." };
      },
    },

    async getHotRooms(limit, ctx) {
      const n = Math.max(1, Math.min(30, Number(limit) || 12));
      const resp = await ctx.http.fetch({
        url: "https://www.douyu.com/gapi/rkc/directory/mixList/0_0/1",
        headers: buildHeaders(ctx),
      });
      const json = JSON.parse(resp.bodyText);
      const list = (json && json.data && Array.isArray(json.data.rl) && json.data.rl) || [];
      return list.slice(0, n).map((item) => {
        const rid = String(item.rid || "");
        return {
          platform: "douyu",
          roomId: rid,
          title: String(item.rn || `斗鱼房间 ${rid}`),
          anchorName: String(item.nn || rid),
          anchorAvatar: item.av ? `https://apic.douyucdn.cn/upload/${item.av}_small.jpg` : null,
          coverUrl: item.rs16 || item.rs1 || null,
          category: item.c2name || null,
          status: "live",
          viewerCount: typeof item.ol === "number" ? item.ol : null,
          url: `https://www.douyu.com/${rid}`,
        };
      });
    },
  };
})();
