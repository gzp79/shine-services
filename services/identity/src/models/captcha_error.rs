use shine_infra::web::responses::Problem;
use thiserror::Error as ThisError;

const CAPTCHA_FAILED: &str = "captcha-failed-validation";
const CAPTCHA_MISSING: &str = "captcha-not-provided";

#[derive(Debug, ThisError)]
pub enum CaptchaError {
    #[error("Captcha verification request failed")]
    Request(String),
    #[error("Captcha validation failed")]
    FailedValidation(String),
    #[error("Missing captcha token")]
    MissingCaptcha,
}

impl From<CaptchaError> for Problem {
    fn from(value: CaptchaError) -> Self {
        let detail = value.to_string();

        match value {
            CaptchaError::FailedValidation(err) => Problem::bad_request(CAPTCHA_FAILED)
                .with_detail(detail)
                .with_sensitive_dbg(err),
            CaptchaError::MissingCaptcha => Problem::bad_request(CAPTCHA_MISSING).with_detail(detail),

            _ => Problem::internal_error().with_detail(detail).with_sensitive_dbg(value),
        }
    }
}
