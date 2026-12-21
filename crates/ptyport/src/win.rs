//! Windows: a pseudo console (ConPTY) over two anonymous pipes; children start with it through the process thread
//! attribute list.

use crate::{Child, ChildKiller, CommandBuilder, ExitStatus, MasterPty, PtyPair, PtySize, PtySystem, Result, SlavePty};
use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::sync::{Arc, Mutex};

type Handle = *mut c_void;

#[repr(C)]
struct StartupInfoEx {
    cb: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    x: u32,
    y: u32,
    x_size: u32,
    y_size: u32,
    x_chars: u32,
    y_chars: u32,
    fill: u32,
    flags: u32,
    show_window: u16,
    reserved2_len: u16,
    reserved2: *mut u8,
    std_input: Handle,
    std_output: Handle,
    std_error: Handle,
    attributes: *mut c_void,
}

#[repr(C)]
struct ProcessInformation {
    process: Handle,
    thread: Handle,
    pid: u32,
    tid: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreatePipe(read: *mut Handle, write: *mut Handle, attrs: *mut c_void, size: u32) -> i32;
    fn CreatePseudoConsole(size: u32, input: Handle, output: Handle, flags: u32, pc: *mut isize) -> i32;
    fn ResizePseudoConsole(pc: isize, size: u32) -> i32;
    fn ClosePseudoConsole(pc: isize);
    fn InitializeProcThreadAttributeList(list: *mut c_void, count: u32, flags: u32, size: *mut usize) -> i32;
    fn UpdateProcThreadAttribute(
        list: *mut c_void,
        flags: u32,
        attribute: usize,
        value: *const c_void,
        size: usize,
        previous: *mut c_void,
        ret: *mut usize,
    ) -> i32;
    fn DeleteProcThreadAttributeList(list: *mut c_void);
    fn CreateProcessW(
        app: *const u16,
        cmdline: *mut u16,
        pattrs: *mut c_void,
        tattrs: *mut c_void,
        inherit: i32,
        flags: u32,
        env: *mut c_void,
        cwd: *const u16,
        si: *mut StartupInfoEx,
        pi: *mut ProcessInformation,
    ) -> i32;
    fn CloseHandle(h: Handle) -> i32;
    fn WaitForSingleObject(h: Handle, ms: u32) -> u32;
    fn GetExitCodeProcess(h: Handle, code: *mut u32) -> i32;
    fn TerminateProcess(h: Handle, code: u32) -> i32;
    fn DuplicateHandle(
        sp: Handle,
        s: Handle,
        tp: Handle,
        t: *mut Handle,
        access: u32,
        inherit: i32,
        options: u32,
    ) -> i32;
    fn GetCurrentProcess() -> Handle;
}

const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;
const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
const CREATE_UNICODE_ENVIRONMENT: u32 = 0x0000_0400;
const STARTF_USESTDHANDLES: u32 = 0x100;
const STILL_ACTIVE: u32 = 259;
const DUPLICATE_SAME_ACCESS: u32 = 2;

fn coord(size: PtySize) -> u32 {
    (size.cols as u32 & 0xffff) | ((size.rows as u32 & 0xffff) << 16)
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn hresult(hr: i32) -> io::Result<()> {
    if hr < 0 { Err(io::Error::other(format!("ConPTY failed with HRESULT {hr:#x}"))) } else { Ok(()) }
}

/// The pseudo console; closed when the last half lets go.
struct PseudoConsole {
    handle: isize,
    size: Mutex<PtySize>,
}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        unsafe { ClosePseudoConsole(self.handle) };
    }
}

/// The console handle is an opaque number the API serialises itself.
unsafe impl Send for PseudoConsole {}
/// The console keeps its own copies of its ends.
unsafe impl Sync for PseudoConsole {}

#[derive(Default)]
pub struct ConPtySystem;

impl PtySystem for ConPtySystem {
    fn openpty(&self, size: PtySize) -> Result<PtyPair> {
        let (mut in_read, mut in_write, mut out_read, mut out_write): (Handle, Handle, Handle, Handle) =
            (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        unsafe {
            check(CreatePipe(&mut in_read, &mut in_write, std::ptr::null_mut(), 0))?;
            check(CreatePipe(&mut out_read, &mut out_write, std::ptr::null_mut(), 0))?;
        }
        let mut pc = 0isize;
        let made = hresult(unsafe { CreatePseudoConsole(coord(size), in_read, out_write, 0, &mut pc) });
        unsafe {
            CloseHandle(in_read);
            CloseHandle(out_write);
        }
        made?;
        let console = Arc::new(PseudoConsole { handle: pc, size: Mutex::new(size) });
        let reader = unsafe { File::from_raw_handle(out_read as RawHandle) };
        let writer = unsafe { File::from_raw_handle(in_write as RawHandle) };
        Ok(PtyPair {
            slave: Box::new(ConSlave { console: console.clone() }),
            master: Box::new(ConMaster { console, reader, writer: Mutex::new(Some(writer)) }),
        })
    }
}

struct ConMaster {
    console: Arc<PseudoConsole>,
    reader: File,
    writer: Mutex<Option<File>>,
}

impl MasterPty for ConMaster {
    fn resize(&self, size: PtySize) -> Result<()> {
        hresult(unsafe { ResizePseudoConsole(self.console.handle, coord(size)) })?;
        *self.console.size.lock().unwrap_or_else(|e| e.into_inner()) = size;
        Ok(())
    }

