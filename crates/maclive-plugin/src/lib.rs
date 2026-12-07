pub mod fallback;
pub mod manager;
pub mod registry;

use anyhow::{Context as _, Result, anyhow};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use flate2::read::{GzDecoder, ZlibDecoder};
use futures_util::{SinkExt, StreamExt};
use maclive_core::{
    DanmakuEvent, LoginPollResult, LoginQrSession, PluginManifest, ProxyPolicy, RoomInfo,
    StreamOptions, StreamSource,
};
use md5::{Digest as _, Md5};
use parking_lot::Mutex;
use rquickjs::function::Async;
use rquickjs::{AsyncContext, AsyncRuntime, Ctx, Function, Promise, async_with};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tracing::{debug, error, info, warn};

const BOOTSTRAP_JS: &str = r#"
globalThis.__macliveCreateCtx = function(pluginId) {
  function bytesToBase64(arr) {
    let bin = "";
    for (let i = 0; i < arr.length; i++) {
      bin += String.fromCharCode(arr[i] & 0xff);
    }
    return __host_b64_encode(bin);
  }
  function base64ToBytes(b64) {
    const bin = __host_b64_decode(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) {
      out[i] = bin.charCodeAt(i) & 0xff;
    }
    return out;
  }

  return {
    pluginId,
    http: {
      async fetch(req) {
        const raw = await __host_http_fetch(JSON.stringify(req));
        return JSON.parse(raw);
      }
    },
    ws: {
      async connect(url, headers) {
        const id = await __host_ws_connect(url, JSON.stringify(headers || {}));
        return {
          async sendText(data) {
            await __host_ws_send_text(id, String(data));
          },
          async sendBinary(bytes) {
            const arr = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
            await __host_ws_send_binary(id, bytesToBase64(arr));
          },
          async recv() {
            const raw = await __host_ws_recv(id);
            const msg = JSON.parse(raw);
            if (msg.kind === "binary") {
              return { kind: "binary", data: base64ToBytes(msg.data) };
            }
            return msg;
          },
          async close() {
            await __host_ws_close(id);
          }
        };
      }
    },
    compress: {
      zlibDecompress(bytes) {
        const arr = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
        return base64ToBytes(__host_zlib_decompress(bytesToBase64(arr)));
      },
      brotliDecompress(bytes) {
        const arr = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
        return base64ToBytes(__host_brotli_decompress(bytesToBase64(arr)));
      },
      gzipDecompress(bytes) {
        const arr = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
        return base64ToBytes(__host_gzip_decompress(bytesToBase64(arr)));
      }
    },
    crypto: {
      md5Hex(input) {
        return __host_md5_hex(String(input));
      },
      sha256Hex(input) {
        return __host_sha256_hex(String(input));
      }
    },
    auth: {
      getCookie(domain) {
        const v = __host_get_cookie(String(domain));
        return v === "" ? null : v;
      }
    },
    config: {
      get(key) {
        const v = __host_get_config(String(key));
        return v === "" ? null : v;
      }
    },
    sleep(ms) {
      return __host_sleep(Number(ms) || 0);
    },
    log(level, message) {
      __host_log(String(level), String(message));
    }
  };
};
globalThis.__macliveDanmakuSessions = globalThis.__macliveDanmakuSessions || {};
"#;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostHttpRequest {
    url: String,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    headers: HashMap<String, String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    follow_redirects: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HostHttpResponse {
    status: u16,
    headers: HashMap<String, String>,
    set_cookies: Vec<String>,
    body_text: String,
}

type WsSink = futures_util::stream::SplitSink<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
    WsMessage,
>;
type WsStream = futures_util::stream::SplitStream<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
>;

struct WsConn {
    sink: AsyncMutex<WsSink>,
    stream: AsyncMutex<WsStream>,
}

#[derive(Clone)]
struct HostState {
    manifest: PluginManifest,
    http_client: reqwest::Client,
    http_client_no_redirect: reqwest::Client,
    effective_http_proxy: Option<String>,
    cookies: Arc<Mutex<HashMap<String, String>>>,
    config: Arc<Mutex<HashMap<String, String>>>,
    ws_conns: Arc<Mutex<HashMap<u64, Arc<WsConn>>>>,
    next_ws_id: Arc<AtomicU64>,
    danmaku_channels: Arc<Mutex<HashMap<String, mpsc::UnboundedSender<DanmakuEvent>>>>,
}

impl HostState {
    fn new(
        manifest: PluginManifest,
        proxy_policy: &ProxyPolicy,
        cookies: HashMap<String, String>,
        config: HashMap<String, String>,
    ) -> Result<Self> {
        let build_client = |no_redirect: bool| -> Result<reqwest::Client> {
            let mut builder = reqwest::Client::builder()
                .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
                .timeout(std::time::Duration::from_secs(15));
            if no_redirect {
                builder = builder.redirect(reqwest::redirect::Policy::none());
            }
            match proxy_policy {
                ProxyPolicy::InheritSystem => {
                    if let Some(sys_proxy) = maclive_macos::detect_system_proxy() {
                        if let Ok(p) = reqwest::Proxy::all(&sys_proxy) {
                            builder = builder.proxy(p);
                        }
                    }
                }
                ProxyPolicy::Direct => {
                    builder = builder.no_proxy();
                }
                ProxyPolicy::Custom(proxy_url) => {
                    builder = builder.proxy(reqwest::Proxy::all(proxy_url)?);
                }
            }
            Ok(builder.build()?)
        };

        let effective_http_proxy = match proxy_policy {
            ProxyPolicy::InheritSystem => maclive_macos::detect_system_proxy(),
            ProxyPolicy::Direct => None,
            ProxyPolicy::Custom(proxy_url) => Some(proxy_url.clone()),
        };

        let http_client = build_client(false)?;
        let http_client_no_redirect = build_client(true)?;
        Ok(Self {
            manifest,
            http_client,
            http_client_no_redirect,
            effective_http_proxy,
            cookies: Arc::new(Mutex::new(cookies)),
            config: Arc::new(Mutex::new(config)),
            ws_conns: Arc::new(Mutex::new(HashMap::new())),
            next_ws_id: Arc::new(AtomicU64::new(1)),
            danmaku_channels: Arc::new(Mutex::new(HashMap::new())),
        })
    }
}

pub struct LoadedPlugin {
    pub manifest: PluginManifest,
    _runtime: AsyncRuntime,
    context: AsyncContext,
    host: HostState,
}

impl LoadedPlugin {
    pub async fn load_from_dir(
        dir: impl AsRef<Path>,
        proxy_policy: &ProxyPolicy,
        cookies: HashMap<String, String>,
    ) -> Result<Self> {
        Self::load_from_dir_with_config(dir, proxy_policy, cookies, HashMap::new()).await
    }

    pub async fn load_from_dir_with_config(
        dir: impl AsRef<Path>,
        proxy_policy: &ProxyPolicy,
        cookies: HashMap<String, String>,
        config: HashMap<String, String>,
    ) -> Result<Self> {
        let dir = dir.as_ref();
        let manifest_path = dir.join("manifest.json");
        let manifest_raw = std::fs::read_to_string(&manifest_path)
            .with_context(|| format!("failed to read {}", manifest_path.display()))?;
        let manifest: PluginManifest = serde_json::from_str(&manifest_raw)
            .with_context(|| format!("invalid manifest {}", manifest_path.display()))?;

        let entry_path = dir.join(&manifest.entry);
        let script = std::fs::read_to_string(&entry_path)
            .with_context(|| format!("failed to read {}", entry_path.display()))?;

        Self::load_from_source_with_config(manifest, &script, proxy_policy, cookies, config).await
    }

