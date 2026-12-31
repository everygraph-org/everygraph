// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The server of `everygraph open` and `Map.show()`: one map and the page that shows it, for the
//! browser on this computer.
//!
//! A map has every identifier of its graph, so nothing else may read it:
//!
//! - **The socket is on 127.0.0.1**, which no other computer reaches.
//! - **Every path starts with a secret,** made at each start: another user of this computer reaches
//!   127.0.0.1 too, and knows the address only from who has it. It is in the path, so the page's
//!   request for the map has it with no code there, and `Referrer-Policy` keeps it from what a link
//!   leads to.
//! - **A browser is started with another address, which leads to the page once,** and only a program
//!   of the user who started the server: on Linux the other users of this computer can list the
//!   arguments of a program. Where the system does not say whose program asks, no browser is
//!   started (`led.rs`).
//! - **Two paths have an answer, the page and the map.** They are compared as they are written and
//!   never become the name of a file: the map is a file that was open before the first request.
//! - **A request names this computer as its `Host`.** A site that points a name of its own to
//!   127.0.0.1 (DNS rebinding) sends that name.
//! - **A page of another origin gets nothing.** Its `Origin` is not this server, or `Sec-Fetch-Site`
//!   says where it comes from; and no answer has a header that lets another origin read it.
//! - **The page asks no other server** for anything, and no page can frame it (its
//!   `Content-Security-Policy`).
//!
//! All that is refused has one answer, a 404 that says nothing of why.
//!
//! Ranges, `ETag` and `Content-Range` are those of RFC 9110. A connection has a thread, and holds the
//! head of a request and one piece of the map. There are at most `CONNECTIONS`: one more takes the
//! place of the oldest that has not shown the secret, so who does not know it keeps nobody out.

mod browser;
mod led;

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use everygraph_core::{ByteSource, widen};
use everygraph_io::FileSource;

pub use browser::browse;
use led::Led;

/// The page: `viewer/dist/viewer.html`, which `viewer/check.sh page` writes here.
const PAGE: &str = include_str!("viewer.html");
/// The path of the map after the secret, which says nothing of its file. That of the page is empty.
const MAP: &str = "map.egmap";
/// The page with the map that it shows: where a request for the page alone is sent.
const SHOWN: &str = "?map=map.egmap";

/// The port that is tried first, and how many after it.
const PORT: u16 = 7461;
const PORTS: u16 = 100;

/// Connections at once, more than all windows of a browser open to one server.
const CONNECTIONS: usize = 64;
/// The bytes of the head of a request, and its headers, at the most.
const HEAD: usize = 16 << 10;
const HEADERS: usize = 64;
/// The bytes of a map that are read at once.
const PIECE: usize = 64 << 10;
/// How long a connection has to send the whole head of its next request, and how long it may take
/// nothing of an answer.
const LIMIT: Duration = Duration::from_secs(60);

/// How long a connection that the server ends may go on sending, and how much.
const LINGERS: Duration = Duration::from_secs(1);
const UNREAD: usize = 1 << 20;

/// What every answer says. The page has its code, its styles and its fonts in itself, and makes its
/// worker and its figures from them; it reads the map from here.
const ALWAYS: &str = "Cache-Control: no-store\r\n\
    Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; \
    style-src 'unsafe-inline'; font-src data:; img-src blob: data:; worker-src blob:; \
    connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n\
    Cross-Origin-Opener-Policy: same-origin\r\n\
    Cross-Origin-Resource-Policy: same-origin\r\n\
    Referrer-Policy: no-referrer\r\n\
    X-Content-Type-Options: nosniff\r\n";

/// A map that is served on this computer.
#[derive(Debug)]
pub struct Server {
    listener: TcpListener,
    address: SocketAddr,
    map: Arc<Map>,
}

/// What a path starts with: 128 bits of the system's random source, as 32 digits.
struct Secret(String);

impl Secret {
    fn new() -> io::Result<Self> {
        let mut bits = [0; 16];
        #[expect(
            clippy::disallowed_methods,
            reason = "a secret that can be made again is none, and no result depends on it"
        )]
        getrandom::fill(&mut bits)?;
        Ok(Self(format!("{:032x}", u128::from_ne_bytes(bits))))
    }

    /// What `path` has after this secret; `None` for another path. It compares every byte, so its
    /// time does not tell how many are right.
    fn within<'p>(&self, path: &'p str) -> Option<&'p str> {
        let (said, rest) = path.strip_prefix('/')?.split_once('/')?;
        let differs = said
            .bytes()
            .zip(self.0.bytes())
            .fold(0, |d, (a, b)| d | (a ^ b));
        (said.len() == self.0.len() && differs == 0).then_some(rest)
    }
}

