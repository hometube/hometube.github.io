# AGENTS.md

Instructions for AI agents working on the HomeTube project.

## Project Structure

```
hometube/
├── install.sh                # One-shot install: bun (if missing), server deps, ht command
├── install.ps1               # Windows one-shot install (also winget-installs ffmpeg/yt-dlp/Deno)
├── .github/workflows/
│   ├── deploy.yml            # GitHub Pages deploy (docs/ only — documentation site)
│   └── desktop.yml           # Desktop builds (macOS dmg/zip + Windows nsis) + desktop-v* releases
├── server/                   # Bun + Hono server (the whole backend; no Python at runtime)
│   ├── src/
│   │   ├── index.ts          # Entry: tool PATH, schema, JWT secret, boot token, listen
│   │   ├── app.ts            # Hono factory, Env, auth middleware (loopback + pairing JWT)
│   │   ├── auth.ts           # HS256 JWT on WebCrypto, pairing tokens, lanIp
│   │   ├── db.ts             # bun:sqlite; SCHEMA byte-identical to the old SQLAlchemy DDL
│   │   ├── paths.ts          # data_dir/db/downloads resolution (env -> ~/.config/hometube/config.json -> ./data)
│   │   ├── cli.ts            # The `ht` command
│   │   ├── hts.ts            # Shared .ht import core (used by HTTP route + CLI)
│   │   ├── watchdog.ts       # HOMETUBE_WATCH_PARENT ppid poll / HOMETUBE_WATCH_STDIN EOF
│   │   ├── routes/           # core.ts, library.ts, media.ts, podcasts.ts, files.ts, export.ts
│   │   └── services/         # ytdlp.ts (spawns yt-dlp CLI), downloader.ts (job queue),
│   │                         # scheduler.ts (subscription checks + auto-delete)
│   ├── parity.sh             # Response-level regression harness (see Verify loop)
│   ├── htcmp.py              # Structural .ht comparator (used by parity)
│   └── seed_parity.py        # Seeds both parity data dirs
├── desktop/                   # Tauri v2 desktop app (all-in-one server host + UI)
│   ├── src/                   # Vue 3 UI: wizard → shell (Home faces/shelves, Playlists,
│   │                          #   Devices pairing, Settings = owner diagnostics)
│   ├── src-tauri/             # Rust shell: spawns/monitors the server sidecar, kills on exit
│   ├── package.json
│   └── vite.config.js
├── mobile/                    # React Native companion app (Expo SDK 56)
│   ├── app/                   # Expo Router file-based routing
│   │   ├── _layout.tsx        # Root layout with providers
│   │   ├── index.tsx          # Entry → redirect to welcome or tabs
│   │   ├── welcome/
│   │   │   ├── setup-backend.tsx    # Server/local mode choice
│   │   │   └── setup-user.tsx       # User selection/creation
│   │   └── (tabs)/
│   │       ├── _layout.tsx          # Stack navigator (nav via hamburger menu only)
│   │       ├── videos/              # Video feed, add, channel, player
│   │       ├── music/               # Music home, add, playlist, now-playing
│   │       └── settings/            # Settings, backend URL, export, import
│   ├── src/
│   │   ├── providers/               # DataProvider, ServerProvider, LocalProvider
│   │   ├── stores/                  # Zustand stores (user, music, video, ui)
│   │   ├── db/localDb.ts            # SQLite wrapper (mirrors the server schema)
│   │   ├── services/                # react-native-track-player setup
│   │   ├── components/              # HamburgerMenu, LoadingSpinner, EmptyState
│   │   ├── api.ts                   # Provider proxy
│   │   └── types.ts                 # Shared TypeScript interfaces
│   ├── app.json / babel.config.js / tsconfig.json
├── docs/                      # GitHub Pages site (static, documentation-only landing)
└── data/                      # Local dev data (gitignored): db.sqlite + downloads/
```

Retired (kept in git history, tag `python-backend-final`): the Python/FastAPI
`backend/` and the Vue PWA `frontend/`. The desktop app replaced the PWA as
the shipped UI; GitHub Pages is documentation-only.

## Development Commands

