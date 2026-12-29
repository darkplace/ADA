import type { Lang } from "./types";

/**
 * The patch review's words, taken from the legacy locales (`patch.*`: `en.ts:1383-1386`). Nothing
 * here is a new string.
 */
export const PATCH_STRINGS: Record<Lang, Record<string, string>> = {
  en: {
    "patch.approvalNeeded": "approval needed",
    "patch.proposes": "The specialist proposes changes to {n} file(s)",
    "patch.reject": "Reject",
    "patch.approveApply": "Approve and apply",
  },
  es: {
    "patch.approvalNeeded": "aprobación necesaria",
    "patch.proposes": "El especialista propone cambios en {n} archivo(s)",
    "patch.reject": "Rechazar",
    "patch.approveApply": "Aprobar y aplicar",
  },
  ca: {
    "patch.approvalNeeded": "cal aprovació",
    "patch.proposes": "L'especialista proposa canvis a {n} fitxer(s)",
    "patch.reject": "Rebutja",
    "patch.approveApply": "Aprova i aplica",
  },
  fr: {
    "patch.approvalNeeded": "approbation requise",
    "patch.proposes": "Le spécialiste propose des modifications dans {n} fichier(s)",
    "patch.reject": "Rejeter",
    "patch.approveApply": "Approuver et appliquer",
  },
  pt: {
    "patch.approvalNeeded": "aprovação necessária",
    "patch.proposes": "O especialista propõe alterações em {n} arquivo(s)",
    "patch.reject": "Rejeitar",
    "patch.approveApply": "Aprovar e aplicar",
  },
  de: {
    "patch.approvalNeeded": "Genehmigung erforderlich",
    "patch.proposes": "Der Spezialist schlägt Änderungen an {n} Datei(en) vor",
    "patch.reject": "Ablehnen",
    "patch.approveApply": "Genehmigen und anwenden",
  },
  it: {
    "patch.approvalNeeded": "approvazione necessaria",
    "patch.proposes": "Lo specialista propone modifiche a {n} file",
    "patch.reject": "Rifiuta",
    "patch.approveApply": "Approva e applica",
  },
  zh: {
    "patch.approvalNeeded": "需要批准",
    "patch.proposes": "专家提议更改 {n} 个文件",
    "patch.reject": "拒绝",
    "patch.approveApply": "批准并应用",
  },
  ja: {
    "patch.approvalNeeded": "承認が必要",
    "patch.proposes": "スペシャリストが {n} 件のファイルへの変更を提案しています",
    "patch.reject": "却下",
    "patch.approveApply": "承認して適用",
  },
  ko: {
    "patch.approvalNeeded": "승인 필요",
    "patch.proposes": "전문가가 파일 {n}개에 대한 변경을 제안합니다",
    "patch.reject": "거부",
    "patch.approveApply": "승인하고 적용",
  },
  ar: {
    "patch.approvalNeeded": "الموافقة مطلوبة",
    "patch.proposes": "يقترح المتخصص تغييرات على {n} ملف",
    "patch.reject": "رفض",
    "patch.approveApply": "الموافقة والتطبيق",
  },
  uk: {
    "patch.approvalNeeded": "потрібне схвалення",
    "patch.proposes": "Спеціаліст пропонує зміни до {n} файл(ів)",
    "patch.reject": "Відхилити",
    "patch.approveApply": "Схвалити й застосувати",
  },
  ru: {
    "patch.approvalNeeded": "требуется одобрение",
    "patch.proposes": "Специалист предлагает изменения в файлах: {n}",
    "patch.reject": "Отклонить",
    "patch.approveApply": "Одобрить и применить",
  },
  hi: {
    "patch.approvalNeeded": "स्वीकृति आवश्यक",
    "patch.proposes": "विशेषज्ञ {n} फ़ाइलों में बदलाव प्रस्तावित करता है",
    "patch.reject": "अस्वीकार करें",
    "patch.approveApply": "स्वीकृत करें और लागू करें",
  },
};
