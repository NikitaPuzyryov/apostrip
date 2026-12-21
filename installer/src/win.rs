//! Win32 calls the installer needs, via `windows-sys` (already pulled in by
//! `winreg`).

use core::ffi::c_void;
use core::ptr;
use std::io;
use std::mem::{size_of, zeroed};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, SetLastError, ERROR_INSUFFICIENT_BUFFER,
    ERROR_NOT_ALL_ASSIGNED, HANDLE, WIN32_ERROR,
};
use windows_sys::Win32::Security::Authorization::{
    GetSecurityInfo, SetEntriesInAclW, SetSecurityInfo, EXPLICIT_ACCESS_W, GRANT_ACCESS,
    NO_MULTIPLE_TRUSTEE, SE_REGISTRY_KEY, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LookupPrivilegeValueW, TokenUser, ACL,
    DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, LUID_AND_ATTRIBUTES, NO_INHERITANCE,
    OWNER_SECURITY_INFORMATION, SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME, SE_TAKE_OWNERSHIP_NAME,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegOpenKeyExW, RegSetKeySecurity, HKEY, HKEY_LOCAL_MACHINE,
    KEY_CREATE_SUB_KEY, KEY_QUERY_VALUE, REG_SAM_FLAGS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject, INFINITE,
};
use windows_sys::Win32::UI::Shell::{
    IsUserAnAdmin, ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_OK, SW_SHOWNORMAL,
};

const READ_CONTROL: u32 = 0x0002_0000;
const WRITE_DAC: u32 = 0x0004_0000;
const WRITE_OWNER: u32 = 0x0008_0000;

#[repr(C)]
struct TokenPrivileges2 {
    privilege_count: u32,
    privileges: [LUID_AND_ATTRIBUTES; 2],
}

/// True if the current process token is a member of the local Administrators
/// group (the same check UAC uses for an elevated split token).
pub fn is_elevated() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

fn win_error(code: u32) -> io::Error {
    io::Error::from_raw_os_error(code as i32)
}

fn win_result(code: WIN32_ERROR) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(win_error(code))
    }
}

fn step_err(what: &str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{what}: {error}"))
}

/// RAII holder for the two privileges needed to take ownership of a protected
/// `MMDevices` key and restore its original owner afterwards.
struct Privileges {
    token: HANDLE,
}

impl Privileges {
    fn enable() -> io::Result<Self> {
        let mut token: HANDLE = ptr::null_mut();
        if unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_QUERY | TOKEN_ADJUST_PRIVILEGES,
                &mut token,
            )
        } == 0
        {
            return Err(step_err(
                "OpenProcessToken",
                win_error(unsafe { GetLastError() }),
            ));
        }
        let guard = Self { token };

        let mut state: TokenPrivileges2 = unsafe { zeroed() };
        state.privilege_count = 2;
        for (index, name) in [SE_TAKE_OWNERSHIP_NAME, SE_RESTORE_NAME]
            .into_iter()
            .enumerate()
        {
            if unsafe {
                LookupPrivilegeValueW(ptr::null(), name, &mut state.privileges[index].Luid)
            } == 0
            {
                return Err(step_err(
                    "LookupPrivilegeValueW",
                    win_error(unsafe { GetLastError() }),
                ));
            }
            state.privileges[index].Attributes = SE_PRIVILEGE_ENABLED;
        }

        unsafe { SetLastError(0) };
        let ok = unsafe {
            AdjustTokenPrivileges(
                guard.token,
                0,
                &state as *const _ as *const TOKEN_PRIVILEGES,
                size_of::<TokenPrivileges2>() as u32,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        let error = unsafe { GetLastError() };
        if ok == 0 {
            return Err(step_err("AdjustTokenPrivileges", win_error(error)));
        }
        if error == ERROR_NOT_ALL_ASSIGNED {
            return Err(step_err(
                "AdjustTokenPrivileges (privilege not held)",
                win_error(error),
            ));
        }
        Ok(guard)
    }

    /// Copy the current process user's SID into an aligned buffer. The SID is
    /// at offset zero of the returned `TokenUser` buffer.
    fn token_user_sid(&self) -> io::Result<Vec<u64>> {
        let mut needed = 0u32;
        let ok =
            unsafe { GetTokenInformation(self.token, TokenUser, ptr::null_mut(), 0, &mut needed) };
        let error = unsafe { GetLastError() };
        if ok == 0 && (error != ERROR_INSUFFICIENT_BUFFER || needed == 0) {
            return Err(step_err("GetTokenInformation(size)", win_error(error)));
        }
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
        let mut written = 0u32;
        if unsafe {
            GetTokenInformation(
                self.token,
                TokenUser,
                buffer.as_mut_ptr() as *mut c_void,
                needed,
                &mut written,
            )
        } == 0
        {
            return Err(step_err(
                "GetTokenInformation",
                win_error(unsafe { GetLastError() }),
            ));
        }
        if unsafe { (*(buffer.as_ptr() as *const TOKEN_USER)).User.Sid.is_null() } {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the process token has no user SID",
            ));
        }
        Ok(buffer)
    }
}

