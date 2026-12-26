//! 传输压缩：静态资源与大块 JSON 按客户端能力压一遍；SSE 绝不压。

use std::io::Write;

/// 按 Accept-Encoding 挑一种编码：解析 q 权重，忽略 q=0；同等权重下 br 优先。
pub fn accepted_encoding(accept_encoding: &str) -> Option<&'static str> {
    if accept_encoding.trim().is_empty() {
        return None;
    }
    let mut br: Option<f32> = None;
    let mut gzip: Option<f32> = None;
    let mut wildcard: Option<f32> = None;
    for part in accept_encoding.split(',') {
        let mut segments = part.split(';');
        let token = segments.next().unwrap_or("").trim().to_ascii_lowercase();
        if token.is_empty() {
            continue;
        }
        let mut quality = 1.0_f32;
        for param in segments {
            let Some((key, value)) = param.trim().split_once('=') else {
                continue;
            };
            if key.trim().eq_ignore_ascii_case("q") {
                quality = value
                    .trim()
                    .parse::<f32>()
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0);
            }
        }
        let slot = match token.as_str() {
            "br" => Some(&mut br),
            "gzip" => Some(&mut gzip),
            "*" => Some(&mut wildcard),
            _ => None,
        };
        if let Some(slot) = slot {
            *slot = Some(slot.map_or(quality, |old| old.max(quality)));
        }
    }
    let br_q = br.or(wildcard).unwrap_or(0.0);
    let gzip_q = gzip.or(wildcard).unwrap_or(0.0);
    if br_q <= 0.0 && gzip_q <= 0.0 {
        None
    } else if br_q >= gzip_q {
        Some("br")
    } else {
        Some("gzip")
    }
}

pub fn encode(body: &[u8], enc: &str) -> Vec<u8> {
    match enc {
        "br" => {
            let mut out = Vec::new();
            {
                let mut w = brotli::CompressorWriter::new(&mut out, 4096, 5, 22);
                if w.write_all(body).is_err() {
                    return body.to_vec();
                }
            }
            out
        }
        "gzip" => {
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
            if enc.write_all(body).is_err() {
                return body.to_vec();
            }
            enc.finish().unwrap_or_else(|_| body.to_vec())
        }
        _ => body.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;
    use std::io::Read;

    #[test]
    fn picks_br_then_gzip() {
        assert_eq!(accepted_encoding("gzip, deflate, br"), Some("br"));
        assert_eq!(accepted_encoding("gzip;q=0.9"), Some("gzip"));
        assert_eq!(accepted_encoding("identity"), None);
        assert_eq!(accepted_encoding(""), None);
        assert_eq!(accepted_encoding("gzip;q=0"), None);
        assert_eq!(accepted_encoding("br;q=0, gzip;q=0"), None);
        assert_eq!(accepted_encoding("br;q=0, gzip"), Some("gzip"));
        assert_eq!(accepted_encoding("br;q=0.5, gzip;q=1"), Some("gzip"));
        assert_eq!(accepted_encoding("br;q=0.8, gzip;q=0.8"), Some("br"));
        // 只在参数里出现不算
        assert_eq!(accepted_encoding("x-br"), None);
    }

    #[test]
    fn gzip_roundtrip() {
        let data = b"hello hello hello".repeat(100);
        let gz = encode(&data, "gzip");
        let mut out = Vec::new();
        GzDecoder::new(&gz[..]).read_to_end(&mut out).unwrap();
        assert_eq!(out, data);
    }

    #[test]
    fn brotli_roundtrip() {
        let data = b"hello hello hello".repeat(100);
        let br = encode(&data, "br");
        let mut out = Vec::new();
        brotli::BrotliDecompress(&mut &br[..], &mut out).unwrap();
        assert_eq!(out, data);
    }
}
