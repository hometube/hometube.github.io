import type {
  User,
  Video,
  Music,
  Playlist,
  Channel,
  Subscription,
  CacheRule,
  ExportBody,
  HtMetadata,
  SwCacheStatus,
  ProviderType,
} from "../types";

export abstract class DataProvider {
  abstract get type(): ProviderType;
  abstract get name(): string;

  abstract get<T = any>(path: string, query?: Record<string, any>): Promise<T>;
  abstract post<T = any>(path: string, body?: any): Promise<T>;
  abstract put<T = any>(path: string, body?: any): Promise<T>;
  abstract delete<T = any>(path: string): Promise<T>;

  abstract exchangeToken(token: string): Promise<string>;
  abstract ping(): Promise<boolean>;

  isReachable(): boolean | null {
    return null;
  }

  abstract getVideoUrl(video: Video): string | Promise<string | null>;
  abstract getMusicUrl(song: Music): string | Promise<string | null>;
  abstract releaseUrl(url: string): void;
  abstract releaseAllUrls(): void;

  abstract getMetadata(): Promise<HtMetadata>;
  abstract exportData(body: ExportBody): Promise<string>;
  abstract importData(file: any): Promise<{ ok: boolean; summary: string }>;

  /** Downloads the server-built shared .ht (GET /api/share) to a local file
   *  and returns its URI. Server mode only — local mode throws. */
  async exportShare(
    _query: Record<string, string | number>,
    _fileName: string
  ): Promise<string> {
    throw new Error("Sharing songs and playlists requires server mode.");
  }

  /** Merges a shared .ht (hometube-share-*.ht) into the server library,
   *  re-homing the rows onto `userId` so they show in this user's library.
   *  Server mode only — local mode throws. */
  async importShareData(
    _file: any,
    _userId: number
  ): Promise<{ ok: boolean; summary: string }> {
    throw new Error("Merging shared files requires server mode.");
  }

  abstract cache(path: string, options?: Partial<CacheRule>): Promise<any>;
  abstract checkCache(paths: string[]): Promise<SwCacheStatus>;
  abstract downloadFile(url: string, filename: string): Promise<void>;

  async uncache(_path: string): Promise<void> {
    // No-op for providers that do not keep a device cache.
  }

  setRequestTimeout(_seconds: number): void {
    // No-op for providers that do not make server requests.
  }

  setReachable(_online: boolean): void {
    // No-op for providers that do not make server requests.
  }

  async updateCachedList<T = any>(
    _path: string,
    _query: Record<string, any>,
    _predicate: (item: T) => boolean,
    _update: (item: T) => T,
    _remove = false
  ): Promise<void> {
    // No-op for providers that do not maintain a server response cache.
  }

  buildUrl(base: string, path: string, query?: Record<string, any>): string {
    let url = `${base.replace(/\/+$/, "")}/${path.replace(/^\//, "")}`;
    if (query) {
      const params = new URLSearchParams();
      for (const [k, v] of Object.entries(query)) {
        if (v !== undefined && v !== null) {
          params.append(k, String(v));
        }
      }
      const qs = params.toString();
      if (qs) url += `?${qs}`;
    }
    return url;
  }

  async fetchJson<T>(
    url: string,
    options: RequestInit = {}
  ): Promise<T> {
    const res = await fetch(url, {
      headers: { "Content-Type": "application/json", ...options.headers },
      ...options,
    });
    if (!res.ok) {
      const text = await res.text();
      throw new Error(`HTTP ${res.status}: ${text}`);
    }
    return res.json();
  }

  protected parsePath(path: string): {
    store: string;
    id?: string;
    action?: string;
  } {
    const parts = path.replace(/^\/+/, "").split("/");
    const store = parts[0];
    if (parts.length === 1) return { store };
    if (parts.length === 2) return { store, id: parts[1] };
    return { store, id: parts[1], action: parts[2] };
  }
}
