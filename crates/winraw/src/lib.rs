//! Cascade's own raw Win32 declarations, mirroring the `windows-sys` items the workspace calls: the same module
//! paths, type aliases, struct layouts and function signatures, and nothing else.
//!
//! Declarations compile on every target (as in the original); the import libraries are only named on Windows.
//! Basic Windows types.
//! The Win32 API, by namespace.
//! Handles, errors and small geometry types.
//! Drawing and the desktop window manager.
//! Desktop window manager attributes.
//! Device contexts and bitmaps.
//! Network management.
//! Connection tables.
//! Networking.
//! Socket constants.
//! Tokens, SIDs, ACLs and security descriptors.
//! Named-object security and explicit access entries.
//! AppContainer profiles.
//! Files and printing.
//! File handles and access rights.
//! Window printing.
//! Processes, jobs, pipes and power.
//! Overlapped I/O.
//! Job objects and their limits.
//! Anonymous pipes.
//! Keeping the system awake.
//! Assorted system constants.
//! Processes, threads and their start-up attributes.
//! Input and windows.
//! Input.
//! Synthesized keyboard and mouse input.
//! Top-level windows, messages and the cursor.

#![allow(non_snake_case, non_camel_case_types, non_upper_case_globals, clippy::upper_case_acronyms)]
#![no_std]

pub mod core {
    pub type BOOL = i32;
    pub type HRESULT = i32;
    pub type PCWSTR = *const u16;
    pub type PWSTR = *mut u16;
    pub type PCSTR = *const u8;
    pub type PSTR = *mut u8;
}

pub mod Win32 {
    pub mod Foundation {
        use crate::core::BOOL;
        use core::ffi::c_void;

        pub type HANDLE = *mut c_void;
        pub type HWND = *mut c_void;
        pub type HLOCAL = *mut c_void;
        pub type LPARAM = isize;
        pub type WPARAM = usize;
        pub type LRESULT = isize;
        pub type WIN32_ERROR = u32;
        pub type HANDLE_FLAGS = u32;
        pub type WAIT_EVENT = u32;

        pub const HANDLE_FLAG_INHERIT: HANDLE_FLAGS = 1;
        pub const INVALID_HANDLE_VALUE: HANDLE = -1isize as HANDLE;
        pub const WAIT_OBJECT_0: WAIT_EVENT = 0;
        pub const WAIT_TIMEOUT: WAIT_EVENT = 258;
        pub const ERROR_SUCCESS: WIN32_ERROR = 0;

        #[repr(C)]
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct POINT {
            pub x: i32,
            pub y: i32,
        }

        #[repr(C)]
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        pub struct RECT {
            pub left: i32,
            pub top: i32,
            pub right: i32,
            pub bottom: i32,
        }

        #[cfg_attr(windows, link(name = "kernel32"))]
        unsafe extern "system" {
            pub fn CloseHandle(hobject: HANDLE) -> BOOL;
            pub fn GetLastError() -> WIN32_ERROR;
            pub fn LocalFree(hmem: HLOCAL) -> HLOCAL;
            pub fn SetHandleInformation(hobject: HANDLE, dwmask: u32, dwflags: HANDLE_FLAGS) -> BOOL;
        }
    }

    pub mod Graphics {
        pub mod Dwm {
            use crate::Win32::Foundation::HWND;
            use crate::core::HRESULT;
            use core::ffi::c_void;

            pub type DWMWINDOWATTRIBUTE = i32;
            pub const DWMWA_CLOAKED: DWMWINDOWATTRIBUTE = 14;

            #[cfg_attr(windows, link(name = "dwmapi"))]
            unsafe extern "system" {
                pub fn DwmGetWindowAttribute(
                    hwnd: HWND,
                    dwattribute: u32,
                    pvattribute: *mut c_void,
                    cbattribute: u32,
                ) -> HRESULT;
            }
        }

        pub mod Gdi {
            use crate::Win32::Foundation::{HWND, POINT};
            use crate::core::BOOL;
            use core::ffi::c_void;

            pub type HDC = *mut c_void;
            pub type HBITMAP = *mut c_void;
            pub type HGDIOBJ = *mut c_void;
            pub type ROP_CODE = u32;
            pub type BI_COMPRESSION = u32;
            pub type DIB_USAGE = u32;

            pub const SRCCOPY: ROP_CODE = 0x00CC_0020;
            pub const CAPTUREBLT: ROP_CODE = 0x4000_0000;
            pub const BI_RGB: BI_COMPRESSION = 0;
            pub const DIB_RGB_COLORS: DIB_USAGE = 0;

            #[repr(C)]
            #[derive(Clone, Copy, Debug, Default)]
            pub struct BITMAPINFOHEADER {
                pub biSize: u32,
                pub biWidth: i32,
                pub biHeight: i32,
                pub biPlanes: u16,
                pub biBitCount: u16,
                pub biCompression: u32,
                pub biSizeImage: u32,
                pub biXPelsPerMeter: i32,
                pub biYPelsPerMeter: i32,
                pub biClrUsed: u32,
                pub biClrImportant: u32,
            }

