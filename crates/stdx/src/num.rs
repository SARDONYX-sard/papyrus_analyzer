//! Conversions of numbers which never lose a value silently: what does not fit
//! becomes the nearest value that does, or the function says what it does.

/// `n` as an index; what does not fit is past the end of everything.
#[inline]
pub fn to_usize(n: impl TryInto<usize>) -> usize {
    n.try_into().unwrap_or(usize::MAX)
}

/// `n`, or `u32::MAX` if it does not fit.
#[inline]
pub fn to_u32(n: impl TryInto<u32>) -> u32 {
    n.try_into().unwrap_or(u32::MAX)
}

/// `n`, or `u16::MAX` if it does not fit.
#[inline]
pub fn to_u16(n: impl TryInto<u16>) -> u16 {
    n.try_into().unwrap_or(u16::MAX)
}

/// `n`, or `u8::MAX` if it does not fit.
#[inline]
pub fn to_u8(n: impl TryInto<u8>) -> u8 {
    n.try_into().unwrap_or(u8::MAX)
}

/// `n`, or `u64::MAX` if it does not fit.
#[inline]
pub fn to_u64(n: impl TryInto<u64>) -> u64 {
    n.try_into().unwrap_or(u64::MAX)
}

/// `n`, or `i64::MAX` if it does not fit.
#[inline]
pub fn to_i64(n: impl TryInto<i64>) -> i64 {
    n.try_into().unwrap_or(i64::MAX)
}

/// The length or position `n`, or `i32::MAX` if it does not fit.
#[inline]
pub fn to_i32(n: usize) -> i32 {
    n.try_into().unwrap_or(i32::MAX)
}

/// The low 32 bits of `n`, as the integers of the game wrap.
#[inline]
pub fn wrap_i32(n: i64) -> i32 {
    let [a, b, c, d, ..] = n.to_le_bytes();
    i32::from_le_bytes([a, b, c, d])
}

/// `n` without its fraction; the nearest integer when out of range, 0 for NaN.
#[inline]
#[expect(clippy::as_conversions, reason = "the only conversion of the language: it saturates")]
pub fn f32_to_i32(n: f32) -> i32 {
    n as i32
}

/// The `f32` nearest to `n`.
#[inline]
#[expect(clippy::as_conversions, reason = "the only conversion of the language: it rounds")]
pub fn i32_to_f32(n: i32) -> f32 {
    n as f32
}

/// The `f64` nearest to `n`, for ratios and sizes shown to the user.
#[inline]
#[expect(clippy::as_conversions, reason = "the only conversion of the language: it rounds")]
pub fn u64_to_f64(n: u64) -> f64 {
    n as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions() {
        assert_eq!((to_u32(7_usize), to_u32(u64::MAX), to_u8(300)), (7, u32::MAX, u8::MAX));
        assert_eq!((to_usize(5_u32), to_u16(70_000), to_i32(usize::MAX)), (5, u16::MAX, i32::MAX));
        assert_eq!((wrap_i32(-1), wrap_i32(0xFFFF_FFFF), wrap_i32(1 << 32)), (-1, -1, 0));
        assert_eq!(
            (f32_to_i32(-1.9), f32_to_i32(f32::INFINITY), f32_to_i32(f32::NAN)),
            (-1, i32::MAX, 0)
        );
    }
}
