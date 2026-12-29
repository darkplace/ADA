//! Minimal Win32 bindings for the Windows system probes, process queries/liveness, the IDA Pro
//! named-pipe client, desktop notifications and the desktop opener.
//!
//! Only this module is allowed to use `unsafe`, and only when compiling for Windows. The crate
//! links the system DLLs directly with `raw-dylib` (no extra crate, no lock-file change) and every
//! wrapper below validates the handle/return value before exposing safe Rust types.
//!
//! On x86 the raw-dylib link uses `import_name_type = "undecorated"` like `windows-link`, because
//! the Win32 DLLs export the undecorated names while `extern "system"` on x86 is stdcall.
#![allow(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

type BOOL = i32;
type HANDLE = *mut core::ffi::c_void;
type HINSTANCE = *mut core::ffi::c_void;
type HMODULE = *mut core::ffi::c_void;
type HPCON = *mut core::ffi::c_void;
type HRESULT = i32;

const INVALID_HANDLE_VALUE: isize = -1;
const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const PROCESS_VM_READ: u32 = 0x0010;
const COMPUTER_NAME_DNS_HOSTNAME: i32 = 1;
const SW_SHOWNORMAL: i32 = 1;
const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_USER_CLASS: u32 = 1;
/// `TOKEN_INFORMATION_CLASS` values used to inspect elevation without spawning a shell.
const TOKEN_ELEVATION_CLASS: u32 = 20;
const TOKEN_INTEGRITY_LEVEL_CLASS: u32 = 25;
const TOKEN_IS_APP_CONTAINER_CLASS: u32 = 29;
const ACL_REVISION: u32 = 2;
const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
const OBJECT_INHERIT_ACE: u32 = 0x1;
const CONTAINER_INHERIT_ACE: u32 = 0x2;
const SE_FILE_OBJECT: u32 = 1;
const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
const PROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x8000_0000;

const STILL_ACTIVE: u32 = 259;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_BROKEN_PIPE: u32 = 109;
const ERROR_SEM_TIMEOUT: u32 = 121;
const ERROR_PIPE_BUSY: u32 = 231;
const ERROR_PIPE_NOT_CONNECTED: u32 = 233;
/// Same numeric code as `ERROR_NO_DATA`, typed for `u32` error-code matches.
const ERROR_NO_DATA_U32: u32 = ERROR_NO_DATA as u32;
const ERROR_IO_PENDING: u32 = 997;
const ERROR_NOT_FOUND: u32 = 1168;
const STATUS_INFO_LENGTH_MISMATCH: NTSTATUS = 0xC000_0004u32 as i32;
const STATUS_BUFFER_TOO_SMALL: NTSTATUS = 0xC000_0023u32 as i32;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const WAIT_NAMED_PIPE_TIMEOUT_MS: u32 = 1000;
const CANCEL_WAIT_MS: u32 = 1000;
const PIPE_PREFIX: &str = r"\\.\pipe\ada-ida-";
const PIPE_NAME_HEX_LEN: usize = 16;
const HWND_MESSAGE_VALUE: isize = -3;
const NIM_ADD: u32 = 0x0000_0000;
const NIM_MODIFY: u32 = 0x0000_0001;
const NIM_DELETE: u32 = 0x0000_0002;
const NIF_ICON: u32 = 0x0000_0002;
const NIF_TIP: u32 = 0x0000_0004;
const NIF_INFO: u32 = 0x0000_0010;
const NIIF_INFO: u32 = 0x0000_0001;
/// winuser.h `IDI_APPLICATION` (predefined shell icon id `3`).
const IDI_APPLICATION: usize = 3;
/// Command lines are capped to 32767 UTF-16 units plus the returned `UNICODE_STRING` header.
const MAX_COMMAND_LINE_BYTES: usize = 128 * 1024;

#[repr(C)]
#[allow(dead_code)]
struct FileTime {
    low: u32,
    high: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct SystemInfo {
    /// Union of `dwOemId` and `{ wProcessorArchitecture, wReserved }` (both 32 bits).
    oem_id: u32,
    page_size: u32,
    minimum_application_address: *mut core::ffi::c_void,
    maximum_application_address: *mut core::ffi::c_void,
    active_processor_mask: usize,
    number_of_processors: u32,
    processor_type: u32,
    allocation_granularity: u32,
    processor_level: u16,
    processor_revision: u16,
}

#[repr(C)]
#[allow(dead_code)]
struct MemoryStatusEx {
    length: u32,
    memory_load: u32,
    total_phys: u64,
    avail_phys: u64,
    total_page_file: u64,
    avail_page_file: u64,
    total_virtual: u64,
    avail_virtual: u64,
    avail_extended_virtual: u64,
}

#[repr(C)]
#[allow(dead_code)]
struct ProcessEntry32W {
    size: u32,
    usage: u32,
    process_id: u32,
    default_heap_id: usize,
    module_id: u32,
    threads: u32,
    parent_process_id: u32,
    priority_class_base: i32,
    flags: u32,
    exe_file: [u16; 260],
}

#[repr(C)]
#[allow(dead_code)]
struct ProcessMemoryCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
}

/// Windows OS version `(major, minor, build)` from `RtlGetVersion` (ntdll). `None` when the
/// API fails instead of inventing a version.
#[repr(C)]
struct OsVersionInfoW {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform_id: u32,
    csd_version: [u16; 128],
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
    fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
}

pub fn os_version() -> Option<(u32, u32, u32)> {
    // SAFETY: all-zero is valid for this plain C struct and `size` is set before the call.
    let mut info: OsVersionInfoW = unsafe { core::mem::zeroed() };
    info.size = size_of::<OsVersionInfoW>() as u32;
    // SAFETY: `info` is a live, correctly sized buffer and the call only writes into it.
    let status = unsafe { RtlGetVersion(&mut info) };
    (status == 0 && info.major > 0).then_some((info.major, info.minor, info.build))
}

/// Windows product name from `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProductName`
/// through `RegGetValueW`. `None` when the registry read fails; PowerShell is never needed.
pub fn product_name() -> Option<String> {
    const HKEY_LOCAL_MACHINE: usize = 0x8000_0002;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    let subkey = wide_null(OsStr::new("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"));
    let value = wide_null(OsStr::new("ProductName"));
    let mut buffer = [0u16; 512];
    let mut size = (buffer.len() * size_of::<u16>()) as u32;
    // SAFETY: the subkey/value are NUL-terminated UTF-16 buffers, the output buffer holds
    // `size` bytes and `size` points to a valid u32; the predefined HKEY needs no close.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE as HANDLE,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            buffer.as_mut_ptr() as *mut core::ffi::c_void,
            &mut size,
        )
    };
    if status != 0 || size == 0 {
        return None;
    }
    let name = wide_to_string(&buffer);
    let trimmed = name.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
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
    fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> BOOL;
    fn GetProcessTimes(
        process: HANDLE,
        creation: *mut FileTime,
        exit: *mut FileTime,
        kernel: *mut FileTime,
        user: *mut FileTime,
    ) -> BOOL;
    fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> BOOL;
    fn GetComputerNameExW(name_type: i32, buffer: *mut u16, size: *mut u32) -> BOOL;
    fn GetCurrentProcess() -> HANDLE;
    fn GetSystemInfo(info: *mut SystemInfo);
    fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> HANDLE;
    fn Process32FirstW(snapshot: HANDLE, entry: *mut ProcessEntry32W) -> BOOL;
    fn Process32NextW(snapshot: HANDLE, entry: *mut ProcessEntry32W) -> BOOL;
    fn OpenProcess(access: u32, inherit: BOOL, process_id: u32) -> HANDLE;
    fn QueryFullProcessImageNameW(
        process: HANDLE,
        flags: u32,
        buffer: *mut u16,
        size: *mut u32,
    ) -> BOOL;
    fn CloseHandle(handle: HANDLE) -> BOOL;
}

#[cfg_attr(
    target_arch = "x86",
    link(
        name = "psapi.dll",
        kind = "raw-dylib",
        modifiers = "+verbatim",
        import_name_type = "undecorated"
    )
)]
#[cfg_attr(
    not(target_arch = "x86"),
    link(name = "psapi.dll", kind = "raw-dylib", modifiers = "+verbatim")
)]
unsafe extern "system" {
    fn GetProcessMemoryInfo(
        process: HANDLE,
        counters: *mut ProcessMemoryCounters,
        cb: u32,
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
    fn RegGetValueW(
        hkey: HANDLE,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut core::ffi::c_void,
        size: *mut u32,
    ) -> i32;
    fn OpenProcessToken(process: HANDLE, access: u32, token: *mut HANDLE) -> BOOL;
    fn GetTokenInformation(
        token: HANDLE,
        class: u32,
        info: *mut core::ffi::c_void,
        length: u32,
        return_length: *mut u32,
    ) -> BOOL;
    fn GetLengthSid(sid: *mut core::ffi::c_void) -> u32;
    fn InitializeAcl(acl: *mut core::ffi::c_void, length: u32, revision: u32) -> BOOL;
    fn AddAccessAllowedAceEx(
        acl: *mut core::ffi::c_void,
        revision: u32,
        flags: u32,
        mask: u32,
        sid: *mut core::ffi::c_void,
    ) -> BOOL;
    fn SetNamedSecurityInfoW(
        name: *const u16,
        object_type: i32,
        security_info: u32,
        owner: *mut core::ffi::c_void,
        group: *mut core::ffi::c_void,
        dacl: *mut core::ffi::c_void,
        sacl: *mut core::ffi::c_void,
    ) -> u32;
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
    fn NtQueryInformationProcess(
        process: HANDLE,
        class: u32,
        info: *mut core::ffi::c_void,
        length: u32,
        return_length: *mut u32,
    ) -> i32;
}

#[repr(C)]
#[allow(dead_code)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[repr(C)]
#[allow(dead_code)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

/// Modern `NOTIFYICONDATAW` (`cbSize` = full struct size, Vista+ layout).
#[repr(C)]
#[allow(dead_code)]
struct NotifyIconDataW {
    cb_size: u32,
    window: HANDLE,
    id: u32,
    flags: u32,
    callback_message: u32,
    icon: HANDLE,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid_item: Guid,
    balloon_icon: HANDLE,
}

#[cfg_attr(
    target_arch = "x86",
    link(
        name = "shell32.dll",
        kind = "raw-dylib",
        modifiers = "+verbatim",
        import_name_type = "undecorated"
    )
)]
#[cfg_attr(
    not(target_arch = "x86"),
    link(name = "shell32.dll", kind = "raw-dylib", modifiers = "+verbatim")
)]
unsafe extern "system" {
    fn ShellExecuteW(
        window: *mut core::ffi::c_void,
        operation: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show: i32,
    ) -> HINSTANCE;
    fn Shell_NotifyIconW(message: u32, data: *const NotifyIconDataW) -> BOOL;
}

#[cfg_attr(
    target_arch = "x86",
    link(
        name = "user32.dll",
        kind = "raw-dylib",
        modifiers = "+verbatim",
        import_name_type = "undecorated"
    )
)]
#[cfg_attr(
    not(target_arch = "x86"),
    link(name = "user32.dll", kind = "raw-dylib", modifiers = "+verbatim")
)]
unsafe extern "system" {
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: HANDLE,
        menu: HANDLE,
        instance: HINSTANCE,
        param: *mut core::ffi::c_void,
    ) -> HANDLE;
    fn DestroyWindow(window: HANDLE) -> BOOL;
    fn LoadIconW(instance: HINSTANCE, name: *const u16) -> HANDLE;
}

struct MessageWindow(HANDLE);

impl Drop for MessageWindow {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the message-only window was created on this thread by CreateWindowExW and
            // is destroyed exactly once while the wrapper still owns it.
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }
}

/// Owns one Win32 kernel handle (process, thread, job, pipe end) and closes it exactly once.
pub(crate) struct OwnedHandle(HANDLE);

