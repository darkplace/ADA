import { host, signal } from "nsh";
import { libraryReads } from "./media-reads";
import { openPanel, panelState } from "./panels";
import { selectedProject, t } from "./store";

/**
 * The media library of the project the store has selected, never of the open task: the Viewer reads
 * it with no task open, so a selected project is enough (`assets.library` of the shell).
 */
export interface LibraryAsset {
  id: string;
  path: string;
  name: string;
  kind: string;
  size: number;
  /** Unix timestamp in milliseconds, matching the host's filesystem metadata. */
  mtime: number;
  poster?: string | null;
  assetUrl?: string | null;
  /** A `data:` URI of the picture the shell cut for an image; never a path on disk. */
  thumb?: string | null;
  width?: number;
  height?: number;
}
export interface Library {
  projectId: string | null;
  assets: LibraryAsset[];
  reason?: string;
}

export const MEDIA_FILTERS = [
  "png", "jpg", "jpeg", "webp", "gif", "avif", "bmp", "svg",
  "wav", "mp3", "ogg", "flac", "m4a", "opus",
  "mp4", "webm", "mkv", "mov",
  "glb", "gltf", "fbx", "obj",
  "ttf", "otf", "woff", "woff2",
  "zip", "tar", "gz",
];

export const library = signal<Library>({ projectId: null, assets: [] });
export const mediaOpBusy = signal(false);
export const mediaOpError = signal<string | null>(null);
/** Extracted video poster paths keyed by assetId (from `media.frame`). */
export const videoPosters = signal<Record<string, string>>({});
/** Asset id requested to be focused when Viewer opens (from ProjectMedia or Generate). */
export const requestedViewerAsset = signal<string | null>(null);

// ---- Pictures as `data:` URIs ----------------------------------------------------------------
//
// The views hold no `fs.read`, so an `<Image>` is never given a path on disk. A picture is either the
// `thumb` the shell sent with the library or the bytes `media.bytes` returns, kept here as a
// `data:` URI. The reads run one at a time, off every render: the library reply and the Viewer ask,
// the reply fills the cache, and the views read the cache like any signal.

/** An image heavier than this is not fetched as a tile's picture on its own. */
export const THUMB_MAX_BYTES = 2 * 1024 * 1024;
/** The shell's own cap on `media.bytes` (16 MiB). */
const BYTES_MAX = 16 * 1024 * 1024;
const CACHE_MAX = 64;
const PREFETCH_MAX = 32;
const READ_TIMEOUT_MS = 10_000;
const IMAGE_MIME = /^image\/[a-z0-9.+-]+$/i;

/** `<project>/<asset>` to its `data:` URI: the same relative path in two projects stays apart. */
export const mediaDataUris = signal<Record<string, string>>({});
/** `<project>/<asset>` to its `asset:/` or fallback playback URL from `media.url`. */
export const mediaHttpUrls = signal<Record<string, string>>({});
/** `<project>/<asset>` error from `media.url` when a playback URL could not be obtained. */
export const mediaHttpUrlErrors = signal<Record<string, string>>({});
/** What a read of one picture is doing: `loading` until its answer, `failed` when it gave none. */
export const mediaReadState = signal<Record<string, "loading" | "failed">>({});

const cacheKey = (projectId: string, assetId: string): string => `${projectId}/${assetId}`;
const cacheOrder: string[] = [];
const cachedMtime = new Map<string, number>();
const pendingUrlRequests = new Set<string>();
const queue: { projectId: string; assetId: string }[] = [];
let inFlight: { projectId: string; assetId: string } | null = null;
let inFlightTimer: ReturnType<typeof setTimeout> | null = null;

