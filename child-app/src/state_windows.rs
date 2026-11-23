use std::{
    io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, HANDLE},
    Security::{
        ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAce,
        Authorization::{SE_FILE_OBJECT, SetNamedSecurityInfoW},
        DACL_SECURITY_INFORMATION, GetTokenInformation, InitializeAcl,
        PROTECTED_DACL_SECURITY_INFORMATION, PSID, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    },
    Storage::FileSystem::FILE_ALL_ACCESS,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

struct UserToken {
    // TOKEN_USER contains a pointer to the SID bytes inside this allocation.
    buffer: Vec<usize>,
}

impl UserToken {
    fn current() -> io::Result<Self> {
        let mut handle: HANDLE = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = unsafe { OwnedHandle::from_raw_handle(handle) };
        // The buffer is aligned for TOKEN_USER and large enough for a maximum-length SID.
        let capacity = size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize;
        let mut buffer = vec![0; capacity.div_ceil(size_of::<usize>())];
        let mut written = 0;
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buffer.as_mut_ptr().cast(),
                capacity as u32,
                &mut written,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { buffer })
    }

    fn sid(&self) -> PSID {
        unsafe { self.buffer.as_ptr().cast::<TOKEN_USER>().read().User.Sid }
    }
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

pub fn restrict_to_user(path: &Path) -> io::Result<()> {
    let user = UserToken::current()?;
    const ACL_CAPACITY: usize = size_of::<ACL>()
        + std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart)
        + SECURITY_MAX_SID_SIZE as usize;
    let mut storage = [0u32; ACL_CAPACITY.div_ceil(size_of::<u32>())];
    let acl = storage.as_mut_ptr().cast();
    if unsafe { InitializeAcl(acl, size_of_val(&storage) as u32, ACL_REVISION) } == 0
        || unsafe { AddAccessAllowedAce(acl, ACL_REVISION, FILE_ALL_ACCESS, user.sid()) } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let status = unsafe {
        SetNamedSecurityInfoW(
            wide_path(path).as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            acl,
            null(),
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::GetNamedSecurityInfoW, EqualSid, GetAce, GetSecurityDescriptorControl,
            SE_DACL_PROTECTED,
        },
    };

    #[test]
    fn secret_replacement_keeps_only_the_current_users_ace() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("key.pem");
        std::fs::write(&path, b"previous").unwrap();
        super::super::write_secret(&path, b"new").unwrap();
        assert_owner_only(&path);
    }

    #[test]
    fn policy_replacement_keeps_only_the_current_users_ace() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("policy.json");
        std::fs::write(&path, b"previous").unwrap();
        crate::policy::save(
            home.path(),
            &crate::policy::load(home.path(), Vec::new()).revision,
            super::super::EMPTY_POLICY.as_bytes(),
        )
        .unwrap();
        assert_owner_only(&path);
    }

    fn assert_owner_only(path: &Path) {
        let mut acl = null_mut();
        let mut descriptor = null_mut();
        let status = unsafe {
            GetNamedSecurityInfoW(
                wide_path(path).as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(status, ERROR_SUCCESS);
        let user = UserToken::current().unwrap();
        unsafe {
            assert!(!acl.is_null());
            assert_eq!((*acl).AceCount, 1);
            let mut entry = null_mut();
            assert_ne!(GetAce(acl, 0, &mut entry), 0);
            let ace = &mut *entry.cast::<ACCESS_ALLOWED_ACE>();
            assert_eq!(ace.Header.AceType, 0); // ACCESS_ALLOWED_ACE_TYPE
            assert_eq!(ace.Mask, FILE_ALL_ACCESS);
            assert_ne!(EqualSid((&raw mut ace.SidStart).cast(), user.sid()), 0);
            let (mut control, mut revision) = (0, 0);
            assert_ne!(
                GetSecurityDescriptorControl(descriptor, &mut control, &mut revision),
                0
            );
            assert_ne!(control & SE_DACL_PROTECTED, 0);
            LocalFree(descriptor);
        }
    }
}
