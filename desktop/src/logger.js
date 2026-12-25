// Desktop UI log capture. WebView2/WKWebView console output vanishes with
// DevTools, so client-side bugs are invisible on user machines. This module
// forwards everything a debugger would want — uncaught errors, unhandled
// promise rejections, Vue component errors/warnings, and console.error/warn
// — through the `ui_log` Tauri command into the same rolling log file the
// shell writes ([ui:error] ... lines in hometube-desktop.log). For remote
// debugging: have the user send that file (path shown in Settings, or
// %LOCALAPPDATA%\io.hometube.desktop\logs\ on Windows).
import { invoke } from "@tauri-apps/api/core";
import { getVersion } from "@tauri-apps/api/app";

// Flood guard: identical messages within this window are dropped (a broken
// interval or retry loop would otherwise drown the log in seconds).
const DEDUP_MS = 5000;
const MAX_LINE = 4000;
const recent = new Map(); // message -> last-sent timestamp

function send(level, message) {
  let text;
  try {
    text = String(message ?? "").slice(0, MAX_LINE);
  } catch {
    return;
  }
  if (!text.trim()) return;
  const now = Date.now();
  if (now - (recent.get(text) ?? 0) < DEDUP_MS) return;
  recent.set(text, now);
  if (recent.size > 300) {
    for (const [k, t] of recent) if (now - t > DEDUP_MS * 12) recent.delete(k);
    if (recent.size > 500) recent.clear();
  }
  // Never let logging break the app (also covers plain-browser dev runs
  // where no Tauri backend answers).
  invoke("ui_log", { level, message: text }).catch(() => {});
}

function fmt(arg) {
  if (arg instanceof Error) return arg.stack || `${arg.name}: ${arg.message}`;
  if (typeof arg === "object" && arg !== null) {
    try {
      return JSON.stringify(arg);
    } catch {
      return String(arg);
    }
  }
  return String(arg);
}

export function installUiLogger(app) {
  // Vue component errors (render, watchers, lifecycle, event handlers).
  // With an errorHandler set Vue stops rethrowing, so this is the only hook
  // that sees them — the window listeners below cover everything else.
  app.config.errorHandler = (err, _instance, info) => {
    send("error", `vue (${info}): ${err?.stack || err?.message || fmt(err)}`);
  };
  app.config.warnHandler = (msg) => {
    send("warn", `vue: ${msg}`);
  };

  // Uncaught exceptions + resource load failures. Capture phase because
  // resource errors (img/script/link) fire on the element and never bubble;
  // a failed dynamic import (stale chunk after an update) shows up here too.
  window.addEventListener(
    "error",
    (e) => {
      const t = e.target;
      if (t && t !== window && t.tagName) {
        send(
          "error",
          `resource: <${String(t.tagName).toLowerCase()}> ${t.src || t.href || "(unknown url)"}`
        );
        return;
      }
      const err = e.error;
      send(
        "error",
        err?.stack ||
          `${e.message || "Error"} @ ${e.filename || "?"}:${e.lineno ?? "?"}:${e.colno ?? "?"}`
      );
    },
    true
  );

  window.addEventListener("unhandledrejection", (e) => {
    const r = e.reason;
    send("error", `unhandled rejection: ${r?.stack || r?.message || fmt(r)}`);
  });

  // Libraries routinely report failures through console.error/warn instead
  // of throwing; keep the originals intact and mirror them into the log.
  for (const level of ["error", "warn"]) {
    const original = console[level].bind(console);
    console[level] = (...args) => {
      original(...args);
      send(level, args.map(fmt).join(" "));
    };
  }

  // Session marker: which build produced the rest of the lines.
  getVersion()
    .then((v) => send("info", `desktop UI ${v} started`))
    .catch(() => {});
}