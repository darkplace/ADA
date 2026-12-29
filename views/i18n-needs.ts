import type { Lang } from "./types";

const languages = ["en", "es", "ca", "fr", "pt", "de", "it", "zh", "ja", "ko", "ar", "uk", "ru", "hi"] as const;
const rows: Array<[string, ...string[]]> = [
  ["builder.status.needs_you", "Needs you", "Te necesita", "Et necessita", "Vous attend", "Precisa de ti", "Braucht dich", "Ti serve", "需要你", "あなたが必要", "사용자 필요", "يحتاجك", "Потрібна відповідь", "Нужен ответ", "आपकी ज़रूरत"],
  ["goal.status.blocked", "Blocked", "Bloqueado", "Bloquejat", "Bloqué", "Bloqueado", "Blockiert", "Bloccato", "已阻塞", "ブロック", "차단됨", "محظور", "Заблоковано", "Заблокировано", "अवरुद्ध"],
  ["tui.list.empty", "Nothing here.", "No hay nada aquí.", "No hi ha res aquí.", "Rien ici.", "Não há nada aqui.", "Hier ist nichts.", "Qui non c'è nulla.", "这里没有内容。", "ここには何もありません。", "여기에는 아무것도 없습니다.", "لا شيء هنا.", "Тут нічого немає.", "Здесь ничего нет.", "यहाँ कुछ नहीं है।"],
  ["needs.humanOnly", "Human only", "Solo intervención humana", "Només intervenció humana", "Intervention humaine uniquement", "Apenas intervenção humana", "Nur für Menschen", "Solo intervento umano", "仅限人工处理", "人による対応のみ", "사람만 처리 가능", "للتدخل البشري فقط", "Лише ручне виконання", "Только ручное выполнение", "केवल मानव हस्तक्षेप"],
];

export const NEEDS_STRINGS = Object.fromEntries(
  languages.map((language, index) => [language, Object.fromEntries(rows.map(([key, ...values]) => [key, values[index]]))]),
) as Record<Lang, Record<string, string>>;
