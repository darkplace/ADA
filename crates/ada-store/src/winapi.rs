//! Minimal Win32 bindings for confined Builder evidence on Windows.
//!
//! Only this module is allowed to use `unsafe`, and only when compiling for Windows. Every handle
//! is owned through [`OwnedHandle`] until a wrapper proves the object is the expected directory or
//! regular file; only then is it handed to `std::fs::File`. The confined operations always use
//! `NtCreateFile` relative to an already-open parent directory handle, never a reconstructed path.
//! The system DLLs are linked with `raw-dylib` (no extra crate, no lock-file change).
#![allow(unsafe_code)]

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
use std::path::Path;
use std::ptr;

type BOOL = i32;
type HANDLE = *mut core::ffi::c_void;
type NTSTATUS = i32;
type ULONG = u32;

const INVALID_HANDLE_VALUE: *mut core::ffi::c_void = -1isize as *mut core::ffi::c_void;

// Access masks.
const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
const FILE_READ_EA: u32 = 0x0000_0008;
const FILE_TRAVERSE: u32 = 0x0000_0020;
const READ_CONTROL: u32 = 0x0002_0000;
const SYNCHRONIZE: u32 = 0x0010_0000;
const DELETE: u32 = 0x0001_0000;
const FILE_GENERIC_WRITE: u32 = 0x0012_0116;
const DIR_READ_ACCESS: u32 =
    FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | FILE_READ_EA | FILE_TRAVERSE | READ_CONTROL | SYNCHRONIZE;
const DIR_CREATE_ACCESS: u32 = DIR_READ_ACCESS | DELETE;
const FILE_CREATE_ACCESS: u32 = FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | DELETE;
const DELETE_ACCESS: u32 = DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;

// Create options.
const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
const FILE_NON_DIRECTORY_FILE: u32 = 0x0000_0040;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

// Create dispositions.
const FILE_OPEN: u32 = 0x0000_0001;
const FILE_CREATE: u32 = 0x0000_0002;

// Share / attributes / flags.
const FILE_SHARE_ALL: u32 = 0x0000_0007;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const OPEN_EXISTING: u32 = 3;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

// Object attributes / file information classes.
const OBJ_CASE_INSENSITIVE: u32 = 0x0000_0040;
const FILE_ATTRIBUTE_TAG_INFO_CLASS: u32 = 9;
const FILE_DISPOSITION_INFO_CLASS: u32 = 4;

// Security constants.
const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_USER_CLASS: u32 = 1;
const SE_FILE_OBJECT: u32 = 1;
const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
const SE_DACL_PROTECTED: u16 = 0x1000;
const ACL_REVISION: u32 = 2;
const OBJECT_INHERIT_ACE: u32 = 0x1;
const CONTAINER_INHERIT_ACE: u32 = 0x2;
const FILE_ALL_ACCESS: u32 = 0x001F_01FF;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: HANDLE,
    object_name: *mut UnicodeString,
    attributes: u32,
    security_descriptor: *mut core::ffi::c_void,
    security_quality_of_service: *mut core::ffi::c_void,
}

#[repr(C)]
struct IoStatusBlock {
    status: NTSTATUS,
    information: usize,
}

#[repr(C)]
struct FileAttributeTagInfo {
    file_attributes: u32,
    _reparse_tag: u32,
}

#[repr(C)]
struct FileDispositionInfo {
    delete_file: u8,
}

#[repr(C)]
struct Acl {
    revision: u8,
    sbz1: u8,
    acl_size: u16,
    ace_count: u16,
    sbz2: u16,
}

#[repr(C)]
struct SecurityDescriptor {
    revision: u8,
    sbz1: u8,
    control: u16,
    owner: *mut core::ffi::c_void,
    group: *mut core::ffi::c_void,
    sacl: *mut core::ffi::c_void,
    dacl: *mut core::ffi::c_void,
}

#[repr(C)]
struct SidAndAttributes {
    sid: *mut core::ffi::c_void,
    attributes: u32,
}

#[repr(C)]
struct TokenUser {
    user: SidAndAttributes,
}

#[cfg_attr(
    target_arch = "x86",
    link(
        name = "ntdll.dll",
        kind = "raw-dylib",
        modifiers = "+verbatim",
        import_name_type = "undecorated"
    )
)]
#[cfg_attr(
    not(target_arch = "x86"),
    link(name = "ntdll.dll", kind = "raw-dylib", modifiers = "+verbatim")
)]
unsafe extern "system" {
    fn NtCreateFile(
        file_handle: *mut HANDLE,
        desired_access: u32,
        object_attributes: *mut ObjectAttributes,
        io_status_block: *mut IoStatusBlock,
        allocation_size: *mut core::ffi::c_void,
        file_attributes: u32,
        share_access: u32,
        create_disposition: u32,
        create_options: u32,
        ea_buffer: *mut core::ffi::c_void,
        ea_length: u32,
    ) -> NTSTATUS;
    fn RtlNtStatusToDosError(status: NTSTATUS) -> u32;
}

