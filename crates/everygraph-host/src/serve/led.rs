// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Whom the address of a browser leads to the page: a browser has it in its arguments, which other
//! users of the computer may read, and ask for it before the browser does.

use std::fmt::Write as _;
use std::fs;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};

/// The user that Linux shows for each one that has no number in a user namespace.
const UNMAPPED: u32 = 65534;

/// Whom an address that leads to the page once leads there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Led {
    /// Whoever asks: nobody else can read it. On Windows a user without the rights of an
    /// administrator cannot read the command line of another user's process, and on macOS it is in
    /// the arguments of none ([`super::browse`]).
    Anyone,
    /// This user, as the system numbers the owner of a socket.
    User(u32),
}

impl Led {
    /// Whom the server that listens at `address` leads, where that can be known: `None` where
    /// others may read the address, and the system does not say who asks for it.
    pub(super) fn of(address: SocketAddr) -> Option<Self> {
        if cfg!(any(windows, target_os = "macos")) {
            return Some(Self::Anyone);
        }
        // Windows shows the pages of its Linux: its browser comes through a program of root.
        let system = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        if system.to_ascii_lowercase().contains("microsoft") {
            return None;
        }
        // This process, as the table of the sockets has it.
        owner(address, SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0).into()).and_then(Self::numbered)
    }

    /// The user of the number `user`, where that is of one user.
    fn numbered(user: u32) -> Option<Self> {
        (user != UNMAPPED).then_some(Self::User(user))
    }

    /// Whether it leads the other end of `stream`.
    pub(super) fn takes(self, stream: &TcpStream) -> bool {
        let Self::User(user) = self else {
            return true;
        };
        let ends = stream
            .peer_addr()
            .and_then(|at| Ok((at, stream.local_addr()?)));
        ends.is_ok_and(|(client, server)| owner(client, server) == Some(user))
    }
}

/// The user whose socket is at `at` and has `to` at its other end, both on 127.0.0.1, as Linux says
/// it in the table of its sockets; `None` where it does not, or where the socket is closed.
fn owner(at: SocketAddr, to: SocketAddr) -> Option<u32> {
    // A socket of IPv6 may have an address of IPv4 too.
    [("tcp", ""), ("tcp6", "0000000000000000FFFF0000")]
        .into_iter()
        .find_map(|(table, before)| {
            let rows = fs::read_to_string(format!("/proc/net/{table}")).ok()?;
            let ends = [at, to].map(|end| written(end, before));
            rows.lines().find_map(|row| {
                let row: Vec<&str> = row.split_ascii_whitespace().collect();
                let [_, local, remote, _, _, _, _, user, _, inode, ..] = row[..] else {
                    return None;
                };
                // One that its program closed has no inode, and root as its owner.
                let is_it = [local, remote] == ends && inode != "0";
                is_it.then(|| user.parse().ok())?
            })
        })
}

/// `end` as the table has it, after what stands `before` an address of IPv4 there: the four bytes as
/// one number of this processor, and the port.
fn written(end: SocketAddr, before: &str) -> String {
    let mut text = before.to_owned();
    if let SocketAddr::V4(end) = end {
        let address = u32::from_ne_bytes(end.ip().octets());
        let _ = write!(text, "{address:08X}:{:04X}", end.port());
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All users without a number have the same one: it says of none that he is ours.
    #[test]
    fn who_has_no_number_is_nobody() {
        assert_eq!(Led::numbered(UNMAPPED), None);
        for user in [0, 1000, UNMAPPED + 1] {
            assert_eq!(Led::numbered(user), Some(Led::User(user)));
        }
    }
}
