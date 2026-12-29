import { host, signal } from "nsh";
import { refreshLibrary } from "./library";
import { t } from "./store";

/**
 * The paid media providers as the Generate panel sees them: ElevenLabs (voice and effects) and
 * Higgsfield (image and video). The table, pricing and key state come from the app
 * (`ada-app::media::providers`), which is the only one that reads the keyring; no key is requested
 * or stored here. PixelVibing does not appear: the product retired it.
 *
 *   views → app   media.providers {}
 *                 media.speech { jobId, projectId, text, voice?, model? }
 *                 media.sfx { jobId, projectId, text, seconds? }
 *                 media.higgsfield { jobId, projectId, endpoint, body, prompt, ext, name?, kind, units? }
 *   app → views   media.providers { keyring: "ok" | "unavailable",
 *                                  providers: [{ id, label, keyEnv, keySlot, keyUrl,
 *                                                description, ready, kinds, pricing }] }
 *                 media.done { jobId, provider, kind, usd, sha256, path, asset }
 *                 media.error { jobId, provider, code, message, key?, params?, url? }
 */

/** One row of the provider pricing table, in its unit (`providers.ts:18-27`). */
export interface Price {
  kind: string;
  label: string;
  usd: number;
}

/** A provider with what it does, what it costs and whether its key is stored. */
export interface Provider {
  id: string;
  label: string;
  keyEnv: string;
  keySlot: string;
  keyUrl: string;
  description: string;
  ready: boolean;
  kinds: string[];
  pricing: Price[];
}

export type ProviderKeyring = "loading" | "ok" | "unavailable";

export interface PaidBusy {
  jobId: string;
  provider: string;
  kind: string;
}

export interface PaidResult {
  provider: string;
  kind: string;
  path: string;
  name: string;
}

export interface PaidFailure {
  provider: string;
  message: string;
}

export const providers = signal<Provider[]>([]);
/** `unavailable` is the OS keychain refusing to answer, never "no key". */
export const providerKeyring = signal<ProviderKeyring>("loading");
export const paidBusy = signal<PaidBusy | null>(null);
export const paidResult = signal<PaidResult | null>(null);
export const paidError = signal<PaidFailure | null>(null);

let activeJob: string | null = null;
let counter = 0;

/** Requests the table again. The app answers with the event of the same name. */
export function refreshProviders(): void {
  providerKeyring.set("loading");
  try {
    host.post("media.providers", {});
  } catch {
    providerKeyring.set("unavailable");
  }
}

const isProvider = (value: unknown): value is Provider =>
  typeof value === "object" && value !== null && typeof (value as { id?: unknown }).id === "string" && Array.isArray((value as { pricing?: unknown }).pricing);

function nextJob(provider: string, kind: string): string | null {
  if (paidBusy() !== null) return null;
  const job = `paid-${Date.now().toString(36)}-${++counter}`;
  activeJob = job;
  paidResult.set(null);
  paidError.set(null);
  paidBusy.set({ jobId: job, provider, kind });
  return job;
}

function send(jobId: string, provider: string, kind: string, name: string, data: Record<string, unknown>): boolean {
  try {
    host.post(name, data);
    return true;
  } catch {
    activeJob = null;
    paidBusy.set(null);
    paidError.set({ provider, message: t("generateNoHost") });
    return false;
  }
}

/** ElevenLabs speech: the prompt is the text to say. Empty text is never sent. */
export function paidSpeech(projectId: string | null, text: string): boolean {
  const said = text.trim();
  if (projectId === null || said === "") return false;
  const jobId = nextJob("elevenlabs", "speech");
  if (jobId === null) return false;
  return send(jobId, "elevenlabs", "speech", "media.speech", { jobId, projectId, text: said });
}

/** ElevenLabs sound effects: the prompt describes the effect. */
export function paidSfx(projectId: string | null, text: string): boolean {
  const said = text.trim();
  if (projectId === null || said === "") return false;
  const jobId = nextJob("elevenlabs", "sfx");
  if (jobId === null) return false;
  return send(jobId, "elevenlabs", "sfx", "media.sfx", { jobId, projectId, text: said });
}

/**
 * Higgsfield picture or video. The provider's model decides its body; the service offers no model
 * catalogue, so the card sends the documented text endpoints with the prompt as the model body.
 */
export function paidHiggsfield(projectId: string | null, prompt: string, kind: "image" | "video"): boolean {
  const text = prompt.trim();
  if (projectId === null || text === "") return false;
  const jobId = nextJob("higgsfield", kind);
  if (jobId === null) return false;
  const endpoint = kind === "video" ? "/v1/text2video" : "/v1/text2image";
  const ext = kind === "video" ? "mp4" : "png";
  return send(jobId, "higgsfield", kind, "media.higgsfield", {
    jobId,
    projectId,
    endpoint,
    body: { prompt: text },
    prompt: text,
    ext,
    kind,
    units: 1,
  });
}

const asText = (value: unknown): string => (typeof value === "string" ? value : "");

function messageOf(event: { message?: unknown; key?: unknown; params?: unknown }): string {
  const key = asText(event.key);
  const params = typeof event.params === "object" && event.params !== null && !Array.isArray(event.params)
    ? (event.params as Record<string, unknown>)
    : {};
  if (key !== "") {
    let text = t(key);
    if (text !== key) {
      for (const [name, value] of Object.entries(params)) text = text.split(`{${name}}`).join(String(value));
      return text;
    }
  }
  const message = asText(event.message);
  return message !== "" ? message : t("generateUnknownError");
}

/** Host events of the providers card. Call once from the root. */
export function connectPaidMedia(): void {
  host.on<{ keyring?: unknown; providers?: unknown }>("media.providers", (event) => {
    if (!event || !Array.isArray(event.providers)) return;
    providers.set(event.providers.filter(isProvider));
    providerKeyring.set(event.keyring === "unavailable" ? "unavailable" : "ok");
  });
  host.on<{ jobId?: unknown; provider?: unknown; kind?: unknown; path?: unknown; asset?: { name?: unknown } }>("media.done", (event) => {
    const jobId = asText(event?.jobId);
    if (activeJob === null || jobId !== activeJob) return;
    const busy = paidBusy();
    activeJob = null;
    paidBusy.set(null);
    paidError.set(null);
    paidResult.set({
      provider: asText(event?.provider) || busy?.provider || "",
      kind: asText(event?.kind) || busy?.kind || "",
      path: asText(event?.path),
      name: asText(event?.asset?.name),
    });
    refreshLibrary();
  });
  host.on<{ jobId?: unknown; provider?: unknown; message?: unknown; key?: unknown; params?: unknown }>("media.error", (event) => {
    const jobId = asText(event?.jobId);
    if (activeJob === null || jobId !== activeJob) return;
    const busy = paidBusy();
    activeJob = null;
    paidBusy.set(null);
    paidResult.set(null);
    paidError.set({
      provider: asText(event?.provider) || busy?.provider || "",
      message: messageOf(event ?? {}),
    });
  });
}
