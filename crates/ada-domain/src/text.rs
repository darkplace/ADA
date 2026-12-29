use crate::ValidationError;

pub(crate) fn is_blank(value: &str) -> bool {
    value.trim().is_empty()
}

pub(crate) fn require_nonblank(value: &str, field: &'static str) -> Result<(), ValidationError> {
    if is_blank(value) {
        Err(ValidationError::EmptyField { field })
    } else {
        Ok(())
    }
}

pub(crate) fn require_text(
    value: &str,
    field: &'static str,
    max_chars: usize,
) -> Result<(), ValidationError> {
    require_nonblank(value, field)?;
    check_len(value, field, max_chars)
}

pub(crate) fn check_len(
    value: &str,
    field: &'static str,
    max_chars: usize,
) -> Result<(), ValidationError> {
    let len = value.chars().count();
    if len > max_chars {
        return Err(ValidationError::FieldTooLong {
            field,
            len,
            max: max_chars,
        });
    }
    Ok(())
}

pub(crate) fn is_http_url(value: &str) -> bool {
    let Some(rest) = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))
    else {
        return false;
    };
    !rest.is_empty() && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub(crate) fn check_cost(value: f64, field: &'static str) -> Result<(), ValidationError> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(ValidationError::InvalidCost { field })
    }
}

pub(crate) fn check_finite(value: f64, field: &'static str) -> Result<(), ValidationError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(ValidationError::NonFinite { field })
    }
}

/// SQLite INTEGER is signed. Token counters are `u64` in the domain and must
/// still fit the column.
pub(crate) fn check_sql_u64(value: u64, field: &'static str) -> Result<(), ValidationError> {
    if i64::try_from(value).is_ok() {
        Ok(())
    } else {
        Err(ValidationError::IntegerRange { field })
    }
}

pub(crate) fn check_time(created_at: i64, updated_at: i64) -> Result<(), ValidationError> {
    if created_at < 0 {
        return Err(ValidationError::BelowMinimum {
            field: "created_at",
            min: 0,
            got: created_at,
        });
    }
    if updated_at < created_at {
        return Err(ValidationError::TimestampOrder {
            created_at,
            updated_at,
        });
    }
    Ok(())
}
