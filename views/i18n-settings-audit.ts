// The strings added by the Settings audit against the Electron pages (en, es, ar). Merged into
// `STRINGS` by `i18n.ts`. Product names (Jev, Command Code, FreeLLMAPI, OpenRouter…) stay as they are.
import type { Lang } from "./types";

const rows: [string, string, string, string][] = [
  // About
  ["abCheckNow", "Check now", "Comprobar ahora", "تحقق الآن"],
  // Usage
  ["usMeter", "Used", "Usado", "المستخدم"],
  ["usMeterNote", "The month's accumulated spend across every task and provider. The monthly cap leaves out FreeLLMApi and the providers you added.", "Gasto acumulado del mes entre todas las tareas y proveedores. El límite mensual excluye FreeLLMApi y los proveedores que añadiste.", "إجمالي الإنفاق المتراكم لهذا الشهر عبر كل المهام والمزوّدين. لا يشمل الحد الشهري FreeLLMApi ولا المزوّدين الذين أضفتهم."],
  ["usage.ofCap", "of {cap}", "de {cap}", "من {cap}"],
  // Sessions
  ["settings.archived", "Archived", "Archivadas", "المؤرشفة"],
  // Specialist
  ["chain.reserve", "Reserve {n}", "Reserva {n}", "احتياطي {n}"],
  ["settings.chainPrimaryOnly", "Primary only", "Solo primario", "الأساسي فقط"],
  ["motores.title", "Motores", "Motores", "Motores"],
  ["motores.lede", "Choose which model plans the work and which runs it. A destination is an account, its plan and a model; keep one fixed, or put several in rotation.", "Elige qué modelo planifica el trabajo y cuál lo ejecuta. Un destino es una cuenta, su plan y un modelo; fija uno o pon varios en rotación.", "اختر النموذج الذي يخطّط والنموذج الذي ينفّذ. الهدف حساب وخطته ونموذج؛ ثبّت واحدًا أو ضع عدة في التبديل."],
  // Integrations and Jev
  ["usage.quotaAuto", "Auto", "Auto", "تلقائي"],
  ["integrations.jev.noKey", "No Jev provider is configured: add Command Code, FreeLLMAPI or OpenRouter.", "No hay proveedor de Jev configurado: añade Command Code, FreeLLMAPI u OpenRouter.", "لا يوجد مزوّد Jev مهيأ: أضف Command Code أو FreeLLMAPI أو OpenRouter."],
  ["integrations.jev.missingKey", "No Jev provider has a key: add one for Command Code, FreeLLMAPI or OpenRouter.", "Ningún proveedor de Jev tiene clave: añade una para Command Code, FreeLLMAPI u OpenRouter.", "لا يملك أي مزوّد Jev مفتاحًا: أضف مفتاحًا لـ Command Code أو FreeLLMAPI أو OpenRouter."],
  // Builder
  ["bdStatEngine", "Engine state", "Estado del motor", "حالة المحرك"],
  ["bdStatBackend", "Platform", "Plataforma", "المنصة"],
  ["integrations.local.onDemand", "Starts on demand", "Se inicia bajo demanda", "يبدأ عند الطلب"],
  ["integrations.local.state.error", "Error", "Error", "Error"],
  // Assets
  ["assets.gpu", "GPU", "GPU", "GPU"],
  ["assets.gpu.idle", "Release after idle", "Liberar tras inactividad", "حرّر بعد الخمول"],
  ["assets.gpu.never", "Never", "Nunca", "أبدًا"],
  ["assets.gpu.minutes", "{count} min", "{count} min", "{count} دقيقة"],
  ["assets.gpu.release", "Free models", "Liberar modelos", "حرّر النماذج"],
  ["assets.engineTest", "Test", "Probar", "اختبار"],
  ["assets.gpu.total", "Total", "Total", "الإجمالي"],
  ["assets.gpu.used", "In use", "En uso", "المستخدم"],
  ["assets.gpu.free", "Free", "Libre", "المتاح"],
  ["assets.gpu.tight", "Almost full", "Casi llena", "شبه ممتلئة"],
  ["assets.gpu.holders", "Holding the card", "Ocupan la tarjeta", "تشغل البطاقة"],
  ["assets.gpu.noHolders", "Nothing large is holding the card.", "Nada grande ocupa la tarjeta.", "لا شيء كبير يشغل البطاقة."],
  ["assets.gpu.unavailable", "No GPU driver answered on this machine.", "Ningún controlador de GPU respondió en esta máquina.", "لم يستجب أي تعريف GPU على هذا الجهاز."],
  ["assets.gpu.freed", "The engines released the card.", "Los motores liberaron la tarjeta.", "حرّرت المحركات البطاقة."],
  ["assets.gpu.nothing", "Neither engine answered; nothing had to be freed.", "Ningún motor respondió; no había nada que liberar.", "لم يستجب أي محرك؛ لم يكن هناك ما يُحرَّر."],
  ["builder.reason.cli", "{program} is not installed on this computer.", "{program} no está instalado en este equipo.", "{program} غير مثبّت على هذا الكمبيوتر."],
  ["main.error.localOnly", "The local model endpoint must be localhost or a private address.", "El endpoint del modelo local debe ser localhost o una dirección privada.", "يجب أن تكون نقطة نهاية الموديل المحلي localhost أو عنوانًا خاصًا."],
];

export const AUDIT_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = { en: {}, es: {}, ar: {} };
for (const [key, en, es, ar] of rows) {
  AUDIT_STRINGS.en[key] = en;
  AUDIT_STRINGS.es[key] = es;
  AUDIT_STRINGS.ar[key] = ar;
}
