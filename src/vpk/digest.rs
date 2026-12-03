//! Streaming MD5 (RFC 1321), SHA-256 (FIPS 180-4), and BLAKE3 for the VPK v2 footer.

struct Blocks {
    pending: [u8; 64],
    len: u64,
}

impl Blocks {
    fn new() -> Self {
        Self {
            pending: [0; 64],
            len: 0,
        }
    }

    fn update(&mut self, mut bytes: &[u8], mut compress: impl FnMut(&[u8; 64])) {
        let used = (self.len % 64) as usize;
        self.len = self.len.wrapping_add(bytes.len() as u64);
        if used != 0 {
            let take = bytes.len().min(64 - used);
            self.pending[used..used + take].copy_from_slice(&bytes[..take]);
            if used + take < 64 {
                return;
            }
            compress(&self.pending);
            bytes = &bytes[take..];
        }
        let (blocks, tail) = bytes.as_chunks();
        for block in blocks {
            compress(block);
        }
        self.pending[..tail.len()].copy_from_slice(tail);
    }

    fn finish(mut self, little_endian: bool, mut compress: impl FnMut(&[u8; 64])) {
        let bits = self.len.wrapping_mul(8);
        let encoded = if little_endian {
            bits.to_le_bytes()
        } else {
            bits.to_be_bytes()
        };
        let mut padding = [0; 64];
        padding[0] = 0x80;
        let used = (self.len % 64) as usize;
        let padding_len = (119 - used) % 64 + 1;
        self.update(&padding[..padding_len], &mut compress);
        self.update(&encoded, compress);
    }
}

pub(super) struct Md5 {
    blocks: Blocks,
    state: [u32; 4],
}

impl Md5 {
    pub(super) fn new() -> Self {
        Self {
            blocks: Blocks::new(),
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476],
        }
    }

    pub(super) fn hash(bytes: &[u8]) -> [u8; 16] {
        let mut digest = Self::new();
        digest.update(bytes);
        digest.finish()
    }

    pub(super) fn update(&mut self, bytes: &[u8]) {
        self.blocks
            .update(bytes, |block| md5_block(&mut self.state, block));
    }

    pub(super) fn finish(mut self) -> [u8; 16] {
        self.blocks
            .finish(true, |block| md5_block(&mut self.state, block));
        self.state
            .map(u32::to_le_bytes)
            .as_flattened()
            .try_into()
            .expect("four MD5 words")
    }
}

#[rustfmt::skip]
const MD5_CONSTANTS: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

fn md5_block(state: &mut [u32; 4], block: &[u8; 64]) {
    let words = std::array::from_fn(|i| u32::from_le_bytes(block.as_chunks::<4>().0[i]));
    let mut working = *state;
    md5_round::<0>(&mut working, &words);
    md5_round::<1>(&mut working, &words);
    md5_round::<2>(&mut working, &words);
    md5_round::<3>(&mut working, &words);
    for (state, word) in state.iter_mut().zip(working) {
        *state = state.wrapping_add(word);
    }
}

fn md5_round<const ROUND: usize>(state: &mut [u32; 4], words: &[u32; 16]) {
    const ROTATE: [[u32; 4]; 4] = [
        [7, 12, 17, 22],
        [5, 9, 14, 20],
        [4, 11, 16, 23],
        [6, 10, 15, 21],
    ];
    let [mut a, mut b, mut c, mut d] = *state;
    let constants = &MD5_CONSTANTS.as_chunks::<16>().0[ROUND];
    for (i, &constant) in constants.iter().enumerate() {
        let (function, word) = match ROUND {
            0 => ((b & c) | (!b & d), i),
            1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
            2 => (b ^ c ^ d, (3 * i + 5) % 16),
            _ => (c ^ (b | !d), (7 * i) % 16),
        };
        let sum = a
            .wrapping_add(function)
            .wrapping_add(constant)
            .wrapping_add(words[word]);
        (a, b, c, d) = (
            d,
            b.wrapping_add(sum.rotate_left(ROTATE[ROUND][i % 4])),
            b,
            c,
        );
    }
    *state = [a, b, c, d];
}

pub(super) struct Sha256 {
    blocks: Blocks,
    state: [u32; 8],
}

impl Sha256 {
    pub(super) fn new() -> Self {
        Self {
            blocks: Blocks::new(),
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
        }
    }

    pub(super) fn hash(bytes: &[u8]) -> [u8; 32] {
        let mut digest = Self::new();
        digest.update(bytes);
        digest.finish()
    }

