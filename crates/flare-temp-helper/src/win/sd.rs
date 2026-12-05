//! Security descriptors: the pipe's and the PCI mutex's from SDDL, a SID as text, and the checks on who owns the pipe
//! and who may write the service's folder (rules 1480 and 1481).

use std::io;

use windows_sys::Win32::Foundation::{HLOCAL, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation, GetAce,
    GetAclInformation, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
};

use super::wide;

/// The service's pipe: owned by SYSTEM (set here: a LocalSystem process would otherwise make Administrators the
/// owner), full control for SYSTEM, read only for interactive users (`GR` holds no right to create a pipe instance or
/// to write). Protected, so nothing is inherited.
pub const SERVICE_PIPE_SDDL: &str = "O:SYG:SYD:P(A;;GA;;;SY)(A;;GR;;;IU)";

/// `Global\Access_PCI` with LibreHardwareMonitor's own ACL (`Mutexes.cs`: Everyone, full control), so a monitor that
/// opens it after the service made it still can.
pub const PCI_MUTEX_SDDL: &str = "D:(A;;GA;;;WD)";
pub const PCI_MUTEX: &str = r"Global\Access_PCI";

/// SYSTEM.
pub const SYSTEM_SID: &str = "S-1-5-18";
/// Builtin Administrators.
pub const ADMINS_SID: &str = "S-1-5-32-544";
/// TrustedInstaller (NT SERVICE\TrustedInstaller), owner of Program Files.
pub const TRUSTED_INSTALLER_SID: &str =
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
/// CREATOR OWNER: on an inheritable ACE it stands for whoever creates the child (only an admin can, here).
pub const CREATOR_OWNER_SID: &str = "S-1-3-0";

/// A security descriptor made from SDDL, freed on drop.
pub struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    pub fn from_sddl(sddl: &str) -> io::Result<Descriptor> {
        let w = wide(sddl);
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `w` is NUL-terminated and outlives the call; `sd` receives a LocalAlloc'd descriptor.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || sd.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Descriptor(sd))
    }

    /// Attributes pointing at this descriptor (not inheritable); valid while `self` lives.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: the descriptor came from the SDDL conversion and is freed once.
        unsafe { LocalFree(self.0 as HLOCAL) };
    }
}

/// The allow and deny ACEs of a DACL, in order. A DACL that cannot be read whole is an error (the folder check fails
/// closed); ACE types other than allow and deny (object ACEs, callbacks; they do not occur on files) count as allowing
/// everything to an unknown SID, so they fail that check too.
///
/// # Safety
/// `dacl` must point at a valid ACL for the duration of the call.
pub unsafe fn dacl_aces(dacl: *mut ACL) -> Result<Vec<Ace>, String> {
    // SAFETY: an all-zero ACL_SIZE_INFORMATION is valid for the out-parameter.
    let mut info: ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the caller vouches for `dacl`; `info` holds the size given.
    let ok = unsafe {
        GetAclInformation(
            dacl,
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    };
    if ok == 0 {
        return Err("could not read the ACL".into());
    }
    let mut v = Vec::new();
    for i in 0..info.AceCount {
        let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: `i` is below the ACL's count; `ace` receives a pointer into the ACL.
        if unsafe { GetAce(dacl, i, &mut ace) } == 0 || ace.is_null() {
            return Err(format!("could not read ACE {i}"));
        }
        // SAFETY: `ace` points at an ACE inside the ACL; allow (0) and deny (1) share ACCESS_ALLOWED_ACE's layout,
        // and its SID starts at SidStart.
        let (allow, mask, sid) = unsafe {
            let head = &*(ace as *const ACE_HEADER);
            let a = &*(ace as *const ACCESS_ALLOWED_ACE);
            match head.AceType {
                0 | 1 => (
                    head.AceType == 0,
                    a.Mask,
                    sid_text((&a.SidStart as *const u32).cast_mut().cast()),
                ),
                _ => (true, u32::MAX, Some(String::from("?"))),
            }
        };
        v.push(Ace {
            allow,
            mask,
            sid: sid.unwrap_or_default(),
        });
    }
    Ok(v)
}

/// A SID as `S-1-...` text.
///
/// # Safety
/// `sid` must point at a valid SID for the duration of the call.
pub unsafe fn sid_text(sid: PSID) -> Option<String> {
    if sid.is_null() {
        return None;
    }
    let mut s: *mut u16 = std::ptr::null_mut();
    // SAFETY: the caller vouches for `sid`; `s` receives a LocalAlloc'd string.
    if unsafe { ConvertSidToStringSidW(sid, &mut s) } == 0 || s.is_null() {
        return None;
    }
    // SAFETY: `s` is a NUL-ended string from the call above; it is read up to the NUL, then freed once.
    let text = unsafe {
        let len = (0..).take_while(|&i| *s.add(i) != 0).count();
        let t = String::from_utf16_lossy(std::slice::from_raw_parts(s, len));
        LocalFree(s as HLOCAL);
        t
    };
    Some(text)
}

/// Rule 1481: Flare trusts a frame only from a pipe whose owner is SYSTEM. A program of the user that made the pipe
/// name first cannot set that owner.
pub fn owner_is_system(owner: &str) -> bool {
    owner == SYSTEM_SID
}

/// The rights that let a SID change or replace the folder or the exe (write, append, attributes, extended attributes,
/// delete, delete child, change the ACL or the owner, generic write or all).
pub const WRITE_RIGHTS: u32 = 0x0002
    | 0x0004
    | 0x0010
    | 0x0040
    | 0x0100
    | 0x0001_0000
    | 0x0004_0000
    | 0x0008_0000
    | 0x1000_0000
    | 0x4000_0000;

/// One ACE of a DACL: its type (0 allow, 1 deny, others ignored), its mask and its SID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ace {
    pub allow: bool,
    pub mask: u32,
    pub sid: String,
}