/** The `asset:/` (or fallback) playback URL already resolved for an asset of the selected project, or empty. */
export function assetUrlFor(assetId: string, projectId: string = selectedProject()?.id ?? ""): string {
  if (projectId === "" || assetId === "") return "";
  const resolved = mediaHttpUrls()[cacheKey(projectId, assetId)];
  if (resolved) return resolved;
  const lib = library();
  if (lib.projectId === projectId) {
    const item = lib.assets.find((entry) => entry.id === assetId);
    if (typeof item?.assetUrl === "string" && item.assetUrl !== "") return item.assetUrl;
  }
  return "";
}

/** Alias kept for compatibility; returns `assetUrlFor(...)`. */
export function httpUrlFor(assetId: string, projectId: string = selectedProject()?.id ?? ""): string {
  return assetUrlFor(assetId, projectId);
}

/** The `media.url` failure reason for an asset of the selected project, or `null`. */
export function mediaUrlErrorFor(assetId: string, projectId: string = selectedProject()?.id ?? ""): string | null {
  if (projectId === "" || assetId === "") return null;
  return mediaHttpUrlErrors()[cacheKey(projectId, assetId)] ?? null;
}

/** Asks the shell for the loopback HTTP playback URL of one media asset via `media.url`. */
export function requestMediaUrl(projectId: string | null, assetId: string): void {
  if (projectId === null || projectId === "" || assetId === "") return;
  const key = cacheKey(projectId, assetId);
  if (mediaHttpUrls()[key] !== undefined || mediaHttpUrlErrors()[key] !== undefined || pendingUrlRequests.has(key)) {
    return;
  }
  pendingUrlRequests.add(key);
  try {
    host.post("media.url", { projectId, assetId });
  } catch {
    pendingUrlRequests.delete(key);
    mediaHttpUrlErrors.set({ ...mediaHttpUrlErrors(), [key]: t("work.error") });
  }
}

/** The `data:` URI already read for an asset of the selected project, or an empty string. */
export function dataUriFor(assetId: string, projectId: string = selectedProject()?.id ?? ""): string {
  return mediaDataUris()[cacheKey(projectId, assetId)] ?? "";
}

/** The picture of a tile: the shell's `thumb` first, the bytes read for it second; empty when none. */
export function thumbOf(asset: LibraryAsset): string {
  return (typeof asset.thumb === "string" && asset.thumb !== "" ? asset.thumb : "") || dataUriFor(asset.id);
}

/** The picture of the stage: the full bytes once read, the `thumb` while they are on their way. */
export function fullOf(asset: LibraryAsset): string {
  return dataUriFor(asset.id) || (typeof asset.thumb === "string" ? asset.thumb : "");
}

/** What a picture's read is doing, for a placeholder that is not a black box. */
export function mediaReadOf(assetId: string, projectId: string = selectedProject()?.id ?? ""): "loading" | "failed" | "idle" {
  return mediaReadState()[cacheKey(projectId, assetId)] ?? "idle";
}

/** A `data:` URI the shell cut for a poster path, or the library asset that is that poster's file. */
export function posterOf(asset: LibraryAsset): string {
  const poster = asset.poster || videoPosters()[asset.id] || "";
  if (poster === "") return "";
  if (poster.startsWith("data:")) return poster;
  const file = library().assets.find((item) => item.path === poster);
  return file === undefined ? "" : thumbOf(file);
}

function markState(key: string, state: "loading" | "failed" | null): void {
  const next = { ...mediaReadState() };
  if (state === null) delete next[key];
  else next[key] = state;
  mediaReadState.set(next);
}

function remember(key: string, uri: string): void {
  const at = cacheOrder.indexOf(key);
  if (at >= 0) cacheOrder.splice(at, 1);
  cacheOrder.push(key);
  const next = { ...mediaDataUris(), [key]: uri };
  while (cacheOrder.length > CACHE_MAX) delete next[cacheOrder.shift() as string];
  mediaDataUris.set(next);
}

function pump(): void {
  if (inFlight !== null) return;
  const next = queue.shift();
  if (next === undefined) return;
  inFlight = next;
  libraryReads.add(next.assetId);
  inFlightTimer = setTimeout(() => settle(next.assetId, null), READ_TIMEOUT_MS);
  try {
    host.post("media.bytes", { projectId: next.projectId, assetId: next.assetId });
  } catch {
    settle(next.assetId, null);
  }
}