fn valid_handle(handle: HANDLE) -> bool {
    !handle.is_null() && handle as isize != INVALID_HANDLE_VALUE
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if valid_handle(self.0) {
            // SAFETY: this wrapper owns the handle exclusively, so it is closed exactly once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

impl OwnedHandle {
    fn raw(&self) -> HANDLE {
        self.0
    }

    /// Transfers ownership of a valid pipe handle to a `std::fs::File` so the session's reader
    /// and writer threads can use the same `Read`/`Write` code as on Unix.
    pub(crate) fn into_file(self) -> File {
        let raw = self.0;
        core::mem::forget(self);
        // SAFETY: `self` owned this valid handle exclusively and is forgotten without closing it,
        // so `File` becomes the only owner and closes it once when dropped.
        unsafe { File::from_raw_handle(raw as RawHandle) }
    }
}

fn wide_to_string(buffer: &[u16]) -> String {
    let len = buffer.iter().position(|unit| *unit == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

fn wide_null(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// Cumulative CPU ticks `(idle, kernel, user)` from `GetSystemTimes`. `kernel` already includes
/// `idle` on Windows; `None` when the API fails instead of returning invented zeros.
pub fn system_times() -> Option<(u64, u64, u64)> {
    let mut idle = FileTime { low: 0, high: 0 };
    let mut kernel = FileTime { low: 0, high: 0 };
    let mut user = FileTime { low: 0, high: 0 };
    // SAFETY: all three pointers reference initialized FILETIME values that stay alive for the
    // duration of the call; GetSystemTimes only writes into them.
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        return None;
    }
    let ticks = |time: &FileTime| (u64::from(time.high) << 32) | u64::from(time.low);
    Some((ticks(&idle), ticks(&kernel), ticks(&user)))
}

/// Physical memory `(total, available)` bytes from `GlobalMemoryStatusEx`.
pub fn memory_status() -> Option<(u64, u64)> {
    // SAFETY: all-zero is valid for this plain C struct and the first field is overwritten with
    // its exact size before the call.
    let mut status: MemoryStatusEx = unsafe { core::mem::zeroed() };
    status.length = size_of::<MemoryStatusEx>() as u32;
    // SAFETY: `status` is a live, correctly sized MEMORYSTATUSEX buffer.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then_some((status.total_phys, status.avail_phys))
}

/// DNS hostname from `GetComputerNameExW(ComputerNameDnsHostname)`.
pub fn computer_name() -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    // SAFETY: the buffer holds `size` UTF-16 code units and `size` points to a valid u32.
    let ok = unsafe { GetComputerNameExW(COMPUTER_NAME_DNS_HOSTNAME, buffer.as_mut_ptr(), &mut size) };
    if ok == 0 || size == 0 {
        return None;
    }
    let length = (size as usize).min(buffer.len());
    let name = wide_to_string(&buffer[..length]);
    let trimmed = name.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// `(number_of_processors, page_size)` from `GetSystemInfo`.
pub fn system_info() -> Option<(u32, u32)> {
    // SAFETY: all-zero is valid for this plain C struct; GetSystemInfo fills every field.
    let mut info: SystemInfo = unsafe { core::mem::zeroed() };
    // SAFETY: `info` is a live, correctly sized SYSTEM_INFO buffer.
    unsafe { GetSystemInfo(&mut info) };
    Some((info.number_of_processors, info.page_size))
}

/// One native process row from the Toolhelp snapshot plus its memory/image/time queries.
pub struct WinProcess {
    pub pid: u32,
    pub parent: u32,
    pub executable: String,
    pub command_line: String,
    pub rss_kb: Option<u64>,
    /// `GetProcessTimes` kernel + user, in 100 ns units; `None` when the API could not read it.
    pub cpu_ticks_100ns: Option<u64>,
}

/// Reads the command line of a live process through `NtQueryInformationProcess` with
/// `ProcessCommandLineInformation`; no PowerShell or CIM service is involved. The returned
/// `UNICODE_STRING` points inside the allocated buffer, so the slice is validated to stay in
/// bounds before reading.
fn query_command_line(process: HANDLE) -> Option<String> {
    let mut needed = 0u32;
    // SAFETY: NULL/0 is the documented size query for this information class; `needed` is a valid
    // out-pointer.
    let first = unsafe {
        NtQueryInformationProcess(
            process,
            PROCESS_COMMAND_LINE_INFORMATION,
            ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    let mut size = if first == STATUS_INFO_LENGTH_MISMATCH || first == STATUS_BUFFER_TOO_SMALL {
        needed as usize
    } else if first >= 0 && needed > 0 {
        needed as usize
    } else {
        return None;
    };
    if size == 0 || size > MAX_COMMAND_LINE_BYTES {
        return None;
    }
    // At most three probes: initial size and two growth retries, always bounded by
    // MAX_COMMAND_LINE_BYTES.
    for _ in 0..3 {
        let words = size.div_ceil(size_of::<usize>());
        let mut buffer = vec![0usize; words];
        let raw_buffer = buffer.as_mut_ptr() as *mut core::ffi::c_void;
        let mut returned = 0u32;
        // SAFETY: `raw_buffer` points to at least `size` aligned bytes and `returned` is valid.
        let status = unsafe {
            NtQueryInformationProcess(
                process,
                PROCESS_COMMAND_LINE_INFORMATION,
                raw_buffer,
                size as u32,
                &mut returned,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH || status == STATUS_BUFFER_TOO_SMALL {
            let next = returned as usize;
            if next > size && next <= MAX_COMMAND_LINE_BYTES {
                size = next;
                continue;
            }
            return None;
        }
        if status < 0 || size < size_of::<UnicodeString>() {
            return None;
        }
        // SAFETY: the command line buffer starts with a `UNICODE_STRING` inside the live buffer.
        let text = unsafe { (raw_buffer as *const UnicodeString).read_unaligned() };
        if text.length == 0 || text.buffer.is_null() {
            return None;
        }
        let units = usize::from(text.length) / 2;
        let start = text.buffer as usize;
        let base = raw_buffer as usize;
        let end = base.saturating_add(size);
        if start < base || start.checked_add(units.saturating_mul(2))? > end {
            return None;
        }
        // SAFETY: the validated range stays inside `buffer`, which is alive during the read.
        let slice = unsafe { std::slice::from_raw_parts(text.buffer as *const u16, units) };
        let line = String::from_utf16_lossy(slice);
        let line = line.trim_end_matches('\0');
        if line.is_empty() {
            return None;
        }
        return Some(line.to_owned());
    }
    None
}

/// Restricts a directory to the current user by writing a protected DACL with one full-access ACE
/// (inherited by children). Windows has no POSIX mode bits, so this is the private-directory
/// equivalent for plugin data and temporary folders. Returns an error when any Win32 step fails.
pub fn restrict_directory_to_current_user(path: &Path) -> std::io::Result<()> {
    // SAFETY: GetCurrentProcess returns a pseudo-handle; the token out-pointer is valid.
    let mut token: HANDLE = ptr::null_mut();
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if ok == 0 || token.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let token = OwnedHandle(token);
    let mut needed = 0u32;
    // SAFETY: null buffer/zero length is the documented size query; errors are handled below.
    let _ = unsafe {
        GetTokenInformation(
            token.0,
            TOKEN_USER_CLASS,
            ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    if needed == 0 {
        return Err(std::io::Error::other(
            "GetTokenInformation returned no buffer size",
        ));
    }
    let mut info = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `info` is a aligned allocation of at least `needed` bytes.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TOKEN_USER_CLASS,
            info.as_mut_ptr() as *mut core::ffi::c_void,
            needed,
            &mut needed,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // TOKEN_USER starts with SID_AND_ATTRIBUTES { PSID Sid; DWORD Attributes }.
    // SAFETY: the buffer is aligned and validated by GetTokenInformation; the first field is the
    // SID pointer of the current user.
    let sid = unsafe { *(info.as_ptr() as *const *mut core::ffi::c_void) };
    if sid.is_null() {
        return Err(std::io::Error::other("current user token has no SID"));
    }
    // SAFETY: `sid` points inside `info`, kept alive for the whole function.
    let sid_len = unsafe { GetLengthSid(sid) };
    if sid_len == 0 {
        return Err(std::io::Error::other("current user SID has zero length"));
    }
    // sizeof(ACL) (8) + sizeof(ACCESS_ALLOWED_ACE) (12) - sizeof(DWORD) (4) + SID bytes.
    let acl_len = (16u32.saturating_add(sid_len) + 3) & !3;
    let mut acl = vec![0u64; (acl_len as usize).div_ceil(8)];
    let acl_ptr = acl.as_mut_ptr() as *mut core::ffi::c_void;
    // SAFETY: `acl` is a live buffer of `acl_len` bytes and a valid revision is passed.
    if unsafe { InitializeAcl(acl_ptr, acl_len, ACL_REVISION) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `acl_ptr` was initialized above and `sid` is a live valid SID.
    if unsafe {
        AddAccessAllowedAceEx(
            acl_ptr,
            ACL_REVISION,
            OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE,
            FILE_ALL_ACCESS,
            sid,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let wide = wide_null(path.as_os_str());
    // SAFETY: `wide` is a NUL-terminated UTF-16 path and all pointer arguments are valid/null.
    let result = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT as i32,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            acl_ptr,
            ptr::null_mut(),
        )
    };
    if result != 0 {
        return Err(std::io::Error::other(format!(
            "SetNamedSecurityInfoW failed with code {result}"
        )));
    }
    Ok(())
}

fn current_process_token(access: u32) -> io::Result<OwnedHandle> {
    let mut raw: HANDLE = ptr::null_mut();
    // SAFETY: GetCurrentProcess returns a pseudo-handle and `raw` is a valid out-pointer.
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut raw) };
    if ok == 0 || raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(OwnedHandle(raw))
}

/// Reads one `DWORD` token information class from a live token handle.
fn token_dword(token: HANDLE, class: u32, label: &str) -> Result<u32, String> {
    let mut value: u32 = 0;
    let mut returned: u32 = 0;
    // SAFETY: `value` is a live DWORD out-buffer and `returned` is a valid out-pointer.
    let ok = unsafe {
        GetTokenInformation(
            token,
            class,
            &mut value as *mut u32 as *mut core::ffi::c_void,
            size_of::<u32>() as u32,
            &mut returned,
        )
    };
    if ok == 0 {
        return Err(format!(
            "{label}: GetTokenInformation failed ({})",
            io::Error::last_os_error()
        ));
    }
    if returned < size_of::<u32>() as u32 {
        return Err(format!("{label}: GetTokenInformation returned a short buffer"));
    }
    Ok(value)
}

/// Last sub-authority of a SID stored inside `[base, base + len)`; `None` if the layout is
/// malformed or escapes the token buffer.
fn sid_last_subauthority(sid: *const u8, base: *const u8, len: usize) -> Option<u32> {
    let start = sid as usize;
    let base = base as usize;
    let end = base.checked_add(len)?;
    // A SID has an 8-byte header (revision, count, 6-byte authority) before its u32 array.
    if start < base || start.checked_add(8)? > end {
        return None;
    }
    // SAFETY: `start..start+8` was checked inside the live buffer.
    let revision = unsafe { *sid };
    let count = unsafe { *sid.add(1) } as usize;
    if revision != 1 || count == 0 {
        return None;
    }
    let last = start
        .checked_add(8)?
        .checked_add(4usize.checked_mul(count - 1)?)?;
    if last.checked_add(4)? > end {
        return None;
    }
    // SAFETY: the four bytes of the last sub-authority were validated inside the live buffer.
    let bytes = unsafe { std::slice::from_raw_parts(last as *const u8, 4) };
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Reads `TokenIntegrityLevel` for a live token handle and returns its integrity RID
/// (`0x1000` Low, `0x2000` Medium, `0x3000` High, `0x4000` System).
fn token_integrity_rid(token: HANDLE, label: &str) -> Result<u32, String> {
    let mut needed: u32 = 0;
    // SAFETY: null buffer/zero length is the documented size query; `needed` is valid.
    unsafe {
        GetTokenInformation(
            token,
            TOKEN_INTEGRITY_LEVEL_CLASS,
            ptr::null_mut(),
            0,
            &mut needed,
        );
    }
    if needed == 0 {
        return Err(format!(
            "{label}: GetTokenInformation returned no buffer size ({})",
            io::Error::last_os_error()
        ));
    }
    let mut buffer = vec![0u64; (needed as usize).div_ceil(size_of::<u64>())];
    let mut returned: u32 = 0;
    // SAFETY: `buffer` holds at least `needed` aligned bytes and `returned` is valid.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TOKEN_INTEGRITY_LEVEL_CLASS,
            buffer.as_mut_ptr() as *mut core::ffi::c_void,
            needed,
            &mut returned,
        )
    };
    if ok == 0 {
        return Err(format!(
            "{label}: GetTokenInformation(TokenIntegrityLevel) failed ({})",
            io::Error::last_os_error()
        ));
    }
    let length = (returned as usize).min(buffer.len() * size_of::<u64>());
    if length < size_of::<TokenMandatoryLabel>() {
        return Err(format!("{label}: TokenIntegrityLevel returned a short buffer"));
    }
    // SAFETY: `buffer` holds at least one `TOKEN_MANDATORY_LABEL` at an aligned start.
    let sid = unsafe { (buffer.as_ptr() as *const TokenMandatoryLabel).read_unaligned().label.sid };
    if sid.is_null() {
        return Err(format!("{label}: TokenIntegrityLevel has no label SID"));
    }
    sid_last_subauthority(sid as *const u8, buffer.as_ptr() as *const u8, length)
        .ok_or_else(|| format!("{label}: TokenIntegrityLevel label SID is malformed"))
}

/// Whether the current process runs with an elevated Windows token (`TokenElevation`). `Err`
/// carries the literal Win32 failure; outside Windows there is no Winapi wrapper (`Host` reports
/// false honestly). Never spawns a shell or blocks the caller.
pub fn process_elevation() -> io::Result<bool> {
    let process_handle = current_process_token(TOKEN_QUERY)?;
    token_dword(process_handle.0, TOKEN_ELEVATION_CLASS, "process elevation")
        .map(|value| value != 0)
        .map_err(io::Error::other)
}

/// Safe convenience wrapper: `false` when the API cannot be read instead of inventing elevation.
pub fn is_process_elevated() -> bool {
    process_elevation().unwrap_or(false)
}

/// Integrity RID of the current process token for diagnostics (`TokenIntegrityLevel`); `None`
/// when the API fails instead of guessing a level.
pub fn process_integrity_level() -> Option<u32> {
    let process_handle = current_process_token(TOKEN_QUERY).ok()?;
    token_integrity_rid(process_handle.0, "process integrity").ok()
}

/// Verifies a freshly created (still suspended) confined child token before it is resumed:
/// AppContainer, not elevated and below High integrity. Any failed or malformed query fails
/// closed so a token that could inherit the parent's elevation never runs.
fn verify_confined_token(token: HANDLE) -> Result<(), String> {
    let app_container = token_dword(token, TOKEN_IS_APP_CONTAINER_CLASS, "confined AppContainer")?;
    if app_container == 0 {
        return Err(
            "ada-sandbox: the confined process is not an AppContainer process; command refused"
                .to_owned(),
        );
    }
    let elevated = token_dword(token, TOKEN_ELEVATION_CLASS, "confined token elevation")?;
    if elevated != 0 {
        return Err(
            "ada-sandbox: the confined process token is elevated; command refused".to_owned(),
        );
    }
    let rid = token_integrity_rid(token, "confined token integrity")?;
    if !super::sandbox::windows_integrity_below_high(rid) {
        return Err(format!(
            "ada-sandbox: the confined process token integrity is not below High (RID 0x{rid:04x}); command refused"
        ));
    }
    Ok(())
}

/// Creates a restricted version of the current process token (all privileges disabled except
/// `SeChangeNotifyPrivilege`) so an elevated parent never hands its full token to a confined
/// child. The handle has the same access rights as the opened token and is owned by the caller.
fn restricted_current_token() -> Result<OwnedHandle, String> {
    let process_handle = current_process_token(TOKEN_ALL_ACCESS)
        .map_err(|error| {
            format!(
                "ada-sandbox: cannot open the parent process token ({error}); command refused"
            )
        })?;
    let mut restricted: HANDLE = ptr::null_mut();
    // SAFETY: `process_handle` is a live primary token handle and all SID/privilege arrays are
    // empty; `restricted` is a valid out-pointer.
    let ok = unsafe {
        CreateRestrictedToken(
            process_handle.0,
            DISABLE_MAX_PRIVILEGE,
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            &mut restricted,
        )
    };
    if ok == 0 || restricted.is_null() {
        return Err(format!(
            "ada-sandbox: cannot create a restricted token for the confined process ({}); command refused",
            io::Error::last_os_error()
        ));
    }
    Ok(OwnedHandle(restricted))
}

/// Enumerates real processes with Toolhelp32, `OpenProcess`, `QueryFullProcessImageNameW` and
/// `GetProcessMemoryInfo`. Fields that cannot be read stay absent (`rss_kb: None`) or fall back to
/// the executable name the snapshot already reports, never to fabricated values.
pub fn processes() -> Option<Vec<WinProcess>> {
    // SAFETY: CreateToolhelp32Snapshot takes only scalar arguments and returns a handle/error.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot.is_null() || snapshot as isize == INVALID_HANDLE_VALUE {
        return None;
    }
    let snapshot = OwnedHandle(snapshot);
    let mut entry = ProcessEntry32W {
        size: size_of::<ProcessEntry32W>() as u32,
        usage: 0,
        process_id: 0,
        default_heap_id: 0,
        module_id: 0,
        threads: 0,
        parent_process_id: 0,
        priority_class_base: 0,
        flags: 0,
        exe_file: [0; 260],
    };
    // SAFETY: `entry` is sized and initialized as the API requires and `snapshot` is a live handle.
    if unsafe { Process32FirstW(snapshot.0, &mut entry) } == 0 {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    loop {
        let name = wide_to_string(&entry.exe_file);
        if !name.is_empty() {
            let pid = entry.process_id;
            let parent = entry.parent_process_id;
            let mut executable = name;
            let mut command_line = String::new();
            let mut rss_kb = None;
            let mut cpu_ticks_100ns = None;
            // SAFETY: OpenProcess only receives scalar arguments; a null handle is checked before
            // it is wrapped or dereferenced.
            let raw = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                    0,
                    pid,
                )
            };
            if !raw.is_null() {
                let process = OwnedHandle(raw);
                if let Some(line) = query_command_line(process.0) {
                    command_line = line;
                }
                let mut creation = FileTime { low: 0, high: 0 };
                let mut exit = FileTime { low: 0, high: 0 };
                let mut kernel = FileTime { low: 0, high: 0 };
                let mut user = FileTime { low: 0, high: 0 };
                // SAFETY: all four out-pointers reference live FILETIME values and `process` is a
                // live handle with query access; GetProcessTimes only writes into them.
                if unsafe {
                    GetProcessTimes(
                        process.0,
                        &mut creation,
                        &mut exit,
                        &mut kernel,
                        &mut user,
                    )
                } != 0
                {
                    let ticks = |time: &FileTime| (u64::from(time.high) << 32) | u64::from(time.low);
                    cpu_ticks_100ns = Some(ticks(&kernel).saturating_add(ticks(&user)));
                }
                let mut buffer = [0u16; 1024];
                let mut size = buffer.len() as u32;
                // SAFETY: the buffer holds `size` UTF-16 code units, `size` is a valid out-param
                // and `process` is a live handle with query access.
                if unsafe {
                    QueryFullProcessImageNameW(process.0, 0, buffer.as_mut_ptr(), &mut size)
                } != 0
                    && size > 0
                {
                    let length = (size as usize).min(buffer.len());
                    let path = wide_to_string(&buffer[..length]);
                    if !path.trim().is_empty() {
                        executable = path;
                    }
                }
                // SAFETY: all-zero is valid for this plain C struct; `cb` is set to its size.
                let mut counters: ProcessMemoryCounters = unsafe { core::mem::zeroed() };
                counters.cb = size_of::<ProcessMemoryCounters>() as u32;
                // SAFETY: `process` is a live handle and `counters` is a valid sized out-buffer.
                if unsafe { GetProcessMemoryInfo(process.0, &mut counters, counters.cb) } != 0 {
                    rss_kb = Some((counters.working_set_size as u64) / 1024);
                }
            }
            out.push(WinProcess {
                pid,
                parent,
                executable,
                command_line,
                rss_kb,
                cpu_ticks_100ns,
            });
        }
        entry.size = size_of::<ProcessEntry32W>() as u32;
        // SAFETY: `entry` stays sized/valid and `snapshot` is a live handle until the loop ends.
        if unsafe { Process32NextW(snapshot.0, &mut entry) } == 0 {
            break;
        }
    }
    Some(out)
}

// ---- DXGI GPU adapter enumeration (neutral, all adapters, x64 and ARM64) ---------------------

const IID_IDXGIFACTORY1: Guid = Guid {
    data1: 0x770a_ae78,
    data2: 0xf26f,
    data3: 0x4dba,
    data4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
};

const IID_IDXGIADAPTER3: Guid = Guid {
    data1: 0x6459_67a4,
    data2: 0x1392,
    data3: 0x4315,
    data4: [0xa7, 0x98, 0x80, 0x53, 0xce, 0x3e, 0x93, 0xfd],
};

#[repr(C)]
#[allow(dead_code)]
struct AdapterDesc1 {
    description: [u16; 128],
    vendor_id: u32,
    device_id: u32,
    sub_sys_id: u32,
    revision: u32,
    dedicated_video_memory: usize,
    dedicated_system_memory: usize,
    shared_system_memory: usize,
    luid_low: u32,
    luid_high: i32,
    flags: u32,
}

#[repr(C)]
struct QueryVideoMemoryInfo {
    _budget: u64,
    current_usage: u64,
    _current_reservation: u64,
    _available_for_reservation: u64,
}

#[cfg_attr(
    target_arch = "x86",
    link(
        name = "dxgi.dll",
        kind = "raw-dylib",
        modifiers = "+verbatim",
        import_name_type = "undecorated"
    )
)]
#[cfg_attr(
    not(target_arch = "x86"),
    link(name = "dxgi.dll", kind = "raw-dylib", modifiers = "+verbatim")
)]
unsafe extern "system" {
    fn CreateDXGIFactory1(riid: *const Guid, factory: *mut *mut core::ffi::c_void) -> i32;
}

// SAFETY: `obj` must be a live COM interface pointer; its vtable holds function pointers and
// `index` must be a valid slot for that interface. The returned address is passed to transmute
// only into the method signature matching the interface slot.
unsafe fn vtable_slot(obj: *mut core::ffi::c_void, index: usize) -> *const core::ffi::c_void {
    // SAFETY: the caller guarantees `obj` is a live COM interface pointer with a vtable at least
    // `index + 1` entries long.
    unsafe {
        let vtable = *(obj as *const *const *const core::ffi::c_void);
        *vtable.add(index)
    }
}

/// Enumerates every real hardware adapter through DXGI (x64 and ARM64, including embedded
/// adapters) with `DedicatedVideoMemory` and `QueryVideoMemoryInfo(CurrentUsage)` when available.
/// Software adapters and adapters without a description are skipped; missing usage stays `None`.
pub fn gpu_adapters() -> Option<Vec<crate::assets::GpuSnapshot>> {
    let mut factory: *mut core::ffi::c_void = ptr::null_mut();
    // SAFETY: the IID is a valid static GUID and `factory` is a live out-pointer.
    let hr = unsafe { CreateDXGIFactory1(&IID_IDXGIFACTORY1, &mut factory) };
    if hr < 0 || factory.is_null() {
        return None;
    }
    enum_adapters(factory)
}

fn enum_adapters(factory: *mut core::ffi::c_void) -> Option<Vec<crate::assets::GpuSnapshot>> {
    use crate::assets::GpuSnapshot;
    // SAFETY: `factory` is a live IDXGIFactory1 pointer and slots 2/12 match IUnknown::Release
    // and IDXGIFactory1::EnumAdapters1.
    let (release, enum_adapters1) = unsafe {
        (
            core::mem::transmute::<*const core::ffi::c_void, unsafe extern "system" fn(*mut core::ffi::c_void) -> u32>(
                vtable_slot(factory, 2),
            ),
            core::mem::transmute::<
                *const core::ffi::c_void,
                unsafe extern "system" fn(*mut core::ffi::c_void, u32, *mut *mut core::ffi::c_void) -> i32,
            >(vtable_slot(factory, 12)),
        )
    };
    let mut out = Vec::new();
    for index in 0..32u32 {
        let mut adapter: *mut core::ffi::c_void = ptr::null_mut();
        // SAFETY: the factory is live and `adapter` is a valid out-pointer.
        let hr = unsafe { enum_adapters1(factory, index, &mut adapter) };
        if hr < 0 || adapter.is_null() {
            break;
        }
        // SAFETY: `adapter` is a live IDXGIAdapter1 pointer; Release/GetDesc1/QueryInterface slots
        // are fixed by the COM interfaces.
        unsafe {
            let adapter_release =
                core::mem::transmute::<*const core::ffi::c_void, unsafe extern "system" fn(*mut core::ffi::c_void) -> u32>(
                    vtable_slot(adapter, 2),
                );
            let get_desc1 =
                core::mem::transmute::<*const core::ffi::c_void, unsafe extern "system" fn(*mut core::ffi::c_void, *mut AdapterDesc1) -> i32>(
                    vtable_slot(adapter, 10),
                );
            let adapter_query_interface =
                core::mem::transmute::<*const core::ffi::c_void, unsafe extern "system" fn(*mut core::ffi::c_void, *const Guid, *mut *mut core::ffi::c_void) -> i32>(
                    vtable_slot(adapter, 0),
                );
            let mut desc: AdapterDesc1 = core::mem::zeroed();
            let ok = get_desc1(adapter, &mut desc);
            if ok < 0 || desc.flags & 2 != 0 {
                adapter_release(adapter);
                continue;
            }
            let name = wide_to_string(&desc.description);
            if name.trim().is_empty() {
                adapter_release(adapter);
                continue;
            }
            let dedicated = desc.dedicated_video_memory as u64;
            let mut used = None;
            let mut adapter3: *mut core::ffi::c_void = ptr::null_mut();
            if adapter_query_interface(adapter, &IID_IDXGIADAPTER3, &mut adapter3) >= 0
                && !adapter3.is_null()
            {
                let adapter3_release =
                    core::mem::transmute::<*const core::ffi::c_void, unsafe extern "system" fn(*mut core::ffi::c_void) -> u32>(
                        vtable_slot(adapter3, 2),
                    );
                let query_memory =
                    core::mem::transmute::<*const core::ffi::c_void, unsafe extern "system" fn(*mut core::ffi::c_void, u32, u32, *mut QueryVideoMemoryInfo) -> i32>(
                        vtable_slot(adapter3, 14),
                    );
                let mut info = QueryVideoMemoryInfo {
                    _budget: 0,
                    current_usage: 0,
                    _current_reservation: 0,
                    _available_for_reservation: 0,
                };
                if query_memory(adapter3, 0, 0, &mut info) >= 0 {
                    used = Some(info.current_usage);
                }
                adapter3_release(adapter3);
            }
            let mut detail = format!(
                "DXGI · vendor {:#06x} · device {:#06x}",
                desc.vendor_id, desc.device_id
            );
            if used.is_some() {
                detail.push_str(" · memory usage");
            }
            out.push(GpuSnapshot {
                name,
                backend: "dxgi",
                detail: Some(detail),
                dedicated_bytes: (dedicated > 0).then_some(dedicated),
                used_bytes: used,
                luid: Some(((desc.luid_high as u32 as u64) << 32) | u64::from(desc.luid_low)),
                vendor_id: Some(desc.vendor_id),
                device_id: Some(desc.device_id),
            });
            adapter_release(adapter);
        }
    }
    // SAFETY: the factory is live and this releases our only reference.
    unsafe { release(factory) };
    (!out.is_empty()).then_some(out)
}

/// Opens a URL with the default Windows handler through `ShellExecuteW("open", url)` without a
/// command shell. A return value above 32 is success; 0..=32 is the documented error code.
pub fn shell_execute_open(url: &str) -> std::io::Result<()> {
    let operation = wide_null(OsStr::new("open"));
    let file = wide_null(OsStr::new(url));
    // SAFETY: both pointers reference NUL-terminated UTF-16 buffers alive for the call; the
    // window, parameters and directory arguments are null and `SW_SHOWNORMAL` is valid.
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            operation.as_ptr(),
            file.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result as usize;
    if code > 32 {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "ShellExecuteW failed with code {code}"
        )))
    }
}

