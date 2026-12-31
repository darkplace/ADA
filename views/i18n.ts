import { CHAT_STRINGS } from "./i18n-chat";
import { QUESTION_STRINGS } from "./i18n-question";
import { JEV_STRINGS } from "./i18n-jev";
import { STUDIO_STRINGS } from "./i18n-studio";
import { TASKVIEW_STRINGS } from "./i18n-taskview";
import { PANEL_STRINGS } from "./i18n-panels";
import { DOCK_PANEL_STRINGS } from "./i18n-dock-panels";
import { NEEDS_STRINGS } from "./i18n-needs";
import { BROWSER_STRINGS } from "./i18n-browser";
import { PANELS_1TO1_STRINGS } from "./i18n-panels-1to1";
import { PANELS_1TO1_B_STRINGS } from "./i18n-panels-1to1-b";
import { PANELS_1TO1_C_STRINGS } from "./i18n-panels-1to1-c";
import { EXPLORE_STRINGS } from "./i18n-explore";
import { SHELL_STRINGS } from "./i18n-shell";
import { WORKSPACE_STRINGS } from "./i18n-workspace";
import { PARITY_STRINGS } from "./i18n-parity";
import { PROJECTS_STRINGS } from "./i18n-projects";
import { BUILDER_STRINGS } from "./i18n-builder";
import { BUILDER_WORKSPACE_STRINGS } from "./i18n-builder-workspace";
import { BUILDER_APPROVALS_STRINGS } from "./i18n-builder-approvals";
import { DEBUG_STRINGS } from "./i18n-debug";
import { SETTINGS_STRINGS } from "./i18n-settings";
import { SETTINGS_MODELS_STRINGS } from "./i18n-settings-models";
import { SETTINGS_MODELS_INTL_STRINGS } from "./i18n-settings-models-intl";
import { AUDIT_STRINGS } from "./i18n-settings-audit";
import { DOCK_DATA_STRINGS } from "./i18n-dock-data";
import { SETUP_STRINGS } from "./i18n-setup";
import { SETUP_INTL_STRINGS } from "./i18n-setup-intl";
import { NEWPROJECT_STRINGS } from "./i18n-newproject";
import { PROJECTVIEW_STRINGS } from "./i18n-projectview";
import { DESKTOP_BRIDGE_STRINGS } from "./i18n-desktop-bridge";
import { PLAY_STRINGS } from "./i18n-play";
import { SYSTEM_PROBE_STRINGS } from "./i18n-system-probes";
import { TEMPLATE_STRINGS } from "./i18n-templates";
import { TEMPLATE_INTL_STRINGS } from "./i18n-templates-intl";
import { LANGUAGE_STRINGS } from "./i18n-languages";
import { TRANSLATION_VARIANTS } from "./i18n-variants";
import { localizeShortcuts } from "./ui/keys";
import type { Lang } from "./types";
import { USAGE_GENERATE_STRINGS } from "./i18n-usage-generate";
import { USAGE_TABS_STRINGS } from "./i18n-usage-tabs";
import { TRAY_MENU_STRINGS } from "./i18n-tray-menu";
import { TRAY_STRINGS } from "./i18n-tray";
import { PATCH_STRINGS } from "./i18n-patch";
import { MEDIA_STRINGS } from "./i18n-media";
import { DELEGATION_STRINGS } from "./i18n-delegations";
import { PLUGIN_STRINGS } from "./i18n-plugins";
import { RENDER_STRINGS } from "./i18n-render";
import { PIPELINE_STRINGS } from "./i18n-pipeline";
import { UPDATE_STRINGS } from "./i18n-updates";
import { KIT_STRINGS } from "./i18n-kit";
import { WAVE1_STRINGS } from "./i18n-wave1";
import { WAVE2_STRINGS } from "./i18n-wave2";
import { WAVE3_STRINGS } from "./i18n-wave3";
import { WAVE4_STRINGS } from "./i18n-wave4";
import { WAVE5_STRINGS } from "./i18n-wave5";
import { UX_STRINGS } from "./i18n-ux";
import { PROVIDERS_REPAIR_STRINGS } from "./i18n-providers-repair";
import { DETECTION_STRINGS } from "./i18n-detection";
import { SCULTA_STRINGS } from "./i18n-sculta";
import { TOOLING_STRINGS } from "./i18n-tooling";
import { PROJECT_IDENTITY_STRINGS } from "./i18n-project-identity";
import { PROJECT_SPEC_STRINGS } from "./i18n-project-spec";
import { ERRANDS_STRINGS } from "./i18n-errands";
import { PLAN_PROGRESS_STRINGS } from "./i18n-plan-progress";
import { PERMISSION_STRINGS } from "./i18n-permission";
import { OPENCODE_STRINGS } from "./i18n-opencode";
import { CREDENTIALS_STRINGS } from "./i18n-credentials";
import { MODEL_METADATA_STRINGS } from "./i18n-model-metadata";
import { TURN_USAGE_STRINGS } from "./i18n-turn-usage";

export const LANGS: { id: Lang; label: string }[] = [
  { id: "en", label: "English" },
  { id: "es", label: "Español" },
  { id: "ca", label: "Català" },
  { id: "fr", label: "Français" },
  { id: "pt", label: "Português" },
  { id: "de", label: "Deutsch" },
  { id: "it", label: "Italiano" },
  { id: "zh", label: "中文" },
  { id: "ja", label: "日本語" },
  { id: "ko", label: "한국어" },
  { id: "ar", label: "العربية" },
  { id: "uk", label: "Українська" },
  { id: "ru", label: "Русский" },
  { id: "hi", label: "हिन्दी" },
];

