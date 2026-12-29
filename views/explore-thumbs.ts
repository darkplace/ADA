import { host, signal } from "nsh";
import { hasThumbnail } from "./explore";
import type { Asset } from "./types";

export type ExampleThumbWhich = "thumb" | "file" | "poster";

const MAX_CACHE = 120;
const MAX_CONCURRENT = 4;
const MAX_QUEUE = 240;
const REQUEST_PREFIX = "exthumb:";
const REQUEST_TIMEOUT_MS = 15_000;

interface QueueItem {
  key: string;
  id: string;
  which: ExampleThumbWhich;
  fallbackMime: string;
}

interface PendingRequest {
  key: string;
  fallbackMime: string;
  timer: ReturnType<typeof setTimeout>;
}

const thumbUris = signal<Record<string, string>>({});
const failedThumbs = signal<Record<string, true>>({});

const lruOrder: string[] = [];
const queue: QueueItem[] = [];
const inFlight = new Map<string, PendingRequest>();
const inFlightKeys = new Set<string>();

let seq = 0;
let connected = false;
let pumpScheduled = false;

const keyFor = (assetId: string, which: ExampleThumbWhich): string => `${assetId}:${which}`;

function inferMime(asset: Asset, which: ExampleThumbWhich): string {
  const path =
    which === "poster" || (which === "thumb" && asset.poster && !["image", "gif"].includes(asset.kind))
      ? (asset.poster ?? asset.file)
      : asset.file;
  const lower = path.toLowerCase();
  if (lower.endsWith(".jpg") || lower.endsWith(".jpeg")) return "image/jpeg";
  if (lower.endsWith(".webp")) return "image/webp";
  if (lower.endsWith(".gif")) return "image/gif";
  if (lower.endsWith(".svg")) return "image/svg+xml";
  return "image/png";
}

function canFetch(asset: Asset, which: ExampleThumbWhich): boolean {
  if (!asset.id) return false;
  if (which === "thumb") return hasThumbnail(asset);
  if (which === "poster") return Boolean(asset.poster);
  return asset.file !== "";
}

function touchLru(key: string): void {
  const index = lruOrder.indexOf(key);
  if (index >= 0) lruOrder.splice(index, 1);
  lruOrder.push(key);
}

function storeUri(key: string, uri: string): void {
  touchLru(key);
  const next = { ...thumbUris(), [key]: uri };
  while (lruOrder.length > MAX_CACHE) {
    const oldest = lruOrder.shift();
    if (oldest !== undefined) delete next[oldest];
  }
  thumbUris.set(next);
}

function markFailed(key: string): void {
  if (failedThumbs()[key]) return;
  failedThumbs.set({ ...failedThumbs(), [key]: true });
}

function settle(requestId: string, base64: string | null, mime: string | null): void {
  const pending = inFlight.get(requestId);
  if (pending === undefined) return;
  inFlight.delete(requestId);
  inFlightKeys.delete(pending.key);
  clearTimeout(pending.timer);
  if (base64 !== null && base64 !== "") {
    const resolvedMime = mime !== null && mime.startsWith("image/") ? mime : pending.fallbackMime;
    storeUri(pending.key, `data:${resolvedMime};base64,${base64}`);
  } else {
    markFailed(pending.key);
  }
  pump();
}

function pump(): void {
  pumpScheduled = false;
  while (inFlight.size < MAX_CONCURRENT && queue.length > 0) {
    const next = queue.pop();
    if (next === undefined) break;
    if (thumbUris()[next.key] !== undefined || failedThumbs()[next.key] || inFlightKeys.has(next.key)) continue;
    const requestId = `${REQUEST_PREFIX}${++seq}`;
    inFlightKeys.add(next.key);
    const timer = setTimeout(() => settle(requestId, null, null), REQUEST_TIMEOUT_MS);
    inFlight.set(requestId, { key: next.key, fallbackMime: next.fallbackMime, timer });
    try {
      host.post("ada.examples.bytes", { requestId, id: next.id, which: next.which });
    } catch {
      settle(requestId, null, null);
    }
  }
}

function schedulePump(): void {
  if (pumpScheduled) return;
  pumpScheduled = true;
  queueMicrotask(pump);
}

function enqueue(asset: Asset, which: ExampleThumbWhich): void {
  const key = keyFor(asset.id, which);
  if (inFlightKeys.has(key)) return;
  const existing = queue.findIndex((item) => item.key === key);
  if (existing >= 0) {
    const [item] = queue.splice(existing, 1);
    if (item !== undefined) queue.push(item);
  } else {
    queue.push({ key, id: asset.id, which, fallbackMime: inferMime(asset, which) });
    if (queue.length > MAX_QUEUE) queue.splice(0, queue.length - MAX_QUEUE);
  }
  schedulePump();
}

/** Single `ada.examples.bytes` listener for Explore thumbnails, scoped by `exthumb:` requestId prefix. */
export function connectExploreThumbs(): void {
  if (connected) return;
  connected = true;
  host.on<{ requestId?: unknown; base64?: unknown; mime?: unknown }>("ada.examples.bytes", (reply) => {
    const requestId = typeof reply?.requestId === "string" ? reply.requestId : "";
    if (!requestId.startsWith(REQUEST_PREFIX)) return;
    const base64 = typeof reply.base64 === "string" ? reply.base64 : null;
    const mime = typeof reply.mime === "string" ? reply.mime : null;
    settle(requestId, base64, mime);
  });
}

/** Returns the cached `data:` URI for an example asset or queues a bounded `ada.examples.bytes` fetch. */
export function requestExampleThumb(asset: Asset, which: ExampleThumbWhich = "thumb"): string | null {
  connectExploreThumbs();
  if (!canFetch(asset, which)) return null;
  const key = keyFor(asset.id, which);
  const cached = thumbUris()[key];
  if (cached !== undefined) {
    touchLru(key);
    return cached;
  }
  if (failedThumbs()[key]) return null;
  enqueue(asset, which);
  return null;
}

export function exampleThumbFailed(assetId: string, which: ExampleThumbWhich = "thumb"): boolean {
  return Boolean(failedThumbs()[keyFor(assetId, which)]);
}

export function resetExampleThumbs(): void {
  for (const pending of inFlight.values()) clearTimeout(pending.timer);
  inFlight.clear();
  inFlightKeys.clear();
  queue.length = 0;
  lruOrder.length = 0;
  thumbUris.set({});
  failedThumbs.set({});
}
