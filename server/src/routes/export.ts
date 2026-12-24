// Slice 6 routes: .ht export/import. Zip layout and metadata shape mirror
// main.py exactly: metadata.json (version 2, serialized rows per table) plus
// videos/ and music/ media files. FKs are remapped through old_id -> new_id
// tables on import; settings never overwrite existing keys and jwt_secret is
// skipped so importing another instance's backup cannot break auth.
import { readFileSync, existsSync } from "node:fs";
import { join } from "node:path";
import { strToU8, unzipSync, zipSync } from "fflate";
import type { Context, Hono } from "hono";
import type { Env } from "../app";
import { serialize, type Row } from "../db";
import { fail, HttpError } from "../errors";
import { downloadsDir } from "../paths";
import { importHt, sqlDatetime } from "../hts";

type App = Hono<Env>;

// datetime.utcnow().isoformat() — microseconds, no Z.
function utcNowIso(): string {
  return new Date().toISOString().replace("Z", "");
}

function exportFilename(): string {
  const s = new Date().toISOString().replace(/[-:]/g, "").replace("T", "-").slice(0, 15);
  return `hometube-export-${s}.ht`;
}

// Share-file naming: the receiving mobile app routes on this prefix (its
// picker can't read metadata.json without buffering the whole zip).
function shareFilename(name: string | null | undefined): string {
  const slug =
    String(name ?? "")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 40) || "share";
  return `hometube-share-${slug}.ht`;
}

// Unzip + parse an uploaded .ht. Shared by /api/import and /api/import/share.
async function parseHtUpload(
  file: unknown,
): Promise<{ metadata: Record<string, any>; entries: Record<string, Uint8Array> }> {
  if (!(file instanceof File) || !String(file.name ?? "").endsWith(".ht")) {
    fail(400, "File must have .ht extension");
  }
  let entries: Record<string, Uint8Array>;
  try {
    entries = unzipSync(new Uint8Array(await (file as File).arrayBuffer()));
  } catch (e) {
    fail(400, `Import failed: ${e instanceof Error ? e.message : String(e)}`);
  }
  if (!entries["metadata.json"]) fail(400, "Invalid .ht file: missing metadata.json");
  let metadata: Record<string, any>;
  try {
    metadata = JSON.parse(new TextDecoder().decode(entries["metadata.json"]));
  } catch {
    fail(400, "Import failed: metadata.json is not valid JSON");
  }
  return { metadata, entries };
}

interface ExportBody {
  type?: string;
  user_id?: number | null;
  date_from?: string | null;
  date_to?: string | null;
  video_ids?: number[] | null;
  music_ids?: number[] | null;
}

function mediaRows(
  c: Context<Env>,
  table: "videos" | "music",
  data: ExportBody,
  kind: "videos" | "music",
): Row[] {
  // type gate: videos rows only for "videos"/"all", music rows only for
  // "music"/"all" (Python's q.filter(False) branch yields nothing).
  const wanted = kind === "videos" ? data.type === "videos" || data.type === "all" : data.type === "music" || data.type === "all";
  if (!wanted) return [];
  const conds: string[] = [];
  const params: (string | number)[] = [];
  if (data.user_id) {
    conds.push("added_by = ?");
    params.push(Number(data.user_id));
  }
  const ids = kind === "videos" ? data.video_ids : data.music_ids;
  if (ids && ids.length) {
    conds.push(`id IN (${ids.map(() => "?").join(",")})`);
    params.push(...ids.map(Number));
  }
  if (data.date_from) {
    conds.push("created_at >= ?");
    params.push(sqlDatetime(String(data.date_from)));
  }
  if (data.date_to) {
    conds.push("created_at <= ?");
    params.push(sqlDatetime(String(data.date_to)));
  }
  const where = conds.length ? ` WHERE ${conds.join(" AND ")}` : "";
  return c.env.db.query<Row, (string | number)[]>(`SELECT * FROM ${table}${where}`).all(...params);
}