type Strings = Record<string, string>;

export const STRINGS: Record<Lang, Strings> = {
  ca: {}, fr: {}, pt: {}, de: {}, it: {}, zh: {}, ja: {}, ko: {}, uk: {}, ru: {}, hi: {},
  en: {
    "nav.explore": "Explore",
    "settings.projects": "Projects",
    "settings.shortcuts.group.tasks": "Tasks",
    "nav.settings": "Settings",
    language: "Language",
    exploreKicker: "EXAMPLES / MANIFEST",
    projectsKicker: "PROJECTS / LOCAL DATABASE",
    tasksKicker: "TASKS / LOCAL DATABASE",
    settingsKicker: "APPLICATION / DATA",
    search: "Search title, section, kind, status or model",
    allSections: "All sections",
    allKinds: "All kinds",
    section: "Section",
    kind: "Kind",
    reset: "Reset",
    visible: "assets visible",
    skipped: "malformed skipped",
    "np.name": "Name",
    "builder.status": "Status",
    "settings.model": "Model",
    "main.target.file": "File",
    prompt: "Prompt",
    group: "Group",
    workflow: "Workflow",
    noAssets: "No manifest assets loaded. See Settings for the data notices.",
    noMatch: "No assets match these filters. Reset to show all assets.",
    selectAsset: "Select a row to inspect its recorded metadata.",
    "nav.noProjects": "No project yet. What you create shows up here.",
    "builder.noProject": "No project open",
    "settings.goal": "Goal",
    "settings.provider": "Provider",
    "settings.updated": "Updated",
    "usage.tasks": "tasks",
    "common.none": "None",
    openTasks: "Open tasks",
    "task.tokens": "Tokens",
    "task.cost": "Cost",
    noTasks: "No tasks for this project.",
    selectTask: "Select a task to inspect its request, result and error.",
    "chat.input": "Input",
    "asset.result": "Result",
    "settings.malwareLab.vmState.error": "Error",
    "tui.layer.help": "Help",
    dataDir: "Data directory",
    database: "Database",
    schema: "Schema version",
    manifest: "Manifest",
    assetsLoaded: "assets",
    import: "Legacy import — this startup",
    notices: "Data notices",
    unavailable: "Unavailable",
    "settings.version": "Version",
    runtime: "Runtime",
    snapshot: "Data snapshot",
    refresh: "Reload data",
    refreshHint: "Re-reads ada.db and the manifest; the database is never re-imported.",
    "nav.newProject": "New project",
    newTask: "New task",
    "asset.category.edit": "Edit",
    "common.save": "Save",
    "settings.saving": "Saving…",
    "common.cancel": "Cancel",
    "common.close": "Close",
    "task.tabs": "Open tasks",
    projectNewTitle: "New project",
    "project.newTask": "New task",
    "task.rename": "Rename task",
    "task.copyName": "Copy name",
    "task.markDone": "Mark done",
    "task.track": "Track in work",
    targetPath: "Target path or URL",
    targetKind: "Target kind",
    "project.localModel": "Local boosting model for this project",
    "project.requestPlaceholder": "Say what you want: what to find, explain or build.",
    "tui.pick.specialistRuntime": "Specialist runtime",
    "tui.pick.specialistModel": "Specialist model",
    "np.specEffort": "Specialist effort",
    "np.rotate": "Rotate on quota",
    "project.privateUse": "Private copy",
    "task.permissionMode": "Permission mode",
    "task.inWork": "In work",
    "task.pinned": "Pinned",
    "settings.archived": "Archived",
    "panel.work": "Work folder",
    folderOwned: "created and owned by ADA",
    folderNotOwned: "not owned by ADA",
    "settings.chain": "Chain",
    "np.analysis.report": "Open report",
    "common.ready": "Ready",
    ingestNote: "Only the path or URL is recorded. Target files are not copied or read; file ingestion is a later milestone.",
    folderNote: "Saving creates the project folder under your home (ADA-Projects/<project>); choose a folder to override it.",
    taskNote: "A new task starts as pending. Open it and send a message to run a chat turn.",
    noticeProjectCreated: "Project created",
    noticeProjectSaved: "Project saved",
    noticeTaskCreated: "Task created",
    noticeTaskSaved: "Task saved",
    flags: "Flags",
    flagPinned: "pinned",
    flagInWork: "in work",
    flagArchived: "archived",
    "work.error": "Could not complete the operation.",
    created: "Created",
    fieldError: "Fix this field",
    formKeys: "{alt+s} save · Esc cancel",
    taskKeys: "{alt+p} pin · {alt+w} in work · {alt+a} archive",
    "credentials.keychainUnavailable": "The OS keychain is not available, so the key was not stored. ADA never keeps it in plain text.",
    "usage.available": "available",
    "usage.quotaUnavailable": "unavailable",
    keyringMemoryWarning: "Evidence-only: keys are held in this process's memory and vanish on exit. This is not production storage; the production backend is the Secret Service.",
    "providers.keySaved": "Key saved",
    "plugins.config.notSet": "Not set",
    "free.status.unknown": "Unknown",
    keyRequired: "key required",
    keyOptional: "key optional",
    modelsCount: "models",
    savedDefault: "Saved default",
    noBaseUrl: "No base URL",
    "models.models": "Models",
    modelFreeHint: "This provider has no fixed model list: type the model name your endpoint serves ({alt+m} focuses this field).",
    defaultHeading: "Default provider and model",
    alreadyDefault: "This is the saved default.",
    defaultKeys: "{alt+up}/{alt+down} provider · {alt+left}/{alt+right} model · {alt+s} save",
    keyHeading: "API key",
    keyringUnavailableNoClear: "The keyring is unavailable, so ADA cannot clear keys.",
    "providers.apiKey": "API key",
    keyNeverShown: "The key goes straight to the keyring. It is never shown again and is not kept in the app's data.",
    keyBlank: "Enter a key first.",
    "providers.clearKey": "Clear key",
    keyKeys: "{alt+k} key field · Enter set · {alt+x} clear",
    noProviderSelected: "Select a provider.",
    apiKind: "API",
    keyStatus: "Key status",
    keyRequiredLabel: "Key required",
    defaultModel: "Catalog default model",
    contextTokens: "Context tokens",
    billed: "Billed",
    efforts: "Efforts",
    sessionHeader: "Session header",
    "common.yes": "Yes",
    "common.no": "No",
    baseUrl: "Base URL (read-only)",
    dataHeading: "DATA",
    catalogHeading: "PROVIDER CATALOG",
    noProviders: "The snapshot carries no providers.",
    noticeDefaultSaved: "Default saved",
    noticeKeySet: "Key set",
    noticeKeyCleared: "Key cleared",
  },
  es: {
    "nav.explore": "Explorar",
    "settings.projects": "Proyectos",
    "settings.shortcuts.group.tasks": "Tareas",
    "nav.settings": "Ajustes",
    language: "Idioma",
    exploreKicker: "EJEMPLOS / MANIFIESTO",
    projectsKicker: "PROYECTOS / BASE LOCAL",
    tasksKicker: "TAREAS / BASE LOCAL",
    settingsKicker: "APLICACIÓN / DATOS",
    search: "Buscar título, sección, tipo, estado o modelo",
    allSections: "Todas las secciones",
    allKinds: "Todos los tipos",
    section: "Sección",
    kind: "Tipo",
    reset: "Restablecer",
    visible: "activos visibles",
    skipped: "malformados omitidos",
    "np.name": "Nombre",
    "builder.status": "Estado",
    "settings.model": "Modelo",
    "main.target.file": "Archivo",
    prompt: "Prompt",
    group: "Grupo",
    workflow: "Flujo",
    noAssets: "No se cargaron activos del manifiesto. Revisa los avisos en Ajustes.",
    noMatch: "Ningún activo coincide con estos filtros. Restablece para ver todos.",
    selectAsset: "Selecciona una fila para ver sus metadatos registrados.",
    "nav.noProjects": "Aún no hay proyectos. Lo que crees aparecerá aquí.",
    "builder.noProject": "Ningún proyecto abierto",
    "settings.goal": "Objetivo",
    "settings.provider": "Proveedor",
    "settings.updated": "Actualizado",
    "usage.tasks": "tareas",
    "common.none": "Ninguno",
    openTasks: "Tareas abiertas",
    "task.tokens": "Tokens",
    "task.cost": "Coste",
    noTasks: "Este proyecto no tiene tareas.",
    selectTask: "Selecciona una tarea para ver su petición, resultado y error.",
    "chat.input": "Entrada",
    "asset.result": "Resultado",
    "settings.malwareLab.vmState.error": "Error",
    "tui.layer.help": "Ayuda",
    dataDir: "Directorio de datos",
    database: "Base de datos",
    schema: "Versión del esquema",
    manifest: "Manifiesto",
    assetsLoaded: "activos",
    import: "Importación heredada — este arranque",
    notices: "Avisos de datos",
    unavailable: "No disponible",
    "settings.version": "Versión",
    runtime: "Ejecución",
    snapshot: "Instantánea de datos",
    refresh: "Recargar datos",
    refreshHint: "Vuelve a leer ada.db y el manifiesto; la base nunca se reimporta.",
    "nav.newProject": "Nuevo proyecto",
    newTask: "Nueva tarea",
    "asset.category.edit": "Editar",
    "common.save": "Guardar",
    "settings.saving": "Guardando…",
    "common.cancel": "Cancelar",
    "common.close": "Cerrar",
    "task.tabs": "Tareas abiertas",
    projectNewTitle: "Proyecto nuevo",
    "project.newTask": "Nueva tarea",
    "task.rename": "Renombrar tarea",
    "task.copyName": "Copiar nombre",
    "task.markDone": "Marcar como hecho",
    "task.track": "Poner en curso",
    targetPath: "Ruta o URL del destino",
    targetKind: "Tipo de destino",
    "project.localModel": "Modelo local de boosting para este proyecto",
    "project.requestPlaceholder": "Di qué quieres: qué encontrar, explicar o construir.",
    "tui.pick.specialistRuntime": "Runtime del especialista",
    "tui.pick.specialistModel": "Modelo del especialista",
    "np.specEffort": "Esfuerzo del especialista",
    "np.rotate": "Rotar por cuota",
    "project.privateUse": "Copia privada",
    "task.permissionMode": "Modo de permiso",
    "task.inWork": "En curso",
    "task.pinned": "Fijada",
    "settings.archived": "Archivadas",
    "panel.work": "Carpeta de trabajo",
    folderOwned: "creada y gestionada por ADA",
    folderNotOwned: "no gestionada por ADA",
    "settings.chain": "Cadena",
    "np.analysis.report": "Abrir informe",
    "common.ready": "Listo",
    ingestNote: "Solo se guarda la ruta o la URL. Los archivos del destino no se copian ni se leen; la ingesta de archivos llega en un hito posterior.",
    folderNote: "Al guardar se crea la carpeta del proyecto en tu carpeta personal (ADA-Projects/<proyecto>); elige una carpeta para cambiarla.",
    taskNote: "Una tarea nueva empieza como pendiente. Ábrela y envía un mensaje para ejecutar un turno de chat.",
    noticeProjectCreated: "Proyecto creado",
    noticeProjectSaved: "Proyecto guardado",
    noticeTaskCreated: "Tarea creada",
    noticeTaskSaved: "Tarea guardada",
    flags: "Marcas",
    flagPinned: "fijada",
    flagInWork: "en curso",
    flagArchived: "archivada",
    "work.error": "No se pudo completar la operación.",
    created: "Creado",
    fieldError: "Corrige este campo",
    formKeys: "{alt+s} guardar · Esc cancelar",
    taskKeys: "{alt+p} fijar · {alt+w} en curso · {alt+a} archivar",
    "credentials.keychainUnavailable": "El llavero del sistema no está disponible, así que la clave no se ha guardado. ADA nunca la guarda en texto plano.",
    "usage.available": "disponibles",
    "usage.quotaUnavailable": "no disponible",
    keyringMemoryWarning: "Solo para evidencias: las claves viven en la memoria de este proceso y desaparecen al salir. No es almacenamiento de producción; el backend de producción es el Secret Service.",
    "providers.keySaved": "Clave guardada",
    "plugins.config.notSet": "Sin definir",
    "free.status.unknown": "Desconocido",
    keyRequired: "clave obligatoria",
    keyOptional: "clave opcional",
    modelsCount: "modelos",
    savedDefault: "Predeterminado guardado",
    noBaseUrl: "Sin URL base",
    "models.models": "Modelos",
    modelFreeHint: "Este proveedor no tiene lista fija de modelos: escribe el nombre del modelo que sirve tu endpoint ({alt+m} enfoca este campo).",
    defaultHeading: "Proveedor y modelo predeterminados",
    alreadyDefault: "Este es el predeterminado guardado.",
    defaultKeys: "{alt+up}/{alt+down} proveedor · {alt+left}/{alt+right} modelo · {alt+s} guardar",
    keyHeading: "Clave de API",
    keyringUnavailableNoClear: "El llavero no está disponible, así que ADA no puede borrar claves.",
    "providers.apiKey": "Clave de API",
    keyNeverShown: "La clave va directa al llavero. No se vuelve a mostrar y no se guarda en los datos de la app.",
    keyBlank: "Escribe primero una clave.",
    "providers.clearKey": "Borrar clave",
    keyKeys: "{alt+k} campo de clave · Enter guardar · {alt+x} borrar",
    noProviderSelected: "Elige un proveedor.",
    apiKind: "API",
    keyStatus: "Estado de la clave",
    keyRequiredLabel: "Clave obligatoria",
    defaultModel: "Modelo predeterminado del catálogo",
    contextTokens: "Tokens de contexto",
    billed: "De pago",
    efforts: "Esfuerzos",
    sessionHeader: "Cabecera de sesión",
    "common.yes": "Sí",
    "common.no": "No",
    baseUrl: "URL base (solo lectura)",
    dataHeading: "DATOS",
    catalogHeading: "CATÁLOGO DE PROVEEDORES",
    noProviders: "La instantánea no trae proveedores.",
    noticeDefaultSaved: "Predeterminado guardado",
    noticeKeySet: "Clave guardada",
    noticeKeyCleared: "Clave borrada",
  },
  ar: {
    "nav.explore": "استكشاف",
    "settings.projects": "المشاريع",
    "settings.shortcuts.group.tasks": "المهام",
    "nav.settings": "الإعدادات",
    language: "اللغة",
    exploreKicker: "الأمثلة / البيان",
    projectsKicker: "المشاريع / قاعدة البيانات المحلية",
    tasksKicker: "المهام / قاعدة البيانات المحلية",
    settingsKicker: "التطبيق / البيانات",
    search: "ابحث بالعنوان أو القسم أو النوع أو الحالة أو النموذج",
    allSections: "كل الأقسام",
    allKinds: "كل الأنواع",
    section: "القسم",
    kind: "النوع",
    reset: "إعادة ضبط",
    visible: "أصل ظاهر",
    skipped: "تالف تم تخطيه",
    "np.name": "الاسم",
    "builder.status": "الحالة",
    "settings.model": "النموذج",
    "main.target.file": "ملف",
    prompt: "الموجه",
    group: "المجموعة",
    workflow: "سير العمل",
    noAssets: "لم يتم تحميل أي أصول من البيان. راجع الإعدادات.",
    noMatch: "لا توجد أصول مطابقة لهذه المرشحات. أعد الضبط لعرض الكل.",
    selectAsset: "اختر صفًا لعرض بياناته المسجلة.",
    "nav.noProjects": "لا يوجد مشروع بعد. سيظهر ما تنشئه هنا.",
    "builder.noProject": "لا يوجد مشروع مفتوح",
    "settings.goal": "الهدف",
    "settings.provider": "المزوّد",
    "settings.updated": "آخر تحديث",
    "usage.tasks": "مهام",
    "common.none": "لا شيء",
    openTasks: "المهام المفتوحة",
    "task.tokens": "الرموز",
    "task.cost": "التكلفة",
    noTasks: "لا توجد مهام لهذا المشروع.",
    selectTask: "اختر مهمة لعرض طلبها ونتيجتها وخطئها.",
    "chat.input": "المدخلات",
    "asset.result": "النتيجة",
    "settings.malwareLab.vmState.error": "خطأ",
    "tui.layer.help": "مساعدة",
    dataDir: "مجلد البيانات",
    database: "قاعدة البيانات",
    schema: "إصدار المخطط",
    manifest: "البيان",
    assetsLoaded: "أصل",
    import: "الاستيراد القديم — هذا التشغيل",
    notices: "تنبيهات البيانات",
    unavailable: "غير متاح",
    "settings.version": "الإصدار",
    runtime: "بيئة التشغيل",
    snapshot: "لقطة البيانات",
    refresh: "إعادة تحميل البيانات",
    refreshHint: "يعيد قراءة ada.db والبيان؛ لا تُستورد القاعدة مرة أخرى أبدًا.",
    "nav.newProject": "مشروع جديد",
    newTask: "مهمة جديدة",
    "asset.category.edit": "تحرير",
    "common.save": "حفظ",
    "settings.saving": "جارٍ الحفظ…",
    "common.cancel": "إلغاء",
    "common.close": "إغلاق",
    "task.tabs": "المهام المفتوحة",
    projectNewTitle: "مشروع جديد",
    "project.newTask": "مهمة جديدة",
    "task.rename": "إعادة تسمية المهمة",
    "task.copyName": "نسخ الاسم",
    "task.markDone": "وضع علامة كمكتملة",
    "task.track": "وضع قيد التنفيذ",
    targetPath: "مسار الوجهة أو عنوانها",
    targetKind: "نوع الوجهة",
    "project.localModel": "نموذج التعزيز المحلي لهذا المشروع",
    "project.requestPlaceholder": "قل ما تريد: ما الذي تبحث عنه أو تشرحه أو تبنيه.",
    "tui.pick.specialistRuntime": "بيئة تشغيل الأخصائي",
    "tui.pick.specialistModel": "موديل الأخصائي",
    "np.specEffort": "جهد المتخصص",
    "np.rotate": "التدوير عند نفاد الحصة",
    "project.privateUse": "نسخة خاصة",
    "task.permissionMode": "وضع الأذونات",
    "task.inWork": "قيد التنفيذ",
    "task.pinned": "مثبتة",
    "settings.archived": "المؤرشفة",
    "panel.work": "مجلد العمل",
    folderOwned: "أنشأه ADA ويملكه",
    folderNotOwned: "لا يملكه ADA",
    "settings.chain": "السلسلة",
    "np.analysis.report": "فتح التقرير",
    "common.ready": "جاهز",
    ingestNote: "يُسجَّل المسار أو العنوان فقط. لا تُنسخ ملفات الوجهة ولا تُقرأ؛ استيراد الملفات في مرحلة لاحقة.",
    folderNote: "يُنشئ الحفظ مجلد المشروع في مجلدك الرئيسي (ADA-Projects/<المشروع>)؛ اختر مجلدًا لاستبداله.",
    taskNote: "تبدأ المهمة الجديدة قيد الانتظار. افتحها وأرسل رسالة لتشغيل جولة محادثة.",
    noticeProjectCreated: "تم إنشاء المشروع",
    noticeProjectSaved: "تم حفظ المشروع",
    noticeTaskCreated: "تم إنشاء المهمة",
    noticeTaskSaved: "تم حفظ المهمة",
    flags: "علامات",
    flagPinned: "مثبّتة",
    flagInWork: "قيد العمل",
    flagArchived: "مؤرشفة",
    "work.error": "تعذّر إكمال العملية.",
    created: "أُنشئ",
    fieldError: "صحّح هذا الحقل",
    formKeys: "{alt+s} حفظ · Esc إلغاء",
    taskKeys: "{alt+p} تثبيت · {alt+w} قيد العمل · {alt+a} أرشفة",
    "credentials.keychainUnavailable": "سلسلة مفاتيح النظام غير متاحة، لذلك لم يُحفظ المفتاح. لا يحتفظ ADA به نصًا صريحًا أبدًا.",
    "usage.available": "متاح",
    "usage.quotaUnavailable": "غير متاح",
    keyringMemoryWarning: "للأدلة فقط: تُحفظ المفاتيح في ذاكرة هذه العملية وتزول عند الإغلاق. هذا ليس تخزين الإنتاج؛ واجهة الإنتاج هي Secret Service.",
    "providers.keySaved": "تم حفظ المفتاح",
    "plugins.config.notSet": "غير محدد",
    "free.status.unknown": "غير معروف",
    keyRequired: "المفتاح مطلوب",
    keyOptional: "المفتاح اختياري",
    modelsCount: "نموذج",
    savedDefault: "الافتراضي المحفوظ",
    noBaseUrl: "لا عنوان أساسي",
    "models.models": "النماذج",
    modelFreeHint: "لا توجد قائمة نماذج ثابتة لهذا المزوّد: اكتب اسم النموذج الذي تقدّمه نقطتك ({alt+m} ينقل التركيز إلى هذا الحقل).",
    defaultHeading: "المزوّد والنموذج الافتراضيان",
    alreadyDefault: "هذا هو الافتراضي المحفوظ.",
    defaultKeys: "{alt+up}/{alt+down} المزوّد · {alt+left}/{alt+right} النموذج · {alt+s} حفظ",
    keyHeading: "مفتاح API",
    keyringUnavailableNoClear: "سلسلة المفاتيح غير متاحة، لذا لا يستطيع ADA مسح المفاتيح.",
    "providers.apiKey": "مفتاح API",
    keyNeverShown: "يذهب المفتاح مباشرة إلى سلسلة المفاتيح. لا يُعرض مجددًا ولا يُحفظ في بيانات التطبيق.",
    keyBlank: "أدخل مفتاحًا أولًا.",
    "providers.clearKey": "مسح المفتاح",
    keyKeys: "{alt+k} حقل المفتاح · Enter ضبط · {alt+x} مسح",
    noProviderSelected: "اختر مزوّدًا.",
    apiKind: "API",
    keyStatus: "حالة المفتاح",
    keyRequiredLabel: "المفتاح مطلوب",
    defaultModel: "النموذج الافتراضي في الفهرس",
    contextTokens: "رموز السياق",
    billed: "مدفوع",
    efforts: "مستويات الجهد",
    sessionHeader: "ترويسة الجلسة",
    "common.yes": "نعم",
    "common.no": "لا",
    baseUrl: "العنوان الأساسي (للقراءة فقط)",
    dataHeading: "البيانات",
    catalogHeading: "فهرس المزوّدين",
    noProviders: "لا مزوّدين في اللقطة.",
    noticeDefaultSaved: "تم حفظ الافتراضي",
    noticeKeySet: "تم ضبط المفتاح",
    noticeKeyCleared: "تم مسح المفتاح",
  },
};