impl Drop for Privileges {
    fn drop(&mut self) {
        // The elevated installer child exits right after one operation, so the
        // enabled privileges do not need to be disabled again.
        unsafe {
            CloseHandle(self.token);
        }
    }
}

struct LocalGuard(*mut c_void);

impl Drop for LocalGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0 as _);
            }
        }
    }
}

/// Add a non-inheritable allow ACE for `mask` to a copy of `dacl`.
fn add_allow_ace(dacl: *const ACL, sid: *mut c_void, mask: u32) -> io::Result<LocalGuard> {
    if dacl.is_null() || sid.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the registry key has no DACL",
        ));
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: mask,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid as *mut u16,
        },
    };
    let mut new_acl: *mut ACL = ptr::null_mut();
    let err = unsafe { SetEntriesInAclW(1, &entry, dacl, &mut new_acl) };
    if err != 0 {
        return Err(win_error(err));
    }
    Ok(LocalGuard(new_acl as *mut c_void))
}

/// A registry key that has been temporarily taken over so the current user can
/// change its DACL. `restore` puts the original owner and DACL back.
struct ProtectedKey {
    _privileges: Privileges,
    path: Vec<u16>,
    original_sd: *mut c_void,
    key: HKEY,
    restored: bool,
}

impl ProtectedKey {
    fn acquire(path: &str, access: u32) -> io::Result<Self> {
        let privileges = Privileges::enable()?;
        let sid_storage = privileges.token_user_sid()?;
        let sid = unsafe { (*(sid_storage.as_ptr() as *const TOKEN_USER)).User.Sid };
        let path_wide = wide(path);

        let mut hkey: HKEY = ptr::null_mut();
        let err = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                path_wide.as_ptr(),
                0,
                READ_CONTROL | WRITE_OWNER,
                &mut hkey,
            )
        };
        win_result(err).map_err(|e| step_err("RegOpenKeyExW(parent)", e))?;

        let mut owner: *mut c_void = ptr::null_mut();
        let mut group: *mut c_void = ptr::null_mut();
        let mut dacl: *mut ACL = ptr::null_mut();
        let mut sacl: *mut ACL = ptr::null_mut();
        let mut sd: *mut c_void = ptr::null_mut();
        let err = unsafe {
            GetSecurityInfo(
                hkey,
                SE_REGISTRY_KEY,
                OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                &mut group,
                &mut dacl,
                &mut sacl,
                &mut sd,
            )
        };
        if err != 0 {
            unsafe {
                RegCloseKey(hkey);
            }
            return Err(step_err("GetSecurityInfo", win_error(err)));
        }
        let sd_guard = LocalGuard(sd);

        let mut protected = Self {
            _privileges: privileges,
            path: path_wide,
            original_sd: sd_guard.0,
            key: hkey,
            restored: false,
        };
        core::mem::forget(sd_guard);

        let setup = (|| -> io::Result<()> {
            // Become the owner first; ownership grants WRITE_DAC on the next
            // open even though the protected DACL withholds it.
            win_result(unsafe {
                SetSecurityInfo(
                    protected.key,
                    SE_REGISTRY_KEY,
                    OWNER_SECURITY_INFORMATION,
                    sid,
                    ptr::null_mut(),
                    ptr::null(),
                    ptr::null(),
                )
            })
            .map_err(|e| step_err("SetSecurityInfo(owner)", e))?;
            protected.close_key();

            protected.key =
                open_registry_key(&protected.path, READ_CONTROL | WRITE_DAC | WRITE_OWNER)
                    .map_err(|e| step_err("RegOpenKeyExW(after owner)", e))?;
            let temp_acl =
                add_allow_ace(dacl, sid, access).map_err(|e| step_err("add_allow_ace", e))?;
            win_result(unsafe {
                SetSecurityInfo(
                    protected.key,
                    SE_REGISTRY_KEY,
                    DACL_SECURITY_INFORMATION,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    temp_acl.0 as *const ACL,
                    ptr::null(),
                )
            })
            .map_err(|e| step_err("SetSecurityInfo(dacl)", e))?;
            protected.close_key();

            protected.key = open_registry_key(&protected.path, READ_CONTROL | access)
                .map_err(|e| step_err("RegOpenKeyExW(with temp dacl)", e))?;
            Ok(())
        })();

        match setup {
            Ok(()) => Ok(protected),
            Err(error) => Err(protected.fail(error)),
        }
    }

    fn close_key(&mut self) {
        if !self.key.is_null() {
            unsafe {
                RegCloseKey(self.key);
            }
            self.key = ptr::null_mut();
        }
    }

    fn restore(&mut self) -> io::Result<()> {
        if self.restored {
            return Ok(());
        }
        self.close_key();
        let hkey = open_registry_key(&self.path, READ_CONTROL | WRITE_DAC | WRITE_OWNER)
            .map_err(|e| step_err("RegOpenKeyExW(restore)", e))?;
        let err = unsafe {
            RegSetKeySecurity(
                hkey,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                self.original_sd,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }
        win_result(err).map_err(|e| step_err("RegSetKeySecurity", e))?;
        self.restored = true;
        Ok(())
    }

    fn fail(&mut self, primary: io::Error) -> io::Error {
        match self.restore() {
            Ok(()) => primary,
            Err(restore) => io::Error::new(
                primary.kind(),
                format!("{primary}; additionally failed to restore key security: {restore}"),
            ),
        }
    }
}

