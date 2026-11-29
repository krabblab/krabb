#![deny(unsafe_op_in_unsafe_fn)]

use std::io;

#[cfg(target_os = "linux")]
use std::{os::unix::process::CommandExt, process::Command};

#[cfg(target_arch = "x86_64")]
#[path = "linux/x86_64.rs"]
mod arch;
#[cfg(target_arch = "aarch64")]
#[path = "linux/aarch64.rs"]
mod arch;
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
#[path = "linux/other.rs"]
mod arch;

/// Keeps the command and its descendants from gaining privileges through sudo or any other
/// setuid program.
#[cfg(target_os = "linux")]
pub fn forbid_privileges(command: &mut Command) -> &mut Command {
    // SAFETY: prctl is async-signal-safe and the callback accesses no shared state.
    unsafe {
        command.pre_exec(|| {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }

            Ok(())
        })
    }
}

/// Prevents the command and its descendants from leaving their process group.
#[cfg(target_os = "linux")]
pub fn restrict_process_group(command: &mut Command) -> &mut Command {
    // SAFETY: The callback only uses async-signal-safe syscalls and does not
    // access memory shared with other threads after fork.
    unsafe { command.pre_exec(restrict_process_group_in_child) }
}

#[cfg(target_os = "linux")]
fn restrict_process_group_in_child() -> io::Result<()> {
    let (mut filter, length) = process_group_filter();

    let mut program = libc::sock_fprog { len: length as u16, filter: filter.as_mut_ptr() };

    // SAFETY: The filter pointer remains valid through prctl and the syscall
    // copies the filter before returning.
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: program points to a valid sock_fprog with a live filter array.
    if unsafe {
        libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER,
            &mut program as *mut libc::sock_fprog,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }

    Ok(())
}

