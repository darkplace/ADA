// The stretched preview of the viewer's 9-slice editor, as `border-image` on a page of its own.
//
//   views → app   media.bytes { projectId, assetId }
//   app → views   media.bytes { projectId, assetId, mime, base64 } | { …, error }
//
// The bytes are asked for once per asset: when the panel opens on it, when its insets are edited,
// or when the person presses the preview button. `assets.library`'s `size` decides whether that is
// automatic: past `AUTO_BYTES` the bytes are only read after a click, because a preview is not
// worth a 16 MiB read nobody asked for. One read is in the air at a time; the selection on screen
// is what the next read asks for. `media.bytes` failing is shown as the shell states it, and a
// mime that is not an image gets no preview at all. Nothing here draws a simulated picture.
import { host, signal } from "nsh";
import { libraryReads } from "./media-reads";
import { t } from "./store";
import type { AssetSlice } from "./types";

/** An image heavier than this is not read on its own; the panel offers the button instead. */
export const AUTO_BYTES = 4 * 1024 * 1024;

/** The bytes of the asset whose preview the panel can draw. */
export interface SlicePreview {
  projectId: string;
  assetId: string;
  /** The mime the shell classified; null before the answer. */
  mime: string | null;
  /** `url(data:…)` for `border-image-source`, built once per answer; null when there is none. */
  source: string | null;
  /** Why the read failed, as the shell states it. */
  error: string | null;
  /** A read is in the air for this asset. */
  loading: boolean;
}

export const slicePreview = signal<SlicePreview | null>(null);

/** The selection the next read should describe. */
let wanted: { projectId: string; assetId: string } | null = null;
/** The asset a read is in the air for, so no second read starts. */
let reading: string | null = null;
let connected = false;

/** `image/png`, never anything that could break out of the CSS `url(data:…)`. */
const IMAGE_MIME = /^image\/[a-z0-9.+-]+$/i;

/** Whether the answer carries a picture the page can draw. */
export function drawable(preview: SlicePreview | null): boolean {
  return preview !== null && preview.mime !== null && IMAGE_MIME.test(preview.mime) && preview.source !== null;
}

/**
 * Asks for the bytes of the asset on screen. Automatic callers pass the library's size: past
 * `AUTO_BYTES` nothing is posted, and the panel shows the preview button. The same asset is never
 * asked for twice, and a read already in the air is left to land first.
 */
export function prepareSlicePreview(
  projectId: string | null,
  assetId: string | null,
  size: number,
  auto: boolean,
): void {
  if (projectId === null || assetId === null) {
    wanted = null;
    reading = null;
    slicePreview.set(null);
    return;
  }
  if (auto && size > AUTO_BYTES) {
    // Past the automatic cap: the panel's button asks for it, explicitly. The state still names
    // the asset so no older bytes are drawn for it while the button waits.
    const current = slicePreview();
    if (current === null || current.assetId !== assetId) {
      slicePreview.set({ projectId, assetId, mime: null, source: null, error: null, loading: false });
    }
    return;
  }
  const current = slicePreview();
  if (
    current !== null &&
    current.assetId === assetId &&
    (current.loading || current.mime !== null || current.source !== null || current.error !== null)
  ) {
    return;
  }
  wanted = { projectId, assetId };
  if (reading !== null) {
    // One read at a time: the new selection waits for the answer that is in the air.
    if (current === null || current.assetId !== assetId || !current.loading) {
      slicePreview.set({ projectId, assetId, mime: null, source: null, error: null, loading: true });
    }
    return;
  }
  postRead();
}

function postRead(): void {
  if (wanted === null) return;
  const { projectId, assetId } = wanted;
  reading = assetId;
  slicePreview.set({ projectId, assetId, mime: null, source: null, error: null, loading: true });
  try {
    host.post("media.bytes", { projectId, assetId });
  } catch {
    reading = null;
    slicePreview.set({
      projectId,
      assetId,
      mime: null,
      source: null,
      error: t("panelNoHost"),
      loading: false,
    });
  }
}

/** Clears the box when the panel is left unpinned (`onPanelLeave`). */
export function forgetSlicePreview(): void {
  wanted = null;
  reading = null;
  slicePreview.set(null);
}

/** Applies `media.bytes`; a reply for an asset the person already left is dropped. */
export function applyBytesReply(
  data: { projectId?: unknown; assetId?: unknown; mime?: unknown; base64?: unknown; error?: unknown } | null | undefined,
): void {
  const assetId = typeof data?.assetId === "string" ? data.assetId : "";
  if (libraryReads.has(assetId) && reading !== assetId) return;
  if (reading === assetId) reading = null;
  const current = slicePreview();
  if (current === null) return;
  if (current.assetId !== assetId) {
    // The selection moved while this read was in the air: read the one on screen, once.
    if (reading === null && wanted !== null && wanted.assetId !== assetId) postRead();
    return;
  }
  const error = typeof data?.error === "string" && data.error !== "" ? data.error : null;
  const mime = typeof data?.mime === "string" ? data.mime : "";
  const base64 = typeof data?.base64 === "string" ? data.base64 : "";
  if (error !== null) {
    slicePreview.set({ ...current, mime: null, source: null, error, loading: false });
    return;
  }
  if (!IMAGE_MIME.test(mime)) {
    // Not a picture: keep the mime, offer no preview and no button.
    slicePreview.set({ ...current, mime, source: null, error: null, loading: false });
    return;
  }
  if (base64 === "") {
    slicePreview.set({ ...current, mime: null, source: null, error: t("work.error"), loading: false });
    return;
  }
  slicePreview.set({ ...current, mime, source: `url(data:${mime};base64,${base64})`, error: null, loading: false });
}

/**
 * The page the viewer hands the WebView: one box whose border is the asset, sliced by the insets
 * and stretched exactly as the legacy does (`AssetViewer.tsx:292-311`, the inset divided by three
 * for the viewer; the generator's variant divides by four). Self-contained, no script, no network:
 * the picture is the `data:` URL the shell returned, and the CSP allows nothing else.
 */
export function stretchPage(source: string, slice: AssetSlice, background: string, border: string): string {
  const w = (n: number) => String(Math.max(0, Math.round(n / 3)));
  const width = `${w(slice.top)}px ${w(slice.right)}px ${w(slice.bottom)}px ${w(slice.left)}px`;
  return `<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:">
<style>
html,body{margin:0;width:100%;height:100%;overflow:hidden;background:${background}}
.stage{box-sizing:border-box;width:100%;height:100%;padding:8px;display:flex;align-items:center;justify-content:center;border:1px solid ${border}}
.frame{box-sizing:content-box;width:160px;height:96px;border:1px solid transparent;border-image-source:${source};border-image-slice:${slice.top} ${slice.right} ${slice.bottom} ${slice.left} fill;border-image-width:${width};border-image-repeat:stretch}
</style>
</head><body><div class="stage"><div class="frame"></div></div></body></html>`;
}

/** Listens for the answer. Call once from the root. */
export function connectSlicePreview(): void {
  if (connected) return;
  connected = true;
  host.on<{ assetId?: unknown; mime?: unknown; base64?: unknown; error?: unknown }>("media.bytes", applyBytesReply);
}
