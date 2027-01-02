use ring::{
    error::Unspecified,
    rand::{generate, SecureRandom, SystemRandom},
};

/// Generate a cryptographically random `u32`.
pub fn u32(random: &dyn SecureRandom) -> Result<u32, Unspecified> {
    Ok(u32::from_le_bytes(generate::<[u8; 4]>(random)?.expose()))
}

/// Generate a random hex string of 16 bytes
pub fn hex_16(random: &SystemRandom) -> String {
    let mut raw = [0u8; 16];
    random.fill(&mut raw).unwrap();
    hex::encode(raw)
}
