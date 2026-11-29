pub const AUDIT_ARCH: u32 = 0xc000_003e;

/// The x32 numbers of `socket`, which pass the architecture check on x86_64.
pub const COMPAT_SOCKET: [u32; 1] = [0x4000_0000 + libc::SYS_socket as u32];

pub const COMPAT_SYSCALLS: [u32; 2] =
    [0x4000_0000 + libc::SYS_setsid as u32, 0x4000_0000 + libc::SYS_setpgid as u32];