type NTSTATUS = i32;
type ULONG = u32;

// Access masks.
const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
const FILE_READ_EA: u32 = 0x0000_0008;
const FILE_TRAVERSE: u32 = 0x0000_0020;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
const DELETE: u32 = 0x0001_0000;
const READ_CONTROL: u32 = 0x0002_0000;
const WRITE_DAC: u32 = 0x0004_0000;
const SYNCHRONIZE: u32 = 0x0010_0000;
const FILE_GENERIC_READ: u32 = 0x0012_0089;
const FILE_GENERIC_WRITE: u32 = 0x0012_0116;
const DIR_ACCESS: u32 = FILE_LIST_DIRECTORY
    | FILE_TRAVERSE
    | FILE_READ_ATTRIBUTES
    | FILE_READ_EA
    | READ_CONTROL
    | SYNCHRONIZE;
const DIR_CREATE_ACCESS: u32 = DIR_ACCESS | DELETE;
const FILE_READ_ACCESS: u32 = FILE_GENERIC_READ | FILE_READ_ATTRIBUTES;
const FILE_WRITE_ACCESS: u32 = FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES;
const FILE_READ_WRITE_ACCESS: u32 = FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES;
const FILE_TEMP_ACCESS: u32 = FILE_READ_WRITE_ACCESS | DELETE;
const FILE_DELETE_ACCESS: u32 = DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;

// Create options / dispositions / share / attributes / flags.
const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
const FILE_NON_DIRECTORY_FILE: u32 = 0x0000_0040;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
const FILE_OPEN_FOR_BACKUP_INTENT: u32 = 0x0000_4000;
const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_OPEN: u32 = 0x0000_0001;
const FILE_CREATE: u32 = 0x0000_0002;
const FILE_OPEN_IF: u32 = 0x0000_0003;
const FILE_OVERWRITE_IF: u32 = 0x0000_0005;
const FILE_SHARE_ALL: u32 = 0x0000_0007;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;
const OPEN_EXISTING: u32 = 3;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = FILE_OPEN_REPARSE_POINT;
const OBJ_CASE_INSENSITIVE: u32 = 0x0000_0040;
const FILE_ATTRIBUTE_TAG_INFO_CLASS: u32 = 9;
const FILE_DISPOSITION_INFO_CLASS: u32 = 4;
const FILE_RENAME_INFORMATION_CLASS: u32 = 10;
const FILE_RENAME_INFORMATION_EX_CLASS: u32 = 65;
const FILE_RENAME_REPLACE_IF_EXISTS: u32 = 0x0000_0001;
const FILE_RENAME_POSIX_SEMANTICS: u32 = 0x0000_0002;
const FILE_RENAME_INFO_EX_MIN_BYTES: usize = 24;
const FILE_DIRECTORY_INFORMATION_CLASS: u32 = 1;
const STATUS_NO_MORE_FILES: NTSTATUS = 0x8000_0006u32 as i32;
const STATUS_BUFFER_OVERFLOW: NTSTATUS = 0x8000_0005u32 as i32;
const STATUS_INVALID_INFO_CLASS: NTSTATUS = 0xC000_0003u32 as i32;
const STATUS_NOT_SUPPORTED: NTSTATUS = 0xC000_00BBu32 as i32;
const STATUS_INVALID_PARAMETER: NTSTATUS = 0xC000_000Du32 as i32;

// Tokens, DACLs and security.
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
const SE_DACL_PROTECTED: u16 = 0x1000;

// Locks, pipes, symlinks, file types.
const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
const MAXDWORD: u32 = 0xFFFF_FFFF;
const FILE_TYPE_UNKNOWN: u32 = 0;
const FILE_TYPE_DISK: u32 = 1;
const FILE_TYPE_CHAR: u32 = 2;
const FILE_TYPE_PIPE: u32 = 3;
const PIPE_NOWAIT: u32 = 0x0000_0001;
const SYMBOLIC_LINK_FLAG_FILE: u32 = 0x0;
const SYMBOLIC_LINK_FLAG_DIRECTORY: u32 = 0x1;
const SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE: u32 = 0x2;
const ERROR_INVALID_PARAMETER: i32 = 87;
const ERROR_CANT_RESOLVE_FILENAME: i32 = 1921;
const ERROR_NO_DATA: i32 = 232;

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
    reparse_tag: u32,
}

#[repr(C)]
struct FileDispositionInfo {
    delete_file: u8,
}

#[repr(C)]
struct ByHandleFileInformation {
    file_attributes: u32,
    creation_time: FileTime,
    last_access_time: FileTime,
    last_write_time: FileTime,
    volume_serial_number: u32,
    file_size_high: u32,
    file_size_low: u32,
    number_of_links: u32,
    file_index_high: u32,
    file_index_low: u32,
}

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u32,
    offset_high: u32,
    h_event: HANDLE,
}

#[repr(C)]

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

#[repr(C)]
struct TokenElevation {
    token_is_elevated: u32,
}

#[repr(C)]
struct TokenMandatoryLabel {
    label: SidAndAttributes,
}

#[repr(C)]
struct FileRenameInfoLayout {
    replace_if_exists: u8,
    root_directory: HANDLE,
    file_name_length: u32,
    file_name: [u16; 1],
}