/// It is in no log.
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret")
    }
}

/// The file that is served, open since before the first request.
#[derive(Debug)]
struct Map {
    secret: Secret,
    /// What leads to the page once, and whom.
    once: Mutex<Option<(Secret, Led)>>,
    file: FileSource,
    /// Its length and the time of its last change: a page that was open on another map sees that
    /// this is not the one.
    tag: String,
}

impl Map {
    fn once(&self) -> MutexGuard<'_, Option<(Secret, Led)>> {
        self.once.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `path` is the address that leads the other end of `stream` to the page once, which it
    /// then no longer does. It still does after another user asked.
    fn leads_once(&self, path: &str, stream: &TcpStream) -> bool {
        let is_it =
            |(once, led): &mut (Secret, Led)| once.within(path) == Some("") && led.takes(stream);
        self.once().take_if(is_it).is_some()
    }
}

impl Server {
    /// Takes a port of 127.0.0.1 for the map in `file`: 7461, or the next that is free.
    ///
    /// # Errors
    ///
    /// The file cannot be read; no port of this computer can be taken; the system gives no random
    /// bits.
    pub fn new(file: File) -> io::Result<Self> {
        let changed = file.metadata()?.modified()?;
        let since = changed.duration_since(UNIX_EPOCH).unwrap_or_default();
        let file = FileSource::from_file(file)?;
        let tag = format!("\"{:x}-{:x}\"", file.len(), since.as_nanos());
        let listener = listen(PORT..PORT + PORTS)?;
        let address = listener.local_addr()?;
        let secret = Secret::new()?;
        let once = Mutex::default();
        let map = Arc::new(Map {
            secret,
            once,
            file,
            tag,
        });
        Ok(Self {
            listener,
            address,
            map,
        })
    }

    /// The address of the page, secret and all: who has it can read the map.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}/{}/", self.address, self.map.secret.0)
    }

    /// An address for [`browse`]: it leads to the page once, and is then none. One that was given
    /// before leads nowhere from now on. `None` where other users of this computer could read it and
    /// be led there.
    ///
    /// # Errors
    ///
    /// The system gives no random bits.
    pub fn url_once(&self) -> io::Result<Option<String>> {
        let Some(led) = Led::of(self.address) else {
            return Ok(None);
        };
        let secret = Secret::new()?;
        let url = format!("http://{}/{}/", self.address, secret.0);
        *self.map.once() = Some((secret, led));
        Ok(Some(url))
    }

    /// Its port.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// Answers every request, until the process ends.
    pub fn run(&self) -> ! {
        let open = Arc::<Open>::default();
        loop {
            let Ok((stream, _)) = self.listener.accept() else {
                // The process has no room for another file: one that closes makes some.
                thread::sleep(Duration::from_millis(50));
                continue;
            };
            let map = Arc::clone(&self.map);
            if let Some(seat) = Open::seat(&open, stream) {
                let answers = move || {
                    // A browser that goes away ends its connection, and nothing else.
                    let _ = converse(&seat.0, &map, LIMIT);
                };
                let _ = thread::Builder::new().name("serve".into()).spawn(answers);
            }
        }
    }
}

/// Listens on the first of `ports` that is free, or on any that is.
fn listen(ports: Range<u16>) -> io::Result<TcpListener> {
    let on = |port| TcpListener::bind((Ipv4Addr::LOCALHOST, port));
    ports
        .chain([0])
        .map(on)
        .find(Result::is_ok)
        .unwrap_or_else(|| on(0))
}

/// A connection.
struct Connection {
    stream: TcpStream,
    /// Whether it has shown the secret.
    knows: AtomicBool,
}

/// Those that are open, the oldest first.
#[derive(Default)]
struct Open(Mutex<Vec<Arc<Connection>>>);

impl Open {
    fn all(&self) -> MutexGuard<'_, Vec<Arc<Connection>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The place of `stream` among those that are `open`: where all are taken, that of the oldest
    /// that has not shown the secret; `None`, and it is closed, where each has.
    fn seat(open: &Arc<Self>, stream: TcpStream) -> Option<Seat> {
        let mut all = open.all();
        if all.len() == CONNECTIONS {
            let is_unknown = |of: &Arc<Connection>| !of.knows.load(Ordering::Relaxed);
            let oldest = all.iter().position(is_unknown)?;
            // Its thread finds the end of it, and ends.
            let _ = all.remove(oldest).stream.shutdown(Shutdown::Both);
        }
        let connection = Arc::new(Connection {
            stream,
            knows: AtomicBool::new(false),
        });
        all.push(Arc::clone(&connection));
        Some(Seat(connection, Arc::clone(open)))
    }
}

