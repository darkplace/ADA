// Provider-save hints for the 11 locales outside en/es/ar (which live in `i18n-settings-models.ts`).
// Merged into `STRINGS` by `i18n.ts`; every key non-empty and localized, no legacy baseline.
import type { Lang } from "./types";

export const SETTINGS_MODELS_INTL_STRINGS: Record<Exclude<Lang, "en" | "es" | "ar">, Record<string, string>> = {
  ca: {
    "providers.saveUnavailableHint": "Configura una clau, una CLI o un endpoint que funcioni abans de desar aquest proveïdor.",
    "providers.saveModelHint": "Tria primer un model del catàleg del proveïdor.",
  },
  fr: {
    "providers.saveUnavailableHint": "Configurez une clé, une CLI ou un point de terminaison fonctionnel avant d’enregistrer ce fournisseur.",
    "providers.saveModelHint": "Choisissez d’abord un modèle dans le catalogue du fournisseur.",
  },
  pt: {
    "providers.saveUnavailableHint": "Configure uma chave, uma CLI ou um endpoint funcional antes de salvar este fornecedor.",
    "providers.saveModelHint": "Escolha primeiro um modelo do catálogo do fornecedor.",
  },
  de: {
    "providers.saveUnavailableHint": "Konfigurieren Sie einen Schlüssel, eine CLI oder einen funktionierenden Endpunkt, bevor Sie diesen Anbieter speichern.",
    "providers.saveModelHint": "Wählen Sie zuerst ein Modell aus dem Katalog des Anbieters.",
  },
  it: {
    "providers.saveUnavailableHint": "Configura una chiave, una CLI o un endpoint funzionante prima di salvare questo fornitore.",
    "providers.saveModelHint": "Scegli prima un modello dal catalogo del fornitore.",
  },
  zh: {
    "providers.saveUnavailableHint": "保存此提供商前，请配置密钥、CLI 或可用的端点。",
    "providers.saveModelHint": "请先从提供商目录中选择一个模型。",
  },
  ja: {
    "providers.saveUnavailableHint": "このプロバイダーを保存する前に、キー、CLI、または動作するエンドポイントを設定してください。",
    "providers.saveModelHint": "まずプロバイダーのカタログからモデルを選択してください。",
  },
  ko: {
    "providers.saveUnavailableHint": "이 제공업체를 저장하기 전에 키, CLI 또는 작동하는 엔드포인트를 구성하세요.",
    "providers.saveModelHint": "먼저 제공업체 카탈로그에서 모델을 선택하세요.",
  },
  uk: {
    "providers.saveUnavailableHint": "Налаштуйте ключ, CLI або робочу кінцеву точку, перш ніж зберегти цього постачальника.",
    "providers.saveModelHint": "Спершу виберіть модель із каталогу постачальника.",
  },
  ru: {
    "providers.saveUnavailableHint": "Настройте ключ, CLI или работающую конечную точку, прежде чем сохранить этого провайдера.",
    "providers.saveModelHint": "Сначала выберите модель из каталога провайдера.",
  },
  hi: {
    "providers.saveUnavailableHint": "इस प्रदाता को सहेजने से पहले एक कुंजी, CLI या काम करने वाला एंडपॉइंट कॉन्फ़िगर करें।",
    "providers.saveModelHint": "पहले प्रदाता के कैटलॉग से एक मॉडल चुनें।",
  },
};