#[cfg_attr(
    target_arch = "x86",
    link(
        name = "kernel32.dll",
        kind = "raw-dylib",
        modifiers = "+verbatim",
        import_name_type = "undecorated"
    )
)]
#[cfg_attr(
    not(target_arch = "x86"),
    link(name = "kernel32.dll", kind = "raw-dylib", modifiers = "+verbatim")
)]
unsafe extern "system" {
    fn CreateFileW(
        file_name: *const u16,
        desired_access: u32,
        share_mode: u32,
        security_attributes: *const core::ffi::c_void,
        creation_disposition: u32,
        flags_and_attributes: u32,
        template_file: HANDLE,
    ) -> HANDLE;
    fn CloseHandle(handle: HANDLE) -> BOOL;
    fn LocalFree(memory: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    fn GetFileInformationByHandleEx(
        file: HANDLE,
        information_class: u32,
        information: *mut core::ffi::c_void,
        buffer_size: u32,
    ) -> BOOL;
    fn SetFileInformationByHandle(
        file: HANDLE,
        information_class: u32,
        information: *const core::ffi::c_void,
        buffer_size: u32,
    ) -> BOOL;
    fn GetCurrentProcess() -> HANDLE;
    fn CreateDirectoryW(path: *const u16, security_attributes: *const core::ffi::c_void) -> BOOL;
    fn DeviceIoControl(
        device: HANDLE,
        control_code: u32,
        in_buffer: *mut core::ffi::c_void,
        in_buffer_size: u32,
        out_buffer: *mut core::ffi::c_void,
        out_buffer_size: u32,
        bytes_returned: *mut u32,
        overlapped: *mut core::ffi::c_void,
    ) -> BOOL;
}

#[cfg_attr(
    target_arch = "x86",
    link(
        name = "advapi32.dll",
        kind = "raw-dylib",
        modifiers = "+verbatim",
        import_name_type = "undecorated"
    )
)]
#[cfg_attr(
    not(target_arch = "x86"),
    link(name = "advapi32.dll", kind = "raw-dylib", modifiers = "+verbatim")
)]
unsafe extern "system" {
    fn OpenProcessToken(process: HANDLE, access: u32, token: *mut HANDLE) -> BOOL;
    fn GetTokenInformation(
        token: HANDLE,
        information_class: u32,
        information: *mut core::ffi::c_void,
        length: u32,
        return_length: *mut u32,
    ) -> BOOL;
    fn InitializeSecurityDescriptor(descriptor: *mut core::ffi::c_void, revision: u32) -> BOOL;
    fn SetSecurityDescriptorDacl(
        descriptor: *mut core::ffi::c_void,
        dacl_present: BOOL,
        dacl: *mut core::ffi::c_void,
        dacl_defaulted: BOOL,
    ) -> BOOL;
    fn SetSecurityDescriptorControl(
        descriptor: *mut core::ffi::c_void,
        control_bits_of_interest: u16,
        control_bits_to_set: u16,
    ) -> BOOL;
    fn MakeSelfRelativeSD(
        absolute: *mut core::ffi::c_void,
        relative: *mut core::ffi::c_void,
        length: *mut u32,
    ) -> BOOL;
    fn InitializeAcl(acl: *mut core::ffi::c_void, length: u32, revision: u32) -> BOOL;
    fn AddAccessAllowedAceEx(
        acl: *mut core::ffi::c_void,
        revision: u32,
        flags: u32,
        mask: u32,
        sid: *mut core::ffi::c_void,
    ) -> BOOL;
    fn GetLengthSid(sid: *mut core::ffi::c_void) -> u32;
    fn SetSecurityInfo(
        handle: HANDLE,
        object_type: u32,
        security_info: u32,
        owner: *mut core::ffi::c_void,
        group: *mut core::ffi::c_void,
        dacl: *mut core::ffi::c_void,
        sacl: *mut core::ffi::c_void,
    ) -> u32;
    fn GetSecurityInfo(
        handle: HANDLE,
        object_type: u32,
        security_info: u32,
        owner: *mut *mut core::ffi::c_void,
        group: *mut *mut core::ffi::c_void,
        dacl: *mut *mut core::ffi::c_void,
        sacl: *mut *mut core::ffi::c_void,
        descriptor: *mut *mut core::ffi::c_void,
    ) -> u32;
    fn GetAclInformation(
        acl: *mut core::ffi::c_void,
        information: *mut core::ffi::c_void,
        length: u32,
        information_class: u32,
    ) -> BOOL;
    fn GetAce(acl: *mut core::ffi::c_void, index: u32, ace: *mut *mut core::ffi::c_void) -> BOOL;
    fn EqualSid(sid1: *mut core::ffi::c_void, sid2: *mut core::ffi::c_void) -> BOOL;
}

