import type { Lang } from "./types";

/** Strings of the shell around the screens: the left sidebar and the task tabs (en, es, ar). */
const rows: [string, string, string, string][] = [
  ["nav.newProject", "New project", "Nuevo proyecto", "مشروع جديد"],
  ["nav.search", "Search projects and tasks", "Buscar proyectos y tareas", "ابحث في المشاريع والمهام"],
  ["common.search", "Search", "Buscar", "بحث"],
  ["nav.explore", "Explore", "Explorar", "استكشاف"],
  ["nav.projects", "Projects", "Proyectos", "المشاريع"],
  ["nav.inWork", "In work", "En curso", "قيد التنفيذ"],
  ["nav.noProjects", "No project yet. What you create shows up here.", "Aún no hay proyectos. Lo que crees aparecerá aquí.", "لا يوجد مشروع بعد. سيظهر ما تنشئه هنا."],
  ["nav.noResults", "No matches", "Sin resultados", "لا توجد نتائج"],
  ["navMore", "+{n} more in work", "+{n} más en curso", "+{n} أخرى قيد العمل"],
  ["nav.noTasks", "No task yet.", "Aún no hay tareas.", "لا توجد مهمة بعد."],
  ["nav.collapse", "Collapse", "Contraer", "طي"],
  ["nav.expand", "Expand", "Expandir", "توسيع"],
  ["nav.showArchived", "Show archived", "Mostrar archivadas", "إظهار المؤرشفة"],
  ["nav.hideArchived", "Hide archived", "Ocultar archivadas", "إخفاء المؤرشفة"],
  ["title.closeLeft", "Collapse the project panel ({mod+b})", "Plegar el panel de proyectos ({mod+b})", "طي لوحة المشروع ({mod+b})"],
  ["title.openLeft", "Open the project panel ({mod+b})", "Abrir el panel de proyectos ({mod+b})", "فتح لوحة المشروع ({mod+b})"],
  ["task.pin", "Pin to top", "Fijar arriba", "تثبيت في الأعلى"],
  ["task.unpin", "Unpin", "Quitar de arriba", "إلغاء التثبيت"],
  ["task.archive", "Archive", "Archivar", "أرشفة"],
  ["task.unarchive", "Unarchive", "Desarchivar", "إلغاء الأرشفة"],
  ["navVersion", "ADA {version} beta", "ADA {version} beta", "ADA {version} تجريبي"],
  ["task.rename", "Rename task", "Renombrar tarea", "إعادة تسمية المهمة"],
  ["task.tabs", "Open tasks", "Tareas abiertas", "المهام المفتوحة"],
  ["tui.project.heldBy", "In use by {app} (process {pid})", "En uso por {app} (proceso {pid})", "قيد الاستخدام بواسطة {app} (العملية {pid})"],
  ["title.restore", "Restore", "Restaurar", "استعادة"],
  ["panel.resizeProjects", "Resize the project panel", "Redimensionar el panel de proyectos", "تغيير حجم لوحة المشاريع"],
  ["panel.resizeTask", "Resize the task panel", "Redimensionar el panel de la tarea", "تغيير حجم لوحة المهمة"],
  ["title.minimize", "Minimize", "Minimizar", "تصغير"],
  ["title.maximize", "Maximize", "Maximizar", "تكبير"],
  ["title.close", "Close", "Cerrar", "إغلاق"],
  ["nshFailed", "The interface could not start.", "No se pudo iniciar la interfaz.", "تعذر تشغيل الواجهة."],
];

export const SHELL_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = { en: {}, es: {}, ar: {} };
for (const [key, en, es, ar] of rows) {
  SHELL_STRINGS.en[key] = en;
  SHELL_STRINGS.es[key] = es;
  SHELL_STRINGS.ar[key] = ar;
}
