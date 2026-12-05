export type LiveStatus = "live" | "offline" | "replay" | "unknown";

export interface RoomInfo {
  platform: string;
  roomId: string;
  title: string;
  anchorName: string;
  anchorAvatar?: string;
  coverUrl?: string;
  category?: string;
  status: LiveStatus;
  viewerCount?: number;
  url: string;
}

export interface StreamOptions {
  preferredQuality?: string;
  preferredProtocol?: "hls" | "flv" | "dash" | "auto";
  preferredCodec?: "hevc" | "avc" | "av1" | "auto";
}

export interface StreamSource {
  id: string;
  label: string;
  quality: number;
  lineName?: string;
  protocol: "hls" | "flv" | "dash" | "other";
  codec?: string;
  url: string;
  /** Optional separated audio track URL (e.g. Bilibili / YouTube DASH adaptive streams). */
  audioUrl?: string;
  headers?: Record<string, string>;
  /** Mark high-bitrate tiers that require user login (shown in muted gray). */
  requiresLogin?: boolean;
}

export type MessageSegment =
  | { type: "text"; text: string }
  | {
      type: "emote";
      id: string;
      name: string;
      url: string;
      animated: boolean;
      width?: number;
      height?: number;
    };

export type DanmakuKind =
  | "scroll"
  | "top"
  | "bottom"
  | "superchat"
  | "gift"
  | "system";

export interface DanmakuEvent {
  id?: string;
  kind: DanmakuKind;
  sender?: string;
  senderColor?: string;
  color?: string;
  segments: MessageSegment[];
  priceLabel?: string;
  timestampMs: number;
}

export interface HttpRequest {
  url: string;
  method?: "GET" | "POST" | "PUT" | "DELETE" | "HEAD";
  headers?: Record<string, string>;
  body?: string;
  timeoutMs?: number;
  followRedirects?: boolean;
}

export interface HttpResponse {
  status: number;
  headers: Record<string, string>;
  setCookies: string[];
  bodyText: string;
}

export interface WsHandle {
  sendText(data: string): Promise<void>;
  sendBinary(bytes: Uint8Array | number[]): Promise<void>;
  recv(): Promise<
    | { kind: "text"; data: string }
    | { kind: "binary"; data: Uint8Array }
    | { kind: "closed" }
  >;
  close(): Promise<void>;
}

export interface PluginContext {
  readonly pluginId: string;
  http: {
    fetch(req: HttpRequest): Promise<HttpResponse>;
  };
  ws: {
    connect(url: string, headers?: Record<string, string>): Promise<WsHandle>;
  };
  compress: {
    zlibDecompress(data: Uint8Array | number[]): Uint8Array;
    brotliDecompress(data: Uint8Array | number[]): Uint8Array;
    gzipDecompress(data: Uint8Array | number[]): Uint8Array;
  };
  crypto: {
    md5Hex(input: string): string;
    sha256Hex(input: string): string;
  };
  auth: {
    /** Reads user cookie strictly scoped to domains declared in manifest.permissions.cookies */
    getCookie(domain: string): string | null;
  };
  config: {
    /** Reads a user-configured setting declared in manifest.settingsSchema */
    get(key: string): string | null;
  };
  sleep(ms: number): Promise<void>;
  log(level: "debug" | "info" | "warn" | "error", message: string): void;
}

export interface DanmakuSession {
  close(): Promise<void>;
}

export interface ResolveResult {
  room: RoomInfo;
  streams: StreamSource[];
}

export interface PluginSettingOption {
  value: string;
  label: string;
}

export interface PluginSettingField {
  key: string;
  label: string;
  kind: "toggle" | "text" | "select";
  defaultValue?: string;
  description?: string;
  options?: PluginSettingOption[];
}

export interface PluginManifest {
  id: string;
  name: string;
  version: string;
  apiVersion: 1;
  entry: string;
  author?: string;
  description?: string;
  /** Glob patterns matched by MacLive Registry before installation (e.g. "*://*.huya.com/*"). */
  urlPatterns?: string[];
  permissions: {
    network: string[];
    cookies?: string[];
    websocket?: string[];
  };
  capabilities?: string[];
  /** Optional visual badge shown in the web Plugin Market (no web code edits needed). */
  badge?: {
    text?: string;
    color: string;
    colorEnd?: string;
  };
  /** Declarative settings rendered automatically in MacLive's Plugin Detail page. */
  settingsSchema?: PluginSettingField[];
}

/**
 * MacLive Plugin Contract:
 * - Minimal SDK v2 plugins only need `id`, `match(url)`, and `resolve(roomId, ctx)` (~25 lines!).
 * - Danmaku (`createDanmakuSession`) and `loginFlow` are completely optional.
 */
export interface LivePlugin {
  readonly id: string;
  match(input: string): string | null;
  /** Minimal single-call resolver (recommended for new community plugins). */
  resolve?(
    roomId: string,
    ctx: PluginContext,
    opts?: StreamOptions
  ): Promise<ResolveResult>;
  /** Legacy/granular room metadata resolver (optional if `resolve` is implemented). */
  getRoomInfo?(roomId: string, ctx: PluginContext): Promise<RoomInfo>;
  /** Legacy/granular stream resolver (optional if `resolve` is implemented). */
  getStreams?(
    roomId: string,
    opts: StreamOptions,
    ctx: PluginContext
  ): Promise<StreamSource[]>;
  /** Optional: returns currently trending live rooms for the plugin detail page. */
  getHotRooms?(limit: number, ctx: PluginContext): Promise<RoomInfo[]>;
  createDanmakuSession?(
    roomId: string,
    emit: (event: DanmakuEvent) => void,
    ctx: PluginContext
  ): Promise<DanmakuSession>;
  loginFlow?: {
    start(ctx: PluginContext): Promise<{ sessionId: string; qrUrl: string; hint?: string }>;
    poll(
      sessionId: string,
      ctx: PluginContext
    ): Promise<{ state: string; cookie?: string; domain?: string; message?: string }>;
  };
}
