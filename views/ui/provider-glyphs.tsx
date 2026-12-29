// The provider mark used by the model pickers and Settings: the real legacy `ProviderMark.tsx`
// shapes, mono in the current tone, with the legacy `Plug` fallback for unknown providers. The
// catalog logos (`ProviderLogo`/`ModelLogo`) live in `brand-glyphs.tsx` and are re-exported here.
import { GLYPH_SIZE, type GlyphTone } from "../glyph";
import { ProviderMark, providerMarkKey } from "./provider-marks";

export {
  ModelLogo,
  ProviderLogo,
  connectBrandGlyphs,
  logoLoadFailures,
  modelLogoMap,
  modelLogoUrl,
  providerLogoMap,
  providerLogoUrl,
} from "./brand-glyphs";

/** The legacy mark key for a provider (or `Plug` when its legacy mark is unknown). */
export function providerGlyph(provider: string, _model?: string): string {
  return providerMarkKey(provider) ?? "Plug";
}

/** The legacy provider mark of a row: a decorative glyph, the row's text carries its name. */
export function ProviderGlyph(props: {
  provider: string;
  model?: string;
  size?: number;
  tone?: GlyphTone;
}) {
  return (
    <ProviderMark
      provider={props.provider}
      size={props.size ?? GLYPH_SIZE.logo}
      tone={props.tone ?? "neutral"}
    />
  );
}
