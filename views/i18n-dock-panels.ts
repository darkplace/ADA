import type { Lang } from "./types";

/**
 * Strings the dock-parity audit added to the panels Plan, Delegations, Recap, Notes, Work, Viewer,
 * Generate and Terminal (change `dock-panels`). Merged into `STRINGS` (en, es, ar). Every "…Help" key
 * describes what a panel does not do yet or where a capability lives, behind its info glyph; none
 * labels a control.
 */
export const DOCK_PANEL_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = {
  en: {
    "goal.permissionWait": "Waiting for a permission decision.",
    dpPlanFailStreak: "Failed audits in a row",
    dpPlanUpdated: "Goal updated",
    dpPlanSteps: "Plan steps",
    dpDelegCounts: "{delegations} delegations · {calls} tool calls recorded",
    "task.searchReports": "Search reports and evidence",
    "task.noReport": "No report matches.",
    "task.model": "Model",
    dpRecapCreated: "Created",
    "notes.exportTitle": "Export note",
    "work.error": "Could not complete the operation.",
    "common.notReady": "Not ready",
    dpViewerProject: "Project media library",
    dpViewerGroup: "Group",
    dpViewerWorkflow: "Workflow",
    generateHelpStudio: "Prompt Studio is available in Explore. Copy a refined prompt there and paste it here; Generate sends the prompt as you wrote it.",
  },
  es: {
    "goal.permissionWait": "Esperando una decisión de permiso.",
    dpPlanFailStreak: "Auditorías fallidas seguidas",
    dpPlanUpdated: "Objetivo actualizado",
    dpPlanSteps: "Pasos del plan",
    dpDelegCounts: "{delegations} delegaciones · {calls} llamadas a herramientas registradas",
    "task.searchReports": "Buscar informes y evidencia",
    "task.noReport": "Ningún informe coincide.",
    "task.model": "Modelo",
    dpRecapCreated: "Creada",
    "notes.exportTitle": "Exportar nota",
    "work.error": "No se pudo completar la operación.",
    "common.notReady": "No listo",
    dpViewerProject: "Biblioteca multimedia del proyecto",
    dpViewerGroup: "Grupo",
    dpViewerWorkflow: "Workflow",
    generateHelpStudio: "Prompt Studio está disponible en Explore. Copia allí un prompt refinado y pégalo aquí; Generate envía el prompt tal como lo escribes.",
  },
  ar: {
    "goal.permissionWait": "بانتظار قرار إذن.",
    dpPlanFailStreak: "عمليات تدقيق فاشلة متتالية",
    dpPlanUpdated: "تحديث الهدف",
    dpPlanSteps: "خطوات الخطة",
    dpDelegCounts: "{delegations} تفويضات · {calls} استدعاءات أدوات مسجّلة",
    "task.searchReports": "ابحث في التقارير والأدلة",
    "task.noReport": "لا يوجد تقرير مطابق.",
    "task.model": "النموذج",
    dpRecapCreated: "أُنشئت",
    "notes.exportTitle": "تصدير الملاحظة",
    "work.error": "تعذّر إكمال العملية.",
    "common.notReady": "غير جاهز",
    dpViewerProject: "مكتبة وسائط المشروع",
    dpViewerGroup: "المجموعة",
    dpViewerWorkflow: "سير العمل",
    generateHelpStudio: "يتوفر Prompt Studio في Explore. انسخ الأمر المحسن هناك والصقه هنا؛ يُرسل Generate الأمر كما كتبته.",
  },
};
