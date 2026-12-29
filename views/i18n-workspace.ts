import type { Lang } from "./types";
const rows: [string, string, string, string][] = [
  ["wsPruneNote", "Stored retention settings. Clean up now runs only after you confirm it. The automatic switch above is stored, but nothing runs automatically yet: that is a later phase.", "Ajustes de retención guardados. Limpiar ahora solo actúa tras confirmarlo. El interruptor automático de arriba se guarda, pero aún no se ejecuta nada automáticamente: es una fase posterior.", "إعدادات الاحتفاظ المحفوظة. التنظيف الآن لا ينفَّذ إلا بعد تأكيدك. المفتاح التلقائي أعلاه محفوظ لكن لا شيء يعمل تلقائياً بعد: هذه مرحلة لاحقة."],
  ["settings.cleanupNow", "Clean up now", "Limpiar ahora", "نظّف الآن"],
  ["settings.checking", "Checking…", "Comprobando…", "جارٍ التحقق…"],
  ["wsCleanRules", "Only done, failed and cancelled tasks older than the retention window are touched. Pinned tasks, tasks in work, and running or pending tasks never are.", "Solo se tocan las tareas terminadas, fallidas y canceladas más antiguas que la ventana de retención. Las fijadas, las en trabajo y las en marcha o pendientes nunca.", "لا تُمَسّ إلا المهام المنتهية والفاشلة والملغاة الأقدم من نافذة الاحتفاظ. المهام المثبّتة وقيد العمل وقيد التشغيل أو المعلّقة لا تُمَسّ أبداً."],
  ["wsCleanNone", "Nothing to clean up: no finished task is older than {days} days.", "Nada que limpiar: ninguna tarea terminada tiene más de {days} días.", "لا شيء للتنظيف: لا توجد مهمة منتهية أقدم من {days} يوماً."],
  ["wsCleanAskArchive", "{count} finished tasks older than {days} days will be archived. They stay in the list as archived.", "Se archivarán {count} tareas terminadas con más de {days} días. Siguen en la lista como archivadas.", "ستُؤرشف {count} مهمة منتهية أقدم من {days} يوماً. تبقى في القائمة كمؤرشفة."],
  ["wsCleanAskDelete", "{count} finished tasks older than {days} days will be deleted with their messages and events. This cannot be undone.", "Se eliminarán {count} tareas terminadas con más de {days} días, con sus mensajes y eventos. No se puede deshacer.", "ستُحذف {count} مهمة منتهية أقدم من {days} يوماً مع رسائلها وأحداثها. لا يمكن التراجع."],
  ["common.yes", "Yes", "Sí", "نعم"],
  ["common.cancel", "Cancel", "Cancelar", "إلغاء"],
  ["wsCleanDoneArchive", "Archived {count} tasks.", "Se archivaron {count} tareas.", "تمت أرشفة {count} مهمة."],
  ["wsCleanDoneDelete", "Deleted {count} tasks.", "Se eliminaron {count} tareas.", "تم حذف {count} مهمة."],
  ["settings.cleanupNothing", "Nothing to clean up.", "No hay nada que limpiar.", "لا شيء لتنظيفه."],
  ["wsSearchProjects", "Search projects by name", "Buscar proyectos por nombre", "البحث عن المشاريع بالاسم"],
  ["settings.withSpecialist", "With specialist", "Con especialista", "مع مختص"],
  ["settings.openProject", "Open", "Abrir", "فتح"],
  ["wsManageProjects", "Manage projects", "Gestionar proyectos", "إدارة المشاريع"],
  ["settings.projectsInfo", "Each project keeps its own model and specialist chain. Open one to change them.", "Cada proyecto guarda su modelo y su cadena de especialistas. Abre uno para cambiarlos.", "لكل مشروع نموذجه وسلسلة متخصصيه. افتح مشروعًا لتغييرها."],
  ["settings.history", "History", "Historial", "السجل"],
  ["settings.retention", "Retention", "Retención", "الاحتفاظ"],
  ["wsSearchSessions", "Search sessions or projects", "Buscar sesiones o proyectos", "البحث عن الجلسات أو المشاريع"],
  ["wsAllStates", "All states", "Todos los estados", "كل الحالات"],
  ["wsTokens", "Tokens in / out", "Tokens entrada / salida", "الرموز الداخلة / الخارجة"],
  ["wsTotalTokens", "Total tokens", "Tokens totales", "إجمالي الرموز"],
  ["settings.sessions", "Sessions", "Sesiones", "الجلسات"],
  ["task.open", "Open", "Abrir", "فتح"],
  ["settings.retentionAction", "When the window ends", "Al terminar la retención", "عند انتهاء المدة"],
  ["settings.confirmDelete", "Confirm before deleting", "Confirmar al borrar", "التأكيد قبل الحذف"],
  ["settings.retentionArchive", "Archive", "Archivo comprimido", "أرشيف"],
  ["settings.retentionDelete", "Delete", "Eliminar", "حذف"],
  ["settings.sessionRetentionInfo", "Deletes finished tasks older than this window, with their files.", "Borra las tareas terminadas más antiguas que este plazo, con sus archivos.", "يحذف المهام المنتهية الأقدم من هذه المدة مع ملفاتها."],
  ["motores.catalog", "Available destinations", "Destinos disponibles", "الوجهات المتاحة"],
  ["settings.chain", "Chain", "Cadena", "السلسلة"],
  ["motores.orchestrator", "Orchestrator", "Orquestador", "المنسّق"],
  ["settings.effort", "Reasoning effort", "Esfuerzo de razonamiento", "جهد الاستدلال"],
  ["chain.rotate", "Rotate on quota", "Rotar por cuota", "التدوير عند نفاد الحصة"],
  ["motores.add", "Add destination", "Añadir destino", "إضافة وجهة"],
  ["chain.remove", "Remove", "Quitar", "إزالة"],
  ["settings.freeChainUp", "Move up", "Subir", "تحريك لأعلى"],
  ["settings.freeChainDown", "Move down", "Bajar", "تحريك لأسفل"],
  ["providers.edit", "Edit", "Editar", "تعديل"],
  ["wsEngine", "Engine", "Motor", "المحرك"],
  ["runtime.account", "Account", "Cuenta", "الحساب"],
  ["wsAccountHelp", "Stored account identifier; availability is unknown until runtime account discovery is ported.", "Identificador de cuenta guardado; disponibilidad desconocida hasta portar el descubrimiento de cuentas.", "معرّف الحساب المحفوظ؛ التوفر غير معروف حتى نقل اكتشاف الحسابات."],
  ["chain.codexSource", "Codex source", "Fuente de Codex", "مصدر Codex"],
  ["settings.baseUrl", "Base URL", "URL base", "عنوان URL الأساسي"],
  ["settings.defaultCli", "Default CLI", "CLI predeterminado", "CLI الافتراضي"],
  ["settings.timeout", "Inactivity timeout (minutes)", "Espera de inactividad (minutos)", "مهلة الخمول (دقائق)"],
  ["integrations.jev.provider", "Jev provider", "Proveedor de Jev", "مزوّد Jev"],
  ["integrations.jev.freeModel", "FreeLLMAPI model", "Modelo de FreeLLMAPI", "نموذج FreeLLMAPI"],
  ["setup.preferences", "Preferences", "Preferencias", "التفضيلات"],
  ["wsHidden", "Hidden models", "Modelos ocultos", "النماذج المخفية"],
  ["wsHide", "Hide model", "Ocultar modelo", "إخفاء النموذج"],
  ["wsShow", "Show model", "Mostrar modelo", "إظهار النموذج"],
  ["wsProviderOrder", "Provider order", "Orden de proveedores", "ترتيب المزوّدين"],
  ["common.noResults", "No match.", "Sin coincidencias.", "لا نتائج مطابقة."],
  ["motores.chooseTarget", "Choose a destination", "Elegir destino", "اختر وجهة"],
  ["wsModelInvalid", "Choose a model from the catalog, or enter a model for an open endpoint.", "Elige un modelo del catálogo o introduce uno para un endpoint abierto.", "اختر نموذجاً من الفهرس أو أدخل نموذجاً لنقطة نهاية مفتوحة."],
  ["motores.notReady", "Not configured", "Sin configurar", "غير مهيأة"],
  ["motores.rotateHint", "If a destination runs out of quota or loses its session, ADA tries the next one.", "Si un destino agota la cuota o pierde la sesión, ADA prueba el siguiente.", "إذا نفدت حصة وجهة أو فقدت جلستها، تجرّب ADA الوجهة التالية."],
  ["motores.orchestratorHint", "Plans, decides and delegates the work.", "Planifica, decide y delega el trabajo.", "يخطّط ويقرّر ويفوّض العمل."],
  ["research.detail", "Web search, docs and code for both agents", "Búsqueda web, documentación y código para ambos agentes", "بحث ويب ووثائق وشيفرة للوكيلين"],
  ["settings.help.rea", "The reversing engine the specialist calls for deep analysis.", "El motor de reversing que el especialista usa para el análisis profundo.", "محرك الهندسة العكسية الذي يستدعيه المتخصص للتحليل العميق."],
  ["settings.help.smallModel", "Runs the optional background jobs: task titles, context compaction, goal audits and the chat recap. It is not used while background inference is off. A free router here keeps those calls cheap.", "Ejecuta el trabajo de fondo opcional: títulos de tareas, compactación de contexto, auditoría de objetivos y resumen del chat. No se usa con la inferencia de fondo desactivada. Un router gratuito aquí abarata esas llamadas.", "ينفّذ العمل الخلفي الاختياري: عناوين المهام، ضغط السياق، تدقيق الأهداف وملخص الدردشة. لا يُستخدم عندما يكون الاستدلال الخلفي متوقفًا. وجود موجه مجاني هنا يخفض تكلفة هذه الاستدعاءات."],
  ["chain.order", "Try order", "Orden de intento", "ترتيب المحاولة"],
];
export const WORKSPACE_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = { en: {}, es: {}, ar: {} };
for (const [key, en, es, ar] of rows) {
  WORKSPACE_STRINGS.en[key] = en; WORKSPACE_STRINGS.es[key] = es; WORKSPACE_STRINGS.ar[key] = ar;
}

