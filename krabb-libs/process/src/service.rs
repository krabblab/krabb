use std::{io, sync::Mutex, sync::OnceLock};

use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::{Registry::*, Services::*},
};

static MAIN: OnceLock<fn()> = OnceLock::new();
static SERVICE: OnceLock<Service> = OnceLock::new();

pub struct Service {
    handle: usize,
    status: Mutex<SERVICE_STATUS>,
    stop: Box<dyn Fn() + Send + Sync>,
}

pub fn dispatch(name: &str, main: fn()) -> io::Result<()> {
    MAIN.set(main).map_err(|_| io::Error::other("Service dispatcher already started."))?;

    let mut name = wide(name)?;

    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(entry) },
        SERVICE_TABLE_ENTRYW::default(),
    ];

    // SAFETY: The terminated table and service name remain alive until dispatch returns.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(())
}

unsafe extern "system" fn entry(_: u32, _: *mut *mut u16) {
    if let Some(main) = MAIN.get() {
        main();
    }
}

impl Service {
    pub fn register(
        name: &str,
        stop: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<&'static Self> {
        let name = wide(name)?;

        // SAFETY: The name is terminated and the callback uses only process-lifetime state.
        let handle = unsafe {
            RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), std::ptr::null())
        };

        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }

        SERVICE
            .set(Self {
                handle: handle as usize,
                status: Mutex::new(status(SERVICE_START_PENDING, 0)),
                stop: Box::new(stop),
            })
            .map_err(|_| io::Error::other("Service handler already registered."))?;
        let service = SERVICE.get().ok_or_else(|| io::Error::other("Service is unavailable."))?;
        service.report(None, 0)?;

        Ok(service)
    }

    pub fn running(&self) -> io::Result<()> {
        self.report(Some(SERVICE_RUNNING), 0)
    }

    pub fn stopped(&self, failed: bool) -> io::Result<()> {
        self.report(Some(SERVICE_STOPPED), u32::from(failed))
    }

    pub fn heartbeat(&self) -> io::Result<()> {
        self.report(None, 0)
    }

    fn report(&self, next: Option<u32>, exit: u32) -> io::Result<()> {
        let mut current =
            self.status.lock().map_err(|_| io::Error::other("Service lock failed."))?;

        if current.dwCurrentState == SERVICE_STOPPED
            || (current.dwCurrentState == SERVICE_STOP_PENDING && next == Some(SERVICE_RUNNING))
        {
            return Ok(());
        }

        if let Some(next) = next {
            *current = status(next, exit);
        } else if matches!(current.dwCurrentState, SERVICE_START_PENDING | SERVICE_STOP_PENDING) {
            current.dwCheckPoint = current.dwCheckPoint.saturating_add(1);
        }

        // SAFETY: SCM issued this status handle; the initialized status is locked for this call.
        if unsafe { SetServiceStatus(self.handle as _, &*current) } == 0 {
            return Err(io::Error::last_os_error());
        }

        Ok(())
    }
}

unsafe extern "system" fn control(
    event: u32,
    _: u32,
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) -> u32 {
    let Some(service) = SERVICE.get() else {
        return 0;
    };

    match event {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            let _ = service.report(Some(SERVICE_STOP_PENDING), 0);
            (service.stop)();
            0
        }

        SERVICE_CONTROL_INTERROGATE => 0,
        _ => windows_sys::Win32::Foundation::ERROR_CALL_NOT_IMPLEMENTED,
    }
}

/// How a service is registered, as Windows stores it.
pub struct Registration {
    pub command: String,
    pub start: u32,
    /// Its own environment variables, each as `NAME=value`.
    pub environment: Option<Vec<String>>,
}

/// The registration of the service NAME, or nothing when it is not installed. It comes from the
/// registry, since `sc.exe` and `reg.exe` answer in the system's language and code page.
pub fn registration(name: &str) -> io::Result<Option<Registration>> {
    let key = wide(&format!(r"SYSTEM\CurrentControlSet\Services\{name}"))?;

    // Without automatic expansion, a path keeps the variables it was registered with.
    let text = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;

    let Some(command) = value(&key, "ImagePath", text)? else {
        return Ok(None);
    };

    let start = value(&key, "Start", RRF_RT_REG_DWORD)?
        .and_then(|units| Some(u32::from(*units.first()?) | u32::from(*units.get(1)?) << 16))
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "The service has no start type.")
        })?;

    let environment = value(&key, "Environment", RRF_RT_REG_MULTI_SZ)?.map(|units| strings(&units));

    Ok(Some(Registration {
        command: strings(&command).into_iter().next().unwrap_or_default(),
        start,
        environment,
    }))
}