    pub(super) fn update(&mut self, bytes: &[u8]) {
        self.blocks
            .update(bytes, |block| sha256_block(&mut self.state, block));
    }

    pub(super) fn finish(mut self) -> [u8; 32] {
        self.blocks
            .finish(false, |block| sha256_block(&mut self.state, block));
        self.state
            .map(u32::to_be_bytes)
            .as_flattened()
            .try_into()
            .expect("eight SHA-256 words")
    }
}

#[rustfmt::skip]
const SHA256_CONSTANTS: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_block(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut schedule = [0u32; 64];
    for (word, bytes) in schedule.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_be_bytes(*bytes);
    }
    for i in 16..64 {
        let a = schedule[i - 15];
        let b = schedule[i - 2];
        let sigma0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
        let sigma1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
        schedule[i] = schedule[i - 16]
            .wrapping_add(sigma0)
            .wrapping_add(schedule[i - 7])
            .wrapping_add(sigma1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for (word, constant) in schedule.into_iter().zip(SHA256_CONSTANTS) {
        let sigma1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let choose = (e & f) ^ (!e & g);
        let sum1 = h
            .wrapping_add(sigma1)
            .wrapping_add(choose)
            .wrapping_add(constant)
            .wrapping_add(word);
        let sigma0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let sum2 = sigma0.wrapping_add(majority);
        (a, b, c, d, e, f, g, h) = (
            sum1.wrapping_add(sum2),
            a,
            b,
            c,
            d.wrapping_add(sum1),
            e,
            f,
            g,
        );
    }
    for (state, word) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *state = state.wrapping_add(word);
    }
}

const BLAKE3_IV: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];
const BLAKE3_CHUNK_LEN: usize = 1024;
const BLAKE3_BLOCK_LEN: usize = 64;
const BLAKE3_CHUNK_START: u32 = 1 << 0;
const BLAKE3_CHUNK_END: u32 = 1 << 1;
const BLAKE3_PARENT: u32 = 1 << 2;
const BLAKE3_ROOT: u32 = 1 << 3;
const BLAKE3_MSG_PERMUTATION: [usize; 16] = [2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8];

#[inline]
fn blake3_g(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize, mx: u32, my: u32) {
    state[a] = state[a].wrapping_add(state[b]).wrapping_add(mx);
    state[d] = (state[d] ^ state[a]).rotate_right(16);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_right(12);
    state[a] = state[a].wrapping_add(state[b]).wrapping_add(my);
    state[d] = (state[d] ^ state[a]).rotate_right(8);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_right(7);
}

fn blake3_compress(
    cv: &[u32; 8],
    block_words: &[u32; 16],
    counter: u64,
    block_len: u32,
    flags: u32,
) -> [u32; 16] {
    let mut state = [
        cv[0],
        cv[1],
        cv[2],
        cv[3],
        cv[4],
        cv[5],
        cv[6],
        cv[7],
        BLAKE3_IV[0],
        BLAKE3_IV[1],
        BLAKE3_IV[2],
        BLAKE3_IV[3],
        counter as u32,
        (counter >> 32) as u32,
        block_len,
        flags,
    ];
    let mut m = *block_words;
    for round in 0..7 {
        blake3_g(&mut state, 0, 4, 8, 12, m[0], m[1]);
        blake3_g(&mut state, 1, 5, 9, 13, m[2], m[3]);
        blake3_g(&mut state, 2, 6, 10, 14, m[4], m[5]);
        blake3_g(&mut state, 3, 7, 11, 15, m[6], m[7]);
        blake3_g(&mut state, 0, 5, 10, 15, m[8], m[9]);
        blake3_g(&mut state, 1, 6, 11, 12, m[10], m[11]);
        blake3_g(&mut state, 2, 7, 8, 13, m[12], m[13]);
        blake3_g(&mut state, 3, 4, 9, 14, m[14], m[15]);
        if round < 6 {
            let prev = m;
            for (slot, &idx) in m.iter_mut().zip(&BLAKE3_MSG_PERMUTATION) {
                *slot = prev[idx];
            }
        }
    }
    for i in 0..8 {
        state[i] ^= state[i + 8];
        state[i + 8] ^= cv[i];
    }
    state
}

fn blake3_words(block: &[u8; BLAKE3_BLOCK_LEN]) -> [u32; 16] {
    let (chunks, _) = block.as_chunks::<4>();
    std::array::from_fn(|i| u32::from_le_bytes(chunks[i]))
}