/// Rule 1480: the service's folder and exe may be written only by SYSTEM, Administrators or TrustedInstaller (and
/// CREATOR OWNER, which stands for one of them there), and must be owned by one of them. `None` is a NULL DACL
/// (everyone full control). Err names the first SID that may write.
pub fn admin_only(owner: &str, dacl: Option<&[Ace]>) -> Result<(), String> {
    let trusted = |s: &str| {
        matches!(
            s,
            SYSTEM_SID | ADMINS_SID | TRUSTED_INSTALLER_SID | CREATOR_OWNER_SID
        )
    };
    if !matches!(owner, SYSTEM_SID | ADMINS_SID | TRUSTED_INSTALLER_SID) {
        return Err(format!("owned by {owner}"));
    }
    let Some(aces) = dacl else {
        return Err("no DACL: everyone may write".into());
    };
    match aces
        .iter()
        .find(|a| a.allow && a.mask & WRITE_RIGHTS != 0 && !trusted(&a.sid))
    {
        Some(a) => Err(format!("{} may write ({:#x})", a.sid, a.mask)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The client accepts SYSTEM only: not Administrators (a LocalSystem process's default owner), not a user.
    #[test]
    fn only_a_system_owned_pipe_is_trusted() {
        assert!(owner_is_system("S-1-5-18"));
        assert!(!owner_is_system("S-1-5-32-544"));
        assert!(!owner_is_system("S-1-5-21-1-2-3-1001"));
        assert!(!owner_is_system(""));
    }

    /// Rule 1481: the descriptor Windows builds from the pipe's SDDL is owned by SYSTEM, and its only other ACE gives
    /// interactive users generic read: no write, no right to create a pipe instance.
    #[test]
    fn the_service_pipe_is_system_owned_and_read_only_for_users() {
        use windows_sys::Win32::Security::{GetSecurityDescriptorDacl, GetSecurityDescriptorOwner};
        const GENERIC_READ: u32 = 0x8000_0000;
        const GENERIC_ALL: u32 = 0x1000_0000;
        const FILE_CREATE_PIPE_INSTANCE: u32 = 0x0004;
        let d = Descriptor::from_sddl(SERVICE_PIPE_SDDL).unwrap();
        let mut owner: PSID = std::ptr::null_mut();
        let mut defaulted = 0;
        let (mut present, mut dacl) = (0, std::ptr::null_mut());
        // SAFETY: a live descriptor; the out-pointers point into it and are read while `d` lives.
        let (owner, aces) = unsafe {
            assert!(GetSecurityDescriptorOwner(d.0, &mut owner, &mut defaulted) != 0);
            assert!(GetSecurityDescriptorDacl(d.0, &mut present, &mut dacl, &mut defaulted) != 0);
            assert!(present != 0 && !dacl.is_null(), "a DACL, not a NULL one");
            (sid_text(owner).unwrap(), dacl_aces(dacl).unwrap())
        };
        assert_eq!(owner, SYSTEM_SID);
        let interactive = "S-1-5-4";
        assert_eq!(
            aces,
            vec![
                Ace {
                    allow: true,
                    mask: GENERIC_ALL,
                    sid: SYSTEM_SID.into()
                },
                Ace {
                    allow: true,
                    mask: GENERIC_READ,
                    sid: interactive.into()
                },
            ]
        );
        let users = &aces[1];
        assert_eq!(users.mask & (WRITE_RIGHTS | FILE_CREATE_PIPE_INSTANCE), 0);
        assert!(Descriptor::from_sddl(PCI_MUTEX_SDDL).is_ok());
    }

    fn ace(sid: &str, mask: u32) -> Ace {
        Ace {
            allow: true,
            mask,
            sid: sid.into(),
        }
    }

    /// Program Files' own ACL (read on Windows 11, 2026-12-05): TrustedInstaller full, SYSTEM and Administrators
    /// modify or full, Users and the app packages read and execute, CREATOR OWNER full on children.
    #[test]
    fn program_files_acl_is_admin_only_and_a_user_write_is_refused() {
        let pf = vec![
            ace(TRUSTED_INSTALLER_SID, 0x001F_01FF),
            ace(SYSTEM_SID, 0x001F_01FF),
            ace(ADMINS_SID, 0x001F_01FF),
            ace("S-1-5-32-545", 0x0012_00A9),
            ace(CREATOR_OWNER_SID, 0x1000_0000),
            ace("S-1-15-2-1", 0x0012_00A9),
        ];
        assert_eq!(admin_only(TRUSTED_INSTALLER_SID, Some(&pf)), Ok(()));
        assert_eq!(admin_only(ADMINS_SID, Some(&pf)), Ok(()));
        let mut users_write = pf.clone();
        users_write.push(ace("S-1-5-32-545", 0x0002));
        assert!(
            admin_only(ADMINS_SID, Some(&users_write))
                .unwrap_err()
                .contains("S-1-5-32-545")
        );
        let mut auth_modify = pf.clone();
        auth_modify.push(ace("S-1-5-11", 0x0013_01BF));
        assert!(admin_only(ADMINS_SID, Some(&auth_modify)).is_err());
        // A deny ACE never opens anything; a NULL DACL and a user owner are refused.
        let mut deny = pf.clone();
        deny.push(Ace {
            allow: false,
            mask: 0x1F_01FF,
            sid: "S-1-1-0".into(),
        });
        assert_eq!(admin_only(ADMINS_SID, Some(&deny)), Ok(()));
        assert!(admin_only(ADMINS_SID, None).is_err());
        assert!(admin_only("S-1-5-21-1-2-3-1001", Some(&pf)).is_err());
    }
}
