import type { Lang } from "./types";

/** Strings for live turn usage: honest price state and cumulative cached tokens. */
export const TURN_USAGE_STRINGS: Record<Lang, Record<string, string>> = {
  en: {
    "task.costUnknown": "Unknown price",
    "task.cachedTokens": "Cached tokens",
    "turn.cachedCumulative": "Cached this turn",
  },
  es: {
    "task.costUnknown": "Precio desconocido",
    "task.cachedTokens": "Tokens en caché",
    "turn.cachedCumulative": "En caché este turno",
  },
  ca: {
    "task.costUnknown": "Preu desconegut",
    "task.cachedTokens": "Tokens en memòria cau",
    "turn.cachedCumulative": "En memòria cau aquest torn",
  },
  fr: {
    "task.costUnknown": "Prix inconnu",
    "task.cachedTokens": "Tokens en cache",
    "turn.cachedCumulative": "En cache ce tour",
  },
  pt: {
    "task.costUnknown": "Preço desconhecido",
    "task.cachedTokens": "Tokens em cache",
    "turn.cachedCumulative": "Em cache neste turno",
  },
  de: {
    "task.costUnknown": "Preis unbekannt",
    "task.cachedTokens": "Zwischengespeicherte Tokens",
    "turn.cachedCumulative": "In diesem Zug zwischengespeichert",
  },
  it: {
    "task.costUnknown": "Prezzo sconosciuto",
    "task.cachedTokens": "Token in cache",
    "turn.cachedCumulative": "In cache in questo turno",
  },
  zh: {
    "task.costUnknown": "价格未知",
    "task.cachedTokens": "已缓存令牌",
    "turn.cachedCumulative": "本轮已缓存",
  },
  ja: {
    "task.costUnknown": "価格不明",
    "task.cachedTokens": "キャッシュ済みトークン",
    "turn.cachedCumulative": "このターンのキャッシュ",
  },
  ko: {
    "task.costUnknown": "가격 알 수 없음",
    "task.cachedTokens": "캐시된 토큰",
    "turn.cachedCumulative": "이번 턴 캐시됨",
  },
  ar: {
    "task.costUnknown": "السعر غير معروف",
    "task.cachedTokens": "الرموز المخزنة مؤقتًا",
    "turn.cachedCumulative": "من الذاكرة المؤقتة في هذا الدور",
  },
  uk: {
    "task.costUnknown": "Ціна невідома",
    "task.cachedTokens": "Токени з кешу",
    "turn.cachedCumulative": "З кешу в цьому ході",
  },
  ru: {
    "task.costUnknown": "Цена неизвестна",
    "task.cachedTokens": "Токены из кеша",
    "turn.cachedCumulative": "Из кеша в этом ходе",
  },
  hi: {
    "task.costUnknown": "मूल्य अज्ञात",
    "task.cachedTokens": "कैश किए गए टोकन",
    "turn.cachedCumulative": "इस टर्न में कैश किया गया",
  },
};
