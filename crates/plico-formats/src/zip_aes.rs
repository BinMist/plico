//! zip 的 AES-256 加密（WinZip AE-2）实现。
//!
//! 为什么要自己写：`zip::ZipWriter` 的 AES 是在它自己的写入状态机里做的，喂进去的
//! 只能是原始字节、由它边压边加密——这样就没法先把每个条目并行压好再拼装。
//! 但 zip 的 AES 是**逐条目独立**的（每条目一个随机 salt、一套派生密钥），
//! 所以只要按规范把每个条目的加密封包拼出来，就能照样并行。
//!
//! 格式（WinZip AE-2，AES-256）：
//!
//! ```text
//! [16B salt][2B 口令校验值][AES-256-CTR 密文][10B HMAC-SHA1 认证码]
//! ```
//!
//! - 密钥：PBKDF2-HMAC-SHA1(口令, salt, 1000 轮) → 66 字节，
//!   前 32 字节是 AES 密钥、接着 32 字节是 HMAC 密钥、最后 2 字节是口令校验值。
//! - CTR：WinZip 用**小端** 128 位计数器，初值 1（和 NIST 的大端不一样）。
//! - 认证码：HMAC-SHA1(密文) 取前 10 字节。
//! - AE-2 不校验 CRC，所以 header 里的 CRC 字段写 0。

use std::io::{self, Read, Write};

use aes::Aes256;
use ctr::cipher::{KeyIvInit, StreamCipher};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;

type Aes256Ctr = ctr::Ctr128LE<Aes256>;
type HmacSha1 = Hmac<Sha1>;

pub const SALT_LEN: usize = 16;
pub const AUTH_CODE_LEN: usize = 10;

const ITERATIONS: u32 = 1000;

/// 一条目一套密钥
pub struct Keys {
    pub aes: [u8; 32],
    pub mac: [u8; 32],
    pub verify: [u8; 2],
}

/// 随机 salt。用 `/dev/urandom`，省一个 getrandom 依赖。
pub fn random_salt() -> io::Result<[u8; SALT_LEN]> {
    let mut salt = [0u8; SALT_LEN];
    let mut file = std::fs::File::open("/dev/urandom")?;
    file.read_exact(&mut salt)?;
    Ok(salt)
}

/// PBKDF2-HMAC-SHA1。只用 66 字节、1000 轮，为几十行代码拉一个 pbkdf2 依赖不值当。
fn pbkdf2_sha1(password: &[u8], salt: &[u8], out: &mut [u8]) {
    let mut block_index: u32 = 1;
    let mut offset = 0usize;
    while offset < out.len() {
        let mut mac = HmacSha1::new_from_slice(password).expect("HMAC 接受任意长度密钥");
        mac.update(salt);
        mac.update(&block_index.to_be_bytes());
        let mut u = mac.finalize().into_bytes();
        let mut t = u;
        for _ in 1..ITERATIONS {
            let mut mac = HmacSha1::new_from_slice(password).expect("同上");
            mac.update(&u);
            u = mac.finalize().into_bytes();
            for (a, b) in t.iter_mut().zip(u.iter()) {
                *a ^= *b;
            }
        }
        let take = (out.len() - offset).min(t.len());
        out[offset..offset + take].copy_from_slice(&t[..take]);
        offset += take;
        block_index += 1;
    }
}

pub fn derive(password: &[u8], salt: &[u8]) -> Keys {
    let mut derived = [0u8; 66];
    pbkdf2_sha1(password, salt, &mut derived);
    let mut keys = Keys {
        aes: [0u8; 32],
        mac: [0u8; 32],
        verify: [0u8; 2],
    };
    keys.aes.copy_from_slice(&derived[0..32]);
    keys.mac.copy_from_slice(&derived[32..64]);
    keys.verify.copy_from_slice(&derived[64..66]);
    keys
}

/// 边加密边写的包装：数据先加密、更新 HMAC，再落到内层 writer
pub struct AesWriter<W: Write> {
    inner: W,
    cipher: Aes256Ctr,
    hmac: HmacSha1,
    written: u64,
}

impl<W: Write> AesWriter<W> {
    pub fn new(inner: W, keys: &Keys) -> Self {
        // WinZip 的 CTR：小端计数器，初值 1
        let iv = 1u128.to_le_bytes();
        let cipher = Aes256Ctr::new((&keys.aes).into(), (&iv).into());
        let hmac = HmacSha1::new_from_slice(&keys.mac).expect("HMAC 接受任意长度密钥");
        AesWriter {
            inner,
            cipher,
            hmac,
            written: 0,
        }
    }

    /// 收尾：把 10 字节认证码接在密文后面，返回内层 writer 与密文字节数
    pub fn finish(mut self) -> io::Result<(W, u64)> {
        let mac = self.hmac.finalize().into_bytes();
        self.inner.write_all(&mac[..AUTH_CODE_LEN])?;
        Ok((self.inner, self.written))
    }
}

impl<W: Write> Write for AesWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // CTR 是流密码，就地加密即可；长度不必是 16 的倍数
        let mut buf = buf.to_vec();
        self.cipher.apply_keystream(&mut buf);
        self.hmac.update(&buf);
        self.inner.write_all(&buf)?;
        self.written += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}