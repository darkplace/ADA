// Provider and model brand logos served by the host from its cached models.dev catalog
// (`ada.glyphs.catalog`). Provider logos fall back to the legacy `ProviderMark`; a model logo
// exists only when the catalog maps its `<provider>/<model>` to a lab, never borrowing the
// provider's mark.
import { colorScheme, host, Image, signal, token } from "nsh";
import { GLYPH_SIZE, type GlyphTone } from "../glyph";
import { round } from "./corner";
import { ProviderMark } from "./provider-marks";

/** Provider id -> logo URL (`asset:/glyphs/providers/<id>.svg`). */
export const providerLogoMap = signal<Record<string, string>>({});
/** `<provider>/<model>` -> lab logo URL (`asset:/glyphs/labs/<lab>.svg`). */
export const modelLogoMap = signal<Record<string, string>>({});
/** Logo URLs whose `<Image>` failed to load: they stay on the legacy fallback for good. */
export const logoLoadFailures = signal<Record<string, true>>({});

const asStringMap = (raw: unknown): Record<string, string> => {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return {};
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(raw as Record<string, unknown>)) {
    if (typeof value === "string" && value !== "") out[key] = value;
  }
  return out;
};

let connected = false;

/** Subscribes to the host catalog once and asks for the cached mapping (`{}` post). */
export function connectBrandGlyphs(): void {
  if (connected) return;
  connected = true;
  host.on<unknown>("ada.glyphs.catalog", (raw) => {
    const payload =
      raw !== null && typeof raw === "object" && !Array.isArray(raw) ? (raw as Record<string, unknown>) : {};
    providerLogoMap.set(asStringMap(payload.providers));
    modelLogoMap.set(asStringMap(payload.models));
    // A new catalog may point at new URLs: every logo gets a fresh attempt.
    logoLoadFailures.set({});
  });
  host.post("ada.glyphs.catalog", {});
}

const failed = (url: string): boolean => logoLoadFailures()[url] === true;

// The catalog SVGs are monochrome black, so the tile behind them is always a light token of the
// active appearance: a black glyph never sinks into a dark surface and follows a live theme switch.
const logoTile = (): string => (colorScheme() === "dark" ? token("foreground") : token("background"));

const markFailed = (url: string): void => {
  const current = logoLoadFailures();
  if (current[url] === true) return;
  logoLoadFailures.set({ ...current, [url]: true });
};

/** The provider's logo URL, or `""` when the catalog has no entry for it. */
export function providerLogoUrl(provider: string): string {
  const map = providerLogoMap();
  return map[provider] ?? map[String(provider ?? "").toLowerCase()] ?? "";
}

/** The model's lab logo URL, or `""` when the catalog does not map `<provider>/<model>`. */
export function modelLogoUrl(provider: string, model: string): string {
  if (provider === "" || model === "") return "";
  return modelLogoMap()[`${provider}/${model}`] ?? "";
}

/** The provider's logo from the catalog, or the legacy `ProviderMark` when absent or failed. */
export function ProviderLogo(props: { provider: string; size?: number; tone?: GlyphTone }) {
  const size = (): number => props.size ?? GLYPH_SIZE.logo;
  const url = (): string => providerLogoUrl(props.provider);
  const showImage = (): boolean => url() !== "" && !failed(url());
  return (
    <If
      when={showImage()}
      else={<ProviderMark provider={props.provider} size={size()} tone={props.tone ?? "neutral"} />}
    >
      <Image
        src={url()}
        testID={`provider-logo ${props.provider}`}
        accessibilityElementsHidden
        accessibilityLabel={`provider logo ${props.provider}`}
        class={`shrink-0 border border-border/60 ${round("chip")}`}
        style={{ width: size(), height: size(), backgroundColor: logoTile() }}
        onError={() => markFailed(url())}
      />
    </If>
  );
}

/** The model's lab logo from the catalog; `null` when unknown (never the provider's mark). */
export function ModelLogo(props: { provider: string; model: string; size?: number }) {
  const size = (): number => props.size ?? GLYPH_SIZE.logo;
  const url = (): string => modelLogoUrl(props.provider, props.model);
  const show = (): boolean => url() !== "" && !failed(url());
  return (
    <If when={show()}>
      <Image
        src={url()}
        testID={`model-logo ${props.provider}/${props.model}`}
        accessibilityElementsHidden
        accessibilityLabel={`model logo ${props.provider}/${props.model}`}
        class={`shrink-0 border border-border/60 ${round("chip")}`}
        style={{ width: size(), height: size(), backgroundColor: logoTile() }}
        onError={() => markFailed(url())}
      />
    </If>
  );
}
