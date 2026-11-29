//! 来源地址白名单。默认只放行回环；OCS_ALLOW 显式列出网段。
//!
//! 语义与 server.js 完全一致：空配置 = 不限制；配了东西却一条都解析不出来 = 一律拒绝
//! （一个错字不能把这道防线悄悄变成摆设）。

use std::net::IpAddr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub addr: IpAddr,
    pub bits: u8,
}

impl Rule {
    fn max_bits(addr: &IpAddr) -> u8 {
        match addr {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        }
    }

    pub fn matches(&self, addr: IpAddr) -> bool {
        let a = to_bytes(addr);
        let b = to_bytes(self.addr);
        if a.len() != b.len() {
            return false;
        }
        let whole = (self.bits / 8) as usize;
        let rest = self.bits % 8;
        if a[..whole] != b[..whole] {
            return false;
        }
        if rest != 0 {
            let mask = 0xffu8 << (8 - rest);
            if (a[whole] & mask) != (b[whole] & mask) {
                return false;
            }
        }
        true
    }
}

fn to_bytes(addr: IpAddr) -> Vec<u8> {
    match addr {
        IpAddr::V4(v4) => v4.octets().to_vec(),
        IpAddr::V6(v6) => v6.octets().to_vec(),
    }
}

/// "1.2.3.4" / "::1" / "::ffff:1.2.3.4" → 地址；非法返回 None。
/// IPv6 zone id（fe80::1%eth0）先截掉，与 Node 版一致。
pub fn parse_ip(input: &str) -> Option<IpAddr> {
    let s = input.trim();
    let s = match s.find('%') {
        Some(i) => &s[..i],
        None => s,
    };
    if s.is_empty() {
        return None;
    }
    // ":::" 之类不宽松地当成 "::"：一个错字不该放大成全放行。
    if s.contains(":::") {
        return None;
    }
    s.parse::<IpAddr>().ok()
}

/// ::ffff:1.2.3.4 → 1.2.3.4；其它原样。
pub fn unmap_ipv4(addr: IpAddr) -> IpAddr {
    match addr {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => addr,
        },
        _ => addr,
    }
}

/// "192.0.2.0/24" → 规则；不写 /nn 时按整地址算。
pub fn parse_rule(text: &str) -> Option<Rule> {
    let raw = text.trim();
    if raw.is_empty() {
        return None;
    }
    let (ip_part, bits_part) = match raw.rfind('/') {
        Some(i) => (&raw[..i], Some(&raw[i + 1..])),
        None => (raw, None),
    };
    let addr = parse_ip(ip_part)?;
    let max = Rule::max_bits(&addr);
    let bits = match bits_part {
        None => max,
        Some(b) => {
            if b.is_empty() || b.len() > 3 || !b.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let n: u16 = b.parse().ok()?;
            if n > max as u16 {
                return None;
            }
            n as u8
        }
    };
    Some(Rule { addr, bits })
}

#[derive(Debug, Clone)]
pub struct AllowList {
    pub spec: String,
    pub entries: usize,
    pub rules: Vec<Rule>,
}

impl AllowList {
    pub fn from_spec(spec: &str) -> Self {
        let parts: Vec<&str> = spec
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        let rules: Vec<Rule> = parts.iter().filter_map(|s| parse_rule(s)).collect();
        AllowList {
            spec: spec.to_string(),
            entries: parts.len(),
            rules,
        }
    }

    /// 配了东西却一条规则都没有 —— 属于配错，此时一律拒绝。
    pub fn broken(&self) -> bool {
        self.entries > 0 && self.rules.is_empty()
    }

    pub fn allowed(&self, addr: Option<IpAddr>) -> bool {
        if self.rules.is_empty() {
            return self.entries == 0;
        }
        let Some(a) = addr else { return false };
        let a = unmap_ipv4(a);
        self.rules.iter().any(|r| r.matches(a))
    }

    pub fn status_text(&self) -> String {
        if self.broken() {
            return format!("配置无效,一律拒绝(检查 OCS_ALLOW={})", self.spec);
        }
        if self.rules.is_empty() {
            return "不限制(OCS_ALLOW 为空)".to_string();
        }
        self.spec.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_ALLOW;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn default_allows_loopback_only() {
        let a = AllowList::from_spec(DEFAULT_ALLOW);
        assert!(a.allowed(Some(ip("127.0.0.1"))));
        assert!(a.allowed(Some(ip("127.10.0.9"))));
        assert!(a.allowed(Some(ip("::1"))));
        assert!(!a.allowed(Some(ip("192.168.1.20"))));
        assert!(!a.allowed(None));
    }

    #[test]
    fn v4_mapped_v6_is_unmapped_before_matching() {
        let a = AllowList::from_spec("192.168.1.0/24");
        assert!(a.allowed(Some(ip("::ffff:192.168.1.20"))));
        assert!(!a.allowed(Some(ip("::ffff:192.168.2.20"))));
    }

    #[test]
    fn single_address_means_full_prefix() {
        let a = AllowList::from_spec("10.1.2.3");
        assert!(a.allowed(Some(ip("10.1.2.3"))));
        assert!(!a.allowed(Some(ip("10.1.2.4"))));
    }

    #[test]
    fn empty_spec_allows_everything() {
        let a = AllowList::from_spec("  ,  ");
        assert!(a.allowed(Some(ip("8.8.8.8"))));
        assert!(!a.broken());
    }

    #[test]
    fn typo_denies_everything() {
        let a = AllowList::from_spec("192.168.1.0/33");
        assert!(a.broken());
        assert!(!a.allowed(Some(ip("127.0.0.1"))));
        assert!(a.status_text().contains("配置无效"));
    }

    #[test]
    fn partial_byte_prefix_is_masked() {
        let a = AllowList::from_spec("192.168.0.0/20");
        assert!(a.allowed(Some(ip("192.168.15.255"))));
        assert!(!a.allowed(Some(ip("192.168.16.0"))));
    }

    #[test]
    fn malformed_ip_is_rejected() {
        assert!(parse_ip(":::").is_none());
        assert!(parse_ip("1.2.3.256").is_none());
        assert!(parse_rule("1.2.3.4/x").is_none());
        assert_eq!(parse_rule("fe80::1%eth0").unwrap().bits, 128);
    }
}