/// MS-FSCC §2.4.43 `FILE_RENAME_INFORMATION_EX`: Flags, RootDirectory, FileNameLength,
/// FileName (variable). `#[repr(C)]` supplies the alignment padding after Flags on 64-bit
/// targets (the native ntdll/phnt layout has no explicit Reserved field on x86); the payload
/// buffer is padded to at least 24 bytes.
#[repr(C)]
struct FileRenameInfoExLayout {
    flags: u32,
    root_directory: HANDLE,
    file_name_length: u32,
    file_name: [u16; 1],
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
    fn NtSetInformationFile(
        file_handle: HANDLE,
        io_status_block: *mut IoStatusBlock,
        file_information: *mut core::ffi::c_void,
        length: u32,
        information_class: u32,
    ) -> NTSTATUS;
    fn NtQueryDirectoryFile(
        file_handle: HANDLE,
        event: HANDLE,
        apc_routine: *mut core::ffi::c_void,
        apc_context: *mut core::ffi::c_void,
        io_status_block: *mut IoStatusBlock,
        file_information: *mut core::ffi::c_void,
        length: u32,
        information_class: u32,
        return_single_entry: u8,
        file_name: *mut UnicodeString,
        restart_scan: u8,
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
    fn CreateDirectoryW(path: *const u16, security_attributes: *const core::ffi::c_void) -> BOOL;
    fn CreateSymbolicLinkW(
        symlink_file_name: *const u16,
        target_file_name: *const u16,
        flags: u32,
    ) -> u8;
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
    fn GetFileInformationByHandle(
        file: HANDLE,
        information: *mut ByHandleFileInformation,
    ) -> BOOL;
    fn GetFinalPathNameByHandleW(
        file: HANDLE,
        file_path: *mut u16,
        file_path_size: u32,
        flags: u32,
    ) -> u32;
    fn FlushFileBuffers(file: HANDLE) -> BOOL;
    fn LockFileEx(
        file: HANDLE,
        flags: u32,
        reserved: u32,
        bytes_low: u32,
        bytes_high: u32,
        overlapped: *mut Overlapped,
    ) -> BOOL;
    fn UnlockFileEx(
        file: HANDLE,
        reserved: u32,
        bytes_low: u32,
        bytes_high: u32,
        overlapped: *mut Overlapped,
    ) -> BOOL;
    fn GetFileType(file: HANDLE) -> u32;
    fn SetNamedPipeHandleState(
        pipe: HANDLE,
        mode: *const u32,
        max_collection_count: *const u32,
        collect_data_timeout: *const u32,
    ) -> BOOL;
    fn LocalFree(memory: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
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

/// What `GetFileInformationByHandleEx(FileAttributeTagInfo)` reports for an open handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileAttrTag {
    pub(crate) attributes: u32,
    pub(crate) reparse_tag: u32,
}

/// Outcome of a `FileRenameInformationEx` attempt: `Unsupported` means the OS or filesystem
/// rejected the class/flags and the anchored classic fallback is allowed; `Failed` is a real error.
#[derive(Debug)]
pub(crate) enum RenameExError {
    Unsupported,
    Failed(io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrivateKind {
    File,
    Dir,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChildCreate {
    Open,
    CreateNew,
    OpenOrCreate,
    OverwriteOrCreate,
}

fn raw_handle(handle: RawHandle) -> HANDLE {
    handle as HANDLE
}

fn handle_of(file: &File) -> HANDLE {
    file.as_raw_handle() as HANDLE
}

fn nt_error(status: NTSTATUS) -> io::Error {
    if status == 0 {
        return io::Error::other("native call failed with status 0");
    }
    // SAFETY: pure scalar translation of an NTSTATUS into a Win32 error code.
    let code = unsafe { RtlNtStatusToDosError(status) };
    if code == 0 {
        io::Error::other(format!("native call failed with status {status:#x}"))
    } else {
        io::Error::from_raw_os_error(code as i32)
    }
}

/// Error recognized by `fs::is_eloop` as a rejected reparse/traversal.
pub(crate) fn traversal_error() -> io::Error {
    io::Error::from_raw_os_error(ERROR_CANT_RESOLVE_FILENAME)
}

pub(crate) fn is_would_block_raw(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_NO_DATA) || error.kind() == io::ErrorKind::WouldBlock
}

fn marked_handle(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw as isize == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(OwnedHandle(raw))
}

pub(crate) fn attr_tag(file: &File) -> io::Result<FileAttrTag> {
    let mut info = FileAttributeTagInfo {
        file_attributes: 0,
        reparse_tag: 0,
    };
    // SAFETY: `info` is a live correctly sized out-buffer for a live file handle.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle_of(file),
            FILE_ATTRIBUTE_TAG_INFO_CLASS,
            &mut info as *mut FileAttributeTagInfo as *mut core::ffi::c_void,
            size_of::<FileAttributeTagInfo>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(FileAttrTag {
        attributes: info.file_attributes,
        reparse_tag: info.reparse_tag,
    })
}

pub(crate) fn file_type(file: &File) -> io::Result<u32> {
    // SAFETY: GetFileType only reads a live handle's object type.
    let kind = unsafe { GetFileType(handle_of(file)) };
    if kind == FILE_TYPE_UNKNOWN {
        let error = io::Error::last_os_error();
        if error.raw_os_error().unwrap_or(0) != 0 {
            return Err(error);
        }
    }
    Ok(kind)
}

pub(crate) fn file_information(file: &File) -> io::Result<(u32, u64)> {
    let mut info = ByHandleFileInformation {
        file_attributes: 0,
        creation_time: FileTime { low: 0, high: 0 },
        last_access_time: FileTime { low: 0, high: 0 },
        last_write_time: FileTime { low: 0, high: 0 },
        volume_serial_number: 0,
        file_size_high: 0,
        file_size_low: 0,
        number_of_links: 0,
        file_index_high: 0,
        file_index_low: 0,
    };
    // SAFETY: `info` is a live BY_HANDLE_FILE_INFORMATION out-buffer and the handle is live.
    let ok = unsafe { GetFileInformationByHandle(handle_of(file), &mut info) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let size = (u64::from(info.file_size_high) << 32) | u64::from(info.file_size_low);
    Ok((info.file_attributes, size))
}

pub(crate) fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut size = 260u32;
    loop {
        let mut buffer = vec![0u16; size as usize];
        // SAFETY: buffer is a valid mutable UTF-16 buffer of `size` code units.
        let written = unsafe {
            GetFinalPathNameByHandleW(
                handle_of(file),
                buffer.as_mut_ptr(),
                size,
                0,
            )
        };
        if written == 0 {
            return Err(io::Error::last_os_error());
        }
        if written < size {
            return Ok(PathBuf::from(OsString::from_wide(
                &buffer[..written as usize],
            )));
        }
        size = written.saturating_add(1);
        if size > 32_768 {
            return Err(io::Error::other("final path is too long"));
        }
    }
}

pub(crate) fn flush_file(file: &File) -> io::Result<()> {
    // SAFETY: FlushFileBuffers takes a live file handle.
    let ok = unsafe { FlushFileBuffers(handle_of(file)) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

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

fn current_user_sid() -> io::Result<(Vec<u32>, usize)> {
    let mut raw: HANDLE = ptr::null_mut();
    // SAFETY: current-process pseudo handle and valid token out-pointer.
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = marked_handle(raw)?;
    let mut needed: u32 = 0;
    // SAFETY: documented size query with null buffer.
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
    // SAFETY: buffer is aligned and holds `needed` bytes; returned points to a valid out-param.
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
    // SAFETY: `sid` points inside the live token buffer; GetLengthSid accepts a valid SID.
    let sid_len = unsafe { GetLengthSid(sid) } as usize;
    if sid_len == 0 {
        return Err(io::Error::other("the user SID is empty"));
    }
    let mut words = vec![0u32; sid_len.div_ceil(4)];
    // SAFETY: copy `sid_len` bytes into an aligned buffer large enough for the SID.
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
    // SAFETY: `acl_ptr` points to a zeroed buffer large enough for the ACL and one ACE.
    let ok = unsafe { InitializeAcl(acl_ptr, acl_size as u32, ACL_REVISION) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let ace_flags = match kind {
        PrivateKind::File => 0,
        PrivateKind::Dir => OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE,
    };
    // SAFETY: the ACL is initialized and `sid` is a valid aligned SID.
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
    // SAFETY: live descriptor and standard revision.
    let ok = unsafe {
        InitializeSecurityDescriptor(
            &mut sd as *mut SecurityDescriptor as *mut core::ffi::c_void,
            SECURITY_DESCRIPTOR_REVISION,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: descriptor initialized and ACL alive.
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
    // SAFETY: descriptor initialized and control bits valid.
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
    // SAFETY: documented size query with null output.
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
    // SAFETY: `relative` holds `relative_len` bytes.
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

pub(crate) fn set_handle_private_dacl(file: &File, kind: PrivateKind) -> io::Result<()> {
    with_private_security(kind, |_, acl| {
        // SAFETY: handle is live; acl points to the live private ACL; owner/group/sacl are null.
        let code = unsafe {
            SetSecurityInfo(
                handle_of(file),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                acl,
                ptr::null_mut(),
            )
        };
        if code != 0 {
            Err(io::Error::from_raw_os_error(code as i32))
        } else {
            Ok(())
        }
    })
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
    if !super::fs::valid_component(name) {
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
        // SAFETY: all pointers reference live structures for this call and the child name is a
        // single validated component relative to the live parent handle.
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
    let mut raw: HANDLE = ptr::null_mut();
    let status = match private {
        Some(kind) => with_private_security(kind, |sd, _| Ok(call(sd, &mut raw)))?,
        None => call(ptr::null_mut(), &mut raw),
    };
    if status < 0 {
        return Err(nt_error(status));
    }
    Ok(marked_handle(raw)?.into_file())
}

pub(crate) fn open_root_dir(path: &Path) -> io::Result<File> {
    let wide = wide_null(path.as_os_str());
    // SAFETY: valid NUL-terminated UTF-16 path; backup semantics allow directories.
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            DIR_ACCESS,
            FILE_SHARE_ALL,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    Ok(marked_handle(raw)?.into_file())
}

pub(crate) fn open_child_dir(parent: &File, name: &str, follow: bool) -> io::Result<File> {
    let options = FILE_DIRECTORY_FILE
        | FILE_SYNCHRONOUS_IO_NONALERT
        | if follow { 0 } else { FILE_OPEN_REPARSE_POINT };
    open_relative_raw(
        parent,
        name,
        DIR_ACCESS,
        FILE_OPEN,
        options,
        0,
        None,
    )
}

pub(crate) fn create_child_dir(parent: &File, name: &str, private: bool) -> io::Result<File> {
    open_relative_raw(
        parent,
        name,
        DIR_CREATE_ACCESS,
        FILE_CREATE,
        FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
        0,
        private.then_some(PrivateKind::Dir),
    )
}


pub(crate) fn open_child_file_write(
    parent: &File,
    name: &str,
    disposition: ChildCreate,
    private: bool,
    follow: bool,
) -> io::Result<File> {
    let (nt_disposition, access) = match disposition {
        ChildCreate::Open => (FILE_OPEN, FILE_WRITE_ACCESS),
        ChildCreate::CreateNew => (FILE_CREATE, FILE_WRITE_ACCESS),
        ChildCreate::OpenOrCreate => (FILE_OPEN_IF, FILE_WRITE_ACCESS),
        ChildCreate::OverwriteOrCreate => (FILE_OVERWRITE_IF, FILE_WRITE_ACCESS),
    };
    let options = FILE_NON_DIRECTORY_FILE
        | FILE_SYNCHRONOUS_IO_NONALERT
        | if follow { 0 } else { FILE_OPEN_REPARSE_POINT };
    let private = private.then_some(PrivateKind::File);
    open_relative_raw(
        parent,
        name,
        access,
        nt_disposition,
        options,
        FILE_ATTRIBUTE_NORMAL,
        private,
    )
}


pub(crate) fn open_child_for_security(
    parent: &File,
    name: &str,
    is_dir: bool,
) -> io::Result<File> {
    let options = (if is_dir {
        FILE_DIRECTORY_FILE
    } else {
        FILE_NON_DIRECTORY_FILE
    }) | FILE_SYNCHRONOUS_IO_NONALERT
        | FILE_OPEN_REPARSE_POINT;
    open_relative_raw(
        parent,
        name,
        WRITE_DAC | READ_CONTROL | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        FILE_OPEN,
        options,
        0,
        None,
    )
}

pub(crate) fn open_child_any_read(
    parent: &File,
    name: &str,
    follow: bool,
    write: bool,
) -> io::Result<File> {
    let options = FILE_SYNCHRONOUS_IO_NONALERT
        | FILE_OPEN_FOR_BACKUP_INTENT
        | if follow { 0 } else { FILE_OPEN_REPARSE_POINT };
    open_relative_raw(
        parent,
        name,
        if write {
            FILE_READ_WRITE_ACCESS
        } else {
            FILE_READ_ACCESS
        },
        FILE_OPEN,
        options,
        0,
        None,
    )
}

/// Opens a child without data-read access (attributes/control only) to inspect type and final
/// path before any read handle is granted.
pub(crate) fn open_child_any_metadata(
    parent: &File,
    name: &str,
    follow: bool,
) -> io::Result<File> {
    let options = FILE_SYNCHRONOUS_IO_NONALERT
        | FILE_OPEN_FOR_BACKUP_INTENT
        | if follow { 0 } else { FILE_OPEN_REPARSE_POINT };
    open_relative_raw(
        parent,
        name,
        FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE,
        FILE_OPEN,
        options,
        0,
        None,
    )
}

fn open_child_any_rw_access(
    parent: &File,
    name: &str,
    disposition: ChildCreate,
    access: u32,
    private: bool,
    follow: bool,
) -> io::Result<File> {
    let nt_disposition = match disposition {
        ChildCreate::Open => FILE_OPEN,
        ChildCreate::CreateNew => FILE_CREATE,
        ChildCreate::OpenOrCreate => FILE_OPEN_IF,
        ChildCreate::OverwriteOrCreate => FILE_OVERWRITE_IF,
    };
    let options = FILE_SYNCHRONOUS_IO_NONALERT
        | FILE_OPEN_FOR_BACKUP_INTENT
        | if follow { 0 } else { FILE_OPEN_REPARSE_POINT };
    open_relative_raw(
        parent,
        name,
        access,
        nt_disposition,
        options,
        FILE_ATTRIBUTE_NORMAL,
        private.then_some(PrivateKind::File),
    )
}

pub(crate) fn open_child_any_rw(
    parent: &File,
    name: &str,
    disposition: ChildCreate,
    private: bool,
    follow: bool,
) -> io::Result<File> {
    open_child_any_rw_access(
        parent,
        name,
        disposition,
        FILE_READ_WRITE_ACCESS,
        private,
        follow,
    )
}

/// Like `open_child_any_rw` but requests `WRITE_DAC` so the caller can apply a private DACL with
/// `SetSecurityInfo` on the same handle before truncating.
pub(crate) fn open_child_any_rw_dacl(
    parent: &File,
    name: &str,
    disposition: ChildCreate,
    private: bool,
    follow: bool,
) -> io::Result<File> {
    open_child_any_rw_access(
        parent,
        name,
        disposition,
        FILE_READ_WRITE_ACCESS | WRITE_DAC,
        private,
        follow,
    )
}

pub(crate) fn create_child_temp(
    parent: &File,
    name: &str,
    private: bool,
) -> io::Result<File> {
    open_relative_raw(
        parent,
        name,
        FILE_TEMP_ACCESS,
        FILE_CREATE,
        FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
        FILE_ATTRIBUTE_NORMAL,
        private.then_some(PrivateKind::File),
    )
}

pub(crate) fn open_child_file_delete(parent: &File, name: &str) -> io::Result<File> {
    open_relative_raw(
        parent,
        name,
        FILE_DELETE_ACCESS,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
        0,
        None,
    )
}

pub(crate) fn open_child_for_rename(parent: &File, name: &str) -> io::Result<File> {
    open_relative_raw(
        parent,
        name,
        FILE_DELETE_ACCESS,
        FILE_OPEN,
        FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT | FILE_OPEN_FOR_BACKUP_INTENT,
        0,
        None,
    )
}

pub(crate) fn rename_handle(
    file: &File,
    parent: &File,
    new_name: &str,
    replace: bool,
) -> io::Result<()> {
    if !super::fs::valid_component(new_name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid path component",
        ));
    }
    let wide: Vec<u16> = new_name.encode_utf16().collect();
    if wide.len() * 2 > u16::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path component is too long",
        ));
    }
    let root_offset = core::mem::offset_of!(FileRenameInfoLayout, root_directory);
    let length_offset = core::mem::offset_of!(FileRenameInfoLayout, file_name_length);
    let name_offset = core::mem::offset_of!(FileRenameInfoLayout, file_name);
    let total = name_offset + wide.len() * 2;
    let mut buffer = vec![0u64; total.div_ceil(8)];
    let base = buffer.as_mut_ptr() as *mut u8;
    // SAFETY: offsets and sizes match the native FILE_RENAME_INFORMATION layout and the buffer is
    // large enough for the header and the UTF-16 name; all writes are within the allocation.
    unsafe {
        *base = u8::from(replace);
        ptr::write_unaligned(
            base.add(root_offset) as *mut HANDLE,
            handle_of(parent),
        );
        ptr::write_unaligned(
            base.add(length_offset) as *mut u32,
            (wide.len() * 2) as u32,
        );
        ptr::copy_nonoverlapping(
            wide.as_ptr() as *const u8,
            base.add(name_offset),
            wide.len() * 2,
        );
    }
    let mut iosb = IoStatusBlock {
        status: 0,
        information: 0,
    };
    // SAFETY: buffer is a live FILE_RENAME_INFORMATION of `total` bytes and the handle is open
    // with DELETE access; `parent` is the destination directory handle.
    let status = unsafe {
        NtSetInformationFile(
            handle_of(file),
            &mut iosb,
            base as *mut core::ffi::c_void,
            total as u32,
            FILE_RENAME_INFORMATION_CLASS,
        )
    };
    if status < 0 {
        return Err(nt_error(status));
    }
    Ok(())
}

/// `true` when an NTSTATUS from `FileRenameInformationEx` means the system/filesystem does not
/// support the information class or flags; any other status is an error.
pub(crate) fn rename_ex_unsupported_status(status: NTSTATUS) -> bool {
    super::fs::rename_ex_unsupported_status(status)
}






/// Renames `file` to `new_name` beneath `parent` using `FileRenameInformationEx` (class 65) with
/// `FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS`, so an existing destination is
/// replaced even while verified handles to it remain open (MS-FSCC §2.4.43). Returns
/// `RenameExError::Unsupported` only for `STATUS_INVALID_INFO_CLASS`, `STATUS_NOT_SUPPORTED` or
/// `STATUS_INVALID_PARAMETER`; any other failure is returned as `RenameExError::Failed`.
pub(crate) fn rename_handle_replace(
    file: &File,
    parent: &File,
    new_name: &str,
) -> Result<(), RenameExError> {
    if !super::fs::valid_component(new_name) {
        return Err(RenameExError::Failed(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid path component",
        )));
    }
    let wide: Vec<u16> = new_name.encode_utf16().collect();
    if wide.len() * 2 > u16::MAX as usize {
        return Err(RenameExError::Failed(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path component is too long",
        )));
    }
    let root_offset = core::mem::offset_of!(FileRenameInfoExLayout, root_directory);
    let length_offset = core::mem::offset_of!(FileRenameInfoExLayout, file_name_length);
    let name_offset = core::mem::offset_of!(FileRenameInfoExLayout, file_name);
    let total = (name_offset + wide.len() * 2).max(FILE_RENAME_INFO_EX_MIN_BYTES);
    let mut buffer = vec![0u64; total.div_ceil(8)];
    let base = buffer.as_mut_ptr() as *mut u8;
    // SAFETY: offsets and sizes match MS-FSCC FILE_RENAME_INFORMATION_EX; the zeroed buffer holds
    // at least `total` bytes (minimum 24) with room for the header and UTF-16 name, and every
    // write stays inside the allocation.
    unsafe {
        ptr::write_unaligned(
            base as *mut u32,
            FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS,
        );
        ptr::write_unaligned(
            base.add(root_offset) as *mut HANDLE,
            handle_of(parent),
        );
        ptr::write_unaligned(
            base.add(length_offset) as *mut u32,
            (wide.len() * 2) as u32,
        );
        ptr::copy_nonoverlapping(
            wide.as_ptr() as *const u8,
            base.add(name_offset),
            wide.len() * 2,
        );
    }
    let mut iosb = IoStatusBlock {
        status: 0,
        information: 0,
    };
    // SAFETY: buffer is a live FILE_RENAME_INFORMATION_EX of `total` bytes and the handle is open
    // with DELETE access; `parent` is the destination directory handle.
    let status = unsafe {
        NtSetInformationFile(
            handle_of(file),
            &mut iosb,
            base as *mut core::ffi::c_void,
            total as u32,
            FILE_RENAME_INFORMATION_EX_CLASS,
        )
    };
    if status < 0 {
        if rename_ex_unsupported_status(status) {
            return Err(RenameExError::Unsupported);
        }
        return Err(RenameExError::Failed(nt_error(status)));
    }
    Ok(())
}

pub(crate) fn list_directory(dir: &File) -> io::Result<Vec<String>> {
    const BUFFER_BYTES: usize = 64 * 1024;
    let mut buffer = vec![0u64; BUFFER_BYTES / 8];
    let mut names = Vec::new();
    let mut first = true;
    loop {
        let mut iosb = IoStatusBlock {
            status: 0,
            information: 0,
        };
        // SAFETY: `buffer` is 8-byte aligned and 64 KiB; iosb is a valid out-param; no event or
        // APC is used and the handle is a live directory handle with list access.
        let status = unsafe {
            NtQueryDirectoryFile(
                handle_of(dir),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut iosb,
                buffer.as_mut_ptr() as *mut core::ffi::c_void,
                BUFFER_BYTES as u32,
                FILE_DIRECTORY_INFORMATION_CLASS,
                0,
                ptr::null_mut(),
                u8::from(first),
            )
        };
        first = false;
        if status == STATUS_NO_MORE_FILES {
            return Ok(names);
        }
        if status < 0 && status != STATUS_BUFFER_OVERFLOW {
            return Err(nt_error(status));
        }
        let written = iosb.information.min(BUFFER_BYTES);
        if written < 64 {
            if status == STATUS_BUFFER_OVERFLOW {
                continue;
            }
            return Ok(names);
        }
        let base = buffer.as_ptr() as *const u8;
        let mut offset = 0usize;
        loop {
            if offset + 64 > written {
                break;
            }
            // SAFETY: offset+64 is inside the written buffer; fields are read unaligned from the
            // native FILE_DIRECTORY_INFORMATION layout.
            let next =
                unsafe { ptr::read_unaligned(base.add(offset) as *const u32) } as usize;
            let name_len =
                unsafe { ptr::read_unaligned(base.add(offset + 60) as *const u32) } as usize;
            if name_len % 2 == 0 && offset + 64 + name_len <= written {
                // SAFETY: the name bytes are inside the written buffer and aligned to UTF-16.
                let slice = unsafe {
                    std::slice::from_raw_parts(
                        base.add(offset + 64) as *const u16,
                        name_len / 2,
                    )
                };
                let name = String::from_utf16_lossy(slice);
                if !name.is_empty() && name != "." && name != ".." {
                    names.push(name);
                }
            }
            if next == 0 {
                break;
            }
            if next < 64 || offset.saturating_add(next) >= written {
                break;
            }
            offset += next;
        }
        if status == STATUS_BUFFER_OVERFLOW {
            continue;
        }
        // Query again with RestartScan = FALSE until the kernel reports no more files.
    }
}

pub(crate) fn lock_exclusive_file(file: &File) -> io::Result<()> {
    // SAFETY: all-zero is a valid OVERLAPPED and it stays local for the duration of the call.
    let mut overlapped: Overlapped = unsafe { core::mem::zeroed() };
    // SAFETY: live handle and local OVERLAPPED; the full file range is locked exclusively.
    let ok = unsafe {
        LockFileEx(
            handle_of(file),
            LOCKFILE_EXCLUSIVE_LOCK,
            0,
            MAXDWORD,
            MAXDWORD,
            &mut overlapped,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn unlock_file(file: &File) -> io::Result<()> {
    // SAFETY: all-zero is a valid OVERLAPPED and it stays local for the duration of the call.
    let mut overlapped: Overlapped = unsafe { core::mem::zeroed() };
    // SAFETY: live handle and local OVERLAPPED; unlocks the same full range.
    let ok = unsafe {
        UnlockFileEx(
            handle_of(file),
            0,
            MAXDWORD,
            MAXDWORD,
            &mut overlapped,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}


pub(crate) fn set_nonblocking_raw(handle: RawHandle) -> io::Result<()> {
    let raw = raw_handle(handle);
    // SAFETY: GetFileType reads the object type of the live handle.
    let kind = unsafe { GetFileType(raw) };
    match kind {
        FILE_TYPE_PIPE => {
            let mode = PIPE_NOWAIT;
            // SAFETY: the pipe handle is live and `mode` is a valid out/in pointer with null
            // optional max-count and timeout arguments.
            let ok = unsafe {
                SetNamedPipeHandleState(raw, &mode, ptr::null(), ptr::null())
            };
            if ok == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }
        FILE_TYPE_DISK => Ok(()),
        FILE_TYPE_UNKNOWN => {
            let error = io::Error::last_os_error();
            if error.raw_os_error().unwrap_or(0) != 0 {
                Err(error)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "cannot set nonblocking mode on an unknown handle type",
                ))
            }
        }
        FILE_TYPE_CHAR => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "cannot set nonblocking mode on a character device handle",
        )),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("cannot set nonblocking mode on handle type {kind}"),
        )),
    }
}

pub(crate) fn create_symlink_w(target: &Path, link: &Path, is_dir: bool) -> io::Result<()> {
    let target_wide = wide_null(target.as_os_str());
    let link_wide = wide_null(link.as_os_str());
    let type_flag = if is_dir {
        SYMBOLIC_LINK_FLAG_DIRECTORY
    } else {
        SYMBOLIC_LINK_FLAG_FILE
    };
    let flags = type_flag | SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE;
    // SAFETY: both path buffers are NUL-terminated UTF-16 alive for the call.
    let ok = unsafe {
        CreateSymbolicLinkW(link_wide.as_ptr(), target_wide.as_ptr(), flags)
    };
    if ok != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER) {
        // Older systems reject the unprivileged flag as an invalid parameter; retry without it so
        // an elevated/developer-mode environment still creates a real link, otherwise the real
        // permission error is returned.
        // SAFETY: same live NUL-terminated path buffers, without the optional flag.
        let ok = unsafe {
            CreateSymbolicLinkW(link_wide.as_ptr(), target_wide.as_ptr(), type_flag)
        };
        if ok != 0 {
            return Ok(());
        }
        return Err(io::Error::last_os_error());
    }
    Err(error)
}







// ---------------------------------------------------------------------------------------------
// Windows confinement FFI: AppContainer/restricted token, job object and per-run ACLs.
// Everything below stays inside this module (`#![allow(unsafe_code)]`); the rest of the crate
// calls the safe wrappers exposed here.
// ---------------------------------------------------------------------------------------------

use std::sync::Arc;

use super::sandbox::{SandboxStdio, WindowsConfinementPlan, WindowsProbe};

type PSID = *mut core::ffi::c_void;
type PACL = *mut core::ffi::c_void;
type PSECURITY_DESCRIPTOR = *mut core::ffi::c_void;

const SEC_E_OK: i32 = 0;
const ERROR_SUCCESS: u32 = 0;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 0x0000_0102;
const INFINITE: u32 = 0xFFFF_FFFF;

const CREATE_SUSPENDED: u32 = 0x0000_0004;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_UNICODE_ENVIRONMENT: u32 = 0x0000_0400;
const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
const STARTF_USESTDHANDLES: u32 = 0x0000_0100;

const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const INVALID_FILE_ATTRIBUTES: u32 = 0xFFFF_FFFF;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6;
const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4;

const TOKEN_ALL_ACCESS: u32 = 0x000F_01FF;
const DISABLE_MAX_PRIVILEGE: u32 = 0x0000_0001;
const SE_PRIVILEGE_ENABLED: u32 = 0x0000_0002;
const DUPLICATE_SAME_ACCESS: u32 = 0x0000_0002;
const UNPROTECTED_DACL_SECURITY_INFORMATION: u32 = 0x2000_0000;

const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: i32 = 9;
const JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION: u32 = 0x0000_0400;
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x0002_0002;
const PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES: usize = 0x0002_0009;
/// `ProcThreadAttributeValue(22, FALSE, TRUE, FALSE)` from `processthreadsapi.h`.
const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;

/// Honest user-facing requirement when the ConPTY entry points are absent from kernel32.
pub(crate) const CONPTY_REQUIREMENT: &str =
    "terminal sessions require Windows 10 version 1809 (ConPTY) or later";

const TRUSTEE_IS_SID: i32 = 0;
const TRUSTEE_IS_UNKNOWN: i32 = 0;
const GRANT_ACCESS: i32 = 1;
const CONTAINER_OBJECT_INHERIT: u32 = 0x0000_0001 | 0x0000_0002;

const FILE_READ_DATA: u32 = 0x0000_0001;
const FILE_WRITE_DATA: u32 = 0x0000_0002;
const FILE_APPEND_DATA: u32 = 0x0000_0004;
const FILE_WRITE_EA: u32 = 0x0000_0010;
const FILE_EXECUTE: u32 = 0x0000_0020;
const FILE_WRITE_ATTRIBUTES: u32 = 0x0000_0100;

const READ_EXEC_MASK: u32 = FILE_READ_DATA
    | FILE_READ_EA
    | FILE_EXECUTE
    | FILE_READ_ATTRIBUTES
    | READ_CONTROL
    | SYNCHRONIZE;
const MODIFY_MASK: u32 = READ_EXEC_MASK
    | FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_EA
    | FILE_WRITE_ATTRIBUTES
    | DELETE;

#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: *mut core::ffi::c_void,
    inherit: BOOL,
}

#[repr(C)]
struct StartupInfoW {
    cb: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    x: u32,
    y: u32,
    x_size: u32,
    y_size: u32,
    x_count_chars: u32,
    y_count_chars: u32,
    fill_attribute: u32,
    flags: u32,
    show_window: u16,
    cb_reserved2: u16,
    reserved2: *mut u8,
    std_input: HANDLE,
    std_output: HANDLE,
    std_error: HANDLE,
}

#[repr(C)]
struct StartupInfoExW {
    startup_info: StartupInfoW,
    attribute_list: *mut core::ffi::c_void,
}

#[repr(C)]
struct ProcessInformation {
    process: HANDLE,
    thread: HANDLE,
    process_id: u32,
    thread_id: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct Coord {
    x: i16,
    y: i16,
}

#[repr(C)]
struct Luid {
    low: u32,
    high: i32,
}

#[repr(C)]
struct LuidAndAttributes {
    luid: Luid,
    attributes: u32,
}

#[repr(C)]
struct SecurityCapabilities {
    app_container_sid: PSID,
    capabilities: *mut SidAndAttributes,
    capability_count: u32,
    reserved: u32,
}

#[repr(C)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[repr(C)]
struct JobObjectExtendedLimitInformation {
    basic_limit_information: JobObjectBasicLimitInformation,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[repr(C)]
struct TrusteeW {
    multiple_trustee: *mut core::ffi::c_void,
    multiple_trustee_operation: i32,
    trustee_form: i32,
    trustee_type: i32,
    name: *mut u16,
}

#[repr(C)]
struct ExplicitAccessW {
    access_permissions: u32,
    access_mode: i32,
    inheritance: i32,
    trustee: TrusteeW,
}

#[repr(C)]
struct GenericMapping {
    generic_read: u32,
    generic_write: u32,
    generic_execute: u32,
    generic_all: u32,
}

#[repr(C)]
struct PrivilegeSet {
    count: u32,
    control: u32,
    luid: Luid,
    attributes: u32,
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
    fn CreateJobObjectW(attributes: *const SecurityAttributes, name: *const u16) -> HANDLE;
    fn SetInformationJobObject(
        job: HANDLE,
        class: i32,
        info: *const core::ffi::c_void,
        info_len: u32,
    ) -> BOOL;
    fn AssignProcessToJobObject(job: HANDLE, process: HANDLE) -> BOOL;
    fn TerminateJobObject(job: HANDLE, exit_code: u32) -> BOOL;
    fn IsProcessInJob(process: HANDLE, job: HANDLE, result: *mut BOOL) -> BOOL;
    fn CreatePipe(
        read: *mut HANDLE,
        write: *mut HANDLE,
        attributes: *mut SecurityAttributes,
        size: u32,
    ) -> BOOL;
    fn SetHandleInformation(handle: HANDLE, mask: u32, flags: u32) -> BOOL;
    fn DuplicateHandle(
        source_process: HANDLE,
        source: HANDLE,
        target_process: HANDLE,
        target: *mut HANDLE,
        access: u32,
        inherit: BOOL,
        options: u32,
    ) -> BOOL;
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    fn GetWindowsDirectoryW(buffer: *mut u16, size: u32) -> u32;
    fn GetFileAttributesW(name: *const u16) -> u32;
    fn InitializeProcThreadAttributeList(
        list: *mut core::ffi::c_void,
        count: u32,
        flags: u32,
        size: *mut usize,
    ) -> BOOL;
    fn UpdateProcThreadAttribute(
        list: *mut core::ffi::c_void,
        flags: u32,
        attribute: usize,
        value: *mut core::ffi::c_void,
        size: usize,
        previous: *mut core::ffi::c_void,
        return_size: *mut usize,
    ) -> BOOL;
    fn DeleteProcThreadAttributeList(list: *mut core::ffi::c_void);
    fn CreateProcessW(
        application: *const u16,
        command_line: *mut u16,
        process_attributes: *mut SecurityAttributes,
        thread_attributes: *mut SecurityAttributes,
        inherit_handles: BOOL,
        flags: u32,
        environment: *const core::ffi::c_void,
        current_dir: *const u16,
        startup_info: *mut StartupInfoW,
        process_info: *mut ProcessInformation,
    ) -> BOOL;
    fn ResumeThread(thread: HANDLE) -> u32;
    fn TerminateProcess(process: HANDLE, exit_code: u32) -> BOOL;
    fn WaitForSingleObject(handle: HANDLE, millis: u32) -> u32;
    fn GetExitCodeProcess(process: HANDLE, code: *mut u32) -> BOOL;
    fn GetLastError() -> u32;
    fn CreateEventW(
        attributes: *const core::ffi::c_void,
        manual_reset: BOOL,
        initial_state: BOOL,
        name: *const u16,
    ) -> HANDLE;
    fn ResetEvent(event: HANDLE) -> BOOL;
    fn CancelIoEx(file: HANDLE, overlapped: *const Overlapped) -> BOOL;
    fn ReadFile(
        file: HANDLE,
        buffer: *mut core::ffi::c_void,
        to_read: u32,
        read: *mut u32,
        overlapped: *mut Overlapped,
    ) -> BOOL;
    fn WriteFile(
        file: HANDLE,
        buffer: *const core::ffi::c_void,
        to_write: u32,
        written: *mut u32,
        overlapped: *mut Overlapped,
    ) -> BOOL;
    fn GetOverlappedResult(
        file: HANDLE,
        overlapped: *mut Overlapped,
        transferred: *mut u32,
        wait: BOOL,
    ) -> BOOL;
    fn WaitNamedPipeW(name: *const u16, timeout: u32) -> BOOL;
    fn GetStdHandle(which: u32) -> HANDLE;
    fn GetModuleHandleW(name: *const u16) -> HMODULE;
    fn LoadLibraryW(name: *const u16) -> HINSTANCE;
    fn GetProcAddress(module: HINSTANCE, name: *const u8) -> *mut core::ffi::c_void;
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
    fn CreateRestrictedToken(
        existing: HANDLE,
        flags: u32,
        disable_count: u32,
        disable: *const SidAndAttributes,
        delete_count: u32,
        delete: *const LuidAndAttributes,
        restrict_count: u32,
        restrict: *const SidAndAttributes,
        new_token: *mut HANDLE,
    ) -> BOOL;
    fn CreateProcessAsUserW(
        token: HANDLE,
        application: *const u16,
        command_line: *mut u16,
        process_attributes: *mut SecurityAttributes,
        thread_attributes: *mut SecurityAttributes,
        inherit_handles: BOOL,
        flags: u32,
        environment: *const core::ffi::c_void,
        current_dir: *const u16,
        startup_info: *mut StartupInfoW,
        process_info: *mut ProcessInformation,
    ) -> BOOL;
    fn ConvertStringSidToSidW(string: *const u16, sid: *mut PSID) -> BOOL;
    fn FreeSid(sid: PSID) -> *mut core::ffi::c_void;
    fn GetNamedSecurityInfoW(
        object: *const u16,
        object_type: i32,
        security_info: u32,
        owner: *mut PSID,
        group: *mut PSID,
        dacl: *mut PACL,
        sacl: *mut PACL,
        sd: *mut PSECURITY_DESCRIPTOR,
    ) -> u32;
    fn SetEntriesInAclW(
        count: u32,
        entries: *const ExplicitAccessW,
        old_acl: PACL,
        new_acl: *mut *mut PACL,
    ) -> u32;
    fn GetSecurityDescriptorDacl(
        sd: PSECURITY_DESCRIPTOR,
        present: *mut BOOL,
        dacl: *mut *mut PACL,
        defaulted: *mut BOOL,
    ) -> BOOL;
    fn AccessCheck(
        descriptor: PSECURITY_DESCRIPTOR,
        token: HANDLE,
        desired_access: u32,
        generic_mapping: *const GenericMapping,
        privilege_set: *mut PrivilegeSet,
        privilege_set_len: *mut u32,
        granted_access: *mut u32,
        access_status: *mut BOOL,
    ) -> BOOL;
    fn LookupPrivilegeValueW(
        system_name: *const u16,
        privilege_name: *const u16,
        luid: *mut Luid,
    ) -> BOOL;
    fn PrivilegeCheck(
        token: HANDLE,
        required: *mut PrivilegeSet,
        result: *mut BOOL,
    ) -> BOOL;
    fn GetSecurityDescriptorControl(
        descriptor: PSECURITY_DESCRIPTOR,
        control: *mut u16,
        revision: *mut u32,
    ) -> BOOL;
}

type CreateAppContainerProfileFn = unsafe extern "system" fn(
    name: *const u16,
    display: *const u16,
    description: *const u16,
    capabilities: *const SidAndAttributes,
    capability_count: u32,
    sid: *mut PSID,
) -> i32;
type DeleteAppContainerProfileFn = unsafe extern "system" fn(name: *const u16) -> i32;
type DeriveAppContainerSidFn =
    unsafe extern "system" fn(name: *const u16, sid: *mut PSID) -> i32;

fn userenv_symbol(name: &[u8]) -> *mut core::ffi::c_void {
    let dll = wide_null(OsStr::new("userenv.dll"));
    // SAFETY: LoadLibraryW reads the wide NUL-terminated name; the module stays loaded for the
    // process lifetime so returned pointers remain valid.
    let module = unsafe { LoadLibraryW(dll.as_ptr()) };
    if module.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: `name` is NUL-terminated and `module` is a live module handle.
    unsafe { GetProcAddress(module, name.as_ptr()) }
}

// SAFETY: Win32 kernel handles are thread-safe kernel objects; ownership is unique and shared
// access only passes the handle value to thread-safe Win32 APIs.
unsafe impl Send for OwnedHandle {}
// SAFETY: see above; `&OwnedHandle` is shared across the UI and emitter threads for wait/resize.
unsafe impl Sync for OwnedHandle {}

struct OwnedLocal(*mut core::ffi::c_void);

impl Drop for OwnedLocal {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from an API allocating with the process heap / LocalAlloc.
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}

struct OwnedSid {
    sid: PSID,
    container: bool,
}

impl Drop for OwnedSid {
    fn drop(&mut self) {
        if !self.sid.is_null() {
            // SAFETY: the SID was allocated by FreeSid-compatible APIs (AppContainer profile or
            // ConvertStringSidToSidW).
            unsafe {
                if self.container {
                    FreeSid(self.sid);
                } else {
                    LocalFree(self.sid);
                }
            }
        }
    }
}

/// Safe owned Win32 handle exposed to `sandbox.rs` for pipe ends.
pub struct WinHandle(OwnedHandle);

impl WinHandle {
    /// Transfers ownership to a `std::fs::File`, which closes the handle exactly once.
    pub fn into_file(self) -> std::fs::File {
        self.0.into_file()
    }
}

fn fixed_wide_dir(getter: unsafe extern "system" fn(*mut u16, u32) -> u32) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 260];
    for _ in 0..4 {
        // SAFETY: `buffer` is writable for its full length and the getter writes NUL-terminated
        // UTF-16 up to that size.
        let len = unsafe { getter(buffer.as_mut_ptr(), buffer.len() as u32) };
        if len == 0 {
            return None;
        }
        if (len as usize) < buffer.len() {
            let text = wide_to_string(&buffer[..len as usize]);
            return (!text.is_empty()).then(|| PathBuf::from(text));
        }
        buffer.resize(len as usize + 1, 0);
    }
    None
}

/// Real Windows system directory (`GetSystemDirectoryW`).
pub fn system_directory() -> Option<PathBuf> {
    fixed_wide_dir(GetSystemDirectoryW)
}

/// Real Windows directory (`GetWindowsDirectoryW`).
pub fn windows_directory() -> Option<PathBuf> {
    fixed_wide_dir(GetWindowsDirectoryW)
}

/// Real user profile from the environment (never a fixed path).
pub fn user_profile() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|value| !value.is_empty()))
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// Resolve the final path of an existing file/directory handle (detects junctions/symlinks).
pub fn resolved_final_path(path: &Path) -> Result<PathBuf, String> {
    let wide = wide_null(path.as_os_str());
    // SAFETY: `wide` is NUL-terminated; opening with backup semantics accepts directories.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null_mut(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if handle.is_null() || handle as isize == INVALID_HANDLE_VALUE {
        return Err(format!(
            "cannot open {} to resolve its final path",
            path.display()
        ));
    }
    let handle = OwnedHandle(handle);
    let mut buffer = vec![0u16; 1024];
    for _ in 0..4 {
        // SAFETY: buffer is writable; the API returns required length on overflow.
        let len = unsafe {
            GetFinalPathNameByHandleW(handle.0, buffer.as_mut_ptr(), buffer.len() as u32, 0)
        };
        if len == 0 {
            return Err(format!("cannot resolve final path of {}", path.display()));
        }
        if (len as usize) < buffer.len() {
            let text = wide_to_string(&buffer[..len as usize]);
            return Ok(PathBuf::from(text));
        }
        buffer.resize(len as usize + 1, 0);
    }
    Err(format!("final path of {} exceeds the supported length", path.display()))
}

