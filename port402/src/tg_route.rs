//! Functional MTProxy probe for an owned loopback connection only. Like the
//! original client, request one public protocol acknowledgement, without an
//! account, messages or authorization. The key never leaves this process.
use super::http::random;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpStream},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Security::Cryptography::*;
struct Key(BCRYPT_KEY_HANDLE);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: constructed only after successful creation, unique owner.
        unsafe {
            BCryptDestroyKey(self.0);
        }
    }
}
fn clear(b: &mut [u8]) {
    for byte in b {
        unsafe { std::ptr::write_volatile(byte, 0) }
    }
}
fn transform(bytes: &mut [u8], seed: &[u8; 48], secret: &[u8; 16], skip: usize) -> Option<()> {
    let mut key = Sha256::new()
        .chain_update(&seed[..32])
        .chain_update(secret)
        .finalize();
    let mut handle = std::ptr::null_mut();
    // CNG allocates and frees its key object with the key handle. Encrypt only
    // the successive 16-byte counter blocks with the built-in AES provider.
    let status = unsafe {
        BCryptGenerateSymmetricKey(
            BCRYPT_AES_ECB_ALG_HANDLE,
            &mut handle,
            std::ptr::null_mut(),
            0,
            key.as_ptr(),
            32,
            0,
        )
    };
    clear(&mut key);
    if status != 0 {
        return None;
    }
    let key = Key(handle);
    let mut counter = u128::from_be_bytes(seed[32..].try_into().ok()?);
    for (i, slice) in bytes.chunks_mut(16).enumerate() {
        let mut stream = [0u8; 16];
        let mut len = 0;
        let input = counter.to_be_bytes();
        // SAFETY: both arrays are one AES block. No padding or IV is used for
        // this single-block primitive. The input and output buffers are disjoint.
        if unsafe {
            BCryptEncrypt(
                key.0,
                input.as_ptr(),
                16,
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
                stream.as_mut_ptr(),
                16,
                &mut len,
                0,
            )
        } != 0
            || len != 16
        {
            return None;
        }
        for j in skip.saturating_sub(i * 16)..slice.len() {
            slice[j] ^= stream[j]
        }
        clear(&mut stream);
        counter = counter.wrapping_add(1)
    }
    Some(())
}
fn reply_ok(reply: &[u8], nonce: &[u8]) -> bool {
    if reply.len() < 64 {
        return false;
    }
    let body = u32::from_le_bytes(reply[20..24].try_into().unwrap()) as usize;
    body >= 56
        && body.is_multiple_of(4)
        && body <= reply.len() - 24
        && reply[4..12] == [0; 8]
        && reply[24..28] == 0x05162463u32.to_le_bytes()
        && &reply[28..44] == nonce
}
fn read_before(stream: &mut TcpStream, mut dest: &mut [u8], deadline: Instant) -> Option<()> {
    while !dest.is_empty() {
        stream
            .set_read_timeout(Some(deadline.checked_duration_since(Instant::now())?))
            .ok()?;
        let n = stream.read(dest).ok()?;
        if n == 0 {
            return None;
        }
        dest = &mut dest[n..];
    }
    Some(())
}
fn exchange(mut s: TcpStream, dc: i16, key: &[u8; 16], deadline: Instant) -> Option<bool> {
    let mut bytes = [0u8; 123];
    if !random(&mut bytes) {
        return None;
    }
    let pad = usize::from(bytes[122] & 15);
    let request = &mut bytes[..108 + pad];
    request[0] = 1 + request[0] % 63;
    request[4] |= 1;
    let forward: [u8; 48] = request[8..56].try_into().ok()?;
    let mut reverse = forward;
    reverse.reverse();
    request[56..60].fill(0xdd);
    request[60..62].copy_from_slice(&dc.to_le_bytes());
    request[64..68].copy_from_slice(&(40 + pad as u32).to_le_bytes());
    request[68..76].fill(0);
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis() as u64;
    let id = ((ms / 1000) << 32) | (((ms % 1000) << 32) / 1000 & !3);
    request[76..84].copy_from_slice(&id.to_le_bytes());
    request[84..88].copy_from_slice(&20i32.to_le_bytes());
    request[88..92].copy_from_slice(&0xbe7e8ef1u32.to_le_bytes());
    let nonce: [u8; 16] = request[92..108].try_into().ok()?;
    transform(request, &forward, key, 56)?;
    s.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
    s.write_all(request).ok()?;
    let mut prefix = [0u8; 4];
    read_before(&mut s, &mut prefix, deadline)?;
    let mut len = prefix;
    transform(&mut len, &reverse, key, 0)?;
    let n = u32::from_le_bytes(len) as usize;
    if !(60..=4096).contains(&n) {
        return Some(false);
    }
    let mut reply = vec![0u8; n + 4];
    reply[..4].copy_from_slice(&prefix);
    read_before(&mut s, &mut reply[4..], deadline)?;
    transform(&mut reply, &reverse, key, 0)?;
    Some(reply_ok(&reply, &nonce))
}
fn owned(pid: u32, s: &TcpStream, port: u16) -> bool {
    let Ok(local) = s.local_addr() else {
        return false;
    };
    if local.ip() != Ipv4Addr::LOCALHOST {
        return false;
    }
    let mut found = false;
    crate::connections::table(
        windows_sys::Win32::Networking::WinSock::AF_INET,
        false,
        |owner, server, peer| {
            found |= owner == pid && server == port && peer == Some((local.port(), true));
        },
    ) && found
}
pub(super) fn check(pid: u32, url: &str) -> (bool, String) {
    let now = Instant::now();
    let result = (|| -> Result<bool, &'static str> {
        const PROFILE: &str = "Нужен локальный профиль без Fake TLS";
        let dc = url
            .strip_prefix("tgws://localhost/")
            .and_then(|v| v.parse::<i16>().ok())
            .filter(|v| matches!(v, -4 | -2 | 1..=5))
            .ok_or(PROFILE)?;
        let text = crate::tg::read_config(&crate::updates::runtime::active().map_err(|_| PROFILE)?)
            .map_err(|_| PROFILE)?;
        let cfg: serde_json::Value = serde_json::from_str(&text).map_err(|_| PROFILE)?;
        if (cfg["host"] != "127.0.0.1" && cfg["host"] != "0.0.0.0")
            || !crate::tg::valid_secret(&cfg)
            || cfg["fake_tls_domain"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        {
            return Err(PROFILE);
        }
        let port = cfg["port"]
            .as_u64()
            .filter(|n| (1..=65535).contains(n))
            .ok_or(PROFILE)? as u16;
        let socket =
            TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(2))
                .map_err(|_| "TGWS не отвечает")?;
        if !owned(pid, &socket, port) {
            return Err("Порт не принадлежит запущенному TGWS");
        }
        let mut key = u128::from_str_radix(cfg["secret"].as_str().ok_or(PROFILE)?, 16)
            .map_err(|_| PROFILE)?
            .to_be_bytes();
        let result = exchange(socket, dc, &key, now + Duration::from_secs(8));
        clear(&mut key);
        result.ok_or("TGWS · нет ответа Telegram")
    })();
    match result {
        Ok(true) => (
            true,
            format!("TGWS · ответ Telegram · {} мс", now.elapsed().as_millis()),
        ),
        Ok(false) => (false, "TGWS · неверный ответ".into()),
        Err(e) => (false, e.into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protocol_frames_are_bounded() {
        let mut frame = vec![0u8; 80];
        frame[20] = 56;
        frame[24..28].copy_from_slice(&0x05162463u32.to_le_bytes());
        assert!(reply_ok(&frame, &[0; 16]));
        assert!(!reply_ok(&frame, &[1; 16]));
        assert!(!reply_ok(&frame[..78], &[0; 16]));
        let original = frame.clone();
        let key = [7; 16];
        let seed = [6; 48];
        transform(&mut frame, &seed, &key, 56).unwrap();
        assert_eq!(&frame[..56], &original[..56]);
        assert_ne!(frame, original);
        transform(&mut frame, &seed, &key, 56).unwrap();
        assert_eq!(frame, original);
    }
}