### Server (Bun + Hono)
```bash
cd server
bun install
bun run src/index.ts       # Run server (PORT env var overrides 8000)
bunx tsc --noEmit          # Typecheck
./parity.sh                # Offline regression harness (needs python-backend-final checkout, see Verify loop)
```

### CLI (`bun server/src/cli.ts` or `ht` after install)
```bash
ht install                  # Install the ht command to ~/.local/bin
ht init                     # Interactive setup (data dir, default user)
ht login <user>             # Switch active user (creates if not exists)
ht pair                     # Mint a one-time pairing token for connecting a device
ht download <url>           # Auto-detect video/music, download, store
ht download <url> --playlist "name"  # Download music into specific playlist
ht download <url> --type music       # Force music type
ht export -o backup.ht      # Export .ht file for active user
ht export --week            # Export last 7 days
ht export --month           # Export last 30 days
ht export --day             # Export last 24 hours
ht import backup.ht         # Import .ht file
ht import --music <folder>  # Import local music files (ffprobe metadata; mp3/webm/flac/wav/m4a/ogg/aac)
ht songs [remove ID_OR_NAME]              # List/remove music for active user
ht playlists [remove|add|update ...]      # List/manage playlists
ht videos [remove|watched|keep ...]       # List/manage videos
ht podcasts                 # List podcast feeds and standalone (unsubscribed) episodes
ht settings get             # Show server settings (e.g. auto_download)
ht settings set <key> <value>  # Set a server setting (e.g. ht settings set auto_download off)
ht serve [--host H] [--port P] # Start the server
ht update                   # git pull + bun install + yt-dlp update
ht mobile --build           # Build the Android APK (release by default)
ht mobile --build --release # Build, then publish the APK as a GitHub Release
ht mobile --release         # Publish the newest built APK to a GitHub Release
ht mobile --deploy          # Install the built APK onto a connected device
ht desktop --build [--clean] # Build sidecar + Tauri bundles locally (dmg on macOS, exe on Windows)
ht desktop --release [--tag] # Publish the local bundles to a GitHub Release (desktop-v<version>)
ht build-server [--clean]   # Compile the desktop sidecar: bun build --compile -> server/dist/
ht fixart [--data-dir DIR]  # Backfill missing album art for downloaded music

# Release signing (optional, one-time). Without it, release builds fall back to
# the debug keystore. The mobile/plugins/withReleaseSigning config plugin wires
# these into the generated android/app/build.gradle; --release needs the gh CLI.
#   keytool -genkeypair -v -keystore hometube.keystore -alias hometube \
#       -keyalg RSA -keysize 2048 -validity 10000
#   # ~/.gradle/gradle.properties:
#   RELEASE_STORE_FILE=/abs/path/to/hometube.keystore
#   RELEASE_STORE_PASSWORD=...
#   RELEASE_KEY_ALIAS=hometube
#   RELEASE_KEY_PASSWORD=...
```

### Desktop (Tauri v2)
```bash
cd desktop
npm install
npm run tauri dev    # Dev: starts Vite + the app window; shell auto-starts the server from ../server
ht build-server      # sidecar (bun --compile -> server/dist/hometube-server)
npm run tauri build  # production bundle (embeds the sidecar; build it first)
```
The Rust shell (`desktop/src-tauri`) spawns the server as a child process, tails
its logs, and kills it on app exit. Sidecar resolution order: `HOMETUBE_SERVER`
(explicit binary) → dev checkout `../../server` run with bun from PATH or
`~/.bun` (or `HOMETUBE_SERVER_DIR` pointing at the server dir) → the sidecar
bundled under the app's resources (`Resources/hometube-server/hometube-server[.exe]`).
`tauri.conf.json` bundles `server/dist/` as a resource, so the sidecar build
must succeed before `tauri build`. Port: `HOMETUBE_PORT` (default 8000).
See `docs/tauri-desktop-plan.md`.

**Releases** — two routes:
1. **CI**: bump the version (`tauri.conf.json` + `Cargo.toml`/`Cargo.lock`),
   commit, `git push desktop-v<version>` — `.github/workflows/desktop.yml`
   builds the macOS dmg + Windows nsis and publishes the GitHub Release.