/// Replaces the environment variables of the service NAME, each as `NAME=value`, or removes them.
/// `reg.exe` would split a value that contains `\0`, such as a folder whose name starts with 0.
pub fn set_environment(name: &str, values: Option<&[String]>) -> io::Result<()> {
    let key = wide(&format!(r"SYSTEM\CurrentControlSet\Services\{name}"))?;
    let entry = wide("Environment")?;

    let code = match values {
        Some(values) => {
            let units = joined(values)?;
            let size = u32::try_from(units.len() * 2).map_err(io::Error::other)?;

            // SAFETY: the strings end in NUL, and `size` is the length of `units` in bytes.
            unsafe {
                RegSetKeyValueW(
                    HKEY_LOCAL_MACHINE,
                    key.as_ptr(),
                    entry.as_ptr(),
                    REG_MULTI_SZ,
                    units.as_ptr().cast(),
                    size,
                )
            }
        }

        // SAFETY: the strings end in NUL.
        None => unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), entry.as_ptr()) },
    };

    match code {
        ERROR_SUCCESS => Ok(()),
        ERROR_FILE_NOT_FOUND if values.is_none() => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// VALUES as the registry stores several strings: each ends in NUL, and one more ends the list.
fn joined(values: &[String]) -> io::Result<Vec<u16>> {
    let mut units = Vec::new();

    for value in values {
        units.extend(wide(value)?);
    }

    units.push(0);

    Ok(units)
}

/// The value NAME under KEY of the local machine, as 16-bit units.
fn value(key: &[u16], name: &str, kinds: u32) -> io::Result<Option<Vec<u16>>> {
    let name = wide(name)?;
    let mut size = 0_u32;

    let read = |data: *mut core::ffi::c_void, size: &mut u32| {
        // SAFETY: the strings end in NUL, and `size` holds the bytes `data` has room for.
        unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                kinds,
                std::ptr::null_mut(),
                data,
                size,
            )
        }
    };

    match read(std::ptr::null_mut(), &mut size) {
        ERROR_SUCCESS => {}
        ERROR_FILE_NOT_FOUND => return Ok(None),
        code => return Err(io::Error::from_raw_os_error(code as i32)),
    }

    let mut units = vec![0_u16; size.div_ceil(2) as usize];

    match read(units.as_mut_ptr().cast(), &mut size) {
        ERROR_SUCCESS => {}
        code => return Err(io::Error::from_raw_os_error(code as i32)),
    }

    units.truncate(size.div_ceil(2) as usize);

    Ok(Some(units))
}

/// The strings in UNITS, which NUL ends one by one.
fn strings(units: &[u16]) -> Vec<String> {
    units
        .split(|unit| *unit == 0)
        .filter(|part| !part.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

fn status(state: u32, exit: u32) -> SERVICE_STATUS {
    let pending = matches!(state, SERVICE_START_PENDING | SERVICE_STOP_PENDING);

    SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },

        dwWin32ExitCode: exit,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: u32::from(pending),
        dwWaitHint: if pending { 10_000 } else { 0 },
    }
}

fn wide(name: &str) -> io::Result<Vec<u16>> {
    if name.contains('\0') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "A service setting contains NUL."));
    }

    Ok(name.encode_utf16().chain(Some(0)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registration_is_read_from_any_installed_service() {
        let service = registration("EventLog").unwrap().unwrap();

        assert!(service.command.to_lowercase().contains("svchost.exe"), "{}", service.command);
        assert!(service.start <= 4);
        assert!(registration("KrabbMissingService").unwrap().is_none());
    }

    #[test]
    fn a_value_with_a_backslash_and_zero_stays_whole() {
        let values = ["HOME=C:\\Users\\0x".to_owned(), "NAME=krabb".to_owned()];

        assert_eq!(strings(&joined(&values).unwrap()), values);
    }

    #[test]
    fn stored_strings_keep_every_script() {
        let units =
            "PATH=C:\\Jos\u{e9}\0NAME=\u{65e5}\u{672c}\0\0".encode_utf16().collect::<Vec<_>>();

        assert_eq!(strings(&units), ["PATH=C:\\Jos\u{e9}", "NAME=\u{65e5}\u{672c}"]);
    }

    #[test]
    fn lifecycle_status_accepts_controls_only_while_running() {
        for state in [SERVICE_START_PENDING, SERVICE_STOP_PENDING] {
            let status = status(state, 0);

            assert_eq!(status.dwControlsAccepted, 0);
            assert_eq!(status.dwCheckPoint, 1);
            assert_eq!(status.dwWaitHint, 10_000);
        }

        let running = status(SERVICE_RUNNING, 0);

        assert_eq!(running.dwControlsAccepted, SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN);
        assert_eq!(running.dwCheckPoint, 0);
        assert_eq!(running.dwWaitHint, 0);

        let stopped = status(SERVICE_STOPPED, 1);

        assert_eq!(stopped.dwControlsAccepted, 0);
        assert_eq!(stopped.dwWin32ExitCode, 1);
        assert_eq!(wide("Krabb").unwrap(), vec![75, 114, 97, 98, 98, 0]);
        assert!(wide("bad\0name").is_err());
    }
}
