// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The server of a map, asked over its socket as a browser, another site and a stranger would.
//! The source of truth is the file that it serves, and RFC 9110 for the ranges.

use std::fs::File;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use everygraph_host::serve::Server;

const PAGE: &str = include_str!("../../src/serve/viewer.html");
/// What every 16 bytes of the file say: an answer with any part of it has some of the map.
const SECRET: &[u8; 16] = b"0x28c6..secret..";

/// The address of a server: its host and port, and the path of its page, which ends with `/`.
struct At {
    host: String,
    page: String,
}

/// A server of a file of `bytes`.
fn serve(name: &str, bytes: &[u8]) -> (PathBuf, At) {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("serve-{name}.egmap"));
    std::fs::write(&path, bytes).unwrap();
    let at = started(Server::new(File::open(&path).unwrap()).unwrap());
    (path, at)
}

/// Runs `server`.
fn started(server: Server) -> At {
    let url = server.url();
    thread::spawn(move || server.run());
    let (host, page) = url
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    let (host, page) = (host.to_owned(), format!("/{page}"));
    At { host, page }
}

struct Got {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Got {
    fn header(&self, name: &str) -> Option<&str> {
        let mut lines = self.head.lines().filter_map(|line| line.split_once(": "));
        lines.find_map(|(key, value)| (key == name).then_some(value))
    }
}

/// Reads one answer to a request that was no `HEAD`.
fn read(stream: &mut TcpStream) -> Got {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let mut got = Got {
        status: head[9..12].parse().unwrap(),
        head,
        body: Vec::new(),
    };
    let len = got.header("Content-Length").unwrap().parse().unwrap();
    got.body.resize(len, 0);
    stream.read_exact(&mut got.body).unwrap();
    got
}

/// The answer to `request`, whose lines have `HOST` for the address of the server and `/PAGE/` for
/// the path of its page.
fn ask(at: &At, request: &str) -> Got {
    let mut stream = TcpStream::connect(&at.host).unwrap();
    let request = request
        .replace("HOST", &at.host)
        .replace("/PAGE/", &at.page);
    let request = request.replace('\n', "\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    read(&mut stream)
}

#[test]
fn the_page_and_the_ranges_of_the_map_are_those_of_the_files() {
    // Longer than what is read at once, and no multiple of it.
    let bytes: Vec<u8> = (0..200_003_u32).map(|i| (i % 251) as u8).collect();
    let (_, at) = serve("ranges", &bytes);
    let first = ask(&at, "GET /PAGE/ HTTP/1.1\nHost: HOST\n\n");
    assert_eq!(first.status, 302);
    let shown = first.header("Location").unwrap();
    let page = ask(
        &at,
        &format!("GET /PAGE/{shown} HTTP/1.1\nHost: HOST\nSec-Fetch-Site: cross-site\n\n"),
    );
    assert_eq!((page.status, &page.body[..]), (200, PAGE.as_bytes()));
    let (_, map) = shown.split_once("?map=").unwrap();
    // The page resolves it against its own address.
    let map = format!("/PAGE/{map}");
    let whole = ask(&at, &format!("GET {map} HTTP/1.1\nHost: HOST\n\n"));
    assert_eq!((whole.status, &whole.body), (200, &bytes));
    let tag = whole.header("ETag").unwrap().to_owned();
    let len = bytes.len();
    for (asked, from, to) in [
        ("bytes=0-0", 0, 1),
        ("bytes=100-199999", 100, 200_000),
        ("bytes=65535-65536", 65_535, 65_537),
        ("bytes=200000-900000", 200_000, len),
        ("bytes=200000-", 200_000, len),
        ("bytes=-5", len - 5, len),
        ("bytes=-900000", 0, len),
        ("bytes=7-99999999999999999999999", 7, len),
    ] {
        let got = ask(
            &at,
            &format!(
                "GET {map} HTTP/1.1\nHost: HOST\nOrigin: http://HOST\nSec-Fetch-Site: same-origin\nRange: {asked}\nIf-Range: {tag}\n\n"
            ),
        );
        assert_eq!(
            (got.status, &got.body[..]),
            (206, &bytes[from..to]),
            "{asked}"
        );
        let of = format!("bytes {from}-{}/{len}", to - 1);
        assert_eq!(got.header("Content-Range"), Some(&*of), "{asked}");
        assert_eq!(got.header("ETag"), Some(&*tag));
    }
    // No byte of the file; and what is no range of it, or of another file, has the whole one.
    for asked in ["bytes=200003-", "bytes=200003-200004", "bytes=-0"] {
        let got = ask(
            &at,
            &format!("GET {map} HTTP/1.1\nHost: HOST\nRange: {asked}\n\n"),
        );
        assert_eq!(
            (got.status, got.header("Content-Range")),
            (416, Some("bytes */200003")),
            "{asked}"
        );
    }
    for asked in [
        "Range: bytes=5-4",
        "Range: bytes=1-2,4-5",
        "Range: bytes=+1-2",
        "Range: lines=1-2",
        "Range: bytes=-",
        "Range: bytes=1-2\nIf-Range: \"another\"",
    ] {
        let got = ask(&at, &format!("GET {map} HTTP/1.1\nHost: HOST\n{asked}\n\n"));
        assert_eq!((got.status, got.body.len()), (200, len), "{asked}");
    }
}

/// A browser sends the next request on the same connection, also before it has the answer.
#[test]
fn a_connection_has_an_answer_for_each_request_in_order() {
    let At { host, page } = serve("connection", b"0123456789").1;
    let mut stream = TcpStream::connect(&host).unwrap();
    let ask = |range: &str| {
        format!("GET {page}map.egmap HTTP/1.1\r\nHost: {host}\r\nRange: bytes={range}\r\n\r\n")
    };
    let head = format!("HEAD {page}map.egmap HTTP/1.1\r\nHost: {host}\r\n\r\n");
    let all = [ask("0-1"), ask("2-3"), head, ask("4-5")].concat();
    // Cut inside the second request, wherever the first one ends.
    let (now, later) = all.split_at(ask("0-1").len() + 20);
    stream.write_all(now.as_bytes()).unwrap();
    assert_eq!(read(&mut stream).body, b"01");
    stream.write_all(later.as_bytes()).unwrap();
    assert_eq!(read(&mut stream).body, b"23");
    // The head says the length of a body that is not sent: what follows is the next answer.
    let mut rest = String::new();
    stream
        .write_all(
            format!("GET /none HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .unwrap();
    stream.read_to_string(&mut rest).unwrap();
    let (head, rest) = rest.split_once("\r\n\r\n").unwrap();
    assert!(
        head.starts_with("HTTP/1.1 200") && head.contains("Content-Length: 10\r\n"),
        "{head}"
    );
    assert!(
        rest.starts_with("HTTP/1.1 206") && rest.contains("\r\n\r\n45HTTP/1.1 404"),
        "{rest}"
    );
}

/// What is refused has one answer, whatever is wrong: without the secret of the address, nobody
/// learns that there is a map, nor its length.
fn is_refused(got: &Got, asked: &str) {
    assert_eq!(
        (got.status, &*got.body),
        (404, &b"404 Not Found"[..]),
        "{asked}: {}",
        got.head
    );
    let own = got
        .head
        .lines()
        .filter(|line| !line.starts_with("Connection"));
    let own: Vec<&str> = own.map(|line| line.split(": ").next().unwrap()).collect();
    let said = [
        "HTTP/1.1 404 Not Found",
        "Cache-Control",
        "Content-Security-Policy",
        "Cross-Origin-Opener-Policy",
        "Cross-Origin-Resource-Policy",
        "Referrer-Policy",
        "X-Content-Type-Options",
        "Content-Type",
        "Content-Length",
        "",
    ];
    assert_eq!(own, said, "{asked}");
}

/// Another user of the computer reaches the server and does not know its address.
#[test]
fn a_path_without_the_whole_secret_has_the_answer_of_any_other() {
    let bytes = SECRET.repeat(100);
    let (one, two) = (serve("path", &bytes).1, serve("path-two", &bytes).1);
    let secret = one.page.trim_matches('/');
    assert!(secret.len() == 32 && secret.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(one.page, two.page, "a secret of each start");
    let changed = |at: usize| {
        let mut wrong = secret.as_bytes().to_vec();
        wrong[at] = if wrong[at] == b'0' { b'1' } else { b'0' };
        format!("/{}/", String::from_utf8(wrong).unwrap())
    };
    let wrong = [
        "/".into(),
        "//".into(),
        two.page.clone(),
        changed(0),
        changed(31),
        format!("/{}/", &secret[..31]),
        format!("/{}/", &secret[1..]),
        format!("/{secret}0/"),
        format!("//{secret}/"),
        format!("/./{secret}/"),
        format!("/%{:02x}{}/", secret.as_bytes()[0], &secret[1..]),
        format!("/?{secret}/"),
        format!("/{secret}"),
        format!("{secret}/"),
    ];
    for page in &wrong {
        for (path, range) in [
            ("", ""),
            ("?map=map.egmap", ""),
            ("map.egmap", ""),
            ("map.egmap", "Range: bytes=0-15\n"),
            ("map.egmap", "Range: bytes=9999999-\n"),
        ] {
            let asked = format!("GET {page}{path} HTTP/1.1\nHost: HOST\n{range}\n");
            is_refused(&ask(&one, &asked), &asked);
        }
    }
    let asked = "GET /PAGE/map.egmap HTTP/1.1\nHost: HOST\nRange: bytes=0-15\n\n";
    assert_eq!(ask(&one, asked).body, SECRET);
}

/// Another user of the computer reads the arguments of the browser, and comes after it.
#[test]
fn the_address_that_a_browser_is_started_with_leads_to_the_page_once() {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("serve-once.egmap");
    std::fs::write(&path, SECRET).unwrap();
    let server = Server::new(File::open(&path).unwrap()).unwrap();
    let page = |url: String| format!("/{}", url.splitn(4, '/').last().unwrap());
    let next = || {
        page(
            server
                .url_once()
                .unwrap()
                .expect("whose program asks is known"),
        )
    };
    let (real, before, once) = (page(server.url()), next(), next());
    let host = format!("127.0.0.1:{}", server.port());
    assert!(real != once && once != before && real.len() == once.len());
    thread::spawn(move || server.run());
    let at = At { host, page: once };
    // None of these is it, and none uses it up.
    for asked in [
        "GET /PAGE/map.egmap HTTP/1.1\nHost: HOST\n\n",
        "GET /PAGE/?map=map.egmap HTTP/1.1\nHost: HOST\n\n",
        "GET /PAGE/ HTTP/1.1\nHost: evil.example\n\n",
        "GET /PAGE/ HTTP/1.1\nHost: HOST\nOrigin: http://evil.example\n\n",
        "POST /PAGE/ HTTP/1.1\nHost: HOST\n\n",
        &format!("GET {before} HTTP/1.1\nHost: HOST\n\n"),
    ] {
        is_refused(&ask(&at, asked), asked);
    }
    let asked = "GET /PAGE/ HTTP/1.1\nHost: HOST\n\n";
    let first = ask(&at, asked);
    assert_eq!(
        (first.status, first.header("Location")),
        (302, Some(&*real))
    );
    is_refused(&ask(&at, asked), asked);
    let map = format!("GET {real}map.egmap HTTP/1.1\nHost: HOST\n\n");
    assert_eq!(ask(&at, &map).body, SECRET);
}

/// With the address in hand too, nobody but the page of this server gets a byte of the map or of
/// the disk: not another path, not a site whose name points here, not a page of another origin.
#[test]
fn nothing_of_the_map_goes_to_another_path_host_or_origin() {
    let (path, at) = serve("secret", &SECRET.repeat(100));
    let own = "Host: HOST\n";
    let file = path.display().to_string();
    let mut asked = Vec::new();
    for path in [
        "../map.egmap",
        "./map.egmap",
        "/map.egmap",
        "map.egmap/",
        "map.egmap/../map.egmap",
        "map%2Eegmap",
        "%6Dap.egmap",
        "%2e%2e/%2e%2e/etc/passwd",
        "..%2fmap.egmap",
        "..\\map.egmap",
        "map.egmap?",
        "map.egmap%00",
        "MAP.EGMAP",
        "viewer.html",
        "/etc/passwd",
        "../../../../../../../../etc/passwd",
        &file,
        &format!("../..{file}"),
    ] {
        asked.push(format!("GET /PAGE/{path} HTTP/1.1\n{own}\n"));
    }
    for path in ["http://127.0.0.1/PAGE/map.egmap", "*", &file, "/etc/passwd"] {
        asked.push(format!("GET {path} HTTP/1.1\n{own}\n"));
    }
    for host in [
        "",
        "Host: \n",
        "Host: evil.example\n",
        "Host: evil.example:7461\n",
        "Host: 127.0.0.1.evil.example\n",
        "Host: 127.0.0.1@evil.example\n",
        "Host: evil.example:127.0.0.1\n",
        "Host: localhost.\n",
        "Host: 0.0.0.0\n",
        "Host: 127.0.0.1:1:1\n",
        "Host: HOST\nHost: evil.example\n",
        "Host: evil.example\nHost: HOST\n",
    ] {
        for path in ["map.egmap", "", "?map=map.egmap"] {
            asked.push(format!("GET /PAGE/{path} HTTP/1.1\n{host}\n"));
        }
    }
    for header in [
        "Origin: http://evil.example",
        "Origin: null",
        "Origin: https://HOST",
        "Origin: http://127.0.0.1",
        "Origin: http://127.0.0.1:1",
        "Origin: http://HOST.evil.example",
        "Origin: http://HOST\nOrigin: http://evil.example",
        "Sec-Fetch-Site: cross-site",
        "Sec-Fetch-Site: same-site",
        "Sec-Fetch-Site: same-origin\nSec-Fetch-Site: cross-site",
    ] {
        asked.push(format!("GET /PAGE/map.egmap HTTP/1.1\n{own}{header}\n\n"));
    }
    for method in ["POST", "PUT", "OPTIONS", "DELETE", "get"] {
        asked.push(format!("{method} /PAGE/map.egmap HTTP/1.1\n{own}\n"));
    }
    for request in &asked {
        is_refused(&ask(&at, request), request);
    }
    // A head that is none ends the connection, and says nothing of the map either.
    let long = "x".repeat(20_000);
    for header in [&*format!("Long: {long}\n"), " folded: 1\n"] {
        let got = ask(
            &at,
            &format!("GET /PAGE/map.egmap HTTP/1.1\n{own}{header}\n"),
        );
        assert_eq!((got.status, &*got.body), (400, &b"400 Bad Request"[..]));
    }
    // What follows the `?` is for the page alone, which is the same for every question.
    let page = format!("GET /PAGE/?/../..{file} HTTP/1.1\n{own}\n");
    assert_eq!(ask(&at, &page).body, PAGE.as_bytes());
    // The same request with nothing wrong has the map, also through a tunnel with a port of its own.
    for right in ["HOST", "localhost:7461", "LocalHost", "[::1]:8000"] {
        let got = ask(
            &at,
            &format!("GET /PAGE/map.egmap HTTP/1.1\nHost: {right}\nOrigin: http://{right}\n\n"),
        );
        assert_eq!((got.status, got.body), (200, SECRET.repeat(100)), "{right}");
    }
}

/// Each server has a port of its own, on 127.0.0.1 and on no other address of the computer.
#[test]
fn a_server_is_on_this_computer_alone_and_takes_the_next_free_port() {
    let (one, two) = (serve("one", b"1").1, serve("two", b"2").1);
    assert_ne!(one.host, two.host);
    for (at, bytes) in [(&one, b"1"), (&two, b"2")] {
        let host = &at.host;
        assert!(host.starts_with("127.0.0.1:"), "{host}");
        assert_eq!(
            ask(at, "GET /PAGE/map.egmap HTTP/1.1\nHost: HOST\n\n").body,
            bytes
        );
        // Another address of the loopback: one that listens on every address answers there too.
        if cfg!(target_os = "linux") {
            TcpStream::connect(host.replace("127.0.0.1", "127.0.0.2")).unwrap_err();
        }
    }
}

/// Another user opens more connections than the server has places for, and sends the head of a
/// request on each without its end. A browser that comes later has its answer, and one that was
/// there before still has its connection.
#[test]
fn who_does_not_know_the_address_keeps_nobody_out() {
    let At { host, page } = serve("strangers", b"map").1;
    let request = format!("GET {page}map.egmap HTTP/1.1\r\nHost: {host}\r\n\r\n");
    let asks = |stream: &mut TcpStream| {
        stream.write_all(request.as_bytes()).unwrap();
        assert_eq!(read(stream).body, b"map");
    };
    let mut first = TcpStream::connect(&host).unwrap();
    asks(&mut first);
    let strangers = (0..200).map(|_| {
        let mut stranger = TcpStream::connect(&host).unwrap();
        stranger.write_all(b"GET / HTTP/1.1\r\nHost: ").unwrap();
        stranger
    });
    let _strangers: Vec<TcpStream> = strangers.collect();
    asks(&mut TcpStream::connect(&host).unwrap());
    asks(&mut first);
}

/// The answers tell a browser what to keep from others. A body, which nothing here asks for, is not
/// read as the next request.
#[test]
fn an_answer_keeps_the_page_to_itself_and_a_body_is_no_request() {
    let at = serve("headers", b"map").1;
    for path in ["", "?map=map.egmap", "map.egmap"] {
        let got = ask(&at, &format!("GET /PAGE/{path} HTTP/1.1\nHost: HOST\n\n"));
        let policy = got.header("Content-Security-Policy").unwrap();
        let rules: Vec<&str> = policy.split("; ").collect();
        for rule in [
            "default-src 'none'",
            "connect-src 'self'",
            "frame-ancestors 'none'",
            "form-action 'none'",
            "base-uri 'none'",
        ] {
            assert!(rules.contains(&rule), "{path}: {policy}");
        }
        for (name, value) in [
            ("Referrer-Policy", "no-referrer"),
            ("Cache-Control", "no-store"),
            ("Cross-Origin-Opener-Policy", "same-origin"),
            ("Cross-Origin-Resource-Policy", "same-origin"),
            ("X-Content-Type-Options", "nosniff"),
        ] {
            assert_eq!(got.header(name), Some(value), "{path}");
        }
    }
    let At { host, page } = at;
    let inner = format!("GET {page}map.egmap HTTP/1.1\r\nHost: {host}\r\n\r\n");
    for body in [
        format!("Content-Length: {}", inner.len()),
        "Transfer-Encoding: chunked".to_owned(),
    ] {
        let mut stream = TcpStream::connect(&host).unwrap();
        let request = format!("GET /none HTTP/1.1\r\nHost: {host}\r\n{body}\r\n\r\n{inner}");
        stream.write_all(request.as_bytes()).unwrap();
        let mut said = String::new();
        stream.read_to_string(&mut said).unwrap();
        assert!(said.starts_with("HTTP/1.1 404 "), "{body}: {said}");
        assert_eq!(said.matches("HTTP/1.1 ").count(), 1, "{body}: {said}");
    }
}

/// A page that is open on a map finds that another of the same length took its place.
#[test]
fn a_map_of_another_time_has_another_tag() {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("serve-tag.egmap");
    let tag = |text: &str, seconds: u64| {
        std::fs::write(&path, text).unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
        let at = started(Server::new(File::open(&path).unwrap()).unwrap());
        let got = ask(&at, "GET /PAGE/map.egmap HTTP/1.1\nHost: HOST\n\n");
        got.header("ETag").unwrap().to_owned()
    };
    assert_ne!(tag("one", 1_000_000), tag("two", 1_000_001));
}

/// Connections do not add up: where each has shown that it knows the address, one more is closed,
/// and has a place once another ends.
#[test]
fn a_connection_past_the_most_is_closed_until_another_ends() {
    let At { host, page } = serve("many", b"map").1;
    let request = format!("GET {page}map.egmap HTTP/1.1\r\nHost: {host}\r\n\r\n");
    let mut open = Vec::new();
    loop {
        let mut stream = TcpStream::connect(&host).unwrap();
        let mut byte = [0];
        // A closed one has an end, or refuses what is sent to it.
        let has_answer =
            stream.write_all(request.as_bytes()).is_ok() && matches!(stream.read(&mut byte), Ok(1));
        if !has_answer {
            break;
        }
        open.push(stream);
        assert!(open.len() <= 64, "{} connections", open.len());
    }
    assert_eq!(open.len(), 64);
    open.clear();
    let answered = || {
        let mut stream = TcpStream::connect(&host).ok()?;
        stream.write_all(request.as_bytes()).ok()?;
        (stream.read(&mut [0]).ok()? == 1).then_some(())
    };
    // The server sees the end of a connection some time after it.
    while answered().is_none() {
        thread::yield_now();
    }
}
