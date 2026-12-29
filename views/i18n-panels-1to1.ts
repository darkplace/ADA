import type { Lang } from "./types";

/**
 * Strings of the 1:1 pass over the dock's group A (change `panels-1to1`): Builder's tabs and run
 * card, the Notes actions that now use the system clipboard, and Work's Copy path. Merged into
 * `STRINGS` (en, es, ar).
 */
export const PANELS_1TO1_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = {
  en: {
    "builder.noChecks": "No check yet. One appears after the first build.",
    "builder.mediaEmpty": "Files you add here belong to the project and stay with the build.",
    "builder.brief": "Brief",
    "builder.noReply": "The builder has not replied yet.",
    "notes.copy": "Copy",
    "notes.paste": "Paste",
    "notes.copied": "Copied",
    "work.copyPath": "Copy path",
    "work.copied": "Path copied",
    buStatus: "Status",
    buNewBuild: "New build",
    "builder.idle": "Idle",
    buTab_build: "Build",
    buTab_checks: "Checks",
    buTab_chat: "Chat",
    buTab_media: "Media",
  },
  es: {
    "builder.noChecks": "Aún no hay checks. Aparecen tras la primera construcción.",
    "builder.mediaEmpty": "Los archivos que añadas aquí pertenecen al proyecto y se quedan con el build.",
    "builder.brief": "Brief",
    "builder.noReply": "El builder aún no ha respondido.",
    "notes.copy": "Copiar",
    "notes.paste": "Pegar",
    "notes.copied": "Copiado",
    "work.copyPath": "Copiar ruta",
    "work.copied": "Ruta copiada",
    buStatus: "Estado",
    buNewBuild: "Nueva construcción",
    "builder.idle": "En espera",
    buTab_build: "Construcción",
    buTab_checks: "Comprobaciones",
    buTab_chat: "Chat",
    buTab_media: "Medios",
  },
  ar: {
    "builder.noChecks": "لا يوجد فحص بعد. يظهر بعد أول بناء.",
    "builder.mediaEmpty": "الملفات التي تضيفها هنا تنتمي إلى المشروع وتبقى مع البناء.",
    "builder.brief": "الموجز",
    "builder.noReply": "لم يرد الباني بعد.",
    "notes.copy": "نسخ",
    "notes.paste": "لصق",
    "notes.copied": "تم النسخ",
    "work.copyPath": "نسخ المسار",
    "work.copied": "تم نسخ المسار",
    buStatus: "الحالة",
    buNewBuild: "بناء جديد",
    "builder.idle": "خامل",
    buTab_build: "بناء",
    buTab_checks: "الفحوص",
    buTab_chat: "دردشة",
    buTab_media: "وسائط",
  },
};
