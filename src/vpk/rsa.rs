//! RSASSA-PKCS1-v1_5 verification with SHA-256 (RFC 8017, section 8.2).

use std::cmp::Ordering;

pub(super) const MAX_SIGNATURE_BYTES: usize = 512;
pub(super) const MAX_KEY_BYTES: usize = MAX_SIGNATURE_BYTES + 64;

const WORDS: usize = MAX_SIGNATURE_BYTES / 4;
type Integer = [u32; WORDS];

/// Verifies a signature against the SPKI public key stored by the package. This checks their
/// consistency. The caller needs an independently trusted key to establish the signer's identity.
pub(super) fn verify(key: &[u8], signature: &[u8], digest: &[u8; 32]) -> Option<()> {
    let (modulus, exponent) = public_key(key)?;
    if signature.len() != modulus.len() {
        return None;
    }
    let width = modulus.len().div_ceil(4);
    let modulus_words = integer(modulus);
    let modulus_words = &modulus_words[..width];
    let signature = integer(signature);
    if compare(&signature[..width], modulus_words) != Ordering::Less {
        return None;
    }
    let recovered = power_mod(signature, exponent, modulus_words);
    let mut bytes = [0; MAX_SIGNATURE_BYTES];
    for (word, output) in recovered.into_iter().zip(bytes.rchunks_exact_mut(4)) {
        output.copy_from_slice(&word.to_be_bytes());
    }
    let encoded = &bytes[MAX_SIGNATURE_BYTES - modulus.len()..];
    check_digest_info(encoded, digest)
}

fn check_digest_info(encoded: &[u8], digest: &[u8; 32]) -> Option<()> {
    const SHA256_DIGEST_INFO: &[u8] =
        b"\x30\x31\x30\x0d\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x01\x05\x00\x04\x20";
    let padding = encoded
        .strip_prefix(b"\x00\x01")?
        .strip_suffix(digest)?
        .strip_suffix(SHA256_DIGEST_INFO)?
        .strip_suffix(b"\x00")?;
    (padding.len() >= 8 && padding.iter().all(|&b| b == 0xff)).then_some(())
}

fn public_key(mut bytes: &[u8]) -> Option<(&[u8], u32)> {
    const RSA_ALGORITHM: &[u8] = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01\x05\x00";
    let mut spki = tlv(&mut bytes, 0x30)?;
    if !bytes.is_empty() || tlv(&mut spki, 0x30)? != RSA_ALGORITHM {
        return None;
    }
    let mut key = tlv(&mut spki, 0x03)?.strip_prefix(b"\x00")?; // BIT STRING, zero unused bits.
    let mut components = tlv(&mut key, 0x30)?;
    if !spki.is_empty() || !key.is_empty() {
        return None;
    }
    let modulus = positive_integer(&mut components)?;
    let exponent_bytes = positive_integer(&mut components)?;
    if !components.is_empty()
        || !(128..=MAX_SIGNATURE_BYTES).contains(&modulus.len())
        || modulus.last()? & 1 == 0
        || exponent_bytes.len() > 4
    {
        return None;
    }
    let exponent = exponent_bytes
        .iter()
        .fold(0u32, |number, &byte| number << 8 | u32::from(byte));
    (exponent >= 3 && exponent & 1 != 0).then_some((modulus, exponent))
}

fn positive_integer<'a>(input: &mut &'a [u8]) -> Option<&'a [u8]> {
    let bytes = tlv(input, 0x02)?;
    match bytes {
        [0, high, ..] if high & 0x80 != 0 => Some(&bytes[1..]),
        [first, ..] if (1..0x80).contains(first) => Some(bytes),
        _ => None,
    }
}

fn tlv<'a>(input: &mut &'a [u8], tag: u8) -> Option<&'a [u8]> {
    let (&actual, rest) = input.split_first()?;
    let (&size, remaining) = rest.split_first()?;
    if actual != tag {
        return None;
    }
    let (length, payload) = match (size, remaining) {
        (0..=127, _) => (usize::from(size), remaining),
        (0x81, [length @ 128..=255, payload @ ..]) => (usize::from(*length), payload),
        (0x82, [high @ 1..=255, low, payload @ ..]) => {
            (usize::from(u16::from_be_bytes([*high, *low])), payload)
        }
        _ => return None,
    };
    let (value, remaining) = payload.split_at_checked(length)?;
    *input = remaining;
    Some(value)
}

fn integer(bytes: &[u8]) -> Integer {
    let mut words = [0; WORDS];
    for (word, chunk) in words.iter_mut().zip(bytes.rchunks(4)) {
        *word = chunk
            .iter()
            .fold(0, |word, &byte| word << 8 | u32::from(byte));
    }
    words
}

fn compare(left: &[u32], right: &[u32]) -> Ordering {
    left.iter().rev().cmp(right.iter().rev())
}

fn power_mod(mut base: Integer, mut exponent: u32, modulus: &[u32]) -> Integer {
    let mut result = [0; WORDS];
    result[0] = 1;
    loop {
        if exponent & 1 != 0 {
            result = multiply_mod(&result, &base, modulus);
        }
        exponent >>= 1;
        if exponent == 0 {
            return result;
        }
        base = multiply_mod(&base, &base, modulus);
    }
}

fn multiply_mod(left: &Integer, right: &Integer, modulus: &[u32]) -> Integer {
    let mut product = [0; WORDS];
    let mut addend = *left;
    for word in &right[..modulus.len()] {
        let mut bits = *word;
        for _ in 0..32 {
            if bits & 1 != 0 {
                product = add_mod(&product, &addend, modulus);
            }
            addend = add_mod(&addend, &addend, modulus);
            bits >>= 1;
        }
    }
    product
}

/// Both operands are below the modulus, so one subtraction suffices even when the sum carries.
fn add_mod(left: &Integer, right: &Integer, modulus: &[u32]) -> Integer {
    let mut out = [0; WORDS];
    let mut carry = 0;
    let words = &mut out[..modulus.len()];
    for (i, word) in words.iter_mut().enumerate() {
        let sum = u64::from(left[i]) + u64::from(right[i]) + carry;
        *word = sum as u32;
        carry = sum >> 32;
    }
    if carry != 0 || compare(words, modulus) != Ordering::Less {
        let mut borrow = 0;
        for (word, &subtrahend) in words.iter_mut().zip(modulus) {
            let difference = i64::from(*word) - i64::from(subtrahend) - borrow;
            *word = difference as u32;
            borrow = -(difference >> 32);
        }
    }
    out
}
