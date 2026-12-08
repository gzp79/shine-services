use super::*;
use rand::{distr::Alphanumeric, rng, RngExt};

#[test]
#[ignore = "This is not a test but a helper to generate master key"]
fn generate_master_key() {
    let key: String = rng().sample_iter(&Alphanumeric).take(32).map(char::from).collect();

    let hash = hash_api_key(&key);
    println!("key: {key}");
    println!("hash: {hash}");
}
