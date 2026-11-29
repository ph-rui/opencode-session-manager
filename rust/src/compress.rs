//! 传输压缩：静态资源与大块 JSON 按客户端能力压一遍；SSE 绝不压。

use std::io::Write;

/// 按 Accept-Encoding 挑一种编码：br 优先，gzip 兜底，都不支持就原样。
pub fn accepted_encoding(accept_encoding: &str) -> Option<&'static str> {
    let mut br = false;
    let mut gzip = false;
    for part in accept_encoding.split(',') {
        let token = part.split(';').next().unwrap_or("").trim();
        if token.eq_ignore_ascii_case("br") {
            br = true;
        } else if token.eq_ignore_ascii_case("gzip") {
            gzip = true;
        }
    }
    if br {
        Some("br")
    } else if gzip {
        Some("gzip")
    } else {
        None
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
