//! Windows 10/11 默认应用关联（UserChoice 哈希，与 Firefox / SetUserFTA 同源算法）。
//!
//! Windows 对 `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.ext\UserChoice`
//! 施加了拒绝写入的 ACL 与基于 SID + 分钟时间戳的哈希校验。
//! 本模块在纯 Rust 中实现该哈希（零外部二进制，仅操作当前用户 HKCU，不需要管理员权限）：
//! - 计算 MD5 + Windows 双轮混合哈希并 Base64 编码；
//! - 删除旧的 `UserChoice` / `UserChoiceLatest` 及遗留的同级 `Progid` 值后，重建 `UserChoice` 并写入 `ProgId` 与 `Hash`；
//! - 如遇时间戳恰好跨分钟或系统策略拦截，通过 `AssocQueryStringW` 由调用方检测并回退到 Windows 默认应用设置。

use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, FILETIME, HANDLE, HLOCAL, LocalFree, SYSTEMTIME};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegQueryInfoKeyW, RegSetKeyValueW,
};
use windows::Win32::System::SystemInformation::GetSystemTime;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

const FILE_EXTS_PREFIX: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts";
const USER_EXPERIENCE: &str = "User Choice set via Windows User Experience {D18B6DD5-6124-4341-9318-804003BAFA0B}";

/// 获取当前用户 SID（如 `S-1-5-21-...-1001`）。
pub(crate) fn current_user_sid() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        if len == 0 {
            let _ = CloseHandle(token);
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let ok = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), len, &mut len).is_ok();
        let _ = CloseHandle(token);
        if !ok {
            return None;
        }
        let tu = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_ptr = PWSTR::null();
        if ConvertSidToStringSidW(tu.User.Sid, &mut sid_ptr).is_err() || sid_ptr.is_null() {
            return None;
        }
        let sid = sid_ptr.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(sid_ptr.0.cast())));
        sid
    }
}

/// 将 `SYSTEMTIME` 的秒与毫秒归零并转为 Windows 16 位小写十六进制时间戳。
fn timestamp_hex(mut st: SYSTEMTIME) -> Option<String> {
    st.wSecond = 0;
    st.wMilliseconds = 0;
    let mut ft = FILETIME::default();
    unsafe { SystemTimeToFileTime(&st, &mut ft).ok()? };
    Some(format!("{:08x}{:08x}", ft.dwHighDateTime, ft.dwLowDateTime))
}

/// RFC 1321 MD5（纯 Rust，几十行代码避免引入额外加密 crate）。
fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let tmp = d;
            d = c;
            c = b;
            b = b.wrapping_add(a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(m[g]).rotate_left(S[i]));
            a = tmp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = [0u8; 16];
    for (i, w) in [a0, b0, c0, d0].into_iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 0x3f) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 0x3f) as usize] as char } else { '=' });
    }
    out
}

#[inline]
fn word_swap(v: u32) -> u32 {
    v.rotate_right(16)
}