fn path_has_reparse_attributes(path: &Path) -> bool {
    let wide = wide_null(path.as_os_str());
    // SAFETY: `wide` is NUL-terminated and GetFileAttributesW only reads it.
    let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
    attrs != INVALID_FILE_ATTRIBUTES && attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Whether Windows reports `path` as a reparse point (symlink/junction).
pub fn is_reparse_point(path: &Path) -> bool {
    path_has_reparse_attributes(path)
}

/// Probe the real Windows confinement capabilities without assuming a build, SKU or vendor.
pub fn probe_confinement() -> WindowsProbe {
    // SAFETY: creating/closing a job object takes only null attributes/name.
    let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    let job_object = if !job.is_null() {
        let job = OwnedHandle(job);
        let mut info: JobObjectExtendedLimitInformation =
            // SAFETY: all-zero is valid for this C struct.
            unsafe { core::mem::zeroed() };
        info.basic_limit_information.limit_flags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        // SAFETY: `job` is live and `info` is correctly sized.
        let ok = unsafe {
            SetInformationJobObject(
                job.0,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                &info as *const _ as *const core::ffi::c_void,
                size_of::<JobObjectExtendedLimitInformation>() as u32,
            )
        };
        ok != 0
    } else {
        false
    };

    let restricted_token = {
        // SAFETY: OpenProcessToken writes one handle into `token`.
        let mut token: HANDLE = ptr::null_mut();
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token) };
        if opened != 0 && !token.is_null() {
            let existing = OwnedHandle(token);
            let mut new_token: HANDLE = ptr::null_mut();
            // SAFETY: all optional SID arrays are empty and null; output is one handle.
            let ok = unsafe {
                CreateRestrictedToken(
                    existing.0,
                    DISABLE_MAX_PRIVILEGE,
                    0,
                    ptr::null(),
                    0,
                    ptr::null(),
                    0,
                    ptr::null(),
                    &mut new_token,
                )
            };
            if ok != 0 && !new_token.is_null() {
                let _ = OwnedHandle(new_token);
                true
            } else {
                false
            }
        } else {
            false
        }
    };

    let acls = match system_directory() {
        Some(dir) => {
            let wide = wide_null(dir.as_os_str());
            let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
            let mut dacl: PACL = ptr::null_mut();
            // SAFETY: outputs are valid pointers; the returned SD is freed with LocalFree.
            let rc = unsafe {
                GetNamedSecurityInfoW(
                    wide.as_ptr(),
                    SE_FILE_OBJECT as i32,
                    DACL_SECURITY_INFORMATION,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut dacl,
                    ptr::null_mut(),
                    &mut sd,
                )
            };
            if rc == ERROR_SUCCESS && !sd.is_null() {
                let _ = OwnedLocal(sd);
                true
            } else {
                false
            }
        }
        None => false,
    };

    let app_container = {
        let Some(symbol) = non_null(userenv_symbol(b"DeriveAppContainerSidFromAppContainerName\0"))
        else {
            return WindowsProbe {
                app_container: false,
                restricted_token,
                job_object,
                acls,
            };
        };
        // SAFETY: the symbol has the documented signature from userenv.dll.
        let derive: DeriveAppContainerSidFn = unsafe { std::mem::transmute(symbol) };
        let name = wide_null(OsStr::new("ada.probe.container"));
        let mut sid: PSID = ptr::null_mut();
        let hr = unsafe { derive(name.as_ptr(), &mut sid) };
        if hr == SEC_E_OK && !sid.is_null() {
            let _ = OwnedSid {
                sid,
                container: true,
            };
            true
        } else {
            false
        }
    };

    WindowsProbe {
        app_container,
        restricted_token,
        job_object,
        acls,
    }
}

fn non_null(ptr: *mut core::ffi::c_void) -> Option<*mut core::ffi::c_void> {
    (!ptr.is_null()).then_some(ptr)
}

fn appcontainer_symbols() -> Option<(CreateAppContainerProfileFn, DeleteAppContainerProfileFn)> {
    let create = non_null(userenv_symbol(b"CreateAppContainerProfile\0"))?;
    let delete = non_null(userenv_symbol(b"DeleteAppContainerProfile\0"))?;
    // SAFETY: both symbols come from userenv.dll with the documented signatures.
    let create: CreateAppContainerProfileFn = unsafe { std::mem::transmute(create) };
    let delete: DeleteAppContainerProfileFn = unsafe { std::mem::transmute(delete) };
    Some((create, delete))
}

fn capability_sid(name: &str) -> Option<OwnedSid> {
    let wide = wide_null(OsStr::new(name));
    let mut sid: PSID = ptr::null_mut();
    // SAFETY: ConvertStringSidToSidW allocates a SID freed with LocalFree.
    let ok = unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) };
    (ok != 0 && !sid.is_null()).then(|| OwnedSid {
        sid,
        container: false,
    })
}

fn sid_text(parts: &[u32]) -> String {
    let mut out = String::from("S");
    for part in parts {
        out.push('-');
        out.push_str(&part.to_string());
    }
    out
}

struct AclRollback {
    path: PathBuf,
    wide: Vec<u16>,
    display: String,
    original_sd: OwnedLocal,
}

fn apply_ace(path: &Path, sid: PSID, mask: u32, inheritance: u32) -> Result<AclRollback, String> {
    let wide = wide_null(path.as_os_str());
    let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let mut dacl: PACL = ptr::null_mut();
    // SAFETY: all out-parameters are valid; the returned security descriptor is LocalFree-owned.
    let rc = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT as i32,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut sd,
        )
    };
    if rc != ERROR_SUCCESS || sd.is_null() {
        return Err(format!(
            "cannot read the ACL of {} (error {rc})",
            path.display()
        ));
    }
    let original_sd = OwnedLocal(sd);
    let mut control: u16 = 0;
    let mut revision: u32 = 0;
    // SAFETY: saved descriptor is alive; GetSecurityDescriptorControl fills control/revision.
    let control_ok = unsafe {
        GetSecurityDescriptorControl(original_sd.0, &mut control, &mut revision)
    };
    if control_ok == 0 {
        return Err(format!(
            "cannot read the ACL control flags of {}",
            path.display()
        ));
    }
    let apply_info = DACL_SECURITY_INFORMATION
        | if control & SE_DACL_PROTECTED != 0 {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
    let explicit = ExplicitAccessW {
        access_permissions: mask,
        access_mode: GRANT_ACCESS,
        inheritance: inheritance as i32,
        trustee: TrusteeW {
            multiple_trustee: ptr::null_mut(),
            multiple_trustee_operation: 0,
            trustee_form: TRUSTEE_IS_SID,
            trustee_type: TRUSTEE_IS_UNKNOWN,
            name: sid as *mut u16,
        },
    };
    let mut new_dacl: *mut PACL = ptr::null_mut();
    // SAFETY: `explicit` stays alive, old ACL pointer may be null when no DACL is present.
    let rc = unsafe { SetEntriesInAclW(1, &explicit, dacl, &mut new_dacl) };
    if rc != ERROR_SUCCESS || new_dacl.is_null() {
        return Err(format!(
            "cannot build the ACL entry for {} (error {rc})",
            path.display()
        ));
    }
    let new_dacl_owner = OwnedLocal(new_dacl as *mut core::ffi::c_void);
    // SAFETY: SetNamedSecurityInfoW applies the new DACL to the object.
    let rc = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr() as *mut u16,
            SE_FILE_OBJECT as i32,
            apply_info,
            ptr::null_mut(),
            ptr::null_mut(),
            new_dacl_owner.0 as PACL,
            ptr::null_mut(),
        )
    };
    drop(new_dacl_owner);
    if rc != ERROR_SUCCESS {
        return Err(format!(
            "cannot apply the ACL entry to {} (error {rc})",
            path.display()
        ));
    }
    Ok(AclRollback {
        path: path.to_path_buf(),
        wide,
        display: path.display().to_string(),
        original_sd,
    })
}

