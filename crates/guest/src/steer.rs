//! Sends every connection to a range of addresses to one listener, whatever its port. Listening on
//! each port instead would clash with an app that listens on, say, 443 itself.
//!
//! The kernel asks a small BPF program which socket gets a new connection (`sk_lookup`). It is short
//! enough to write out here.
use crate::sys::During;
use std::{fs::File, io, net::TcpListener, os::fd::AsRawFd};

const MAP_CREATE: i32 = 0;
const MAP_UPDATE: i32 = 2;
const PROGRAM_LOAD: i32 = 5;
const LINK_CREATE: i32 = 28;
const SOCKMAP: u32 = 15;
const SK_LOOKUP: u32 = 30;
const ATTACH_SK_LOOKUP: u32 = 36;

/// One BPF instruction: code, target and source registers, offset, constant.
const fn op(code: u8, to: u8, from: u8, offset: i16, value: i32) -> [u8; 8] {
    let (o, v) = (offset.to_le_bytes(), value.to_le_bytes());
    [code, from << 4 | to, o[0], o[1], v[0], v[1], v[2], v[3]]
}
const LOAD: u8 = 0x61;
const STORE_VALUE: u8 = 0x62;
const COPY: u8 = 0xbf;
const SET: u8 = 0xb7;
const ADD: u8 = 0x07;
const AND: u8 = 0x57;
const IF_EQUAL: u8 = 0x15;
const IF_OTHER: u8 = 0x55;
const CALL: u8 = 0x85;
const EXIT: u8 = 0x95;

fn program(map: i32, range: [u8; 2]) -> Vec<[u8; 8]> {
    vec![
        op(COPY, 6, 1, 0, 0),
        // Only TCP over IPv4, to an address that starts with `range`.
        op(LOAD, 2, 1, 8, 0),
        op(IF_OTHER, 2, 0, 19, libc::AF_INET),
        op(LOAD, 2, 1, 12, 0),
        op(IF_OTHER, 2, 0, 17, libc::IPPROTO_TCP),
        op(LOAD, 2, 1, 40, 0),
        op(AND, 2, 0, 0, 0xffff),
        op(IF_OTHER, 2, 0, 14, u16::from_le_bytes(range) as i32),
        // socket = map[0]
        op(STORE_VALUE, 10, 0, -4, 0),
        op(0x18, 1, 1, 0, map),
        op(0, 0, 0, 0, 0),
        op(COPY, 2, 10, 0, 0),
        op(ADD, 2, 0, 0, -4),
        op(CALL, 0, 0, 0, 1),
        op(IF_EQUAL, 0, 0, 8, 0),
        op(COPY, 7, 0, 0, 0),
        // sk_assign(context, socket, 0), then sk_release(socket)
        op(COPY, 1, 6, 0, 0),
        op(COPY, 2, 7, 0, 0),
        op(SET, 3, 0, 0, 0),
        op(CALL, 0, 0, 0, 124),
        op(COPY, 1, 7, 0, 0),
        op(CALL, 0, 0, 0, 86),
        op(SET, 0, 0, 0, 1),
        op(EXIT, 0, 0, 0, 0),
    ]
}
/// The kernel takes a block of numbers whose meaning depends on the call. Unused ones are zero.
fn bpf(call: i32, fields: &[(usize, u64, usize)]) -> io::Result<i32> {
    let mut block = [0u8; 128];
    for (at, value, len) in fields {
        block[*at..at + len].copy_from_slice(&value.to_le_bytes()[..*len]);
    }
    let result = unsafe { libc::syscall(libc::SYS_bpf, call, block.as_ptr(), block.len()) };
    crate::sys::check(result as i32)
}
/// `range` is the first half of the addresses, so there are 65536 of them. It lasts until the VM ends.
pub fn steer(range: [u8; 2], listener: &TcpListener) -> io::Result<()> {
    let map = bpf(
        MAP_CREATE,
        &[(0, SOCKMAP.into(), 4), (4, 4, 4), (8, 8, 4), (12, 1, 4)],
    )
    .during("making a socket map")?;
    let (key, value) = (0u32, listener.as_raw_fd() as u64);
    bpf(
        MAP_UPDATE,
        &[
            (0, map as u64, 4),
            (8, &raw const key as u64, 8),
            (16, &raw const value as u64, 8),
        ],
    )
    .during("filling the socket map")?;
    let code = program(map, range);
    let loaded = bpf(
        PROGRAM_LOAD,
        &[
            (0, SK_LOOKUP.into(), 4),
            (4, code.len() as u64, 4),
            (8, code.as_ptr() as u64, 8),
            (16, c"GPL".as_ptr() as u64, 8),
            (68, ATTACH_SK_LOOKUP.into(), 4),
        ],
    )
    .during("loading the steering program")?;
    let network = File::open("/proc/self/ns/net")?;
    // The link's number stays open, which is what keeps it in place.
    bpf(
        LINK_CREATE,
        &[
            (0, loaded as u64, 4),
            (4, network.as_raw_fd() as u64, 4),
            (8, ATTACH_SK_LOOKUP.into(), 4),
        ],
    )
    .during("attaching the steering program")?;
    Ok(())
}