fn first_8(words: [u32; 16]) -> [u32; 8] {
    std::array::from_fn(|i| words[i])
}

struct Blake3Output {
    input_cv: [u32; 8],
    block_words: [u32; 16],
    counter: u64,
    block_len: u32,
    flags: u32,
}

impl Blake3Output {
    fn chaining_value(&self) -> [u32; 8] {
        first_8(blake3_compress(
            &self.input_cv,
            &self.block_words,
            self.counter,
            self.block_len,
            self.flags,
        ))
    }

    fn root_bytes(&self) -> [u8; 32] {
        let words = first_8(blake3_compress(
            &self.input_cv,
            &self.block_words,
            0,
            self.block_len,
            self.flags | BLAKE3_ROOT,
        ));
        words
            .map(u32::to_le_bytes)
            .as_flattened()
            .try_into()
            .expect("eight BLAKE3 words")
    }
}

fn blake3_parent_output(left: [u32; 8], right: [u32; 8]) -> Blake3Output {
    let block_words = std::array::from_fn(|i| if i < 8 { left[i] } else { right[i - 8] });
    Blake3Output {
        input_cv: BLAKE3_IV,
        block_words,
        counter: 0,
        block_len: BLAKE3_BLOCK_LEN as u32,
        flags: BLAKE3_PARENT,
    }
}

struct Blake3ChunkState {
    cv: [u32; 8],
    chunk_counter: u64,
    block: [u8; BLAKE3_BLOCK_LEN],
    block_len: u8,
    blocks_compressed: u8,
}

impl Blake3ChunkState {
    fn new(chunk_counter: u64) -> Self {
        Self {
            cv: BLAKE3_IV,
            chunk_counter,
            block: [0; BLAKE3_BLOCK_LEN],
            block_len: 0,
            blocks_compressed: 0,
        }
    }

    fn len(&self) -> usize {
        BLAKE3_BLOCK_LEN * usize::from(self.blocks_compressed) + usize::from(self.block_len)
    }

    fn start_flag(&self) -> u32 {
        if self.blocks_compressed == 0 {
            BLAKE3_CHUNK_START
        } else {
            0
        }
    }

    fn update(&mut self, mut input: &[u8]) {
        while !input.is_empty() {
            if usize::from(self.block_len) == BLAKE3_BLOCK_LEN {
                let words = blake3_words(&self.block);
                self.cv = first_8(blake3_compress(
                    &self.cv,
                    &words,
                    self.chunk_counter,
                    BLAKE3_BLOCK_LEN as u32,
                    self.start_flag(),
                ));
                self.blocks_compressed += 1;
                self.block = [0; BLAKE3_BLOCK_LEN];
                self.block_len = 0;
            }
            let used = usize::from(self.block_len);
            let take = (BLAKE3_BLOCK_LEN - used).min(input.len());
            self.block[used..used + take].copy_from_slice(&input[..take]);
            self.block_len += take as u8;
            input = &input[take..];
        }
    }

    fn output(&self) -> Blake3Output {
        Blake3Output {
            input_cv: self.cv,
            block_words: blake3_words(&self.block),
            counter: self.chunk_counter,
            block_len: u32::from(self.block_len),
            flags: self.start_flag() | BLAKE3_CHUNK_END,
        }
    }
}

pub(super) struct Blake3 {
    chunk: Blake3ChunkState,
    cv_stack: [[u32; 8]; 54],
    cv_stack_len: usize,
}

impl Blake3 {
    pub(super) fn new() -> Self {
        Self {
            chunk: Blake3ChunkState::new(0),
            cv_stack: [[0; 8]; 54],
            cv_stack_len: 0,
        }
    }

    #[cfg(test)]
    pub(super) fn hash(bytes: &[u8]) -> [u8; 32] {
        let mut digest = Self::new();
        digest.update(bytes);
        digest.finish()
    }

    fn add_chunk_cv(&mut self, mut new_cv: [u32; 8], mut total_chunks: u64) {
        while total_chunks & 1 == 0 {
            self.cv_stack_len -= 1;
            new_cv =
                blake3_parent_output(self.cv_stack[self.cv_stack_len], new_cv).chaining_value();
            total_chunks >>= 1;
        }
        self.cv_stack[self.cv_stack_len] = new_cv;
        self.cv_stack_len += 1;
    }

