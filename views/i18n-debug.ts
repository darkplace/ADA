import type { Lang } from "./types";

export const DEBUG_STRINGS: Record<Lang, Record<string, string>> = {
  en: { secDebug: "Debug", "debug.commit": "Commit", "debug.copyReport": "Copy report", "debug.localEngine": "Local engine", "debug.logFile": "Log file" },
  es: { secDebug: "Depuración", "debug.commit": "Commit", "debug.copyReport": "Copiar informe", "debug.localEngine": "Motor local", "debug.logFile": "Archivo de registro" },
  ca: { secDebug: "Depuració", "debug.commit": "Commit", "debug.copyReport": "Copia l'informe", "debug.localEngine": "Motor local", "debug.logFile": "Fitxer de registre" },
  fr: { secDebug: "Débogage", "debug.commit": "Commit", "debug.copyReport": "Copier le rapport", "debug.localEngine": "Moteur local", "debug.logFile": "Fichier journal" },
  pt: { secDebug: "Depuração", "debug.commit": "Commit", "debug.copyReport": "Copiar relatório", "debug.localEngine": "Motor local", "debug.logFile": "Ficheiro de registo" },
  de: { secDebug: "Debugging", "debug.commit": "Commit", "debug.copyReport": "Bericht kopieren", "debug.localEngine": "Lokale Engine", "debug.logFile": "Protokolldatei" },
  it: { secDebug: "Debug", "debug.commit": "Commit", "debug.copyReport": "Copia rapporto", "debug.localEngine": "Motore locale", "debug.logFile": "File di log" },
  zh: { secDebug: "调试", "debug.commit": "提交", "debug.copyReport": "复制报告", "debug.localEngine": "本地引擎", "debug.logFile": "日志文件" },
  ja: { secDebug: "デバッグ", "debug.commit": "コミット", "debug.copyReport": "レポートをコピー", "debug.localEngine": "ローカルエンジン", "debug.logFile": "ログファイル" },
  ko: { secDebug: "디버그", "debug.commit": "커밋", "debug.copyReport": "보고서 복사", "debug.localEngine": "로컬 엔진", "debug.logFile": "로그 파일" },
  ar: { secDebug: "تصحيح الأخطاء", "debug.commit": "الالتزام", "debug.copyReport": "نسخ التقرير", "debug.localEngine": "المحرك المحلي", "debug.logFile": "ملف السجل" },
  uk: { secDebug: "Налагодження", "debug.commit": "Коміт", "debug.copyReport": "Копіювати звіт", "debug.localEngine": "Локальний рушій", "debug.logFile": "Файл журналу" },
  ru: { secDebug: "Отладка", "debug.commit": "Коммит", "debug.copyReport": "Копировать отчёт", "debug.localEngine": "Локальный движок", "debug.logFile": "Файл журнала" },
  hi: { secDebug: "डीबग", "debug.commit": "कमिट", "debug.copyReport": "रिपोर्ट कॉपी करें", "debug.localEngine": "स्थानीय इंजन", "debug.logFile": "लॉग फ़ाइल" },
};
