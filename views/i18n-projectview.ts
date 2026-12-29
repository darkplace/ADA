// The strings the project page adds for the goal mode, the prompt library, the deletion and the
// declarations (en, es, ar). Where the legacy has the text it is the legacy's own (`src/shared/locales`);
// the declarations and the deletion body are this app's. Merged into `STRINGS` by `i18n.ts`.
import type { Lang } from "./types";

const rows: [string, string, string, string][] = [
  ["project.runAsGoal", "Run as goal", "Ejecutar como objetivo", "تشغيل كهدف"],
  [
    "project.goalBudgetHint",
    "0 means no budget. The goal keeps working until it is complete, fails twice or reaches the cap.",
    "0 significa sin presupuesto. El objetivo sigue hasta completarse, fallar dos veces o alcanzar el tope.",
    "0 تعني بلا ميزانية. يستمر الهدف حتى يكتمل أو يفشل مرتين أو يبلغ الحد.",
  ],
  ["project.ideas", "Ideas for this goal", "Ideas para este objetivo", "أفكار لهذا الهدف"],
  ["project.templates", "Templates", "Plantillas", "القوالب"],
  [
    "project.requestInfo",
    "The request the first task starts from. Edit it, or pick an idea that fits the action.",
    "La petición con la que arranca la primera tarea. Edítala o elige una idea que encaje con la acción.",
    "الطلب الذي يبدأ به أول مهمة. عدّله أو اختر فكرة تناسب الإجراء.",
  ],
  ["prompt.search", "Search prompts…", "Buscar prompts…", "ابحث في المطالبات…"],
  ["prompt.saveCurrent", "Save current", "Guardar actual", "حفظ الحالي"],
  ["prompt.name", "Name this request as a template…", "Ponle nombre a esta petición…", "سمِّ هذا الطلب كقالب…"],
  ["prompt.use", "Use", "Usar", "استخدام"],
  ["prompt.starter", "starter", "inicial", "أولي"],
  ["prompt.saved", "saved", "guardada", "محفوظ"],
  ["templates.thisGoal", "This goal", "Este objetivo", "هذا الهدف"],
  ["templates.all", "All", "Todos", "الكل"],
  ["templates.count", "{n} prompts", "{n} prompts", "{n} موجّهات"],
  ["templates.noMatch", "No prompt matches.", "Ningún prompt coincide.", "لا توجد مطالبة مطابقة."],
  ["templates.useAndStart", "Use and start the task", "Usar e iniciar la tarea", "استخدام وبدء المهمة"],
  ["templates.delete", "Delete template", "Borrar plantilla", "حذف القالب"],
  ["templates.favoriteAdd", "Add to favorites", "Añadir a favoritos", "إضافة إلى المفضلة"],
  ["templates.favoriteRemove", "Remove from favorites", "Quitar de favoritos", "إزالة من المفضلة"],
  [
    "pvPacksDeclared",
    "Plugin prompt packs and JSON import and export are not available.",
    "Los paquetes de prompts de plugins y la importación y exportación JSON no están disponibles.",
    "حزم مطالبات الإضافات واستيراد JSON وتصديره غير متاحة.",
  ],
  ["project.delete", "Delete project", "Borrar proyecto", "حذف المشروع"],
  ["project.deleteConfirm", "Delete \"{name}\" with its tasks, sandboxes and files? This cannot be undone.", "¿Borrar «{name}» con sus tareas, sandboxes y archivos? No se puede deshacer.", "هل تريد حذف «{name}» مع مهامه وصناديقه وملفاته؟ لا يمكن التراجع."],
  [
    "pvFolderKept",
    "The project's folder is not deleted: it stays on disk at {path}.",
    "La carpeta del proyecto no se borra: se queda en disco en {path}.",
    "لا يُحذف مجلد المشروع: يبقى على القرص في {path}.",
  ],
  ["pvDeleted", "Project deleted", "Proyecto borrado", "تم حذف المشروع"],
  ["common.openFolder", "Open folder", "Abrir carpeta", "فتح المجلد"],
  ["project.reports", "Reports", "Informes", "التقارير"],
  ["project.evidenceCount", "{n} evidence", "{n} evidencias", "{n} دليل"],
  ["project.unknowns", "Unknowns", "Incógnitas", "المجهولات"],
];

export const PROJECTVIEW_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = { en: {}, es: {}, ar: {} };
for (const [key, en, es, ar] of rows) {
  PROJECTVIEW_STRINGS.en[key] = en;
  PROJECTVIEW_STRINGS.es[key] = es;
  PROJECTVIEW_STRINGS.ar[key] = ar;
}
