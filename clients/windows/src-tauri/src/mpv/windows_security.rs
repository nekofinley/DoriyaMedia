//! Windows process, pipe, Job Object, and AppContainer isolation for the mpv
//! sidecar.
//!
//! This is a deliberately reduced port of the W0 security module. It keeps
//! only the mechanisms needed by the isolated runtime: a current-user pipe,
//! a restricted child handle set and environment, and a kill-on-close Job
//! Object. Relay, video-surface, and Authenticode code stay out of this slice.

use std::ffi::{c_void, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::ptr::{addr_of, null, null_mut};
use std::sync::Arc;
use std::time::Instant;

use windows_sys::Win32::Foundation::{
    CloseHandle, DuplicateHandle, GetLastError, DUPLICATE_SAME_ACCESS, ERROR_BROKEN_PIPE,
    ERROR_FILE_NOT_FOUND, ERROR_HANDLE_EOF, ERROR_INSUFFICIENT_BUFFER, ERROR_IO_PENDING,
    ERROR_PATH_NOT_FOUND, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, WAIT_FAILED,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{
    AddAccessAllowedAceEx, CreateWellKnownSid, EqualSid, FreeSid, GetAce, GetKernelObjectSecurity,
    GetLengthSid, GetSecurityDescriptorDacl, GetTokenInformation, InitializeAcl,
    InitializeSecurityDescriptor, IsValidSid, SetSecurityDescriptorDacl,
    SetSecurityDescriptorOwner, TokenCapabilities, TokenIsAppContainer, TokenSessionId, TokenUser,
    WinCapabilityInternetClientSid, WinCapabilityPrivateNetworkClientServerSid, ACCESS_ALLOWED_ACE,
    ACL, ACL_REVISION, DACL_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES,
    SECURITY_DESCRIPTOR, SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES, TOKEN_GROUPS, TOKEN_QUERY,
    TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    SYNCHRONIZE,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, IsProcessInJob, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, SECURITY_DESCRIPTOR_REVISION,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess,
    GetExitCodeProcess, InitializeProcThreadAttributeList, OpenProcessToken, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    STARTF_USESTDHANDLES, STARTUPINFOEXW,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

const PIPE_BUFFER_BYTES: u32 = 64 * 1024;
const PIPE_CLIENT_ACCESS: u32 = FILE_GENERIC_READ | FILE_GENERIC_WRITE | SYNCHRONIZE;
pub(crate) const APP_CONTAINER_NAME: &str = "DoriyaMedia.MpvPlayer.PublicInternet.v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProcessSandbox {
    AppContainerInternetOnly,
    JobRestricted,
    Unrestricted,
}

pub(crate) struct AppContainerProfile {
    sid: Vec<u8>,
    internet_sid: Vec<u8>,
}

impl AppContainerProfile {
    pub(crate) fn create_or_derive() -> Result<Self, PipeError> {
        let capability_kinds = app_container_capability_kinds();
        let internet_sid = well_known_sid(capability_kinds[0])?;
        let capabilities = app_container_capabilities(&internet_sid);
        let name = wide_null(OsStr::new(APP_CONTAINER_NAME));
        let mut raw_sid: PSID = null_mut();
        // SAFETY: All strings are NUL-terminated; the capability array and its
        // SID storage stay live for the call. The returned SID is owned by the
        // caller and freed below.
        let hr = unsafe {
            CreateAppContainerProfile(
                name.as_ptr(),
                name.as_ptr(),
                name.as_ptr(),
                capabilities.as_ptr(),
                // Only InternetClient is granted. PrivateNetworkClientServer
                // is deliberately absent and is checked on the child token
                // after CreateProcessW.
                capability_kinds.len() as u32,
                &mut raw_sid,
            )
        };
        if hr < 0 {
            // SAFETY: The profile name is NUL-terminated and raw_sid receives
            // a profile SID owned by the caller.
            let hr =
                unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut raw_sid) };
            if hr < 0 {
                return Err(PipeError::Security);
            }
        }
        if raw_sid.is_null() || unsafe { IsValidSid(raw_sid) } == 0 {
            if !raw_sid.is_null() {
                unsafe {
                    FreeSid(raw_sid);
                }
            }
            return Err(PipeError::Security);
        }
        // SAFETY: The SID is valid and the length is reported by the OS.
        let length = unsafe { GetLengthSid(raw_sid) } as usize;
        if length == 0 {
            unsafe {
                FreeSid(raw_sid);
            }
            return Err(PipeError::Security);
        }
        // SAFETY: The SID storage is valid for `length` bytes.
        let sid = unsafe { std::slice::from_raw_parts(raw_sid.cast::<u8>(), length) }.to_vec();
        // SAFETY: SIDs returned by the AppContainer profile APIs must be
        // released with FreeSid, not LocalFree.
        unsafe {
            FreeSid(raw_sid);
        }
        Ok(Self { sid, internet_sid })
    }

    pub(crate) fn sid(&self) -> &[u8] {
        &self.sid
    }
}

const SE_GROUP_ENABLED: u32 = 4;

fn app_container_capability_kinds() -> [windows_sys::Win32::Security::WELL_KNOWN_SID_TYPE; 1] {
    [WinCapabilityInternetClientSid]
}

