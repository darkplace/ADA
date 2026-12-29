// The strings of Play on a project (change `builder-play`): the button, the notice when the result
// runs with no address and the reasons it could not be played (en, es, ar). Merged into `STRINGS` by `i18n.ts`.
import type { Lang } from "./types";

const rows: [string, string, string, string][] = [
  ["builder.play", "Play", "Reproducir", "تشغيل"],
  ["playRunning", "The result is running.", "El resultado se está ejecutando.", "النتيجة قيد التشغيل."],
  ["playFailed", "Could not play the project", "No se pudo jugar el proyecto", "تعذّر تشغيل المشروع"],
  ["playUnknown", "the shell gave no reason", "el shell no dio ningún motivo", "لم يذكر الشل أي سبب"],
  ["playNoHost", "there is no shell to answer", "no hay shell que responda", "لا يوجد شل للرد"],
  ["playBadUrl", "the address is not a web page", "la dirección no es una página web", "العنوان ليس صفحة ويب"],
];

export const PLAY_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = { en: {}, es: {}, ar: {} };
for (const [key, en, es, ar] of rows) {
  PLAY_STRINGS.en[key] = en;
  PLAY_STRINGS.es[key] = es;
  PLAY_STRINGS.ar[key] = ar;
}