struct OwnedHandle(HANDLE);

impl OwnedHandle {
    fn into_file(self) -> File {
        let raw = self.0;
        core::mem::forget(self);
        // SAFETY: `self` uniquely owned this live handle and was forgotten, so `File` becomes the
        // only owner and closes it exactly once.
        unsafe { File::from_raw_handle(raw as RawHandle) }
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 as isize != INVALID_HANDLE_VALUE as isize {
            // SAFETY: this wrapper is the unique owner of the handle, so it is closed once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn wide_null(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

fn handle_of(file: &File) -> HANDLE {
    file.as_raw_handle() as HANDLE
}

fn nt_error(status: NTSTATUS) -> io::Error {
    // SAFETY: RtlNtStatusToDosError is a pure status-code translation taking a scalar.
    let code = unsafe { RtlNtStatusToDosError(status) };
    if code == 0 {
        io::Error::other(format!("NtCreateFile failed with status {status:#x}"))
    } else {
        io::Error::from_raw_os_error(code as i32)
    }
}

fn reparse_rejected() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "refusing to follow a reparse point",
    )
}

struct HandleAttributes {
    attributes: u32,
}

/// Queries the attribute/tag info of an open handle. The tag is deliberately not classified in
/// this crate: every evidence operation uses a strict policy (directories must never be reparse
/// points, creation is exclusive-new, deletion must never touch a link/placeholder target), which
/// is stricter than allowing Microsoft non-surrogate data tags on regular file leaves.
fn query_attributes(handle: HANDLE) -> io::Result<HandleAttributes> {
    let mut info = FileAttributeTagInfo {
        file_attributes: 0,
        _reparse_tag: 0,
    };
    // SAFETY: `info` is a live FILE_ATTRIBUTE_TAG_INFO buffer of its exact size and `handle` is a
    // live file handle opened with attribute-read access.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FILE_ATTRIBUTE_TAG_INFO_CLASS,
            &mut info as *mut FileAttributeTagInfo as *mut core::ffi::c_void,
            size_of::<FileAttributeTagInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(HandleAttributes {
        attributes: info.file_attributes,
    })
}

/// Directory components of evidence roots accept no reparse point of any kind.
fn verify_directory(handle: HANDLE) -> io::Result<()> {
    let info = query_attributes(handle)?;
    if info.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(reparse_rejected());
    }
    if info.attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path is not a directory",
        ));
    }
    Ok(())
}

/// Newly created evidence leaves and deletion targets reject any reparse point (including data
/// tags) so a link or placeholder is never written through or removed by the evidence flow.
fn verify_regular_no_reparse(handle: HANDLE) -> io::Result<()> {
    let info = query_attributes(handle)?;
    if info.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(reparse_rejected());
    }
    if info.attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path is a directory, not a file",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum PrivateKind {
    File,
    Dir,
}

fn current_user_sid() -> io::Result<(Vec<u32>, usize)> {
    let mut raw: HANDLE = ptr::null_mut();
    // SAFETY: OpenProcessToken receives the pseudo current-process handle and a valid out-pointer.
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = OwnedHandle(raw);
    let mut needed: u32 = 0;
    // SAFETY: the first call with a null buffer is the documented size query.
    unsafe {
        GetTokenInformation(
            token.0,
            TOKEN_USER_CLASS,
            ptr::null_mut(),
            0,
            &mut needed,
        );
    }
    if needed == 0 {
        return Err(io::Error::last_os_error());
    }
    let words = (needed as usize).div_ceil(size_of::<u64>());
    let mut buffer = vec![0u64; words];
    let mut returned = needed;
    // SAFETY: `buffer` is aligned and holds `needed` bytes and `returned` is a valid out-param.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TOKEN_USER_CLASS,
            buffer.as_mut_ptr() as *mut core::ffi::c_void,
            needed,
            &mut returned,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the kernel wrote a TOKEN_USER at the start of the aligned buffer.
    let sid = unsafe { (*(buffer.as_ptr() as *const TokenUser)).user.sid };
    if sid.is_null() {
        return Err(io::Error::other("the process token has no user SID"));
    }
    // SAFETY: `sid` points inside the live token buffer and GetLengthSid accepts a valid SID.
    let sid_len = unsafe { GetLengthSid(sid) } as usize;
    if sid_len == 0 {
        return Err(io::Error::other("the user SID is empty"));
    }
    let mut words = vec![0u32; sid_len.div_ceil(4)];
    // SAFETY: both buffers are valid for `sid_len` bytes and the destination is 4-byte aligned.
    unsafe {
        ptr::copy_nonoverlapping(sid as *const u8, words.as_mut_ptr() as *mut u8, sid_len);
    }
    Ok((words, sid_len))
}