impl Drop for ProtectedKey {
    fn drop(&mut self) {
        self.close_key();
        if !self.restored {
            let _ = self.restore();
        }
        if !self.original_sd.is_null() {
            unsafe {
                LocalFree(self.original_sd as _);
            }
            self.original_sd = ptr::null_mut();
        }
    }
}

fn open_registry_key(path: &[u16], access: REG_SAM_FLAGS) -> io::Result<HKEY> {
    let mut hkey: HKEY = ptr::null_mut();
    let err = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, access, &mut hkey) };
    win_result(err)?;
    Ok(hkey)
}

fn combine<T>(result: io::Result<T>, restore: io::Result<()>) -> io::Result<T> {
    match (result, restore) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(restore)) => Err(io::Error::new(
            error.kind(),
            format!("{error}; additionally failed to restore key security: {restore}"),
        )),
    }
}

/// Create `child` under a registry key that does not grant administrators
/// `KEY_CREATE_SUB_KEY`, such as an `MMDevices\Audio\Capture\{endpoint}` key.
///
/// The parent is owned by SYSTEM and its protected DACL only lets
/// administrators read and set values. This enables the ownership privileges,
/// takes ownership briefly, adds a non-inheritable create-subkey ACE, creates
/// the child with the parent's original owner/group/DACL, and restores the
/// parent before returning. The child itself therefore has the same security
/// as one created by the audio service.
pub fn create_protected_subkey(parent: &str, child: &str) -> io::Result<()> {
    let mut protected = ProtectedKey::acquire(parent, KEY_CREATE_SUB_KEY)?;
    let parent_handle = protected.key;
    let original_sd = protected.original_sd;
    let result = (|| -> io::Result<()> {
        let attributes = windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: original_sd,
            bInheritHandle: 0,
        };
        let child = wide(child);
        let mut new_key: HKEY = ptr::null_mut();
        let mut disposition = 0u32;
        let err = unsafe {
            RegCreateKeyExW(
                parent_handle,
                child.as_ptr(),
                0,
                ptr::null(),
                0,
                KEY_QUERY_VALUE,
                &attributes,
                &mut new_key,
                &mut disposition,
            )
        };
        win_result(err).map_err(|e| step_err("RegCreateKeyExW", e))?;
        unsafe {
            RegCloseKey(new_key);
        }
        Ok(())
    })();
    let restore = protected.restore();
    combine(result, restore)
}