            #[repr(C)]
            #[derive(Clone, Copy, Debug, Default)]
            pub struct RGBQUAD {
                pub rgbBlue: u8,
                pub rgbGreen: u8,
                pub rgbRed: u8,
                pub rgbReserved: u8,
            }

            #[repr(C)]
            #[derive(Clone, Copy, Debug, Default)]
            pub struct BITMAPINFO {
                pub bmiHeader: BITMAPINFOHEADER,
                pub bmiColors: [RGBQUAD; 1],
            }

            #[cfg_attr(windows, link(name = "gdi32"))]
            unsafe extern "system" {
                pub fn BitBlt(
                    hdc: HDC,
                    x: i32,
                    y: i32,
                    cx: i32,
                    cy: i32,
                    hdcsrc: HDC,
                    x1: i32,
                    y1: i32,
                    rop: ROP_CODE,
                ) -> BOOL;
                pub fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
                pub fn CreateCompatibleDC(hdc: HDC) -> HDC;
                pub fn DeleteDC(hdc: HDC) -> BOOL;
                pub fn DeleteObject(ho: HGDIOBJ) -> BOOL;
                pub fn GetDIBits(
                    hdc: HDC,
                    hbm: HBITMAP,
                    start: u32,
                    clines: u32,
                    lpvbits: *mut c_void,
                    lpbmi: *mut BITMAPINFO,
                    usage: DIB_USAGE,
                ) -> i32;
                pub fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
            }

            #[cfg_attr(windows, link(name = "user32"))]
            unsafe extern "system" {
                pub fn GetDC(hwnd: HWND) -> HDC;
                pub fn ReleaseDC(hwnd: HWND, hdc: HDC) -> i32;
                pub fn ClientToScreen(hwnd: HWND, lppoint: *mut POINT) -> BOOL;
                pub fn MapWindowPoints(hwndfrom: HWND, hwndto: HWND, lppoints: *mut POINT, cpoints: u32) -> i32;
            }
        }
    }

    pub mod NetworkManagement {
        pub mod IpHelper {
            use crate::core::BOOL;
            use core::ffi::c_void;

            pub type TCP_TABLE_CLASS = i32;
            pub const TCP_TABLE_OWNER_PID_CONNECTIONS: TCP_TABLE_CLASS = 4;

            #[cfg_attr(windows, link(name = "iphlpapi"))]
            unsafe extern "system" {
                pub fn GetExtendedTcpTable(
                    ptcptable: *mut c_void,
                    pdwsize: *mut u32,
                    border: BOOL,
                    ulaf: u32,
                    tableclass: TCP_TABLE_CLASS,
                    reserved: u32,
                ) -> u32;
            }
        }
    }

    pub mod Networking {
        pub mod WinSock {
            pub type ADDRESS_FAMILY = u16;
            pub const AF_INET: ADDRESS_FAMILY = 2;
            pub const AF_INET6: ADDRESS_FAMILY = 23;
        }
    }

    pub mod Security {
        use crate::Win32::Foundation::HANDLE;
        use crate::core::BOOL;
        use core::ffi::c_void;

        pub type PSID = *mut c_void;
        pub type PSECURITY_DESCRIPTOR = *mut c_void;
        pub type TOKEN_ACCESS_MASK = u32;
        pub type CREATE_RESTRICTED_TOKEN_FLAGS = u32;
        pub type OBJECT_SECURITY_INFORMATION = u32;
        pub type ACE_FLAGS = u32;
        pub type TOKEN_INFORMATION_CLASS = i32;
        pub type TOKEN_PRIVILEGES_ATTRIBUTES = u32;

        pub const TOKEN_ASSIGN_PRIMARY: TOKEN_ACCESS_MASK = 0x1;
        pub const TOKEN_DUPLICATE: TOKEN_ACCESS_MASK = 0x2;
        pub const TOKEN_QUERY: TOKEN_ACCESS_MASK = 0x8;
        pub const TOKEN_ADJUST_DEFAULT: TOKEN_ACCESS_MASK = 0x80;
        pub const DISABLE_MAX_PRIVILEGE: CREATE_RESTRICTED_TOKEN_FLAGS = 0x1;
        pub const DACL_SECURITY_INFORMATION: OBJECT_SECURITY_INFORMATION = 0x4;
        pub const LABEL_SECURITY_INFORMATION: OBJECT_SECURITY_INFORMATION = 0x10;
        pub const PROTECTED_SACL_SECURITY_INFORMATION: OBJECT_SECURITY_INFORMATION = 0x4000_0000;
        pub const SUB_CONTAINERS_AND_OBJECTS_INHERIT: ACE_FLAGS = 0x3;
        pub const TokenIntegrityLevel: TOKEN_INFORMATION_CLASS = 25;

        #[repr(C)]
        #[derive(Clone, Copy, Debug, Default)]
        pub struct ACL {
            pub AclRevision: u8,
            pub Sbz1: u8,
            pub AclSize: u16,
            pub AceCount: u16,
            pub Sbz2: u16,
        }

