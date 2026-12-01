//! Caps how much memory this process may use, for children that run untrusted parsers.

/// Keeps this process under BYTES of memory, ending it past that where the system cannot refuse
/// the allocation itself. Linux limits its data segment instead, in the caller.
pub fn limit(bytes: u64) -> std::io::Result<()> {
    #[cfg(windows)]
    return windows(bytes);

    #[cfg(target_os = "macos")]
    return macos(bytes);

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = bytes;
        Ok(())
    }
}

/// Puts this process in a job of its own whose memory limit Windows enforces on every
/// allocation; the job lives as long as the process.
#[cfg(windows)]
fn windows(bytes: u64) -> std::io::Result<()> {
    use windows_sys::Win32::System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::GetCurrentProcess,
    };

    // SAFETY: null attributes and name ask for a new unnamed job, kept open on purpose.
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };

    if job.is_null() {
        return Err(std::io::Error::last_os_error());
    }

    // SAFETY: the structure is plain C data, zero-initialized and filled below.
    let mut limits = unsafe { std::mem::zeroed::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() };

    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
    limits.ProcessMemoryLimit = usize::try_from(bytes).unwrap_or(usize::MAX);

    // SAFETY: JOB is valid and LIMITS lives for the call, which only reads it.
    let configured = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };

    // SAFETY: JOB is valid and the pseudo handle names this process.
    if configured == 0 || unsafe { AssignProcessToJobObject(job, GetCurrentProcess()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }

    Ok(())
}

/// Watches this process's peak memory and ends it past BYTES, since macOS does not enforce
/// the data or address-space limits other systems refuse allocations with.
#[cfg(target_os = "macos")]
fn macos(bytes: u64) -> std::io::Result<()> {
    std::thread::Builder::new().name("memory-limit".into()).spawn(move || {
        loop {
            // SAFETY: the structure is plain C data that getrusage fills.
            let mut usage = unsafe { std::mem::zeroed::<libc::rusage>() };

            // SAFETY: USAGE is valid for the call.
            let read = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } == 0;

            // macOS reports the peak resident size in bytes.
            if read && u64::try_from(usage.ru_maxrss).unwrap_or(0) > bytes {
                std::process::exit(1);
            }

            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    })?;

    Ok(())
}