/** Ends the read in the air (an answer, a failure or the timeout) and starts the next one. */
function settle(assetId: string, uri: string | null): void {
  if (inFlight === null || inFlight.assetId !== assetId) return;
  const key = cacheKey(inFlight.projectId, inFlight.assetId);
  if (inFlightTimer !== null) clearTimeout(inFlightTimer);
  inFlightTimer = null;
  inFlight = null;
  if (uri === null) markState(key, "failed");
  else {
    remember(key, uri);
    markState(key, null);
  }
  // The slice preview hears the same reply: it leaves this id alone until the event is delivered.
  setTimeout(() => {
    libraryReads.delete(assetId);
    pump();
  }, 0);
}

/**
 * Asks the shell for the bytes of one image, once: a picture already read, failed or queued is not
 * asked for again. `first` puts the read ahead of the tiles' (the stage the person is looking at).
 */
export function requestMediaBytes(projectId: string | null, assetId: string, size = 0, first = false): void {
  if (projectId === null || projectId === "" || assetId === "") return;
  if (size > BYTES_MAX) return;
  const key = cacheKey(projectId, assetId);
  if (mediaDataUris()[key] !== undefined) return;
  if (mediaReadState()[key] === "failed") return;
  if (inFlight?.assetId === assetId && inFlight.projectId === projectId) return;
  const queued = queue.findIndex((item) => item.assetId === assetId && item.projectId === projectId);
  if (queued >= 0) {
    if (first && queued > 0) queue.unshift(...queue.splice(queued, 1));
    return;
  }
  queue[first ? "unshift" : "push"]({ projectId, assetId });
  markState(key, "loading");
  pump();
}

/** The library's images that came without a `thumb`, small enough to be read for a tile. */
function prefetchThumbs(next: Library): void {
  const projectId = next.projectId;
  if (projectId === null) return;
  let asked = 0;
  for (const asset of next.assets) {
    const key = cacheKey(projectId, asset.id);
    // A file written again under the same path is a different picture: read it again.
    const seen = cachedMtime.get(key);
    if (seen !== undefined && seen !== asset.mtime) {
      if (mediaDataUris()[key] !== undefined) {
        const rest = { ...mediaDataUris() };
        delete rest[key];
        mediaDataUris.set(rest);
        markState(key, null);
      }
      if (mediaHttpUrls()[key] !== undefined) {
        const restUrls = { ...mediaHttpUrls() };
        delete restUrls[key];
        mediaHttpUrls.set(restUrls);
      }
      if (mediaHttpUrlErrors()[key] !== undefined) {
        const restErrs = { ...mediaHttpUrlErrors() };
        delete restErrs[key];
        mediaHttpUrlErrors.set(restErrs);
      }
    }
    cachedMtime.set(key, asset.mtime);
    if (asset.kind !== "image" || (typeof asset.thumb === "string" && asset.thumb !== "")) continue;
    if (asset.size > THUMB_MAX_BYTES) continue;
    if (asked >= PREFETCH_MAX) break;
    asked += 1;
    requestMediaBytes(projectId, asset.id, asset.size);
  }
}

let connected = false;
let lastProject: string | null | undefined;
let reqSeq = 0;

interface PendingPick {
  projectId: string;
  multiple: boolean;
  onUploaded?: (asset: LibraryAsset) => void;
}
let pendingPick: PendingPick | null = null;
const pendingUploads = new Map<string, ((asset: LibraryAsset) => void) | undefined>();
const pendingRemovals = new Set<string>();
const pendingFrames = new Set<string>();

export function refreshLibrary(): void {
  const projectId = selectedProject()?.id ?? null;
  if (library().projectId !== projectId) library.set({ projectId, assets: [] });
  try {
    host.post("assets.library", { projectId });
  } catch {
    // The empty state remains available when running without a host.
  }
}