/// Relaunch `exe` with `parameters` through the `runas` verb and wait for it.
///
/// `directory` becomes the elevated child's working directory, so relative
/// paths are resolved against the caller's directory rather than System32.
/// Returns the child's exit code, or the Win32 error from `ShellExecuteExW`.
pub fn shell_execute_runas(exe: &str, parameters: &str, directory: &str) -> Result<u32, u32> {
    let verb = wide("runas");
    let file = wide(exe);
    let params = wide(parameters);
    let dir = wide(directory);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: params.as_ptr(),
        lpDirectory: dir.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    let ok = unsafe { ShellExecuteExW(&mut info) };
    if ok == 0 {
        return Err(unsafe { GetLastError() });
    }
    if info.hProcess.is_null() {
        return Ok(0);
    }
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 0u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        Ok(code)
    }
}

/// Show a modal error box. Used by the elevated child so its console can close
/// without hiding the reason for a failure.
pub fn error_box(title: &str, text: &str) {
    let title = wide(title);
    let text = wide(text);
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::{AddAccessAllowedAce, InitializeAcl, ACL_REVISION};

    #[test]
    fn add_allow_ace_appends_a_valid_ace() {
        // SID S-1-5-18 (LOCAL SYSTEM): revision 1, one sub-authority, authority 5.
        let mut sid_bytes = [0u8; 12];
        sid_bytes[0] = 1;
        sid_bytes[1] = 1;
        sid_bytes[7] = 5;
        sid_bytes[8..12].copy_from_slice(&18u32.to_le_bytes());
        let sid = sid_bytes.as_mut_ptr() as *mut c_void;

        let mut original = vec![0u32; 7];
        let old_acl = original.as_mut_ptr() as *mut ACL;
        assert_ne!(
            unsafe { InitializeAcl(old_acl, (original.len() * 4) as u32, ACL_REVISION) },
            0
        );
        assert_ne!(
            unsafe { AddAccessAllowedAce(old_acl, ACL_REVISION, KEY_QUERY_VALUE, sid) },
            0
        );

        let added = add_allow_ace(old_acl, sid, KEY_CREATE_SUB_KEY).unwrap();
        let new_acl = added.0 as *const u8;
        let bytes = unsafe { std::slice::from_raw_parts(new_acl, 16) };
        assert!(
            u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) & KEY_CREATE_SUB_KEY
                != 0
        );
        // The original ACL still has only its own ACE.
        let original_bytes = unsafe { std::slice::from_raw_parts(old_acl as *const u8, 8) };
        assert_eq!(
            u16::from_le_bytes([original_bytes[4], original_bytes[5]]),
            1
        );
    }
}