/// 计算 Windows UserChoice 的 Base64 哈希值。
///
/// `ext_with_dot` 如 `".mp3"`，`sid` 如 `"S-1-5-21-..."`，`prog_id` 如 `"AirPlay3.Audio"`，
/// `hex_time` 为归零秒和毫秒后的 16 位十六进制 FILETIME。
pub(crate) fn compute_hash(ext_with_dot: &str, sid: &str, prog_id: &str, hex_time: &str) -> String {
    let text = format!("{ext_with_dot}{sid}{prog_id}{hex_time}{USER_EXPERIENCE}").to_lowercase();
    let mut raw = Vec::with_capacity((text.len() + 1) * 2);
    for u in text.encode_utf16().chain(std::iter::once(0u16)) {
        raw.extend_from_slice(&u.to_le_bytes());
    }

    let digest = md5(&raw);
    let m0 = u32::from_le_bytes(digest[0..4].try_into().unwrap()) | 1;
    let m1 = u32::from_le_bytes(digest[4..8].try_into().unwrap()) | 1;

    let c0s = [
        [m0, 0xCF98B111u32, 0x87085B9Fu32, 0x12CEB96Du32, 0x257E1D83u32],
        [m1, 0xA27416F5u32, 0xD38396FFu32, 0x7C932B89u32, 0xBFA49F69u32],
    ];
    let c1s = [
        [m0, 0xEF0569FBu32, 0x689B6B9Fu32, 0x79F8A395u32, 0xC3EFEA97u32],
        [m1, 0xC31713DBu32, 0xDDCD1F0Fu32, 0x59C3AF2Du32, 0x35BD1EC9u32],
    ];

    let (mut h0, mut h1, mut h0_acc, mut h1_acc) = (0u32, 0u32, 0u32, 0u32);
    for block in raw.chunks_exact(8) {
        for j in 0..2 {
            let input = u32::from_le_bytes(block[j * 4..j * 4 + 4].try_into().unwrap());
            let c0 = &c0s[j];
            let c1 = &c1s[j];

            h0 = h0.wrapping_add(input);
            h0 = h0.wrapping_mul(c0[0]);
            h0 = word_swap(h0).wrapping_mul(c0[1]);
            h0 = word_swap(h0).wrapping_mul(c0[2]);
            h0 = word_swap(h0).wrapping_mul(c0[3]);
            h0 = word_swap(h0).wrapping_mul(c0[4]);
            h0_acc = h0_acc.wrapping_add(h0);

            h1 = h1.wrapping_add(input);
            h1 = word_swap(h1).wrapping_mul(c1[1]).wrapping_add(h1.wrapping_mul(c1[0]));
            h1 = (h1 >> 16).wrapping_mul(c1[2]).wrapping_add(h1.wrapping_mul(c1[3]));
            h1 = word_swap(h1).wrapping_mul(c1[4]).wrapping_add(h1);
            h1_acc = h1_acc.wrapping_add(h1);
        }
    }

    let mut out = [0u8; 8];
    out[0..4].copy_from_slice(&(h0 ^ h1).to_le_bytes());
    out[4..8].copy_from_slice(&(h0_acc ^ h1_acc).to_le_bytes());
    base64_encode(&out)
}

fn reg_set_sz(key: HKEY, name: PCWSTR, value: &str) -> bool {
    let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        RegSetKeyValueW(key, PCWSTR::null(), name, REG_SZ.0, Some(wide.as_ptr().cast()), (wide.len() * 2) as u32).is_ok()
    }
}

