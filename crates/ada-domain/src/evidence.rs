use serde::{Deserialize, Serialize};

use crate::ValidationError;
use crate::str_enum::str_enum;
use crate::text::{check_len, is_blank};

str_enum!(
    /// How a claim points at the work. Names match the legacy evidence parser.
    EvidenceKind, "evidence_kind", {
    Lines => "lines",
    Address => "address",
    Rea => "rea",
    ToolCall => "tool_call",
    ToolResult => "tool_result",
});

/// One claim cited from a report. `reference` is the legacy `ref` field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Evidence {
    pub kind: EvidenceKind,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    pub claim: String,
    pub checked: bool,
    /// Terminal status of a tool result (`completed`, `failed` or `cancelled`). Absent on older
    /// rows, which read as completed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

impl Evidence {
    pub fn validate(&self) -> Result<(), ValidationError> {
        let claim_len = self.claim.chars().count();
        if is_blank(&self.claim) || claim_len > 2_000 {
            return Err(ValidationError::EvidenceClaim);
        }
        match self.kind {
            EvidenceKind::Lines => self.validate_lines(),
            EvidenceKind::Address => self.validate_address(),
            EvidenceKind::Rea => self.validate_rea(),
            EvidenceKind::ToolCall => {
                if self.status.is_some() {
                    return Err(ValidationError::EvidenceClaim);
                }
                let valid = self
                    .reference
                    .as_deref()
                    .filter(|r| r.len() <= 2 * 1024 * 1024)
                    .and_then(|r| serde_json::from_str::<crate::message::ToolCall>(r).ok())
                    .is_some_and(|c| {
                        !c.id.trim().is_empty()
                            && c.id.len() <= 256
                            && c.kind == "function"
                            && !c.function.name.trim().is_empty()
                            && c.function.name.len() <= 128
                    });
                if valid && self.path.is_empty() {
                    Ok(())
                } else {
                    Err(ValidationError::EvidenceClaim)
                }
            }
            EvidenceKind::ToolResult => {
                let status_ok = self.status.as_deref().is_none_or(|status| {
                    matches!(status, "completed" | "failed" | "cancelled")
                });
                if status_ok
                    && self.path.is_empty()
                    && self
                        .reference
                        .as_ref()
                        .is_some_and(|r| !r.trim().is_empty() && r.len() <= 256)
                {
                    Ok(())
                } else {
                    Err(ValidationError::EvidenceClaim)
                }
            }
        }
    }

    fn validate_lines(&self) -> Result<(), ValidationError> {
        if self.path_ok() && self.start_line >= 1 && self.end_line >= self.start_line {
            Ok(())
        } else {
            Err(ValidationError::EvidenceLines)
        }
    }

    fn validate_address(&self) -> Result<(), ValidationError> {
        let reference_ok = self.reference.as_deref().is_some_and(is_address_ref);
        if self.path_ok() && reference_ok {
            Ok(())
        } else {
            Err(ValidationError::EvidenceAddress)
        }
    }

    fn validate_rea(&self) -> Result<(), ValidationError> {
        let reference_ok = self.reference.as_deref().is_some_and(is_rea_ref);
        if self.path.is_empty() && reference_ok {
            Ok(())
        } else {
            Err(ValidationError::EvidenceRea)
        }
    }

    fn path_ok(&self) -> bool {
        !is_blank(&self.path) && check_len(&self.path, "evidence.path", 500).is_ok()
    }

    /// The terminal status of a stored tool result (`completed` when the row carries none).
    pub fn tool_status(&self) -> &str {
        self.status.as_deref().unwrap_or("completed")
    }
}

fn is_address_ref(value: &str) -> bool {
    let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    else {
        return false;
    };
    (1..=16).contains(&hex.len()) && hex.chars().all(|c| c.is_ascii_hexdigit())
}

fn is_rea_ref(value: &str) -> bool {
    let Some(rest) = value
        .strip_prefix("ev_")
        .or_else(|| value.strip_prefix("unk_"))
    else {
        return false;
    };
    rest.len() == 64
        && rest
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