        #[repr(C)]
        #[derive(Clone, Copy, Debug)]
        pub struct SECURITY_ATTRIBUTES {
            pub nLength: u32,
            pub lpSecurityDescriptor: *mut c_void,
            pub bInheritHandle: BOOL,
        }

        #[repr(C)]
        #[derive(Clone, Copy, Debug)]
        pub struct SID_AND_ATTRIBUTES {
            pub Sid: PSID,
            pub Attributes: u32,
        }

        #[repr(C)]
        #[derive(Clone, Copy, Debug)]
        pub struct TOKEN_MANDATORY_LABEL {
            pub Label: SID_AND_ATTRIBUTES,
        }

        #[repr(C)]
        #[derive(Clone, Copy, Debug)]
        pub struct SECURITY_CAPABILITIES {
            pub AppContainerSid: PSID,
            pub Capabilities: *mut SID_AND_ATTRIBUTES,
            pub CapabilityCount: u32,
            pub Reserved: u32,
        }

        #[repr(C)]
        #[derive(Clone, Copy, Debug, Default)]
        pub struct LUID {
            pub LowPart: u32,
            pub HighPart: i32,
        }

        #[repr(C)]
        #[derive(Clone, Copy, Debug, Default)]
        pub struct LUID_AND_ATTRIBUTES {
            pub Luid: LUID,
            pub Attributes: TOKEN_PRIVILEGES_ATTRIBUTES,
        }

        #[cfg_attr(windows, link(name = "advapi32"))]
        unsafe extern "system" {
            pub fn CreateRestrictedToken(
                existingtokenhandle: HANDLE,
                flags: CREATE_RESTRICTED_TOKEN_FLAGS,
                disablesidcount: u32,
                sidstodisable: *const SID_AND_ATTRIBUTES,
                deleteprivilegecount: u32,
                privilegestodelete: *const LUID_AND_ATTRIBUTES,
                restrictedsidcount: u32,
                sidstorestrict: *const SID_AND_ATTRIBUTES,
                newtokenhandle: *mut HANDLE,
            ) -> BOOL;
            pub fn GetSecurityDescriptorSacl(
                psecuritydescriptor: PSECURITY_DESCRIPTOR,
                lpbsaclpresent: *mut BOOL,
                psacl: *mut *mut ACL,
                lpbsacldefaulted: *mut BOOL,
            ) -> BOOL;
            pub fn SetTokenInformation(
                tokenhandle: HANDLE,
                tokeninformationclass: TOKEN_INFORMATION_CLASS,
                tokeninformation: *const c_void,
                tokeninformationlength: u32,
            ) -> BOOL;
            pub fn FreeSid(psid: PSID) -> *mut c_void;
        }

        pub mod Authorization {
            use super::{ACE_FLAGS, ACL, OBJECT_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID};
            use crate::Win32::Foundation::WIN32_ERROR;
            use crate::core::{BOOL, PCWSTR, PWSTR};

            pub type SE_OBJECT_TYPE = i32;
            pub type ACCESS_MODE = i32;
            pub type TRUSTEE_FORM = i32;
            pub type TRUSTEE_TYPE = i32;
            pub type MULTIPLE_TRUSTEE_OPERATION = i32;

            pub const SE_FILE_OBJECT: SE_OBJECT_TYPE = 1;
            pub const GRANT_ACCESS: ACCESS_MODE = 1;
            pub const SET_ACCESS: ACCESS_MODE = 2;
            pub const TRUSTEE_IS_SID: TRUSTEE_FORM = 0;
            pub const TRUSTEE_IS_WELL_KNOWN_GROUP: TRUSTEE_TYPE = 5;

            #[repr(C)]
            #[derive(Clone, Copy, Debug)]
            pub struct TRUSTEE_W {
                pub pMultipleTrustee: *mut TRUSTEE_W,
                pub MultipleTrusteeOperation: MULTIPLE_TRUSTEE_OPERATION,
                pub TrusteeForm: TRUSTEE_FORM,
                pub TrusteeType: TRUSTEE_TYPE,
                pub ptstrName: PWSTR,
            }

            #[repr(C)]
            #[derive(Clone, Copy, Debug)]
            pub struct EXPLICIT_ACCESS_W {
                pub grfAccessPermissions: u32,
                pub grfAccessMode: ACCESS_MODE,
                pub grfInheritance: ACE_FLAGS,
                pub Trustee: TRUSTEE_W,
            }

