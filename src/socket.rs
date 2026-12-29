//! A blocking Bluetooth RFCOMM socket straight on Winsock.

use std::io;

type Handle = usize;
const INVALID: Handle = !0;
const AF_BTH: i32 = 32;
const SOCK_STREAM: i32 = 1;
const BTHPROTO_RFCOMM: i32 = 3;

#[repr(C, packed)]
struct SockaddrBth {
    family: u16,
    address: u64,
    service: [u8; 16],
    port: u32,
}

#[link(name = "ws2_32")]
extern "system" {
    fn WSAStartup(version: u16, data: *mut u64) -> i32;
    fn WSAGetLastError() -> i32;
    fn socket(family: i32, kind: i32, protocol: i32) -> Handle;
    fn connect(s: Handle, address: *const SockaddrBth, len: i32) -> i32;
    fn send(s: Handle, buf: *const u8, len: i32, flags: i32) -> i32;
    fn recv(s: Handle, buf: *mut u8, len: i32, flags: i32) -> i32;
    fn shutdown(s: Handle, how: i32) -> i32;
    fn setsockopt(s: Handle, level: i32, name: i32, value: *const u32, len: i32) -> i32;
    fn closesocket(s: Handle) -> i32;
}

fn last_error() -> io::Error {
    // SAFETY: no arguments, reads the calling thread's error slot.
    io::Error::from_raw_os_error(unsafe { WSAGetLastError() })
}

pub struct Rfcomm(Handle);

impl Rfcomm {
    /// `service` is the UUID in Windows GUID byte order; Windows looks up the channel.
    pub fn connect(address: u64, service: [u8; 16]) -> io::Result<Self> {
        static STARTED: std::sync::Once = std::sync::Once::new();
        STARTED.call_once(|| {
            let mut data = [0u64; 64]; // larger than WSADATA, and aligned for it
            // SAFETY: `data` outlives the call and is big enough.
            unsafe { WSAStartup(0x0202, data.as_mut_ptr()) };
        });
        // SAFETY: plain constants.
        let handle = unsafe { socket(AF_BTH, SOCK_STREAM, BTHPROTO_RFCOMM) };
        if handle == INVALID {
            return Err(last_error());
        }
        let this = Self(handle);
        let sa = SockaddrBth { family: AF_BTH as u16, address, service, port: 0 };
        // SAFETY: `sa` is a valid SOCKADDR_BTH of the length passed.
        if unsafe { connect(handle, &sa, size_of::<SockaddrBth>() as i32) } != 0 {
            return Err(last_error());
        }
        Ok(this)
    }

    pub fn send_all(&self, mut buf: &[u8]) -> io::Result<()> {
        while !buf.is_empty() {
            // SAFETY: pointer and length describe `buf`.
            let n = unsafe { send(self.0, buf.as_ptr(), buf.len() as i32, 0) };
            if n <= 0 {
                return Err(last_error());
            }
            buf = &buf[n as usize..];
        }
        Ok(())
    }

    /// Sleeps in the kernel until data arrives. Zero means the Buds hung up.
    pub fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
        // SAFETY: pointer and length describe `buf`.
        let n = unsafe { recv(self.0, buf.as_mut_ptr(), buf.len() as i32, 0) };
        usize::try_from(n).map_err(|_| last_error())
    }

    /// How long `recv` may block; zero means for ever.
    pub fn set_read_timeout(&self, millis: u32) {
        // SAFETY: SOL_SOCKET/SO_RCVTIMEO takes a DWORD, and we pass one.
        unsafe { setsockopt(self.0, 0xFFFF, 0x1006, &millis, 4) };
    }

    /// Unblocks a `recv` on another thread.
    pub fn close(&self) {
        // SAFETY: the handle stays owned until drop.
        unsafe { shutdown(self.0, 2) };
    }
}

impl Drop for Rfcomm {
    fn drop(&mut self) {
        // SAFETY: we own the handle and nothing uses it after this.
        unsafe { closesocket(self.0) };
    }
}
