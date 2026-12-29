import type { Lang } from "./types";

/**
 * The macOS tray menu labels, taken verbatim from the legacy locales
 * (`tray.open`, `tray.newProject`, `tray.settings`, `tray.quit`). The shell sends
 * them in `snapshot.tray`; these are the fallback for an older snapshot.
 */
export const TRAY_MENU_STRINGS: Record<Lang, Record<string, string>> = {
  en: {
    "tray.open": "Open ADA",
    "tray.newProject": "New project",
    "tray.settings": "Settings",
    "tray.quit": "Quit ADA",
  },
  es: {
    "tray.open": "Abrir ADA",
    "tray.newProject": "Nuevo proyecto",
    "tray.settings": "Ajustes",
    "tray.quit": "Salir de ADA",
  },
  ca: {
    "tray.open": "Obre ADA",
    "tray.newProject": "Projecte nou",
    "tray.settings": "Configuració",
    "tray.quit": "Surt d'ADA",
  },
  fr: {
    "tray.open": "Ouvrir ADA",
    "tray.newProject": "Nouveau projet",
    "tray.settings": "Paramètres",
    "tray.quit": "Quitter ADA",
  },
  pt: {
    "tray.open": "Abrir o ADA",
    "tray.newProject": "Novo projeto",
    "tray.settings": "Configurações",
    "tray.quit": "Sair do ADA",
  },
  de: {
    "tray.open": "ADA öffnen",
    "tray.newProject": "Neues Projekt",
    "tray.settings": "Einstellungen",
    "tray.quit": "ADA beenden",
  },
  it: {
    "tray.open": "Apri ADA",
    "tray.newProject": "Nuovo progetto",
    "tray.settings": "Impostazioni",
    "tray.quit": "Esci da ADA",
  },
  zh: {
    "tray.open": "打开 ADA",
    "tray.newProject": "新建项目",
    "tray.settings": "设置",
    "tray.quit": "退出 ADA",
  },
  ja: {
    "tray.open": "ADA を開く",
    "tray.newProject": "新規プロジェクト",
    "tray.settings": "設定",
    "tray.quit": "ADA を終了",
  },
  ko: {
    "tray.open": "ADA 열기",
    "tray.newProject": "새 프로젝트",
    "tray.settings": "설정",
    "tray.quit": "ADA 종료",
  },
  ar: {
    "tray.open": "فتح ADA",
    "tray.newProject": "مشروع جديد",
    "tray.settings": "الإعدادات",
    "tray.quit": "الخروج من ADA",
  },
  uk: {
    "tray.open": "Відкрити ADA",
    "tray.newProject": "Новий проєкт",
    "tray.settings": "Налаштування",
    "tray.quit": "Вийти з ADA",
  },
  ru: {
    "tray.open": "Открыть ADA",
    "tray.newProject": "Новый проект",
    "tray.settings": "Настройки",
    "tray.quit": "Выйти из ADA",
  },
  hi: {
    "tray.open": "ADA खोलें",
    "tray.newProject": "नया प्रोजेक्ट",
    "tray.settings": "सेटिंग्स",
    "tray.quit": "ADA बंद करें",
  },
};