function userScoped(
  c: Context<Env>,
  table: string,
  column: string | null,
  userId: number | null | undefined,
): Row[] {
  if (column && userId) {
    return c.env.db
      .query<Row, [number]>(`SELECT * FROM ${table} WHERE ${column} = ?`)
      .all(Number(userId));
  }
  return c.env.db.query<Row, []>(`SELECT * FROM ${table}`).all();
}

export function registerExportImport(app: App) {
  app.post("/api/export", async (c) => {
    // FastAPI uses body defaults for a missing/invalid JSON body; mirror {}.
    const data = ((await c.req.json().catch(() => ({}))) as ExportBody) ?? {};
    const userId = data.user_id == null ? null : Number(data.user_id);
    const type = data.type ?? "all";

    const videos = mediaRows(c, "videos", { ...data, type }, "videos").map(serialize);
    const music = mediaRows(c, "music", { ...data, type }, "music").map(serialize);
    const metadata: Record<string, unknown> = {
      version: 2,
      exported_at: utcNowIso(),
      users: userScoped(c, "users", "id", userId).map(serialize),
      channels: userScoped(c, "channels", null, null).map(serialize),
      subscriptions: userScoped(c, "subscriptions", "user_id", userId).map(serialize),
      videos,
      music,
      playlists: userScoped(c, "playlists", "user_id", userId).map(serialize),
      settings: userScoped(c, "settings", null, null).map(serialize),
    };

    const entries: Record<string, Uint8Array> = {
      "metadata.json": strToU8(JSON.stringify(metadata, null, 2)),
    };
    const vDir = join(downloadsDir(), "videos");
    const mDir = join(downloadsDir(), "music");
    for (const v of videos) {
      if (!(v.downloaded && (v.filename || v.video_id))) continue;
      const fname = String(v.filename || `${v.video_id}.mp4`);
      const path = join(vDir, fname);
      if (existsSync(path)) entries[`videos/${fname}`] = new Uint8Array(readFileSync(path));
    }
    for (const m of music) {
      if (!m.filename) continue;
      const path = join(mDir, String(m.filename));
      if (existsSync(path)) entries[`music/${m.filename}`] = new Uint8Array(readFileSync(path));
    }

    const bytes = zipSync(entries);
    return new Response(bytes, {
      headers: {
        "content-type": "application/zip",
        "content-disposition": `attachment; filename="${exportFilename()}"`,
      },
    });
  });

  app.post("/api/import", async (c) => {
    const form = await c.req.parseBody();
    const { metadata, entries } = await parseHtUpload(form.file);

    const { summary } = (() => {
      try {
        return importHt(c.env.db, metadata as Record<string, Row[]>, entries);
      } catch (e) {
        if (e instanceof HttpError) fail(e.status, e.message);
        fail(400, `Import failed: ${e instanceof Error ? e.message : String(e)}`);
      }
    })();

    return c.json({ ok: true, summary });
  });

  // Shared-playlist/song import: same core as /api/import, but every inserted
  // music/playlist row is re-homed onto `user_id` (the receiver's current
  // user) so shared items appear in THEIR library, not the sender's. Only
  // .ht files built by GET /api/share (metadata.shared) are accepted here.
  app.post("/api/import/share", async (c) => {
    const form = await c.req.parseBody();
    const claimUserId = Number(form.user_id);
    if (!Number.isInteger(claimUserId) || claimUserId <= 0) {
      fail(400, "user_id is required");
    }
    if (!c.env.db.query("SELECT id FROM users WHERE id = ?").get(claimUserId)) {
      fail(400, "Unknown user");
    }
    const { metadata, entries } = await parseHtUpload(form.file);
    if (metadata.shared !== true) {
      fail(400, "This is not a shared file — use the regular Import for full .ht files");
    }

    const { summary } = (() => {
      try {
        return importHt(
          c.env.db,
          metadata as Record<string, Row[]>,
          entries,
          undefined,
          claimUserId,
        );
      } catch (e) {
        if (e instanceof HttpError) fail(e.status, e.message);
        fail(400, `Import failed: ${e instanceof Error ? e.message : String(e)}`);
      }
    })();

    return c.json({ ok: true, summary });
  });

  // ---- Sharing ----
  // GET /api/share?playlist_id=N | ?music_id=N builds a minimal .ht: just the
  // music rows (ownership/channel/legacy-playlist fields stripped) plus — for
  // playlists — the playlist with memberships renumbered onto the included
  // rows. Media files are embedded when present; rows without files keep
  // their url so the receiver can fetch them lazily. metadata.shared marks
  // it for /api/import/share.
  app.get("/api/share", (c) => {
    const playlistId = c.req.query("playlist_id");
    const musicId = c.req.query("music_id");
    if (!playlistId && !musicId) fail(400, "playlist_id or music_id is required");

    let musicRows: Row[] = [];
    let playlistRow: Row | null = null;
    let songIds: number[] = [];

    if (playlistId) {
      playlistRow = c.env.db
        .query<Row, [number]>("SELECT * FROM playlists WHERE id = ?")
        .get(Number(playlistId));
      if (!playlistRow) fail(404, "Playlist not found");
      if (String(playlistRow.kind ?? "music") === "video") {
        fail(400, "Video playlist sharing isn't supported yet");
      }
      let songs: any[] = [];
      try {
        songs = playlistRow.songs ? JSON.parse(String(playlistRow.songs)) : [];
      } catch {
        songs = [];
      }
      if (!Array.isArray(songs)) songs = [];
      if (songs.some((s) => s && s.video_id != null)) {
        fail(400, "Video playlist sharing isn't supported yet");
      }
      songIds = songs
        .map((s) => (s && s.music_id != null ? Number(s.music_id) : null))
        .filter((x): x is number => x != null);
      if (!songIds.length) fail(400, "Playlist has no songs to share");
      const byId = new Map<number, Row>();
      for (const id of songIds) {
        const row = c.env.db.query<Row, [number]>("SELECT * FROM music WHERE id = ?").get(id);
        if (row && !byId.has(id)) byId.set(id, row);
      }
      musicRows = songIds.filter((id) => byId.has(id)).map((id) => byId.get(id)!);
    } else {
      const row = c.env.db
        .query<Row, [number]>("SELECT * FROM music WHERE id = ?")
        .get(Number(musicId));
      if (!row) fail(404, "Song not found");
      musicRows = [row];
    }

    // Strip anything that would dangle or leak on the receiver: ownership,
    // channel refs, legacy playlist links. The import re-homes the rest.
    const music: any[] = musicRows.map((m) => ({
      ...serialize(m),
      added_by: null,
      channel_id: null,
      playlist_id: null,
      is_playlist: false,
    }));

    const playlists = playlistRow
      ? [
          {
            id: playlistRow.id,
            name: playlistRow.name,
            kind: String(playlistRow.kind ?? "music"),
            user_id: null,
            created_at: playlistRow.created_at,
            songs: music.map((m: any, i: number) => ({ music_id: m.id, position: i })),
          },
        ]
      : [];

    const metadata = {
      version: 2,
      exported_at: utcNowIso(),
      shared: true,
      users: [],
      channels: [],
      subscriptions: [],
      videos: [],
      music,
      playlists,
      settings: [],
    };

    const entries: Record<string, Uint8Array> = {
      "metadata.json": strToU8(JSON.stringify(metadata, null, 2)),
    };
    const mDir = join(downloadsDir(), "music");
    for (const m of music) {
      if (!m.filename) continue;
      const path = join(mDir, String(m.filename));
      if (existsSync(path)) entries[`music/${m.filename}`] = new Uint8Array(readFileSync(path));
    }

    const bytes = zipSync(entries);
    const fname = shareFilename(
      playlistRow ? playlistRow.name : (music[0] as any)?.title,
    );
    return new Response(bytes, {
      headers: {
        "content-type": "application/zip",
        "content-disposition": `attachment; filename="${fname}"`,
      },
    });
  });
}
