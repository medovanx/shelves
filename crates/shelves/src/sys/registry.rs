//! `Microsoft.Win32.Registry` / `RegistryKey`: open, create, read and write values, delete values and trees.
//! Always the 64-bit view (the app builds for x64/arm64 only).

use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR, PWSTR};

/// A registry root (C# `Registry.CurrentUser`, `Registry.LocalMachine`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hive {
    CurrentUser,
    LocalMachine,
    ClassesRoot,
}

impl Hive {
    fn hkey(self) -> HKEY {
        match self {
            Hive::CurrentUser => HKEY_CURRENT_USER,
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
            Hive::ClassesRoot => HKEY_CLASSES_ROOT,
        }
    }
}

/// A registry value as read (C# `GetValue` returns `int` for DWORD, `string` for SZ/EXPAND_SZ, `byte[]` for binary).
#[derive(Clone, Debug, PartialEq)]
pub enum RegValue {
    Dword(u32),
    Qword(u64),
    String(String),
    ExpandString(String),
    MultiString(Vec<String>),
    Binary(Vec<u8>),
}

impl RegValue {
    /// C# `GetValue(name) is int v` (DWORD only).
    pub fn as_dword(&self) -> Option<u32> {
        match self {
            RegValue::Dword(v) => Some(*v),
            _ => None,
        }
    }
    /// C# `GetValue(name) as string` with .NET's default behaviour: environment variables in EXPAND_SZ expanded.
    pub fn as_expanded_string(&self) -> Option<String> {
        match self {
            RegValue::String(s) => Some(s.clone()),
            RegValue::ExpandString(s) => Some(expand_env(s)),
            _ => None,
        }
    }
}

/// `ExpandEnvironmentStringsW`.
pub fn expand_env(s: &str) -> String {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    let src = HSTRING::from(s);
    unsafe {
        let n = ExpandEnvironmentStringsW(&src, None);
        if n == 0 {
            return s.to_string();
        }
        let mut buf = vec![0u16; n as usize];
        let got = ExpandEnvironmentStringsW(&src, Some(&mut buf));
        String::from_utf16_lossy(&buf[..(got as usize).saturating_sub(1).min(buf.len())])
    }
}

/// C# `RegistryKey` (closed on drop).
pub struct RegKey(HKEY);