// Legacy goal and state strings, copied from src/shared/locales (read-only).
Object.assign(WORKSPACE_STRINGS.en, {"goal.understand": "Understand and map", "goal.reimplement": "Reimplement from evidence", "goal.recomp": "Recompile to another system", "goal.port": "Port to another architecture", "goal.integrate": "Integrate with my code", "goal.debug": "Debug it", "goal.malware": "Analyze malware", "goal.unlock": "Debloating and anti-tamper", "goal.created": "Goal: {objective}", "goal.updated": "Goal updated: {objective}", "goal.permissionWait": "Waiting for a permission decision.", "goal.paused": "Goal paused.", "goal.resumed": "Goal resumed.", "goal.cleared": "Goal cleared.", "goal.auditSkipped": "Goal audit skipped: background inference is off.", "goal.complete": "Goal complete.", "goal.budget": "The goal reached its token budget.", "goal.budgetReason": "Token budget reached.", "goal.turnCapReason": "The goal reached its {turns}-turn cap.", "goal.noProgress": "The goal made no progress; it needs your attention.", "goal.noProgressReason": "No progress in the last turn.", "goal.continue": "Goal active: continuing automatically.", "state.pending": "pending", "state.running": "running", "state.waiting": "waiting", "state.awaiting": "awaiting-user", "state.stopped": "stopped", "state.done": "done", "state.failed": "failed", "state.cancelled": "cancelled", "state.interrupted": "interrupted", "state.refused": "refused", "goal.any": "Any goal", "goal.noJson": "The goal auditor returned no JSON object.", "goal.invalid": "The goal auditor returned an invalid answer.", "goal.compare": "Compare versions", "goal.extract": "Extract and convert", "goal.create": "Create from scratch", "goal.security": "Review security"});
Object.assign(WORKSPACE_STRINGS.es, {"goal.understand": "Entender y mapear", "goal.reimplement": "Reimplementar desde la evidencia", "goal.recomp": "Recompilar para otro sistema", "goal.port": "Portar a otra arquitectura", "goal.integrate": "Integrar con mi código", "goal.debug": "Depurarlo", "goal.malware": "Analizar malware", "goal.unlock": "Debloating y anti-tamper", "goal.created": "Objetivo: {objective}", "goal.updated": "Objetivo actualizado: {objective}", "goal.permissionWait": "Esperando una decisión de permiso.", "goal.paused": "Objetivo pausado.", "goal.resumed": "Objetivo reanudado.", "goal.cleared": "Objetivo borrado.", "goal.auditSkipped": "Auditoría de objetivo omitida: la inferencia de fondo está desactivada.", "goal.complete": "Objetivo completado.", "goal.budget": "El objetivo alcanzó su presupuesto de tokens.", "goal.budgetReason": "Presupuesto de tokens agotado.", "goal.turnCapReason": "El objetivo alcanzó su tope de {turns} turnos.", "goal.noProgress": "El objetivo no avanzó; necesita tu atención.", "goal.noProgressReason": "Sin avance en el último turno.", "goal.continue": "Objetivo activo: continuando automáticamente.", "state.pending": "pendiente", "state.running": "en marcha", "state.waiting": "esperando", "state.awaiting": "esperando al usuario", "state.stopped": "detenida", "state.done": "terminada", "state.failed": "fallida", "state.cancelled": "cancelada", "state.interrupted": "interrumpida", "state.refused": "rechazada", "goal.any": "Cualquier objetivo", "goal.noJson": "El auditor de objetivos no devolvió un objeto JSON.", "goal.invalid": "El auditor de objetivos devolvió una respuesta no válida.", "goal.compare": "Comparar versiones", "goal.extract": "Extraer y convertir", "goal.create": "Crear desde cero", "goal.security": "Revisar seguridad"});
Object.assign(WORKSPACE_STRINGS.ar, {"goal.understand": "الفهم ورسم الخريطة", "goal.reimplement": "إعادة التنفيذ من الأدلة", "goal.recomp": "إعادة التجميع لنظام آخر", "goal.port": "النقل إلى بنية أخرى", "goal.integrate": "التكامل مع شفرتي", "goal.debug": "تصحيح الأخطاء", "goal.malware": "تحليل البرمجيات الخبيثة", "goal.unlock": "إزالة الحشو ومكافحة العبث", "goal.created": "الهدف: {objective}", "goal.updated": "تم تحديث الهدف: {objective}", "goal.permissionWait": "Waiting for a permission decision.", "goal.paused": "تم إيقاف الهدف مؤقتًا.", "goal.resumed": "تمت استئناف الهدف.", "goal.cleared": "تم مسح الهدف.", "goal.auditSkipped": "تم تخطي تدقيق الهدف: الاستدلال الخلفي متوقف.", "goal.complete": "اكتمل الهدف.", "goal.budget": "بلغ الهدف ميزانية رموزه.", "goal.budgetReason": "تم بلوغ ميزانية الرموز.", "goal.turnCapReason": "بلغ الهدف حدّه البالغ {turns} جولة.", "goal.noProgress": "لم يحرز الهدف تقدمًا؛ يحتاج إلى انتباهك.", "goal.noProgressReason": "لا تقدم في الجولة الأخيرة.", "goal.continue": "الهدف نشط: يجري المتابعة تلقائيًا.", "state.pending": "معلّق", "state.running": "قيد التشغيل", "state.waiting": "بالانتظار", "state.awaiting": "بانتظار المستخدم", "state.stopped": "متوقف", "state.done": "منتهٍ", "state.failed": "فشل", "state.cancelled": "ملغى", "state.interrupted": "مقاطَع", "state.refused": "مرفوض", "goal.any": "أي هدف", "goal.noJson": "لم يُرجع مدقّق الأهداف كائن JSON.", "goal.invalid": "أرجع مدقّق الأهداف استجابة غير صالحة.", "goal.compare": "مقارنة الإصدارات", "goal.extract": "استخراج وتحويل", "goal.create": "إنشاء من الصفر", "goal.security": "مراجعة الأمان"});
Object.assign(WORKSPACE_STRINGS.en, {"settings.goals":"Goals","settings.session":"Session"});
Object.assign(WORKSPACE_STRINGS.es, {"settings.goals":"Objetivos","settings.session":"Sesión"});
Object.assign(WORKSPACE_STRINGS.ar, {"settings.goals":"الأهداف","settings.session":"الجلسة"});

for (const language of ["en","es","ar"] as const) WORKSPACE_STRINGS[language]["state.awaiting-user"] = WORKSPACE_STRINGS[language]["state.awaiting"];