fn app_container_capabilities(internet_sid: &[u8]) -> [SID_AND_ATTRIBUTES; 1] {
    [SID_AND_ATTRIBUTES {
        Sid: internet_sid.as_ptr().cast_mut().cast(),
        Attributes: SE_GROUP_ENABLED,
    }]
}

fn well_known_sid(
    kind: windows_sys::Win32::Security::WELL_KNOWN_SID_TYPE,
) -> Result<Vec<u8>, PipeError> {
    let mut sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut length = SECURITY_MAX_SID_SIZE;
    // SAFETY: The output buffer is SECURITY_MAX_SID_SIZE and `length` is
    // initialized to its size, as required by CreateWellKnownSid.
    if unsafe { CreateWellKnownSid(kind, null_mut(), sid.as_mut_ptr().cast(), &mut length) } == 0
        || length == 0
        || length > SECURITY_MAX_SID_SIZE
    {
        return Err(PipeError::Security);
    }
    Ok(sid[..length as usize].to_vec())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PipeError {
    Create,
    Security,
    Connect,
    Identity,
}

pub(crate) struct SidecarChild {
    process: OwnedHandle,
}

impl SidecarChild {
    pub(crate) fn spawn_restricted(
        program: &OsStr,
        arguments: &[OsString],
        environment: &[(OsString, OsString)],
        stdin: File,
        job: &JobObject,
        sandbox: ProcessSandbox,
        app_container: Option<&AppContainerProfile>,
    ) -> io::Result<Self> {
        let command_line = build_command_line(program, arguments)?;
        let environment_block = build_environment_block(environment)?;
        let nul_path = wide_null(OsStr::new("NUL"));
        // SAFETY: `nul_path` is NUL-terminated and the remaining arguments are
        // valid for a CreateFileW open of NUL.
        let raw_nul = unsafe {
            CreateFileW(
                nul_path.as_ptr(),
                FILE_GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        if raw_nul == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateFileW returned a new owned handle on success.
        let nul = unsafe { OwnedHandle::from_raw_handle(raw_nul) };

        let inherited_stdin = duplicate_inheritable(stdin.as_raw_handle())?;
        let inherited_nul = duplicate_inheritable(nul.as_raw_handle())?;
        let inherited_handles = [
            inherited_stdin.as_raw_handle(),
            inherited_nul.as_raw_handle(),
        ];
        let attribute_count = 1u32
            + u32::from(sandbox != ProcessSandbox::Unrestricted)
            + u32::from(app_container.is_some());
        let mut attribute_size = 0usize;
        // SAFETY: A null list is the documented size probe.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), attribute_count, 0, &mut attribute_size);
        }
        if attribute_size == 0 {
            return Err(io::Error::last_os_error());
        }
        let attribute_words = attribute_size.div_ceil(size_of::<usize>());
        let mut attribute_storage = vec![0usize; attribute_words];
        let attribute_list = attribute_storage.as_mut_ptr().cast::<c_void>();
        // SAFETY: The storage is pointer-aligned and has the queried size.
        if unsafe {
            InitializeProcThreadAttributeList(
                attribute_list,
                attribute_count,
                0,
                &mut attribute_size,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attribute_list = ProcThreadAttributeList {
            pointer: attribute_list,
        };
        if sandbox != ProcessSandbox::Unrestricted {
            let job_handles = [job.handle.as_raw_handle()];
            // SAFETY: The attribute list is live, and the job handle slice
            // stays valid through CreateProcessW below.
            if unsafe {
                UpdateProcThreadAttribute(
                    attribute_list.pointer,
                    0,
                    PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                    job_handles.as_ptr().cast::<c_void>(),
                    size_of::<[HANDLE; 1]>(),
                    null_mut(),
                    null(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        let mut security_capabilities = SECURITY_CAPABILITIES::default();
        let mut capability_attributes = Vec::new();
        if let Some(app_container) = app_container {
            capability_attributes.push(SID_AND_ATTRIBUTES {
                Sid: app_container.internet_sid.as_ptr().cast_mut().cast(),
                Attributes: SE_GROUP_ENABLED,
            });
            security_capabilities.AppContainerSid = app_container.sid.as_ptr().cast_mut().cast();
            security_capabilities.Capabilities = capability_attributes.as_mut_ptr();
            security_capabilities.CapabilityCount = capability_attributes.len() as u32;
            // SAFETY: The capability array and both SID buffers stay live
            // through CreateProcessW.
            if unsafe {
                UpdateProcThreadAttribute(
                    attribute_list.pointer,
                    0,
                    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                    (&security_capabilities as *const SECURITY_CAPABILITIES).cast::<c_void>(),
                    size_of::<SECURITY_CAPABILITIES>(),
                    null_mut(),
                    null(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        // SAFETY: The attribute list is live and both handles stay valid.
        if unsafe {
            UpdateProcThreadAttribute(
                attribute_list.pointer,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                inherited_handles.as_ptr().cast::<c_void>(),
                size_of::<[HANDLE; 2]>(),
                null_mut(),
                null(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }

        // SAFETY: Zero is a valid bit pattern for both nested startup structs.
        let mut startup = unsafe { std::mem::zeroed::<STARTUPINFOEXW>() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = inherited_stdin.as_raw_handle();
        startup.StartupInfo.hStdOutput = inherited_nul.as_raw_handle();
        startup.StartupInfo.hStdError = inherited_nul.as_raw_handle();
        startup.lpAttributeList = attribute_list.pointer;

        let mut command_line = command_line;
        // SAFETY: Zero is a valid bit pattern for PROCESS_INFORMATION.
        let mut process_info = unsafe { std::mem::zeroed::<PROCESS_INFORMATION>() };
        // SAFETY: All pointers reference live, correctly sized storage. The
        // explicit handle list prevents unrelated inheritable handles.
        let created = unsafe {
            CreateProcessW(
                null(),
                command_line.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                environment_block.as_ptr().cast::<c_void>(),
                null(),
                &startup.StartupInfo,
                &mut process_info,
            )
        };
        if created == 0 {
            let error = io::Error::last_os_error();
            if matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
            ) {
                return Err(io::Error::new(io::ErrorKind::NotFound, error));
            }
            return Err(error);
        }
        // SAFETY: CreateProcessW returned a new thread handle.
        unsafe {
            CloseHandle(process_info.hThread);
        }
        // SAFETY: CreateProcessW returned a new process handle.
        let process = unsafe { OwnedHandle::from_raw_handle(process_info.hProcess) };
        Ok(Self { process })
    }

    pub(crate) fn as_raw_handle(&self) -> HANDLE {
        self.process.as_raw_handle()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn pid(&self) -> u32 {
        // SAFETY: The process handle is live.
        unsafe { windows_sys::Win32::System::Threading::GetProcessId(self.process.as_raw_handle()) }
    }

    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        // SAFETY: The process handle is live.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => restricted_exit_status(self.process.as_raw_handle()).map(Some),
            WAIT_TIMEOUT => Ok(None),
            WAIT_FAILED => Err(io::Error::last_os_error()),
            _ => Err(io::Error::other("unexpected process wait result")),
        }
    }

    pub(crate) fn kill(&mut self) -> io::Result<()> {
        // SAFETY: The process handle is live and owned by this object.
        if unsafe { TerminateProcess(self.process.as_raw_handle(), 1) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl super::runtime::SupervisedChild for SidecarChild {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        SidecarChild::try_wait(self)
    }

    fn kill(&mut self) -> io::Result<()> {
        SidecarChild::kill(self)
    }

    fn pid(&self) -> Option<u32> {
        Some(self.pid())
    }
}

struct ProcThreadAttributeList {
    pointer: *mut c_void,
}

impl Drop for ProcThreadAttributeList {
    fn drop(&mut self) {
        // SAFETY: This list was initialized successfully and is dropped once.
        unsafe {
            DeleteProcThreadAttributeList(self.pointer);
        }
    }
}

fn restricted_exit_status(process: HANDLE) -> io::Result<ExitStatus> {
    let mut exit_code = 0u32;
    // SAFETY: The process handle is live and exit_code is writable.
    if unsafe { GetExitCodeProcess(process, &mut exit_code) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(ExitStatus::from_raw(exit_code))
}

fn duplicate_inheritable(handle: HANDLE) -> io::Result<OwnedHandle> {
    let process = unsafe { GetCurrentProcess() };
    let mut duplicate = null_mut();
    // SAFETY: The source handle is live and `duplicate` is a valid output
    // pointer for a new handle in the current process.
    if unsafe {
        DuplicateHandle(
            process,
            handle,
            process,
            &mut duplicate,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: DuplicateHandle returned a new owned handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(duplicate) })
}

fn build_environment_block(environment: &[(OsString, OsString)]) -> io::Result<Vec<u16>> {
    let mut sorted = environment.to_vec();
    sorted.sort_by(|left, right| {
        left.0
            .to_string_lossy()
            .to_ascii_uppercase()
            .cmp(&right.0.to_string_lossy().to_ascii_uppercase())
    });

    let mut block = Vec::new();
    for (name, value) in sorted {
        let name = name.encode_wide().collect::<Vec<_>>();
        let value = value.encode_wide().collect::<Vec<_>>();
        if name.is_empty()
            || name.contains(&0)
            || value.contains(&0)
            || name.contains(&u16::from(b'='))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "sidecar environment contains an invalid entry",
            ));
        }
        block.extend(name);
        block.push(u16::from(b'='));
        block.extend(value);
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

fn build_command_line(program: &OsStr, arguments: &[OsString]) -> io::Result<Vec<u16>> {
    let mut command_line = Vec::new();
    append_command_line_argument(&mut command_line, program)?;
    for argument in arguments {
        command_line.push(u16::from(b' '));
        append_command_line_argument(&mut command_line, argument)?;
    }
    command_line.push(0);
    Ok(command_line)
}

fn append_command_line_argument(command_line: &mut Vec<u16>, argument: &OsStr) -> io::Result<()> {
    let argument = argument.encode_wide().collect::<Vec<_>>();
    if argument.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "process argument contains a NUL",
        ));
    }

    let needs_quotes = argument.is_empty()
        || argument
            .iter()
            .any(|character| *character == 0x09 || *character == 0x20 || *character == 0x22);
    if !needs_quotes {
        command_line.extend(argument);
        return Ok(());
    }

    command_line.push(u16::from(b'"'));
    let mut backslashes = 0usize;
    for character in argument {
        if character == u16::from(b'\\') {
            backslashes += 1;
            continue;
        }
        if character == u16::from(b'"') {
            command_line.extend(std::iter::repeat_n(u16::from(b'\\'), backslashes * 2 + 1));
            command_line.push(character);
        } else {
            command_line.extend(std::iter::repeat_n(u16::from(b'\\'), backslashes));
            command_line.push(character);
        }
        backslashes = 0;
    }
    command_line.extend(std::iter::repeat_n(u16::from(b'\\'), backslashes * 2));
    command_line.push(u16::from(b'"'));
    Ok(())
}

fn wide_null(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

pub(crate) struct NamedPipeServer {
    handle: OwnedHandle,
    path: PathBuf,
}

impl NamedPipeServer {
    pub(crate) fn create(
        path: &Path,
        user_sid: &[u8],
        app_container_sid: Option<&[u8]>,
    ) -> Result<Self, PipeError> {
        if user_sid.is_empty() || unsafe { IsValidSid(sid_ptr(user_sid)) } == 0 {
            return Err(PipeError::Security);
        }

        let second_sid = app_container_sid.unwrap_or_default();
        let acl_size = size_of::<ACL>()
            + (size_of::<ACCESS_ALLOWED_ACE>() - size_of::<u32>()) * 2
            + user_sid.len()
            + (!second_sid.is_empty()) as usize * second_sid.len();
        let acl_words = acl_size.div_ceil(size_of::<u32>());
        let mut acl_storage = vec![0u32; acl_words];
        let acl = acl_storage.as_mut_ptr().cast::<ACL>();

        // SAFETY: The storage is aligned and large enough for one current-user
        // allow ACE. The SID remains live for the duration of the call.
        unsafe {
            if InitializeAcl(acl, acl_size as u32, ACL_REVISION) == 0
                || AddAccessAllowedAceEx(
                    acl,
                    ACL_REVISION,
                    0,
                    PIPE_CLIENT_ACCESS,
                    sid_ptr(user_sid),
                ) == 0
            {
                return Err(PipeError::Security);
            }
            if !second_sid.is_empty()
                && AddAccessAllowedAceEx(
                    acl,
                    ACL_REVISION,
                    0,
                    PIPE_CLIENT_ACCESS,
                    sid_ptr(second_sid),
                ) == 0
            {
                return Err(PipeError::Security);
            }
        }

        let mut descriptor = Box::<SECURITY_DESCRIPTOR>::default();
        let descriptor_ptr = descriptor.as_mut() as *mut SECURITY_DESCRIPTOR;
        // SAFETY: The descriptor and ACL storage remain live through
        // CreateNamedPipeW.
        unsafe {
            if InitializeSecurityDescriptor(
                descriptor_ptr.cast::<c_void>(),
                SECURITY_DESCRIPTOR_REVISION,
            ) == 0
                || SetSecurityDescriptorOwner(descriptor_ptr.cast::<c_void>(), sid_ptr(user_sid), 0)
                    == 0
                || SetSecurityDescriptorDacl(descriptor_ptr.cast::<c_void>(), 1, acl, 0) == 0
            {
                return Err(PipeError::Security);
            }
        }

        let security_attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor_ptr.cast::<c_void>(),
            bInheritHandle: 0,
        };
        let wide_path = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();

        // SAFETY: The pipe name is NUL-terminated, and the security
        // descriptor, ACL, and SID storage remain live through this call.
        let raw_handle = unsafe {
            CreateNamedPipeW(
                wide_path.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                PIPE_BUFFER_BYTES,
                PIPE_BUFFER_BYTES,
                0,
                &security_attributes,
            )
        };
        if raw_handle == INVALID_HANDLE_VALUE {
            return Err(PipeError::Create);
        }

        // SAFETY: CreateNamedPipeW returned a new owned handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw_handle) };
        verify_pipe_dacl(&handle, user_sid, app_container_sid)?;

        Ok(Self {
            handle,
            path: path.to_path_buf(),
        })
    }

    pub(crate) fn connect_client_until(&self, deadline: Instant) -> Result<File, PipeError> {
        let timeout_millis = remaining_millis(deadline)?;
        // SAFETY: Zero is a valid OVERLAPPED bit pattern.
        let mut overlapped = unsafe { std::mem::zeroed::<OVERLAPPED>() };
        // SAFETY: Null attributes request a non-inheritable unnamed event.
        let raw_event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if raw_event.is_null() {
            return Err(PipeError::Create);
        }
        // SAFETY: CreateEventW returned a new owned handle.
        let event = unsafe { OwnedHandle::from_raw_handle(raw_event) };
        overlapped.hEvent = event.as_raw_handle();

        let wide_path = self
            .path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        // SAFETY: The path is NUL-terminated and the server is listening.
        let raw_client = unsafe {
            CreateFileW(
                wide_path.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            )
        };
        if raw_client == INVALID_HANDLE_VALUE {
            return Err(PipeError::Connect);
        }
        // SAFETY: CreateFileW returned a new owned handle.
        let client = unsafe { File::from_raw_handle(raw_client) };

        // Connect only after the loopback client exists. With an overlapped
        // server handle, ConnectNamedPipe can otherwise complete the pending
        // event synchronously in CreateFileW and leave this side waiting on an
        // event that will never be signaled again.
        // SAFETY: The server and OVERLAPPED storage remain live until the
        // operation completes or is reaped.
        let connect_result =
            unsafe { ConnectNamedPipe(self.handle.as_raw_handle(), &mut overlapped) };
        let mut connect_pending = false;
        if connect_result == 0 {
            let error = unsafe { GetLastError() };
            if error == ERROR_IO_PENDING {
                connect_pending = true;
            } else if error != ERROR_PIPE_CONNECTED {
                drop(client);
                return Err(PipeError::Connect);
            }
        }

        if connect_pending {
            // SAFETY: The event belongs to this pending ConnectNamedPipe call.
            if unsafe { WaitForSingleObject(event.as_raw_handle(), timeout_millis) } != 0 {
                cancel_and_reap(self.handle.as_raw_handle(), &overlapped);
                drop(client);
                return Err(PipeError::Connect);
            }
            let mut transferred = 0u32;
            // SAFETY: The OVERLAPPED storage and server handle are live.
            if unsafe {
                GetOverlappedResult(
                    self.handle.as_raw_handle(),
                    &overlapped,
                    &mut transferred,
                    0,
                )
            } == 0
            {
                drop(client);
                return Err(PipeError::Connect);
            }
        }

        Ok(client)
    }

    pub(crate) fn into_transport(self) -> PipeTransport {
        PipeTransport {
            handle: Arc::new(self.handle),
        }
    }
}

fn remaining_millis(deadline: Instant) -> Result<u32, PipeError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(PipeError::Connect);
    }
    Ok(u32::try_from(remaining.as_millis())
        .unwrap_or(u32::MAX)
        .max(1))
}

#[derive(Clone)]
pub(crate) struct PipeTransport {
    handle: Arc<OwnedHandle>,
}

impl Read for PipeTransport {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let length = u32::try_from(buffer.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "pipe read is too large"))?;
        let mut overlapped = OwnedOverlapped::new()?;
        // SAFETY: The handle, output buffer, and OVERLAPPED storage are live
        // until this operation completes or is reaped.
        let started = unsafe {
            windows_sys::Win32::Storage::FileSystem::ReadFile(
                self.handle.as_raw_handle(),
                buffer.as_mut_ptr(),
                length,
                null_mut(),
                overlapped.as_mut(),
            )
        };
        if started == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                if matches!(
                    error.raw_os_error().map(|code| code as u32),
                    Some(ERROR_BROKEN_PIPE | ERROR_HANDLE_EOF)
                ) {
                    return Ok(0);
                }
                return Err(error);
            }
        }
        let (succeeded, transferred) =
            overlapped.finish(self.handle.as_raw_handle(), started != 0)?;
        if !succeeded {
            return Ok(0);
        }
        Ok(usize::try_from(transferred).unwrap_or(usize::MAX))
    }
}

impl Write for PipeTransport {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let length = u32::try_from(buffer.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "pipe write is too large"))?;
        let mut overlapped = OwnedOverlapped::new()?;
        // SAFETY: The handle, input buffer, and OVERLAPPED storage are live
        // until this operation completes or is reaped.
        let started = unsafe {
            windows_sys::Win32::Storage::FileSystem::WriteFile(
                self.handle.as_raw_handle(),
                buffer.as_ptr(),
                length,
                null_mut(),
                overlapped.as_mut(),
            )
        };
        if started == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
        }
        let (succeeded, transferred) =
            overlapped.finish(self.handle.as_raw_handle(), started != 0)?;
        if !succeeded {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the mpv IPC pipe closed during write",
            ));
        }
        Ok(usize::try_from(transferred).unwrap_or(usize::MAX))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct OwnedOverlapped {
    overlapped: OVERLAPPED,
    event: OwnedHandle,
}

impl OwnedOverlapped {
    fn new() -> io::Result<Self> {
        // SAFETY: Null attributes request a non-inheritable unnamed event.
        let raw_event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if raw_event.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateEventW returned a new owned handle.
        let event = unsafe { OwnedHandle::from_raw_handle(raw_event) };
        // SAFETY: Zero is a valid OVERLAPPED bit pattern.
        let mut overlapped = unsafe { std::mem::zeroed::<OVERLAPPED>() };
        overlapped.hEvent = event.as_raw_handle();
        Ok(Self { overlapped, event })
    }

    fn as_mut(&mut self) -> *mut OVERLAPPED {
        &mut self.overlapped
    }

    fn finish(&self, pipe: HANDLE, completed_immediately: bool) -> io::Result<(bool, u32)> {
        if !completed_immediately {
            // SAFETY: The event belongs to this pending overlapped operation.
            if unsafe { WaitForSingleObject(self.event.as_raw_handle(), u32::MAX) } != 0 {
                let error = io::Error::last_os_error();
                cancel_and_reap(pipe, &self.overlapped);
                return Err(error);
            }
        }
        let mut transferred = 0u32;
        // SAFETY: The OVERLAPPED storage and pipe handle remain live.
        if unsafe { GetOverlappedResult(pipe, &self.overlapped, &mut transferred, 0) } == 0 {
            let error = io::Error::last_os_error();
            if matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_BROKEN_PIPE | ERROR_HANDLE_EOF)
            ) {
                return Ok((false, 0));
            }
            return Err(error);
        }
        Ok((true, transferred))
    }
}

fn cancel_and_reap(pipe: HANDLE, overlapped: &OVERLAPPED) {
    // SAFETY: `pipe` and `overlapped` identify the operation still owned by
    // the caller. The blocking result call keeps the storage alive.
    unsafe {
        CancelIoEx(pipe, overlapped);
        let mut transferred = 0u32;
        GetOverlappedResult(pipe, overlapped, &mut transferred, 1);
    }
}

pub(crate) struct JobObject {
    handle: OwnedHandle,
}

impl JobObject {
    pub(crate) fn new_for_policy(sandbox: ProcessSandbox) -> Result<Self, PipeError> {
        // SAFETY: A null name creates an unnamed job with default security.
        let raw_handle = unsafe { CreateJobObjectW(null(), null()) };
        if raw_handle.is_null() || raw_handle == INVALID_HANDLE_VALUE {
            return Err(PipeError::Create);
        }

        // SAFETY: CreateJobObjectW returned a new owned handle.
        let job = Self {
            handle: unsafe { OwnedHandle::from_raw_handle(raw_handle) },
        };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if sandbox != ProcessSandbox::Unrestricted {
            limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            // One process: mpv itself. Any attempted child process is rejected
            // before it can run.
            limits.BasicLimitInformation.ActiveProcessLimit = 1;
        }

        // SAFETY: `limits` is correctly sized and lives through the call.
        if unsafe {
            SetInformationJobObject(
                job.handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
            || !job.limits_enabled(sandbox)?
        {
            return Err(PipeError::Security);
        }

        Ok(job)
    }

    pub(crate) fn ensure_assigned(&self, child: &SidecarChild) -> Result<(), PipeError> {
        let mut in_job = 0i32;
        // SAFETY: Both handles are live and `in_job` is writable.
        if unsafe {
            IsProcessInJob(
                child.as_raw_handle(),
                self.handle.as_raw_handle(),
                &mut in_job,
            )
        } == 0
            || in_job == 0
        {
            return Err(PipeError::Identity);
        }
        Ok(())
    }

    fn limits_enabled(&self, sandbox: ProcessSandbox) -> Result<bool, PipeError> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // SAFETY: `limits` is correctly sized and writable.
        if unsafe {
            QueryInformationJobObject(
                self.handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                null_mut(),
            )
        } == 0
        {
            return Err(PipeError::Security);
        }

        let flags = limits.BasicLimitInformation.LimitFlags;
        if flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE == 0 {
            return Ok(false);
        }
        if sandbox == ProcessSandbox::Unrestricted {
            return Ok(flags & JOB_OBJECT_LIMIT_ACTIVE_PROCESS == 0);
        }
        Ok(flags & JOB_OBJECT_LIMIT_ACTIVE_PROCESS != 0
            && limits.BasicLimitInformation.ActiveProcessLimit == 1)
    }
}

pub(crate) fn current_user_sid() -> Result<Vec<u8>, PipeError> {
    let token = current_process_token()?;
    token_user_sid(token.as_raw_handle())
}

pub(crate) fn current_user_session_id() -> Result<u32, PipeError> {
    let token = current_process_token()?;
    token_session_id(token.as_raw_handle())
}

pub(crate) fn verify_process_identity(
    child: &SidecarChild,
    expected_user_sid: &[u8],
    expected_session_id: u32,
) -> Result<(), PipeError> {
    let token = process_token(child.as_raw_handle())?;
    if token_user_sid(token.as_raw_handle())? != expected_user_sid
        || token_session_id(token.as_raw_handle())? != expected_session_id
    {
        return Err(PipeError::Identity);
    }
    Ok(())
}

pub(crate) fn verify_process_sandbox(
    child: &SidecarChild,
    expected: ProcessSandbox,
) -> Result<(), PipeError> {
    let mut in_job = 0i32;
    if expected != ProcessSandbox::Unrestricted
        && (unsafe { IsProcessInJob(child.as_raw_handle(), null_mut(), &mut in_job) } == 0
            || in_job == 0)
    {
        return Err(PipeError::Identity);
    }
    let token = process_token(child.as_raw_handle())?;
    let mut is_app_container = 0u32;
    let mut returned = 0u32;
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenIsAppContainer,
            (&mut is_app_container as *mut u32).cast::<c_void>(),
            size_of::<u32>() as u32,
            &mut returned,
        )
    } == 0
    {
        return Err(PipeError::Identity);
    }
    if (expected == ProcessSandbox::AppContainerInternetOnly) != (is_app_container != 0) {
        return Err(PipeError::Identity);
    }
    if expected == ProcessSandbox::AppContainerInternetOnly {
        let capabilities = token_capability_sids(token.as_raw_handle())?;
        let internet = well_known_sid(WinCapabilityInternetClientSid)?;
        let private_network = well_known_sid(WinCapabilityPrivateNetworkClientServerSid)?;
        if capabilities.len() != 1
            || !capabilities
                .iter()
                .any(|capability| sids_equal(capability, &internet))
            || capabilities
                .iter()
                .any(|capability| sids_equal(capability, &private_network))
        {
            return Err(PipeError::Identity);
        }
    } else if is_app_container != 0 {
        return Err(PipeError::Identity);
    }
    Ok(())
}