fn restore_acl(rollback: &AclRollback) -> Result<(), String> {
    let mut present: BOOL = 0;
    let mut dacl: *mut PACL = ptr::null_mut();
    let mut defaulted: BOOL = 0;
    // SAFETY: saved descriptor is alive; GetSecurityDescriptorDacl fills the DACL pointer.
    let ok = unsafe {
        GetSecurityDescriptorDacl(
            rollback.original_sd.0,
            &mut present,
            &mut dacl,
            &mut defaulted,
        )
    };
    if ok == 0 {
        return Err(format!(
            "ada-sandbox: cannot read the saved ACL descriptor for {}",
            rollback.display
        ));
    }
    let mut control: u16 = 0;
    let mut revision: u32 = 0;
    // SAFETY: saved descriptor is alive; GetSecurityDescriptorControl fills control/revision.
    let ok = unsafe {
        GetSecurityDescriptorControl(rollback.original_sd.0, &mut control, &mut revision)
    };
    if ok == 0 {
        return Err(format!(
            "ada-sandbox: cannot read the saved ACL control flags for {}",
            rollback.display
        ));
    }
    let dacl = if present != 0 { dacl as PACL } else { ptr::null_mut() };
    let info = DACL_SECURITY_INFORMATION
        | if control & SE_DACL_PROTECTED != 0 {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
    // SAFETY: restores the original DACL and protection bits on the same path.
    let rc = unsafe {
        SetNamedSecurityInfoW(
            rollback.wide.as_ptr() as *mut u16,
            SE_FILE_OBJECT as i32,
            info,
            ptr::null_mut(),
            ptr::null_mut(),
            dacl,
            ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!(
            "ada-sandbox: cannot restore the ACL of {} (error {rc})",
            rollback.display
        ));
    }
    Ok(())
}

struct WindowsJob {
    handle: OwnedHandle,
}

impl WindowsJob {
    fn terminate(&self) {
        // SAFETY: handle is live for the lifetime of this object.
        unsafe {
            TerminateJobObject(self.handle.0, 1);
        }
    }
}

impl Drop for WindowsJob {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// RAII guard that rolls back per-run ACLs, deletes the AppContainer profile, frees the ephemeral
/// SID and terminates/closes the job on every outcome (error, timeout, cancellation or panic).
/// Resource order and transitions come from the pure [`super::sandbox::WindowsGuardState`].
pub struct WindowsGuard {
    acl_rollbacks: Vec<AclRollback>,
    sid: Option<OwnedSid>,
    job: Option<Arc<WindowsJob>>,
    delete_profile: Option<DeleteAppContainerProfileFn>,
    state: super::sandbox::WindowsGuardState,
    suspended_process: Option<OwnedHandle>,
}

impl WindowsGuard {
    fn prepare(
        plan: &WindowsConfinementPlan,
        capability_sids: &mut Vec<OwnedSid>,
    ) -> Result<Self, String> {
        let mut guard = WindowsGuard {
            acl_rollbacks: Vec::new(),
            sid: None,
            job: None,
            delete_profile: None,
            state: super::sandbox::WindowsGuardState::new(),
            suspended_process: None,
        };
        let name_text = plan.ephemeral_sid.clone();
        let name = wide_null(OsStr::new(&name_text));
        let (create, delete) = appcontainer_symbols()
            .ok_or_else(|| "ada-sandbox: AppContainer APIs are unavailable".to_owned())?;
        let display = name.clone();
        let description = name.clone();
        let caps_structs: Vec<SidAndAttributes> = capability_sids
            .iter()
            .map(|cap| SidAndAttributes {
                sid: cap.sid,
                attributes: 0x4,
            })
            .collect();
        let mut sid: PSID = ptr::null_mut();
        // SAFETY: all strings are NUL-terminated and capabilities live for the call.
        let hr = unsafe {
            create(
                name.as_ptr(),
                display.as_ptr(),
                description.as_ptr(),
                caps_structs.as_ptr(),
                caps_structs.len() as u32,
                &mut sid,
            )
        };
        if hr != SEC_E_OK || sid.is_null() {
            return Err(format!(
                "ada-sandbox: cannot create AppContainer profile (hr 0x{:08x})",
                hr as u32
            ));
        }
        guard.delete_profile = Some(delete);
        guard.state.record_profile(name_text);
        guard.sid = Some(OwnedSid {
            sid,
            container: true,
        });
        guard.state.record_sid();

        // Create the job object before applying ACLs so a failure here never leaves ACLs behind.
        // SAFETY: null name/attributes create an anonymous job object.
        let raw_job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if raw_job.is_null() {
            return Err("ada-sandbox: cannot create the job object".to_owned());
        }
        let job = Arc::new(WindowsJob {
            handle: OwnedHandle(raw_job),
        });
        let mut info: JobObjectExtendedLimitInformation =
            // SAFETY: all-zero is valid for this plain C struct.
            unsafe { core::mem::zeroed() };
        info.basic_limit_information.limit_flags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        // SAFETY: `info` is sized per the class and the job handle is live.
        let ok = unsafe {
            SetInformationJobObject(
                job.handle.0,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                &info as *const _ as *const core::ffi::c_void,
                size_of::<JobObjectExtendedLimitInformation>() as u32,
            )
        };
        if ok == 0 {
            return Err("ada-sandbox: cannot configure the job object".to_owned());
        }
        guard.job = Some(job);
        guard.state.record_job();

        let system_dirs: Vec<PathBuf> = [system_directory(), windows_directory()]
            .into_iter()
            .flatten()
            .collect();
        let is_system = |path: &Path| {
            system_dirs
                .iter()
                .any(|dir| super::sandbox::windows_path_is_within(dir, path))
        };
        let sid_ptr = guard.sid.as_ref().map(|s| s.sid).unwrap_or(ptr::null_mut());
        // System locations are never modified: the OS grants read/execute to AppContainer and the
        // real process token is checked with AccessCheck before resume. No ancestor is modified;
        // the confinement tokens carry SeChangeNotifyPrivilege, verified before resume.
        for path in &plan.read_only {
            if is_system(path) {
                if path_has_reparse_attributes(path) {
                    return Err(format!(
                        "ada-sandbox: system path {} is a reparse point",
                        path.display()
                    ));
                }
                continue;
            }
            let rollback = apply_ace(path, sid_ptr, READ_EXEC_MASK, CONTAINER_OBJECT_INHERIT)?;
            guard.state.record_acl(path.clone());
            guard.acl_rollbacks.push(rollback);
        }
        for path in &plan.writable {
            let rollback = apply_ace(path, sid_ptr, MODIFY_MASK, CONTAINER_OBJECT_INHERIT)?;
            guard.state.record_acl(path.clone());
            guard.acl_rollbacks.push(rollback);
        }
        Ok(guard)
    }

    fn job(&self) -> Option<&Arc<WindowsJob>> {
        self.job.as_ref()
    }
}

impl Drop for WindowsGuard {
    fn drop(&mut self) {
        use super::sandbox::WindowsCleanupAction;
        for action in self.state.cleanup_actions() {
            match action {
                WindowsCleanupAction::TerminateSuspended => {
                    if let Some(process) = self.suspended_process.take() {
                        // SAFETY: the suspended process handle is live and owned here.
                        unsafe {
                            TerminateProcess(process.0, 1);
                        }
                    }
                }
                WindowsCleanupAction::TerminateJob => {
                    if let Some(job) = self.job.take() {
                        job.terminate();
                    }
                }
                WindowsCleanupAction::RestoreAcl(path) => {
                    if let Some(index) =
                        self.acl_rollbacks.iter().position(|entry| entry.path == path)
                    {
                        let rollback = self.acl_rollbacks.remove(index);
                        if let Err(first) = restore_acl(&rollback) {
                            if let Err(second) = restore_acl(&rollback) {
                                eprintln!(
                                    "ADA: failed to restore the ACL of {}: {first}; retry: {second}",
                                    rollback.display
                                );
                            }
                        }
                    } else {
                        eprintln!(
                            "ADA: missing saved ACL rollback for {}",
                            path.display()
                        );
                    }
                }
                WindowsCleanupAction::DeleteProfile(name) => {
                    if let Some(delete) = self.delete_profile {
                        let wide = wide_null(OsStr::new(&name));
                        // SAFETY: wide is NUL-terminated and delete has the documented signature.
                        unsafe {
                            delete(wide.as_ptr());
                        }
                    }
                }
                WindowsCleanupAction::FreeSid => {
                    while let Some(rollback) = self.acl_rollbacks.pop() {
                        if let Err(error) = restore_acl(&rollback) {
                            eprintln!(
                                "ADA: missing ACL restore step for {}: {error}",
                                rollback.display
                            );
                        }
                    }
                    self.sid = None;
                }
            }
        }
    }
}

/// A confined child process plus the guard that cleans up every resource when dropped.
pub struct ConfinedProcess {
    pub pid: u32,
    pub stdin: Option<WinHandle>,
    pub stdout: Option<WinHandle>,
    pub stderr: Option<WinHandle>,
    process: OwnedHandle,
    guard: WindowsGuard,
}

impl ConfinedProcess {
    pub fn try_wait(&mut self) -> std::io::Result<Option<i32>> {
        // SAFETY: process handle is live; waiting with timeout 0 is non-blocking.
        let wait = unsafe { WaitForSingleObject(self.process.0, 0) };
        if wait == WAIT_TIMEOUT {
            return Ok(None);
        }
        if wait == WAIT_OBJECT_0 {
            let mut code: u32 = 0;
            // SAFETY: process handle is live and `code` is a valid out parameter.
            let ok = unsafe { GetExitCodeProcess(self.process.0, &mut code) };
            if ok != 0 {
                return Ok(Some(code as i32));
            }
        }
        Err(std::io::Error::other("ada-sandbox: cannot query the confined process"))
    }

    pub fn wait(&mut self) -> std::io::Result<i32> {
        // SAFETY: process handle is live; INFINITE waits until exit.
        let wait = unsafe { WaitForSingleObject(self.process.0, INFINITE) };
        if wait != WAIT_OBJECT_0 {
            return Err(std::io::Error::other("ada-sandbox: cannot wait for the confined process"));
        }
        let mut code: u32 = 0;
        // SAFETY: process handle is live and `code` is a valid out parameter.
        let ok = unsafe { GetExitCodeProcess(self.process.0, &mut code) };
        if ok == 0 {
            return Err(std::io::Error::other("ada-sandbox: cannot read the confined exit code"));
        }
        Ok(code as i32)
    }

    pub fn kill_handle(&self) -> Arc<dyn Fn() + Send + Sync> {
        let job = self.guard.job().cloned();
        Arc::new(move || {
            if let Some(job) = &job {
                job.terminate();
            }
        })
    }
}

fn build_environment_block(env: &[(OsString, OsString)]) -> Vec<u16> {
    let mut pairs: Vec<(String, String)> = env
        .iter()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect();
    pairs.sort_by(|a, b| a.0.to_ascii_uppercase().cmp(&b.0.to_ascii_uppercase()));
    let mut block = Vec::new();
    for (key, value) in pairs {
        if key.is_empty() || key.contains('=') || key.contains('\0') || value.contains('\0') {
            continue;
        }
        let entry = format!("{key}={value}");
        block.extend(entry.encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

fn create_pipe() -> Result<(HANDLE, HANDLE), String> {
    let mut attributes = SecurityAttributes {
        length: size_of::<SecurityAttributes>() as u32,
        descriptor: ptr::null_mut(),
        inherit: 0,
    };
    let mut read: HANDLE = ptr::null_mut();
    let mut write: HANDLE = ptr::null_mut();
    // SAFETY: attributes is valid and read/write are valid out parameters. Both ends start
    // non-inheritable; only the child ends are marked just before CreateProcess.
    let ok = unsafe { CreatePipe(&mut read, &mut write, &mut attributes, 0) };
    if ok == 0 || read.is_null() || write.is_null() {
        return Err("ada-sandbox: cannot create stdio pipe".to_owned());
    }
    Ok((read, write))
}

fn open_nul() -> Result<HANDLE, String> {
    let name = wide_null(OsStr::new("NUL"));
    let attributes = SecurityAttributes {
        length: size_of::<SecurityAttributes>() as u32,
        descriptor: ptr::null_mut(),
        inherit: 0,
    };
    // SAFETY: name is NUL-terminated; inherit starts off and is enabled only for the child.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &attributes as *const _ as *const core::ffi::c_void,
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        )
    };
    if handle.is_null() || handle as isize == INVALID_HANDLE_VALUE {
        return Err("ada-sandbox: cannot open NUL device".to_owned());
    }
    Ok(handle)
}

fn duplicate_std_handle(which: u32) -> Result<HANDLE, String> {
    // SAFETY: GetStdHandle returns a borrowed standard handle for this process.
    let source = unsafe { GetStdHandle(which) };
    if source.is_null() || source as isize == INVALID_HANDLE_VALUE {
        return Err("ada-sandbox: standard handle is unavailable".to_owned());
    }
    // SAFETY: GetCurrentProcess returns a pseudo handle valid for DuplicateHandle.
    let current = unsafe { GetCurrentProcess() };
    let mut copy: HANDLE = ptr::null_mut();
    // SAFETY: duplicate without inheritance; the child copy is marked inheritable separately.
    let ok = unsafe {
        DuplicateHandle(
            current,
            source,
            current,
            &mut copy,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 || copy.is_null() {
        return Err("ada-sandbox: cannot duplicate a standard handle".to_owned());
    }
    Ok(copy)
}

/// Marks the listed child handles inheritable only while CreateProcess runs, restoring the
/// non-inheritable flag on every exit.
struct InheritGuard {
    handles: Vec<HANDLE>,
}

impl Drop for InheritGuard {
    fn drop(&mut self) {
        for handle in &self.handles {
            // SAFETY: handles were marked by this guard and are still owned by the caller.
            unsafe {
                SetHandleInformation(*handle, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

fn token_has_access(token: HANDLE, path: &Path, desired_access: u32) -> bool {
    let wide = wide_null(path.as_os_str());
    let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let mut dacl: PACL = ptr::null_mut();
    // SAFETY: out-parameters are valid; sd is LocalFree-owned.
    let rc = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT as i32,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut sd,
        )
    };
    if rc != ERROR_SUCCESS || sd.is_null() {
        return false;
    }
    let _sd = OwnedLocal(sd);
    let mapping = GenericMapping {
        generic_read: 0,
        generic_write: 0,
        generic_execute: 0,
        generic_all: 0,
    };
    let mut privileges = PrivilegeSet {
        count: 0,
        control: 0,
        luid: Luid { low: 0, high: 0 },
        attributes: 0,
    };
    let mut privilege_len = size_of::<PrivilegeSet>() as u32;
    let mut granted: u32 = 0;
    let mut status: BOOL = 0;
    // SAFETY: descriptor, token and structs are live for the call.
    let ok = unsafe {
        AccessCheck(
            sd,
            token,
            desired_access,
            &mapping,
            &mut privileges,
            &mut privilege_len,
            &mut granted,
            &mut status,
        )
    };
    ok != 0 && status != 0
}

fn system_only(path: &Path) -> bool {
    [system_directory(), windows_directory()]
        .into_iter()
        .flatten()
        .any(|dir| super::sandbox::windows_path_is_within(&dir, path))
}

/// Verify that the effective confinement token carries an enabled `SeChangeNotifyPrivilege`
/// (bypass traverse checking), which is required to reach granted paths without touching ACLs of
/// ancestor directories.
fn verify_bypass_traverse(token: HANDLE) -> Result<(), String> {
    let name = wide_null(OsStr::new("SeChangeNotifyPrivilege"));
    let mut luid = Luid { low: 0, high: 0 };
    // SAFETY: name is NUL-terminated and luid is a valid out parameter.
    let ok = unsafe { LookupPrivilegeValueW(ptr::null(), name.as_ptr(), &mut luid) };
    if ok == 0 {
        return Err(
            "ada-sandbox: cannot resolve SeChangeNotifyPrivilege for traverse verification"
                .to_owned(),
        );
    }
    let mut required = PrivilegeSet {
        count: 1,
        control: 0,
        luid,
        attributes: SE_PRIVILEGE_ENABLED,
    };
    let mut result: BOOL = 0;
    // SAFETY: token is live and the one-privilege set is correctly sized.
    let checked = unsafe { PrivilegeCheck(token, &mut required, &mut result) };
    if checked == 0 || result == 0 {
        return Err(
            "ada-sandbox: the confinement token lacks enabled SeChangeNotifyPrivilege; command refused"
                .to_owned(),
        );
    }
    Ok(())
}

/// Verify with AccessCheck that the effective token can read/execute and cannot write the real
/// system locations in the plan. Any unverifiable path rejects the run (fail closed).
fn verify_system_read_only(plan: &WindowsConfinementPlan, token: HANDLE) -> Result<(), String> {
    let write_mask = FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_WRITE_EA | FILE_WRITE_ATTRIBUTES;
    for path in &plan.read_only {
        if !system_only(path) {
            continue;
        }
        if !token_has_access(token, path, READ_EXEC_MASK) {
            return Err(format!(
                "ada-sandbox: cannot verify read/execute access to system path {}",
                path.display()
            ));
        }
        if token_has_access(token, path, write_mask) {
            return Err(format!(
                "ada-sandbox: system path {} is writable by the confinement token",
                path.display()
            ));
        }
    }
    Ok(())
}

/// Spawn a process suspended, assign it to the non-breakaway job object, and resume it only
/// after every check passed. Any failure terminates the suspended process and drops the guard,
/// rolling back ACLs/profile/SID/job.
pub fn spawn_confined(
    plan: &WindowsConfinementPlan,
    program: &OsStr,
    args: &[OsString],
    current_dir: Option<&Path>,
    env: &[(OsString, OsString)],
    stdin: SandboxStdio,
    stdout: SandboxStdio,
    stderr: SandboxStdio,
) -> Result<ConfinedProcess, String> {
    // An elevated parent must not let CreateProcess derive the child token from its full
    // administrator token. Fail closed if elevation cannot be determined; when elevated, hand
    // CreateProcessAsUserW a restricted copy of our own token (no privileges except
    // SeChangeNotifyPrivilege) plus the AppContainer attributes. A standard parent already has no
    // elevation to inherit and keeps CreateProcessW with the AppContainer attribute.
    let parent_elevated = process_elevation().map_err(|error| {
        format!(
            "ada-sandbox: cannot determine whether the parent process is elevated ({error}); command refused"
        )
    })?;
    let restricted_token = match super::sandbox::windows_child_token_for(parent_elevated) {
        super::sandbox::WindowsChildToken::RestrictedFromParent => {
            Some(restricted_current_token()?)
        }
        super::sandbox::WindowsChildToken::AppContainerFromStandardParent => None,
    };
    let mut capability_sids: Vec<OwnedSid> = Vec::new();
    if plan.network {
        // Network capability SIDs documented for AppContainer (internet client + private network
        // client/server; no administrative capability).
        for parts in [[1_u32, 15, 3, 1], [1, 15, 3, 3]] {
            let name = sid_text(&parts);
            capability_sids.push(
                capability_sid(&name)
                    .ok_or_else(|| "ada-sandbox: cannot create the network capability SID".to_owned())?,
            );
        }
    }
    let mut guard = WindowsGuard::prepare(plan, &mut capability_sids)?;
    let job = guard
        .job()
        .cloned()
        .ok_or_else(|| "ada-sandbox: missing job object".to_owned())?;

    let mut child_handles: Vec<OwnedHandle> = Vec::new();
    let mut parent_stdin = None;
    let mut parent_stdout = None;
    let mut parent_stderr = None;
    let std_input = match stdin {
        SandboxStdio::Piped => {
            let (read, write) = create_pipe()?;
            let child_read = read;
            child_handles.push(OwnedHandle(read));
            parent_stdin = Some(WinHandle(OwnedHandle(write)));
            child_read
        }
        SandboxStdio::Null => {
            let handle = open_nul()?;
            child_handles.push(OwnedHandle(handle));
            handle
        }
        SandboxStdio::Inherit => {
            let copy = duplicate_std_handle(STD_INPUT_HANDLE)?;
            child_handles.push(OwnedHandle(copy));
            copy
        }
    };
    let std_output = match stdout {
        SandboxStdio::Piped => {
            let (read, write) = create_pipe()?;
            let child_write = write;
            parent_stdout = Some(WinHandle(OwnedHandle(read)));
            child_handles.push(OwnedHandle(write));
            child_write
        }
        SandboxStdio::Null => {
            let handle = open_nul()?;
            child_handles.push(OwnedHandle(handle));
            handle
        }
        SandboxStdio::Inherit => {
            let copy = duplicate_std_handle(STD_OUTPUT_HANDLE)?;
            child_handles.push(OwnedHandle(copy));
            copy
        }
    };
    let std_error = match stderr {
        SandboxStdio::Piped => {
            let (read, write) = create_pipe()?;
            let child_write = write;
            parent_stderr = Some(WinHandle(OwnedHandle(read)));
            child_handles.push(OwnedHandle(write));
            child_write
        }
        SandboxStdio::Null => {
            let handle = open_nul()?;
            child_handles.push(OwnedHandle(handle));
            handle
        }
        SandboxStdio::Inherit => {
            let copy = duplicate_std_handle(STD_ERROR_HANDLE)?;
            child_handles.push(OwnedHandle(copy));
            copy
        }
    };

    // Only the owned child stdio handles become inheritable, and only while CreateProcess runs;
    // parent pipe ends stay non-inheritable and inherited standard handles are duplicated first
    // (their original flags are never mutated).
    let mut inherited: Vec<HANDLE> = vec![std_input, std_output, std_error];
    inherited.sort_by_key(|handle| *handle as usize);
    inherited.dedup();
    let mut marked: Vec<HANDLE> = Vec::new();
    for &handle in &inherited {
        // SAFETY: handle is an owned live child handle.
        let ok = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
        if ok == 0 {
            for previous in &marked {
                // SAFETY: restoring the non-inheritable state on failure.
                unsafe {
                    SetHandleInformation(*previous, HANDLE_FLAG_INHERIT, 0);
                }
            }
            return Err("ada-sandbox: cannot mark a stdio handle inheritable".to_owned());
        }
        marked.push(handle);
    }
    let inherit_guard = InheritGuard { handles: marked };

    let capability_structs: Vec<SidAndAttributes> = capability_sids
        .iter()
        .map(|cap| SidAndAttributes {
            sid: cap.sid,
            attributes: 0x4,
        })
        .collect();
    let sid_ptr = guard.sid.as_ref().map(|s| s.sid).unwrap_or(ptr::null_mut());
    let mut security = SecurityCapabilities {
        app_container_sid: sid_ptr,
        capabilities: capability_structs.as_ptr() as *mut SidAndAttributes,
        capability_count: capability_structs.len() as u32,
        reserved: 0,
    };

    let attribute_count = 2u32;
    let mut attr_size: usize = 0;
    // SAFETY: first call with null list obtains the required buffer size.
    unsafe {
        InitializeProcThreadAttributeList(ptr::null_mut(), attribute_count, 0, &mut attr_size);
    }
    if attr_size == 0 {
        return Err("ada-sandbox: cannot size the process attribute list".to_owned());
    }
    let words = attr_size.div_ceil(size_of::<usize>());
    let mut attribute_buffer = vec![0usize; words];
    let attribute_list = attribute_buffer.as_mut_ptr() as *mut core::ffi::c_void;
    // SAFETY: buffer is sized from the previous API call and stays alive until CreateProcess.
    let initialized = unsafe {
        InitializeProcThreadAttributeList(attribute_list, attribute_count, 0, &mut attr_size)
    };
    if initialized == 0 {
        return Err("ada-sandbox: cannot initialize the process attribute list".to_owned());
    }
    let attribute_guard = AttributeListGuard(attribute_list);
    // SAFETY: value/size match PROC_THREAD_ATTRIBUTE_HANDLE_LIST.
    let ok = unsafe {
        UpdateProcThreadAttribute(
            attribute_list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            inherited.as_mut_ptr() as *mut core::ffi::c_void,
            inherited.len() * size_of::<HANDLE>(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err("ada-sandbox: cannot restrict the inherited handle list".to_owned());
    }
    // SAFETY: value points to a live SECURITY_CAPABILITIES struct with its SIDs alive.
    let ok = unsafe {
        UpdateProcThreadAttribute(
            attribute_list,
            0,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
            &mut security as *mut _ as *mut core::ffi::c_void,
            size_of::<SecurityCapabilities>(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err("ada-sandbox: cannot attach AppContainer security capabilities".to_owned());
    }

    let mut startup: StartupInfoExW = StartupInfoExW {
        // SAFETY: all-zero is valid for STARTUPINFOW before filling fields.
        startup_info: unsafe { core::mem::zeroed() },
        attribute_list,
    };
    startup.startup_info.cb = size_of::<StartupInfoExW>() as u32;
    startup.startup_info.flags = STARTF_USESTDHANDLES;
    startup.startup_info.std_input = std_input;
    startup.startup_info.std_output = std_output;
    startup.startup_info.std_error = std_error;

    let line_text = super::sandbox::windows_command_line(program, args);
    let mut command_line = wide_null(OsStr::new(&line_text));
    let application = wide_null(program);
    let current_dir_wide = current_dir.map(|dir| wide_null(dir.as_os_str()));
    let environment_block = build_environment_block(env);
    let mut info = ProcessInformation {
        process: ptr::null_mut(),
        thread: ptr::null_mut(),
        process_id: 0,
        thread_id: 0,
    };
    let flags = CREATE_SUSPENDED
        | CREATE_NO_WINDOW
        | CREATE_UNICODE_ENVIRONMENT
        | EXTENDED_STARTUPINFO_PRESENT;
    let cwd_ptr = current_dir_wide
        .as_ref()
        .map(|value| value.as_ptr())
        .unwrap_or(ptr::null());
    let env_ptr = environment_block.as_ptr() as *const core::ffi::c_void;

    // SAFETY: all pointers reference live buffers for the call; STARTUPINFOEX is cast as the
    // documented base STARTUPINFOW with the extended flag. The restricted token, when present,
    // is a restricted copy of this process's own primary token (CreateProcessAsUserW does not
    // require SeAssignPrimaryTokenPrivilege for it) and the AppContainer attribute still applies.
    let created = unsafe {
        match restricted_token.as_ref() {
            Some(token) => CreateProcessAsUserW(
                token.0,
                application.as_ptr(),
                command_line.as_mut_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                1,
                flags,
                env_ptr,
                cwd_ptr,
                &mut startup.startup_info,
                &mut info,
            ),
            None => CreateProcessW(
                application.as_ptr(),
                command_line.as_mut_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                1,
                flags,
                env_ptr,
                cwd_ptr,
                &mut startup.startup_info,
                &mut info,
            ),
        }
    };
    drop(restricted_token);
    drop(attribute_guard);
    if created == 0 {
        return Err(format!(
            "ada-sandbox: cannot create the confined process (error {})",
            std::io::Error::last_os_error()
        ));
    }
    guard.suspended_process = Some(OwnedHandle(info.process));
    let thread = OwnedHandle(info.thread);
    guard.state.record_spawn_suspended();
    let process_handle = guard
        .suspended_process
        .as_ref()
        .map(|process| process.0)
        .unwrap_or(ptr::null_mut());

    // Verify the real suspended process token before resuming: it must carry enabled
    // SeChangeNotifyPrivilege (so ancestor ACLs are never touched) and must read/execute without
    // writing the system locations in the plan.
    let mut raw_token: HANDLE = ptr::null_mut();
    // SAFETY: process handle is live; OpenProcessToken writes one token handle.
    let opened = unsafe { OpenProcessToken(process_handle, TOKEN_QUERY, &mut raw_token) };
    if opened == 0 || raw_token.is_null() {
        // SAFETY: terminate the suspended child when its token cannot be verified.
        unsafe {
            TerminateProcess(process_handle, 1);
        }
        guard.state.mark_suspended_terminated();
        return Err("ada-sandbox: cannot open the confined process token for verification".to_owned());
    }
    let process_token = OwnedHandle(raw_token);
    let verification = verify_confined_token(process_token.0)
        .and_then(|()| verify_bypass_traverse(process_token.0))
        .and_then(|()| verify_system_read_only(plan, process_token.0));
    if let Err(error) = verification {
        // SAFETY: terminate the suspended child on verification failure.
        unsafe {
            TerminateProcess(process_handle, 1);
        }
        guard.state.mark_suspended_terminated();
        return Err(error);
    }

    // Assign to the job before resuming; a failure terminates the suspended process.
    // SAFETY: job and suspended process handles are live.
    let assigned = unsafe { AssignProcessToJobObject(job.handle.0, process_handle) };
    if assigned == 0 {
        // SAFETY: terminate the suspended child before closing it.
        unsafe {
            TerminateProcess(process_handle, 1);
        }
        guard.state.mark_suspended_terminated();
        return Err("ada-sandbox: cannot assign the process to the job object".to_owned());
    }
    guard.state.mark_job_assigned();
    let mut in_job: BOOL = 0;
    // SAFETY: handles are live; IsProcessInJob confirms the assignment.
    let checked = unsafe { IsProcessInJob(process_handle, job.handle.0, &mut in_job) };
    if checked == 0 || in_job == 0 {
        // SAFETY: terminate the still-suspended child when verification fails.
        unsafe {
            TerminateProcess(process_handle, 1);
        }
        guard.state.mark_suspended_terminated();
        return Err("ada-sandbox: the process is not confined to the job object".to_owned());
    }
    // SAFETY: resuming the main thread is the last step; u32::MAX signals failure.
    let resumed = unsafe { ResumeThread(thread.0) };
    if resumed == u32::MAX {
        // SAFETY: terminate the suspended child on resume failure.
        unsafe {
            TerminateProcess(process_handle, 1);
        }
        guard.state.mark_suspended_terminated();
        return Err("ada-sandbox: cannot resume the confined process".to_owned());
    }
    guard.state.mark_resumed();
    let process = guard
        .suspended_process
        .take()
        .ok_or_else(|| "ada-sandbox: missing confined process handle".to_owned())?;
    drop(inherit_guard);
    drop(child_handles);
    Ok(ConfinedProcess {
        pid: info.process_id,
        stdin: parent_stdin,
        stdout: parent_stdout,
        stderr: parent_stderr,
        process,
        guard,
    })
}

struct AttributeListGuard(*mut core::ffi::c_void);

impl Drop for AttributeListGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: list was initialized by InitializeProcThreadAttributeList.
            unsafe {
                DeleteProcThreadAttributeList(self.0);
            }
        }
    }
}

/// One pair of anonymous, non-inheritable Win32 pipe handles (`CreatePipe` with null security
/// attributes).
pub(crate) struct OwnedPipe {
    pub(crate) read: OwnedHandle,
    pub(crate) write: OwnedHandle,
}

pub(crate) fn anonymous_pipe() -> io::Result<OwnedPipe> {
    let mut read: HANDLE = ptr::null_mut();
    let mut write: HANDLE = ptr::null_mut();
    // SAFETY: both out-parameters reference local variables and null attributes request the
    // documented non-inheritable handles.
    let ok = unsafe { CreatePipe(&mut read, &mut write, ptr::null_mut(), 0) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if !valid_handle(read) || !valid_handle(write) {
        if valid_handle(read) {
            // SAFETY: valid handle returned by CreatePipe and not wrapped yet; closed once.
            unsafe { CloseHandle(read) };
        }
        if valid_handle(write) {
            // SAFETY: valid handle returned by CreatePipe and not wrapped yet; closed once.
            unsafe { CloseHandle(write) };
        }
        return Err(io::Error::other("CreatePipe returned an invalid handle"));
    }
    Ok(OwnedPipe {
        read: OwnedHandle(read),
        write: OwnedHandle(write),
    })
}

type CreatePseudoConsoleFn =
    unsafe extern "system" fn(Coord, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT;
type ResizePseudoConsoleFn = unsafe extern "system" fn(HPCON, Coord) -> HRESULT;
type ClosePseudoConsoleFn = unsafe extern "system" fn(HPCON);

struct ConPtyApi {
    create: CreatePseudoConsoleFn,
    resize: ResizePseudoConsoleFn,
    close: ClosePseudoConsoleFn,
}

fn resolve_export(module: HMODULE, names: &[&str]) -> Option<*mut core::ffi::c_void> {
    for name in names {
        let mut text = name.as_bytes().to_vec();
        text.push(0);
        // SAFETY: `module` is a live kernel32 module handle and `text` is a NUL-terminated
        // exported-symbol name alive for the call.
        let address = unsafe { GetProcAddress(module, text.as_ptr()) };
        if !address.is_null() {
            return Some(address);
        }
    }
    None
}

fn resolve_conpty_api() -> Option<ConPtyApi> {
    let kernel32_name = wide_null(OsStr::new("kernel32.dll"));
    // SAFETY: `kernel32_name` is a NUL-terminated UTF-16 module name alive for the call.
    let mut module = unsafe { GetModuleHandleW(kernel32_name.as_ptr()) };
    if module.is_null() {
        // SAFETY: same NUL-terminated module name; LoadLibraryW returns a module handle or null.
        module = unsafe { LoadLibraryW(kernel32_name.as_ptr()) };
    }
    if module.is_null() {
        return None;
    }
    // Old Windows lacking one export resolves it as null here instead of failing at load time.
    // The decorated names cover stdcall exports on x86 and are harmless lookup misses elsewhere.
    let create = resolve_export(module, &["CreatePseudoConsole", "CreatePseudoConsole@20"])?;
    let resize = resolve_export(module, &["ResizePseudoConsole", "ResizePseudoConsole@8"])?;
    let close = resolve_export(module, &["ClosePseudoConsole", "ClosePseudoConsole@4"])?;
    // SAFETY: every non-null address came from GetProcAddress on kernel32 for the documented
    // ConPTY entry point; the signatures match pseudoconsole.h and the x86 decorated names carry
    // the same stdcall stack sizes that `extern "system"` uses on x86.
    let (create, resize, close) = unsafe {
        (
            core::mem::transmute::<*mut core::ffi::c_void, CreatePseudoConsoleFn>(create),
            core::mem::transmute::<*mut core::ffi::c_void, ResizePseudoConsoleFn>(resize),
            core::mem::transmute::<*mut core::ffi::c_void, ClosePseudoConsoleFn>(close),
        )
    };
    Some(ConPtyApi {
        create,
        resize,
        close,
    })
}

fn conpty_api() -> Option<&'static ConPtyApi> {
    static API: OnceLock<Option<ConPtyApi>> = OnceLock::new();
    API.get_or_init(resolve_conpty_api).as_ref()
}

/// `true` only when kernel32 resolves all three ConPTY functions (Windows 10 1809 or later).
pub(crate) fn conpty_available() -> bool {
    conpty_api().is_some()
}

/// Owns one `HPCON` returned by `CreatePseudoConsole` and closes it exactly once on drop.
pub(crate) struct OwnedPseudoConsole {
    handle: HPCON,
}

// SAFETY: HPCON is a kernel pseudoconsole handle; ownership is unique and shared access only
// passes the handle value to thread-safe Win32 APIs.
unsafe impl Send for OwnedPseudoConsole {}
// SAFETY: see above; resize and drop may run on different session threads.
unsafe impl Sync for OwnedPseudoConsole {}

impl Drop for OwnedPseudoConsole {
    fn drop(&mut self) {
        if self.handle.is_null() {
            return;
        }
        if let Some(api) = conpty_api() {
            // SAFETY: handle came from CreatePseudoConsole and this owner closes it once.
            unsafe { (api.close)(self.handle) };
        }
    }
}

pub(crate) fn create_pseudo_console(
    cols: u16,
    rows: u16,
    input: &OwnedHandle,
    output: &OwnedHandle,
) -> io::Result<OwnedPseudoConsole> {
    let api = conpty_api().ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, CONPTY_REQUIREMENT))?;
    let size = Coord {
        x: super::pty::clamp_pty_coord(cols),
        y: super::pty::clamp_pty_coord(rows),
    };
    let mut handle: HPCON = ptr::null_mut();
    // SAFETY: input and output are live pipe handles owned by the caller; size holds positive
    // coordinates; `handle` is a valid out-parameter.
    let hr = unsafe { (api.create)(size, input.raw(), output.raw(), 0, &mut handle) };
    if hr < 0 {
        return Err(io::Error::other(format!(
            "CreatePseudoConsole failed (HRESULT 0x{:08X})",
            hr as u32
        )));
    }
    if handle.is_null() {
        return Err(io::Error::other(
            "CreatePseudoConsole returned a null pseudoconsole handle",
        ));
    }
    Ok(OwnedPseudoConsole { handle })
}

pub(crate) fn resize_pseudo_console(
    pseudo: &OwnedPseudoConsole,
    cols: u16,
    rows: u16,
) -> io::Result<()> {
    let api = conpty_api().ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, CONPTY_REQUIREMENT))?;
    let size = Coord {
        x: super::pty::clamp_pty_coord(cols),
        y: super::pty::clamp_pty_coord(rows),
    };
    // SAFETY: `pseudo.handle` is a live pseudoconsole handle owned by `pseudo`; size is valid.
    let hr = unsafe { (api.resize)(pseudo.handle, size) };
    if hr < 0 {
        return Err(io::Error::other(format!(
            "ResizePseudoConsole failed (HRESULT 0x{:08X})",
            hr as u32
        )));
    }
    Ok(())
}

pub(crate) fn create_job_object() -> io::Result<OwnedHandle> {
    // SAFETY: an anonymous job object needs no security attributes or name.
    let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let job = OwnedHandle(raw);
    // SAFETY: all-zero is a valid plain JOBOBJECT_EXTENDED_LIMIT_INFORMATION value.
    let mut info: JobObjectExtendedLimitInformation = unsafe { core::mem::zeroed() };
    info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: `job` is a live job handle and `info` is a valid sized structure for class 9.
    let ok = unsafe {
        SetInformationJobObject(
            job.raw(),
            JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
            (&mut info as *mut JobObjectExtendedLimitInformation).cast(),
            size_of::<JobObjectExtendedLimitInformation>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

pub(crate) fn assign_process_to_job(job: &OwnedHandle, process: &OwnedHandle) -> io::Result<()> {
    // SAFETY: both wrappers own live handles kept alive for the call.
    if unsafe { AssignProcessToJobObject(job.raw(), process.raw()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn terminate_job(job: &OwnedHandle) -> io::Result<()> {
    // SAFETY: `job` owns a live job handle; exit code 1 marks a forced stop.
    if unsafe { TerminateJobObject(job.raw(), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn terminate_process(process: &OwnedHandle) -> io::Result<()> {
    // SAFETY: `process` owns a live process handle; exit code 1 marks startup cleanup.
    if unsafe { TerminateProcess(process.raw(), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn exit_code(process: &OwnedHandle) -> Option<i32> {
    let mut code: u32 = 0;
    // SAFETY: `process` is a live handle with query access and `code` is a valid out-parameter.
    let ok = unsafe { GetExitCodeProcess(process.raw(), &mut code) };
    if ok == 0 {
        return None;
    }
    Some(code as i32)
}

pub(crate) fn process_status(process: &OwnedHandle) -> super::process::WaitState {
    use super::process::WaitState;
    // SAFETY: `process` is a live process handle; zero timeout makes this non-blocking.
    let wait = unsafe { WaitForSingleObject(process.raw(), 0) };
    if wait == WAIT_OBJECT_0 {
        WaitState::Exited(exit_code(process))
    } else if wait == WAIT_TIMEOUT {
        WaitState::Running
    } else {
        WaitState::Exited(None)
    }
}

pub(crate) fn process_exit_code(process: &OwnedHandle) -> Option<i32> {
    exit_code(process)
}

pub(crate) struct SpawnedShell {
    pub(crate) process: OwnedHandle,
    pub(crate) job: OwnedHandle,
    pub(crate) pid: u32,
}

/// Creates the shell process attached to `pseudo_console` suspended, assigns it to a
/// kill-on-close job object and only then resumes it. Any failure terminates the new process and
/// drops every handle before returning the error.
pub(crate) fn spawn_shell_with_pseudoconsole(
    application: &OsStr,
    command_line: &mut [u16],
    current_directory: &OsStr,
    environment_block: &[u16],
    pseudo_console: &OwnedPseudoConsole,
) -> io::Result<SpawnedShell> {
    let application_wide = wide_null(application);
    let cwd_wide = wide_null(current_directory);

    let mut attribute_size: usize = 0;
    // SAFETY: a null list with the size out-parameter queries the required buffer size; the
    // call reports insufficient buffer through its return value.
    unsafe {
        InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut attribute_size);
    }
    if attribute_size == 0 {
        return Err(io::Error::other(
            "InitializeProcThreadAttributeList returned an empty size",
        ));
    }
    let words = attribute_size.div_ceil(size_of::<usize>());
    let mut storage: Vec<usize> = vec![0; words];
    let list = storage.as_mut_ptr().cast::<core::ffi::c_void>();
    // SAFETY: `storage` holds at least `attribute_size` bytes with pointer alignment and stays
    // alive until after the list is deleted; one attribute is requested.
    if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut attribute_size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    struct ConPtyAttributeListGuard(*mut core::ffi::c_void);
    impl Drop for ConPtyAttributeListGuard {
        fn drop(&mut self) {
            // SAFETY: the list was initialized above and is deleted exactly once here.
            unsafe { DeleteProcThreadAttributeList(self.0) };
        }
    }
    let attribute_list = ConPtyAttributeListGuard(list);
    // SAFETY: the initialized list has one slot, `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` is the
    // documented attribute number and `lpValue` is the HPCON handle VALUE itself (not a pointer
    // to a stack copy), with `cbSize` equal to `sizeof(HPCON)` as the API expects.
    let updated = unsafe {
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            pseudo_console.handle.cast(),
            size_of::<HPCON>(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if updated == 0 {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: zeroed STARTUPINFOEXW is a plain C struct; the required fields are filled below.
    let mut startup: StartupInfoExW = unsafe { core::mem::zeroed() };
    startup.startup_info.cb = size_of::<StartupInfoExW>() as u32;
    startup.attribute_list = list;
    // SAFETY: plain out-structure for CreateProcessW.
    let mut info: ProcessInformation = unsafe { core::mem::zeroed() };
    let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED;
    // SAFETY: application and current_directory are NUL-terminated UTF-16 buffers alive for the
    // call; `command_line` is the mutable NUL-terminated UTF-16 buffer prepared by the caller as
    // CreateProcessW requires; `environment_block` is the sorted double-NUL UTF-16 block built
    // by the caller; startup, attribute list and `info` are valid sized structures.
    let ok = unsafe {
        CreateProcessW(
            application_wide.as_ptr(),
            command_line.as_mut_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
            0,
            flags,
            environment_block.as_ptr().cast(),
            cwd_wide.as_ptr(),
            (&mut startup as *mut StartupInfoExW).cast::<StartupInfoW>(),
            &mut info,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    drop(attribute_list);

    if !valid_handle(info.process) || !valid_handle(info.thread) {
        if valid_handle(info.process) {
            // SAFETY: newly created process with a valid raw handle not yet owned; terminate it.
            unsafe { TerminateProcess(info.process, 1) };
            // SAFETY: close that raw process handle exactly once.
            unsafe { CloseHandle(info.process) };
        }
        if valid_handle(info.thread) {
            // SAFETY: close the raw thread handle exactly once.
            unsafe { CloseHandle(info.thread) };
        }
        return Err(io::Error::other(
            "CreateProcessW returned invalid process handles",
        ));
    }
    let process = OwnedHandle(info.process);
    let thread = OwnedHandle(info.thread);

    let job = create_job_object().map_err(|error| {
        let _ = terminate_process(&process);
        io::Error::other(format!(
            "Cannot create job object for the terminal session: {error}"
        ))
    })?;
    if let Err(error) = assign_process_to_job(&job, &process) {
        let _ = terminate_process(&process);
        return Err(io::Error::other(format!(
            "Cannot assign the shell process to the job object: {error}"
        )));
    }
    // SAFETY: `thread` is the live primary thread handle of the suspended process created above.
    let resumed = unsafe { ResumeThread(thread.raw()) };
    if resumed == u32::MAX {
        let error = io::Error::last_os_error();
        let _ = terminate_job(&job);
        let _ = terminate_process(&process);
        return Err(io::Error::other(format!(
            "Cannot resume the shell process: {error}"
        )));
    }
    drop(thread);
    Ok(SpawnedShell {
        process,
        job,
        pid: info.process_id,
    })
}

fn handle_invalid(handle: HANDLE) -> bool {
    handle.is_null() || handle as isize == INVALID_HANDLE_VALUE
}

/// Maps a Win32 error code to `std::io::ErrorKind` with the original code in the message.
fn win32_error(operation: &str, code: u32) -> io::Error {
    let kind = match code {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => io::ErrorKind::NotFound,
        ERROR_ACCESS_DENIED => io::ErrorKind::PermissionDenied,
        ERROR_PIPE_BUSY => io::ErrorKind::WouldBlock,
        ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA_U32 => {
            io::ErrorKind::BrokenPipe
        }
        ERROR_SEM_TIMEOUT | WAIT_TIMEOUT => io::ErrorKind::TimedOut,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, format!("{operation} failed with Win32 error {code}"))
}

fn timeout_ms(timeout: Option<Duration>) -> u32 {
    match timeout {
        None => INFINITE,
        Some(duration) => {
            let millis = duration.as_millis().min(u128::from(u32::MAX - 1));
            millis.max(1) as u32
        }
    }
}

fn update_timeout(slot: &Mutex<Option<Duration>>, timeout: Option<Duration>) -> io::Result<()> {
    if let Some(duration) = timeout
        && duration.is_zero()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "named pipe timeout must be greater than zero",
        ));
    }
    *slot.lock().unwrap_or_else(|poison| poison.into_inner()) = timeout;
    Ok(())
}

/// `true` when `pid` names an existing, still-running process (`OpenProcess` +
/// `WaitForSingleObject`/`GetExitCodeProcess`). `ERROR_ACCESS_DENIED` counts as alive because the
/// process exists but cannot be queried; `pid == 0` is never alive. No subprocess is spawned.
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: OpenProcess takes only scalar arguments and returns a handle or NULL; a null handle
    // is checked before it is owned or passed to other APIs.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) };
    if raw.is_null() {
        // SAFETY: GetLastError has no preconditions and reads the calling thread's last error.
        let code = unsafe { GetLastError() };
        return code == ERROR_ACCESS_DENIED;
    }
    let process = OwnedHandle(raw);
    // SAFETY: `process` is a live handle with SYNCHRONIZE access; the wait does not block
    // (`milliseconds == 0`).
    let wait = unsafe { WaitForSingleObject(process.0, 0) };
    if wait == WAIT_TIMEOUT {
        return true;
    }
    if wait == WAIT_OBJECT_0 {
        return false;
    }
    // WaitForSingleObject failed unexpectedly; contrast with the exit code, treating only a
    // genuine STILL_ACTIVE as alive (never the ambiguous code path alone).
    let mut exit_code = 0u32;
    // SAFETY: `process` has PROCESS_QUERY_LIMITED_INFORMATION access and `exit_code` is valid.
    let ok = unsafe { GetExitCodeProcess(process.0, &mut exit_code) };
    ok != 0 && exit_code == STILL_ACTIVE
}

/// Opaque, stable start-time token derived from the process creation FILETIME: 16 lowercase hex
/// digits of `(high << 32) | low`. `None` for `pid == 0`, a missing process or a failed query.
pub fn process_start_token(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: scalar OpenProcess arguments; null is checked before wrapping.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    let process = OwnedHandle(raw);
    let mut creation = FileTime { low: 0, high: 0 };
    let mut exit = FileTime { low: 0, high: 0 };
    let mut kernel = FileTime { low: 0, high: 0 };
    let mut user = FileTime { low: 0, high: 0 };
    // SAFETY: `process` is a live handle and all four out-pointers reference initialized FILETIME
    // values alive for the call.
    let ok = unsafe {
        GetProcessTimes(
            process.0,
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return None;
    }
    let ticks = (u64::from(creation.high) << 32) | u64::from(creation.low);
    if ticks == 0 {
        return None;
    }
    Some(format!("{ticks:016x}"))
}

/// Command line of a live process from `NtQueryInformationProcess(ProcessCommandLineInformation)`
/// with a bounded UTF-16 buffer and retry on length mismatch. No PEB offsets, no WMI, no shell.
/// `None` if the process does not exist, access is denied, the query fails or the line is empty.
pub fn process_command_line(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: scalar OpenProcess arguments; null is checked before wrapping.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    let process = OwnedHandle(raw);
    query_command_line(process.0)
}

fn validate_pipe_path(path: &Path) -> io::Result<()> {
    let Some(text) = path.to_str() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "named pipe path is not valid UTF-8",
        ));
    };
    let Some(name) = text.strip_prefix(PIPE_PREFIX) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("named pipe path must start with {PIPE_PREFIX}"),
        ));
    };
    let valid = name.len() == PIPE_NAME_HEX_LEN
        && name
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase());
    if valid {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("named pipe path must be {PIPE_PREFIX}<16 lowercase hex> without separators"),
        ))
    }
}

enum CancelOutcome {
    Completed,
    StillPending,
    Failed(u32),
}

fn cancel_overlapped(
    raw_handle: HANDLE,
    raw_event: HANDLE,
    overlapped: &mut Overlapped,
) -> CancelOutcome {
    // SAFETY: cancels only the specific overlapped request started for this stream/handle.
    let cancelled = unsafe { CancelIoEx(raw_handle, overlapped) };
    let cancel_error = if cancelled == 0 {
        // SAFETY: reads the thread's last error after the failed call.
        unsafe { GetLastError() }
    } else {
        0
    };
    if cancelled == 0 && cancel_error != ERROR_NOT_FOUND {
        return CancelOutcome::Failed(cancel_error);
    }
    if cancelled != 0 {
        // SAFETY: the event is signaled when the cancelled request completes.
        let wait = unsafe { WaitForSingleObject(raw_event, CANCEL_WAIT_MS) };
        if wait != WAIT_OBJECT_0 {
            return CancelOutcome::StillPending;
        }
    }
    let mut transferred = 0u32;
    // SAFETY: confirms completion of the cancelled/completed request; bWait = TRUE does not
    // return until the kernel has finished with `overlapped`.
    let _ = unsafe { GetOverlappedResult(raw_handle, overlapped, &mut transferred, 1) };
    CancelOutcome::Completed
}

/// Controlled leak for a request whose cancellation completion could not be confirmed: the
/// kernel may still reference the OVERLAPPED, its event, the pipe handle and the I/O buffer.
#[allow(dead_code)]
struct AbandonedOperation {
    overlapped: Box<Overlapped>,
    buffer: Vec<u8>,
    handle: Option<OwnedHandle>,
    event: Option<OwnedHandle>,
}

/// Overlapped client stream for a Windows named pipe (`\\.\pipe\...`). Implements the same
/// `Read`/`Write`/timeout contract as a Unix stream: timed-out or failed operations cancel via
/// `CancelIoEx`, confirm the kernel finished before returning, and keep or controlled-leak the
/// OVERLAPPED/event/handle/buffer when completion cannot be confirmed. Broken pipes report
/// `BrokenPipe`; handles are closed normally when owned.
pub struct PipeStream {
    handle: Option<OwnedHandle>,
    event: Option<OwnedHandle>,
    read_timeout: Mutex<Option<Duration>>,
    write_timeout: Mutex<Option<Duration>>,
}

impl PipeStream {
    /// Connects to an existing named pipe server in overlapped mode. Only the documented ADA
    /// pipe path is accepted; a missing pipe is `NotFound`, a denied one `PermissionDenied`; a
    /// busy pipe waits briefly for an instance.
    pub fn connect(path: &Path) -> io::Result<Self> {
        validate_pipe_path(path)?;
        let wide = wide_null(path.as_os_str());
        let access = GENERIC_READ | GENERIC_WRITE;
        let flags = FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OVERLAPPED;
        // SAFETY: `wide` is a NUL-terminated UTF-16 path alive for the call; null security and
        // template pointers are valid.
        let mut raw = unsafe {
            CreateFileW(
                wide.as_ptr(),
                access,
                0,
                ptr::null(),
                OPEN_EXISTING,
                flags,
                ptr::null_mut(),
            )
        };
        let mut last_error = 0u32;
        if handle_invalid(raw) {
            // SAFETY: reads the thread's last error after the failed call.
            last_error = unsafe { GetLastError() };
            if last_error == ERROR_PIPE_BUSY {
                // SAFETY: `wide` stays alive and the timeout is bounded.
                let waited =
                    unsafe { WaitNamedPipeW(wide.as_ptr(), WAIT_NAMED_PIPE_TIMEOUT_MS) };
                if waited == 0 {
                    // SAFETY: reads the thread's last error after the failed call.
                    last_error = unsafe { GetLastError() };
                    return Err(win32_error("WaitNamedPipeW", last_error));
                }
                // SAFETY: same valid NUL-terminated path and overlapped open flags.
                raw = unsafe {
                    CreateFileW(
                        wide.as_ptr(),
                        access,
                        0,
                        ptr::null(),
                        OPEN_EXISTING,
                        flags,
                        ptr::null_mut(),
                    )
                };
                if handle_invalid(raw) {
                    // SAFETY: reads the thread's last error after the failed call.
                    last_error = unsafe { GetLastError() };
                }
            }
        }
        if handle_invalid(raw) {
            return Err(win32_error("CreateFileW", last_error));
        }
        let handle = OwnedHandle(raw);
        // SAFETY: a manual-reset, initially unsignaled event with no name; the returned handle is
        // checked for NULL before use.
        let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if event.is_null() {
            // SAFETY: reads the thread's last error after the failed call.
            let code = unsafe { GetLastError() };
            return Err(win32_error("CreateEventW", code));
        }
        Ok(Self {
            handle: Some(handle),
            event: Some(OwnedHandle(event)),
            read_timeout: Mutex::new(None),
            write_timeout: Mutex::new(None),
        })
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        update_timeout(&self.read_timeout, timeout)
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        update_timeout(&self.write_timeout, timeout)
    }

    fn abandon_pending(&mut self, overlapped: Box<Overlapped>, buffer: Vec<u8>) {
        let handle = self.handle.take();
        let event = self.event.take();
        // Controlled leak: the kernel may still reference the OVERLAPPED, event, handle and
        // buffer, so they must stay alive rather than being reset/closed/reused.
        std::mem::forget(AbandonedOperation {
            overlapped,
            buffer,
            handle,
            event,
        });
    }

    fn transfer(
        &mut self,
        mut buffer: Vec<u8>,
        write: bool,
        timeout: Option<Duration>,
    ) -> io::Result<(usize, Vec<u8>)> {
        if buffer.is_empty() {
            return Ok((0, buffer));
        }
        let len = u32::try_from(buffer.len()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "named pipe transfer exceeds 32-bit length",
            )
        })?;
        let (raw_handle, raw_event) = match (&self.handle, &self.event) {
            (Some(handle), Some(event)) => (handle.0, event.0),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "named pipe stream is closed",
                ));
            }
        };
        // SAFETY: resets the manual event owned by this stream before starting a new overlapped
        // operation.
        if unsafe { ResetEvent(raw_event) } == 0 {
            // SAFETY: reads the thread's last error after the failed call.
            let code = unsafe { GetLastError() };
            return Err(win32_error("ResetEvent", code));
        }
        let mut overlapped = Box::new(Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: raw_event,
        });
        // SAFETY: `buffer` is an owned heap allocation of `len` bytes alive through this call (or
        // leaked with the request on abandonment); `overlapped` is a boxed stable OVERLAPPED with
        // its own event.
        let started = unsafe {
            if write {
                WriteFile(
                    raw_handle,
                    buffer.as_mut_ptr() as *const core::ffi::c_void,
                    len,
                    ptr::null_mut(),
                    &mut *overlapped,
                )
            } else {
                ReadFile(
                    raw_handle,
                    buffer.as_mut_ptr() as *mut core::ffi::c_void,
                    len,
                    ptr::null_mut(),
                    &mut *overlapped,
                )
            }
        };
        let operation = if write { "WriteFile" } else { "ReadFile" };
        if started == 0 {
            // SAFETY: reads the thread's last error after the failed call.
            let code = unsafe { GetLastError() };
            if code != ERROR_IO_PENDING {
                return Err(win32_error(operation, code));
            }
            // SAFETY: the event is signaled when the overlapped request completes.
            let wait = unsafe { WaitForSingleObject(raw_event, timeout_ms(timeout)) };
            if wait != WAIT_OBJECT_0 {
                let timed_out = wait == WAIT_TIMEOUT;
                let wait_error = if timed_out {
                    0
                } else {
                    // SAFETY: reads the thread's last error after the failed wait.
                    unsafe { GetLastError() }
                };
                let outcome = cancel_overlapped(raw_handle, raw_event, &mut *overlapped);
                match outcome {
                    CancelOutcome::Completed => {
                        // SAFETY: `cancel_overlapped` confirmed the kernel finished the request,
                        // so the event can be reset and the buffer/OVERLAPPED freed.
                        let _ = unsafe { ResetEvent(raw_event) };
                        return Err(if timed_out {
                            io::Error::new(
                                io::ErrorKind::TimedOut,
                                "named pipe operation timed out",
                            )
                        } else {
                            win32_error("WaitForSingleObject", wait_error)
                        });
                    }
                    CancelOutcome::StillPending => {
                        self.abandon_pending(overlapped, buffer);
                        return Err(if timed_out {
                            io::Error::new(
                                io::ErrorKind::TimedOut,
                                "named pipe operation timed out; cancellation still pending",
                            )
                        } else {
                            io::Error::new(
                                io::ErrorKind::Other,
                                format!(
                                    "WaitForSingleObject failed with Win32 error {wait_error}; cancellation still pending"
                                ),
                            )
                        });
                    }
                    CancelOutcome::Failed(cancel_error) => {
                        self.abandon_pending(overlapped, buffer);
                        return Err(if timed_out {
                            io::Error::new(
                                io::ErrorKind::TimedOut,
                                format!(
                                    "named pipe operation timed out; CancelIoEx failed with Win32 error {cancel_error}"
                                ),
                            )
                        } else {
                            io::Error::new(
                                io::ErrorKind::Other,
                                format!(
                                    "WaitForSingleObject failed with Win32 error {wait_error}; CancelIoEx failed with Win32 error {cancel_error}"
                                ),
                            )
                        });
                    }
                }
            }
        }
        let mut transferred = 0u32;
        let wait_flag = if started == 0 { 1 } else { 0 };
        // SAFETY: the request is complete (immediate success or signaled event) and `transferred`
        // is a valid out-pointer.
        let ok = unsafe {
            GetOverlappedResult(raw_handle, &mut *overlapped, &mut transferred, wait_flag)
        };
        if ok == 0 {
            // SAFETY: reads the thread's last error after the failed call.
            let code = unsafe { GetLastError() };
            return Err(win32_error("GetOverlappedResult", code));
        }
        Ok((transferred as usize, buffer))
    }
}

impl io::Read for PipeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let timeout = *self
            .read_timeout
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if buf.is_empty() {
            return Ok(0);
        }
        let (count, data) = self.transfer(vec![0u8; buf.len()], false, timeout)?;
        if count > buf.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "named pipe reported more bytes than the buffer",
            ));
        }
        buf[..count].copy_from_slice(&data[..count]);
        Ok(count)
    }
}

