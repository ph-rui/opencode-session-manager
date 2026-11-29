//! CSRF 令牌：32 字节随机数的 64 位小写十六进制，比较时逐字节常量时间。

/// 生成新令牌。随机源失败时退回时间与计数器混合值，仍保证 64 位十六进制，
/// 但此时不具密码学强度（getrandom 失败通常意味着系统随机源不可用）。
pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    if getrandom::fill(&mut bytes).is_err() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id() as u128;
        let mixed = now ^ (pid << 64);
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = ((mixed >> ((i % 16) * 8)) as u8) ^ (i as u8).wrapping_mul(31);
        }
    }
    let mut out = String::with_capacity(64);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// 校验 cookie 与表单字段是否一致。空值一律视为不合法。
pub fn valid(cookie: Option<&str>, field: &str) -> bool {
    let Some(cookie) = cookie else {
        return false;
    };
    let a = cookie.as_bytes();
    let b = field.as_bytes();
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_64_hex_and_unique() {
        let a = new_token();
        let b = new_token();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn valid_requires_exact_match() {
        let t = new_token();
        assert!(valid(Some(&t), &t));
        assert!(!valid(None, &t));
        assert!(!valid(Some(&t), ""));
        assert!(!valid(Some(&t), &t[..63]));
    }
}