    pub async fn load_from_source(
        manifest: PluginManifest,
        script: &str,
        proxy_policy: &ProxyPolicy,
        cookies: HashMap<String, String>,
    ) -> Result<Self> {
        Self::load_from_source_with_config(manifest, script, proxy_policy, cookies, HashMap::new())
            .await
    }

    pub async fn load_from_source_with_config(
        manifest: PluginManifest,
        script: &str,
        proxy_policy: &ProxyPolicy,
        cookies: HashMap<String, String>,
        config: HashMap<String, String>,
    ) -> Result<Self> {
        let runtime = AsyncRuntime::new()?;
        let context = AsyncContext::full(&runtime).await?;
        let host = HostState::new(manifest.clone(), proxy_policy, cookies, config)?;

        let host_for_init = host.clone();
        let script_owned = script.to_string();
        async_with!(context => |ctx| {
            register_host_functions(&ctx, host_for_init)?;
            ctx.eval::<(), _>(BOOTSTRAP_JS)
                .map_err(|e| format_js_error(&ctx, e))?;
            ctx.eval::<(), _>(script_owned.as_str())
                .map_err(|e| format_js_error(&ctx, e))?;
            let has_plugin: bool = ctx
                .eval("typeof globalThis.__maclivePlugin === 'object' && globalThis.__maclivePlugin !== null")
                .map_err(|e| format_js_error(&ctx, e))?;
            if !has_plugin {
                return Err(anyhow!("plugin script did not assign globalThis.__maclivePlugin"));
            }
            Ok::<(), anyhow::Error>(())
        })
        .await?;

        Ok(Self {
            manifest,
            _runtime: runtime,
            context,
            host,
        })
    }

    pub async fn match_input(&self, input: &str) -> Result<Option<String>> {
        let input_json = serde_json::to_string(input)?;
        let code = format!(
            "(() => {{ const r = globalThis.__maclivePlugin.match({input_json}); return r == null ? null : String(r); }})()"
        );
        async_with!(self.context => |ctx| {
            let val: Option<String> = ctx.eval(code.as_str()).map_err(|e| format_js_error(&ctx, e))?;
            Ok(val)
        })
        .await
    }

