// The strings of Settings Builder, Integrations, Assets and Plugins (en, es, ar). Merged into
// `STRINGS` by `i18n.ts`. Product and engine names (Craft, ComfyUI, REA, fal…) stay as they are.
import type { Lang } from "./types";

const rows: [string, string, string, string][] = [
  ["np.urlInvalid", "Enter an http or https URL.", "Escribe una URL http o https.", "أدخل رابط http أو https."],
  ["inEnabled", "{name} enabled", "{name} activado", "تفعيل {name}"],
  // Builder
  ["bdDefaults", "New build defaults", "Defaults de nueva construcción", "افتراضيات البناء الجديد"],
  ["bdMode", "Mode", "Modo", "الوضع"],
  ["bdDeep", "Deep", "Deep", "Deep"],
  ["bdClean", "Clean-room", "Sala limpia", "غرفة نظيفة"],
  ["bdBackend", "Platform", "Plataforma", "المنصة"],
  ["bdBackendHelp", "The agent a new build starts on. Auto lets the builder choose.", "El agente con el que empieza una compilación nueva. Auto deja elegir al constructor.", "الوكيل الذي يبدأ به البناء الجديد. تلقائي يترك الاختيار للبنّاء."],
  ["bdAuto", "Auto", "Auto", "تلقائي"],
  ["bdRounds", "Refinement rounds", "Rondas de refinado", "جولات التحسين"],
  ["bdRoundsHelp", "A whole number from {min} to {max}.", "Un entero de {min} a {max}.", "عدد صحيح من {min} إلى {max}."],
  ["bdAssets", "Generate assets", "Generar assets", "إنشاء الأصول"],
  ["bdAssetsHelp", "Stored default for new builds.", "Valor guardado para las compilaciones nuevas.", "قيمة محفوظة للبناء الجديد."],
  ["bdRuntime", "Craft runtime", "Runtime de Craft", "وقت تشغيل Craft"],
  ["bdEngine", "Craft engine", "Motor Craft", "محرك Craft"],
  ["bdEngineHelp", "Binary, version and platform check", "Binario, versión y comprobación de plataforma", "الملف التنفيذي والإصدار وفحص المنصة"],
  ["bdAgents", "Builder agents", "Agentes del constructor", "وكلاء المنشئ"],
  ["bdAgentsHelp", "CLI and API availability", "Disponibilidad de CLI y API", "توفر CLI وAPI"],
  ["bdArt", "Art sources", "Fuentes de arte", "مصادر الفن"],
  // Integrations
  ["settings.nativeIntegrations", "Native integrations", "Integraciones nativas", "التكاملات الأصلية"],
  ["research.title", "Research", "Investigación", "البحث"],
  ["ida.field.userDir.label", "IDA user folder", "Carpeta de usuario de IDA", "مجلد مستخدم IDA"],
  ["research.field.searxngUrl.label", "SearXNG URL", "URL de SearXNG", "عنوان SearXNG"],
  ["research.field.context7Key.label", "Context7 API key", "Clave de API de Context7", "مفتاح Context7"],
  ["inOthers", "Other stored integrations", "Otras integraciones guardadas", "تكاملات محفوظة أخرى"],
  ["settings.integrationsDecisions", "Decisions", "Decisiones", "القرارات"],
  ["integrations.jev.enable", "Use Jev for rotation, boosting and project starters", "Usar Jev para rotación, boost y arranque de proyectos", "استخدام Jev للتدوير والتعزيز وبدايات المشاريع"],
  // The Jev Test: the button, the flight and the three answers of the legacy `JevStatus`.
  ["integrations.jev.testing", "Testing TypeSafe…", "Probando TypeSafe…", "جارٍ اختبار TypeSafe…"],
  ["integrations.jev.ready", "Ready: {model} · {ms} ms", "Listo: {model} · {ms} ms", "جاهز: {model} · {ms} ms"],
  ["integrations.jev.readyProvider", "Ready: {provider} · {model} · {ms} ms", "Listo: {provider} · {model} · {ms} ms", "جاهز: {provider} · {model} · {ms} مللي ثانية"],
  ["integrations.jev.noAnswer", "TypeSafe did not answer.", "TypeSafe no respondió.", "لم يجب TypeSafe."],
  ["inJevModelBad", "Use auto or a model id (up to 200 characters).", "Usa auto o un id de modelo (hasta 200 caracteres).", "استخدم auto أو معرّف نموذج (حتى 200 حرف)."],
  ["settings.integrationsEngines", "Engines", "Motores", "المحركات"],
  ["integrations.local.enable", "Enable local boost", "Activar boost local", "تفعيل التعزيز المحلي"],
  ["inBoostHelp", "Stored preference. The local engine is configured with the providers.", "Preferencia guardada. El motor local se configura con los proveedores.", "تفضيل محفوظ. يُضبط المحرك المحلي مع المزودين."],
  ["settings.integrationsRea", "REA engine", "Motor REA", "محرك REA"],
  // Assets
  ["assets.engineUrl", "Endpoint", "Endpoint", "العنوان"],
  ["asModel", "Model", "Modelo", "النموذج"],
  ["asVoice", "Voice", "Voz", "الصوت"],
  ["assets.workflows", "ComfyUI workflows", "Flujos de ComfyUI", "سير عمل ComfyUI"],
  ["assets.workflowsInfo", "The workflow ADA runs. Export it from ComfyUI and paste its JSON; placeholders like {{prompt}} take what the form sends.", "El flujo que ejecuta ADA. Expórtalo desde ComfyUI y pega su JSON; los marcadores como {{prompt}} toman lo que envía el formulario.", "سير العمل الذي يشغّله ADA. صدّره من ComfyUI والصق JSON؛ العناصر مثل {{prompt}} تأخذ ما يرسله النموذج."],
  ["chatGen.noWorkflow", "No workflow saved", "No hay flujo guardado", "لا يوجد سير عمل محفوظ"],
  ["assets.workflowName", "Workflow name", "Nombre del flujo", "اسم سير العمل"],
  ["assets.workflowPlaceholder", "Paste the workflow JSON ComfyUI exports (Save → API format).", "Pega el JSON que exporta ComfyUI (Guardar → formato API).", "الصق JSON الذي يصدّره ComfyUI (حفظ → صيغة API)."],
  ["assets.workflowAdd", "Add workflow", "Añadir flujo", "إضافة سير عمل"],
  ["assets.workflowInvalid", "That is not a workflow object.", "Eso no es un objeto de flujo.", "هذا ليس كائن سير عمل."],
  ["asKind_image", "Image", "Imagen", "صورة"],
  ["asKind_video", "Video", "Vídeo", "فيديو"],
  ["asKind_model", "3D model", "modelo 3D", "نموذج ثلاثي الأبعاد"],
  ["assets.title", "Assets and engines", "Assets y motores", "الأصول والمحركات"],
  // Paid media providers (media-cloud): table, price and key state.
  ["assets.group.images", "Images and 3D", "Imágenes y 3D", "الصور و3D"],
  ["assets.group.audio", "Voice and sound", "Voz y sonido", "الصوت والأصوات"],
  ["assets.kind.image", "image", "imagen", "صورة"],
  ["assets.kind.video", "video", "vídeo", "فيديو"],
  ["assets.kind.speech", "voice", "voz", "صوت"],
  ["assets.kind.music", "music", "música", "موسيقى"],
  ["assets.kind.sfx", "sound effects", "efectos de sonido", "مؤثرات صوتية"],
  ["assets.provider.elevenlabs.desc", "Speech, music and sound effects from your ElevenLabs account.", "Voz, música y efectos de sonido de tu cuenta de ElevenLabs.", "كلام وموسيقى ومؤثرات صوتية من حسابك في ElevenLabs."],
  ["assets.provider.higgsfield.desc", "Pictures and video from your Higgsfield account, submitted and polled.", "Imágenes y vídeo de tu cuenta de Higgsfield, enviados y consultados.", "صور وفيديو من حسابك في Higgsfield، تُرسل ثم تُستعلم."],
  ["assets.price", "Price", "Precio", "السعر"],
  ["assets.encryption", "The OS keychain is not available, so no key can be stored.", "El llavero del sistema no está disponible, así que no se puede guardar ninguna clave.", "سلسلة مفاتيح النظام غير متاحة، لذا لا يمكن حفظ أي مفتاح."],
  ["main.error.mediaNoKey", "Add your {provider} key in Settings → Assets.", "Añade tu clave de {provider} en Ajustes → Assets.", "أضف مفتاح {provider} في الإعدادات ← الأصول."],
  // Whisper transcription and paid provider actions in Generate.
  ["assets.engineKind.audio", "transcription", "transcripción", "نسخ نصي"],
  ["builder.mediaEmptyKind", "No file of this kind yet.", "Aún no hay archivos de este tipo.", "لا ملفات من هذا النوع بعد."],
  ["tui.layer.transcript", "Transcript", "Transcripción", "النص"],
  ["builder.mediaSpeech", "Speech", "Voz", "صوت"],
  ["panel.noTask", "No task open", "Sin tarea abierta", "لا مهمة مفتوحة"],
  ["main.error.mediaNoPrice", "{provider} has no price for {kind}.", "{provider} no tiene precio para {kind}.", "لا سعر لدى {provider} لـ {kind}."],
  ["main.error.mediaNoJob", "ComfyUI did not queue the workflow.", "ComfyUI no encoló el flujo.", "لم يضع ComfyUI سير العمل في القائمة."],
  ["main.error.mediaTooLarge", "The result is larger than the library accepts.", "El resultado supera lo que acepta la biblioteca.", "النتيجة أكبر مما تقبله المكتبة."],
  ["main.error.mediaNoFile", "The provider answered without a file.", "El proveedor respondió sin archivo.", "استجاب المزوّد دون ملف."],
];

export const PARITY_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = { en: {}, es: {}, ar: {} };
for (const [key, en, es, ar] of rows) {
  PARITY_STRINGS.en[key] = en;
  PARITY_STRINGS.es[key] = es;
  PARITY_STRINGS.ar[key] = ar;
}