fn token_capability_sids(token: HANDLE) -> Result<Vec<Vec<u8>>, PipeError> {
    let mut required = 0u32;
    // SAFETY: A zero-length probe is the documented size query.
    unsafe {
        GetTokenInformation(token, TokenCapabilities, null_mut(), 0, &mut required);
    }
    if required == 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
        return Err(PipeError::Identity);
    }
    let words = (required as usize).div_ceil(size_of::<usize>());
    let mut storage = vec![0usize; words];
    // SAFETY: The storage is pointer-aligned and at least `required` bytes.
    if unsafe {
        GetTokenInformation(
            token,
            TokenCapabilities,
            storage.as_mut_ptr().cast::<c_void>(),
            required,
            &mut required,
        )
    } == 0
    {
        return Err(PipeError::Identity);
    }
    // SAFETY: GetTokenInformation populated an aligned TOKEN_GROUPS.
    let groups = unsafe { &*storage.as_ptr().cast::<TOKEN_GROUPS>() };
    let group_sids = groups.Groups.as_ptr();
    let mut result = Vec::with_capacity(groups.GroupCount as usize);
    for index in 0..groups.GroupCount as usize {
        // SAFETY: GroupCount entries are present in the returned structure.
        let sid = unsafe { (*group_sids.add(index)).Sid };
        if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
            return Err(PipeError::Identity);
        }
        // SAFETY: The SID is valid and its length is reported by the OS.
        let length = unsafe { GetLengthSid(sid) } as usize;
        if length == 0 {
            return Err(PipeError::Identity);
        }
        // SAFETY: The SID storage is valid for `length` bytes.
        result.push(unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), length) }.to_vec());
    }
    Ok(result)
}