2. **Local**: `ht desktop --build && ht desktop --release` publishes the
   locally-built bundles. Note: `gh release create` with a fresh tag *does*
   fire the tag-push workflow, so the command auto-cancels the triggered CI
   run to keep the local artifacts. Prefer this route when GitHub's arm64
   macOS runner pool is capacity-starved (seen twice on 2026-12-24).

**UI log capture**: `desktop/src/logger.js` forwards uncaught errors,
unhandled promise rejections, Vue component errors/warnings, failed resource
loads (incl. stale dynamic-import chunks), and `console.error/warn` through
the `ui_log` Tauri command into the same rolling log file as the
`[backend]`/`[desktop]` lines, prefixed `[ui:level]` (identical messages
within 5s are deduped). The file lives in the platform app-log dir — macOS
`~/Library/Logs/io.hometube.desktop/hometube-desktop.log`, Windows
`%LOCALAPPDATA%\io.hometube.desktop\logs\hometube-desktop.log`; Settings
shows the live stream and the path. For remote debugging, have the user send
that one file — it contains shell + server + UI logs together.

### Mobile (React Native / Expo)
```bash
cd mobile
npm install
npm start          # Start Expo dev server
npm run android    # Launch on Android
npm run ios        # Launch on iOS
npx tsc --noEmit   # TypeScript type check
```

### Verify loop (server)
```bash
cd server && bun install && bunx tsc --noEmit && ./parity.sh
```
`parity.sh` boots the Python backend (tag `python-backend-final` checkout of
`backend/`, port 8211) next to the JS server (port 8213) on seeded scratch data
copies and diffs every response; `PARITY_NET=1 ./parity.sh` adds live YouTube
calls (avoid back-to-back live runs — throttling). Never write to the repo
`data/`; parity uses seeded scratch copies under `$TMPDIR`.

## Code Conventions

- **Server**: TypeScript on Bun, Hono routes, `bun:sqlite` (no ORM), raw SQL
- **Desktop**: Tauri v2 (Rust shell) + Vue 3 UI
- **Mobile App**: React Native with Expo SDK 56, TypeScript, expo-router, Zustand
- **Icons**: @expo/vector-icons (Mobile)
- **Video Player**: expo-video (Mobile)
- **Audio Player**: react-native-track-player (Mobile)
- **API**: REST endpoints in `server/src/routes/*`; the mobile app calls through a provider proxy (`mobile/src/api.ts`)
- **Downloads**: yt-dlp CLI binary spawned in `server/src/services/ytdlp.ts` (progress parsed from `--newline` stderr; final file globbed by extractor `video_id`)
- **Provider Pattern**: `DataProvider` abstract interface; `ServerProvider` (HTTP) and `LocalProvider` (SQLite) in `mobile/src/providers/`. Mode flag `localMode`; all screens use the API proxy, never providers directly
- **`.ht` files**: Zip archives containing `metadata.json` (serialized DB tables) and subdirectories `videos/` and `music/` with media files

## API Endpoints

Implemented in `server/src/routes/`; responses mirror the original FastAPI
serialization exactly (booleans from 0/1, ISO datetimes with `.000000`
stripped only when microseconds are zero, parsed JSON columns) so existing
clients keep working.

### General
- `GET /api/status` - Health check (open, no auth — reports `pairing_required`)
- `GET /api/settings` - List server settings as key/value map
- `PUT /api/settings` - Set a server setting (body: key, value)
- `POST /api/settings/ytdlp/update` - Self-update the yt-dlp binary (body: `channel`: `"stable"` default or `"nightly"`). Always 200 with `{ok, version?, error?}` (package-manager installs refuse `-U`; the error text is user-facing)
- `POST /api/settings/cookies/test` - Validate the configured cookie source by extracting the account-gated YTM library; always 200 with `{ok, detail}`
- `GET /api/downloads` - List background download jobs for active user: `[{id, type, item_id, user_id, status, progress, message, filename, error, created_at}]`. `status`: queued/running/done/error
- `GET /api/users` - List all users
- `POST /api/users` - Create user (body: name, image)