impl RegKey {
    /// C# `hive.OpenSubKey(path, writable)`: None when missing or refused.
    pub fn open(hive: Hive, path: &str, writable: bool) -> Option<RegKey> {
        let mut k = HKEY::default();
        let access = if writable { KEY_READ | KEY_WRITE } else { KEY_READ };
        let r = unsafe { RegOpenKeyExW(hive.hkey(), &HSTRING::from(path), None, access | KEY_WOW64_64KEY, &mut k) };
        (r == ERROR_SUCCESS).then_some(RegKey(k))
    }
    /// A subkey of this key.
    pub fn open_sub(&self, path: &str, writable: bool) -> Option<RegKey> {
        let mut k = HKEY::default();
        let access = if writable { KEY_READ | KEY_WRITE } else { KEY_READ };
        let r = unsafe { RegOpenKeyExW(self.0, &HSTRING::from(path), None, access | KEY_WOW64_64KEY, &mut k) };
        (r == ERROR_SUCCESS).then_some(RegKey(k))
    }
    /// C# `hive.CreateSubKey(path)` (opens it writable if it exists).
    pub fn create(hive: Hive, path: &str) -> Result<RegKey, WIN32_ERROR> {
        let mut k = HKEY::default();
        let r = unsafe {
            RegCreateKeyExW(
                hive.hkey(),
                &HSTRING::from(path),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE | KEY_WOW64_64KEY,
                None,
                &mut k,
                None,
            )
        };
        if r == ERROR_SUCCESS { Ok(RegKey(k)) } else { Err(r) }
    }
    /// C# `CreateSubKey(path)` under this key.
    pub fn create_sub(&self, path: &str) -> Result<RegKey, WIN32_ERROR> {
        let mut k = HKEY::default();
        let r = unsafe {
            RegCreateKeyExW(
                self.0,
                &HSTRING::from(path),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE | KEY_WOW64_64KEY,
                None,
                &mut k,
                None,
            )
        };
        if r == ERROR_SUCCESS { Ok(RegKey(k)) } else { Err(r) }
    }
    /// C# `GetValue(name)` ("" or None for the default value).
    pub fn get(&self, name: &str) -> Option<RegValue> {
        let n = HSTRING::from(name);
        let mut ty = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        unsafe {
            if RegQueryValueExW(self.0, &n, None, Some(&mut ty), None, Some(&mut size)) != ERROR_SUCCESS {
                return None;
            }
            let mut buf = vec![0u8; size as usize + 2];
            if RegQueryValueExW(self.0, &n, None, Some(&mut ty), Some(buf.as_mut_ptr()), Some(&mut size)) != ERROR_SUCCESS {
                return None;
            }
            buf.truncate(size as usize);
            let wide = |b: &[u8]| -> Vec<u16> { b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect() };
            let text = |b: &[u8]| -> String {
                let w = wide(b);
                let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
                String::from_utf16_lossy(&w[..end])
            };
            Some(match ty {
                REG_DWORD if buf.len() >= 4 => RegValue::Dword(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]])),
                REG_QWORD if buf.len() >= 8 => RegValue::Qword(u64::from_le_bytes(buf[..8].try_into().unwrap())),
                REG_SZ => RegValue::String(text(&buf)),
                REG_EXPAND_SZ => RegValue::ExpandString(text(&buf)),
                REG_MULTI_SZ => {
                    let w = wide(&buf);
                    RegValue::MultiString(w.split(|&c| c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect())
                }
                _ => RegValue::Binary(buf),
            })
        }
    }
    /// The value as a string (SZ / EXPAND_SZ, expanded as .NET's `GetValue` does).
    pub fn get_string(&self, name: &str) -> Option<String> {
        self.get(name).and_then(|v| v.as_expanded_string())
    }
    /// The value as a DWORD.
    pub fn get_dword(&self, name: &str) -> Option<u32> {
        self.get(name).and_then(|v| v.as_dword())
    }
    /// C# `SetValue(name, string)` (REG_SZ).
    pub fn set_string(&self, name: &str, value: &str) -> bool {
        let w: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes: Vec<u8> = w.iter().flat_map(|c| c.to_le_bytes()).collect();
        unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_SZ, Some(&bytes)) == ERROR_SUCCESS }
    }
    /// C# `SetValue(name, bytes, RegistryValueKind.Binary)`.
    pub fn set_binary(&self, name: &str, value: &[u8]) -> bool {
        unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_BINARY, Some(value)) == ERROR_SUCCESS }
    }
    /// C# `DeleteValue(name, throwOnMissingValue: false)`.
    pub fn delete_value(&self, name: &str) -> bool {
        unsafe { RegDeleteValueW(self.0, &HSTRING::from(name)) == ERROR_SUCCESS }
    }
    /// Names of the subkeys (C# `GetSubKeyNames()`).
    pub fn subkey_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut i = 0u32;
        loop {
            let mut buf = [0u16; 256];
            let mut len = buf.len() as u32;
            let r = unsafe { RegEnumKeyExW(self.0, i, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) };
            if r != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
            i += 1;
        }
        out
    }
    /// Names of the values (C# `GetValueNames()`).
    pub fn value_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut i = 0u32;
        loop {
            let mut buf = vec![0u16; 16384];
            let mut len = buf.len() as u32;
            let r = unsafe { RegEnumValueW(self.0, i, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) };
            if r != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
            i += 1;
        }
        out
    }
}

impl Drop for RegKey {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

/// C# `hive.DeleteSubKeyTree(path, throwOnMissingSubKey: false)`: true when it is gone (or was never there).
pub fn delete_tree(hive: Hive, path: &str) -> bool {
    let Some(parent_path) = path.rfind('\\').map(|i| &path[..i]) else {
        return unsafe { RegDeleteTreeW(hive.hkey(), &HSTRING::from(path)) } == ERROR_SUCCESS;
    };
    let leaf = &path[parent_path.len() + 1..];
    let Some(parent) = RegKey::open(hive, parent_path, true) else { return true };
    if parent.open_sub(leaf, false).is_none() {
        return true;
    }
    let r = unsafe { RegDeleteTreeW(parent.0, &HSTRING::from(leaf)) };
    if r != ERROR_SUCCESS {
        return false;
    }
    unsafe {
        RegDeleteKeyExW(parent.0, &HSTRING::from(leaf), KEY_WOW64_64KEY.0, None) == ERROR_SUCCESS || parent.open_sub(leaf, false).is_none()
    }
}