            #[cfg_attr(windows, link(name = "advapi32"))]
            unsafe extern "system" {
                pub fn GetNamedSecurityInfoW(
                    pobjectname: PCWSTR,
                    objecttype: SE_OBJECT_TYPE,
                    securityinfo: OBJECT_SECURITY_INFORMATION,
                    ppsidowner: *mut PSID,
                    ppsidgroup: *mut PSID,
                    ppdacl: *mut *mut ACL,
                    ppsacl: *mut *mut ACL,
                    ppsecuritydescriptor: *mut PSECURITY_DESCRIPTOR,
                ) -> WIN32_ERROR;
                pub fn SetEntriesInAclW(
                    ccountofexplicitentries: u32,
                    plistofexplicitentries: *const EXPLICIT_ACCESS_W,
                    oldacl: *const ACL,
                    newacl: *mut *mut ACL,
                ) -> WIN32_ERROR;
                pub fn SetNamedSecurityInfoW(
                    pobjectname: PCWSTR,
                    objecttype: SE_OBJECT_TYPE,
                    securityinfo: OBJECT_SECURITY_INFORMATION,
                    psidowner: PSID,
                    psidgroup: PSID,
                    pdacl: *const ACL,
                    psacl: *const ACL,
                ) -> WIN32_ERROR;
                pub fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    stringsecuritydescriptor: PCWSTR,
                    stringsdrevision: u32,
                    securitydescriptor: *mut PSECURITY_DESCRIPTOR,
                    securitydescriptorsize: *mut u32,
                ) -> BOOL;
                pub fn ConvertStringSidToSidW(stringsid: PCWSTR, sid: *mut PSID) -> BOOL;
            }
        }

        pub mod Isolation {
            use super::{PSID, SID_AND_ATTRIBUTES};
            use crate::core::{HRESULT, PCWSTR};

