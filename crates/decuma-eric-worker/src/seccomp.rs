//! What Landlock's rule on TCP ports does not see: a stream of another protocol (MPTCP falls back to TCP),
//! TCP Fast Open (a connection without `connect`), and a ring that makes sockets past a filter. Sockets are
//! local, netlink (the resolver), TCP and UDP only.

use libc::{BPF_ABS, BPF_ALU, BPF_AND, BPF_JEQ, BPF_JGE, BPF_JMP, BPF_JSET, BPF_K, BPF_LD, BPF_RET, BPF_W};
use libc::{sock_filter, sock_fprog};

#[cfg(target_arch = "x86_64")]
const ARCH: u32 = 0xC000_003E;
#[cfg(target_arch = "aarch64")]
const ARCH: u32 = 0xC000_00B7;
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const ARCH: u32 = 0;

const REFUSE: u32 = libc::SECCOMP_RET_ERRNO | libc::EACCES as u32;

const fn op(code: u32, k: u32, jt: u8, jf: u8) -> sock_filter {
    sock_filter {
        code: code as u16,
        jt,
        jf,
        k,
    }
}
/// The word at `offset` of `struct seccomp_data`.
const fn load(offset: u32) -> sock_filter {
    op(BPF_LD | BPF_W | BPF_ABS, offset, 0, 0)
}
/// The low word of an argument.
const fn arg(n: u32) -> sock_filter {
    load(16 + 8 * n)
}
/// Skips `yes` or `no` instructions.
const fn equal(k: i64, yes: u8, no: u8) -> sock_filter {
    op(BPF_JMP | BPF_JEQ | BPF_K, k as u32, yes, no)
}
const fn fast_open(yes: u8, no: u8) -> sock_filter {
    op(BPF_JMP | BPF_JSET | BPF_K, libc::MSG_FASTOPEN as u32, yes, no)
}

const PROGRAM: [sock_filter; 31] = [
    load(4),
    equal(ARCH as i64, 0, 28),
    load(0),
    // x32 calls have other numbers.
    op(BPF_JMP | BPF_JGE | BPF_K, 0x4000_0000, 26, 0),
    equal(libc::SYS_io_uring_setup, 25, 0),
    equal(libc::SYS_sendto, 4, 0),
    equal(libc::SYS_sendmmsg, 3, 0),
    equal(libc::SYS_sendmsg, 4, 0),
    equal(libc::SYS_socket, 5, 0),
    op(BPF_RET | BPF_K, libc::SECCOMP_RET_ALLOW, 0, 0),
    // 10: the flags of sendto and sendmmsg
    arg(3),
    fast_open(18, 17),
    // 12: of sendmsg
    arg(2),
    fast_open(16, 15),
    // 14: socket(family, type, protocol)
    arg(0),
    equal(libc::AF_UNIX as i64, 13, 0),
    equal(libc::AF_NETLINK as i64, 12, 0),
    equal(libc::AF_INET as i64, 1, 0),
    equal(libc::AF_INET6 as i64, 0, 11),
    arg(1),
    op(BPF_ALU | BPF_AND | BPF_K, 0xF, 0, 0),
    equal(libc::SOCK_DGRAM as i64, 4, 0),
    equal(libc::SOCK_STREAM as i64, 0, 7),
    arg(2),
    equal(0, 4, 0),
    equal(libc::IPPROTO_TCP as i64, 3, 4),
    // 26: a datagram
    arg(2),
    equal(0, 1, 0),
    equal(libc::IPPROTO_UDP as i64, 0, 1),
    op(BPF_RET | BPF_K, libc::SECCOMP_RET_ALLOW, 0, 0),
    op(BPF_RET | BPF_K, REFUSE, 0, 0),
];

/// For this thread and every one it starts later; no new privileges were given up before.
pub fn restrict() -> bool {
    let mut program = PROGRAM;
    let p = sock_fprog {
        len: program.len() as u16,
        filter: program.as_mut_ptr(),
    };
    // SAFETY: a plain system call on a program that outlives it; the kernel copies it.
    unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &p, 0, 0) == 0 }
}