/// The place of a connection, free once this is dropped.
struct Seat(Arc<Connection>, Arc<Open>);

impl Drop for Seat {
    fn drop(&mut self) {
        self.1.all().retain(|of| !Arc::ptr_eq(of, &self.0));
    }
}

/// Answers the requests of a connection one after the other, until one of the two ends it: each has
/// `limit` for its head.
fn converse(connection: &Connection, map: &Map, limit: Duration) -> io::Result<()> {
    let mut stream = &connection.stream;
    stream.set_write_timeout(Some(limit))?;
    stream.set_nodelay(true)?;
    let mut held = [0; HEAD];
    let mut len = 0;
    let mut since = Instant::now();
    loop {
        let mut headers = [httparse::EMPTY_HEADER; HEADERS];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(&held[..len]) {
            Ok(httparse::Status::Complete(end)) => {
                let is_last = is_last(&request);
                let with_body = request.method != Some("HEAD");
                answer(&request, connection, map).send(stream, map, with_body, is_last)?;
                if is_last {
                    break;
                }
                held.copy_within(end..len, 0);
                len -= end;
                since = Instant::now();
            }
            Ok(httparse::Status::Partial) if len < HEAD => {
                // No time at all is an error, and the end.
                stream.set_read_timeout(Some(limit.saturating_sub(since.elapsed())))?;
                let more = stream.read(&mut held[len..])?;
                if more == 0 {
                    return Ok(());
                }
                len += more;
            }
            _ => {
                Answer::said("400 Bad Request").send(stream, map, true, true)?;
                break;
            }
        }
    }
    end(stream);
    Ok(())
}

/// Ends the connection `stream` after its last answer. What the client still sends is read and thrown
/// away: closed with bytes that nobody read, the system would tell the client that the connection
/// broke, and the client may lose the answer. One that goes on sending is cut.
fn end(mut stream: &TcpStream) {
    // An error says that the client is gone, or that its time is.
    let _ = stream.shutdown(Shutdown::Write);
    let (since, mut unread) = (Instant::now(), 0);
    let mut piece = [0; HEAD];
    while unread < UNREAD {
        let left = LINGERS.saturating_sub(since.elapsed());
        let more = (stream.set_read_timeout(Some(left))).and_then(|()| stream.read(&mut piece));
        match more {
            Ok(0) | Err(_) => break,
            Ok(more) => unread += more,
        }
    }
}

/// The value of the header `name`: `None` where it is not there, an error where it is there twice
/// or is no text, for then two readers may take two values for it.
fn header<'r>(request: &httparse::Request<'_, 'r>, name: &str) -> Result<Option<&'r str>, ()> {
    let mut all = (request.headers.iter()).filter(|h| h.name.eq_ignore_ascii_case(name));
    let first = all.next().map(|h| str::from_utf8(h.value)).transpose();
    match all.next() {
        None => first.map_err(drop),
        Some(_) => Err(()),
    }
}

/// Whether the connection ends after `request`: it says so, or its body, which nothing here asks
/// for, would be read as the next one.
fn is_last(request: &httparse::Request<'_, '_>) -> bool {
    let goes_on = match header(request, "Connection") {
        Ok(None) => true,
        Ok(Some(value)) => !(value.split(',')).any(|of| of.trim().eq_ignore_ascii_case("close")),
        Err(()) => false,
    };
    let has_body = |name| header(request, name) != Ok(None);
    !goes_on
        || request.version != Some(1)
        || has_body("Content-Length")
        || has_body("Transfer-Encoding")
}

/// What `request` gets on its `connection`: the page, the map, or the one answer of all that is
/// refused.
fn answer(request: &httparse::Request<'_, '_>, connection: &Connection, map: &Map) -> Answer {
    let refused = || Answer::said("404 Not Found");
    let asked = request.path.unwrap_or_default();
    let Some(path) = map.secret.within(asked) else {
        let is_asked = request.method == Some("GET") && is_from_here(request, false);
        return match is_asked && map.leads_once(asked, &connection.stream) {
            true => Answer::said("302 Found").with("Location", &format!("/{}/", map.secret.0)),
            false => refused(),
        };
    };
    connection.knows.store(true, Ordering::Relaxed);
    let reads = matches!(request.method, Some("GET" | "HEAD"));
    if !reads || !is_from_here(request, path == MAP) {
        return refused();
    }
    match path {
        "" => Answer::said("302 Found").with("Location", SHOWN),
        MAP => part(request, map),
        page if page.starts_with('?') => {
            Answer::of("200 OK", Body::Text(PAGE)).with("Content-Type", "text/html; charset=utf-8")
        }
        _ => refused(),
    }
}

