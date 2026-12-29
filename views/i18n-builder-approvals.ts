// The strings of the pending requests (approvals and questions) of the Builder panel (en, es, ar).
// Merged into `STRINGS` by `i18n.ts`.
import type { Lang } from "./types";

const rows: [string, string, string, string][] = [
  ["builder.questions", "Its questions", "Sus preguntas", "أسئلته"],
  ["chat.approvalNeeded", "approval needed", "aprobación necesaria", "الموافقة مطلوبة"],
  ["chat.arguments", "Arguments", "Argumentos", "الوسائط"],
  ["builder.allow", "Allow", "Permitir", "السماح"],
  ["builder.always", "Always", "Siempre", "دائمًا"],
  ["builder.deny", "Deny", "Denegar", "رفض"],
  ["builder.answer", "Type an answer…", "Escribe una respuesta…", "اكتب إجابة…"],
  ["builder.noteSend", "Send", "Enviar", "إرسال"],
  ["chat.turn.waiting", "Waiting for you.", "Esperándote.", "بانتظارك."],
  ["bqClosed", "The engine closed it (timeout)", "El motor la cerró (timeout)", "أغلقها المحرّك (انتهت المهلة)"],
];

export const BUILDER_APPROVALS_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = { en: {}, es: {}, ar: {} };
for (const [key, en, es, ar] of rows) {
  BUILDER_APPROVALS_STRINGS.en[key] = en;
  BUILDER_APPROVALS_STRINGS.es[key] = es;
  BUILDER_APPROVALS_STRINGS.ar[key] = ar;
}
