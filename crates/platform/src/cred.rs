//! Secrets the user's programs keep in Windows Credential Manager, read and never written.
use windows::core::PCWSTR;
use windows::Win32::Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC};

/// A generic credential by its target name, as text. `None` when there is none.
pub fn generic(target: &str) -> Option<String> {
    let target: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut p: *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut p).ok()?;
        let c = &*p;
        let text = if c.CredentialBlob.is_null() || c.CredentialBlobSize == 0 {
            None
        } else {
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            // Windows keeps these as UTF-16; a few programs write plain bytes instead.
            if bytes.len() % 2 == 0 {
                String::from_utf16(&bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>()).ok().or_else(|| std::str::from_utf8(bytes).ok().map(str::to_string))
            } else {
                std::str::from_utf8(bytes).ok().map(str::to_string)
            }
        };
        CredFree(p as *const core::ffi::c_void);
        text.map(|t| t.trim_matches('\0').trim().to_string()).filter(|t| !t.is_empty())
    }
}
