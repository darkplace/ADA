// The strings of the data panels of the dock (Log, Usage, System, Builder) as the `dock-panels`
// change adds them (en, es, ar). Merged into `STRINGS` by `i18n.ts`.
import type { Lang } from "./types";

const rows: [string, string, string, string][] = [
  // Usage: the month, by provider and by project, the cap and what is declared.
  ["ddMonth", "This month", "Este mes", "هذا الشهر"],
  ["usage.ofCap", "of {cap}", "de {cap}", "من {cap}"],
  ["ddNoCap", "No monthly cap", "Sin tope mensual", "لا حد شهري"],
  ["ddCapShare", "{percent}% of the cap", "{percent} % del tope", "{percent}٪ من الحد"],
  ["usage.warnAt", "Warning at {percent}%", "Aviso al {percent}%", "تنبيه عند {percent}%"],
  ["main.budget.monthly", "The monthly budget is spent ({spent} of {cap}). Raise it in Settings or wait for next month.", "El presupuesto mensual está agotado ({spent} de {cap}). Súbelo en Ajustes o espera al próximo mes.", "نفدت الميزانية الشهرية ({spent} من {cap}). ارفعها في الإعدادات أو انتظر الشهر القادم."],
  ["ddMonthNote", "Summed from the stored task costs by creation date (UTC month). Estimates, not invoices.", "Suma de los costes guardados de las tareas por fecha de creación (mes UTC). Estimaciones, no facturas.", "مجموع تكاليف المهام المحفوظة حسب تاريخ الإنشاء (شهر UTC). تقديرات وليست فواتير."],
  ["ddByProvider", "By provider", "Por proveedor", "حسب المزوّد"],
  ["ddByProject", "By project", "Por proyecto", "حسب المشروع"],
  ["ddNone", "No task was created this month.", "Este mes no se ha creado ninguna tarea.", "لم تُنشأ أي مهمة هذا الشهر."],
  ["ddTasks", "{n} tasks", "{n} tareas", "{n} مهام"],
  ["ddProviderCap", "cap {cap}", "tope {cap}", "الحد {cap}"],
  ["ddQuotas", "Provider quotas", "Cuotas de proveedor", "حصص المزوّدين"],
  ["ddHealth", "Runtime health", "Salud del runtime", "سلامة بيئة التشغيل"],
  ["ddThisTask", "This task", "Esta tarea", "هذه المهمة"],

  // Log: the columns and the payload of an event.
  ["eventLog.summary", "Summary", "Resumen", "الملخص"],
  ["eventLog.time", "Time", "Hora", "الوقت"],
  ["chat.input", "Input", "Entrada", "المدخلات"],
  ["chat.result", "Result", "Resultado", "النتيجة"],
  ["settings.nativeTool", "Tool", "Herramienta", "الأداة"],
  ["trace.filter.file", "Files", "Archivos", "الملفات"],
  ["tui.section.error", "Error", "Error", "خطأ"],
  ["task.model", "Model", "Modelo", "النموذج"],
  ["task.tokens", "Tokens", "Tokens", "الرموز"],
  ["task.cost", "Cost", "Coste", "التكلفة"],
  ["task.showMore", "Show more", "Mostrar más", "عرض المزيد"],
  ["task.showLess", "Show less", "Mostrar menos", "عرض أقل"],

  // System: what the panel declares.
  ["ddSystemKeyring", "Keyring", "Llavero", "سلسلة المفاتيح"],
  ["ddSystemNotices", "Notices", "Avisos", "إشعارات"],

  // Builder: the runs, the detail and what is declared.
  ["ddBuilderRunDetail", "Run detail", "Detalle de la ejecución", "تفاصيل التشغيل"],
  ["ddBuilderPick", "Select a run to see its messages and calls.", "Selecciona una ejecución para ver sus mensajes y llamadas.", "اختر عملية تشغيل لرؤية رسائلها واستدعاءاتها."],
  ["ddBuilderMode", "Mode", "Modo", "الوضع"],
  ["ddBuilderMedia", "Media generation", "Generación de medios", "توليد الوسائط"],
];

export const DOCK_DATA_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = { en: {}, es: {}, ar: {} };
for (const [key, en, es, ar] of rows) {
  DOCK_DATA_STRINGS.en[key] = en;
  DOCK_DATA_STRINGS.es[key] = es;
  DOCK_DATA_STRINGS.ar[key] = ar;
}
