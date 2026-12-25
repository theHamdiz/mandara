//! Test support: fonts made on the spot and a server on this machine that
//! hands them out. No test here talks to the network.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use sha2::Digest as _;

use super::net::{Hosts, Net};
use crate::offline::{OnlineFixture, Switching, online_fixture};

const UNITS: u16 = 1000;

fn be16(out: &mut Vec<u8>, values: &[i32]) {
    for v in values {
        out.extend_from_slice(&(*v as u16).to_be_bytes());
    }
}

/// A complete TrueType font called `family` whose letters are all the same
/// box. Covers printable ASCII.
pub fn font(family: &str, weight: u16, italic: bool) -> Vec<u8> {
    sfnt(&tables(family, weight, italic))
}

/// [`font`] with slanted upright letters.
pub fn oblique_font(family: &str, weight: u16) -> Vec<u8> {
    let mut tables = tables(family, weight, false);
    let (_, os2) = tables.iter_mut().find(|(tag, _)| *tag == b"OS/2").unwrap();
    // `fsSelection`: only its bit for that.
    os2[62..64].copy_from_slice(&0x200u16.to_be_bytes());
    sfnt(&tables)
}

/// [`font`] in its regular style, as a variable font (by name only: it has
/// no axes).
pub fn variable_font(family: &str) -> Vec<u8> {
    let mut tables = tables(family, 400, false);
    let at = tables.partition_point(|(tag, _)| *tag < b"fvar");
    tables.insert(at, (b"fvar", vec![0; 16]));
    sfnt(&tables)
}