fn with_private_security<T>(
    kind: PrivateKind,
    f: impl FnOnce(*mut core::ffi::c_void, *mut core::ffi::c_void) -> io::Result<T>,
) -> io::Result<T> {
    let (sid, sid_len) = current_user_sid()?;
    let acl_size = (size_of::<Acl>() + 8 + sid_len).next_multiple_of(4);
    let mut acl_words = vec![0u32; acl_size / 4];
    let acl_ptr = acl_words.as_mut_ptr() as *mut core::ffi::c_void;
    // SAFETY: `acl_ptr` points to `acl_words`, which is zeroed and large enough for the ACL and one
    // ACE; `acl_size` is its size in bytes.
    let ok = unsafe { InitializeAcl(acl_ptr, acl_size as u32, ACL_REVISION) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let ace_flags = match kind {
        PrivateKind::File => 0,
        PrivateKind::Dir => OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE,
    };
    // SAFETY: the ACL was initialized above and `sid` points to the aligned current-user SID.
    let ok = unsafe {
        AddAccessAllowedAceEx(
            acl_ptr,
            ACL_REVISION,
            ace_flags,
            FILE_ALL_ACCESS,
            sid.as_ptr() as *mut core::ffi::c_void,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: all-zero is valid for this plain C struct before initialization.
    let mut sd: SecurityDescriptor = unsafe { core::mem::zeroed() };
    // SAFETY: `sd` is a live SECURITY_DESCRIPTOR and the revision is the standard one.
    let ok = unsafe {
        InitializeSecurityDescriptor(
            &mut sd as *mut SecurityDescriptor as *mut core::ffi::c_void,
            SECURITY_DESCRIPTOR_REVISION,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `sd` was initialized and `acl_ptr` points to the live ACL.
    let ok = unsafe {
        SetSecurityDescriptorDacl(
            &mut sd as *mut SecurityDescriptor as *mut core::ffi::c_void,
            1,
            acl_ptr,
            0,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `sd` was initialized and the control bits are valid.
    let ok = unsafe {
        SetSecurityDescriptorControl(
            &mut sd as *mut SecurityDescriptor as *mut core::ffi::c_void,
            SE_DACL_PROTECTED,
            SE_DACL_PROTECTED,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut relative_len: u32 = 0;
    // SAFETY: the first call with a null output is the documented size query.
    unsafe {
        MakeSelfRelativeSD(
            &mut sd as *mut SecurityDescriptor as *mut core::ffi::c_void,
            ptr::null_mut(),
            &mut relative_len,
        );
    }
    if relative_len == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut relative = vec![0u8; relative_len as usize];
    // SAFETY: `relative` holds `relative_len` bytes and `relative_len` is its exact capacity.
    let ok = unsafe {
        MakeSelfRelativeSD(
            &mut sd as *mut SecurityDescriptor as *mut core::ffi::c_void,
            relative.as_mut_ptr() as *mut core::ffi::c_void,
            &mut relative_len,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    f(relative.as_mut_ptr() as *mut core::ffi::c_void, acl_ptr)
}

fn open_relative_raw(
    parent: &File,
    name: &str,
    desired_access: u32,
    disposition: u32,
    options: u32,
    attributes: u32,
    private: Option<PrivateKind>,
) -> io::Result<File> {
    if !crate::builder::valid_component(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid path component",
        ));
    }
    let wide: Vec<u16> = name.encode_utf16().collect();
    if wide.len() * 2 > u16::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path component is too long",
        ));
    }
    let mut unicode = UnicodeString {
        length: (wide.len() * 2) as u16,
        maximum_length: (wide.len() * 2) as u16,
        buffer: wide.as_ptr() as *mut u16,
    };
    let parent_handle = handle_of(parent);
    let mut call = |security_descriptor: *mut core::ffi::c_void, handle_out: &mut HANDLE| -> NTSTATUS {
        let mut object = ObjectAttributes {
            length: size_of::<ObjectAttributes>() as u32,
            root_directory: parent_handle,
            object_name: &mut unicode as *mut UnicodeString,
            attributes: OBJ_CASE_INSENSITIVE,
            security_descriptor,
            security_quality_of_service: ptr::null_mut(),
        };
        let mut iosb = IoStatusBlock {
            status: 0,
            information: 0,
        };
        // SAFETY: every pointer refers to a live, correctly sized structure for this call; the
        // parent handle is owned by the caller and the child name is a single validated component.
        unsafe {
            NtCreateFile(
                handle_out,
                desired_access,
                &mut object,
                &mut iosb,
                ptr::null_mut(),
                attributes,
                FILE_SHARE_ALL,
                disposition,
                options,
                ptr::null_mut(),
                0,
            )
        }
    };
    let mut handle: HANDLE = ptr::null_mut();
    let status = match private {
        Some(kind) => with_private_security(kind, |sd, _| Ok(call(sd, &mut handle)))?,
        None => call(ptr::null_mut(), &mut handle),
    };
    if status < 0 {
        return Err(nt_error(status));
    }
    if handle.is_null() || handle as isize == INVALID_HANDLE_VALUE as isize {
        return Err(io::Error::other("NtCreateFile returned no handle"));
    }
    Ok(OwnedHandle(handle).into_file())
}

/// Opens a user-supplied folder as a directory handle without following a reparse point.
pub(crate) fn open_root_dir(path: &Path) -> io::Result<File> {
    let wide = wide_null(path.as_os_str());
    // SAFETY: the path buffer is NUL-terminated UTF-16 alive for the call; null template/security.
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            DIR_READ_ACCESS,
            FILE_SHARE_ALL,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if raw.is_null() || raw as isize == INVALID_HANDLE_VALUE as isize {
        return Err(io::Error::last_os_error());
    }
    let owned = OwnedHandle(raw);
    verify_directory(owned.0)?;
    Ok(owned.into_file())
}

/// Opens a single child directory relative to `parent`, rejecting any reparse point.
pub(crate) fn open_dir_nofollow(parent: &File, name: &str) -> io::Result<File> {
    let file = open_relative_raw(
        parent,
        name,
        DIR_READ_ACCESS,
        FILE_OPEN,
        FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
        0,
        None,
    )?;
    verify_directory(handle_of(&file))?;
    Ok(file)
}

/// Creates a new child directory relative to `parent` with a private DACL.
pub(crate) fn create_dir_nofollow(parent: &File, name: &str) -> io::Result<File> {
    let file = open_relative_raw(
        parent,
        name,
        DIR_CREATE_ACCESS,
        FILE_CREATE,
        FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
        0,
        Some(PrivateKind::Dir),
    )?;
    if let Err(error) = verify_directory(handle_of(&file)) {
        let _ = mark_delete_on_close(&file);
        return Err(error);
    }
    Ok(file)
}

/// Creates a brand-new private file relative to `parent` without following links.
pub(crate) fn create_file_nofollow(parent: &File, name: &str) -> io::Result<File> {
    let file = open_relative_raw(
        parent,
        name,
        FILE_CREATE_ACCESS,
        FILE_CREATE,
        FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
        FILE_ATTRIBUTE_NORMAL,
        Some(PrivateKind::File),
    )?;
    if let Err(error) = verify_regular_no_reparse(handle_of(&file)) {
        let _ = mark_delete_on_close(&file);
        return Err(error);
    }
    Ok(file)
}

/// Marks an open handle for deletion when it closes.
pub(crate) fn mark_delete_on_close(file: &File) -> io::Result<()> {
    let info = FileDispositionInfo { delete_file: 1 };
    // SAFETY: `info` is the correctly sized FILE_DISPOSITION_INFO and the handle is live.
    let ok = unsafe {
        SetFileInformationByHandle(
            handle_of(file),
            FILE_DISPOSITION_INFO_CLASS,
            &info as *const FileDispositionInfo as *const core::ffi::c_void,
            size_of::<FileDispositionInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Deletes `name` beneath `parent` by opening the object relative to the handle, rejecting reparse
/// points and marking the opened handle itself for deletion.
pub(crate) fn unlink_file_at(parent: &File, name: &str) -> io::Result<()> {
    let file = open_relative_raw(
        parent,
        name,
        DELETE_ACCESS,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
        0,
        None,
    )?;
    verify_regular_no_reparse(handle_of(&file))?;
    mark_delete_on_close(&file)?;
    drop(file);
    Ok(())
}


