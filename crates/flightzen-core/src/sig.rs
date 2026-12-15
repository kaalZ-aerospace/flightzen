//! Dictionary signatures — provenance for `.flightzen` files shipped to
//! ground systems.
//!
//! Ed25519 (RFC 8032) over the *canonical form* of the dictionary: what the
//! writer would emit, minus the `[signature]` table. The signature covers
//! semantics, not bytes — reformatting (`fmt`) keeps a signature valid,
//! editing any semantic content breaks it. Comments are not covered (they
//! never reach the model).
//!
//! Implemented here in plain `no_std` Rust — no dependencies, like the rest
//! of the crate. The scalar arithmetic favours obvious over fast (bit-by-bit
//! reduction), which is appropriate: signing happens once per release.

use crate::dict;
use crate::model::{Dictionary, Signature};
use alloc::vec::Vec;

// ---------------------------------------------------------------------------
// SHA-512

const K512: [u64; 80] = [
    0x428a2f98d728ae22,
    0x7137449123ef65cd,
    0xb5c0fbcfec4d3b2f,
    0xe9b5dba58189dbbc,
    0x3956c25bf348b538,
    0x59f111f1b605d019,
    0x923f82a4af194f9b,
    0xab1c5ed5da6d8118,
    0xd807aa98a3030242,
    0x12835b0145706fbe,
    0x243185be4ee4b28c,
    0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f,
    0x80deb1fe3b1696b1,
    0x9bdc06a725c71235,
    0xc19bf174cf692694,
    0xe49b69c19ef14ad2,
    0xefbe4786384f25e3,
    0x0fc19dc68b8cd5b5,
    0x240ca1cc77ac9c65,
    0x2de92c6f592b0275,
    0x4a7484aa6ea6e483,
    0x5cb0a9dcbd41fbd4,
    0x76f988da831153b5,
    0x983e5152ee66dfab,
    0xa831c66d2db43210,
    0xb00327c898fb213f,
    0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2,
    0xd5a79147930aa725,
    0x06ca6351e003826f,
    0x142929670a0e6e70,
    0x27b70a8546d22ffc,
    0x2e1b21385c26c926,
    0x4d2c6dfc5ac42aed,
    0x53380d139d95b3df,
    0x650a73548baf63de,
    0x766a0abb3c77b2a8,
    0x81c2c92e47edaee6,
    0x92722c851482353b,
    0xa2bfe8a14cf10364,
    0xa81a664bbc423001,
    0xc24b8b70d0f89791,
    0xc76c51a30654be30,
    0xd192e819d6ef5218,
    0xd69906245565a910,
    0xf40e35855771202a,
    0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8,
    0x1e376c085141ab53,
    0x2748774cdf8eeb99,
    0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63,
    0x4ed8aa4ae3418acb,
    0x5b9cca4f7763e373,
    0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc,
    0x78a5636f43172f60,
    0x84c87814a1f0ab72,
    0x8cc702081a6439ec,
    0x90befffa23631e28,
    0xa4506cebde82bde9,
    0xbef9a3f7b2c67915,
    0xc67178f2e372532b,
    0xca273eceea26619c,
    0xd186b8c721c0c207,
    0xeada7dd6cde0eb1e,
    0xf57d4f7fee6ed178,
    0x06f067aa72176fba,
    0x0a637dc5a2c898a6,
    0x113f9804bef90dae,
    0x1b710b35131c471b,
    0x28db77f523047d84,
    0x32caab7b40c72493,
    0x3c9ebe0a15c9bebc,
    0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6,
    0x597f299cfc657e2a,
    0x5fcb6fab3ad6faec,
    0x6c44198c4a475817,
];