    pub(super) fn update(&mut self, mut input: &[u8]) {
        while !input.is_empty() {
            if self.chunk.len() == BLAKE3_CHUNK_LEN {
                let chunk_cv = self.chunk.output().chaining_value();
                let total_chunks = self.chunk.chunk_counter + 1;
                self.add_chunk_cv(chunk_cv, total_chunks);
                self.chunk = Blake3ChunkState::new(total_chunks);
            }
            let take = (BLAKE3_CHUNK_LEN - self.chunk.len()).min(input.len());
            self.chunk.update(&input[..take]);
            input = &input[take..];
        }
    }

    pub(super) fn finish(self) -> [u8; 32] {
        let mut output = self.chunk.output();
        let mut remaining = self.cv_stack_len;
        while remaining > 0 {
            remaining -= 1;
            output = blake3_parent_output(self.cv_stack[remaining], output.chaining_value());
        }
        output.root_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex<const N: usize>(bytes: [u8; N]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn md5_matches_rfc_1321_vectors_and_streaming_boundaries() {
        for (input, expected) in [
            (&b""[..], "d41d8cd98f00b204e9800998ecf8427e"),
            (b"a", "0cc175b9c0f1b6a831c399e269772661"),
            (b"abc", "900150983cd24fb0d6963f7d28e17f72"),
            (b"message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                b"abcdefghijklmnopqrstuvwxyz",
                "c3fcd3d76192e4007dfb496cca67e13b",
            ),
            (
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                "d174ab98d277d9f5a5611c2c9f419d9f",
            ),
            (
                b"12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
        ] {
            assert_eq!(hex(Md5::hash(input)), expected);
            for chunk in [1, 7, 55, 56, 63, 64] {
                let mut stream = Md5::new();
                for part in input.chunks(chunk) {
                    stream.update(part);
                }
                assert_eq!(hex(stream.finish()), expected);
            }
        }
    }

    #[test]
    fn sha256_matches_fips_180_4_vectors_and_streaming_boundaries() {
        for (input, expected) in [
            (
                &b""[..],
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                b"abc",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
            (
                b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu",
                "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
            ),
        ] {
            assert_eq!(hex(Sha256::hash(input)), expected);
            for chunk in [1, 5, 55, 56, 63, 64] {
                let mut stream = Sha256::new();
                for part in input.chunks(chunk) {
                    stream.update(part);
                }
                assert_eq!(hex(stream.finish()), expected);
            }
        }
    }

    #[test]
    fn blake3_matches_official_vectors_and_streaming_boundaries() {
        assert_eq!(
            hex(Blake3::hash(b"abc")),
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
        for (len, expected) in [
            (
                0usize,
                "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
            ),
            (
                1,
                "2d3adedff11b61f14c886e35afa036736dcd87a74d27b5c1510225d0f592e213",
            ),
            (
                63,
                "e9bc37a594daad83be9470df7f7b3798297c3d834ce80ba85d6e207627b7db7b",
            ),
            (
                64,
                "4eed7141ea4a5cd4b788606bd23f46e212af9cacebacdc7d1f4c6dc7f2511b98",
            ),
            (
                65,
                "de1e5fa0be70df6d2be8fffd0e99ceaa8eb6e8c93a63f2d8d1c30ecb6b263dee",
            ),
            (
                1023,
                "10108970eeda3eb932baac1428c7a2163b0e924c9a9e25b35bba72b28f70bd11",
            ),
            (
                1024,
                "42214739f095a406f3fc83deb889744ac00df831c10daa55189b5d121c855af7",
            ),
            (
                1025,
                "d00278ae47eb27b34faecf67b4fe263f82d5412916c1ffd97c8cb7fb814b8444",
            ),
            (
                2048,
                "e776b6028c7cd22a4d0ba182a8bf62205d2ef576467e838ed6f2529b85fba24a",
            ),
            (
                2049,
                "5f4d72f40d7a5f82b15ca2b2e44b1de3c2ef86c426c95c1af0b6879522563030",
            ),
            (
                3072,
                "b98cb0ff3623be03326b373de6b9095218513e64f1ee2edd2525c7ad1e5cffd2",
            ),
            (
                10240,
                "dccc225642830d32489c56d1e65478fb790324dc9ebbcc0de9aaa64944e6fe7e",
            ),
        ] {
            let input: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            assert_eq!(hex(Blake3::hash(&input)), expected, "len={len}");
            for step in [1, 7, 63, 64, 65, 1023, 1024, 1025] {
                let mut stream = Blake3::new();
                for part in input.chunks(step) {
                    stream.update(part);
                }
                assert_eq!(hex(stream.finish()), expected, "len={len} step={step}");
            }
        }
    }
}