### Auth (LAN pairing)
Requests from the host itself (127.0.0.1/::1) are always allowed; LAN clients need a JWT.
- `POST /api/desktop/pair` - Mint a single-use pairing token (host-local only): `{token, expires_in, url}`
- `POST /api/auth/exchange` - Redeem a pairing token for a long-lived JWT (body: `{token}`)
- `GET /api/devices` - Paired-device roster: `[{id, name, platform, user_id, username, online, last_seen}]`. Presence is a heartbeat: each authenticated LAN request refreshes `last_seen` (throttled ≥30s, device id = SHA-256 of the JWT, token itself never stored); `online` = seen <60s. Not deletable (JWTs aren't revocable)
- `ht pair` - CLI equivalent of `/api/desktop/pair` (works while the server runs; shares SQLite)
- Protected endpoints accept the JWT as `Authorization: Bearer` header or `?token=` query param (media URLs can't send headers)

### Videos
- `GET /api/videos?user_id=&filter=` - List videos (filter: all/my-feed/unwatched/keep)
- `POST /api/videos/add` - Add video (body: url, user_id, quality, playlist_id). YouTube playlist URLs bulk-add each entry; auto-creates a `kind:"video"` playlist and stores thumbnail/duration/filename
- `GET /api/videos/info?url=` - Get available formats for URL
- `GET /api/videos/{id}/qualities` - Get available qualities for a video
- `POST /api/videos/{id}/watch` - body: `{watched?: bool, position?: float}`. `watched:true` sets `watched_at` (clears `watched_at` on `false`); a bare POST no longer marks watched. Position-only body persists resume position
- `POST /api/videos/{id}/keep` - body: `{keep?: bool}` (defaults to true)
- `POST /api/videos/{id}/download` - Kick off async server download (body: quality). Returns `202 {job_id, queued}`; poll `GET /api/downloads`. De-duplicated: re-posting while a job runs returns the existing job
- `GET /api/videos/{id}/file` - Serve video file by DB id; if the file isn't on disk it waits for a running background job or lazy-downloads synchronously on first request. Correct MIME per extension, no-cache for Range streaming. Preferred over `/api/files/videos/...`
- `PUT /api/videos/{id}` - Update video metadata (channel_id, added_by, thumbnail, duration, position, quality)
- `DELETE /api/videos/{id}` - Delete video; also purges it from all video playlists and removes its server file

### Music
- `GET /api/music?user_id=` - List music
- `POST /api/music/add` - Add music (body: url, user_id, playlist_id)
- `GET /api/music/info?url=` - Get music info
- `POST /api/music/{id}/download` - Kick off async server download. Returns `202 {job_id, queued}`; poll `GET /api/downloads`
- `GET /api/music/{id}/alternative` - Search free uploads of the same track (official audio/Topic; yt-dlp `ytsearch6`); `{candidates: [{id, url, title, duration}]}` max 3, official-first
- `POST /api/music/{id}/alternative` - Re-point the row at a candidate (body: `url`, `video_id` — files are named by extractor id), clear the stored failure, re-queue the download
- `GET /api/music/{id}/file` - Serve music file with correct MIME type
- `PUT /api/music/{id}` - Update music metadata
- `DELETE /api/music/{id}` - Delete music

### Serving Files
- `GET /api/files/videos/{filename}` - Serve video files (video/mp4)
- `GET /api/files/music/{filename}` - Serve music files (auto-detects MIME: mp3, webm, m4a, ogg, flac, wav)

### Playlists
- `GET /api/playlists?user_id=` - List playlists
- `POST /api/playlists` - Create playlist
- `PUT /api/playlists/{id}` - Update playlist (name, user_id, songs — songs body used for reordering)
- `POST /api/playlists/{id}/add` - Add item to playlist (body: `{music_id}` or `{video_id, position, item_type:"video"}`). Video membership is `{video_id, position, type:"video"}`; music membership stays `{music_id, position}`
- `DELETE /api/playlists/{id}/remove/{item_id}?item_type=` - Remove item from playlist (item_type: music default, video)
- `DELETE /api/playlists/{id}` - Delete playlist

### Channels
- `POST /api/channels/add` - Add channel
- `GET /api/channels/{id}/videos` - Get channel videos
- `POST /api/channels/{id}/subscribe` - Subscribe with criteria
- `DELETE /api/subscriptions/{id}` - Unsubscribe

### Podcasts
- `GET /api/podcasts?user_id=` - List subscribed podcast feeds (subscription-backed only)
- `GET /api/podcasts/episodes?user_id=` - List standalone podcast episodes not tied to a subscription feed (single downloads)
- `POST /api/podcasts/subscribe` - Subscribe to a podcast feed
- `GET /api/podcasts/{sub_id}/episodes` - List episodes for a subscribed feed
- `POST /api/podcasts/{sub_id}/check` - Force a manual feed refresh
- `DELETE /api/podcasts/{sub_id}` - Unsubscribe

### Export / Import
- `POST /api/export` - Export database as .ht file (body: type, user_id, date_from, date_to, video_ids, music_ids)
- `POST /api/import` - Import .ht file into database (multipart file upload)
- `GET /api/share?playlist_id=|music_id=` - Build a minimal shared .ht (just the music rows + playlist membership, ownership/channel/playlist fields stripped, `metadata.shared: true`, media embedded when on disk). Named `hometube-share-<slug>.ht`
- `POST /api/import/share` - Merge a shared .ht (multipart: file + user_id). Same `importHt` core, but music `added_by` and playlist `user_id` are re-homed onto the receiver's user so shared items appear in THEIR library. Rejects non-shared .ht files (400)

### Song/playlist sharing (mobile)
`mobile/src/share.ts` drives the flow: sender hits `GET /api/share` (resumable download to cache) → `expo-sharing` share sheet (Nearby Share/Bluetooth/messaging). Receiver's Settings › Import routes `hometube-share-*.ht` files to `/api/import/share`, claimed by the currently selected user. Server mode only; local mode throws with guidance. Share entry points: playlist screen menu ("Share Playlist") + song menus (playlist detail, Playing, music home) and long-press a playlist card on the music home.

## Notes

- **One library, one data dir**: all paths (DB, downloads, file serving) are resolved by `server/src/paths.ts` from `data_dir` in `~/.config/hometube/config.json` (see `ht init`); `ht serve`, `ht download`/`ht` CLI commands, `index.ts`, `ytdlp.ts`, and `scheduler.ts` all share the same data dir by default. `DB_PATH`/`DATA_DIR`/`DL_DIR` env vars override it.
- Scheduler runs in background checking subscriptions every 60 seconds
- **Background downloads**: server-side downloads run on a worker queue (`server/src/services/downloader.ts`, 2 workers) spawned via `yt_dlp` CLI with progress → job registry. API endpoints return `202 {job_id}`; clients poll `GET /api/downloads` (status + 0-100 progress) via `mobile/src/downloads.ts` (`waitForServerDownload`). Completed jobs write `filename`/`downloaded` back to the DB row. The lazy `/videos/{id}/file` and `/music/{id}/file` paths single-flight off an existing job (wait for it) instead of starting a duplicate download. `POST /api/music/{id}/download` answers `200 {ok, job_id: null, skipped: true}` when the file is already on disk (no pointless extraction burst on bulk retries). Mobile offline caching (`ServerProvider.cache`) therefore runs queue → wait-for-job → GET-the-ready-file, never relying on the lazy in-request download for batches
- **Pre-download on add**: the `auto_download` server setting (default on) makes add endpoints queue a background download for every added video/music/podcast, so items are usually ready to play instantly. The scheduler also pre-warms newly-detected subscription items, and podcast feed backfill pre-warms only the newest 3 episodes (avoiding mass downloads on subscribe). Turn off with `ht settings set auto_download off` or `PUT /api/settings` `{key:"auto_download", value:"off"}` — lazy on-play downloads remain as fallback
- Auto-delete: Videos watched >7 days ago without keep_flag are deleted
- **Download failure memory**: a failed yt-dlp download is recorded per item in the
  `download_errors` table; lazy `/api/music|videos/{id}/file` then fails fast (502 with the
  stored reason) instead of retrying YouTube on every play. `POST .../{id}/download` or
  `?retry=1` on the file route clears the marker and forces a fresh attempt
- **yt-dlp cookies** (Music Premium / age-gated content): yt-dlp gets account cookies from
  setting `cookies_file`, an auto-detected `<data_dir>/cookies.txt`, or setting
  `cookies_browser` (e.g. `ht settings set cookies_browser safari`). First match wins,
  re-read within ~10s without a server restart. Desktop Settings › Server › Cookies
  picks the source and tests it live against the YTM library; gated download failures
  get cookie guidance appended to the stored error (`decorateAuthError`)
- **yt-dlp maintenance**: `/api/status` reports `yt_dlp` + `yt_dlp_version` (spawn cached
  10 min); Settings offers Update/Nightly via `/api/settings/ytdlp/update`. The hardcoded
  `player_client` default (`default,-android_vr`) is overridable through the `player_client`
  setting so future client breakage is a config change, not a release
- Music downloads preserve original format (mp3, webm, m4a, ogg, flac, wav) via yt-dlp
- **Desktop audio format**: WKWebView cannot decode Opus/Ogg/WebM audio; music downloads
  force MP3 (`--audio-format mp3`). Legacy Python-era files may still be `.opus` — run
  `ht fixaudio` to convert the library to MP3 in place (updates `filename`/`file://` rows,
  removes originals only after a verified conversion)
- **Desktop video codec**: `[ext=mp4]` filters the container only — YouTube's AV1 formats
  are `.mp4` too, and plain `best` prefers them, but WKWebView on pre-M3 Macs cannot
  decode AV1 (file downloads fine, `<video>` errors). The default `quality` format prefers
  H.264+AAC (`bestvideo[vcodec^=avc][ext=mp4]+bestaudio[ext=m4a]/...`); per-download
  overrides via `quality` still allow AV1/VP9 for capable clients
- **Video experience** equals the music/podcast model: videos carry `thumbnail`, `duration`, `filename`, `position` (resume point, seconds) alongside `watched_at`. Auto-watch at ~95% / ended. `kind:"video"` playlists; mobile player resumes from `position`, flushes progress (30s), auto-watches on `playToEnd`
- Offline: mobile caches metadata in its SQLite local DB; device cache/download flags marked on the video row

### Server Mode vs Local Mode (mobile)

The mobile app can operate in two modes:

- **Server Mode** (default): Connects to the Bun server via HTTP (`ServerProvider`, backend URL in app storage). Supports LAN pairing via QR token.
- **Local Mode**: Fully offline with SQLite (`hometube-local.db`, `LocalProvider`). Media stored as files; `.ht` imports populate the DB.

Users choose the mode on the welcome `setup-backend` screen. Mode can be toggled later in Settings.

### `.ht` File Format

`.ht` files are zip archives used to transfer HomeTube data between instances and into mobile local mode. Structure inside the zip:

```
file.ht
├── metadata.json   # JSON: version, exported_at, users[], channels[], subscriptions[], videos[], music[], playlists[], settings[]
├── videos/
│   ├── abc123.mp4
│   └── ...
└── music/
    ├── song.mp3
    └── ...
```

Export sources: `POST /api/export` endpoint; `ht export` CLI.
Import targets: `POST /api/import` endpoint; `ht import` CLI; mobile local-mode import.

### Intentional divergences from the retired Python backend

- `music` gained a `duration` column (INTEGER seconds; populated on add/subscribe/import,
  used by the free-version fallback's ±12s guard). The Python-era DDL has none: `openDb()`
  ALTERs existing libraries, the parity normalizers strip `duration`, and `htcmp.py` drops
  it from music rows (Python exports never carry it)

- Unknown `/api/*` paths return JSON 404 (Python had an SPA catch-all); `PUT` endpoints return the updated row; `/api/files/*` and `.ht` zip extraction have path-traversal guards; the JS scheduler keeps ticking after errors; export sends `content-length` (Python chunked)
- CLI music metadata uses **ffprobe** instead of mutagen
- Naive-UTC DB writes carry 6 fractional digits to match `datetime.utcnow()` formatting
- Python quirks kept for parity: `timedelta.seconds` mod-86400 date-window semantics; channels never deduped on import; settings import is insert-only with `jwt_secret` skipped; dangling `playlist_id` yields 500
- bun 1.1.15 quirks: hono/cors re-wraps responses (breaks sliced-BunFile bodies), `BunFile.slice()` stream/arrayBuffer ignore the window, explicit content-length dropped on stream bodies → media range responses use explicit `node:fs` positional reads into a buffered `Uint8Array`

- No test framework; the parity harness (`server/parity.sh` + `htcmp.py`) is the regression net
