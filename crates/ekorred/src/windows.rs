//! What only the Windows service needs: the service manager, the access list of the pipe, the user
//! behind a connection, and DPAPI.

#![allow(unsafe_code)]

use std::{
    ffi::{OsStr, OsString, c_void},
    fmt::Write,
    io,
    os::windows::ffi::OsStrExt,
    ptr, slice,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use ekorre_net::{System, UserId, platform_tls};
use interprocess::os::windows::security_descriptor::{
    AsSecurityDescriptorExt as _, BorrowedSecurityDescriptor, SecurityDescriptor,
};
use tokio::sync::mpsc;
use windows_service::{
    define_windows_service,
    service::{
        PowerEventParam, ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState,
        ServiceStatus, ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
        GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
};
use zeroize::Zeroizing;

use crate::start::{self, Options};

const SERVICE_NAME: &str = "Ekorre";

/// The service manager calls a plain function, so the options wait here.
static OPTIONS: Mutex<Option<Options>> = Mutex::new(None);

define_windows_service!(service_entry, service_main);

/// Runs until the service manager stops the service.
pub fn run_service(options: Options) -> windows_service::Result<()> {
    *OPTIONS.lock().unwrap_or_else(PoisonError::into_inner) = Some(options);
    service_dispatcher::start(SERVICE_NAME, service_entry)
}

fn service_main(_: Vec<OsString>) {
    if let Err(error) = serve() {
        tracing::error!(%error, "the service stopped");
    }
}

enum Control {
    Stop,
    Woke,
}

fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let options = OPTIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .ok_or("the service started twice")?;
    let (controls, mut received) = mpsc::unbounded_channel();
    let handler = move |control| {
        let control = match control {
            ServiceControl::Interrogate => return ServiceControlHandlerResult::NoError,
            ServiceControl::Stop | ServiceControl::Shutdown => Control::Stop,
            ServiceControl::PowerEvent(PowerEventParam::ResumeAutomatic) => Control::Woke,
            ServiceControl::PowerEvent(_) => return ServiceControlHandlerResult::NoError,
            _ => return ServiceControlHandlerResult::NotImplemented,
        };
        // Fails when the daemon already stopped.
        let _ = controls.send(control);
        ServiceControlHandlerResult::NoError
    };
    let status = service_control_handler::register(SERVICE_NAME, handler)?;
    let report = |state, exit_code| {
        status.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: ServiceControlAccept::STOP
                | ServiceControlAccept::SHUTDOWN
                | ServiceControlAccept::POWER_EVENT,
            exit_code: ServiceExitCode::Win32(exit_code),
            checkpoint: 0,
            wait_hint: Duration::from_secs(10),
            process_id: None,
        })
    };
    report(ServiceState::StartPending, 0)?;
    let result = tokio::runtime::Runtime::new()?.block_on(async {
        let platform = Arc::new(System::new(&options.state_dir)?);
        let woken = Arc::clone(&platform);
        let stop = async move {
            while let Some(Control::Woke) = received.recv().await {
                woken.woke();
            }
        };
        let ready = || drop(report(ServiceState::Running, 0));
        start::run(options, platform, platform_tls()?, ready, stop).await?;
        Ok(())
    });
    // Another code than 0 makes the service manager start the service again.
    report(ServiceState::Stopped, u32::from(result.is_err()))?;
    result
}

/// SYSTEM and administrators, plus the listed users. Nobody else can open the pipe.
pub(crate) fn pipe_access(users: &[UserId]) -> io::Result<SecurityDescriptor> {
    let mut access = "D:P(A;;GA;;;SY)(A;;GA;;;BA)".to_owned();
    for user in users {
        if !ekorre_net::is_valid_windows_sid(user) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Windows user SID in access list",
            ));
        }
        write!(access, "(A;;GRGW;;;{user})").expect("a string takes any text");
    }
    let access = wide(&access);
    let mut descriptor = ptr::null_mut();
    // SAFETY: `access` ends with a zero, and the call writes one pointer into `descriptor`.
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            access.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    };
    check(converted)?;
    // SAFETY: the call above made a valid descriptor, which lives until `LocalFree`. The copy owns
    // its contents.
    let copy = unsafe { BorrowedSecurityDescriptor::from_ptr(descriptor).to_owned_sd() };
    // SAFETY: the pointer came from the conversion, which asks for this, and is freed once.
    unsafe { LocalFree(descriptor.cast()) };
    copy
}

/// The SID of the user who runs a process.
pub(crate) fn user_of(process: u32) -> io::Result<UserId> {
    // SAFETY: the call takes no pointers. A null handle is the error, and `Handle` checks for it.
    let process =
        Handle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) })?;
    let mut token = ptr::null_mut();
    // SAFETY: `process` is open, and the call writes one handle into `token`.
    check(unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) })?;
    let token = Handle::new(token)?;
    // A SID has at most 68 bytes. `u64` gives the struct in front of it its alignment.
    let mut buffer = [0_u64; 32];
    let mut length = 0;
    // SAFETY: `token` is open, and the call writes at most the size of `buffer` into it.
    check(unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut length,
        )
    })?;
    // SAFETY: on success the buffer starts with a `TOKEN_USER`, whose SID also lies in the buffer.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut text = ptr::null_mut();
    // SAFETY: `sid` is valid while `buffer` is, and the call writes one pointer into `text`.
    check(unsafe { ConvertSidToStringSidW(sid, &mut text) })?;
    // SAFETY: the call made a text that ends with a zero and lives until `LocalFree`, which frees
    // it once after the copy.
    unsafe {
        let length = (0..).take_while(|at| *text.add(*at) != 0).count();
        let copy = String::from_utf16_lossy(slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        Ok(copy)
    }
}

/// Encrypts for the account of the service.
pub(crate) fn seal(text: Zeroizing<Vec<u8>>) -> io::Result<Zeroizing<Vec<u8>>> {
    let input = blob(&text);
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points into `text`, which outlives the call. The optional arguments are null,
    // and the call writes one blob into `output`. Services in session 0 pass
    // `CRYPTPROTECT_UI_FORBIDDEN` so DPAPI never attempts to open a desktop prompt.
    check(unsafe {
        CryptProtectData(
            &input,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    })?;
    Ok(take(output))
}

pub(crate) fn unseal(sealed: Zeroizing<Vec<u8>>) -> io::Result<Zeroizing<Vec<u8>>> {
    let input = blob(&sealed);
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as in `seal`.
    check(unsafe {
        CryptUnprotectData(
            &input,
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    })?;
    Ok(take(output))
}

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len()).expect("the password file is small"),
        pbData: bytes.as_ptr().cast_mut(),
    }
}

/// Copies a blob that DPAPI made, wipes the original and frees it.
fn take(output: CRYPT_INTEGER_BLOB) -> Zeroizing<Vec<u8>> {
    // SAFETY: on success DPAPI returns `cbData` bytes at `pbData`, which belong to the caller until
    // `LocalFree`. Nothing uses the pointer after that.
    unsafe {
        let bytes = slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let copy = Zeroizing::new(bytes.to_vec());
        zeroize::Zeroize::zeroize(bytes);
        LocalFree(output.pbData.cast::<c_void>());
        copy
    }
}

struct Handle(HANDLE);

impl Handle {
    fn new(handle: HANDLE) -> io::Result<Self> {
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: `new` checked the handle, and this struct is its only owner.
        unsafe { CloseHandle(self.0) };
    }
}

fn check(succeeded: windows_sys::core::BOOL) -> io::Result<()> {
    if succeeded == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain([0]).collect()
}