/** Opens the Viewer dock panel directly on `assetId`. */
export function openViewerAsset(assetId?: string): void {
  if (assetId) requestedViewerAsset.set(assetId);
  openPanel("viewer");
}

/** Opens the native file picker and uploads chosen file(s) via `media.upload`. */
export function uploadMedia(projectId: string, multiple = true, onUploaded?: (asset: LibraryAsset) => void): void {
  if (!projectId || pendingPick !== null) return;
  mediaOpError.set(null);
  pendingPick = { projectId, multiple, onUploaded };
  try {
    host.post("ada.fs.pickFile", { title: t("builder.media"), multiple, filters: MEDIA_FILTERS });
  } catch {
    pendingPick = null;
    mediaOpError.set(t("work.error"));
  }
}

/** Posts `media.upload` directly for a known local path. */
export function postMediaUpload(projectId: string, sourcePath: string, name?: string, onUploaded?: (asset: LibraryAsset) => void): void {
  if (!projectId || !sourcePath) return;
  const requestId = `upload-${++reqSeq}`;
  if (onUploaded) pendingUploads.set(requestId, onUploaded);
  mediaOpBusy.set(true);
  mediaOpError.set(null);
  try {
    host.post("media.upload", { requestId, projectId, sourcePath, ...(name ? { name } : {}) });
  } catch {
    pendingUploads.delete(requestId);
    mediaOpBusy.set(false);
    mediaOpError.set(t("work.error"));
  }
}

/** Posts `media.remove` to safely delete an asset and its sidecars from the project library. */
export function removeMedia(projectId: string, assetId: string): void {
  if (!projectId || !assetId) return;
  const requestId = `remove-${++reqSeq}`;
  pendingRemovals.add(requestId);
  mediaOpBusy.set(true);
  mediaOpError.set(null);
  try {
    host.post("media.remove", { requestId, projectId, assetId });
  } catch {
    pendingRemovals.delete(requestId);
    mediaOpBusy.set(false);
    mediaOpError.set(t("work.error"));
  }
}

/** Posts `media.frame` once per video asset to extract its first frame poster. */
export function requestVideoFrame(projectId: string, assetId: string): void {
  if (!projectId || !assetId || pendingFrames.has(assetId) || videoPosters()[assetId]) return;
  pendingFrames.add(assetId);
  const requestId = `frame-${++reqSeq}`;
  try {
    host.post("media.frame", { requestId, projectId, assetId });
  } catch {
    pendingFrames.delete(assetId);
  }
}