fn tables(family: &str, weight: u16, italic: bool) -> Vec<(&'static [u8; 4], Vec<u8>)> {
    const FIRST: i32 = 0x20;
    const LAST: i32 = 0x7e;
    let units = i32::from(UNITS);
    let mut head = Vec::new();
    be16(&mut head, &[1, 0, 1, 0, 0, 0, 0x5f0f, 0x3cf5, 0, units]);
    head.extend_from_slice(&[0; 16]);
    be16(&mut head, &[0, 0, 600, 700, 0, 8, 2, 0, 0]);
    let mut hhea = Vec::new();
    be16(&mut hhea, &[1, 0, 800, -200, 0, 600, 0, 0, 600, 1, 0, 0, 0, 0, 0, 0, 0, 2]);
    let mut maxp = Vec::new();
    be16(&mut maxp, &[1, 0, 2, 4, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
    let mut hmtx = Vec::new();
    be16(&mut hmtx, &[600, 0, 600, 50]);
    // Format 4: one segment that maps every character to glyph 1, through
    // the glyph id array, and the closing one.
    let count = LAST - FIRST + 1;
    let mut cmap = Vec::new();
    be16(&mut cmap, &[0, 1, 3, 1, 0, 12]);
    be16(&mut cmap, &[4, 16 + 16 + count * 2, 0, 4, 4, 1, 0, LAST, 0xffff, 0, FIRST, 0xffff, 0, 1, 4, 0]);
    be16(&mut cmap, &vec![1; count as usize]);
    // A box from (50, 0) to (550, 700).
    let mut glyf = Vec::new();
    be16(&mut glyf, &[1, 50, 0, 550, 700, 3, 0]);
    glyf.extend_from_slice(&[1, 1, 1, 1]);
    // Word deltas, all of x then all of y.
    be16(&mut glyf, &[50, 0, 500, 0]);
    be16(&mut glyf, &[0, 700, 0, -700]);
    let mut loca = Vec::new();
    be16(&mut loca, &[0, 0, (glyf.len() / 2) as i32]);
    let style = if italic { "Italic" } else { "Regular" };
    let names = [(1, family.to_owned()), (2, style.to_owned()), (4, format!("{family} {style}")), (6, format!("{}-{style}{weight}", family.replace(' ', "")))];
    let (mut name, mut text) = (Vec::new(), Vec::new());
    be16(&mut name, &[0, names.len() as i32, 6 + 12 * names.len() as i32]);
    for (id, value) in names {
        let utf16: Vec<u8> = value.encode_utf16().flat_map(u16::to_be_bytes).collect();
        be16(&mut name, &[3, 1, 0x409, id, utf16.len() as i32, text.len() as i32]);
        text.extend(utf16);
    }
    name.extend(text);
    let mut os2 = Vec::new();
    be16(&mut os2, &[4, 600, i32::from(weight), 5, 0]);
    os2.extend_from_slice(&[0; 52]);
    be16(&mut os2, &[if italic { 1 } else { 0x40 }, FIRST, LAST, 800, -200, 0, 800, 200]);
    os2.extend_from_slice(&[0; 18]);
    let mut post = Vec::new();
    be16(&mut post, &[3, 0]);
    post.extend_from_slice(&[0; 28]);
    vec![(b"OS/2", os2), (b"cmap", cmap), (b"glyf", glyf), (b"head", head), (b"hhea", hhea), (b"hmtx", hmtx), (b"loca", loca), (b"maxp", maxp), (b"name", name), (b"post", post)]
}

fn sfnt(tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0, 1, 0, 0];
    be16(&mut out, &[tables.len() as i32, 0, 0, 0]);
    let mut at = 12 + 16 * tables.len();
    for (tag, data) in tables {
        out.extend_from_slice(*tag);
        for n in [0, at as u32, data.len() as u32] {
            out.extend_from_slice(&n.to_be_bytes());
        }
        at += data.len().next_multiple_of(4);
    }
    for (_, data) in tables {
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

pub fn sha256(bytes: &[u8]) -> String {
    crate::models::hex(&sha2::Sha256::digest(bytes))
}

#[derive(Default)]
struct Served {
    files: Mutex<HashMap<String, Arc<Vec<u8>>>>,
    /// Paths that only point somewhere else.
    moved: Mutex<HashMap<String, String>>,
    asked: Mutex<Vec<String>>,
    /// Offline mode goes on just before the next one is sent on.
    then_offline: AtomicBool,
    /// Sends bodies a little at a time while set.
    slow: AtomicBool,
    connections: AtomicUsize,
}

/// A web server on this machine.
pub struct Server {
    served: Arc<Served>,
    port: u16,
    _online: Option<OnlineFixture>,
}

/// Piece and pause of a slow answer.
const PIECE: usize = 16;
const PAUSE: Duration = Duration::from_millis(8);

fn answer(stream: TcpStream, served: &Served) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut stream = stream;
    loop {
        let mut request = String::new();
        if reader.read_line(&mut request)? == 0 {
            return Ok(());
        }
        let mut line = String::new();
        while reader.read_line(&mut line)? > 2 {
            line.clear();
        }
        let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
        served.asked.lock().push(path.clone());
        if let Some(to) = served.moved.lock().get(&path).cloned() {
            if served.then_offline.swap(false, Ordering::Relaxed) {
                crate::offline::set(true);
            }
            write!(stream, "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n")?;
            continue;
        }
        let body = served.files.lock().get(&path).cloned();
        let status = if body.is_some() { "200 OK" } else { "404 Not Found" };
        let body = body.unwrap_or_default();
        write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n", body.len())?;
        if served.slow.load(Ordering::Relaxed) {
            for piece in body.chunks(PIECE) {
                stream.write_all(piece)?;
                stream.flush()?;
                std::thread::sleep(PAUSE);
            }
        } else {
            stream.write_all(&body)?;
        }
    }
}

impl Server {
    pub fn start() -> Self {
        Self::serve(Some(online_fixture()))
    }

    /// For a test that turns offline mode on and off itself.
    pub fn start_with(_: &Switching) -> Self {
        Self::serve(None)
    }

    fn serve(online: Option<OnlineFixture>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = Arc::new(Served::default());
        let shared = served.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let served = shared.clone();
                served.connections.fetch_add(1, Ordering::Relaxed);
                std::thread::spawn(move || {
                    let _ = answer(stream, &served);
                });
            }
        });
        Self { served, port, _online: online }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn put(&self, path: &str, body: impl Into<Vec<u8>>) {
        self.served.files.lock().insert(path.into(), Arc::new(body.into()));
    }

    /// Sends whoever asks for `path` to `to`.
    pub fn send_on(&self, path: &str, to: impl Into<String>) {
        self.served.moved.lock().insert(path.into(), to.into());
    }

    /// Turns offline mode on while answering the next one it sends on.
    pub fn then_offline(&self) {
        self.served.then_offline.store(true, Ordering::Relaxed);
    }

    pub fn slow(&self, on: bool) {
        self.served.slow.store(on, Ordering::Relaxed);
    }

    /// Every path asked for so far.
    pub fn asked(&self) -> Vec<String> {
        self.served.asked.lock().clone()
    }

    /// How often anyone connected so far.
    pub fn connections(&self) -> usize {
        self.served.connections.load(Ordering::Relaxed)
    }

    /// The same server by its other name.
    pub fn url_by_name(&self, path: &str) -> String {
        format!("http://localhost:{}{path}", self.port)
    }

    pub fn net(&self) -> Net {
        Net::new(Hosts { files: vec![self.url("/cdn/{repo}@{ref}/{path}"), self.url("/raw/{repo}/{ref}/{path}")], latest: self.url("/latest/{repo}"), css: self.url("/css2"), subsets: self.url("/subset/"), https_only: false })
    }
}