    fn get_size(&self) -> Result<PtySize> {
        Ok(*self.console.size.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>> {
        Ok(Box::new(self.reader.try_clone()?))
    }

    fn take_writer(&self) -> Result<Box<dyn Write + Send>> {
        self.writer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .map(|w| Box::new(w) as Box<dyn Write + Send>)
            .ok_or_else(|| io::Error::other("cannot take writer more than once"))
    }
}

struct ConSlave {
    console: Arc<PseudoConsole>,
}

/// Quotes one argument the way CommandLineToArgvW reads it back.
fn quote(arg: &OsStr, out: &mut Vec<u16>) {
    let wide: Vec<u16> = arg.encode_wide().collect();
    let needs = wide.is_empty() || wide.iter().any(|&c| c == b' ' as u16 || c == b'\t' as u16 || c == b'"' as u16);
    if !needs {
        out.extend(wide);
        return;
    }
    out.push(b'"' as u16);
    let mut backslashes = 0;
    for c in wide {
        if c == b'\\' as u16 {
            backslashes += 1;
            continue;
        }
        if c == b'"' as u16 {
            out.extend(std::iter::repeat_n(b'\\' as u16, backslashes * 2 + 1));
        } else {
            out.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
        }
        backslashes = 0;
        out.push(c);
    }
    out.extend(std::iter::repeat_n(b'\\' as u16, backslashes * 2));
    out.push(b'"' as u16);
}

impl SlavePty for ConSlave {
    fn spawn_command(&self, cmd: CommandBuilder) -> Result<Box<dyn Child + Send + Sync>> {
        let argv = cmd.argv();
        if argv.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no program to run"));
        }
        let mut line = Vec::new();
        for (i, a) in argv.iter().enumerate() {
            if i > 0 {
                line.push(b' ' as u16);
            }
            quote(a, &mut line);
        }
        line.push(0);
        let mut env: Vec<u16> = Vec::new();
        for (k, v) in &cmd.envs {
            env.extend(k.encode_wide());
            env.push(b'=' as u16);
            env.extend(v.encode_wide());
            env.push(0);
        }
        env.push(0);
        if cmd.envs.is_empty() {
            env.push(0);
        }
        let cwd: Option<Vec<u16>> = cmd.working_dir().map(|d| d.as_os_str().encode_wide().chain(Some(0)).collect());

        let mut size = 0usize;
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
        let mut list = vec![0u64; size / 8 + 1];
        unsafe {
            check(InitializeProcThreadAttributeList(list.as_mut_ptr().cast(), 1, 0, &mut size))?;
        }
        let set = unsafe {
            UpdateProcThreadAttribute(
                list.as_mut_ptr().cast(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                self.console.handle as *const c_void,
                std::mem::size_of::<isize>(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if set == 0 {
            let e = io::Error::last_os_error();
            unsafe { DeleteProcThreadAttributeList(list.as_mut_ptr().cast()) };
            return Err(e);
        }
        let mut si: StartupInfoEx = unsafe { std::mem::zeroed() };
        si.cb = std::mem::size_of::<StartupInfoEx>() as u32;
        // Without this the child inherits our own console handles and its output bypasses the pseudo console.
        si.flags = STARTF_USESTDHANDLES;
        si.attributes = list.as_mut_ptr().cast();
        let mut pi: ProcessInformation = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            CreateProcessW(
                std::ptr::null(),
                line.as_mut_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                env.as_mut_ptr().cast(),
                cwd.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
                &mut si,
                &mut pi,
            )
        };
        let e = io::Error::last_os_error();
        unsafe { DeleteProcThreadAttributeList(list.as_mut_ptr().cast()) };
        if ok == 0 {
            return Err(e);
        }
        unsafe { CloseHandle(pi.thread) };
        Ok(Box::new(ConChild {
            process: Arc::new(OwnedProcess(pi.process as usize)),
            pid: pi.pid,
            _console: self.console.clone(),
        }))
    }
}

#[derive(Debug)]
struct OwnedProcess(usize);

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0 as Handle) };
    }
}

#[derive(Clone)]
struct ConChild {
    process: Arc<OwnedProcess>,
    pid: u32,
    _console: Arc<PseudoConsole>,
}

impl std::fmt::Debug for ConChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConChild").field("pid", &self.pid).finish()
    }
}

impl ChildKiller for ConChild {
    fn kill(&mut self) -> io::Result<()> {
        check(unsafe { TerminateProcess(self.process.0 as Handle, 1) })
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        // A duplicated handle keeps working after the original child is dropped.
        let mut dup: Handle = std::ptr::null_mut();
        let me = unsafe { GetCurrentProcess() };
        let ok = unsafe { DuplicateHandle(me, self.process.0 as Handle, me, &mut dup, 0, 0, DUPLICATE_SAME_ACCESS) };
        let process = if ok != 0 { Arc::new(OwnedProcess(dup as usize)) } else { self.process.clone() };
        Box::new(ConChild { process, pid: self.pid, _console: self._console.clone() })
    }
}

impl Child for ConChild {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let mut code = 0u32;
        check(unsafe { GetExitCodeProcess(self.process.0 as Handle, &mut code) })?;
        Ok(if code == STILL_ACTIVE && unsafe { WaitForSingleObject(self.process.0 as Handle, 0) } != 0 {
            None
        } else {
            Some(ExitStatus::with_exit_code(code))
        })
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        unsafe { WaitForSingleObject(self.process.0 as Handle, u32::MAX) };
        let mut code = 0u32;
        check(unsafe { GetExitCodeProcess(self.process.0 as Handle, &mut code) })?;
        Ok(ExitStatus::with_exit_code(code))
    }

    fn process_id(&self) -> Option<u32> {
        Some(self.pid)
    }

    fn as_raw_handle(&self) -> Option<RawHandle> {
        Some(self.process.0 as RawHandle)
    }
}
