// Twitch official plugin (Phase 2 V1.0: GQL + Usher HLS + 7TV/BTTV/FFZ/Native Emotes + IRC Chat)
(function () {
  const GQL_URL = "https://gql.twitch.tv/gql";
  const PUBLIC_CLIENT_ID = "kimne78kx3ncx6brgo4mv6wki5h1ko";
  const USER_AGENT =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

  function extractOAuthToken(ctx) {
    const auth = ctx.auth.getCookie("twitch.tv");
    if (!auth) return null;
    const m = /auth-token=([^;]+)/.exec(auth);
    if (m) return m[1].trim();
    if (!auth.includes("=") && auth.trim().length > 10) return auth.trim();
    return null;
  }

  function gqlHeaders(ctx) {
    const h = {
      "Client-ID": PUBLIC_CLIENT_ID,
      "Content-Type": "application/json",
      "User-Agent": USER_AGENT,
      Origin: "https://www.twitch.tv",
      Referer: "https://www.twitch.tv/",
    };
    const token = extractOAuthToken(ctx);
    if (token) {
      h.Authorization = "OAuth " + token;
    }
    return h;
  }

  async function gqlRequest(payload, ctx) {
    const resp = await ctx.http.fetch({
      url: GQL_URL,
      method: "POST",
      headers: gqlHeaders(ctx),
      body: JSON.stringify(payload),
    });
    if (resp.status >= 400) {
      throw new Error(`Twitch GQL HTTP ${resp.status}`);
    }
    return JSON.parse(resp.bodyText);
  }

  function parseMasterM3u8(m3u8Text) {
    const lines = m3u8Text.split(/\r?\n/);
    const sources = [];
    let pendingMeta = null;
    const mediaNames = {};

    for (const raw of lines) {
      const line = raw.trim();
      if (line.startsWith("#EXT-X-MEDIA:")) {
        const groupMatch = /GROUP-ID="([^"]+)"/.exec(line);
        const nameMatch = /NAME="([^"]+)"/.exec(line);
        if (groupMatch && nameMatch) {
          mediaNames[groupMatch[1]] = nameMatch[1];
        }
      } else if (line.startsWith("#EXT-X-STREAM-INF:")) {
        const videoMatch = /VIDEO="([^"]+)"/.exec(line);
        const resMatch = /RESOLUTION=(\d+)x(\d+)/.exec(line);
        const bwMatch = /BANDWIDTH=(\d+)/.exec(line);
        const fpsMatch = /FRAME-RATE=([\d.]+)/.exec(line);
        const group = videoMatch ? videoMatch[1] : "";
        const height = resMatch ? Number(resMatch[2]) : 0;
        const bw = bwMatch ? Number(bwMatch[1]) : 0;
        const fps = fpsMatch ? Math.round(Number(fpsMatch[1])) : 0;
        const label =
          mediaNames[group] ||
          (height > 0 ? `${height}p${fps >= 50 ? fps : ""}` : group || "Auto");
        pendingMeta = { label, height, bw, group };
      } else if (line && !line.startsWith("#") && pendingMeta) {
        const idx = sources.length + 1;
        sources.push({
          id: `twitch-${idx}`,
          label: pendingMeta.label,
          quality:
            pendingMeta.height > 0
              ? pendingMeta.height * 10
              : Math.floor(pendingMeta.bw / 1000),
          lineName: "Twitch HLS",
          protocol: "hls",
          codec: "avc",
          url: line,
          headers: {
            "User-Agent": USER_AGENT,
            Origin: "https://www.twitch.tv",
            Referer: "https://www.twitch.tv/",
          },
        });
        pendingMeta = null;
      }
    }
    return sources;
  }

  function parseIrcTags(tagStr) {
    const tags = {};
    for (const pair of tagStr.split(";")) {
      const idx = pair.indexOf("=");
      if (idx > 0) {
        tags[pair.slice(0, idx)] = pair.slice(idx + 1);
      }
    }
    return tags;
  }

  /** Loads 7TV, BTTV, and FFZ global + channel emotes into a code -> emote lookup map. */
  async function loadThirdPartyEmotes(channelId, ctx) {
    const map = {};
    const add = (name, id, url, animated) => {
      if (name && url) {
        map[name] = { id: String(id), name: String(name), url, animated: Boolean(animated) };
      }
    };

    const safeFetchJson = async (url) => {
      try {
        const r = await ctx.http.fetch({
          url,
          headers: { "User-Agent": USER_AGENT },
          timeoutMs: 6000,
        });
        if (r.status === 200) return JSON.parse(r.bodyText);
      } catch (_) {}
      return null;
    };

    // 7TV Global & Channel
    const sevenGlobal = await safeFetchJson("https://7tv.io/v3/emote-sets/global");
    if (sevenGlobal && Array.isArray(sevenGlobal.emotes)) {
      for (const e of sevenGlobal.emotes) {
        const anim = Boolean(e.data && e.data.animated);
        add(e.name, `7tv:${e.id}`, `https://cdn.7tv.app/emote/${e.id}/2x.webp`, anim);
      }
    }
    if (channelId) {
      const sevenUser = await safeFetchJson(
        `https://7tv.io/v3/users/twitch/${encodeURIComponent(channelId)}`
      );
      const emotes =
        sevenUser && sevenUser.emote_set && Array.isArray(sevenUser.emote_set.emotes)
          ? sevenUser.emote_set.emotes
          : [];
      for (const e of emotes) {
        const anim = Boolean(e.data && e.data.animated);
        add(e.name, `7tv:${e.id}`, `https://cdn.7tv.app/emote/${e.id}/2x.webp`, anim);
      }

      // BTTV Global & Channel
      const bttvGlobal = await safeFetchJson("https://api.betterttv.net/3/cached/emotes/global");
      if (Array.isArray(bttvGlobal)) {
        for (const e of bttvGlobal) {
          add(
            e.code,
            `bttv:${e.id}`,
            `https://cdn.betterttv.net/emote/${e.id}/2x.${e.imageType || "webp"}`,
            e.animated
          );
        }
      }
      const bttvChan = await safeFetchJson(
        `https://api.betterttv.net/3/cached/users/twitch/${encodeURIComponent(channelId)}`
      );
      if (bttvChan) {
        for (const list of [bttvChan.channelEmotes, bttvChan.sharedEmotes]) {
          if (!Array.isArray(list)) continue;
          for (const e of list) {
            add(
              e.code,
              `bttv:${e.id}`,
              `https://cdn.betterttv.net/emote/${e.id}/2x.${e.imageType || "webp"}`,
              e.animated
            );
          }
        }
      }

      // FFZ Channel
      const ffz = await safeFetchJson(
        `https://api.frankerfacez.com/v1/room/id/${encodeURIComponent(channelId)}`
      );
      if (ffz && ffz.sets) {
        for (const setKey of Object.keys(ffz.sets)) {
          const set = ffz.sets[setKey];
          for (const e of (set && set.emoticons) || []) {
            const url = (e.urls && (e.urls["2"] || e.urls["1"])) || "";
            if (url) {
              const fullUrl = url.startsWith("http") ? url : "https:" + url;
              add(e.name, `ffz:${e.id}`, fullUrl, false);
            }
          }
        }
      }
    }

    ctx.log("info", `loaded ${Object.keys(map).length} 7TV/BTTV/FFZ emotes for channel ${channelId || "global"}`);
    return map;
  }

  function tokenizeTwitchMessage(text, ircEmotesTag, emoteMap) {
    // 1. Parse native Twitch IRC emotes positions
    const nativeSpans = [];
    if (ircEmotesTag) {
      for (const entry of ircEmotesTag.split("/")) {
        const colon = entry.indexOf(":");
        if (colon <= 0) continue;
        const id = entry.slice(0, colon);
        for (const range of entry.slice(colon + 1).split(",")) {
          const dash = range.indexOf("-");
          if (dash <= 0) continue;
          const start = Number(range.slice(0, dash));
          const end = Number(range.slice(dash + 1));
          if (!Number.isNaN(start) && !Number.isNaN(end) && end >= start) {
            nativeSpans.push({ start, end, id });
          }
        }
      }
      nativeSpans.sort((a, b) => a.start - b.start);
    }

    const pushThirdPartyTokens = (chunk, out) => {
      if (!chunk) return;
      const parts = chunk.split(/(\s+)/);
      let buf = "";
      for (const part of parts) {
        const em = emoteMap[part];
        if (em) {
          if (buf) {
            out.push({ type: "text", text: buf });
            buf = "";
          }
          out.push({
            type: "emote",
            id: em.id,
            name: em.name,
            url: em.url,
            animated: em.animated,
            width: 24,
            height: 24,
          });
        } else {
          buf += part;
        }
      }
      if (buf) out.push({ type: "text", text: buf });
    };

    const segments = [];
    let cursor = 0;
    for (const sp of nativeSpans) {
      if (sp.start < cursor || sp.end >= text.length) continue;
      if (sp.start > cursor) {
        pushThirdPartyTokens(text.slice(cursor, sp.start), segments);
      }
      const name = text.slice(sp.start, sp.end + 1);
      segments.push({
        type: "emote",
        id: `twitch:${sp.id}`,
        name,
        url: `https://static-cdn.jtvnw.net/emoticons/v2/${sp.id}/default/dark/2.0`,
        animated: false,
        width: 24,
        height: 24,
      });
      cursor = sp.end + 1;
    }
    if (cursor < text.length) {
      pushThirdPartyTokens(text.slice(cursor), segments);
    }
    return segments.length > 0 ? segments : [{ type: "text", text }];
  }

  let activeIrcByRoom = {};

  globalThis.__maclivePlugin = {
    id: "com.maclive.plugin.twitch",

    match(input) {
      const trimmed = String(input || "").trim();
      const prefix = /^twitch:([a-zA-Z0-9_]{2,25})$/i.exec(trimmed);
      if (prefix) return prefix[1].toLowerCase();
      const player =
        /(?:^|\/\/)player\.twitch\.tv\/[^#\s]*[?&]channel=([a-zA-Z0-9_]{2,25})/i.exec(trimmed);
      if (player) return player[1].toLowerCase();
      const popout =
        /(?:^|\/\/)(?:www\.|m\.)?twitch\.tv\/popout\/([a-zA-Z0-9_]{2,25})(?:[/?#]|$)/i.exec(
          trimmed
        );
      if (popout) return popout[1].toLowerCase();
      const m =
        /(?:^|\/\/)(?:www\.|m\.)?twitch\.tv\/([a-zA-Z0-9_]{2,25})(?:[/?#]|$)/i.exec(trimmed);
      if (!m) return null;
      const login = m[1].toLowerCase();
      if (
        [
          "directory",
          "videos",
          "downloads",
          "jobs",
          "p",
          "settings",
          "popout",
          "moderator",
          "embed",
          "search",
          "subscriptions",
          "inventory",
          "wallet",
          "drops",
          "turbo",
          "activate",
          "login",
          "signup",
        ].includes(login)
      ) {
        return null;
      }
      return login;
    },

    async getRoomInfo(roomId, ctx) {
      const login = String(roomId).toLowerCase();
      const data = await gqlRequest(
        {
          query: `query($login: String!) {
            user(login: $login) {
              id
              login
              displayName
              profileImageURL(width: 150)
              broadcastSettings { title }
              stream {
                id
                title
                viewersCount
                previewImageURL(width: 640, height: 360)
                game { name }
              }
            }
          }`,
          variables: { login },
        },
        ctx
      );

      const user = data && data.data && data.data.user;
      if (!user) {
        return {
          platform: "twitch",
          roomId: login,
          title: `Twitch: ${login}`,
          anchorName: login,
          status: "offline",
          url: `https://www.twitch.tv/${login}`,
        };
      }

      const stream = user.stream;
      return {
        platform: "twitch",
        roomId: user.login || login,
        title:
          (stream && stream.title) ||
          (user.broadcastSettings && user.broadcastSettings.title) ||
          user.displayName ||
          login,
        anchorName: user.displayName || user.login || login,
        anchorAvatar: user.profileImageURL || null,
        coverUrl: (stream && stream.previewImageURL) || null,
        category: (stream && stream.game && stream.game.name) || null,
        status: stream ? "live" : "offline",
        viewerCount:
          stream && typeof stream.viewersCount === "number" ? stream.viewersCount : null,
        url: `https://www.twitch.tv/${user.login || login}`,
      };
    },

    async getStreams(roomId, _opts, ctx) {
      const login = String(roomId).toLowerCase();
      const tokenResp = await gqlRequest(
        {
          query: `query($login: String!) {
            streamPlaybackAccessToken(
              channelName: $login,
              params: { platform: "web", playerBackend: "mediaplayer", playerType: "site" }
            ) {
              value
              signature
            }
          }`,
          variables: { login },
        },
        ctx
      );

      const pat = tokenResp && tokenResp.data && tokenResp.data.streamPlaybackAccessToken;
      if (!pat || !pat.value || !pat.signature) {
        return [];
      }

      const p = Math.floor(Math.random() * 9999999);
      const usherUrl =
        `https://usher.ttvnw.net/api/channel/hls/${encodeURIComponent(login)}.m3u8` +
        `?allow_source=true&allow_audio_only=true&allow_spectre=true&fast_bread=true` +
        `&p=${p}&player_backend=mediaplayer&playlist_include_framerate=true&reassignments_supported=true` +
        `&sig=${encodeURIComponent(pat.signature)}&token=${encodeURIComponent(pat.value)}`;

      const m3u8Resp = await ctx.http.fetch({
        url: usherUrl,
        headers: {
          "User-Agent": USER_AGENT,
          Accept: "application/x-mpegURL, application/vnd.apple.mpegurl, */*",
        },
      });
      if (m3u8Resp.status !== 200) {
        ctx.log("warn", `Twitch Usher returned HTTP ${m3u8Resp.status}`);
        return [];
      }
      const parsed = parseMasterM3u8(m3u8Resp.bodyText);
      if (parsed.length > 0) {
        return parsed;
      }
      return [
        {
          id: "twitch-auto",
          label: "Auto (Master HLS)",
          quality: 10800,
          lineName: "Twitch HLS",
          protocol: "hls",
          codec: "avc",
          url: usherUrl,
          headers: { "User-Agent": USER_AGENT },
        },
      ];
    },

    async createDanmakuSession(roomId, emit, ctx) {
      const channel = String(roomId).toLowerCase();
      let channelId = null;
      try {
        const uData = await gqlRequest(
          {
            query: `query($login: String!) { user(login: $login) { id } }`,
            variables: { login: channel },
          },
          ctx
        );
        channelId = uData && uData.data && uData.data.user ? uData.data.user.id : null;
      } catch (_) {}

      let emoteMap = {};
      // Load 7TV/BTTV/FFZ asynchronously so chat connects immediately
      loadThirdPartyEmotes(channelId, ctx)
        .then((m) => {
          emoteMap = m;
        })
        .catch(() => {});

      const ws = await ctx.ws.connect("wss://irc-ws.chat.twitch.tv:443", {
        "User-Agent": USER_AGENT,
      });

      const oauth = extractOAuthToken(ctx);
      const nick = oauth
        ? "maclive_user"
        : "justinfan" + Math.floor(10000 + Math.random() * 89999);
      await ws.sendText("CAP REQ :twitch.tv/tags twitch.tv/commands");
      await ws.sendText(oauth ? `PASS oauth:${oauth}` : "PASS SCHMOOPIIE");
      await ws.sendText(`NICK ${nick}`);
      await ws.sendText(`JOIN #${channel}`);
      activeIrcByRoom[channel] = { ws, authenticated: Boolean(oauth) };
      ctx.log("info", `joined Twitch IRC #${channel} as ${nick}`);

      let closed = false;

      (async () => {
        while (!closed) {
          const msg = await ws.recv();
          if (msg.kind === "closed") {
            ctx.log("warn", "Twitch IRC WS closed");
            break;
          }
          if (msg.kind !== "text") continue;
          const lines = msg.data.split(/\r?\n/);
          for (const rawLine of lines) {
            const line = rawLine.trim();
            if (!line) continue;
            if (line.startsWith("PING")) {
              try {
                await ws.sendText("PONG :tmi.twitch.tv");
              } catch (_) {}
              continue;
            }
            const privIdx = line.indexOf(" PRIVMSG #");
            if (privIdx === -1) continue;

            let tags = {};
            if (line.startsWith("@")) {
              const sp = line.indexOf(" ");
              if (sp > 1) {
                tags = parseIrcTags(line.slice(1, sp));
              }
            }
            const msgSep = line.indexOf(" :", privIdx);
            if (msgSep === -1) continue;
            const text = line.slice(msgSep + 2);
            const sender = tags["display-name"] || "Twitch";
            const color =
              tags["color"] && tags["color"].startsWith("#") ? tags["color"] : "#FFFFFF";
            if (text) {
              const segments = tokenizeTwitchMessage(text, tags["emotes"] || "", emoteMap);
              emit({
                id: tags["id"] || undefined,
                kind: "scroll",
                sender,
                senderColor: color,
                color,
                segments,
                timestampMs: Date.now(),
              });
            }
          }
        }
      })();

      return {
        async close() {
          closed = true;
          delete activeIrcByRoom[channel];
          await ws.close();
        },
      };
    },

    async sendMessage(roomId, content, ctx) {
      const channel = String(roomId).toLowerCase();
      const session = activeIrcByRoom[channel];
      if (!session || !session.authenticated) {
        throw new Error("发送 Twitch 聊天需要先在 Keychain 配置 twitch.tv OAuth auth-token");
      }
      await session.ws.sendText(`PRIVMSG #${channel} :${String(content)}`);
    },

    async getHotRooms(limit, ctx) {
      const n = Math.max(1, Math.min(30, Number(limit) || 12));
      const data = await gqlRequest(
        {
          query: `query($first: Int!) {
            streams(first: $first, options: { sort: VIEWER_COUNT }) {
              edges {
                node {
                  title
                  viewersCount
                  previewImageURL(width: 640, height: 360)
                  broadcaster {
                    login
                    displayName
                    profileImageURL(width: 150)
                  }
                  game {
                    displayName
                  }
                }
              }
            }
          }`,
          variables: { first: n },
        },
        ctx
      );
      const edges = (data && data.streams && Array.isArray(data.streams.edges) && data.streams.edges) || [];
      const out = [];
      for (const edge of edges) {
        const node = edge && edge.node;
        const b = node && node.broadcaster;
        if (!b || !b.login) continue;
        out.push({
          platform: "twitch",
          roomId: String(b.login).toLowerCase(),
          title: String(node.title || `${b.displayName || b.login} Live`),
          anchorName: String(b.displayName || b.login),
          anchorAvatar: b.profileImageURL || null,
          coverUrl: node.previewImageURL || null,
          category: (node.game && node.game.displayName) || null,
          status: "live",
          viewerCount: typeof node.viewersCount === "number" ? node.viewersCount : null,
          url: `https://www.twitch.tv/${String(b.login).toLowerCase()}`,
        });
      }
      return out;
    },
  };
})();
