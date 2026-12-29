// The refined idea and template texts for the 11 languages beyond en/es/ar, combined from the two
// translation modules. `i18n.ts` merges this after LANGUAGE_STRINGS so the new content wins the
// legacy dictionaries; empty language blocks fall back to the legacy text.
import type { Lang } from "./types";
import { TEMPLATE_INTL_A_STRINGS } from "./i18n-templates-intl-a";
import { TEMPLATE_INTL_B_STRINGS } from "./i18n-templates-intl-b";

export const TEMPLATE_INTL_STRINGS: Partial<Record<Lang, Record<string, string>>> = {
  ...TEMPLATE_INTL_A_STRINGS,
  ...TEMPLATE_INTL_B_STRINGS,
};