/** One listener and one polling timer for the app lifetime. Ignore stale project replies. */
export function connectLibrary(): void {
  if (connected) return;
  connected = true;

  host.on<Library>("assets.library", (event) => {
    if (!event || event.projectId !== (selectedProject()?.id ?? null) || !Array.isArray(event.assets)) return;
    library.set(event);
    prefetchThumbs(event);
  });

  host.on<{ ok?: unknown; projectId?: unknown; id?: unknown; assetId?: unknown; assetUrl?: unknown; httpUrl?: unknown; error?: unknown }>("media.url", (event) => {
    const projectId = typeof event?.projectId === "string" ? event.projectId : "";
    const assetId = typeof event?.id === "string" ? event.id : typeof event?.assetId === "string" ? event.assetId : "";
    if (projectId === "" || assetId === "") return;
    const key = cacheKey(projectId, assetId);
    const wasRequested = pendingUrlRequests.delete(key);
    const assetUrl = typeof event?.assetUrl === "string" ? event.assetUrl : "";
    const httpUrl = typeof event?.httpUrl === "string" ? event.httpUrl : "";
    const resolvedUrl = assetUrl !== "" ? assetUrl : httpUrl;
    if (event?.ok !== false && resolvedUrl !== "") {
      mediaHttpUrls.set({ ...mediaHttpUrls(), [key]: resolvedUrl });
      if (mediaHttpUrlErrors()[key] !== undefined) {
        const rest = { ...mediaHttpUrlErrors() };
        delete rest[key];
        mediaHttpUrlErrors.set(rest);
      }
    } else if (wasRequested) {
      const reason = typeof event?.error === "string" && event.error !== "" ? event.error : t("project.mediaNoPreview");
      mediaHttpUrlErrors.set({ ...mediaHttpUrlErrors(), [key]: reason });
    }
  });

  host.on<{ projectId?: unknown; assetId?: unknown; mime?: unknown; base64?: unknown; error?: unknown }>("media.bytes", (event) => {
    const assetId = typeof event?.assetId === "string" ? event.assetId : "";
    if (assetId === "" || inFlight === null || inFlight.assetId !== assetId) return;
    const mime = typeof event?.mime === "string" ? event.mime : "";
    const base64 = typeof event?.base64 === "string" ? event.base64 : "";
    const ok = typeof event?.error !== "string" && IMAGE_MIME.test(mime) && base64 !== "";
    settle(assetId, ok ? `data:${mime};base64,${base64}` : null);
  });

  host.on<{ action?: unknown; paths?: unknown; cancelled?: unknown; error?: unknown }>("ada.fs.picked", (event) => {
    if (pendingPick === null || event?.action !== "ada.fs.pickFile") return;
    const picked = pendingPick;
    pendingPick = null;
    if (event.cancelled === true) return;
    if (typeof event.error === "string" && event.error !== "") {
      mediaOpError.set(event.error);
      return;
    }
    const paths = Array.isArray(event.paths)
      ? event.paths.filter((p): p is string => typeof p === "string" && p !== "")
      : [];
    for (const sourcePath of paths) {
      postMediaUpload(picked.projectId, sourcePath, undefined, picked.onUploaded);
    }
  });

  host.on<{ requestId?: unknown; projectId?: unknown; asset?: LibraryAsset; error?: unknown }>("media.upload", (event) => {
    const rid = typeof event?.requestId === "string" ? event.requestId : "";
    const cb = rid ? pendingUploads.get(rid) : undefined;
    if (rid) pendingUploads.delete(rid);
    if (pendingUploads.size === 0) mediaOpBusy.set(false);
    if (typeof event?.error === "string" && event.error !== "") {
      mediaOpError.set(event.error);
      return;
    }
    if (event?.asset) {
      if (event.asset.kind === "video" && typeof event.projectId === "string") {
        requestVideoFrame(event.projectId, event.asset.id);
      }
      cb?.(event.asset);
    }
    refreshLibrary();
  });

  host.on<{ requestId?: unknown; projectId?: unknown; assetId?: unknown; removed?: unknown; error?: unknown }>("media.remove", (event) => {
    const rid = typeof event?.requestId === "string" ? event.requestId : "";
    if (rid) pendingRemovals.delete(rid);
    if (pendingRemovals.size === 0) mediaOpBusy.set(false);
    if (typeof event?.error === "string" && event.error !== "") {
      mediaOpError.set(event.error);
      return;
    }
    refreshLibrary();
  });

  host.on<{ requestId?: unknown; projectId?: unknown; assetId?: unknown; path?: unknown; poster?: unknown; error?: unknown }>("media.frame", (event) => {
    const assetId = typeof event?.assetId === "string" ? event.assetId : "";
    if (!assetId) return;
    const posterPath = typeof event?.poster === "string" && event.poster !== ""
      ? event.poster
      : typeof event?.path === "string" && event.path !== ""
        ? event.path
        : "";
    if (posterPath !== "") {
      videoPosters.set({ ...videoPosters(), [assetId]: posterPath });
      refreshLibrary();
    }
  });

  const tick = () => {
    const projectId = selectedProject()?.id ?? null;
    const active = panelState().active;
    if (projectId !== lastProject || active === "viewer" || active === "generate") refreshLibrary();
    lastProject = projectId;
  };
  tick();
  setInterval(tick, 4000);
}