/// Whether `request` comes from this computer's own browser, and one for the map from the page of
/// this server. The port of `Host` can be another, that of a tunnel (`ssh -L`): a site that lies
/// about its address lies by its name.
fn is_from_here(request: &httparse::Request<'_, '_>, for_map: bool) -> bool {
    let Ok(Some(host)) = header(request, "Host") else {
        return false;
    };
    let digits = |port: &str| port.bytes().all(|b| b.is_ascii_digit());
    let name = match host.rsplit_once(':') {
        Some((name, port)) if digits(port) => name,
        _ => host,
    };
    let is_here = ["127.0.0.1", "localhost", "[::1]"];
    let is_here = is_here.iter().any(|here| name.eq_ignore_ascii_case(here));
    let is_own = match header(request, "Origin") {
        Ok(None) => true,
        Ok(Some(origin)) => origin.strip_prefix("http://") == Some(host),
        Err(()) => false,
    };
    // A browser says so also of what sends no `Origin`: an image, a script, a frame.
    let from = header(request, "Sec-Fetch-Site");
    let is_asked_here = !for_map || matches!(from, Ok(None | Some("same-origin" | "none")));
    is_here && is_own && is_asked_here
}

/// The map, or the part of it that `request` asks for.
fn part(request: &httparse::Request<'_, '_>, map: &Map) -> Answer {
    let len = map.file.len();
    let of_this = matches!(header(request, "If-Range"), Ok(None))
        || header(request, "If-Range") == Ok(Some(&map.tag));
    let asked = header(request, "Range").ok().flatten();
    let answer = match asked
        .filter(|_| of_this)
        .and_then(|asked| range(asked, len))
    {
        None => Answer::of("200 OK", Body::Map(0..len)),
        Some(None) => {
            return Answer::said("416 Range Not Satisfiable")
                .with("Content-Range", &format!("bytes */{len}"));
        }
        Some(Some(part)) => {
            let of = format!("bytes {}-{}/{len}", part.start, part.end - 1);
            Answer::of("206 Partial Content", Body::Map(part)).with("Content-Range", &of)
        }
    };
    answer
        .with("Accept-Ranges", "bytes")
        .with("ETag", &map.tag)
        .with("Content-Type", "application/octet-stream")
}

/// The bytes that the value `asked` of a `Range` names in a file of `len` bytes: `None` where it is
/// not one range of bytes, and the whole file is the answer; `Some(None)` where the file has none
/// of them.
fn range(asked: &str, len: u64) -> Option<Option<Range<u64>>> {
    let (from, to) = asked.strip_prefix("bytes=")?.split_once('-')?;
    let number = |text: &str| -> Option<u64> {
        let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| text.parse().unwrap_or(u64::MAX))
    };
    let part = match (from, to) {
        ("", last) => len.saturating_sub(number(last)?)..len,
        (from, "") => number(from)?..len,
        (from, to) => {
            let (from, to) = (number(from)?, number(to)?);
            if to < from {
                return None;
            }
            from..to.saturating_add(1).min(len)
        }
    };
    Some((part.start < part.end).then_some(part))
}

/// An answer: its status, the headers that are its own, and its body.
struct Answer {
    status: &'static str,
    headers: String,
    body: Body,
}

enum Body {
    Text(&'static str),
    Map(Range<u64>),
}

impl Answer {
    fn of(status: &'static str, body: Body) -> Self {
        let headers = String::new();
        Self {
            status,
            headers,
            body,
        }
    }

    /// One that is its status and nothing of the map.
    fn said(status: &'static str) -> Self {
        Self::of(status, Body::Text(status)).with("Content-Type", "text/plain; charset=utf-8")
    }

    fn with(mut self, name: &str, value: &str) -> Self {
        self.headers.extend([name, ": ", value, "\r\n"]);
        self
    }