// The grouped Settings shell has its own file of strings; both are one dictionary per language.
for (const id of Object.keys(STUDIO_STRINGS) as Lang[]) Object.assign(STRINGS[id], STUDIO_STRINGS[id]);
for (const id of Object.keys(SETTINGS_STRINGS) as Lang[]) Object.assign(STRINGS[id], SETTINGS_STRINGS[id]);

for (const id of Object.keys(AUDIT_STRINGS) as Lang[]) Object.assign(STRINGS[id], AUDIT_STRINGS[id]);
for (const id of Object.keys(PARITY_STRINGS) as Lang[]) Object.assign(STRINGS[id], PARITY_STRINGS[id]);
for (const id of Object.keys(BUILDER_STRINGS) as Lang[]) Object.assign(STRINGS[id], BUILDER_STRINGS[id]);
for (const id of Object.keys(BUILDER_WORKSPACE_STRINGS) as Lang[]) Object.assign(STRINGS[id], BUILDER_WORKSPACE_STRINGS[id]);
for (const id of Object.keys(BUILDER_APPROVALS_STRINGS) as Lang[]) Object.assign(STRINGS[id], BUILDER_APPROVALS_STRINGS[id]);
for (const id of Object.keys(WORKSPACE_STRINGS) as Lang[]) Object.assign(STRINGS[id], WORKSPACE_STRINGS[id]);
for (const id of Object.keys(CHAT_STRINGS) as Lang[]) Object.assign(STRINGS[id], CHAT_STRINGS[id]);
for (const id of Object.keys(TASKVIEW_STRINGS) as Lang[]) Object.assign(STRINGS[id], TASKVIEW_STRINGS[id]);
for (const id of Object.keys(PANEL_STRINGS) as Lang[]) Object.assign(STRINGS[id], PANEL_STRINGS[id]);
for (const id of Object.keys(DOCK_PANEL_STRINGS) as Lang[]) Object.assign(STRINGS[id], DOCK_PANEL_STRINGS[id]);
for (const { id } of LANGS) Object.assign(STRINGS[id], NEEDS_STRINGS[id]);
for (const id of Object.keys(BROWSER_STRINGS) as Lang[]) Object.assign(STRINGS[id], BROWSER_STRINGS[id]);
for (const id of Object.keys(PANELS_1TO1_STRINGS) as Lang[]) Object.assign(STRINGS[id], PANELS_1TO1_STRINGS[id]);
for (const id of Object.keys(PANELS_1TO1_B_STRINGS) as Lang[]) Object.assign(STRINGS[id], PANELS_1TO1_B_STRINGS[id]);
for (const id of Object.keys(PANELS_1TO1_C_STRINGS) as Lang[]) Object.assign(STRINGS[id], PANELS_1TO1_C_STRINGS[id]);
for (const id of Object.keys(SHELL_STRINGS) as Lang[]) Object.assign(STRINGS[id], SHELL_STRINGS[id]);
for (const id of Object.keys(EXPLORE_STRINGS) as Lang[]) Object.assign(STRINGS[id], EXPLORE_STRINGS[id]);
for (const id of Object.keys(PROJECTS_STRINGS) as Lang[]) Object.assign(STRINGS[id], PROJECTS_STRINGS[id]);
for (const id of Object.keys(SETTINGS_MODELS_STRINGS) as Lang[]) Object.assign(STRINGS[id], SETTINGS_MODELS_STRINGS[id]);
for (const id of Object.keys(SETTINGS_MODELS_INTL_STRINGS) as (keyof typeof SETTINGS_MODELS_INTL_STRINGS)[]) Object.assign(STRINGS[id], SETTINGS_MODELS_INTL_STRINGS[id]);
for (const id of Object.keys(DOCK_DATA_STRINGS) as Lang[]) Object.assign(STRINGS[id], DOCK_DATA_STRINGS[id]);
for (const id of Object.keys(SETUP_STRINGS) as Lang[]) Object.assign(STRINGS[id], SETUP_STRINGS[id]);
for (const id of Object.keys(SETUP_INTL_STRINGS) as (keyof typeof SETUP_INTL_STRINGS)[]) Object.assign(STRINGS[id], SETUP_INTL_STRINGS[id]);
for (const id of Object.keys(NEWPROJECT_STRINGS) as Lang[]) Object.assign(STRINGS[id], NEWPROJECT_STRINGS[id]);
for (const id of Object.keys(PROJECTVIEW_STRINGS) as Lang[]) Object.assign(STRINGS[id], PROJECTVIEW_STRINGS[id]);
for (const id of Object.keys(TEMPLATE_STRINGS) as Lang[]) Object.assign(STRINGS[id], TEMPLATE_STRINGS[id]);
for (const id of Object.keys(DESKTOP_BRIDGE_STRINGS) as Lang[]) Object.assign(STRINGS[id], DESKTOP_BRIDGE_STRINGS[id]);
for (const id of Object.keys(PLAY_STRINGS) as Lang[]) Object.assign(STRINGS[id], PLAY_STRINGS[id]);
for (const id of Object.keys(SYSTEM_PROBE_STRINGS) as Lang[]) Object.assign(STRINGS[id], SYSTEM_PROBE_STRINGS[id]);
for (const id of Object.keys(TRAY_STRINGS) as Lang[]) Object.assign(STRINGS[id], TRAY_STRINGS[id]);
for (const id of Object.keys(TRAY_MENU_STRINGS) as Lang[]) Object.assign(STRINGS[id], TRAY_MENU_STRINGS[id]);
for (const id of Object.keys(PATCH_STRINGS) as Lang[]) Object.assign(STRINGS[id], PATCH_STRINGS[id]);
for (const id of Object.keys(MEDIA_STRINGS) as Lang[]) Object.assign(STRINGS[id], MEDIA_STRINGS[id]);
for (const id of Object.keys(DELEGATION_STRINGS) as Lang[]) Object.assign(STRINGS[id], DELEGATION_STRINGS[id]);
for (const id of Object.keys(PLUGIN_STRINGS) as Lang[]) Object.assign(STRINGS[id], PLUGIN_STRINGS[id]);
for (const id of Object.keys(UPDATE_STRINGS) as Lang[]) Object.assign(STRINGS[id], UPDATE_STRINGS[id]);
for (const id of Object.keys(PIPELINE_STRINGS) as Lang[]) Object.assign(STRINGS[id], PIPELINE_STRINGS[id]);
for (const { id } of LANGS) Object.assign(STRINGS[id], DEBUG_STRINGS[id], RENDER_STRINGS[id], KIT_STRINGS[id]);