            #[cfg_attr(windows, link(name = "userenv"))]
            unsafe extern "system" {
                pub fn CreateAppContainerProfile(
                    pszappcontainername: PCWSTR,
                    pszdisplayname: PCWSTR,
                    pszdescription: PCWSTR,
                    pcapabilities: *const SID_AND_ATTRIBUTES,
                    dwcapabilitycount: u32,
                    ppsidappcontainersid: *mut PSID,
                ) -> HRESULT;
                pub fn DeriveAppContainerSidFromAppContainerName(
                    pszappcontainername: PCWSTR,
                    ppsidappcontainersid: *mut PSID,
                ) -> HRESULT;
            }
        }
    }

    pub mod Storage {
        pub mod FileSystem {
            use crate::Win32::Foundation::HANDLE;
            use crate::Win32::Security::SECURITY_ATTRIBUTES;
            use crate::Win32::System::IO::OVERLAPPED;
            use crate::core::{BOOL, PCWSTR};

            pub type FILE_ACCESS_RIGHTS = u32;
            pub type FILE_SHARE_MODE = u32;
            pub type FILE_CREATION_DISPOSITION = u32;
            pub type FILE_FLAGS_AND_ATTRIBUTES = u32;

            pub const FILE_ALL_ACCESS: FILE_ACCESS_RIGHTS = 0x001F_01FF;
            pub const FILE_GENERIC_READ: FILE_ACCESS_RIGHTS = 0x0012_0089;
            pub const FILE_GENERIC_WRITE: FILE_ACCESS_RIGHTS = 0x0012_0116;
            pub const FILE_GENERIC_EXECUTE: FILE_ACCESS_RIGHTS = 0x0012_00A0;
            pub const FILE_SHARE_READ: FILE_SHARE_MODE = 0x1;
            pub const FILE_SHARE_WRITE: FILE_SHARE_MODE = 0x2;
            pub const OPEN_EXISTING: FILE_CREATION_DISPOSITION = 3;

            #[cfg_attr(windows, link(name = "kernel32"))]
            unsafe extern "system" {
                pub fn CreateFileW(
                    lpfilename: PCWSTR,
                    dwdesiredaccess: u32,
                    dwsharemode: FILE_SHARE_MODE,
                    lpsecurityattributes: *const SECURITY_ATTRIBUTES,
                    dwcreationdisposition: FILE_CREATION_DISPOSITION,
                    dwflagsandattributes: FILE_FLAGS_AND_ATTRIBUTES,
                    htemplatefile: HANDLE,
                ) -> HANDLE;
                pub fn ReadFile(
                    hfile: HANDLE,
                    lpbuffer: *mut u8,
                    nnumberofbytestoread: u32,
                    lpnumberofbytesread: *mut u32,
                    lpoverlapped: *mut OVERLAPPED,
                ) -> BOOL;
            }
        }

        pub mod Xps {
            use crate::Win32::Foundation::HWND;
            use crate::Win32::Graphics::Gdi::HDC;
            use crate::core::BOOL;

            pub type PRINT_WINDOW_FLAGS = u32;
            pub const PW_CLIENTONLY: PRINT_WINDOW_FLAGS = 1;

            #[cfg_attr(windows, link(name = "user32"))]
            unsafe extern "system" {
                pub fn PrintWindow(hwnd: HWND, hdcblt: HDC, nflags: PRINT_WINDOW_FLAGS) -> BOOL;
            }
        }
    }

    pub mod System {
        pub mod IO {
            use crate::Win32::Foundation::HANDLE;
            use core::ffi::c_void;

            #[repr(C)]
            #[derive(Clone, Copy)]
            pub struct OVERLAPPED {
                pub Internal: usize,
                pub InternalHigh: usize,
                pub Anonymous: OVERLAPPED_0,
                pub hEvent: HANDLE,
            }

            #[repr(C)]
            #[derive(Clone, Copy)]
            pub union OVERLAPPED_0 {
                pub Anonymous: OVERLAPPED_0_0,
                pub Pointer: *mut c_void,
            }

            #[repr(C)]
            #[derive(Clone, Copy, Debug, Default)]
            pub struct OVERLAPPED_0_0 {
                pub Offset: u32,
                pub OffsetHigh: u32,
            }
        }

        pub mod JobObjects {
            use crate::Win32::Foundation::HANDLE;
            use crate::Win32::Security::SECURITY_ATTRIBUTES;
            use crate::Win32::System::Threading::IO_COUNTERS;
            use crate::core::{BOOL, PCWSTR};
            use core::ffi::c_void;

            pub type JOBOBJECTINFOCLASS = i32;
            pub type JOB_OBJECT_LIMIT = u32;
            pub type JOB_OBJECT_UILIMIT = u32;

            pub const JobObjectBasicUIRestrictions: JOBOBJECTINFOCLASS = 4;
            pub const JobObjectExtendedLimitInformation: JOBOBJECTINFOCLASS = 9;

            pub const JOB_OBJECT_LIMIT_ACTIVE_PROCESS: JOB_OBJECT_LIMIT = 0x8;
            pub const JOB_OBJECT_LIMIT_JOB_MEMORY: JOB_OBJECT_LIMIT = 0x200;
            pub const JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION: JOB_OBJECT_LIMIT = 0x400;
            pub const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: JOB_OBJECT_LIMIT = 0x2000;

            pub const JOB_OBJECT_UILIMIT_HANDLES: JOB_OBJECT_UILIMIT = 0x1;
            pub const JOB_OBJECT_UILIMIT_READCLIPBOARD: JOB_OBJECT_UILIMIT = 0x2;
            pub const JOB_OBJECT_UILIMIT_WRITECLIPBOARD: JOB_OBJECT_UILIMIT = 0x4;
            pub const JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS: JOB_OBJECT_UILIMIT = 0x8;
            pub const JOB_OBJECT_UILIMIT_DISPLAYSETTINGS: JOB_OBJECT_UILIMIT = 0x10;
            pub const JOB_OBJECT_UILIMIT_GLOBALATOMS: JOB_OBJECT_UILIMIT = 0x20;
            pub const JOB_OBJECT_UILIMIT_DESKTOP: JOB_OBJECT_UILIMIT = 0x40;
            pub const JOB_OBJECT_UILIMIT_EXITWINDOWS: JOB_OBJECT_UILIMIT = 0x80;

            #[repr(C)]
            #[derive(Clone, Copy, Debug, Default)]
            pub struct JOBOBJECT_BASIC_LIMIT_INFORMATION {
                pub PerProcessUserTimeLimit: i64,
                pub PerJobUserTimeLimit: i64,
                pub LimitFlags: JOB_OBJECT_LIMIT,
                pub MinimumWorkingSetSize: usize,
                pub MaximumWorkingSetSize: usize,
                pub ActiveProcessLimit: u32,
                pub Affinity: usize,
                pub PriorityClass: u32,
                pub SchedulingClass: u32,
            }

            #[repr(C)]
            #[derive(Clone, Copy, Debug, Default)]
            pub struct JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
                pub BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION,
                pub IoInfo: IO_COUNTERS,
                pub ProcessMemoryLimit: usize,
                pub JobMemoryLimit: usize,
                pub PeakProcessMemoryUsed: usize,
                pub PeakJobMemoryUsed: usize,
            }

            #[repr(C)]
            #[derive(Clone, Copy, Debug, Default)]
            pub struct JOBOBJECT_BASIC_UI_RESTRICTIONS {
                pub UIRestrictionsClass: JOB_OBJECT_UILIMIT,
            }

            #[cfg_attr(windows, link(name = "kernel32"))]
            unsafe extern "system" {
                pub fn AssignProcessToJobObject(hjob: HANDLE, hprocess: HANDLE) -> BOOL;
                pub fn CreateJobObjectW(lpjobattributes: *const SECURITY_ATTRIBUTES, lpname: PCWSTR) -> HANDLE;
                pub fn SetInformationJobObject(
                    hjob: HANDLE,
                    jobobjectinformationclass: JOBOBJECTINFOCLASS,
                    lpjobobjectinformation: *const c_void,
                    cbjobobjectinformationlength: u32,
                ) -> BOOL;
                pub fn TerminateJobObject(hjob: HANDLE, uexitcode: u32) -> BOOL;
            }
        }

        pub mod Pipes {
            use crate::Win32::Foundation::HANDLE;
            use crate::Win32::Security::SECURITY_ATTRIBUTES;
            use crate::core::BOOL;

            #[cfg_attr(windows, link(name = "kernel32"))]
            unsafe extern "system" {
                pub fn CreatePipe(
                    hreadpipe: *mut HANDLE,
                    hwritepipe: *mut HANDLE,
                    lppipeattributes: *const SECURITY_ATTRIBUTES,
                    nsize: u32,
                ) -> BOOL;
            }
        }

        pub mod Power {
            pub type EXECUTION_STATE = u32;
            pub const ES_SYSTEM_REQUIRED: EXECUTION_STATE = 0x1;
            pub const ES_DISPLAY_REQUIRED: EXECUTION_STATE = 0x2;
            pub const ES_CONTINUOUS: EXECUTION_STATE = 0x8000_0000;

            #[cfg_attr(windows, link(name = "kernel32"))]
            unsafe extern "system" {
                pub fn SetThreadExecutionState(esflags: EXECUTION_STATE) -> EXECUTION_STATE;
            }
        }

        pub mod SystemServices {
            pub const SE_GROUP_INTEGRITY: i32 = 0x20;
        }

        pub mod Threading {
            use crate::Win32::Foundation::{HANDLE, WAIT_EVENT};
            use crate::Win32::Security::{SECURITY_ATTRIBUTES, TOKEN_ACCESS_MASK};
            use crate::core::{BOOL, PCWSTR, PWSTR};
            use core::ffi::c_void;

            pub type PROCESS_CREATION_FLAGS = u32;
            pub type STARTUPINFOW_FLAGS = u32;
            pub type PROCESS_ACCESS_RIGHTS = u32;
            pub type PROCESS_NAME_FORMAT = u32;
            pub type PROC_THREAD_ATTRIBUTE_NUM = u32;
            pub type LPPROC_THREAD_ATTRIBUTE_LIST = *mut c_void;

            pub const CREATE_SUSPENDED: PROCESS_CREATION_FLAGS = 0x4;
            pub const CREATE_UNICODE_ENVIRONMENT: PROCESS_CREATION_FLAGS = 0x400;
            pub const EXTENDED_STARTUPINFO_PRESENT: PROCESS_CREATION_FLAGS = 0x8_0000;
            pub const CREATE_NO_WINDOW: PROCESS_CREATION_FLAGS = 0x0800_0000;
            pub const STARTF_USESTDHANDLES: STARTUPINFOW_FLAGS = 0x100;
            pub const PROCESS_QUERY_LIMITED_INFORMATION: PROCESS_ACCESS_RIGHTS = 0x1000;
            pub const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: PROC_THREAD_ATTRIBUTE_NUM = 0x2_0002;
            pub const PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES: PROC_THREAD_ATTRIBUTE_NUM = 0x2_0009;
            pub const INFINITE: u32 = u32::MAX;

            #[repr(C)]
            #[derive(Clone, Copy, Debug, Default)]
            pub struct IO_COUNTERS {
                pub ReadOperationCount: u64,
                pub WriteOperationCount: u64,
                pub OtherOperationCount: u64,
                pub ReadTransferCount: u64,
                pub WriteTransferCount: u64,
                pub OtherTransferCount: u64,
            }

            #[repr(C)]
            #[derive(Clone, Copy, Debug)]
            pub struct PROCESS_INFORMATION {
                pub hProcess: HANDLE,
                pub hThread: HANDLE,
                pub dwProcessId: u32,
                pub dwThreadId: u32,
            }

            #[repr(C)]
            #[derive(Clone, Copy, Debug)]
            pub struct STARTUPINFOW {
                pub cb: u32,
                pub lpReserved: PWSTR,
                pub lpDesktop: PWSTR,
                pub lpTitle: PWSTR,
                pub dwX: u32,
                pub dwY: u32,
                pub dwXSize: u32,
                pub dwYSize: u32,
                pub dwXCountChars: u32,
                pub dwYCountChars: u32,
                pub dwFillAttribute: u32,
                pub dwFlags: STARTUPINFOW_FLAGS,
                pub wShowWindow: u16,
                pub cbReserved2: u16,
                pub lpReserved2: *mut u8,
                pub hStdInput: HANDLE,
                pub hStdOutput: HANDLE,
                pub hStdError: HANDLE,
            }

            #[repr(C)]
            #[derive(Clone, Copy, Debug)]
            pub struct STARTUPINFOEXW {
                pub StartupInfo: STARTUPINFOW,
                pub lpAttributeList: LPPROC_THREAD_ATTRIBUTE_LIST,
            }

            #[cfg_attr(windows, link(name = "advapi32"))]
            unsafe extern "system" {
                pub fn CreateProcessAsUserW(
                    htoken: HANDLE,
                    lpapplicationname: PCWSTR,
                    lpcommandline: PWSTR,
                    lpprocessattributes: *const SECURITY_ATTRIBUTES,
                    lpthreadattributes: *const SECURITY_ATTRIBUTES,
                    binherithandles: BOOL,
                    dwcreationflags: PROCESS_CREATION_FLAGS,
                    lpenvironment: *const c_void,
                    lpcurrentdirectory: PCWSTR,
                    lpstartupinfo: *const STARTUPINFOW,
                    lpprocessinformation: *mut PROCESS_INFORMATION,
                ) -> BOOL;
                pub fn OpenProcessToken(
                    processhandle: HANDLE,
                    desiredaccess: TOKEN_ACCESS_MASK,
                    tokenhandle: *mut HANDLE,
                ) -> BOOL;
            }

            #[cfg_attr(windows, link(name = "kernel32"))]
            unsafe extern "system" {
                pub fn CreateProcessW(
                    lpapplicationname: PCWSTR,
                    lpcommandline: PWSTR,
                    lpprocessattributes: *const SECURITY_ATTRIBUTES,
                    lpthreadattributes: *const SECURITY_ATTRIBUTES,
                    binherithandles: BOOL,
                    dwcreationflags: PROCESS_CREATION_FLAGS,
                    lpenvironment: *const c_void,
                    lpcurrentdirectory: PCWSTR,
                    lpstartupinfo: *const STARTUPINFOW,
                    lpprocessinformation: *mut PROCESS_INFORMATION,
                ) -> BOOL;
                pub fn DeleteProcThreadAttributeList(lpattributelist: LPPROC_THREAD_ATTRIBUTE_LIST);
                pub fn GetCurrentProcess() -> HANDLE;
                pub fn GetExitCodeProcess(hprocess: HANDLE, lpexitcode: *mut u32) -> BOOL;
                pub fn InitializeProcThreadAttributeList(
                    lpattributelist: LPPROC_THREAD_ATTRIBUTE_LIST,
                    dwattributecount: u32,
                    dwflags: u32,
                    lpsize: *mut usize,
                ) -> BOOL;
                pub fn OpenProcess(
                    dwdesiredaccess: PROCESS_ACCESS_RIGHTS,
                    binherithandle: BOOL,
                    dwprocessid: u32,
                ) -> HANDLE;
                pub fn QueryFullProcessImageNameW(
                    hprocess: HANDLE,
                    dwflags: PROCESS_NAME_FORMAT,
                    lpexename: PWSTR,
                    lpdwsize: *mut u32,
                ) -> BOOL;
                pub fn ResumeThread(hthread: HANDLE) -> u32;
                pub fn TerminateProcess(hprocess: HANDLE, uexitcode: u32) -> BOOL;
                pub fn UpdateProcThreadAttribute(
                    lpattributelist: LPPROC_THREAD_ATTRIBUTE_LIST,
                    dwflags: u32,
                    attribute: usize,
                    lpvalue: *const c_void,
                    cbsize: usize,
                    lppreviousvalue: *mut c_void,
                    lpreturnsize: *const usize,
                ) -> BOOL;
                pub fn WaitForSingleObject(hhandle: HANDLE, dwmilliseconds: u32) -> WAIT_EVENT;
            }
        }
    }

    pub mod UI {
        pub mod Input {
            pub mod KeyboardAndMouse {
                pub type INPUT_TYPE = u32;
                pub type MOUSE_EVENT_FLAGS = u32;
                pub type KEYBD_EVENT_FLAGS = u32;
                pub type VIRTUAL_KEY = u16;
                pub type MAP_VIRTUAL_KEY_TYPE = u32;

                pub const INPUT_MOUSE: INPUT_TYPE = 0;
                pub const INPUT_KEYBOARD: INPUT_TYPE = 1;
                pub const KEYEVENTF_KEYUP: KEYBD_EVENT_FLAGS = 0x2;
                pub const KEYEVENTF_UNICODE: KEYBD_EVENT_FLAGS = 0x4;
                pub const MOUSEEVENTF_LEFTDOWN: MOUSE_EVENT_FLAGS = 0x2;
                pub const MOUSEEVENTF_LEFTUP: MOUSE_EVENT_FLAGS = 0x4;
                pub const MOUSEEVENTF_RIGHTDOWN: MOUSE_EVENT_FLAGS = 0x8;
                pub const MOUSEEVENTF_RIGHTUP: MOUSE_EVENT_FLAGS = 0x10;
                pub const MOUSEEVENTF_WHEEL: MOUSE_EVENT_FLAGS = 0x800;

                #[repr(C)]
                #[derive(Clone, Copy, Debug, Default)]
                pub struct MOUSEINPUT {
                    pub dx: i32,
                    pub dy: i32,
                    pub mouseData: u32,
                    pub dwFlags: MOUSE_EVENT_FLAGS,
                    pub time: u32,
                    pub dwExtraInfo: usize,
                }

                #[repr(C)]
                #[derive(Clone, Copy, Debug, Default)]
                pub struct KEYBDINPUT {
                    pub wVk: VIRTUAL_KEY,
                    pub wScan: u16,
                    pub dwFlags: KEYBD_EVENT_FLAGS,
                    pub time: u32,
                    pub dwExtraInfo: usize,
                }

                #[repr(C)]
                #[derive(Clone, Copy, Debug, Default)]
                pub struct HARDWAREINPUT {
                    pub uMsg: u32,
                    pub wParamL: u16,
                    pub wParamH: u16,
                }

                #[repr(C)]
                #[derive(Clone, Copy)]
                pub union INPUT_0 {
                    pub mi: MOUSEINPUT,
                    pub ki: KEYBDINPUT,
                    pub hi: HARDWAREINPUT,
                }

                #[repr(C)]
                #[derive(Clone, Copy)]
                pub struct INPUT {
                    pub r#type: INPUT_TYPE,
                    pub Anonymous: INPUT_0,
                }

                #[cfg_attr(windows, link(name = "user32"))]
                unsafe extern "system" {
                    pub fn SendInput(cinputs: u32, pinputs: *const INPUT, cbsize: i32) -> u32;
                    pub fn MapVirtualKeyW(ucode: u32, umaptype: MAP_VIRTUAL_KEY_TYPE) -> u32;
                }
            }
        }

        pub mod WindowsAndMessaging {
            use crate::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
            use crate::core::{BOOL, PWSTR};

            pub type GET_ANCESTOR_FLAGS = u32;
            pub type SYSTEM_METRICS_INDEX = i32;
            pub type CWP_FLAGS = u32;
            pub type GET_WINDOW_CMD = u32;
            pub type SET_WINDOW_POS_FLAGS = u32;
            pub type SHOW_WINDOW_CMD = i32;
            pub type GUITHREADINFO_FLAGS = u32;
            pub type WNDENUMPROC = Option<unsafe extern "system" fn(hwnd: HWND, lparam: LPARAM) -> BOOL>;

            pub const GA_ROOT: GET_ANCESTOR_FLAGS = 2;
            pub const SM_CXSCREEN: SYSTEM_METRICS_INDEX = 0;
            pub const SM_CYSCREEN: SYSTEM_METRICS_INDEX = 1;
            pub const CWP_SKIPINVISIBLE: CWP_FLAGS = 0x1;
            pub const CWP_SKIPDISABLED: CWP_FLAGS = 0x2;
            pub const CWP_SKIPTRANSPARENT: CWP_FLAGS = 0x4;
            pub const GW_OWNER: GET_WINDOW_CMD = 4;
            pub const SWP_NOSIZE: SET_WINDOW_POS_FLAGS = 0x1;
            pub const SWP_NOMOVE: SET_WINDOW_POS_FLAGS = 0x2;
            pub const SWP_NOACTIVATE: SET_WINDOW_POS_FLAGS = 0x10;
            pub const SW_SHOWNOACTIVATE: SHOW_WINDOW_CMD = 4;

            #[repr(C)]
            #[derive(Clone, Copy, Debug)]
            pub struct GUITHREADINFO {
                pub cbSize: u32,
                pub flags: GUITHREADINFO_FLAGS,
                pub hwndActive: HWND,
                pub hwndFocus: HWND,
                pub hwndCapture: HWND,
                pub hwndMenuOwner: HWND,
                pub hwndMoveSize: HWND,
                pub hwndCaret: HWND,
                pub rcCaret: RECT,
            }

            #[cfg_attr(windows, link(name = "user32"))]
            unsafe extern "system" {
                pub fn ChildWindowFromPointEx(hwnd: HWND, pt: POINT, flags: CWP_FLAGS) -> HWND;
                pub fn EnumWindows(lpenumfunc: WNDENUMPROC, lparam: LPARAM) -> BOOL;
                pub fn GetAncestor(hwnd: HWND, gaflags: GET_ANCESTOR_FLAGS) -> HWND;
                pub fn GetClassNameW(hwnd: HWND, lpclassname: PWSTR, nmaxcount: i32) -> i32;
                pub fn GetClientRect(hwnd: HWND, lprect: *mut RECT) -> BOOL;
                pub fn GetCursorPos(lppoint: *mut POINT) -> BOOL;
                pub fn GetForegroundWindow() -> HWND;
                pub fn GetGUIThreadInfo(idthread: u32, pgui: *mut GUITHREADINFO) -> BOOL;
                pub fn GetSystemMetrics(nindex: SYSTEM_METRICS_INDEX) -> i32;
                pub fn GetWindow(hwnd: HWND, ucmd: GET_WINDOW_CMD) -> HWND;
                pub fn GetWindowTextW(hwnd: HWND, lpstring: PWSTR, nmaxcount: i32) -> i32;
                pub fn GetWindowThreadProcessId(hwnd: HWND, lpdwprocessid: *mut u32) -> u32;
                pub fn IsIconic(hwnd: HWND) -> BOOL;
                pub fn IsWindow(hwnd: HWND) -> BOOL;
                pub fn IsWindowVisible(hwnd: HWND) -> BOOL;
                pub fn PostMessageW(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> BOOL;
                pub fn SetCursorPos(x: i32, y: i32) -> BOOL;
                pub fn SetWindowPos(
                    hwnd: HWND,
                    hwndinsertafter: HWND,
                    x: i32,
                    y: i32,
                    cx: i32,
                    cy: i32,
                    uflags: SET_WINDOW_POS_FLAGS,
                ) -> BOOL;
                pub fn ShowWindow(hwnd: HWND, ncmdshow: SHOW_WINDOW_CMD) -> BOOL;
                pub fn WindowFromPoint(point: POINT) -> HWND;
            }
        }
    }
}
