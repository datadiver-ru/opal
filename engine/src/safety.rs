//! Код безопасности пары: 60 цифр, одинаковые у обоих собеседников.
//!
//! При встрече (или по другому каналу) сверяют цифры: если совпали — между
//! ними никого нет. Код выводится из обоих ключей личности, порядок ключей
//! не важен, поэтому у обоих он одинаковый.

use sha2::{Digest, Sha256};

pub fn safety_code(a: &[u8; 32], b: &[u8; 32]) -> String {
    let (x, y) = if a <= b { (a, b) } else { (b, a) };
    let first = Sha256::new().chain_update(b"opal/v1/safety").chain_update(x).chain_update(y).finalize();
    let second = Sha256::new().chain_update(first).chain_update([1u8]).finalize();
    let mut bytes = first.to_vec();
    bytes.extend_from_slice(&second);
    (0..12)
        .map(|i| {
            let chunk = &bytes[i * 5..i * 5 + 5];
            let n = chunk.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
            format!("{:05}", n % 100_000)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_for_both_sides_and_differs_between_pairs() {
        let a = [1u8; 32];
        let b = [2u8; 32];
        let code = safety_code(&a, &b);
        assert_eq!(code, safety_code(&b, &a));
        assert_eq!(code.len(), 12 * 5 + 11);
        assert!(code.chars().all(|c| c.is_ascii_digit() || c == ' '));
        assert_ne!(code, safety_code(&a, &[3u8; 32]));
    }
}
