import type { Lang } from "./types";

// Translation variants for uses that share the same legacy key.
export const TRANSLATION_VARIANTS: Record<string, Record<string, Partial<Record<Lang, string>>>> = {
  "common.close": {
    closeAction: {
      ca: "Tancar",
    },
  },
  "common.default": {
    inherit: {
      ca: "Per defecte",
      fr: "Par défaut",
      pt: "Padrão",
      de: "Standard",
      it: "Predefinito",
      zh: "默认",
      ja: "デフォルト",
      ko: "기본",
      uk: "За замовчуванням",
      ru: "По умолчанию",
      hi: "डिफ़ॉल्ट",
    },
  },
  "common.delete": {
    projectDelete: {
      es: "Eliminar",
    },
  },
  "common.ready": {
    project: {
      ca: "Llest",
      uk: "Готовий",
      ru: "Готов",
    },
  },
  "common.refresh": {
    refreshAction: {
      hi: "रीफ़्रेश",
    },
  },
  "common.remove": {
    workflow: {
      es: "Quitar",
    },
  },
  "common.start": {
    projects: {
      es: "Empezar",
      ca: "Començar",
      pt: "Começar",
      it: "Iniziare",
      ar: "ابدأ",
      hi: "शुरू करें",
    },
  },
  "common.test": {
    settings: {
      ca: "Prova",
      ko: "테스트",
      hi: "परीक्षण",
    },
  },
  "integrations.local.size": {
    viewer: {
      ca: "Mida",
      fr: "Taille",
      pt: "Tamanho",
      de: "Größe",
      it: "Dimensione",
      zh: "尺寸",
      ja: "サイズ",
      ko: "크기",
      uk: "Розмір",
      ru: "Размер",
      hi: "आकार",
    },
  },
  "nav.noTasks": {
    taskList: {
      ca: "Encara no hi ha tasques.",
      fr: "Pas encore de tâche.",
      pt: "Ainda não há tarefas.",
      ja: "まだタスクはありません。",
      uk: "Ще немає завдання.",
      ru: "Задачи ещё нет.",
      hi: "अभी कोई कार्य नहीं।",
    },
  },
  "np.advanced.title": {
    projects: {
      fr: "Comment elle s'exécute",
      de: "Wie sie läuft",
      it: "Come viene eseguita",
      uk: "Як вона виконується",
      ru: "Как оно выполняется",
      hi: "यह कैसे चलती है",
    },
  },
  "np.summary.target": {
    projectSummary: {
      it: "Target",
      ja: "ターゲット",
    },
  },
  "panel.back": {
    browser: {
      es: "Atrás",
    },
  },
  "project.goalBudget": {
    goal: {
      ca: "Token budget",
      fr: "Token budget",
      pt: "Token budget",
      de: "Token budget",
      it: "Token budget",
      zh: "Token budget",
      ja: "Token budget",
      ko: "Token budget",
      uk: "Token budget",
      ru: "Token budget",
      hi: "Token budget",
    },
  },
  "settings.apiKey": {
    setup: {
      ja: "APIキー",
      ru: "Ключ API",
    },
  },
  "settings.checking": {
    integrationCheck: {
      ar: "جارٍ الفحص…",
    },
  },
  "settings.help.smallModel": {
    chatSettings: {
      ca: "Executa la feina de fons opcional: títols de tasques, compactació de context, auditoria d'objectius i resum del xat. No s'usa amb la inferència de fons desactivada. Un router gratuït aquí abarateix aquestes crides.",
      fr: "Exécute le travail de fond facultatif : titres de tâches, compaction du contexte, audit des objectifs et résumé du chat. Il n'est pas utilisé lorsque l'inférence de fond est désactivée. Un routeur gratuit ici réduit le coût de ces appels.",
      pt: "Executa o trabalho de fundo opcional: títulos de tarefas, compactação de contexto, auditoria de objetivos e resumo do chat. Não é usado com a inferência de fundo desativada. Um router gratuito aqui torna essas chamadas mais baratas.",
      de: "Führt die optionale Hintergrundarbeit aus: Aufgabentitel, Kontextkomprimierung, Zielprüfungen und Chat-Zusammenfassung. Wird bei ausgeschalteter Hintergrundinferenz nicht verwendet. Ein kostenloser Router hier hält diese Aufrufe günstig.",
      it: "Esegue il lavoro in background opzionale: titoli delle attività, compattazione del contesto, audit degli obiettivi e riepilogo chat. Non viene usato con l'inferenza in background disattivata. Un router gratuito qui rende queste chiamate più economiche.",
      zh: "执行可选的后台工作：任务标题、上下文压缩、目标审计和聊天摘要。后台推理关闭时不会使用。使用免费路由可降低这些调用的成本。",
      ja: "任意のバックグラウンド処理を実行します: タスク名、コンテキスト圧縮、目標監査、チャット概要。バックグラウンド推論がオフのときは使用されません。無料ルーターを使うとこれらの呼び出しを安く抑えられます。",
      ko: "선택적 백그라운드 작업을 실행합니다: 작업 제목, 컨텍스트 압축, 목표 감사, 채팅 요약. 백그라운드 추론이 꺼져 있으면 사용되지 않습니다. 무료 라우터를 사용하면 이러한 호출 비용을 줄일 수 있습니다.",
      uk: "Виконує необов'язкову фонову роботу: назви завдань, стиснення контексту, аудит цілей і підсумок чату. Не використовується, коли фоновий інференс вимкнено. Безкоштовний маршрутизатор тут здешевлює ці виклики.",
      ru: "Выполняет необязательную фоновую работу: названия задач, сжатие контекста, аудит целей и сводку чата. Не используется при выключенном фоновом инференсе. Бесплатный роутер здесь удешевляет эти вызовы.",
      hi: "वैकल्पिक पृष्ठभूमि कार्य चलाता है: कार्य शीर्षक, संदर्भ संपीड़न, लक्ष्य ऑडिट और चैट सारांश। पृष्ठभूमि इन्फ़रेंस बंद होने पर उपयोग नहीं होता। मुफ़्त राउटर इन कॉलों को सस्ता रखता है।",
    },
  },
  "settings.name": {
    workspaceSort: {
      ca: "Nom",
      fr: "Nom",
      pt: "Nome",
      de: "Name",
      it: "Nome",
      zh: "名称",
      ja: "名前",
      ko: "이름",
      uk: "Назва",
      ru: "Название",
      hi: "नाम",
    },
  },
  "settings.preview": {
    appearance: {
      es: "Vista",
      ca: "Vista",
      pt: "Prévia",
      uk: "Перегляд",
      ru: "Просмотр",
    },
  },
  "settings.saving": {
    settings: {
      pt: "Salvando…",
      de: "Wird gespeichert…",
    },
  },
  "settings.smallModel": {
    chatSettings: {
      ca: "Small model for summaries",
      fr: "Small model for summaries",
      pt: "Small model for summaries",
      de: "Small model for summaries",
      it: "Small model for summaries",
      zh: "Small model for summaries",
      ja: "Small model for summaries",
      ko: "Small model for summaries",
      uk: "Small model for summaries",
      ru: "Small model for summaries",
      hi: "Small model for summaries",
    },
  },
  "task.cost": {
    taskList: {
      zh: "成本",
    },
  },
  "task.open": {
    taskList: {
      ca: "Obrir",
    },
  },
  "viewer.workflow": {
    viewer: {
      es: "Workflow",
      ca: "Workflow",
      fr: "Workflow",
      pt: "Workflow",
      it: "Workflow",
    },
  },
};