fn sids_equal(left: &[u8], right: &[u8]) -> bool {
    !left.is_empty()
        && !right.is_empty()
        && unsafe { IsValidSid(sid_ptr(left)) } != 0
        && unsafe { IsValidSid(sid_ptr(right)) } != 0
        && unsafe { EqualSid(sid_ptr(left), sid_ptr(right)) } != 0
}

fn current_process_token() -> Result<OwnedHandle, PipeError> {
    process_token(unsafe { GetCurrentProcess() })
}

fn process_token(process: HANDLE) -> Result<OwnedHandle, PipeError> {
    let mut token = null_mut();
    // SAFETY: The process handle is live and token receives a new handle.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(PipeError::Identity);
    }
    // SAFETY: OpenProcessToken returned a new owned handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

fn token_session_id(token: HANDLE) -> Result<u32, PipeError> {
    let mut session_id = 0u32;
    let mut returned = 0u32;
    // SAFETY: The token is live and the output buffer is correctly sized.
    if unsafe {
        GetTokenInformation(
            token,
            TokenSessionId,
            (&mut session_id as *mut u32).cast::<c_void>(),
            size_of::<u32>() as u32,
            &mut returned,
        )
    } == 0
        || returned < size_of::<u32>() as u32
    {
        return Err(PipeError::Identity);
    }
    Ok(session_id)
}

