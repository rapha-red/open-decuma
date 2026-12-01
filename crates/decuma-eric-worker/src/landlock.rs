//! What the library may reach (Landlock, Linux 5.13 and later): its own files, the programs and libraries
//! of the system with what TLS and the resolver read in /etc, and its log directory; from Linux 6.7 on over
//! TCP the port of ELSTER and that of the resolver. Nothing else of the disk is read or written, no socket is put anywhere, and no
//! process outside of this one is traced (a process of another domain never is), signalled or talked
//! to over an abstract socket (Linux 6.12 and later). So the library of one call reaches neither the
//! process that accepts the connections nor the worker of another Mandant, although all have one user.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[repr(C)]
struct Ruleset {
    fs: u64,
    net: u64,
    scoped: u64,
}

#[repr(C, packed)]
struct Beneath {
    allowed: u64,
    fd: i32,
}

#[repr(C)]
struct Port {
    allowed: u64,
    port: u64,
}

/// The whole right to bind and to connect over TCP; the first is granted for no port.
const TCP: u64 = 0b11;
const CONNECT: u64 = 0b10;
/// ELSTER, and the resolver where an answer is too long for UDP (which no version restricts).
const PORTS: [u64; 2] = [443, 53];

/// Of /etc: the resolver, the trusted certificates, the loader, the time zone.
const ETC: [&str; 15] = [
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/host.conf",
    "/etc/gai.conf",
    "/etc/services",
    "/etc/protocols",
    "/etc/ssl/certs",
    "/etc/ssl/openssl.cnf",
    "/etc/pki/tls/certs",
    "/etc/pki/tls/cert.pem",
    "/etc/pki/ca-trust",
    "/etc/ld.so.cache",
    "/etc/ld.so.preload",
    "/etc/localtime",
];

const EXECUTE: u64 = 1;
const WRITE: u64 = 1 << 1;
const READ: u64 = 1 << 2;
const LIST: u64 = 1 << 3;
const REMOVE_DIR: u64 = 1 << 4;
/// Every right of the first version: thirteen; later ones added REFER, TRUNCATE and IOCTL_DEV.
const RIGHTS: [u64; 5] = [13, 14, 15, 15, 16];
const PER_FILE: u64 = EXECUTE | WRITE | READ | 1 << 14;

/// The version of Landlock this kernel offers; none: 0.
pub fn version() -> usize {
    // SAFETY: asks for the version only.
    let v = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<Ruleset>(),
            0usize,
            1u32,
        )
    };
    usize::try_from(v).unwrap_or(0)
}

/// Confines this thread and every one it starts later; call it before any other thread exists. `home`
/// is read, `log` is ours, of `tmp` empty directories may be removed (our own at the end).
pub fn restrict(home: &Path, log: &Path, tmp: &Path) -> bool {
    let version = version();
    if version == 0 {
        return false;
    }
    let all = (1u64 << RIGHTS[version.min(5) - 1]) - 1;
    let attr = Ruleset {
        fs: all,
        net: if version >= 4 { TCP } else { 0 },
        scoped: if version >= 6 { 0b11 } else { 0 },
    };
    let size = match version {
        1..=3 => 8usize,
        4 | 5 => 16,
        _ => 24,
    };
    // SAFETY: a ruleset of the size this version knows.
    let set = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &attr, size, 0u32) } as i32;
    if set < 0 {
        return false;
    }
    let read = EXECUTE | READ | LIST;
    let mut paths = vec![(home, read), (log, all & !EXECUTE), (tmp, REMOVE_DIR)];
    for p in ["/usr", "/lib", "/lib64", "/sys/devices/system/cpu", "/proc/self"] {
        paths.push((Path::new(p), read));
    }
    // A link is followed: what is allowed is the file behind it.
    paths.extend(ETC.map(|p| (Path::new(p), READ | LIST)));
    for p in ["/dev/null", "/dev/urandom", "/dev/random"] {
        paths.push((Path::new(p), READ | WRITE));
    }
    let added = paths.into_iter().all(|(p, rights)| {
        let Ok(c) = CString::new(p.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: a NUL-terminated path.
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if fd < 0 {
            // Not on this system: nothing to allow.
            return true;
        }
        let rights = if p.is_dir() { rights } else { rights & PER_FILE };
        let b = Beneath {
            allowed: rights & all,
            fd,
        };
        // SAFETY: an open path and a rule of type 1 (beneath a path).
        let ok = unsafe { libc::syscall(libc::SYS_landlock_add_rule, set, 1, &b, 0u32) } == 0;
        // SAFETY: our own descriptor.
        unsafe { libc::close(fd) };
        ok
    });
    let added = added
        && (version < 4
            || PORTS.iter().all(|&port| {
                let p = Port { allowed: CONNECT, port };
                // SAFETY: a rule of type 2 (a port).
                unsafe { libc::syscall(libc::SYS_landlock_add_rule, set, 2, &p, 0u32) == 0 }
            }));
    // SAFETY: our own ruleset; no new privileges were given up before (confine).
    let done = added && unsafe { libc::syscall(libc::SYS_landlock_restrict_self, set, 0u32) } == 0;
    // SAFETY: our own descriptor.
    unsafe { libc::close(set) };
    done
}