    /// Sends it, `with_body` unless the request was for the head alone.
    fn send(
        self,
        mut stream: &TcpStream,
        map: &Map,
        with_body: bool,
        is_last: bool,
    ) -> io::Result<()> {
        let len = match &self.body {
            Body::Text(text) => widen(text.len()),
            Body::Map(part) => part.end - part.start,
        };
        let connection = if is_last { "close" } else { "keep-alive" };
        let (status, headers) = (self.status, self.headers);
        stream.write_all(
            format!(
                "HTTP/1.1 {status}\r\n{ALWAYS}{headers}Content-Length: {len}\r\n\
                 Connection: {connection}\r\n\r\n"
            )
            .as_bytes(),
        )?;
        match self.body {
            _ if !with_body => Ok(()),
            Body::Text(text) => stream.write_all(text.as_bytes()),
            Body::Map(part) => copy(&map.file, part, stream),
        }
    }
}

/// Sends the bytes `part` of `file`, a piece at a time.
fn copy(file: &FileSource, mut part: Range<u64>, mut stream: &TcpStream) -> io::Result<()> {
    let mut piece = [0; PIECE];
    while !part.is_empty() {
        let len = piece
            .len()
            .min(usize::try_from(part.end - part.start).unwrap_or(PIECE));
        file.read_at(part.start, &mut piece[..len])
            .map_err(io::Error::other)?;
        stream.write_all(&piece[..len])?;
        part.start += widen(len);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A server of a file, whose connections the test takes itself.
    fn server() -> Server {
        let file = File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
        Server::new(file.unwrap()).unwrap()
    }

    /// The two ends of a new connection to `server`: the client's, and the server's.
    fn connect(server: &Server) -> (TcpStream, Connection) {
        let client = TcpStream::connect(server.address).unwrap();
        let (stream, _) = server.listener.accept().unwrap();
        let knows = AtomicBool::new(false);
        (client, Connection { stream, knows })
    }

    /// All that the server says to `request`, the last of its connection.
    #[cfg(target_os = "linux")]
    fn said(server: &Server, path: &str) -> String {
        let (mut client, connection) = connect(server);
        let head = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        client.write_all(head.as_bytes()).unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        converse(&connection, &server.map, LIMIT).unwrap();
        drop(connection);
        let mut said = String::new();
        client.read_to_string(&mut said).unwrap();
        said
    }

    /// Another user reads the arguments of the browser and asks before it, as often as it wants: it
    /// learns nothing, and the browser still gets the page.
    #[test]
    #[cfg(target_os = "linux")]
    fn the_address_of_the_browser_leads_its_own_user_alone() {
        let server = server();
        let url = server
            .url_once()
            .unwrap()
            .expect("the owner of a socket is known");
        let path = &url[url.rfind(':').unwrap()..];
        let path = &path[path.find('/').unwrap()..];
        let led = server.map.once().as_ref().unwrap().1;
        let Led::User(user) = led else {
            panic!("{led:?}")
        };
        let secret = &server.map.secret.0;
        server.map.once().as_mut().unwrap().1 = Led::User(user + 1);
        for _ in 0..3 {
            let stranger = said(&server, path);
            assert_eq!(stranger, said(&server, "/"));
            assert!(stranger.starts_with("HTTP/1.1 404 ") && !stranger.contains(&**secret));
        }
        server.map.once().as_mut().unwrap().1 = led;
        assert!(said(&server, path).contains(&format!("\r\nLocation: /{secret}/\r\n")));
        assert!(said(&server, path).starts_with("HTTP/1.1 404 "));
    }

    /// The owner of a socket is found in the table of the system, whichever of the two protocols it
    /// is of, and only as long as its program has it open.
    #[test]
    #[cfg(target_os = "linux")]
    fn the_owner_of_a_connection_is_known_while_it_is_open() {
        use std::os::unix::fs::MetadataExt as _;
        let server = server();
        let ours = Led::User(std::fs::metadata("/proc/self").unwrap().uid());
        assert_eq!(Led::of(server.address), Some(ours));
        let other = Led::User(u32::MAX);
        let mapped = Ipv4Addr::LOCALHOST.to_ipv6_mapped();
        let of_both = [
            SocketAddr::from((Ipv4Addr::LOCALHOST, server.port())),
            SocketAddr::from((mapped, server.port())),
        ];
        for to in of_both {
            let client = TcpStream::connect(to).unwrap();
            let (stream, _) = server.listener.accept().unwrap();
            assert!(ours.takes(&stream) && !other.takes(&stream), "{to}");
            drop(client);
            assert!(!ours.takes(&stream) && !Led::User(0).takes(&stream), "{to}");
        }
    }

    /// A head that comes a byte at a time has no more time than one that does not come, and an
    /// answer that nobody takes ends too.
    #[test]
    fn a_connection_that_does_not_go_on_ends() {
        let limit = Duration::from_millis(300);
        let server = server();
        let ends = |connection: Connection| {
            let since = Instant::now();
            // Without a limit it would wait for ever: the watch ends it then, and the test fails.
            let (ended, wait) = mpsc::channel::<()>();
            let stream = connection.stream.try_clone().unwrap();
            let watch = thread::spawn(move || {
                if wait.recv_timeout(limit * 30) == Err(mpsc::RecvTimeoutError::Timeout) {
                    stream.shutdown(Shutdown::Both).unwrap();
                }
            });
            assert!(converse(&connection, &server.map, limit).is_err());
            assert!((limit..limit * 30).contains(&since.elapsed()));
            drop(ended);
            watch.join().unwrap();
        };
        let (_silent, connection) = connect(&server);
        ends(connection);
        let (mut slow, connection) = connect(&server);
        let sends = thread::spawn(move || {
            // Longer than the limit, and each byte well within it.
            let sent = (0..100).take_while(|_| {
                thread::sleep(limit / 10);
                slow.write_all(b"G").is_ok()
            });
            sent.count()
        });
        ends(connection);
        assert!(sends.join().unwrap() < 100);
        let (mut takes_nothing, connection) = connect(&server);
        // The page again and again: more than the system holds between the two ends.
        let page = format!("/{}/?", server.map.secret.0);
        let head = format!("GET {page} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        let all = head.repeat((64 << 20) / PAGE.len());
        takes_nothing.write_all(all.as_bytes()).unwrap();
        ends(connection);
    }

    /// The time of a head is its own: a connection that is used goes on past it.
    #[test]
    fn each_head_of_a_connection_has_its_time() {
        // Two waits pass the limit together, and each leaves two seconds of it to a loaded computer.
        let limit = Duration::from_secs(5);
        let server = server();
        let (mut client, connection) = connect(&server);
        let asks = thread::spawn(move || {
            for ends in ["", "Connection: close\r\n"] {
                thread::sleep(limit * 6 / 10);
                let head = format!("HEAD / HTTP/1.1\r\nHost: localhost\r\n{ends}\r\n");
                client.write_all(head.as_bytes()).unwrap();
            }
            let mut said = String::new();
            client.read_to_string(&mut said).unwrap();
            said
        });
        converse(&connection, &server.map, limit).unwrap();
        drop(connection);
        assert_eq!(asks.join().unwrap().matches("HTTP/1.1 404 ").count(), 2);
    }

    /// A head that is too long is answered before all of it was read: the client gets the whole answer
    /// and the end of the connection, and no error.
    #[test]
    fn who_sends_too_much_has_the_answer() {
        let server = server();
        let (mut client, connection) = connect(&server);
        let asks = thread::spawn(move || {
            let head = format!("GET / HTTP/1.1\r\nLong: {}\r\n\r\n", "x".repeat(20 * HEAD));
            client.write_all(head.as_bytes()).unwrap();
            let mut said = String::new();
            client.read_to_string(&mut said).map(|_| said)
        });
        converse(&connection, &server.map, LIMIT).unwrap();
        drop(connection);
        let said = asks.join().unwrap().unwrap();
        assert!(said.starts_with("HTTP/1.1 400 ") && said.ends_with("400 Bad Request"));
    }

    /// One that sends for ever is cut: as fast as it can by the bytes, and slowly by the time.
    #[test]
    fn who_goes_on_sending_is_cut() {
        let server = server();
        for (piece, wait) in [(HEAD, Duration::ZERO), (1, LINGERS / 20)] {
            let (mut client, connection) = connect(&server);
            let sends = thread::spawn(move || {
                client.write_all(b"none\r\n\r\n").unwrap();
                let (since, mut sent) = (Instant::now(), 0);
                while since.elapsed() < LINGERS * 20 && client.write_all(&vec![b'x'; piece]).is_ok()
                {
                    sent += piece;
                    thread::sleep(wait);
                }
                (sent, since.elapsed())
            });
            converse(&connection, &server.map, LIMIT).unwrap();
            drop(connection);
            let (sent, time) = sends.join().unwrap();
            // The system holds some between the two ends.
            assert!(
                sent < 32 * UNREAD && time < LINGERS * 20,
                "{sent} in {time:?}"
            );
        }
    }
}
