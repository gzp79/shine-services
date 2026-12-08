use axum::http::HeaderValue;
use shine_infra::web::{compile_anchored, extracts::is_allowed_origin_header};
use shine_test::test;

fn allowed() -> Vec<regex::bytes::Regex> {
    [r"^https://example\.com(:\d+)?$", r"^https://([a-z0-9-]+\.)?game\.org$"]
        .iter()
        .map(|p| compile_anchored(p).unwrap())
        .collect()
}

fn is_allowed(origin: &str) -> bool {
    is_allowed_origin_header(&allowed(), Some(&HeaderValue::from_str(origin).unwrap()))
}

#[test]
fn missing_origin_is_accepted() {
    assert!(is_allowed_origin_header(&allowed(), None));
    assert!(is_allowed_origin_header(&[], None));
}

#[test]
fn allowed_origins_are_accepted() {
    for origin in [
        "https://example.com",
        "https://example.com:8443",
        "https://game.org",
        "https://www.game.org",
    ] {
        assert!(is_allowed(origin), "{origin}");
    }
}

#[test]
fn other_origins_are_rejected() {
    for origin in [
        "null",
        "",
        "http://example.com",
        "https://example.com.evil.org",
        "https://evil.org",
        "https://evil.game.org.evil.org",
        "file://example.com",
    ] {
        assert!(!is_allowed(origin), "{origin}");
    }
}

#[test]
fn non_text_origin_is_rejected() {
    let origin = HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap();
    assert!(!is_allowed_origin_header(&allowed(), Some(&origin)));
}

#[test]
fn no_allowed_origin_rejects_any_origin() {
    assert!(!is_allowed_origin_header(
        &[],
        Some(&HeaderValue::from_static("https://example.com"))
    ));
}