fn token_user_sid(token: HANDLE) -> Result<Vec<u8>, PipeError> {
    let mut required = 0u32;
    // SAFETY: A zero-length probe is the documented size query.
    unsafe {
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut required);
    }
    if required == 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
        return Err(PipeError::Identity);
    }

    let words = (required as usize).div_ceil(size_of::<usize>());
    let mut storage = vec![0usize; words];
    // SAFETY: The storage is pointer-aligned and at least `required` bytes.
    if unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            storage.as_mut_ptr().cast::<c_void>(),
            required,
            &mut required,
        )
    } == 0
    {
        return Err(PipeError::Identity);
    }

    // SAFETY: GetTokenInformation populated an aligned TOKEN_USER.
    let token_user = unsafe { &*storage.as_ptr().cast::<TOKEN_USER>() };
    let sid = token_user.User.Sid;
    if sid.is_null() || unsafe { IsValidSid(sid) } == 0 {
        return Err(PipeError::Identity);
    }

    // SAFETY: The SID is valid and its length is reported by the OS.
    let sid_length = unsafe { GetLengthSid(sid) } as usize;
    if sid_length == 0 {
        return Err(PipeError::Identity);
    }
    let mut result = vec![0u8; sid_length];
    // SAFETY: Both buffers are valid for `sid_length` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(sid.cast::<u8>(), result.as_mut_ptr(), sid_length);
    }
    Ok(result)
}

