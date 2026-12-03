use std::time::Duration;
use validator::ValidationError;

pub fn non_zero_duration(value: &Duration) -> Result<(), ValidationError> {
    if value.is_zero() {
        return Err(ValidationError::new("non_zero").with_message("must be greater than zero".into()));
    }
    Ok(())
}

/// Fails for a duration outside of `MIN_SECONDS..=MAX_SECONDS`:
/// `#[validate(custom(function = "duration_range::<10, 3600>"))]`.
pub fn duration_range<const MIN_SECONDS: u64, const MAX_SECONDS: u64>(value: &Duration) -> Result<(), ValidationError> {
    if !(Duration::from_secs(MIN_SECONDS)..=Duration::from_secs(MAX_SECONDS)).contains(value) {
        return Err(ValidationError::new("range")
            .with_message(format!("must be between {MIN_SECONDS} and {MAX_SECONDS} seconds").into()));
    }
    Ok(())
}
