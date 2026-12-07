// YouTube Live official plugin (Phase 2 V1.0: HLS Master Variants + Live Chat Polling + SuperChat + Emotes)
(function () {
  const USER_AGENT =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

  function buildHeaders(ctx) {
    const h = {
      "User-Agent": USER_AGENT,
      "Accept-Language": "en-US,en;q=0.9,zh-CN;q=0.8",
      Origin: "https://www.youtube.com",
      Referer: "https://www.youtube.com/",
    };
    const cookie = ctx.auth.getCookie("youtube.com");
    if (cookie) {
      h.Cookie = cookie;
    }
    return h;
  }

  function extractJsonObjectAfter(html, marker) {
    const idx = html.indexOf(marker);
    if (idx === -1) return null;
    const start = html.indexOf("{", idx + marker.length);
    if (start === -1) return null;
    let depth = 0;
    let inString = false;
    let escape = false;
    for (let i = start; i < html.length; i++) {
      const ch = html[i];
      if (inString) {
        if (escape) {
          escape = false;
        } else if (ch === "\\") {
          escape = true;
        } else if (ch === '"') {
          inString = false;
        }
        continue;
      }
      if (ch === '"') {
        inString = true;
      } else if (ch === "{") {
        depth++;
      } else if (ch === "}") {
        depth--;
        if (depth === 0) {
          try {
            return JSON.parse(html.slice(start, i + 1));
          } catch (_) {
            return null;
          }
        }
      }
    }
    return null;
  }

  function buildWatchUrl(roomId) {
    if (roomId.startsWith("@")) {
      return `https://www.youtube.com/${roomId}/live`;
    }
    if (roomId.startsWith("UC") && roomId.length >= 20) {
      return `https://www.youtube.com/channel/${roomId}/live`;
    }
    return `https://www.youtube.com/watch?v=${encodeURIComponent(roomId)}`;
  }

  const ANDROID_UA =
    "com.google.android.youtube/20.10.38 (Linux; U; Android 14) gzip";
  const ANDROID_VR_UA =
    "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip";

  function parseMasterM3u8(m3u8Text, streamUa) {
    const lines = m3u8Text.split(/\r?\n/);
    const sources = [];
    let pending = null;
    const ua = streamUa || USER_AGENT;
    const isBrowserUa = ua === USER_AGENT;
    for (const raw of lines) {
      const line = raw.trim();
      if (line.startsWith("#EXT-X-STREAM-INF:")) {
        const res = /RESOLUTION=(\d+)x(\d+)/.exec(line);
        const bw = /BANDWIDTH=(\d+)/.exec(line);
        const fps = /FRAME-RATE=([\d.]+)/.exec(line);
        const height = res ? Number(res[2]) : 0;
        const fpsNum = fps ? Math.round(Number(fps[1])) : 0;
        const label =
          height > 0 ? `${height}p${fpsNum >= 50 ? fpsNum : ""}` : "Auto HLS";
        pending = {
          label,
          height,
          bw: bw ? Number(bw[1]) : 0,
        };
      } else if (line && !line.startsWith("#") && pending) {
        const streamHeaders = isBrowserUa
          ? {
              "User-Agent": ua,
              Origin: "https://www.youtube.com",
              Referer: "https://www.youtube.com/",
            }
          : { "User-Agent": ua };
        sources.push({
          id: `yt-${sources.length + 1}`,
          label: pending.label,
          quality: pending.height > 0 ? pending.height * 10 : Math.floor(pending.bw / 1000),
          lineName: "YouTube HLS",
          protocol: "hls",
          codec: "avc",
          url: line,
          headers: streamHeaders,
        });
        pending = null;
      }
    }
    // Sort highest quality first
    sources.sort((a, b) => b.quality - a.quality);
    return sources;
  }

  function runsToSegments(runs) {
    if (!Array.isArray(runs)) return [];
    const segs = [];
    for (const r of runs) {
      if (r.text) {
        segs.push({ type: "text", text: String(r.text) });
      } else if (r.emoji) {
        const em = r.emoji;
        const name =
          (Array.isArray(em.shortcuts) && em.shortcuts[0]) ||
          em.emojiId ||
          "emote";
        const thumbs = (em.image && em.image.thumbnails) || [];
        const thumb = thumbs[thumbs.length - 1];
        if (thumb && thumb.url) {
          segs.push({
            type: "emote",
            id: String(em.emojiId || name),
            name: String(name),
            url: String(thumb.url),
            animated: false,
            width: thumb.width || 24,
            height: thumb.height || 24,
          });
        } else {
          segs.push({ type: "text", text: String(name) });
        }
      }
    }
    return segs;
  }

  function argbIntToHex(n) {
    if (typeof n !== "number") return "#E17B24";
    const rgb = n & 0xffffff;
    return "#" + rgb.toString(16).padStart(6, "0");
  }

  function findChatContinuation(initialData) {
    try {
      const conv =
        initialData.contents.twoColumnWatchNextResults.conversationBar
          .liveChatRenderer;
      if (conv && Array.isArray(conv.continuations)) {
        for (const c of conv.continuations) {
          if (c.reloadContinuationData && c.reloadContinuationData.continuation) {
            return c.reloadContinuationData.continuation;
          }
        }
      }
    } catch (_) {}
    return null;
  }

  globalThis.__maclivePlugin = {
    id: "com.maclive.plugin.youtube",

    match(input) {
      const s = String(input || "").trim();
      const pref = /^(?:yt|youtube):([A-Za-z0-9_@-]{3,})$/i.exec(s);
      if (pref) return pref[1];
      const watch =
        /(?:^|\/\/)(?:www\.|m\.|music\.)?youtube\.com\/watch\?(?:[^#]*&)?v=([A-Za-z0-9_-]{11})/i.exec(
          s
        );
      if (watch) return watch[1];
      const live =
        /(?:^|\/\/)(?:www\.|m\.|music\.)?youtube\.com\/live\/([A-Za-z0-9_-]{11})/i.exec(s);
      if (live) return live[1];
      const shorts =
        /(?:^|\/\/)(?:www\.|m\.)?youtube\.com\/shorts\/([A-Za-z0-9_-]{11})/i.exec(s);
      if (shorts) return shorts[1];
      const embed =
        /(?:^|\/\/)(?:www\.|m\.)?youtube(?:-nocookie)?\.com\/embed\/([A-Za-z0-9_-]{11})/i.exec(s);
      if (embed) return embed[1];
      const short = /(?:^|\/\/)(?:www\.)?youtu\.be\/([A-Za-z0-9_-]{11})/i.exec(s);
      if (short) return short[1];
      const handle =
        /(?:^|\/\/)(?:www\.|m\.)?youtube\.com\/(@[A-Za-z0-9._-]+)(?:\/live)?\/?(?:[?#].*)?$/i.exec(
          s
        );
      if (handle) return handle[1];
      const chan =
        /(?:^|\/\/)(?:www\.|m\.)?youtube\.com\/channel\/(UC[A-Za-z0-9_-]+)(?:\/live)?\/?(?:[?#].*)?$/i.exec(
          s
        );
      if (chan) return chan[1];
      return null;
    },

    async getRoomInfo(roomId, ctx) {
      const url = buildWatchUrl(roomId);
      const resp = await ctx.http.fetch({ url, headers: buildHeaders(ctx) });
      const playerResp =
        extractJsonObjectAfter(resp.bodyText, "var ytInitialPlayerResponse =") ||
        extractJsonObjectAfter(resp.bodyText, "ytInitialPlayerResponse =") ||
        {};
      const vd = playerResp.videoDetails || {};
      const micro =
        (playerResp.microformat && playerResp.microformat.playerMicroformatRenderer) || {};
      const isLive = Boolean(
        vd.isLive ||
          (micro.liveBroadcastDetails && micro.liveBroadcastDetails.isLiveNow)
      );
      const isVod = !isLive && Number(vd.lengthSeconds || 0) > 0;
      const realId = String(vd.videoId || roomId);
      const thumbs = (vd.thumbnail && vd.thumbnail.thumbnails) || [];
      const cover = thumbs.length > 0 ? thumbs[thumbs.length - 1].url : null;

      return {
        platform: "youtube",
        roomId: realId,
        title: String(vd.title || `YouTube ${realId}`),
        anchorName: String(vd.author || roomId),
        coverUrl: cover,
        category: micro.category ? String(micro.category) : isLive ? "Live" : "Video",
        status: isLive ? "live" : isVod ? "replay" : "offline",
        viewerCount: vd.viewCount ? Number(vd.viewCount) || null : null,
        url: `https://www.youtube.com/watch?v=${realId}`,
      };
    },

    async getStreams(roomId, _opts, ctx) {
      const headers = buildHeaders(ctx);
      const url = buildWatchUrl(roomId);
      const resp = await ctx.http.fetch({ url, headers });
      const playerResp =
        extractJsonObjectAfter(resp.bodyText, "var ytInitialPlayerResponse =") ||
        extractJsonObjectAfter(resp.bodyText, "ytInitialPlayerResponse =") ||
        {};

      let hlsUrl =
        playerResp.streamingData && playerResp.streamingData.hlsManifestUrl
          ? String(playerResp.streamingData.hlsManifestUrl)
          : "";
      let vodStreamingData = playerResp.streamingData || null;
      let streamUa = USER_AGENT;

      // Fallback: call Innertube player API.
      // - For Live broadcasts, prefer ANDROID (20.10.38): ANDROID_VR's live HLS segments
      //   hit YouTube's GVS 403 cutoff after ~30-40s, whereas ANDROID stays 200 OK continuously.
      // - For VOD, prefer ANDROID_VR (returns direct 4K/2K/1080p adaptiveFormats + audio without poToken).
      const vd = playerResp.videoDetails || {};
      const micro =
        (playerResp.microformat && playerResp.microformat.playerMicroformatRenderer) || {};
      const isLiveBroadcast = Boolean(
        vd.isLive ||
          (micro.liveBroadcastDetails && micro.liveBroadcastDetails.isLiveNow) ||
          Number(vd.lengthSeconds || 0) === 0
      );
      const videoId =
        (vd && vd.videoId) ||
        (/^[A-Za-z0-9_-]{11}$/.test(roomId) ? roomId : "");
      if (!hlsUrl && videoId) {
        const keyMatch = /"INNERTUBE_API_KEY":"([^"]+)"/.exec(resp.bodyText);
        const visitorMatch = /"VISITOR_DATA":"([^"]+)"/.exec(resp.bodyText);
        const visitorData = visitorMatch ? visitorMatch[1] : "";
        if (keyMatch) {
          const androidCand = {
            name: "ANDROID",
            ua: ANDROID_UA,
            clientId: "3",
            client: {
              clientName: "ANDROID",
              clientVersion: "20.10.38",
              androidSdkVersion: 34,
              osName: "Android",
              osVersion: "14",
              hl: "en",
              gl: "US",
            },
          };
          const androidVrCand = {
            name: "ANDROID_VR",
            ua: ANDROID_VR_UA,
            clientId: "28",
            client: {
              clientName: "ANDROID_VR",
              clientVersion: "1.65.10",
              deviceMake: "Oculus",
              deviceModel: "Quest 3",
              androidSdkVersion: 32,
              osName: "Android",
              osVersion: "12L",
              hl: "en",
              gl: "US",
            },
          };
          const webCand = {
            name: "WEB",
            ua: USER_AGENT,
            clientId: "1",
            client: {
              clientName: "WEB",
              clientVersion: "2.20250311.03.00",
              hl: "en",
              gl: "US",
            },
          };
          const candidates = isLiveBroadcast
            ? [androidCand, androidVrCand, webCand]
            : [androidVrCand, androidCand, webCand];

          for (const cand of candidates) {
            try {
              const reqHeaders = {
                "User-Agent": cand.ua,
                "Content-Type": "application/json",
                Origin: "https://www.youtube.com",
                "X-YouTube-Client-Name": cand.clientId,
                "X-YouTube-Client-Version": cand.client.clientVersion,
              };
              if (visitorData) {
                reqHeaders["X-Goog-Visitor-Id"] = visitorData;
              }
              if (headers.Cookie) {
                reqHeaders.Cookie = headers.Cookie;
              }
              const clientObj = Object.assign(
                {},
                cand.client,
                visitorData ? { visitorData } : {}
              );
              const pResp = await ctx.http.fetch({
                url: `https://www.youtube.com/youtubei/v1/player?key=${encodeURIComponent(
                  keyMatch[1]
                )}&prettyPrint=false`,
                method: "POST",
                headers: reqHeaders,
                body: JSON.stringify({
                  videoId,
                  context: { client: clientObj },
                  contentCheckOk: true,
                  racyCheckOk: true,
                }),
              });
              const pJson = JSON.parse(pResp.bodyText);
              const sd = pJson && pJson.streamingData;
              if (sd && sd.hlsManifestUrl) {
                hlsUrl = String(sd.hlsManifestUrl);
                streamUa = cand.ua;
                ctx.log("info", `YouTube HLS resolved via ${cand.name} for ${videoId}`);
                break;
              } else if (
                sd &&
                ((Array.isArray(sd.adaptiveFormats) && sd.adaptiveFormats.some((f) => f && f.url)) ||
                  (Array.isArray(sd.formats) && sd.formats.some((f) => f && f.url)))
              ) {
                vodStreamingData = sd;
                streamUa = cand.ua;
                ctx.log("info", `YouTube VOD streams resolved via ${cand.name} for ${videoId}`);
                break;
              } else {
                const st = pJson && pJson.playabilityStatus && pJson.playabilityStatus.status;
                const reason = pJson && pJson.playabilityStatus && pJson.playabilityStatus.reason;
                ctx.log(
                  "warn",
                  `YouTube Innertube ${cand.name} returned no streams: status=${st} reason=${reason}`
                );
              }
            } catch (e) {
              ctx.log("warn", `YouTube Innertube ${cand.name} failed: ${e}`);
            }
          }
        }
      }

      if (!hlsUrl && vodStreamingData) {
        const streamHeaders = { "User-Agent": streamUa };
        const adaptive = Array.isArray(vodStreamingData.adaptiveFormats)
          ? vodStreamingData.adaptiveFormats
          : [];
        const muxed = Array.isArray(vodStreamingData.formats)
          ? vodStreamingData.formats
          : [];

        const audioTracks = adaptive
          .filter((f) => f && f.url && String(f.mimeType || "").startsWith("audio/"))
          .sort((a, b) => {
            const aMp4 = String(a.mimeType || "").includes("mp4") ? 1 : 0;
            const bMp4 = String(b.mimeType || "").includes("mp4") ? 1 : 0;
            if (bMp4 !== aMp4) return bMp4 - aMp4;
            return (Number(b.bitrate) || 0) - (Number(a.bitrate) || 0);
          });
        const bestAudioUrl = audioTracks[0] ? String(audioTracks[0].url) : undefined;

        const vodSources = [];
        const byLabel = new Map();
        if (bestAudioUrl) {
          for (const f of adaptive) {
            if (!f || !f.url || !String(f.mimeType || "").startsWith("video/")) continue;
            const height = Number(f.height) || 0;
            const fps = Number(f.fps) || 0;
            const label =
              String(f.qualityLabel || "").trim() ||
              (height > 0 ? `${height}p${fps >= 50 ? fps : ""}` : "Auto");
            const mime = String(f.mimeType || "").toLowerCase();
            const isAvc = mime.includes("avc1") || mime.includes("mp4");
            const codec = mime.includes("av01")
              ? "av1"
              : mime.includes("vp9")
                ? "vp9"
                : "avc";
            const score = (isAvc ? 100000000 : 0) + (Number(f.bitrate) || 0);
            const cur = byLabel.get(label);
            if (!cur || score > cur.score) {
              byLabel.set(label, { f, height, fps, codec, score });
            }
          }
          for (const [label, item] of byLabel.entries()) {
            vodSources.push({
              id: `yt-vod-${label}`,
              label,
              quality: item.height > 0 ? item.height * 10 + (item.fps >= 50 ? 5 : 0) : 1000,
              lineName: "YouTube VOD",
              protocol: "other",
              codec: item.codec,
              url: String(item.f.url),
              audioUrl: bestAudioUrl,
              headers: streamHeaders,
            });
          }
        }
        for (const f of muxed) {
          if (!f || !f.url) continue;
          const height = Number(f.height) || 360;
          const label = String(f.qualityLabel || `${height}p`);
          if (byLabel.has(label)) continue;
          vodSources.push({
            id: `yt-mux-${label}`,
            label,
            quality: height * 10,
            lineName: "YouTube MP4",
            protocol: "other",
            codec: "avc",
            url: String(f.url),
            headers: streamHeaders,
          });
        }
        vodSources.sort((a, b) => b.quality - a.quality);
        if (vodSources.length > 0) return vodSources;
      }

      if (!hlsUrl) {
        return [];
      }

      try {
        const m3u8Resp = await ctx.http.fetch({
          url: hlsUrl,
          headers: { "User-Agent": streamUa },
        });
        if (m3u8Resp.status === 200) {
          const parsed = parseMasterM3u8(m3u8Resp.bodyText, streamUa);
          if (parsed.length > 0) return parsed;
        }
      } catch (e) {
        ctx.log("warn", "YouTube master m3u8 parse failed: " + e);
      }

      return [
        {
          id: "yt-auto",
          label: "Auto (YouTube HLS)",
          quality: 10800,
          lineName: "YouTube HLS",
          protocol: "hls",
          codec: "avc",
          url: hlsUrl,
          headers: { "User-Agent": streamUa },
        },
      ];
    },

    async createDanmakuSession(roomId, emit, ctx) {
      const headers = buildHeaders(ctx);
      const resp = await ctx.http.fetch({ url: buildWatchUrl(roomId), headers });
      const keyMatch = /"INNERTUBE_API_KEY":"([^"]+)"/.exec(resp.bodyText);
      const verMatch = /"INNERTUBE_CLIENT_VERSION":"([^"]+)"/.exec(resp.bodyText);
      const initialData =
        extractJsonObjectAfter(resp.bodyText, "var ytInitialData =") ||
        extractJsonObjectAfter(resp.bodyText, "ytInitialData =") ||
        {};

      const apiKey = keyMatch ? keyMatch[1] : null;
      const clientVersion = verMatch ? verMatch[1] : "2.20250101.00.00";
      let continuation = findChatContinuation(initialData);

      if (!apiKey || !continuation) {
        ctx.log("warn", "YouTube live chat continuation not available for this stream");
        return { async close() {} };
      }

      let closed = false;
      ctx.log("info", `starting YouTube Live Chat polling for ${roomId}`);

      (async () => {
        while (!closed && continuation) {
          let waitMs = 3000;
          try {
            const chatResp = await ctx.http.fetch({
              url: `https://www.youtube.com/youtubei/v1/live_chat/get_live_chat?key=${encodeURIComponent(
                apiKey
              )}`,
              method: "POST",
              headers: Object.assign({}, headers, { "Content-Type": "application/json" }),
              body: JSON.stringify({
                context: {
                  client: {
                    clientName: "WEB",
                    clientVersion,
                  },
                },
                continuation,
              }),
            });
            const json = JSON.parse(chatResp.bodyText);
            const lc =
              json &&
              json.continuationContents &&
              json.continuationContents.liveChatContinuation;
            if (!lc) break;

            const actions = Array.isArray(lc.actions) ? lc.actions : [];
            for (const act of actions) {
              const item =
                act && act.addChatItemAction && act.addChatItemAction.item;
              if (!item) continue;

              if (item.liveChatTextMessageRenderer) {
                const r = item.liveChatTextMessageRenderer;
                const segs = runsToSegments(r.message && r.message.runs);
                if (segs.length > 0) {
                  emit({
                    id: r.id ? String(r.id) : undefined,
                    kind: "scroll",
                    sender:
                      (r.authorName && r.authorName.simpleText) || "YouTube",
                    color: "#FFFFFF",
                    segments: segs,
                    timestampMs: Date.now(),
                  });
                }
              } else if (item.liveChatPaidMessageRenderer) {
                const r = item.liveChatPaidMessageRenderer;
                const segs = runsToSegments(r.message && r.message.runs);
                emit({
                  id: r.id ? String(r.id) : undefined,
                  kind: "superchat",
                  sender:
                    (r.authorName && r.authorName.simpleText) || "SuperChat",
                  color: argbIntToHex(r.bodyBackgroundColor),
                  priceLabel:
                    (r.purchaseAmountText && r.purchaseAmountText.simpleText) ||
                    "SC",
                  segments:
                    segs.length > 0
                      ? segs
                      : [{ type: "text", text: "SuperChat" }],
                  timestampMs: Date.now(),
                });
              } else if (item.liveChatMembershipItemRenderer) {
                const r = item.liveChatMembershipItemRenderer;
                const segs = runsToSegments(
                  (r.headerSubtext && r.headerSubtext.runs) ||
                    (r.message && r.message.runs)
                );
                emit({
                  kind: "gift",
                  sender:
                    (r.authorName && r.authorName.simpleText) || "Member",
                  color: "#10B981",
                  segments:
                    segs.length > 0
                      ? segs
                      : [{ type: "text", text: "Joined Membership" }],
                  timestampMs: Date.now(),
                });
              }
            }

            // Advance continuation token and obey server timeoutMs
            let nextCont = null;
            for (const c of lc.continuations || []) {
              const inner =
                c.invalidationContinuationData || c.timedContinuationData;
              if (inner && inner.continuation) {
                nextCont = inner.continuation;
                if (typeof inner.timeoutMs === "number") {
                  waitMs = Math.max(1500, Math.min(10000, inner.timeoutMs));
                }
                break;
              }
            }
            continuation = nextCont;
          } catch (e) {
            ctx.log("warn", "YouTube chat poll error: " + e);
            waitMs = 5000;
          }
          await ctx.sleep(waitMs);
        }
      })();

      return {
        async close() {
          closed = true;
        },
      };
    },

    async getHotRooms(limit, ctx) {
      const n = Math.max(1, Math.min(25, Number(limit) || 12));
      const resp = await ctx.http.fetch({
        url: "https://www.youtube.com/channel/UC4R8DWoMoI7CAwX8_LjQHig",
        headers: buildHeaders(ctx),
      });
      const initialData =
        extractJsonObjectAfter(resp.bodyText, "var ytInitialData =") ||
        extractJsonObjectAfter(resp.bodyText, "ytInitialData =") ||
        null;
      if (!initialData) return [];

      const seen = new Set();
      const rooms = [];
      const parseViewers = (txt) => {
        if (!txt) return null;
        const m = /([\d,.]+)\s*([kKmM万])?/.exec(String(txt));
        if (!m) return null;
        const base = Number(m[1].replace(/,/g, ""));
        if (!Number.isFinite(base)) return null;
        const unit = (m[2] || "").toLowerCase();
        if (unit === "k") return Math.round(base * 1000);
        if (unit === "m") return Math.round(base * 1000000);
        if (unit === "万") return Math.round(base * 10000);
        return Math.round(base);
      };

      const walk = (node) => {
        if (!node || typeof node !== "object" || rooms.length >= n) return;
        const v = node.videoRenderer || node.gridVideoRenderer;
        if (v && v.videoId && !seen.has(v.videoId)) {
          const title =
            (v.title && Array.isArray(v.title.runs)
              ? v.title.runs.map((x) => x.text || "").join("")
              : v.title && v.title.simpleText) || "";
          const author =
            (v.ownerText && v.ownerText.runs && v.ownerText.runs[0] && v.ownerText.runs[0].text) ||
            (v.shortBylineText &&
              v.shortBylineText.runs &&
              v.shortBylineText.runs[0] &&
              v.shortBylineText.runs[0].text) ||
            "YouTube";
          const viewersText =
            (v.viewCountText && Array.isArray(v.viewCountText.runs)
              ? v.viewCountText.runs.map((x) => x.text || "").join("")
              : v.viewCountText && v.viewCountText.simpleText) || "";
          const badgeStr = JSON.stringify(v.badges || v.thumbnailOverlays || "");
          const isLive =
            badgeStr.includes("LIVE") ||
            viewersText.toLowerCase().includes("watching") ||
            viewersText.includes("正在观看");
          if (isLive && title) {
            seen.add(v.videoId);
            const thumbs = (v.thumbnail && v.thumbnail.thumbnails) || [];
            const cover = thumbs.length > 0 ? thumbs[thumbs.length - 1].url : null;
            rooms.push({
              platform: "youtube",
              roomId: String(v.videoId),
              title: String(title),
              anchorName: String(author),
              anchorAvatar: null,
              coverUrl: cover,
              category: "Live",
              status: "live",
              viewerCount: parseViewers(viewersText),
              url: `https://www.youtube.com/watch?v=${v.videoId}`,
            });
          }
        }
        if (Array.isArray(node)) {
          for (const x of node) walk(x);
        } else {
          for (const k of Object.keys(node)) walk(node[k]);
        }
      };

      walk(initialData);
      rooms.sort((a, b) => (b.viewerCount || 0) - (a.viewerCount || 0));
      return rooms.slice(0, n);
    },
  };
})();