fn verify_pipe_dacl(
    pipe: &OwnedHandle,
    expected_user_sid: &[u8],
    expected_app_container_sid: Option<&[u8]>,
) -> Result<(), PipeError> {
    let mut required = 0u32;
    // SAFETY: A zero-length probe is the documented size query.
    unsafe {
        GetKernelObjectSecurity(
            pipe.as_raw_handle(),
            DACL_SECURITY_INFORMATION,
            null_mut(),
            0,
            &mut required,
        );
    }
    if required == 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
        return Err(PipeError::Security);
    }

    let words = (required as usize).div_ceil(size_of::<usize>());
    let mut storage = vec![0usize; words];
    // SAFETY: The storage is pointer-aligned and at least `required` bytes.
    if unsafe {
        GetKernelObjectSecurity(
            pipe.as_raw_handle(),
            DACL_SECURITY_INFORMATION,
            storage.as_mut_ptr().cast::<c_void>(),
            required,
            &mut required,
        )
    } == 0
    {
        return Err(PipeError::Security);
    }

    let descriptor = storage.as_mut_ptr().cast::<c_void>();
    let mut present = 0i32;
    let mut dacl = null_mut::<ACL>();
    let mut defaulted = 0i32;
    // SAFETY: The descriptor contains the self-relative DACL written above.
    if unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) }
        == 0
        || present == 0
        || defaulted != 0
        || dacl.is_null()
    {
        return Err(PipeError::Security);
    }

    // SAFETY: `dacl` points into the live self-relative descriptor.
    let expected_aces = if expected_app_container_sid.is_some() {
        2
    } else {
        1
    };
    if unsafe { (*dacl).AceCount } != expected_aces {
        return Err(PipeError::Security);
    }

    let mut ace = null_mut::<c_void>();
    // SAFETY: The ACL is valid and contains exactly one ACE at index zero.
    if unsafe { GetAce(dacl, 0, &mut ace) } == 0 || ace.is_null() {
        return Err(PipeError::Security);
    }
    // SAFETY: The ACE type is checked before its fields are used.
    let allowed = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
    if u32::from(allowed.Header.AceType) != ACCESS_ALLOWED_ACE_TYPE
        || allowed.Header.AceFlags != 0
        || allowed.Mask != PIPE_CLIENT_ACCESS
    {
        return Err(PipeError::Security);
    }

    // SAFETY: SidStart is the first byte of the SID embedded in the ACE.
    let ace_sid = addr_of!(allowed.SidStart).cast_mut().cast::<c_void>();
    if unsafe { EqualSid(ace_sid, sid_ptr(expected_user_sid)) } == 0 {
        return Err(PipeError::Security);
    }

    if let Some(expected_app_container_sid) = expected_app_container_sid {
        let mut ace = null_mut::<c_void>();
        // SAFETY: The ACL has a second allow ACE at index one.
        if unsafe { GetAce(dacl, 1, &mut ace) } == 0 || ace.is_null() {
            return Err(PipeError::Security);
        }
        // SAFETY: The ACE type is checked before its fields are used.
        let allowed = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
        if u32::from(allowed.Header.AceType) != ACCESS_ALLOWED_ACE_TYPE
            || allowed.Header.AceFlags != 0
            || allowed.Mask != PIPE_CLIENT_ACCESS
        {
            return Err(PipeError::Security);
        }
        let ace_sid = addr_of!(allowed.SidStart).cast_mut().cast::<c_void>();
        if unsafe { EqualSid(ace_sid, sid_ptr(expected_app_container_sid)) } == 0 {
            return Err(PipeError::Security);
        }
    }

    Ok(())
}

