// The strings of the desktop bridge (open and reveal paths): the Work actions, Open data folder and
// the reason a path could not be opened (en, es, ar). Merged into `STRINGS` by `i18n.ts`.
import type { Lang } from "./types";

const rows: [string, string, string, string][] = [
  ["work.reveal", "Show in file manager", "Mostrar en el explorador", "إظهار في مدير الملفات"],
  ["settings.openDataFolder", "Open data folder", "Abrir carpeta de datos", "فتح مجلد البيانات"],
  ["fsOpenFailed", "Could not open the path", "No se pudo abrir la ruta", "تعذّر فتح المسار"],
  ["fsOpenUnknown", "the system gave no reason", "el sistema no dio ningún motivo", "لم يذكر النظام أي سبب"],
];

export const DESKTOP_BRIDGE_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = { en: {}, es: {}, ar: {} };
for (const [key, en, es, ar] of rows) {
  DESKTOP_BRIDGE_STRINGS.en[key] = en;
  DESKTOP_BRIDGE_STRINGS.es[key] = es;
  DESKTOP_BRIDGE_STRINGS.ar[key] = ar;
}