fn reg_get_sz(subkey: &str, name: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut cb = (buf.len() * 2) as u32;
    let st = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(subkey),
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut cb),
        )
    };
    if st.is_err() {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// 删除 `FileExts\.ext\UserChoice`（和空的/旧的 `UserChoiceLatest`），并写入新的 `ProgId` + `Hash`。
/// 若刚好在写入瞬间跨过整分钟边界，自动用新分钟重试一次。
pub(crate) fn set_user_choice(ext: &str, prog_id: &str) -> bool {
    let Some(sid) = current_user_sid() else {
        return false;
    };
    let dot_ext = format!(".{}", ext.trim_start_matches('.').to_ascii_lowercase());
    let ext_key_path = format!(r"{FILE_EXTS_PREFIX}\{dot_ext}");
    let uc_path = format!(r"{ext_key_path}\UserChoice");
    let ucl_path = format!(r"{ext_key_path}\UserChoiceLatest");

    for _ in 0..2 {
        // 先删掉旧 UserChoice（其 DACL 拒绝修改，但所有者允许删除整个子键）与可能遗留的 UserChoiceLatest。
        let del_uc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&uc_path)) };
        if del_uc.is_err() && del_uc != ERROR_FILE_NOT_FOUND {
            return false;
        }
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&ucl_path)) };
        // 部分旧软件（如网易云音乐）会在 FileExts\.ext 根键直接写 Progid 值，没有 UserChoice 时会干扰解析。
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(&ext_key_path), w!("Progid")) };

        let now_st = unsafe { GetSystemTime() };
        let Some(hex_time) = timestamp_hex(now_st) else {
            return false;
        };
        let hash = compute_hash(&dot_ext, &sid, prog_id, &hex_time);

        let mut hkey = HKEY::default();
        let created = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(&uc_path),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE | KEY_READ,
                None,
                &mut hkey,
                None,
            )
        };
        if created.is_err() {
            return false;
        }
        let wrote = reg_set_sz(hkey, w!("ProgId"), prog_id) && reg_set_sz(hkey, w!("Hash"), &hash);

        // 校验子键的 LastWriteTime 与生成哈希时所用的分钟一致；跨分钟则立即重试。
        let mut lwt = FILETIME::default();
        let queried = unsafe {
            RegQueryInfoKeyW(hkey, None, None, None, None, None, None, None, None, None, None, Some(&mut lwt)).is_ok()
        };
        unsafe { let _ = RegCloseKey(hkey); }
        if !wrote {
            return false;
        }
        if !queried {
            return true;
        }
        let mut lwt_st = SYSTEMTIME::default();
        if unsafe { FileTimeToSystemTime(&lwt, &mut lwt_st) }.is_ok()
            && timestamp_hex(lwt_st).as_deref() == Some(hex_time.as_str())
        {
            return true;
        }
    }
    false
}

/// 仅当 `UserChoice` 当前指向 `prog_id` 时将其删除（卸载或取消默认关联时，不动其它播放器的选择）。
pub(crate) fn clear_user_choice_if_progid(ext: &str, prog_id: &str) -> bool {
    let dot_ext = format!(".{}", ext.trim_start_matches('.').to_ascii_lowercase());
    let uc_path = format!(r"{FILE_EXTS_PREFIX}\{dot_ext}\UserChoice");
    let ucl_progid_path = format!(r"{FILE_EXTS_PREFIX}\{dot_ext}\UserChoiceLatest\ProgId");
    let ucl_path = format!(r"{FILE_EXTS_PREFIX}\{dot_ext}\UserChoiceLatest");

    let mut removed = false;
    if reg_get_sz(&uc_path, w!("ProgId")).is_some_and(|v| v.eq_ignore_ascii_case(prog_id)) {
        let st = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&uc_path)) };
        removed |= st.is_ok() || st == ERROR_FILE_NOT_FOUND;
    }
    if reg_get_sz(&ucl_progid_path, w!("ProgId")).is_some_and(|v| v.eq_ignore_ascii_case(prog_id)) {
        let st = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&ucl_path)) };
        removed |= st.is_ok() || st == ERROR_FILE_NOT_FOUND;
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_rfc1321_vectors() {
        let hex = |b: &[u8]| md5(b).iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(hex(b"message digest"), "f96b697d7cb7938d525a2f31aaf161d0");
        assert_eq!(hex(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"), "d174ab98d277d9f5a5611c2c9f419d9f");
    }

    #[test]
    fn user_choice_hash_matches_reference_vectors() {
        let sid = "S-1-5-21-1000000000-2000000000-3000000000-1001";
        assert_eq!(compute_hash(".mp3", sid, "AirPlay3.Audio", "01db000000000000"), "t7y7AzI6asU=");
        assert_eq!(compute_hash(".flac", sid, "AirPlay3.Audio", "01db000000000000"), "052u/YyxgG0=");
        assert_eq!(compute_hash(".wav", sid, "Example.ProgId", "01d6574c00000000"), "HBzxhF3Ol+w=");
    }

    #[test]
    fn current_sid_has_expected_prefix() {
        let sid = current_user_sid().expect("should read current user SID");
        assert!(sid.starts_with("S-1-5-"), "unexpected SID: {sid}");
    }
}