#[cfg(target_os = "linux")]
fn process_group_filter() -> ([libc::sock_filter; 13], usize) {
    let allow = libc::sock_filter {
        code: (libc::BPF_RET | libc::BPF_K) as u16,
        jt: 0,
        jf: 0,
        k: libc::SECCOMP_RET_ALLOW,
    };

    let mut filter = [allow; 13];

    filter[0] = libc::sock_filter {
        code: (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16,
        jt: 0,
        jf: 0,
        k: 4,
    };

    filter[1] = libc::sock_filter {
        code: (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16,
        jt: 1,
        jf: 0,
        k: arch::AUDIT_ARCH,
    };

    filter[2] = libc::sock_filter {
        code: (libc::BPF_RET | libc::BPF_K) as u16,
        jt: 0,
        jf: 0,
        k: libc::SECCOMP_RET_KILL_PROCESS,
    };

    filter[3] = libc::sock_filter {
        code: (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16,
        jt: 0,
        jf: 0,
        k: 0,
    };

    let errno = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;
    let mut length = 4;

    for syscall in
        [libc::SYS_setsid as u32, libc::SYS_setpgid as u32].into_iter().chain(arch::COMPAT_SYSCALLS)
    {
        filter[length] = libc::sock_filter {
            code: (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16,
            jt: 0,
            jf: 1,
            k: syscall,
        };

        filter[length + 1] = libc::sock_filter {
            code: (libc::BPF_RET | libc::BPF_K) as u16,
            jt: 0,
            jf: 0,
            k: errno,
        };

        length += 2;
    }

    filter[length] = allow;

    length += 1;

    (filter, length)
}

/// The longest sandbox filter `sandbox_filter` builds.
#[cfg(target_os = "linux")]
const SANDBOX_FILTER: usize = 24;

/// A seccomp filter for confined commands. It refuses new Unix sockets with `EACCES`, so a
/// command cannot ask a process outside its sandbox, such as a session bus, an SSH or GnuPG
/// agent, or a container runtime, to act for it, and io_uring, which opens sockets without the
/// `socket` call. It also refuses the terminal ioctls that type into another program's input,
/// and on x86_64 every x32 call, which nothing confined needs. Anonymous socket pairs still work.
#[cfg(target_os = "linux")]
pub(crate) fn sandbox_filter() -> ([libc::sock_filter; SANDBOX_FILTER], usize) {
    const TIOCLINUX: u32 = 0x541c;

    let load = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
    let ret = (libc::BPF_RET | libc::BPF_K) as u16;
    let equal = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
    let above = (libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K) as u16;

    let allow = libc::sock_filter { code: ret, jt: 0, jf: 0, k: libc::SECCOMP_RET_ALLOW };
    let refuse = |errno: i32| libc::sock_filter {
        code: ret,
        jt: 0,
        jf: 0,
        k: libc::SECCOMP_RET_ERRNO | errno as u32,
    };

    let little = cfg!(target_endian = "little");
    let first = if little { 16 } else { 20 };

    let second = if little { 24 } else { 28 };

    let mut filter = [allow; SANDBOX_FILTER];
    let mut length = 0;

    let mut push = |code: u16, jt: u8, jf: u8, k: u32| {
        filter[length] = libc::sock_filter { code, jt, jf, k };
        length += 1;
    };

    push(load, 0, 0, 4);
    push(equal, 1, 0, arch::AUDIT_ARCH);
    push(ret, 0, 0, libc::SECCOMP_RET_KILL_PROCESS);
    push(load, 0, 0, 0);

    if cfg!(target_arch = "x86_64") {
        push(above, 0, 1, 0x4000_0000);
        push(refuse(libc::ENOSYS).code, 0, 0, refuse(libc::ENOSYS).k);
    }

    for call in [libc::SYS_io_uring_setup, libc::SYS_io_uring_enter, libc::SYS_io_uring_register] {
        push(equal, 0, 1, call as u32);
        push(refuse(libc::ENOSYS).code, 0, 0, refuse(libc::ENOSYS).k);
    }

    push(equal, 0, 4, libc::SYS_socket as u32);
    push(load, 0, 0, first);
    push(equal, 0, 1, libc::AF_UNIX as u32);
    push(refuse(libc::EACCES).code, 0, 0, refuse(libc::EACCES).k);
    push(ret, 0, 0, libc::SECCOMP_RET_ALLOW);

    push(equal, 0, 5, libc::SYS_ioctl as u32);
    push(load, 0, 0, second);
    push(equal, 1, 0, libc::TIOCSTI as u32);
    push(equal, 0, 1, TIOCLINUX);
    push(refuse(libc::EPERM).code, 0, 0, refuse(libc::EPERM).k);
    push(ret, 0, 0, libc::SECCOMP_RET_ALLOW);

    push(ret, 0, 0, libc::SECCOMP_RET_ALLOW);

    (filter, length)
}

/// Drops every capability, so a confined command cannot load kernel modules or use raw sockets
/// with rights the daemon was given. As root it also empties the bounding set and locks root's
/// automatic capabilities out across exec; a capability it holds but cannot drop fails the
/// command rather than running it with that right.
#[cfg(target_os = "linux")]
pub(crate) fn drop_capabilities() -> io::Result<()> {
    const NOROOT: libc::c_int = 0x1 | 0x2;
    const NO_AMBIENT: libc::c_int = 0x40 | 0x80;
    const VERSION: u32 = 0x2008_0522;

    #[repr(C)]
    struct Header {
        version: u32,
        pid: libc::c_int,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Data {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }

    // SAFETY: geteuid takes no arguments and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        let mut bounded = false;

        for capability in 0..64 {
            // SAFETY: prctl takes only integers; an unknown capability reads as absent.
            if unsafe { libc::prctl(libc::PR_CAPBSET_READ, capability, 0, 0, 0) } != 1 {
                continue;
            }

            bounded = true;

            // SAFETY: prctl takes only integers here.
            if unsafe { libc::prctl(libc::PR_CAPBSET_DROP, capability, 0, 0, 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }

        // SAFETY: prctl takes only integers here.
        let current = unsafe { libc::prctl(libc::PR_GET_SECUREBITS, 0, 0, 0, 0) };

        if current < 0 {
            return Err(io::Error::last_os_error());
        }

        let wanted = current | NOROOT | NO_AMBIENT;

        // SAFETY: prctl takes only integers here.
        if bounded
            && wanted != current
            && unsafe { libc::prctl(libc::PR_SET_SECUREBITS, wanted, 0, 0, 0) } != 0
        {
            return Err(io::Error::last_os_error());
        }
    }

    let clear = libc::PR_CAP_AMBIENT_CLEAR_ALL as libc::c_ulong;

    // SAFETY: prctl takes only integers here.
    if unsafe { libc::prctl(libc::PR_CAP_AMBIENT, clear, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }

    let mut header = Header { version: VERSION, pid: 0 };
    let data = [Data { effective: 0, permitted: 0, inheritable: 0 }; 2];

    // SAFETY: header and data are valid capability structures for the duration of the call.
    if unsafe { libc::syscall(libc::SYS_capset, &mut header as *mut Header, data.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(())
}

/// Installs FILTER on the calling thread; it must already have no-new-privileges.
#[cfg(target_os = "linux")]
pub(crate) fn install(filter: &mut [libc::sock_filter]) -> io::Result<()> {
    let mut program = libc::sock_fprog { len: filter.len() as u16, filter: filter.as_mut_ptr() };

    // SAFETY: program points to a valid sock_fprog with a live filter array.
    if unsafe {
        libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER,
            &mut program as *mut libc::sock_fprog,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }

    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{process_group_filter, restrict_process_group, restrict_process_group_in_child};
    use std::{io, os::unix::process::CommandExt, process::Command};

    #[test]
    fn blocks_process_group_syscalls() {
        let mut command = Command::new("/bin/true");

        restrict_process_group(&mut command);

        // SAFETY: This callback only makes syscalls and reads errno after fork.
        unsafe {
            command.pre_exec(|| {
                #[cfg(target_arch = "x86_64")]
                let numbers = [
                    libc::SYS_setsid as libc::c_long,
                    libc::SYS_setpgid as libc::c_long,
                    0x4000_0000 + libc::SYS_setsid as libc::c_long,
                    0x4000_0000 + libc::SYS_setpgid as libc::c_long,
                ];

                #[cfg(not(target_arch = "x86_64"))]
                let numbers = [libc::SYS_setsid as libc::c_long, libc::SYS_setpgid as libc::c_long];

                for number in numbers {
                    let result = libc::syscall(number, 0, 0);

                    let error = *libc::__errno_location();

                    if result != -1 || error != libc::EPERM {
                        return Err(io::Error::from_raw_os_error(libc::EACCES));
                    }
                }

                Ok(())
            });
        }

        assert!(command.status().expect("spawn command").success());
    }

    #[test]
    fn a_sandboxed_thread_has_no_capabilities_and_no_way_to_reach_outside() {
        // Filters and capabilities belong to the thread, so a thread of its own keeps the rest of
        // the test process untouched.
        let outcome = std::thread::spawn(|| {
            super::drop_capabilities().expect("drop capabilities");

            // SAFETY: prctl with PR_SET_NO_NEW_PRIVS takes no pointers.
            let locked = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };

            assert_eq!(locked, 0);

            let (mut filter, length) = super::sandbox_filter();

            super::install(&mut filter[..length]).expect("install the sandbox filter");

            let refused = |result: libc::c_long| {
                // SAFETY: errno is thread-local and valid right after the syscall returns.
                (result, unsafe { *libc::__errno_location() })
            };

            // SAFETY: These calls take only integers and are refused by the filter.
            let unix = refused(unsafe {
                libc::syscall(libc::SYS_socket, libc::AF_UNIX, libc::SOCK_STREAM, 0)
            });

            // SAFETY: A null parameter block is never read, since the filter refuses the call.
            let uring = refused(unsafe {
                libc::syscall(libc::SYS_io_uring_setup, 1, std::ptr::null_mut::<libc::c_void>())
            });

            // SAFETY: The terminal ioctl is refused before it reads its argument.
            let typed = refused(unsafe {
                libc::syscall(libc::SYS_ioctl, 0, libc::TIOCSTI, std::ptr::null::<u8>())
            });

            // SAFETY: An IP socket is allowed, and the descriptor is owned and closed below.
            let ip = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };

            let open = ip >= 0;

            // SAFETY: A non-negative ip is a descriptor this thread just opened and owns alone.
            drop(open.then(|| unsafe {
                <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(ip)
            }));

            (unix, uring, typed, open)
        })
        .join()
        .unwrap();

        let (unix, uring, typed, ip) = outcome;

        assert_eq!(unix, (-1, libc::EACCES));
        assert_eq!(uring, (-1, libc::ENOSYS));
        assert_eq!(typed, (-1, libc::EPERM));
        assert!(ip, "IP networking stays open");
    }

    #[test]
    fn the_sandbox_filter_names_every_way_to_reach_outside() {
        let (filter, length) = super::sandbox_filter();
        let values = filter[..length].iter().map(|instruction| instruction.k).collect::<Vec<_>>();

        for call in [libc::SYS_socket, libc::SYS_io_uring_setup, libc::SYS_ioctl] {
            assert!(values.contains(&(call as u32)));
        }

        assert!(values.contains(&(libc::AF_UNIX as u32)));
        assert!(values.contains(&(libc::TIOCSTI as u32)));
        assert_eq!(values[2], libc::SECCOMP_RET_KILL_PROCESS);
        assert_eq!(values[length - 1], libc::SECCOMP_RET_ALLOW);
    }

    #[test]
    fn builds_a_filter_that_rejects_process_group_changes() {
        let (filter, length) = process_group_filter();
        let instructions = &filter[..length];
        let syscalls = instructions.iter().map(|instruction| instruction.k).collect::<Vec<_>>();

        assert_eq!(instructions[2].k, libc::SECCOMP_RET_KILL_PROCESS);
        assert!(syscalls.contains(&(libc::SYS_setsid as u32)));
        assert!(syscalls.contains(&(libc::SYS_setpgid as u32)));

        for syscall in super::arch::COMPAT_SYSCALLS {
            assert!(syscalls.contains(&syscall));
        }

        assert_eq!(instructions.last().unwrap().k, libc::SECCOMP_RET_ALLOW);
    }

    #[test]
    fn installs_filter_and_denies_group_changes_on_current_thread() {
        restrict_process_group_in_child().expect("install process group filter");

        #[cfg(target_arch = "x86_64")]
        let numbers = [
            libc::SYS_setsid as libc::c_long,
            libc::SYS_setpgid as libc::c_long,
            0x4000_0000 + libc::SYS_setsid as libc::c_long,
            0x4000_0000 + libc::SYS_setpgid as libc::c_long,
        ];

        #[cfg(not(target_arch = "x86_64"))]
        let numbers = [libc::SYS_setsid as libc::c_long, libc::SYS_setpgid as libc::c_long];

        for number in numbers {
            // SAFETY: These syscalls are intentionally denied by the installed filter.
            let result = unsafe { libc::syscall(number, 0, 0) };

            // SAFETY: errno is thread-local and valid immediately after syscall returns.
            let error = unsafe { *libc::__errno_location() };

            assert_eq!(result, -1);
            assert_eq!(error, libc::EPERM);
        }
    }
}