    /// SDK v2 single-call resolver: calls `plugin.resolve(roomId, ctx, opts)` if implemented.
    pub async fn resolve_v2(
        &self,
        room_id: &str,
        opts: &StreamOptions,
    ) -> Result<Option<(RoomInfo, Vec<StreamSource>)>> {
        let plugin_id_json = serde_json::to_string(&self.manifest.id)?;
        let room_json = serde_json::to_string(room_id)?;
        let opts_json = serde_json::to_string(opts)?;
        let code = format!(
            r#"(async () => {{
                if (typeof globalThis.__maclivePlugin.resolve !== 'function') {{
                    return null;
                }}
                const ctx = globalThis.__macliveCreateCtx({plugin_id_json});
                const res = await globalThis.__maclivePlugin.resolve({room_json}, ctx, {opts_json});
                return JSON.stringify(res);
            }})()"#
        );

        let raw: Option<String> = async_with!(self.context => |ctx| {
            let promise: Promise = ctx.eval(code.as_str()).map_err(|e| format_js_error(&ctx, e))?;
            let res: Option<String> = promise.into_future().await.map_err(|e| format_js_error(&ctx, e))?;
            Ok::<Option<String>, anyhow::Error>(res)
        })
        .await?;

        let Some(raw_json) = raw else {
            return Ok(None);
        };

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct ResolveV2Payload {
            room: RoomInfo,
            #[serde(default)]
            streams: Vec<StreamSource>,
        }

        let payload: ResolveV2Payload = serde_json::from_str(&raw_json)
            .with_context(|| format!("invalid SDK v2 resolve() JSON: {raw_json}"))?;
        Ok(Some((payload.room, payload.streams)))
    }

    pub async fn get_room_info(&self, room_id: &str) -> Result<RoomInfo> {
        let raw = self
            .call_async_json_method("getRoomInfo", &[serde_json::to_string(room_id)?])
            .await?;
        let info: RoomInfo = serde_json::from_str(&raw)
            .with_context(|| format!("invalid RoomInfo JSON: {raw}"))?;
        Ok(info)
    }

    pub async fn get_streams(
        &self,
        room_id: &str,
        opts: &StreamOptions,
    ) -> Result<Vec<StreamSource>> {
        let raw = self
            .call_async_json_method(
                "getStreams",
                &[
                    serde_json::to_string(room_id)?,
                    serde_json::to_string(opts)?,
                ],
            )
            .await?;
        let streams: Vec<StreamSource> = serde_json::from_str(&raw)
            .with_context(|| format!("invalid StreamSource[] JSON: {raw}"))?;
        Ok(streams)
    }

    pub async fn send_message(&self, room_id: &str, content: &str) -> Result<()> {
        let plugin_id_json = serde_json::to_string(&self.manifest.id)?;
        let room_json = serde_json::to_string(room_id)?;
        let content_json = serde_json::to_string(content)?;
        let code = format!(
            r#"(async () => {{
                if (typeof globalThis.__maclivePlugin.sendMessage !== 'function') {{
                    throw new Error('当前平台插件暂不支持发送弹幕');
                }}
                const ctx = globalThis.__macliveCreateCtx({plugin_id_json});
                await globalThis.__maclivePlugin.sendMessage({room_json}, {content_json}, ctx);
            }})()"#
        );
        async_with!(self.context => |ctx| {
            let promise: Promise = ctx.eval(code.as_str()).map_err(|e| format_js_error(&ctx, e))?;
            let _: () = promise.into_future().await.map_err(|e| format_js_error(&ctx, e))?;
            Ok::<(), anyhow::Error>(())
        })
        .await
    }

    pub async fn start_qr_login(&self) -> Result<LoginQrSession> {
        let plugin_id_json = serde_json::to_string(&self.manifest.id)?;
        let code = format!(
            r#"(async () => {{
                const lf = globalThis.__maclivePlugin.loginFlow;
                if (!lf || typeof lf.start !== 'function') {{
                    throw new Error('plugin does not support QR login');
                }}
                const ctx = globalThis.__macliveCreateCtx({plugin_id_json});
                const res = await lf.start(ctx);
                return JSON.stringify(res);
            }})()"#
        );
        let raw: String = async_with!(self.context => |ctx| {
            let promise: Promise = ctx.eval(code.as_str()).map_err(|e| format_js_error(&ctx, e))?;
            let res: String = promise.into_future().await.map_err(|e| format_js_error(&ctx, e))?;
            Ok::<String, anyhow::Error>(res)
        })
        .await?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub async fn poll_qr_login(&self, session_id: &str) -> Result<LoginPollResult> {
        let plugin_id_json = serde_json::to_string(&self.manifest.id)?;
        let sid_json = serde_json::to_string(session_id)?;
        let code = format!(
            r#"(async () => {{
                const lf = globalThis.__maclivePlugin.loginFlow;
                if (!lf || typeof lf.poll !== 'function') {{
                    throw new Error('plugin does not support QR login polling');
                }}
                const ctx = globalThis.__macliveCreateCtx({plugin_id_json});
                const res = await lf.poll({sid_json}, ctx);
                return JSON.stringify(res);
            }})()"#
        );
        let raw: String = async_with!(self.context => |ctx| {
            let promise: Promise = ctx.eval(code.as_str()).map_err(|e| format_js_error(&ctx, e))?;
            let res: String = promise.into_future().await.map_err(|e| format_js_error(&ctx, e))?;
            Ok::<String, anyhow::Error>(res)
        })
        .await?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub async fn get_hot_rooms(&self, limit: usize) -> Result<Vec<RoomInfo>> {
        let plugin_id_json = serde_json::to_string(&self.manifest.id)?;
        let limit = limit.clamp(1, 50);
        let code = format!(
            r#"(async () => {{
                if (typeof globalThis.__maclivePlugin.getHotRooms !== 'function') {{
                    return '[]';
                }}
                const ctx = globalThis.__macliveCreateCtx({plugin_id_json});
                const res = await globalThis.__maclivePlugin.getHotRooms({limit}, ctx);
                return JSON.stringify(Array.isArray(res) ? res : []);
            }})()"#
        );
        let raw: String = async_with!(self.context => |ctx| {
            let promise: Promise = ctx.eval(code.as_str()).map_err(|e| format_js_error(&ctx, e))?;
            let res: String = promise.into_future().await.map_err(|e| format_js_error(&ctx, e))?;
            Ok::<String, anyhow::Error>(res)
        })
        .await?;
        Ok(serde_json::from_str(&raw)?)
    }

    /// Starts a named danmaku session (supports multiple concurrent windows via `session_key`).
    pub async fn start_danmaku_session(
        &self,
        session_key: &str,
        room_id: &str,
    ) -> Result<mpsc::UnboundedReceiver<DanmakuEvent>> {
        let _ = self.stop_danmaku_session(session_key).await;

        let (tx, rx) = mpsc::unbounded_channel();
        self.host
            .danmaku_channels
            .lock()
            .insert(session_key.to_string(), tx);

        let room_json = serde_json::to_string(room_id)?;
        let key_json = serde_json::to_string(session_key)?;
        let plugin_id_json = serde_json::to_string(&self.manifest.id)?;
        let code = format!(
            r#"(async () => {{
                if (typeof globalThis.__maclivePlugin.createDanmakuSession !== 'function') {{
                    return false;
                }}
                const ctx = globalThis.__macliveCreateCtx({plugin_id_json});
                const sKey = {key_json};
                const emit = (ev) => __host_emit_danmaku(sKey, JSON.stringify(ev));
                globalThis.__macliveDanmakuSessions[sKey] = await globalThis.__maclivePlugin.createDanmakuSession({room_json}, emit, ctx);
                return true;
            }})()"#
        );

        let started: bool = async_with!(self.context => |ctx| {
            let promise: Promise = ctx.eval(code.as_str()).map_err(|e| format_js_error(&ctx, e))?;
            let res: bool = promise.into_future().await.map_err(|e| format_js_error(&ctx, e))?;
            Ok::<bool, anyhow::Error>(res)
        })
        .await?;

        if !started {
            warn!(plugin = %self.manifest.id, "plugin does not implement createDanmakuSession");
        }
        Ok(rx)
    }

    pub async fn start_danmaku(
        &self,
        room_id: &str,
    ) -> Result<mpsc::UnboundedReceiver<DanmakuEvent>> {
        self.start_danmaku_session("default", room_id).await
    }

    pub async fn stop_danmaku_session(&self, session_key: &str) -> Result<()> {
        let key_json = serde_json::to_string(session_key)?;
        let code = format!(
            r#"(async () => {{
                const s = globalThis.__macliveDanmakuSessions[{key_json}];
                if (s && typeof s.close === 'function') {{
                    await s.close();
                }}
                delete globalThis.__macliveDanmakuSessions[{key_json}];
            }})()"#
        );
        async_with!(self.context => |ctx| {
            let promise: Promise = ctx.eval(code.as_str()).map_err(|e| format_js_error(&ctx, e))?;
            let _: () = promise.into_future().await.map_err(|e| format_js_error(&ctx, e))?;
            Ok::<(), anyhow::Error>(())
        })
        .await?;
        self.host.danmaku_channels.lock().remove(session_key);
        Ok(())
    }

    pub async fn stop_danmaku(&self) -> Result<()> {
        self.stop_danmaku_session("default").await
    }

    /// Steps pending JS microtasks/futures non-blockingly or waits until idle.
    pub async fn pump_pending_jobs(&self) {
        self._runtime.idle().await;
    }

    pub async fn step_jobs(&self) -> bool {
        self._runtime.is_job_pending().await
    }

    async fn call_async_json_method(&self, method: &str, json_args: &[String]) -> Result<String> {
        let plugin_id_json = serde_json::to_string(&self.manifest.id)?;
        let args = json_args.join(", ");
        let code = format!(
            r#"(async () => {{
                const ctx = globalThis.__macliveCreateCtx({plugin_id_json});
                const result = await globalThis.__maclivePlugin.{method}({args}, ctx);
                return JSON.stringify(result);
            }})()"#
        );
        async_with!(self.context => |ctx| {
            let promise: Promise = ctx.eval(code.as_str()).map_err(|e| format_js_error(&ctx, e))?;
            let res: String = promise.into_future().await.map_err(|e| format_js_error(&ctx, e))?;
            Ok::<String, anyhow::Error>(res)
        })
        .await
    }
}

fn format_js_error(ctx: &Ctx<'_>, err: rquickjs::Error) -> anyhow::Error {
    if let rquickjs::Error::Exception = err {
        let exc = ctx.catch();
        if let Some(obj) = exc.as_object() {
            let msg: String = obj.get("message").unwrap_or_default();
            let stack: String = obj.get("stack").unwrap_or_default();
            return anyhow!("JS exception: {msg}\n{stack}");
        }
        return anyhow!("JS exception: {exc:?}");
    }
    anyhow!("QuickJS error: {err}")
}

async fn connect_ws_with_optional_proxy(
    url: &str,
    headers: HashMap<String, String>,
    http_proxy: Option<&str>,
) -> Result<(WsSink, WsStream)> {
    let mut req = url.into_client_request()?;
    for (k, v) in headers {
        if let (Ok(name), Ok(val)) = (
            k.parse::<http::header::HeaderName>(),
            http::header::HeaderValue::from_str(&v),
        ) {
            req.headers_mut().insert(name, val);
        }
    }

    // If an HTTP proxy is configured, tunnel WSS over HTTP CONNECT
    if let Some(proxy_str) = http_proxy {
        if proxy_str.starts_with("http://") || proxy_str.starts_with("https://") {
            if let (Ok(proxy_url), Ok(target_url)) =
                (url::Url::parse(proxy_str), url::Url::parse(url))
            {
                if let (Some(p_host), Some(t_host)) = (proxy_url.host_str(), target_url.host_str()) {
                    let p_port = proxy_url.port_or_known_default().unwrap_or(8080);
                    let t_port = target_url.port_or_known_default().unwrap_or(443);
                    if let Ok(mut tcp) = TcpStream::connect((p_host, p_port)).await {
                        let connect_req = format!(
                            "CONNECT {t_host}:{t_port} HTTP/1.1\r\nHost: {t_host}:{t_port}\r\nProxy-Connection: Keep-Alive\r\n\r\n"
                        );
                        if tcp.write_all(connect_req.as_bytes()).await.is_ok() {
                            let mut reader = BufReader::new(tcp);
                            let mut status_line = String::new();
                            if reader.read_line(&mut status_line).await.is_ok()
                                && status_line.contains(" 200")
                            {
                                loop {
                                    let mut line = String::new();
                                    if reader.read_line(&mut line).await.unwrap_or(0) <= 2 {
                                        break;
                                    }
                                }
                                let tcp = reader.into_inner();
                                let (ws_stream, _) =
                                    tokio_tungstenite::client_async_tls(req, tcp).await?;
                                return Ok(ws_stream.split());
                            }
                        }
                    }
                }
            }
        }
    }

    let (ws_stream, _) = tokio_tungstenite::connect_async(req).await?;
    Ok(ws_stream.split())
}