for (const id of Object.keys(LANGUAGE_STRINGS) as (keyof typeof LANGUAGE_STRINGS)[]) Object.assign(STRINGS[id], LANGUAGE_STRINGS[id]);
for (const id of Object.keys(QUESTION_STRINGS) as (keyof typeof QUESTION_STRINGS)[]) Object.assign(STRINGS[id], QUESTION_STRINGS[id]);
for (const id of Object.keys(JEV_STRINGS) as (keyof typeof JEV_STRINGS)[]) Object.assign(STRINGS[id], JEV_STRINGS[id]);
for (const { id } of LANGS) Object.assign(STRINGS[id], WAVE1_STRINGS[id]);
for (const { id } of LANGS) Object.assign(STRINGS[id], WAVE2_STRINGS[id]);
for (const { id } of LANGS) Object.assign(STRINGS[id], WAVE3_STRINGS[id]);
for (const { id } of LANGS) Object.assign(STRINGS[id], WAVE4_STRINGS[id]);
for (const { id } of LANGS) Object.assign(STRINGS[id], TOOLING_STRINGS[id]);
for (const { id } of LANGS) Object.assign(STRINGS[id], PROJECT_IDENTITY_STRINGS[id]);
for (const { id } of LANGS) Object.assign(STRINGS[id], PROJECT_SPEC_STRINGS[id]);
for (const { id } of LANGS) Object.assign(STRINGS[id], WAVE5_STRINGS[id], UX_STRINGS[id], PROVIDERS_REPAIR_STRINGS[id], DETECTION_STRINGS[id], SCULTA_STRINGS[id] ?? {});
for (const { id } of LANGS) Object.assign(STRINGS[id], TURN_USAGE_STRINGS[id]);

