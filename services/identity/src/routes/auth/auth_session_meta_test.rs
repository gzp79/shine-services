use super::{cookie_domain, is_in_domain};
use shine_test::test;

#[test]
fn domain_and_subdomains_match() {
    assert!(is_in_domain("example.com", "example.com"));
    assert!(is_in_domain("auth.example.com", "example.com"));
    assert!(is_in_domain("a.b.example.com", "example.com"));
}

#[test]
fn match_ignores_case() {
    assert!(is_in_domain("Auth.Example.COM", "example.com"));
    assert!(is_in_domain("auth.example.com", "EXAMPLE.com"));
}

#[test]
fn suffix_without_label_boundary_does_not_match() {
    assert!(!is_in_domain("auth.notexample.com", "example.com"));
    assert!(!is_in_domain("notexample.com", "example.com"));
}

#[test]
fn other_or_parent_domain_does_not_match() {
    assert!(!is_in_domain("example.org", "example.com"));
    assert!(!is_in_domain("com", "example.com"));
    assert!(!is_in_domain("example.com.evil.org", "example.com"));
}

#[test]
fn cookie_domain_is_the_registrable_domain() {
    assert_eq!(cookie_domain("scytta.com").unwrap(), "scytta.com");
    assert_eq!(cookie_domain("local.scytta.com").unwrap(), "scytta.com");
    assert_eq!(cookie_domain("www.example.co.uk").unwrap(), "example.co.uk");
}

#[test]
fn cookie_domain_of_a_public_suffix_is_rejected() {
    assert!(cookie_domain("co.uk").is_err());
    assert!(cookie_domain("com").is_err());
}
