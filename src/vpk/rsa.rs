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

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(text: &str) -> Vec<u8> {
        let bytes = text.as_bytes();
        assert!(bytes.len().is_multiple_of(2));
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[hi, lo]| {
                let nibble = |b: u8| match b {
                    b'0'..=b'9' => b - b'0',
                    b'a'..=b'f' => b - b'a' + 10,
                    _ => panic!("invalid hex"),
                };
                (nibble(hi) << 4) | nibble(lo)
            })
            .collect()
    }

    fn der_tlv(tag: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        if payload.len() < 128 {
            out.push(payload.len() as u8);
        } else if payload.len() < 256 {
            out.push(0x81);
            out.push(payload.len() as u8);
        } else {
            out.push(0x82);
            out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        out.extend_from_slice(payload);
        out
    }

    fn der_uint(bytes: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        if bytes[0] & 0x80 != 0 {
            v.push(0);
        }
        v.extend_from_slice(bytes);
        der_tlv(0x02, &v)
    }

    fn build_spki(modulus: &[u8], exp: &[u8]) -> Vec<u8> {
        let mut rsa_pub = der_uint(modulus);
        rsa_pub.extend_from_slice(&der_uint(exp));
        let mut bit_string = vec![0u8];
        bit_string.extend_from_slice(&der_tlv(0x30, &rsa_pub));
        let mut spki = b"\x30\x0d\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01\x05\x00".to_vec();
        spki.extend_from_slice(&der_tlv(0x03, &bit_string));
        der_tlv(0x30, &spki)
    }

    const DIGEST_HEX: &str = "4dcfbea8d626d90994e97be336da41869315880eeb941268430225d70777fdbd";
    const SPKI_1024_E65537: &str = concat!(
        "30819f300d06092a864886f70d010101050003818d0030818902818100900000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "000000000000000000000000000000000000000000000000000666677b800000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "00000000000000000000000000000000000000000000086a22471e4109020301",
        "0001",
    );
    const SIG_1024_VALID: &str = concat!(
        "6f6428f3a724a7fe46aa460ebb38912e52746c987810420b2811ffcdf126cee0",
        "fb9ca25fc5a87eaea17f69997ea0bfadee73a78efeae300bddd844d0590f4cbf",
        "419b83aece7ace647796e1c7068d70136ff9f316c78fccd23fe0f693892ab738",
        "810e0ce99e3dcd6666a602b55ce1305051c533a68547b3edb336b10ffeb54a99",
    );
    const SIG_1024_SHORT_PAD: &str = concat!(
        "7dca15a0e519fbf8010b9c0fafa56385b504da71630d15afe753ad8245d0ca1a",
        "5a0a18efffcaea77dcb92e7f3874d657a25147b0a37432347ecefac2b08f9c92",
        "a553836e3b494f96a8521bf7d4c1cddf9149c38abecafd9631c32c3db3ebd7a6",
        "440f2a298cf7b580097dc214e43cdf2956c3b5c1ef234fe545db0d0ab443dd7e",
    );
    const SIG_1024_TRAILING: &str = concat!(
        "5f6a228312286686b6435e2229262be59e1ac80fa179f045cf12ed61c107b235",
        "7697d930f272bbe7a423636aaed52bd873af1a1e7941967b9d17d43bd356fe0c",
        "2d5eb980e37d2afc889d1731338baedcab44a4d7340fac26a8c70b81b236c566",
        "c4bd6bdb0a8bde2a9e0809973625d1f30ae020e3ffa87463dea912526a8c7d7d",
    );
    const SIG_1024_NO_NULL: &str = concat!(
        "05e512ca822ea5427c314dc20c517f7373c1a7302665de55fc1be4bb73fbb8c25",
        "67d2969b7ba01df242b48da0cbe0a9ac0168b5ed43cbaf2f7fd4fb05e971b6aa",
        "ae667c688cd86fb9aad149ee6f6e864903f80ac8e590a22d5d9b9dfc91e00e67",
        "87841804b7c8c72e01e59599072c890a08d5fa1c10625b9cb365b84bee7cdc1",
    );
    const SIG_1024_BAD_PAD: &str = concat!(
        "02d291e144c73382fb20d9c2ac09894668837253bcec45c5f552ae08d10741b9",
        "0f7199ec5771e120d67c5a866e7038b0f57e93882de8c26d2234b01f7ff88016",
        "a58a97e7335bc3a96c685641717a08cbc90222f34a3e135c5b6478482a4d73cc",
        "220d2608a686b3ad07928c0e7be7d341edff63fb9b537b786ef422d59f4a9b97",
    );
    const SPKI_2048_E3: &str = concat!(
        "30820120300d06092a864886f70d01010105000382010d00308201080282010100",
        "9000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000006666a60",
        "8000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "00000000000000000000000000000000000000000000000000086a2f78111155",
        "020103",
    );
    const SIG_2048_E3_VALID: &str = concat!(
        "7960ebe1da6bad143331e2e369c3dfdf6422d757ca80c59fa4fb628861124a6d",
        "d2aeb327e802f9ba9c0de2551e2b5d422fbc6b24d42f097ddc184021dbe47c09",
        "9a1d64ea7de7b01f6c4197f09fbb0d56f26585757f5309301a8bbf62ca15916a",
        "45c160e10fca4d184bde166c750cf9f0707707104c7f3c6f596eff405e5eff03",
        "ffccf812f810d7a21f8861940e855960171a0552865d8be160e964ef8150637d",
        "d0c14627bff17c74168ec68ccbf927c1dcb791c4bd7c659af60d4f26a6ea9098",
        "f46f1312de6a0f485c039299a9f9530fd85eb97064629dc07b5dbe3771759bb6",
        "ccdafd7a1de63c3a3d844e39cf1db045304073081ac2fdbf078bf1ae5e35a03b",
    );
    const SIG_2048_BLEICHENBACHER: &str = concat!(
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "000000000000000000000032cbfd4a7adc7905583d767520f51640759176d378",
        "26f2ef63ae3dc7a8b0aaaa7272fac30514c1af372632db9091738f7d4502f8f2",
        "199f16a1f0d2cc439e75f747f51844788c58c2ec8a3d2241ffba68b0c21455cd",
    );
    const SPKI_1032_E65537: &str = concat!(
        "3081a0300d06092a864886f70d010101050003818e0030818a02818200900000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "000000000000000000000000000000000000000000000000000066668dc00000",
        "0000000000000000000000000000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000000000086a2f44d952f70203",
        "010001",
    );
    const SIG_1032_VALID: &str = concat!(
        "84935d90a18c2bae8f7da43b9dfd53e121735859ef97cf4e459720ae721832b9",
        "b92f3212b5332fc345a75dae1a6861e6f522a5764109f06ba13693c6c8a57f54",
        "4852a52dfc39a2485c37de4199281149d2a45cd099bac7767dd838414c0baeda",
        "b5cdcc74a7506bfcdd077ac94d62171405cb5a95187e5df6ea550a8f8130da1d",
        "a1",
    );

    #[test]
    fn rsa_verifies_valid_signatures_including_unaligned_modulus() {
        let digest: [u8; 32] = unhex(DIGEST_HEX).try_into().unwrap();
        assert_eq!(
            verify(&unhex(SPKI_1024_E65537), &unhex(SIG_1024_VALID), &digest),
            Some(())
        );
        assert_eq!(
            verify(&unhex(SPKI_2048_E3), &unhex(SIG_2048_E3_VALID), &digest),
            Some(())
        );
        assert_eq!(
            verify(&unhex(SPKI_1032_E65537), &unhex(SIG_1032_VALID), &digest),
            Some(())
        );
    }

    #[test]
    fn rsa_rejects_bleichenbacher_and_padding_forgeries() {
        let digest: [u8; 32] = unhex(DIGEST_HEX).try_into().unwrap();
        let key1024 = unhex(SPKI_1024_E65537);
        for bad_sig in [
            SIG_1024_SHORT_PAD,
            SIG_1024_TRAILING,
            SIG_1024_NO_NULL,
            SIG_1024_BAD_PAD,
        ] {
            assert_eq!(verify(&key1024, &unhex(bad_sig), &digest), None);
        }
        assert_eq!(
            verify(
                &unhex(SPKI_2048_E3),
                &unhex(SIG_2048_BLEICHENBACHER),
                &digest
            ),
            None
        );

        let mut flipped = unhex(SIG_1024_VALID);
        flipped[64] ^= 1;
        assert_eq!(verify(&key1024, &flipped, &digest), None);
        let mut wrong_digest = digest;
        wrong_digest[31] ^= 1;
        assert_eq!(
            verify(&key1024, &unhex(SIG_1024_VALID), &wrong_digest),
            None
        );
    }

    #[test]
    fn rsa_rejects_malformed_keys_exponents_moduli_and_signature_ranges() {
        let digest: [u8; 32] = unhex(DIGEST_HEX).try_into().unwrap();
        let mut key = unhex(SPKI_1024_E65537);
        let sig = unhex(SIG_1024_VALID);

        // Trailing garbage after SPKI.
        key.push(0);
        assert_eq!(verify(&key, &sig, &digest), None);

        // Signature >= modulus or wrong length.
        let valid_key = unhex(SPKI_1024_E65537);
        let (modulus, _) = public_key(&valid_key).unwrap();
        assert_eq!(verify(&valid_key, modulus, &digest), None);
        assert_eq!(verify(&valid_key, &sig[..127], &digest), None);

        // Bad exponents: 0, 1, 2, even, and >32-bit.
        let mut n = [0xFFu8; 128];
        n[0] = 0x80;
        for exp in [&[0u8][..], &[1], &[2], &[4], &[1, 0, 0, 0, 1]] {
            assert_eq!(verify(&build_spki(&n, exp), &sig, &digest), None);
        }

        // Undersized (127B), oversized (513B), and even moduli.
        assert_eq!(
            verify(&build_spki(&[0x81; 127], &[3]), &[1; 127], &digest),
            None
        );
        assert_eq!(
            verify(&build_spki(&[0x81; 513], &[3]), &[1; 513], &digest),
            None
        );
        n[127] &= !1;
        assert_eq!(verify(&build_spki(&n, &[3]), &sig, &digest), None);

        // Non-canonical DER length (0x81 with length < 128) and non-minimal INTEGER (0x00 0x01).
        let mut bad_len = &[0x30u8, 0x81, 0x05, 0, 0, 0, 0, 0][..];
        assert_eq!(tlv(&mut bad_len, 0x30), None);
        let mut bad_int = &[0x02u8, 0x02, 0x00, 0x01][..];
        assert_eq!(positive_integer(&mut bad_int), None);
    }
}