fn sha512(data: &[u8]) -> [u8; 64] {
    let mut h: [u64; 8] = [
        0x6a09e667f3bcc908,
        0xbb67ae8584caa73b,
        0x3c6ef372fe94f82b,
        0xa54ff53a5f1d36f1,
        0x510e527fade682d1,
        0x9b05688c2b3e6c1f,
        0x1f83d9abfb41bd6b,
        0x5be0cd19137e2179,
    ];
    let mut w = [0u64; 80];
    let bitlen = (data.len() as u128) * 8;

    let mut block = |chunk: &[u8], h: &mut [u64; 8]| {
        for i in 0..16 {
            w[i] = u64::from_be_bytes(chunk[i * 8..i * 8 + 8].try_into().unwrap());
        }
        for i in 16..80 {
            let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
            let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..80 {
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K512[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    };

    let (chunks, rem) = data.as_chunks::<128>();
    for c in chunks {
        block(c, &mut h);
    }
    let mut tail = [0u8; 256];
    tail[..rem.len()].copy_from_slice(rem);
    tail[rem.len()] = 0x80;
    let tail_blocks = if rem.len() < 112 { 1 } else { 2 };
    tail[tail_blocks * 128 - 16..tail_blocks * 128].copy_from_slice(&bitlen.to_be_bytes());
    for i in 0..tail_blocks {
        block(&tail[i * 128..i * 128 + 128], &mut h);
    }

    let mut out = [0u8; 64];
    for (i, x) in h.iter().enumerate() {
        out[i * 8..i * 8 + 8].copy_from_slice(&x.to_be_bytes());
    }
    out
}

// ---------------------------------------------------------------------------
// Field arithmetic mod p = 2^255 - 19, radix 2^51 (five u64 limbs; products
// land in u128).

const MASK51: u64 = (1 << 51) - 1;
type Fe = [u64; 5];

fn fe_add(a: &Fe, b: &Fe) -> Fe {
    let mut r = [0u64; 5];
    for i in 0..5 {
        r[i] = a[i] + b[i];
    }
    fe_carry(&mut r);
    r
}

/// a + 2p - b: limbs stay positive while inputs are < 2^52.
fn fe_sub(a: &Fe, b: &Fe) -> Fe {
    const TWO_P: Fe = [
        0xFFFFFFFFFFFDA, // 2*(2^51 - 19)
        0xFFFFFFFFFFFFE,
        0xFFFFFFFFFFFFE,
        0xFFFFFFFFFFFFE,
        0xFFFFFFFFFFFFE,
    ];
    let mut r = [0u64; 5];
    for i in 0..5 {
        r[i] = (a[i] + TWO_P[i]) - b[i];
    }
    fe_carry(&mut r);
    r
}

fn fe_mul(a: &Fe, b: &Fe) -> Fe {
    let mut c = [0u128; 5];
    for i in 0..5 {
        for j in 0..=i {
            c[i] += a[j] as u128 * b[i - j] as u128;
        }
        for j in (i + 1)..5 {
            // a[j]*b[i-j+5]: 2^255 ≡ 19 (mod p)
            c[i] += a[j] as u128 * b[i + 5 - j] as u128 * 19;
        }
    }
    let mut r = [0u64; 5];
    let mut carry = 0u128;
    for i in 0..5 {
        c[i] += carry;
        r[i] = c[i] as u64 & MASK51;
        carry = c[i] >> 51;
    }
    r[0] += carry as u64 * 19;
    let c0 = r[0] >> 51;
    r[0] &= MASK51;
    r[1] += c0;
    r
}

fn fe_sqr(a: &Fe) -> Fe {
    fe_mul(a, a)
}

fn fe_carry(r: &mut Fe) {
    for i in 0..4 {
        let c = r[i] >> 51;
        r[i] &= MASK51;
        r[i + 1] += c;
    }
    let c = r[4] >> 51;
    r[4] &= MASK51;
    r[0] += c * 19;
    let c = r[0] >> 51;
    r[0] &= MASK51;
    r[1] += c;
}

fn fe_pow(a: &Fe, e: &[u64; 4]) -> Fe {
    let mut r = [1, 0, 0, 0, 0];
    for bit in (0..256).rev() {
        r = fe_sqr(&r);
        if (e[bit / 64] >> (bit % 64)) & 1 == 1 {
            r = fe_mul(&r, a);
        }
    }
    r
}

fn fe_inv(a: &Fe) -> Fe {
    // p - 2 = 2^255 - 21
    fe_pow(
        a,
        &[
            0xFFFFFFFFFFFFFFEB,
            0xFFFFFFFFFFFFFFFF,
            0xFFFFFFFFFFFFFFFF,
            0x7FFFFFFFFFFFFFFF,
        ],
    )
}

fn fe_eq(a: &Fe, b: &Fe) -> bool {
    fe_to_bytes(a) == fe_to_bytes(b)
}

fn fe_from_bytes(b: &[u8; 32]) -> Fe {
    // little-endian bits 0..255 into five 51-bit limbs (top bit ignored by
    // callers that need y < p — they re-encode and compare)
    let mut r = [0u64; 5];
    for (i, ri) in r.iter_mut().enumerate() {
        let mut v = 0u64;
        for j in 0..51 {
            let k = i * 51 + j;
            if k < 256 {
                v |= (((b[k / 8] >> (k % 8)) & 1) as u64) << j;
            }
        }
        *ri = v;
    }
    r
}

fn fe_to_bytes(a: &Fe) -> [u8; 32] {
    let mut r = *a;
    fe_carry(&mut r);
    fe_carry(&mut r);
    // r < 2p now; conditionally subtract p
    const P: Fe = [
        0x7FFFFFFFFFFED,
        0x7FFFFFFFFFFFF,
        0x7FFFFFFFFFFFF,
        0x7FFFFFFFFFFFF,
        0x7FFFFFFFFFFFF,
    ];
    let mut s = [0u64; 5];
    let mut borrow = 0i64;
    for i in 0..5 {
        let t = r[i] as i64 - P[i] as i64 - borrow;
        if t < 0 {
            s[i] = (t + (1i64 << 51)) as u64;
            borrow = 1;
        } else {
            s[i] = t as u64;
            borrow = 0;
        }
    }
    if borrow == 0 {
        r = s;
    }
    let mut out = [0u8; 32];
    for (i, ri) in r.iter().enumerate() {
        for j in 0..51 {
            let bit = (ri >> j) & 1;
            let k = i * 51 + j;
            out[k / 8] |= (bit as u8) << (k % 8);
        }
    }
    out
}

/// Field constants for the curve, computed once per operation rather than
/// hard-coded limb patterns (correctness over cache-ability).
struct Cur {
    d: Fe,
    d2: Fe,
    sqrtm1: Fe,
    base: Pt,
}

fn curve() -> Cur {
    // d = -121665/121666 mod p: (p - 121665) · 121666⁻¹
    let mut a: Fe = [
        0x7FFFFFFFFFFED,
        0x7FFFFFFFFFFFF,
        0x7FFFFFFFFFFFF,
        0x7FFFFFFFFFFFF,
        0x7FFFFFFFFFFFF,
    ];
    a[0] -= 121665;
    let b: Fe = [121666, 0, 0, 0, 0];
    let d = fe_mul(&a, &fe_inv(&b));
    let d2 = fe_add(&d, &d);
    // sqrt(-1) = 2^((p-1)/4), exponent 2^253 - 5
    let two: Fe = [2, 0, 0, 0, 0];
    let sqrtm1 = fe_pow(
        &two,
        &[
            0xFFFFFFFFFFFFFFFB,
            0xFFFFFFFFFFFFFFFF,
            0xFFFFFFFFFFFFFFFF,
            0x1FFFFFFFFFFFFFFF,
        ],
    );
    // base point: y = 4/5, x positive-even; its canonical encoding is
    // 0x58 followed by 0x66 — decode it for a checked B
    let mut bb = [0x66u8; 32];
    bb[0] = 0x58;
    let base = pt_decode_with(&bb, d, sqrtm1).expect("base point");
    Cur {
        d,
        d2,
        sqrtm1,
        base,
    }
}

// ---------------------------------------------------------------------------
// Scalar arithmetic mod L = 2^252 + 27742317777372353535851937790883648493.
// Bit-by-bit — obviously correct; this runs a handful of times per signature.

const L: [u64; 4] = [
    0x5812631A5CF5D3ED,
    0x14DEF9DEA2F79CD6,
    0x0000000000000000,
    0x1000000000000000,
];

fn scal_geq(a: &[u64; 4], b: &[u64; 4]) -> bool {
    for i in (0..4).rev() {
        if a[i] != b[i] {
            return a[i] > b[i];
        }
    }
    true
}

fn scal_sub(a: &[u64; 4], b: &[u64; 4]) -> [u64; 4] {
    let mut r = [0u64; 4];
    let mut borrow = 0u128;
    for i in 0..4 {
        let t = a[i] as u128 + (1u128 << 64) - b[i] as u128 - borrow;
        r[i] = t as u64;
        borrow = if t >= (1u128 << 64) { 0 } else { 1 };
    }
    r
}

fn scal_add_mod(a: &[u64; 4], b: &[u64; 4]) -> [u64; 4] {
    // a, b < L → a + b < 2L < 2^254; a top carry bit means "add 2^256",
    // and 2^256 ≡ 2^256 - L < L needs care — subtract once if a carry came
    // out or r ≥ L, then once more defensively
    let mut r = [0u64; 4];
    let mut carry = 0u128;
    for i in 0..4 {
        let t = a[i] as u128 + b[i] as u128 + carry;
        r[i] = t as u64;
        carry = t >> 64;
    }
    for _ in 0..2 {
        if carry == 1 || scal_geq(&r, &L) {
            r = scal_sub(&r, &L);
            carry = 0;
        }
    }
    r
}

/// a*b + c mod L, all operands already < L.
fn scal_muladd(a: &[u64; 4], b: &[u64; 4], c: &[u64; 4]) -> [u64; 4] {
    let mut acc = [0u64; 4];
    for i in (0..256).rev() {
        acc = scal_add_mod(&acc, &acc);
        if (b[i / 64] >> (i % 64)) & 1 == 1 {
            acc = scal_add_mod(&acc, a);
        }
    }
    scal_add_mod(&acc, c)
}

/// Reduce a 512-bit little-endian integer mod L.
fn scal_reduce512(x: &[u8; 64]) -> [u64; 4] {
    let mut acc = [0u64; 4];
    let one = [1u64, 0, 0, 0];
    for i in (0..512).rev() {
        acc = scal_add_mod(&acc, &acc);
        if (x[i / 8] >> (i % 8)) & 1 == 1 {
            acc = scal_add_mod(&acc, &one);
        }
    }
    acc
}

fn scal_to_bytes(s: &[u64; 4]) -> [u8; 32] {
    let mut out = [0u8; 32];
    for i in 0..4 {
        out[i * 8..i * 8 + 8].copy_from_slice(&s[i].to_le_bytes());
    }
    out
}

fn scal_from_bytes_clamped(first32: &[u8]) -> [u64; 4] {
    let mut b = [0u8; 32];
    b.copy_from_slice(first32);
    b[0] &= 248;
    b[31] &= 127;
    b[31] |= 64;
    let mut s = [0u64; 4];
    for i in 0..4 {
        s[i] = u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
    }
    s
}

/// Little-endian bytes → scalar, when the value is < L.
fn scal_from_bytes(b: &[u8; 32]) -> Option<[u64; 4]> {
    let mut s = [0u64; 4];
    for i in 0..4 {
        s[i] = u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
    }
    if scal_geq(&s, &L) {
        None
    } else {
        Some(s)
    }
}

// ---------------------------------------------------------------------------
// Edwards25519 points, extended coordinates (X:Y:Z:T).

#[derive(Clone)]
struct Pt {
    x: Fe,
    y: Fe,
    z: Fe,
    t: Fe,
}

fn pt(x: Fe, y: Fe) -> Pt {
    Pt {
        t: fe_mul(&x, &y),
        x,
        y,
        z: [1, 0, 0, 0, 0],
    }
}

/// Complete addition (add-2008-hwcd, a = -1) — valid for doubling too.
fn pt_add(p: &Pt, q: &Pt, d2: &Fe) -> Pt {
    let a = fe_mul(&fe_sub(&p.y, &p.x), &fe_sub(&q.y, &q.x));
    let b = fe_mul(&fe_add(&p.y, &p.x), &fe_add(&q.y, &q.x));
    let c = fe_mul(&fe_mul(&p.t, &q.t), d2);
    let zz = fe_add(&p.z, &p.z);
    let d = fe_mul(&zz, &q.z);
    let e = fe_sub(&b, &a);
    let f = fe_sub(&d, &c);
    let g = fe_add(&d, &c);
    let h = fe_add(&b, &a);
    Pt {
        x: fe_mul(&e, &f),
        y: fe_mul(&g, &h),
        t: fe_mul(&e, &h),
        z: fe_mul(&f, &g),
    }
}

fn pt_mul(p: &Pt, s: &[u64; 4], d2: &Fe) -> Pt {
    let mut q = Pt {
        x: [0; 5],
        y: [1, 0, 0, 0, 0],
        z: [1, 0, 0, 0, 0],
        t: [0; 5],
    };
    for i in (0..256).rev() {
        q = pt_add(&q, &q, d2);
        if (s[i / 64] >> (i % 64)) & 1 == 1 {
            q = pt_add(&q, p, d2);
        }
    }
    q
}

fn pt_encode(p: &Pt) -> [u8; 32] {
    let iz = fe_inv(&p.z);
    let x = fe_mul(&p.x, &iz);
    let y = fe_mul(&p.y, &iz);
    let mut out = fe_to_bytes(&y);
    if fe_to_bytes(&x)[0] & 1 == 1 {
        out[31] |= 0x80;
    }
    out
}

/// RFC 8032 point decompression: y plus the sign bit of x.
fn pt_decode_with(b: &[u8; 32], d: Fe, sqrtm1: Fe) -> Option<Pt> {
    let sign = b[31] >> 7;
    let mut yb = *b;
    yb[31] &= 0x7F;
    let y = fe_from_bytes(&yb);
    if fe_to_bytes(&y) != yb {
        return None; // y >= p
    }
    let one: Fe = [1, 0, 0, 0, 0];
    let yy = fe_sqr(&y);
    let u = fe_sub(&yy, &one); // y² - 1
    let v = fe_add(&fe_mul(&yy, &d), &one); // d y² + 1
                                            // x = u v^3 (u v^7)^((p-5)/8)
    let v3 = fe_mul(&fe_sqr(&v), &v);
    let v7 = fe_mul(&fe_sqr(&v3), &v);
    let mut x = fe_mul(&u, &v3);
    x = fe_mul(
        &x,
        &fe_pow(
            &fe_mul(&u, &v7),
            &[
                0xFFFFFFFFFFFFFFFD,
                0xFFFFFFFFFFFFFFFF,
                0xFFFFFFFFFFFFFFFF,
                0x0FFFFFFFFFFFFFFF,
            ],
        ),
    );
    let vx2 = fe_mul(&v, &fe_sqr(&x));
    if fe_eq(&vx2, &fe_sub(&[0; 5], &u)) {
        x = fe_mul(&x, &sqrtm1);
    } else if !fe_eq(&vx2, &u) {
        return None;
    }
    let vx2 = fe_mul(&v, &fe_sqr(&x));
    if !fe_eq(&vx2, &u) {
        return None;
    }
    let xb = fe_to_bytes(&x);
    if xb[0] & 1 != sign {
        x = fe_sub(&[0; 5], &x);
    }
    if fe_to_bytes(&x) == [0; 32] && sign == 1 {
        return None;
    }
    Some(pt(x, y))
}

// ---------------------------------------------------------------------------
// Ed25519 API

/// `(public key, clamped private scalar)` from a 32-byte seed.
pub fn keypair(seed: &[u8; 32]) -> ([u8; 32], [u64; 4]) {
    let h = sha512(seed);
    let a = scal_from_bytes_clamped(&h[..32]);
    let c = curve();
    let pk = pt_encode(&pt_mul(&c.base, &a, &c.d2));
    (pk, a)
}

/// Sign `msg` with the 32-byte seed. Returns `R || s`.
pub fn sign(msg: &[u8], seed: &[u8; 32]) -> [u8; 64] {
    let h = sha512(seed);
    let a = scal_from_bytes_clamped(&h[..32]);
    let c = curve();
    let pk = pt_encode(&pt_mul(&c.base, &a, &c.d2));

    let mut buf = Vec::with_capacity(32 + msg.len());
    buf.extend_from_slice(&h[32..]);
    buf.extend_from_slice(msg);
    let r = scal_reduce512(&sha512(&buf));
    let rb = pt_encode(&pt_mul(&c.base, &r, &c.d2));

    let mut buf = Vec::with_capacity(64 + msg.len());
    buf.extend_from_slice(&rb);
    buf.extend_from_slice(&pk);
    buf.extend_from_slice(msg);
    let k = scal_reduce512(&sha512(&buf));
    let s = scal_muladd(&k, &a, &r);

    let mut out = [0u8; 64];
    out[..32].copy_from_slice(&rb);
    out[32..].copy_from_slice(&scal_to_bytes(&s));
    out
}

/// Verify `sig` on `msg` under `pk`: sB == R + H(R||A||M)·A.
pub fn verify(msg: &[u8], sig: &[u8; 64], pk: &[u8; 32]) -> bool {
    let c = curve();
    let Some(a) = pt_decode_with(pk, c.d, c.sqrtm1) else {
        return false;
    };
    let Some(s) = scal_from_bytes(&sig[32..64].try_into().unwrap()) else {
        return false;
    };
    let Some(r_pt) = pt_decode_with(&sig[..32].try_into().unwrap(), c.d, c.sqrtm1) else {
        return false;
    };
    let mut buf = Vec::with_capacity(64 + msg.len());
    buf.extend_from_slice(&sig[..32]);
    buf.extend_from_slice(pk);
    buf.extend_from_slice(msg);
    let k = scal_reduce512(&sha512(&buf));
    let lhs = pt_mul(&c.base, &s, &c.d2);
    let rhs = pt_add(&r_pt, &pt_mul(&a, &k, &c.d2), &c.d2);
    pt_encode(&lhs) == pt_encode(&rhs)
}

// ---------------------------------------------------------------------------
// Dictionary-level API

/// The signed payload: the dictionary exactly as the writer emits it,
/// without its `[signature]` table.
fn canonical(d: &Dictionary) -> Vec<u8> {
    let mut c = d.clone();
    c.signature = None;
    dict::to_string(&c).into_bytes()
}

/// Sign `d` in place with the 32-byte seed; sets `signature` (signer =
/// the seed's public key).
pub fn sign_dictionary(d: &mut Dictionary, seed: &[u8; 32]) {
    let (pk, _) = keypair(seed);
    let value = sign(&canonical(d), seed);
    d.signature = Some(Signature { signer: pk, value });
}

/// Verify the embedded signature. `Ok(signer)` when valid.
pub fn verify_dictionary(d: &Dictionary) -> Result<[u8; 32], &'static str> {
    let Some(s) = &d.signature else {
        return Err("dictionary carries no [signature] table");
    };
    if verify(&canonical(d), &s.value, &s.signer) {
        Ok(s.signer)
    } else {
        Err("signature does not verify — the dictionary was edited after signing")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict;
    use alloc::format;
    use alloc::string::ToString as _;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn sha512_abc() {
        // FIPS 180-4 known answer
        assert_eq!(
            crate::hex::encode(&sha512(b"abc")),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2\
             192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
    }

    #[test]
    fn rfc8032_vector_1() {
        // RFC 8032 §7.1 TEST 1 — empty message
        let seed: [u8; 32] =
            unhex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
                .try_into()
                .unwrap();
        let (pk, _) = keypair(&seed);
        assert_eq!(
            crate::hex::encode(&pk),
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
        );
        let sig = sign(b"", &seed);
        assert_eq!(
            crate::hex::encode(&sig),
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e0652249015\
             55fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
        );
        assert!(verify(b"", &sig, &pk));
        assert!(!verify(b"x", &sig, &pk));
    }

    #[test]
    fn rfc8032_vector_2() {
        // RFC 8032 §7.1 TEST 2 — one-octet message
        let seed: [u8; 32] =
            unhex("4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb")
                .try_into()
                .unwrap();
        let (pk, _) = keypair(&seed);
        assert_eq!(
            crate::hex::encode(&pk),
            "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"
        );
        let sig = sign(b"\x72", &seed);
        assert_eq!(
            crate::hex::encode(&sig),
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da\
             085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"
        );
        assert!(verify(b"\x72", &sig, &pk));
    }

    #[test]
    fn sign_and_verify_roundtrip() {
        let seed = [7u8; 32];
        let (pk, _) = keypair(&seed);
        let sig = sign(b"a dictionary", &seed);
        assert!(verify(b"a dictionary", &sig, &pk));
        let mut tampered = sig;
        tampered[10] ^= 1;
        assert!(!verify(b"a dictionary", &tampered, &pk));
    }

    const DICT: &str = "\
[mission]
name = \"SIG\"
version = \"1.0.0\"
endianness = \"big\"

[[packet]]
name = \"P\"
apid = 1

  [[packet.field]]
  name = \"a\"
  offset_bits = 0
  type = \"u8\"
";

    #[test]
    fn dictionary_signature_roundtrip() {
        let mut d = dict::from_str(DICT).unwrap();
        let seed = [9u8; 32];
        sign_dictionary(&mut d, &seed);
        let signer = verify_dictionary(&d).unwrap();
        let (pk, _) = keypair(&seed);
        assert_eq!(signer, pk);

        // the written form carries [signature] and re-verifies on parse
        let text = dict::to_string(&d);
        assert!(text.contains("[signature]"));
        assert!(text.contains(&crate::hex::encode(&pk)));
        let again = dict::from_str(&text).unwrap();
        assert_eq!(verify_dictionary(&again).unwrap(), pk);
    }

    #[test]
    fn signature_covers_semantics_not_formatting() {
        let mut d = dict::from_str(DICT).unwrap();
        sign_dictionary(&mut d, &[9u8; 32]);
        // a comment added to the signed text does not break the signature
        let with_comment = format!("# signed by ops\n{}", dict::to_string(&d));
        let again = dict::from_str(&with_comment).unwrap();
        assert!(verify_dictionary(&again).is_ok());
        // a semantic edit does
        let edited = with_comment.replace("type = \"u8\"", "type = \"u16\"");
        let again = dict::from_str(&edited).unwrap();
        assert!(verify_dictionary(&again).is_err());
    }

    #[test]
    fn compose_drops_signatures() {
        let mut d = dict::from_str(DICT).unwrap();
        sign_dictionary(&mut d, &[9u8; 32]);
        let text = dict::to_string(&d);
        let merged = dict::compose(&text, "a.flightzen", &mut |_| {
            Err("no imports expected".to_string())
        })
        .unwrap();
        assert!(merged.signature.is_none());
    }
}