fn sid_ptr(sid: &[u8]) -> PSID {
    sid.as_ptr().cast_mut().cast::<c_void>()
}

#[cfg(test)]
mod tests {
    use super::{
        app_container_capabilities, app_container_capability_kinds, well_known_sid, JobObject,
        ProcessSandbox, SE_GROUP_ENABLED,
    };
    use windows_sys::Win32::Security::{
        EqualSid, IsValidSid, WinCapabilityInternetClientSid,
        WinCapabilityPrivateNetworkClientServerSid,
    };

    #[test]
    fn app_container_capability_is_exactly_internet_client() {
        let kinds = app_container_capability_kinds();
        assert_eq!(kinds, [WinCapabilityInternetClientSid]);
        assert!(!kinds.contains(&WinCapabilityPrivateNetworkClientServerSid));
        let sid = well_known_sid(kinds[0]).expect("internet capability SID");
        let capabilities = app_container_capabilities(&sid);
        assert_eq!(capabilities.len(), 1);
        assert_eq!(capabilities[0].Attributes, SE_GROUP_ENABLED);
        assert_ne!(unsafe { IsValidSid(capabilities[0].Sid) }, 0);
        assert_ne!(
            unsafe { EqualSid(capabilities[0].Sid, sid.as_ptr().cast_mut().cast()) },
            0
        );
        let private = well_known_sid(WinCapabilityPrivateNetworkClientServerSid)
            .expect("private-network capability SID");
        assert_eq!(
            unsafe { EqualSid(capabilities[0].Sid, private.as_ptr().cast_mut().cast()) },
            0
        );
    }

    #[test]
    fn rollback_policy_does_not_claim_job_or_appcontainer() {
        assert_ne!(ProcessSandbox::Unrestricted, ProcessSandbox::JobRestricted);
        assert_ne!(
            ProcessSandbox::Unrestricted,
            ProcessSandbox::AppContainerInternetOnly
        );
    }

    #[test]
    fn job_limits_match_the_process_sandbox_policy() {
        let restricted = JobObject::new_for_policy(ProcessSandbox::JobRestricted)
            .expect("create restricted Job Object");
        assert!(restricted
            .limits_enabled(ProcessSandbox::JobRestricted)
            .expect("query restricted Job limits"));

        let unrestricted = JobObject::new_for_policy(ProcessSandbox::Unrestricted)
            .expect("create rollback Job Object");
        assert!(unrestricted
            .limits_enabled(ProcessSandbox::Unrestricted)
            .expect("query rollback Job limits"));
    }
}