fn register_host_functions(ctx: &Ctx<'_>, host: HostState) -> Result<()> {
    let globals = ctx.globals();

    globals.set(
        "__host_b64_encode",
        Function::new(ctx.clone(), |bin_str: String| -> String {
            let bytes: Vec<u8> = bin_str.chars().map(|c| (c as u32 & 0xff) as u8).collect();
            BASE64.encode(bytes)
        })?,
    )?;
    globals.set(
        "__host_b64_decode",
        Function::new(ctx.clone(), |b64: String| -> rquickjs::Result<String> {
            let bytes = BASE64
                .decode(b64.as_bytes())
                .map_err(|_| rquickjs::Error::Unknown)?;
            Ok(bytes.into_iter().map(|b| b as char).collect())
        })?,
    )?;

    // HTTP fetch
    let host_http = host.clone();
    globals.set(
        "__host_http_fetch",
        Function::new(
            ctx.clone(),
            Async(move |req_json: String| {
                let host = host_http.clone();
                async move {
                    let req: HostHttpRequest = serde_json::from_str(&req_json)
                        .map_err(|_| rquickjs::Error::Unknown)?;
                    if !host.manifest.permissions.allows_http_url(&req.url) {
                        warn!(plugin = %host.manifest.id, url = %req.url, "blocked HTTP request outside manifest permissions");
                        return Err(rquickjs::Error::Unknown);
                    }
                    let method = req
                        .method
                        .as_deref()
                        .unwrap_or("GET")
                        .parse::<reqwest::Method>()
                        .unwrap_or(reqwest::Method::GET);
                    let client = if req.follow_redirects == Some(false) {
                        &host.http_client_no_redirect
                    } else {
                        &host.http_client
                    };
                    let mut builder = client.request(method, &req.url);
                    if let Some(ms) = req.timeout_ms {
                        builder = builder.timeout(std::time::Duration::from_millis(ms));
                    }
                    for (k, v) in req.headers {
                        builder = builder.header(k, v);
                    }
                    if let Some(body) = req.body {
                        builder = builder.body(body);
                    }
                    let resp = builder.send().await.map_err(|e| {
                        error!(plugin = %host.manifest.id, url = %req.url, error = %e, "HTTP request failed");
                        rquickjs::Error::Unknown
                    })?;
                    let status = resp.status().as_u16();
                    let mut resp_headers = HashMap::new();
                    let mut set_cookies = Vec::new();
                    for (k, v) in resp.headers() {
                        if let Ok(vs) = v.to_str() {
                            if k.as_str().eq_ignore_ascii_case("set-cookie") {
                                set_cookies.push(vs.to_string());
                            }
                            resp_headers.insert(k.as_str().to_lowercase(), vs.to_string());
                        }
                    }
                    let body_text = resp.text().await.map_err(|_| rquickjs::Error::Unknown)?;
                    let out = HostHttpResponse {
                        status,
                        headers: resp_headers,
                        set_cookies,
                        body_text,
                    };
                    serde_json::to_string(&out).map_err(|_| rquickjs::Error::Unknown)
                }
            }),
        )?,
    )?;

    // WebSocket connect
    let host_ws_connect = host.clone();
    globals.set(
        "__host_ws_connect",
        Function::new(
            ctx.clone(),
            Async(move |url: String, headers_json: String| {
                let host = host_ws_connect.clone();
                async move {
                    if !host.manifest.permissions.allows_ws_url(&url) {
                        warn!(plugin = %host.manifest.id, url = %url, "blocked WS connection outside manifest permissions");
                        return Err(rquickjs::Error::Unknown);
                    }
                    let headers: HashMap<String, String> =
                        serde_json::from_str(&headers_json).unwrap_or_default();
                    let (sink, stream) = connect_ws_with_optional_proxy(
                        &url,
                        headers,
                        host.effective_http_proxy.as_deref(),
                    )
                    .await
                    .map_err(|e| {
                        error!(plugin = %host.manifest.id, url = %url, error = %e, "WS connect failed");
                        rquickjs::Error::Unknown
                    })?;
                    let id = host.next_ws_id.fetch_add(1, Ordering::Relaxed);
                    host.ws_conns.lock().insert(
                        id,
                        Arc::new(WsConn {
                            sink: AsyncMutex::new(sink),
                            stream: AsyncMutex::new(stream),
                        }),
                    );
                    Ok(id as f64)
                }
            }),
        )?,
    )?;

    let host_ws_send_text = host.clone();
    globals.set(
        "__host_ws_send_text",
        Function::new(
            ctx.clone(),
            Async(move |id: f64, data: String| {
                let host = host_ws_send_text.clone();
                async move {
                    let conn = host.ws_conns.lock().get(&(id as u64)).cloned();
                    let Some(conn) = conn else {
                        return Err(rquickjs::Error::Unknown);
                    };
                    conn.sink
                        .lock()
                        .await
                        .send(WsMessage::Text(data.into()))
                        .await
                        .map_err(|_| rquickjs::Error::Unknown)
                }
            }),
        )?,
    )?;

    let host_ws_send_bin = host.clone();
    globals.set(
        "__host_ws_send_binary",
        Function::new(
            ctx.clone(),
            Async(move |id: f64, b64_data: String| {
                let host = host_ws_send_bin.clone();
                async move {
                    let bytes = BASE64
                        .decode(b64_data.as_bytes())
                        .map_err(|_| rquickjs::Error::Unknown)?;
                    let conn = host.ws_conns.lock().get(&(id as u64)).cloned();
                    let Some(conn) = conn else {
                        return Err(rquickjs::Error::Unknown);
                    };
                    conn.sink
                        .lock()
                        .await
                        .send(WsMessage::Binary(bytes.into()))
                        .await
                        .map_err(|_| rquickjs::Error::Unknown)
                }
            }),
        )?,
    )?;

    let host_ws_recv = host.clone();
    globals.set(
        "__host_ws_recv",
        Function::new(
            ctx.clone(),
            Async(move |id: f64| {
                let host = host_ws_recv.clone();
                async move {
                    let conn = host.ws_conns.lock().get(&(id as u64)).cloned();
                    let Some(conn) = conn else {
                        return Ok(r#"{"kind":"closed"}"#.to_string());
                    };
                    let mut stream = conn.stream.lock().await;
                    loop {
                        match stream.next().await {
                            Some(Ok(WsMessage::Text(txt))) => {
                                return serde_json::to_string(&serde_json::json!({
                                    "kind": "text",
                                    "data": txt.as_str(),
                                }))
                                .map_err(|_| rquickjs::Error::Unknown);
                            }
                            Some(Ok(WsMessage::Binary(bin))) => {
                                return serde_json::to_string(&serde_json::json!({
                                    "kind": "binary",
                                    "data": BASE64.encode(bin),
                                }))
                                .map_err(|_| rquickjs::Error::Unknown);
                            }
                            Some(Ok(WsMessage::Ping(_))) | Some(Ok(WsMessage::Pong(_))) => {
                                continue;
                            }
                            Some(Ok(WsMessage::Close(_))) | Some(Err(_)) | None => {
                                return Ok(r#"{"kind":"closed"}"#.to_string());
                            }
                            _ => continue,
                        }
                    }
                }
            }),
        )?,
    )?;

    let host_ws_close = host.clone();
    globals.set(
        "__host_ws_close",
        Function::new(
            ctx.clone(),
            Async(move |id: f64| {
                let host = host_ws_close.clone();
                async move {
                    if let Some(conn) = host.ws_conns.lock().remove(&(id as u64)) {
                        let _ = conn.sink.lock().await.close().await;
                    }
                    Ok::<(), rquickjs::Error>(())
                }
            }),
        )?,
    )?;

    globals.set(
        "__host_zlib_decompress",
        Function::new(ctx.clone(), |b64: String| -> rquickjs::Result<String> {
            let input = BASE64
                .decode(b64.as_bytes())
                .map_err(|_| rquickjs::Error::Unknown)?;
            let mut dec = ZlibDecoder::new(input.as_slice());
            let mut out = Vec::new();
            dec.read_to_end(&mut out)
                .map_err(|_| rquickjs::Error::Unknown)?;
            Ok(BASE64.encode(out))
        })?,
    )?;
    globals.set(
        "__host_brotli_decompress",
        Function::new(ctx.clone(), |b64: String| -> rquickjs::Result<String> {
            let input = BASE64
                .decode(b64.as_bytes())
                .map_err(|_| rquickjs::Error::Unknown)?;
            let mut dec = brotli::Decompressor::new(input.as_slice(), 4096);
            let mut out = Vec::new();
            dec.read_to_end(&mut out)
                .map_err(|_| rquickjs::Error::Unknown)?;
            Ok(BASE64.encode(out))
        })?,
    )?;
    globals.set(
        "__host_gzip_decompress",
        Function::new(ctx.clone(), |b64: String| -> rquickjs::Result<String> {
            let input = BASE64
                .decode(b64.as_bytes())
                .map_err(|_| rquickjs::Error::Unknown)?;
            let mut dec = GzDecoder::new(input.as_slice());
            let mut out = Vec::new();
            dec.read_to_end(&mut out)
                .map_err(|_| rquickjs::Error::Unknown)?;
            Ok(BASE64.encode(out))
        })?,
    )?;

    globals.set(
        "__host_md5_hex",
        Function::new(ctx.clone(), |input: String| -> String {
            let mut hasher = Md5::new();
            hasher.update(input.as_bytes());
            hex::encode(hasher.finalize())
        })?,
    )?;
    globals.set(
        "__host_sha256_hex",
        Function::new(ctx.clone(), |input: String| -> String {
            let mut hasher = Sha256::new();
            hasher.update(input.as_bytes());
            hex::encode(hasher.finalize())
        })?,
    )?;

    let host_cookie = host.clone();
    globals.set(
        "__host_get_cookie",
        Function::new(ctx.clone(), move |domain: String| -> String {
            if !host_cookie
                .manifest
                .permissions
                .allows_host(&host_cookie.manifest.permissions.cookies, &domain)
            {
                return String::new();
            }
            host_cookie
                .cookies
                .lock()
                .get(&domain)
                .cloned()
                .unwrap_or_default()
        })?,
    )?;

    let host_cfg = host.clone();
    globals.set(
        "__host_get_config",
        Function::new(ctx.clone(), move |key: String| -> String {
            host_cfg
                .config
                .lock()
                .get(&key)
                .cloned()
                .unwrap_or_default()
        })?,
    )?;

    globals.set(
        "__host_sleep",
        Function::new(
            ctx.clone(),
            Async(move |ms: f64| async move {
                tokio::time::sleep(std::time::Duration::from_millis(ms.max(0.0) as u64)).await;
                Ok::<(), rquickjs::Error>(())
            }),
        )?,
    )?;

    let host_emit = host.clone();
    globals.set(
        "__host_emit_danmaku",
        Function::new(ctx.clone(), move |session_key: String, event_json: String| {
            match serde_json::from_str::<DanmakuEvent>(&event_json) {
                Ok(ev) => {
                    if let Some(tx) = host_emit.danmaku_channels.lock().get(&session_key) {
                        let _ = tx.send(ev);
                    }
                }
                Err(e) => {
                    warn!(error = %e, "invalid danmaku event emitted by plugin");
                }
            }
        })?,
    )?;

    let plugin_id = host.manifest.id.clone();
    globals.set(
        "__host_log",
        Function::new(ctx.clone(), move |level: String, msg: String| {
            match level.as_str() {
                "debug" => debug!(plugin = %plugin_id, "{msg}"),
                "warn" => warn!(plugin = %plugin_id, "{msg}"),
                "error" => error!(plugin = %plugin_id, "{msg}"),
                _ => info!(plugin = %plugin_id, "{msg}"),
            }
        })?,
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use maclive_core::PluginPermissions;

    #[tokio::test]
    async fn sandbox_runs_plugin_crypto_and_match() {
        let manifest = PluginManifest {
            id: "com.maclive.test".into(),
            name: "Test".into(),
            version: "0.1.0".into(),
            api_version: 1,
            entry: "index.js".into(),
            author: Some("Tester".into()),
            description: None,
            domains: vec!["example.com".into()],
            url_patterns: vec!["*://example.com/*".into()],
            permissions: PluginPermissions::default(),
            capabilities: vec!["room".into()],
            settings_schema: vec![],
        };
        let script = r#"
            globalThis.__maclivePlugin = {
                id: "com.maclive.test",
                match(input) {
                    const m = /example\.com\/(\d+)/.exec(input);
                    return m ? m[1] : null;
                },
                async getRoomInfo(roomId, ctx) {
                    const digest = ctx.crypto.md5Hex("hello-" + roomId);
                    return {
                        platform: "test",
                        roomId,
                        title: "digest:" + digest,
                        anchorName: "Tester",
                        status: "live",
                        url: "https://example.com/" + roomId
                    };
                },
                async getStreams() { return []; }
            };
        "#;
        let plugin = LoadedPlugin::load_from_source(
            manifest,
            script,
            &ProxyPolicy::Direct,
            HashMap::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            plugin.match_input("https://example.com/12345").await.unwrap(),
            Some("12345".into())
        );
        let info = plugin.get_room_info("12345").await.unwrap();
        assert!(info.title.starts_with("digest:"));
    }

    #[tokio::test]
    async fn sdk_v2_minimal_resolve_and_config_work() {
        let manifest = PluginManifest {
            id: "com.maclive.v2".into(),
            name: "MinimalV2".into(),
            version: "0.1.0".into(),
            api_version: 1,
            entry: "index.js".into(),
            author: None,
            description: None,
            domains: vec![],
            url_patterns: vec!["*://demo.live/*".into()],
            permissions: PluginPermissions::default(),
            capabilities: vec![],
            settings_schema: vec![],
        };
        let script = r#"
            globalThis.__maclivePlugin = {
                id: "com.maclive.v2",
                match(url) {
                    const m = /demo\.live\/(\w+)/.exec(url);
                    return m ? m[1] : null;
                },
                async resolve(roomId, ctx) {
                    const tag = ctx.config.get("tag") || "default";
                    return {
                        room: {
                            platform: "demo",
                            roomId,
                            title: "Hello " + tag,
                            anchorName: "Author",
                            status: "live",
                            url: "https://demo.live/" + roomId
                        },
                        streams: [{
                            id: "orig",
                            label: "原画",
                            quality: 10000,
                            protocol: "hls",
                            url: "https://cdn.demo.live/stream.m3u8"
                        }]
                    };
                }
            };
        "#;
        let mut cfg = HashMap::new();
        cfg.insert("tag".into(), "SDKv2".into());
        let plugin = LoadedPlugin::load_from_source_with_config(
            manifest,
            script,
            &ProxyPolicy::Direct,
            HashMap::new(),
            cfg,
        )
        .await
        .unwrap();
        let (room, streams) = plugin
            .resolve_v2("abc", &StreamOptions::default())
            .await
            .unwrap()
            .expect("v2 resolve must return Some");
        assert_eq!(room.title, "Hello SDKv2");
        assert_eq!(streams.len(), 1);
    }

    #[tokio::test]
    async fn every_plugin_in_plugins_dir_loads_and_validates() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let mut loaded_count = 0usize;
        for entry in std::fs::read_dir(&root).expect("read plugins dir") {
            let entry = entry.unwrap();
            let dir = entry.path();
            if !dir.is_dir() || !dir.join("manifest.json").is_file() {
                continue;
            }
            let plugin = LoadedPlugin::load_from_dir(&dir, &ProxyPolicy::Direct, HashMap::new())
                .await
                .unwrap_or_else(|e| panic!("plugin in {} failed to load: {e}", dir.display()));
            assert_eq!(plugin.manifest.api_version, 1);
            // Every plugin must handle empty/unrelated inputs cleanly without throwing.
            assert_eq!(plugin.match_input("").await.unwrap(), None);
            assert_eq!(
                plugin.match_input("https://unrelated.example.invalid/abc").await.unwrap(),
                None
            );
            loaded_count += 1;
        }
        assert!(loaded_count >= 5, "expected at least 5 plugins, got {loaded_count}");
    }

    #[tokio::test]
    async fn all_official_plugins_load_and_match_urls() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins");

        let bili = LoadedPlugin::load_from_dir(root.join("bilibili"), &ProxyPolicy::Direct, HashMap::new())
            .await
            .expect("bilibili plugin must load");
        assert_eq!(bili.match_input("https://live.bilibili.com/24158116").await.unwrap(), Some("24158116".into()));
        assert_eq!(bili.match_input("bili:6").await.unwrap(), Some("6".into()));
        assert_eq!(bili.match_input("https://www.bilibili.com/video/BV1GJ411x7h7").await.unwrap(), Some("vod:BV1GJ411x7h7".into()));
        assert_eq!(bili.match_input("https://www.bilibili.com/video/BV1GJ411x7h7?p=2").await.unwrap(), Some("vod:BV1GJ411x7h7:p2".into()));
        assert_eq!(bili.match_input("BV1GJ411x7h7").await.unwrap(), Some("vod:BV1GJ411x7h7".into()));
        assert_eq!(bili.match_input("https://b23.tv/abc123").await.unwrap(), Some("b23:abc123".into()));

        let twitch = LoadedPlugin::load_from_dir(root.join("twitch"), &ProxyPolicy::Direct, HashMap::new())
            .await
            .expect("twitch plugin must load");
        assert_eq!(twitch.match_input("https://www.twitch.tv/ESL_DOTA2").await.unwrap(), Some("esl_dota2".into()));
        assert_eq!(twitch.match_input("twitch:shroud").await.unwrap(), Some("shroud".into()));

        let yt = LoadedPlugin::load_from_dir(root.join("youtube"), &ProxyPolicy::Direct, HashMap::new())
            .await
            .expect("youtube plugin must load");
        assert_eq!(yt.match_input("https://www.youtube.com/watch?v=jfKfPfyJRdk").await.unwrap(), Some("jfKfPfyJRdk".into()));
        assert_eq!(yt.match_input("https://youtu.be/jfKfPfyJRdk").await.unwrap(), Some("jfKfPfyJRdk".into()));
        assert_eq!(yt.match_input("https://www.youtube.com/shorts/jfKfPfyJRdk").await.unwrap(), Some("jfKfPfyJRdk".into()));
        assert_eq!(yt.match_input("https://www.youtube.com/@LofiGirl/live").await.unwrap(), Some("@LofiGirl".into()));

        let douyu = LoadedPlugin::load_from_dir(root.join("douyu"), &ProxyPolicy::Direct, HashMap::new())
            .await
            .expect("douyu plugin must load");
        assert_eq!(douyu.match_input("https://www.douyu.com/9999").await.unwrap(), Some("9999".into()));
        assert_eq!(douyu.match_input("https://www.douyu.com/topic/lpl?rid=288016").await.unwrap(), Some("288016".into()));
        assert_eq!(douyu.match_input("douyu:6657").await.unwrap(), Some("6657".into()));

        let huya = LoadedPlugin::load_from_dir(root.join("huya"), &ProxyPolicy::Direct, HashMap::new())
            .await
            .expect("huya plugin must load");
        assert_eq!(huya.match_input("https://www.huya.com/10188").await.unwrap(), Some("10188".into()));
        assert_eq!(huya.match_input("https://m.huya.com/lpl?from=share").await.unwrap(), Some("lpl".into()));
        assert_eq!(huya.match_input("huya:660000").await.unwrap(), Some("660000".into()));
        assert_eq!(huya.match_input("https://www.huya.com/g/lol").await.unwrap(), None);

        let douyin = LoadedPlugin::load_from_dir(root.join("douyin"), &ProxyPolicy::Direct, HashMap::new())
            .await
            .expect("douyin plugin must load");
        assert_eq!(douyin.match_input("https://live.douyin.com/80017709309").await.unwrap(), Some("80017709309".into()));
        assert_eq!(douyin.match_input("https://live.douyin.com/557481980778?enter_from_merge=web").await.unwrap(), Some("557481980778".into()));
        assert_eq!(douyin.match_input("https://www.douyin.com/video/7372484719365098803").await.unwrap(), Some("dyvid:7372484719365098803".into()));
        assert_eq!(douyin.match_input("https://v.douyin.com/iTest123/").await.unwrap(), Some("short:iTest123".into()));
        assert_eq!(douyin.match_input("douyin:80017709309").await.unwrap(), Some("80017709309".into()));
        assert_eq!(douyin.match_input("dy:557481980778").await.unwrap(), Some("557481980778".into()));
        assert_eq!(douyin.match_input("https://www.tiktok.com/@tiktok/live").await.unwrap(), Some("ttlive:tiktok".into()));
        assert_eq!(douyin.match_input("tiktok:tiktok").await.unwrap(), Some("ttlive:tiktok".into()));
        assert_eq!(douyin.match_input("https://www.tiktok.com/@scout2015/video/6718335390845095173").await.unwrap(), Some("ttvid:https://www.tiktok.com/@scout2015/video/6718335390845095173".into()));
        assert_eq!(douyin.match_input("https://vm.tiktok.com/ZM8abc123/").await.unwrap(), Some("ttshort:https://vm.tiktok.com/ZM8abc123/".into()));
    }

    #[tokio::test]
    #[ignore]
    async fn live_smoke_tiktok_and_vod_plugins() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins");

        // 1. TikTok hot mode + TikTok video resolution
        let mut tt_cfg = HashMap::new();
        tt_cfg.insert("region_mode".into(), "tiktok".into());
        let dy_tt = LoadedPlugin::load_from_dir_with_config(
            root.join("douyin"),
            &ProxyPolicy::InheritSystem,
            HashMap::new(),
            tt_cfg,
        )
        .await
        .expect("douyin/tiktok plugin must load");
        let tt_hot = dy_tt.get_hot_rooms(4).await.expect("tiktok hot items");
        assert!(!tt_hot.is_empty(), "expected TikTok hot items");
        let tt_first = &tt_hot[0];
        let tt_streams = dy_tt
            .get_streams(&tt_first.room_id, &StreamOptions::default())
            .await
            .expect("tiktok video streams");
        assert!(!tt_streams.is_empty(), "expected playable TikTok video streams");
        println!(
            "TikTok smoke OK: hot={}, first={} ({}) streams={:?}",
            tt_hot.len(),
            tt_first.room_id,
            tt_first.anchor_name,
            tt_streams.iter().map(|s| s.label.as_str()).collect::<Vec<_>>()
        );

        // 2. Bilibili VOD (BV1GJ411x7h7) with paired DASH audio
        let bili = LoadedPlugin::load_from_dir(
            root.join("bilibili"),
            &ProxyPolicy::InheritSystem,
            HashMap::new(),
        )
        .await
        .expect("bilibili plugin must load");
        let bv_info = bili.get_room_info("vod:BV1GJ411x7h7").await.expect("bili vod info");
        let bv_streams = bili
            .get_streams("vod:BV1GJ411x7h7", &StreamOptions::default())
            .await
            .expect("bili vod streams");
        assert!(!bv_streams.is_empty(), "expected playable Bilibili VOD streams");
        println!(
            "Bilibili VOD smoke OK: title={} status={:?} streams={:?}",
            bv_info.title,
            bv_info.status,
            bv_streams
                .iter()
                .map(|s| format!("{}(audio={})", s.label, s.audio_url.is_some()))
                .collect::<Vec<_>>()
        );

        // 3. YouTube VOD (dQw4w9WgXcQ) with paired adaptive audio
        let yt = LoadedPlugin::load_from_dir(
            root.join("youtube"),
            &ProxyPolicy::InheritSystem,
            HashMap::new(),
        )
        .await
        .expect("youtube plugin must load");
        let yt_info = yt.get_room_info("dQw4w9WgXcQ").await.expect("yt vod info");
        let yt_streams = yt
            .get_streams("dQw4w9WgXcQ", &StreamOptions::default())
            .await
            .expect("yt vod streams");
        assert!(!yt_streams.is_empty(), "expected playable YouTube VOD streams");
        println!(
            "YouTube VOD smoke OK: title={} status={:?} streams={:?}",
            yt_info.title,
            yt_info.status,
            yt_streams
                .iter()
                .take(4)
                .map(|s| format!("{}(audio={})", s.label, s.audio_url.is_some()))
                .collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    #[ignore]
    async fn live_smoke_huya_plugin() {
        let _ = tracing_subscriber::fmt().with_env_filter("info").try_init();
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let huya = LoadedPlugin::load_from_dir(
            root.join("huya"),
            &ProxyPolicy::InheritSystem,
            HashMap::new(),
        )
        .await
        .expect("huya plugin must load");

        let hot = huya.get_hot_rooms(6).await.expect("huya get_hot_rooms");
        assert!(!hot.is_empty(), "expected live Huya hot rooms");
        let first = &hot[0];
        let (room, streams) = huya
            .resolve_v2(&first.room_id, &StreamOptions::default())
            .await
            .expect("huya resolve")
            .expect("huya resolve_v2 must return Some");
        assert!(!streams.is_empty(), "expected playable Huya streams");

        // Verify signed FLV stream URL returns HTTP 200 from CDN
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap();
        let mut req = client.get(&streams[0].url);
        for (k, v) in &streams[0].headers {
            req = req.header(k, v);
        }
        let resp = req.send().await.expect("huya stream HTTP request");
        assert!(
            resp.status().is_success(),
            "huya stream returned HTTP {}",
            resp.status()
        );
        let stream_status = resp.status();
        drop(resp);

        // Verify Tars WebSocket danmaku connects and receives live chat messages
        let mut rx = huya
            .start_danmaku_session("smoke-huya", &room.room_id)
            .await
            .expect("huya danmaku session");
        let mut got = Vec::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while got.len() < 3 && tokio::time::Instant::now() < deadline {
            tokio::select! {
                _ = huya._runtime.idle() => {}
                msg = tokio::time::timeout(std::time::Duration::from_secs(4), rx.recv()) => {
                    match msg {
                        Ok(Some(ev)) => got.push(format!("{}: {}", ev.sender.as_deref().unwrap_or(""), ev.plain_text())),
                        _ => break,
                    }
                }
            }
        }
        let _ = huya.stop_danmaku_session("smoke-huya").await;

        println!(
            "Huya live smoke OK: hot={}, room={} ({}) status={:?} streams={} ({:?}) flv_http={} danmaku_recv={:?}",
            hot.len(),
            room.room_id,
            room.anchor_name,
            room.status,
            streams.len(),
            streams.iter().map(|s| format!("{}[{}]", s.label, s.line_name.as_deref().unwrap_or(""))).collect::<Vec<_>>(),
            stream_status,
            got
        );
    }

    #[tokio::test]
    #[ignore]
    async fn douyin_live_smoke_hot_rooms_and_streams() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let douyin = LoadedPlugin::load_from_dir(
            root.join("douyin"),
            &ProxyPolicy::InheritSystem,
            HashMap::new(),
        )
        .await
        .expect("douyin plugin must load");
        let hot = douyin.get_hot_rooms(8).await.expect("get_hot_rooms");
        assert!(!hot.is_empty(), "expected non-empty Douyin hot rooms");
        let first = &hot[0];
        let info = douyin
            .get_room_info(&first.room_id)
            .await
            .expect("get_room_info");
        let streams = douyin
            .get_streams(&first.room_id, &StreamOptions::default())
            .await
            .expect("get_streams");
        println!(
            "Douyin live smoke OK: hot={}, first={} ({}) status={:?} streams={:?}",
            hot.len(),
            info.room_id,
            info.anchor_name,
            info.status,
            streams
                .iter()
                .map(|s| format!("{}[{:?}]", s.label, s.protocol))
                .collect::<Vec<_>>()
        );
        assert!(!streams.is_empty(), "expected playable streams for live hot room");
    }

    #[tokio::test]
    async fn share_text_and_short_url_matching_across_all_plugins() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let load = |name: &str| {
            let name = name.to_string();
            let dir = root.join(&name);
            async move {
                LoadedPlugin::load_from_dir(dir, &ProxyPolicy::Direct, HashMap::new())
                    .await
                    .unwrap_or_else(|e| panic!("failed to load {name}: {e}"))
            }
        };

        let bili = load("bilibili").await;
        let yt = load("youtube").await;
        let douyin = load("douyin").await;
        let twitch = load("twitch").await;
        let douyu = load("douyu").await;
        let huya = load("huya").await;

        // Bilibili: share snippet + bili2233.cn + locale path + bvid query
        let norm_bili = maclive_core::normalize_room_input(
            "【4K 60FPS SGY 起风了-哔哩哔哩】 https://bili2233.cn/WJhOgrB",
        );
        assert_eq!(norm_bili, "https://bili2233.cn/WJhOgrB");
        assert_eq!(
            bili.match_input(&norm_bili).await.unwrap().as_deref(),
            Some("b23:bili2233.cn/WJhOgrB")
        );
        assert_eq!(
            bili.match_input("https://www.bilibili.com/zh-Hans/video/BV1qUsU6cEhM?p=2")
                .await
                .unwrap()
                .as_deref(),
            Some("vod:BV1qUsU6cEhM:p2")
        );
        assert_eq!(
            bili.match_input("https://www.bilibili.com/list/watchlater?bvid=BV1qUsU6cEhM")
                .await
                .unwrap()
                .as_deref(),
            Some("vod:BV1qUsU6cEhM")
        );
        assert_eq!(
            bili.match_input("https://b23.tv/BV1qUsU6cEhM")
                .await
                .unwrap()
                .as_deref(),
            Some("vod:BV1qUsU6cEhM")
        );

        // YouTube: music, embed, channel handle without /live, prev= boundary bug
        assert_eq!(
            yt.match_input("https://music.youtube.com/watch?prev=11111111111&v=jfKfPfyJRdk&si=xyz")
                .await
                .unwrap()
                .as_deref(),
            Some("jfKfPfyJRdk")
        );
        assert_eq!(
            yt.match_input("https://www.youtube-nocookie.com/embed/jfKfPfyJRdk")
                .await
                .unwrap()
                .as_deref(),
            Some("jfKfPfyJRdk")
        );
        assert_eq!(
            yt.match_input("https://www.youtube.com/@LofiGirl")
                .await
                .unwrap()
                .as_deref(),
            Some("@LofiGirl")
        );
        assert_eq!(
            yt.match_input("https://www.youtube.com/@LofiGirl/videos")
                .await
                .unwrap(),
            None
        );

        // Douyin & TikTok: noisy share text + tiktok.com/t/ + root/live
        let norm_dy = maclive_core::normalize_room_input(
            "4.61 复制打开抖音，看看【某某】 https://v.douyin.com/iYabc123/ 05/12 r@R.kC oqE:/",
        );
        assert_eq!(
            douyin.match_input(&norm_dy).await.unwrap().as_deref(),
            Some("short:iYabc123")
        );
        assert_eq!(
            douyin
                .match_input("https://www.tiktok.com/t/ZP8abc123/")
                .await
                .unwrap()
                .as_deref(),
            Some("ttshort:https://www.tiktok.com/t/ZP8abc123/")
        );
        assert_eq!(
            douyin
                .match_input("https://www.douyin.com/root/live/123456789")
                .await
                .unwrap()
                .as_deref(),
            Some("123456789")
        );

        // Twitch: player/popout support + clips.twitch.tv NOT falsely matched
        assert_eq!(
            twitch
                .match_input("https://player.twitch.tv/?channel=esl_dota2&parent=example.com")
                .await
                .unwrap()
                .as_deref(),
            Some("esl_dota2")
        );
        assert_eq!(
            twitch
                .match_input("https://www.twitch.tv/popout/esl_dota2/chat")
                .await
                .unwrap()
                .as_deref(),
            Some("esl_dota2")
        );
        assert_eq!(
            twitch
                .match_input("https://clips.twitch.tv/FunnyClipSlug")
                .await
                .unwrap(),
            None
        );

        // Douyu & Huya: mobile/iframe share links
        assert_eq!(
            douyu
                .match_input("https://m.douyu.com/room/share/9999?dyshid=abc")
                .await
                .unwrap()
                .as_deref(),
            Some("9999")
        );
        let norm_huya = maclive_core::normalize_room_input(
            "【DANK1NG】正在虎牙直播，快来看看！https://m.huya.com/10188",
        );
        assert_eq!(
            huya.match_input(&norm_huya).await.unwrap().as_deref(),
            Some("10188")
        );
        assert_eq!(
            huya.match_input("https://liveshare.huya.com/iframe/10188")
                .await
                .unwrap()
                .as_deref(),
            Some("10188")
        );
    }

    #[tokio::test]
    #[ignore]
    async fn live_smoke_bilibili_share_bili2233() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let bili = LoadedPlugin::load_from_dir(
            root.join("bilibili"),
            &ProxyPolicy::InheritSystem,
            HashMap::new(),
        )
        .await
        .expect("bilibili plugin must load");

        let raw_share = "【4K 60FPS SGY 起风了-哔哩哔哩】 https://bili2233.cn/WJhOgrB";
        let normalized = maclive_core::normalize_room_input(raw_share);
        assert_eq!(normalized, "https://bili2233.cn/WJhOgrB");

        let matched = bili
            .match_input(&normalized)
            .await
            .expect("match_input")
            .expect("bilibili must match bili2233.cn");
        let room = bili.get_room_info(&matched).await.expect("get_room_info");
        let streams = bili
            .get_streams(&room.room_id, &StreamOptions::default())
            .await
            .expect("get_streams");

        assert!(!streams.is_empty(), "expected playable streams for bili2233.cn video");
        println!(
            "Bilibili share smoke OK: room_id={} title={} anchor={} streams={:?}",
            room.room_id,
            room.title,
            room.anchor_name,
            streams
                .iter()
                .map(|s| format!("{}[{:?}]", s.label, s.codec))
                .collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    #[ignore]
    async fn live_smoke_youtube_live_and_vod() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let yt = LoadedPlugin::load_from_dir(
            root.join("youtube"),
            &ProxyPolicy::InheritSystem,
            HashMap::new(),
        )
        .await
        .expect("youtube plugin must load");

        let live_info = yt.get_room_info("wnPUOvn2kZI").await.expect("yt live info");
        let live_streams = yt
            .get_streams("wnPUOvn2kZI", &StreamOptions::default())
            .await
            .expect("yt live streams");
        assert!(!live_streams.is_empty(), "expected live HLS streams");
        let top_ua = live_streams[0]
            .headers
            .get("User-Agent")
            .cloned()
            .unwrap_or_default();
        assert!(
            top_ua.contains("com.google.android.youtube/"),
            "expected ANDROID UA for live stream, got: {top_ua}"
        );
        assert!(
            !live_streams[0].headers.contains_key("Origin"),
            "native ANDROID stream should not send browser Origin header"
        );

        let vod_streams = yt
            .get_streams("dQw4w9WgXcQ", &StreamOptions::default())
            .await
            .expect("yt vod streams");
        assert!(!vod_streams.is_empty(), "expected VOD streams");

        println!(
            "YouTube live+vod smoke OK: live={} status={:?} top={} ua={} | vod_tiers={}",
            live_info.title,
            live_info.status,
            live_streams[0].label,
            top_ua,
            vod_streams.len()
        );
    }
}