impl io::Write for PipeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let timeout = *self
            .write_timeout
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let (count, _data) = self.transfer(buf.to_vec(), true, timeout)?;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn fill_wide(dest: &mut [u16], text: &str, limit: usize) {
    let max_units = limit.min(dest.len().saturating_sub(1));
    let units = crate::platform::desktop::truncate_utf16(text, max_units);
    let count = units.len().min(max_units);
    dest[..count].copy_from_slice(&units[..count]);
}

/// Shows a native Windows notification as a tray balloon (`Shell_NotifyIconW` with `NIF_INFO`)
/// on a temporary message-only window. The temporary icon is removed and the window destroyed on
/// every path; `Ok(())` is returned only when the shell accepted add + modify. No registry writes,
/// no PowerShell and no shell subprocesses. A NULL `LoadIconW` is tolerated and the balloon is
/// shown without an icon.
///
/// A WinRT toast with icon/actions needs a registered AppUserModelID (`SetCurrentExplicitApplicationID`
/// or a shortcut's `LSTC` `System.AppUserModel.ID`), which belongs to install/packaging and is not
/// registered here (A3OS-26); the balloon is the guaranteed native path until packaging does so.
pub fn shell_notify_info(app_name: &str, summary: &str, body: &str) -> Result<(), String> {
    let class = wide_null(OsStr::new("STATIC"));
    let title = wide_null(OsStr::new("ADA"));
    // SAFETY: class/title are NUL-terminated UTF-16 buffers alive for the call; HWND_MESSAGE is
    // the documented message-only parent and null menu/instance/param are valid.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE_VALUE as HANDLE,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        // SAFETY: reads the thread's last error after the failed call.
        let code = unsafe { GetLastError() };
        return Err(format!("CreateWindowExW failed with Win32 error {code}"));
    }
    let window = MessageWindow(hwnd);
    // SAFETY: IDI_APPLICATION is a predefined resource and a NULL instance is valid for it.
    let icon = unsafe { LoadIconW(ptr::null_mut(), IDI_APPLICATION as *const u16) };
    // SAFETY: all-zero is valid for this plain C struct; cbSize and fields are filled below.
    let mut data: NotifyIconDataW = unsafe { core::mem::zeroed() };
    data.cb_size = size_of::<NotifyIconDataW>() as u32;
    data.window = window.0;
    data.id = 1;
    data.flags = NIF_TIP;
    if !icon.is_null() {
        data.flags |= NIF_ICON;
        data.icon = icon;
    }
    fill_wide(&mut data.tip, app_name, 127);
    // SAFETY: `data` is a live, correctly sized NOTIFYICONDATAW for the window/id pair.
    let added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
    if added == 0 {
        // SAFETY: reads the thread's last error after the failed call.
        let code = unsafe { GetLastError() };
        return Err(format!(
            "Shell_NotifyIconW(NIM_ADD) failed with Win32 error {code}"
        ));
    }
    data.flags = NIF_INFO;
    data.info_flags = NIIF_INFO;
    fill_wide(&mut data.info_title, summary, 63);
    fill_wide(&mut data.info, body, 255);
    // SAFETY: `data` still names the live icon added above and carries NIF_INFO text buffers.
    let modified = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    if modified == 0 {
        // SAFETY: reads the thread's last error after the failed call.
        let code = unsafe { GetLastError() };
        // SAFETY: removes the temporary icon added above before the window is destroyed.
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data);
        }
        return Err(format!(
            "Shell_NotifyIconW(NIM_MODIFY) failed with Win32 error {code}"
        ));
    }
    // The shell displays the balloon asynchronously after accepting it; keep the temporary icon
    // alive for a short display window on this notification thread, then remove it.
    std::thread::sleep(Duration::from_secs(6));
    // SAFETY: removes the temporary icon added on this thread; `window` then destroys the window.
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &data);
    }
    drop(window);
    Ok(())
}
