import type { Lang } from "./types";

export const STUDIO_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = {
  en: {
    "asset.promptStudio": "Prompt studio", "asset.promptStudioHint": "Three structured proposals; the compiler keeps the asset contract.",
    "asset.promptStudioFamily": "Family", "assets.gpu.free": "Free", "asset.promptStudioIdea": "Your idea", "asset.promptStudioPlaceholder": "A cozy bookshop, a neon alley, a brass button…", "asset.style": "Project style", studioMake: "Create", studioWorking: "Creating…",
    studioEmpty: "Choose a family and describe an idea to create three variants.", "asset.promptStudioEnglish": "The final prompt is in English; you can edit it in the composer.",
    "asset.promptStudioLabel.safe": "Safe", "asset.promptStudioLabel.bold": "Bold", "asset.promptStudioLabel.experimental": "Experimental",
    studioSafe: "Safe", studioBold: "Bold", studioExperimental: "Experimental", studioWhySafe: "A familiar composition that keeps the family contract.", studioWhyBold: "Stronger contrast and silhouette.", studioWhyExperimental: "An unusual material or angle, keeping the same asset type.",
    "asset.promptStudioChecks": "Checks", "asset.promptStudioPass": "Contract met", "asset.promptStudioUse": "Use this prompt", studioCopied: "Prompt copied. Paste it when ready.", studioCopyFailed: "Could not copy the prompt.", studioFallback: "The local director is unavailable. Using the rules compiler.",  studioContradiction: "Possible contradiction between style or background clauses.",
    studioSubject: "The subject is empty.", studioLong: "The prompt is long; the model may drop the last clauses.", studioCenter: "UI assets need an empty center.", studioText: "UI assets need an explicit no-text clause.", studioBaseline: "Sprites need a shared baseline.", studioPalette: "Sprites need a limited palette.", studioLoop: "Video needs a loop clause.", studioCuts: "Video needs a no-cuts clause.", studioEquirect: "World panoramas need an equirectangular clause.", studioSeam: "World panoramas need seamless edges.",
  },
  es: {
    "asset.promptStudio": "Estudio de prompt", "asset.promptStudioHint": "Tres propuestas estructuradas; el compilador mantiene el contrato del asset.",
    "asset.promptStudioFamily": "Categoría", "assets.gpu.free": "Libre", "asset.promptStudioIdea": "Tu idea", "asset.promptStudioPlaceholder": "Una librería acogedora, un callejón neón, un botón de latón…", "asset.style": "Estilo del proyecto", studioMake: "Crear", studioWorking: "Creando…",
    studioEmpty: "Elige una familia y describe una idea para crear tres variantes.", "asset.promptStudioEnglish": "El prompt final va en inglés; puedes editarlo en el compositor.",
    "asset.promptStudioLabel.safe": "Seguro", "asset.promptStudioLabel.bold": "Atrevido", "asset.promptStudioLabel.experimental": "Experimental",
    studioSafe: "Seguro", studioBold: "Atrevido", studioExperimental: "Experimental", studioWhySafe: "Composición familiar que conserva el contrato de la familia.", studioWhyBold: "Más contraste y una silueta más fuerte.", studioWhyExperimental: "Material o ángulo inesperado conservando el tipo de asset.",
    "asset.promptStudioChecks": "Comprobaciones", "asset.promptStudioPass": "Contrato cumplido", "asset.promptStudioUse": "Usar este prompt", studioCopied: "Prompt copiado. Pégalo cuando esté listo.", studioCopyFailed: "No se pudo copiar el prompt.", studioFallback: "El director local no está disponible. Se usa el compilador de reglas.",  studioContradiction: "Posible contradicción entre las cláusulas de estilo o fondo.",
    studioSubject: "El sujeto está vacío.", studioLong: "El prompt es largo; el modelo puede omitir las últimas cláusulas.", studioCenter: "Los assets UI necesitan un centro vacío.", studioText: "Los assets UI necesitan una cláusula explícita sin texto.", studioBaseline: "Los sprites necesitan una línea base común.", studioPalette: "Los sprites necesitan una paleta limitada.", studioLoop: "El vídeo necesita una cláusula de bucle.", studioCuts: "El vídeo necesita una cláusula sin cortes.", studioEquirect: "Los panoramas necesitan una cláusula equirectangular.", studioSeam: "Los panoramas necesitan bordes continuos.",
  },
  ar: {
    "asset.promptStudio": "استوديو الموجه", "asset.promptStudioHint": "ثلاثة مقترحات منظمة؛ يحافظ المترجم على عقد الأصل.",
    "asset.promptStudioFamily": "الفئة", "assets.gpu.free": "المتاح", "asset.promptStudioIdea": "فكرتك", "asset.promptStudioPlaceholder": "مكتبة دافئة، زقاق نيون، زر نحاسي…", "asset.style": "نمط المشروع", studioMake: "إنشاء", studioWorking: "جارٍ الإنشاء…",
    studioEmpty: "اختر فئة وصف فكرة لإنشاء ثلاثة بدائل.", "asset.promptStudioEnglish": "الموجه النهائي بالإنجليزية؛ يمكنك تعديله في المحرر.",
    "asset.promptStudioLabel.safe": "آمن", "asset.promptStudioLabel.bold": "جريء", "asset.promptStudioLabel.experimental": "تجريبي",
    studioSafe: "آمن", studioBold: "جريء", studioExperimental: "تجريبي", studioWhySafe: "تكوين مألوف يحافظ على شروط الفئة.", studioWhyBold: "تباين أقوى وشكل أوضح.", studioWhyExperimental: "مادة أو زاوية غير معتادة مع الحفاظ على نوع الأصل.",
    "asset.promptStudioChecks": "الفحوص", "asset.promptStudioPass": "تم الوفاء بالعقد", "asset.promptStudioUse": "استخدم هذا الموجه", studioCopied: "تم نسخ الأمر. الصقه عندما تجهز.", studioCopyFailed: "تعذر نسخ الأمر.", studioFallback: "المخرج المحلي غير متاح. يُستخدم مجمع القواعد.",  studioContradiction: "تعارض محتمل بين شروط الأسلوب أو الخلفية.",
    studioSubject: "الموضوع فارغ.", studioLong: "الأمر طويل؛ قد يحذف النموذج الشروط الأخيرة.", studioCenter: "تحتاج عناصر الواجهة إلى مركز فارغ.", studioText: "تحتاج عناصر الواجهة إلى شرط صريح بمنع النص.", studioBaseline: "تحتاج الرسوم إلى خط أساس مشترك.", studioPalette: "تحتاج الرسوم إلى لوحة ألوان محدودة.", studioLoop: "يحتاج الفيديو إلى شرط التكرار.", studioCuts: "يحتاج الفيديو إلى شرط عدم القطع.", studioEquirect: "تحتاج البانوراما إلى شرط الإسقاط المتساوي المستطيلات.", studioSeam: "تحتاج البانوراما إلى حواف متصلة.",
  },
  ca: { "asset.promptStudioLabel.safe": "Segur", "asset.promptStudioLabel.bold": "Atrevit", "asset.promptStudioLabel.experimental": "Experimental" },
  fr: { "asset.promptStudioLabel.safe": "Sûr", "asset.promptStudioLabel.bold": "Audacieux", "asset.promptStudioLabel.experimental": "Expérimental" },
  pt: { "asset.promptStudioLabel.safe": "Seguro", "asset.promptStudioLabel.bold": "Ousado", "asset.promptStudioLabel.experimental": "Experimental" },
  de: { "asset.promptStudioLabel.safe": "Sicher", "asset.promptStudioLabel.bold": "Kühn", "asset.promptStudioLabel.experimental": "Experimentell" },
  it: { "asset.promptStudioLabel.safe": "Sicuro", "asset.promptStudioLabel.bold": "Audace", "asset.promptStudioLabel.experimental": "Sperimentale" },
  zh: { "asset.promptStudioLabel.safe": "稳妥", "asset.promptStudioLabel.bold": "大胆", "asset.promptStudioLabel.experimental": "实验" },
  ja: { "asset.promptStudioLabel.safe": "安全", "asset.promptStudioLabel.bold": "大胆", "asset.promptStudioLabel.experimental": "実験的" },
  ko: { "asset.promptStudioLabel.safe": "안전", "asset.promptStudioLabel.bold": "대담", "asset.promptStudioLabel.experimental": "실험적" },
  uk: { "asset.promptStudioLabel.safe": "Безпечний", "asset.promptStudioLabel.bold": "Сміливий", "asset.promptStudioLabel.experimental": "Експериментальний" },
  ru: { "asset.promptStudioLabel.safe": "Безопасный", "asset.promptStudioLabel.bold": "Смелый", "asset.promptStudioLabel.experimental": "Экспериментальный" },
  hi: { "asset.promptStudioLabel.safe": "सुरक्षित", "asset.promptStudioLabel.bold": "साहसी", "asset.promptStudioLabel.experimental": "प्रयोगात्मक" },
};

const DIAGNOSTICS: Record<string, string> = {
  "The subject is empty.": "studioSubject", "The prompt is long; the model may drop the last clauses.": "studioLong",
  "UI assets need an empty center.": "studioCenter", "UI assets need an explicit no-text clause.": "studioText",
  "Sprites need a shared baseline.": "studioBaseline", "Sprites need a limited palette.": "studioPalette",
  "Video needs a loop clause.": "studioLoop", "Video needs a no-cuts clause.": "studioCuts",
  "World panoramas need an equirectangular clause.": "studioEquirect", "World panoramas need seamless edges.": "studioSeam",
};
export const diagnosticKey = (note: string): string => DIAGNOSTICS[note] ?? "studioContradiction";
