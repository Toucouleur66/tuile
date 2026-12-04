// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A tile server on this machine's loopback, for a substitute's tests: a
//! URL template's tiles behind a token its issuer hands out as a cookie.
//! Nothing here ever leaves the machine.
//!
//! - `GET /issue` hands out [`TOKEN`] in the cookie `Visit`, or answers
//!   403 when the issuer is [`Mode::IssuerDown`].
//! - `GET /far/{z}/{x}/{y}.png` answers a picture of one colour its
//!   address names ([`tile_png`]) to a request that carries the token under
//!   `X-Tile-Token`; 401 to one that does not, or to every one when the
//!   server [`Mode::Refuses`]; 404 to every one when it is
//!   [`Mode::Absent`].

#![allow(dead_code)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The token the issuer hands out: held by the bake in memory, and never
/// in a pack.
pub const TOKEN: &str = "issued-in-memory-5d1c7e9a";

/// How the server answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Every tile, to a request that carries the token.
    Serves,
    /// No tile: 404.
    Absent,
    /// Every tile request refused: 401, token or not.
    Refuses,
    /// The issuer answers 403.
    IssuerDown,
}

/// What the server saw.
#[derive(Default)]
pub struct Seen {
    /// Tiles answered with their picture, as `(z, x, y)`.
    pub served: Mutex<Vec<(u32, u64, u64)>>,
    /// Tile requests that carried no token, or the wrong one.
    pub untokened: AtomicUsize,
    /// Tokens handed out.
    pub issued: AtomicUsize,
    /// Every request answered, in order: its path and the status given —
    /// never a token. What a test that ran out of time says it saw.
    pub answered: Mutex<Vec<String>>,
}

impl Seen {
    /// What was asked and answered, the last `n` requests in full.
    pub fn told(&self, n: usize) -> String {
        let answered = self.answered.lock().expect("lock");
        let from = answered.len().saturating_sub(n);
        format!(
            "{} request(s), {} token(s) issued, {} untokened; the last: {:?}",
            answered.len(),
            self.issued.load(Ordering::Relaxed),
            self.untokened.load(Ordering::Relaxed),
            &answered[from..]
        )
    }
}

/// The server, running until it is dropped.
pub struct Server {
    /// `http://127.0.0.1:<port>/`.
    pub base: String,
    pub seen: Arc<Seen>,
    _runtime: tokio::runtime::Runtime,
}

impl Server {
    pub fn start(mode: Mode) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("the server's runtime");
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .expect("a loopback port");
        let base = format!("http://{}/", listener.local_addr().expect("its address"));
        let seen = Arc::new(Seen::default());
        let state = Arc::clone(&seen);
        runtime.spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(answer(socket, mode, Arc::clone(&state)));
            }
        });
        Self {
            base,
            seen,
            _runtime: runtime,
        }
    }

    /// Its tiles' template.
    pub fn template(&self) -> String {
        format!("{}far/{{z}}/{{x}}/{{y}}.png", self.base)
    }

    /// Its issuer.
    pub fn issuer(&self) -> String {
        format!("{}issue", self.base)
    }

    pub fn served(&self) -> Vec<(u32, u64, u64)> {
        self.seen.served.lock().expect("lock").clone()
    }
}

/// A tile's picture: one colour its address names, 256 texels a side.
pub fn tile_png(z: u32, x: u64, y: u64) -> Vec<u8> {
    let colour = image::Rgb([(40 + z * 9) as u8, (x % 251) as u8, (y % 241) as u8]);
    let img = image::RgbImage::from_pixel(256, 256, colour);
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("png");
    out
}

/// Answers one connection's requests, one after the other, until it closes.
async fn answer(mut socket: tokio::net::TcpStream, mode: Mode, seen: Arc<Seen>) {
    let mut buffer = Vec::new();
    loop {
        let end = loop {
            if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                break end + 4;
            }
            let mut chunk = [0u8; 4096];
            match socket.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => buffer.extend_from_slice(&chunk[..n]),
            }
        };
        let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
        buffer.drain(..end);
        let path = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .unwrap_or("/")
            .to_owned();
        let token = head.lines().find_map(|l| {
            let (name, value) = l.split_once(':')?;
            name.eq_ignore_ascii_case("x-tile-token")
                .then(|| value.trim().to_owned())
        });
        let (status, headers, body) = respond(&path, token.as_deref(), mode, &seen);
        seen.answered
            .lock()
            .expect("lock")
            .push(format!("{path} {status}"));
        let reply = format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\n{headers}\r\n",
            body.len()
        );
        if socket.write_all(reply.as_bytes()).await.is_err()
            || socket.write_all(&body).await.is_err()
        {
            return;
        }
    }
}

fn respond(
    path: &str,
    token: Option<&str>,
    mode: Mode,
    seen: &Seen,
) -> (&'static str, String, Vec<u8>) {
    if path == "/issue" {
        if mode == Mode::IssuerDown {
            return ("403 Forbidden", String::new(), Vec::new());
        }
        seen.issued.fetch_add(1, Ordering::Relaxed);
        return (
            "200 OK",
            format!("set-cookie: Visit={TOKEN}; Max-Age=3600; Path=/\r\n"),
            Vec::new(),
        );
    }
    let Some(address) = path
        .strip_prefix("/far/")
        .and_then(|p| p.strip_suffix(".png"))
    else {
        return ("404 Not Found", String::new(), Vec::new());
    };
    let parts: Vec<&str> = address.split('/').collect();
    let [z, x, y] = parts[..] else {
        return ("404 Not Found", String::new(), Vec::new());
    };
    let (Ok(z), Ok(x), Ok(y)) = (z.parse::<u32>(), x.parse::<u64>(), y.parse::<u64>()) else {
        return ("404 Not Found", String::new(), Vec::new());
    };
    if token != Some(TOKEN) {
        seen.untokened.fetch_add(1, Ordering::Relaxed);
        return ("401 Unauthorized", String::new(), Vec::new());
    }
    match mode {
        Mode::Refuses => ("401 Unauthorized", String::new(), Vec::new()),
        Mode::Absent => ("404 Not Found", String::new(), Vec::new()),
        Mode::Serves | Mode::IssuerDown => {
            seen.served.lock().expect("lock").push((z, x, y));
            (
                "200 OK",
                "content-type: image/png\r\n".to_owned(),
                tile_png(z, x, y),
            )
        }
    }
}