const HTTP_WARNINGS = {
  en: "HTTP outside loopback is unencrypted. Use HTTPS to protect requests and responses.",
  es: "HTTP fuera de loopback no está cifrado. Usa HTTPS para proteger las solicitudes y respuestas.",
  ca: "HTTP fora de loopback no està xifrat. Usa HTTPS per protegir les peticions i respostes.",
  fr: "HTTP hors loopback n’est pas chiffré. Utilisez HTTPS pour protéger les requêtes et réponses.",
  pt: "HTTP fora de loopback não é cifrado. Use HTTPS para proteger pedidos e respostas.",
  de: "HTTP außerhalb von Loopback ist unverschlüsselt. Verwenden Sie HTTPS zum Schutz der Anfragen und Antworten.",
  it: "HTTP al di fuori del loopback non è cifrato. Usa HTTPS per proteggere richieste e risposte.",
  zh: "环回地址之外的 HTTP 未加密。请使用 HTTPS 保护请求和响应。",
  ja: "ループバック以外の HTTP は暗号化されません。HTTPS でリクエストとレスポンスを保護してください。",
  ko: "루프백 외부의 HTTP는 암호화되지 않습니다. HTTPS로 요청과 응답을 보호하세요.",
  ar: "HTTP خارج الاسترجاع المحلي غير مشفر. استخدم HTTPS لحماية الطلبات والاستجابات.",
  uk: "HTTP поза loopback не зашифровано. Використовуйте HTTPS для захисту запитів і відповідей.",
  ru: "HTTP вне loopback не зашифрован. Используйте HTTPS для защиты запросов и ответов.",
  hi: "लूपबैक के बाहर HTTP एन्क्रिप्टेड नहीं है। अनुरोध और प्रतिक्रिया की सुरक्षा के लिए HTTPS का उपयोग करें।",
};
for (const { id } of LANGS) STRINGS[id].remoteHttpWarning = HTTP_WARNINGS[id];

