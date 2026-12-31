// Per-model metadata and custom-provider id strings for the 14 locales (no legacy baseline).
// Merged into `STRINGS` by `i18n.ts`; every key non-empty and localized.
import type { Lang } from "./types";

export const MODEL_METADATA_STRINGS: Record<Lang, Record<string, string>> = {
  en: {
    "models.maxOutput": "{value} max output",
    "providers.maxOutput": "Max output",
    "providers.builtinIdError": "This id belongs to a built-in provider. Choose another id.",
  },
  es: {
    "models.maxOutput": "{value} salida máx.",
    "providers.maxOutput": "Salida máxima",
    "providers.builtinIdError": "Este id pertenece a un proveedor integrado. Elige otro id.",
  },
  ca: {
    "models.maxOutput": "{value} sortida màx.",
    "providers.maxOutput": "Sortida màxima",
    "providers.builtinIdError": "Aquest id pertany a un proveïdor integrat. Tria'n un altre.",
  },
  fr: {
    "models.maxOutput": "{value} sortie max",
    "providers.maxOutput": "Sortie max",
    "providers.builtinIdError": "Cet identifiant appartient à un fournisseur intégré. Choisissez un autre identifiant.",
  },
  pt: {
    "models.maxOutput": "{value} saída máx.",
    "providers.maxOutput": "Saída máxima",
    "providers.builtinIdError": "Este id pertence a um fornecedor integrado. Escolha outro id.",
  },
  de: {
    "models.maxOutput": "{value} max. Ausgabe",
    "providers.maxOutput": "Max. Ausgabe",
    "providers.builtinIdError": "Diese ID gehört zu einem integrierten Anbieter. Wählen Sie eine andere ID.",
  },
  it: {
    "models.maxOutput": "{value} output max",
    "providers.maxOutput": "Output massimo",
    "providers.builtinIdError": "Questo id appartiene a un fornitore integrato. Scegli un altro id.",
  },
  zh: {
    "models.maxOutput": "最大输出 {value}",
    "providers.maxOutput": "最大输出",
    "providers.builtinIdError": "此 ID 属于内置提供商。请选择其他 ID。",
  },
  ja: {
    "models.maxOutput": "最大出力 {value}",
    "providers.maxOutput": "最大出力",
    "providers.builtinIdError": "この ID は組み込みプロバイダーのものです。別の ID を選択してください。",
  },
  ko: {
    "models.maxOutput": "최대 출력 {value}",
    "providers.maxOutput": "최대 출력",
    "providers.builtinIdError": "이 ID는 내장 제공업체의 것입니다. 다른 ID를 선택하세요.",
  },
  ar: {
    "models.maxOutput": "{value} أقصى إخراج",
    "providers.maxOutput": "أقصى إخراج",
    "providers.builtinIdError": "هذا المعرّف يخص مزوّدًا مدمجًا. اختر معرّفًا آخر.",
  },
  uk: {
    "models.maxOutput": "{value} макс. вивід",
    "providers.maxOutput": "Макс. вивід",
    "providers.builtinIdError": "Цей id належить вбудованому постачальнику. Виберіть інший id.",
  },
  ru: {
    "models.maxOutput": "{value} макс. вывод",
    "providers.maxOutput": "Макс. вывод",
    "providers.builtinIdError": "Этот id принадлежит встроенному провайдеру. Выберите другой id.",
  },
  hi: {
    "models.maxOutput": "{value} अधिकतम आउटपुट",
    "providers.maxOutput": "अधिकतम आउटपुट",
    "providers.builtinIdError": "यह id एक अंतर्निहित प्रदाता का है। दूसरा id चुनें।",
  },
};