for (const { id } of LANGS) {
  Object.assign(STRINGS[id], USAGE_GENERATE_STRINGS[id]);
  Object.assign(STRINGS[id], USAGE_TABS_STRINGS[id]);
  Object.assign(STRINGS[id], ERRANDS_STRINGS[id]);
  Object.assign(STRINGS[id], PLAN_PROGRESS_STRINGS[id]);
  Object.assign(STRINGS[id], PERMISSION_STRINGS[id]);
}

// Refined ideas and templates for the 11 non en/es/ar languages win over the legacy dictionaries.
for (const id of Object.keys(TEMPLATE_INTL_STRINGS) as Lang[]) Object.assign(STRINGS[id], TEMPLATE_INTL_STRINGS[id] ?? {});
for (const { id } of LANGS) Object.assign(STRINGS[id], OPENCODE_STRINGS[id], CREDENTIALS_STRINGS[id], MODEL_METADATA_STRINGS[id]);

// New-project folder copy for the 11 locales whose dictionary lives in i18n-languages.ts.
const HOME_DEFAULT_STRINGS: Partial<Record<Lang, Record<string, string>>> = {
  ca: {
    "np.appData": "una carpeta nova a la teva carpeta personal (ADA-Projects/<projecte>)",
    "np.useAppData": "Usar el valor per defecte a la carpeta personal",
    folderNote: "En desar es crea la carpeta del projecte a la teva carpeta personal (ADA-Projects/<projecte>); tria una carpeta per canviar-la.",
  },
  fr: {
    "np.appData": "un nouveau dossier dans votre dossier personnel (ADA-Projects/<projet>)",
    "np.useAppData": "Utiliser le dossier personnel par défaut",
    folderNote: "L'enregistrement crée le dossier du projet dans votre dossier personnel (ADA-Projects/<projet>) ; choisissez un dossier pour le remplacer.",
  },
  pt: {
    "np.appData": "uma nova pasta na sua pasta pessoal (ADA-Projects/<projeto>)",
    "np.useAppData": "Usar o padrão da pasta pessoal",
    folderNote: "Guardar cria a pasta do projeto na sua pasta pessoal (ADA-Projects/<projeto>); escolha uma pasta para substituí-la.",
  },
  de: {
    "np.appData": "ein neuer Ordner in Ihrem Benutzerordner (ADA-Projects/<Projekt>)",
    "np.useAppData": "Standard im Benutzerordner verwenden",
    folderNote: "Beim Speichern wird der Projektordner in Ihrem Benutzerordner erstellt (ADA-Projects/<Projekt>); wählen Sie einen Ordner, um ihn zu ändern.",
  },
  it: {
    "np.appData": "una nuova cartella nella tua cartella personale (ADA-Projects/<progetto>)",
    "np.useAppData": "Usa il default nella cartella personale",
    folderNote: "Il salvataggio crea la cartella del progetto nella tua cartella personale (ADA-Projects/<progetto>); scegli una cartella per sovrascriverla.",
  },
  zh: {
    "np.appData": "主目录中的新文件夹（ADA-Projects/<项目>）",
    "np.useAppData": "使用主目录默认位置",
    folderNote: "保存时在主目录中创建项目文件夹（ADA-Projects/<项目>）；选择文件夹可覆盖此位置。",
  },
  ja: {
    "np.appData": "ホーム内の新しいフォルダ（ADA-Projects/<プロジェクト>）",
    "np.useAppData": "ホームの既定の場所を使用",
    folderNote: "保存時にホーム内にプロジェクトフォルダーを作成します（ADA-Projects/<プロジェクト>）。フォルダーを選ぶと変更できます。",
  },
  ko: {
    "np.appData": "홈 안의 새 폴더(ADA-Projects/<프로젝트>)",
    "np.useAppData": "홈 기본 위치 사용",
    folderNote: "저장하면 홈 안에 프로젝트 폴더가 생성됩니다(ADA-Projects/<프로젝트>). 폴더를 선택하면 변경됩니다.",
  },
  uk: {
    "np.appData": "нова тека в домашньому каталозі (ADA-Projects/<проєкт>)",
    "np.useAppData": "Використати типове розташування в домашньому каталозі",
    folderNote: "Під час збереження створюється папка проєкту в домашньому каталозі (ADA-Projects/<проєкт>); виберіть теку, щоб її змінити.",
  },
  ru: {
    "np.appData": "новая папка в домашнем каталоге (ADA-Projects/<проект>)",
    "np.useAppData": "Использовать папку по умолчанию в домашнем каталоге",
    folderNote: "При сохранении создаётся папка проекта в домашнем каталоге (ADA-Projects/<проект>); выберите папку, чтобы её изменить.",
  },
  hi: {
    "np.appData": "होम में नया फ़ोल्डर (ADA-Projects/<प्रोजेक्ट>)",
    "np.useAppData": "होम का डिफ़ॉल्ट स्थान इस्तेमाल करें",
    folderNote: "सहेजने पर होम में प्रोजेक्ट फ़ोल्डर बनता है (ADA-Projects/<प्रोजेक्ट>); बदलने के लिए कोई फ़ोल्डर चुनें।",
  },
};
for (const id of Object.keys(HOME_DEFAULT_STRINGS) as Lang[]) Object.assign(STRINGS[id], HOME_DEFAULT_STRINGS[id]);

export function localizedText(locale: Lang, key: string, context?: string): string {
  const variant = context === undefined ? undefined : TRANSLATION_VARIANTS[key]?.[context];
  return localizeShortcuts(variant?.[locale] ?? STRINGS[locale][key] ?? STRINGS.en[key] ?? key);
}
