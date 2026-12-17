//! Minimal read-only RTSP client (OPTIONS/DESCRIBE/SETUP/PLAY/TEARDOWN), used by
//! the probe and the Test Connection live check. Never sends RECORD, ANNOUNCE or
//! SET_PARAMETER (docs/protocol/live.md).
//! All server data is untrusted: header and body sizes are capped.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use base64::Engine;
use md5::{Digest, Md5};

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;
const USER_AGENT: &str = "swann-dvr-viewer/0.1";

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub reason: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

enum Auth {
    None,
    Basic,
    Digest {
        realm: String,
        nonce: String,
        qop: Option<String>,
        opaque: Option<String>,
    },
}

pub struct Client {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    base: String,
    user: String,
    pass: String,
    cseq: u32,
    auth: Auth,
    nc: u32,
    session: Option<String>,
    /// Scheme of the first 401 challenge seen, if any (e.g. `Digest`).
    pub challenged_with: Option<String>,
}

fn md5_hex(s: &str) -> String {
    let d = Md5::digest(s.as_bytes());
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn param(h: &str, key: &str) -> Option<String> {
    let lower = h.to_ascii_lowercase();
    let idx = lower.find(&format!("{key}="))?;
    let rest = &h[idx + key.len() + 1..];
    if let Some(r) = rest.strip_prefix('"') {
        r.find('"').map(|e| r[..e].to_string())
    } else {
        Some(rest.split([',', ' ']).next().unwrap_or("").to_string())
    }
}

impl Client {
    pub fn connect(
        host: &str,
        port: u16,
        user: &str,
        pass: &str,
        timeout: Duration,
    ) -> std::io::Result<Self> {
        let addr = (host, port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| std::io::Error::other("address did not resolve"))?;
        let s = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
        s.set_read_timeout(Some(timeout))?;
        s.set_write_timeout(Some(timeout))?;
        Ok(Self {
            reader: BufReader::new(s.try_clone()?),
            writer: s,
            base: format!("rtsp://{host}:{port}"),
            user: user.into(),
            pass: pass.into(),
            cseq: 0,
            auth: Auth::None,
            nc: 0,
            session: None,
            challenged_with: None,
        })
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    fn auth_header(&mut self, method: &str, uri: &str) -> Option<String> {
        match &self.auth {
            Auth::None => None,
            Auth::Basic => {
                let t = base64::engine::general_purpose::STANDARD
                    .encode(format!("{}:{}", self.user, self.pass));
                Some(format!("Basic {t}"))
            }
            Auth::Digest {
                realm,
                nonce,
                qop,
                opaque,
            } => {
                let ha1 = md5_hex(&format!("{}:{realm}:{}", self.user, self.pass));
                let ha2 = md5_hex(&format!("{method}:{uri}"));
                let mut h = format!(
                    "Digest username=\"{}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\"",
                    self.user
                );
                if qop
                    .as_deref()
                    .is_some_and(|q| q.split(',').any(|x| x.trim() == "auth"))
                {
                    self.nc += 1;
                    let nc = format!("{:08x}", self.nc);
                    let cnonce = format!(
                        "{:016x}",
                        std::process::id() as u64 ^ (self.nc as u64) << 20
                    );
                    let resp = md5_hex(&format!("{ha1}:{nonce}:{nc}:{cnonce}:auth:{ha2}"));
                    h.push_str(&format!(
                        ", qop=auth, nc={nc}, cnonce=\"{cnonce}\", response=\"{resp}\""
                    ));
                } else {
                    let resp = md5_hex(&format!("{ha1}:{nonce}:{ha2}"));
                    h.push_str(&format!(", response=\"{resp}\""));
                }
                if let Some(o) = opaque {
                    h.push_str(&format!(", opaque=\"{o}\""));
                }
                Some(h)
            }
        }
    }

    fn send(
        &mut self,
        method: &str,
        uri: &str,
        extra: &[(&str, String)],
    ) -> std::io::Result<Response> {
        self.cseq += 1;
        let mut req = format!(
            "{method} {uri} RTSP/1.0\r\nCSeq: {}\r\nUser-Agent: {USER_AGENT}\r\n",
            self.cseq
        );
        if let Some(a) = self.auth_header(method, uri) {
            req.push_str(&format!("Authorization: {a}\r\n"));
        }
        if let Some(s) = &self.session {
            req.push_str(&format!("Session: {s}\r\n"));
        }
        for (k, v) in extra {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        self.writer.write_all(req.as_bytes())?;
        self.read_response()
    }

    /// Send a request, answering one 401 challenge if needed.
    pub fn request(
        &mut self,
        method: &str,
        uri: &str,
        extra: &[(&str, String)],
    ) -> std::io::Result<Response> {
        let r = self.send(method, uri, extra)?;
        if r.status != 401 || !matches!(self.auth, Auth::None) {
            return Ok(r);
        }
        let challenges: Vec<&str> = r
            .headers
            .get("www-authenticate")
            .map(|s| s.split('\n').collect())
            .unwrap_or_default();
        self.challenged_with = challenges
            .first()
            .map(|c| c.split_whitespace().next().unwrap_or("?").to_string());
        if let Some(d) = challenges
            .iter()
            .find(|c| c.trim_start().to_ascii_lowercase().starts_with("digest"))
        {
            self.auth = Auth::Digest {
                realm: param(d, "realm").unwrap_or_default(),
                nonce: param(d, "nonce").unwrap_or_default(),
                qop: param(d, "qop"),
                opaque: param(d, "opaque"),
            };
        } else if challenges
            .iter()
            .any(|c| c.trim_start().to_ascii_lowercase().starts_with("basic"))
        {
            self.auth = Auth::Basic;
        } else {
            return Ok(r);
        }
        self.send(method, uri, extra)
    }

    fn read_response(&mut self) -> std::io::Result<Response> {
        // Skip any interleaved RTP frames that arrive before the reply.
        loop {
            let buf = self.reader.fill_buf()?;
            if buf.is_empty() {
                return Err(std::io::Error::other("connection closed"));
            }
            if buf[0] == b'$' {
                self.read_interleaved()?;
            } else {
                break;
            }
        }
        let mut head = Vec::new();
        loop {
            let mut line = Vec::new();
            let n = (&mut self.reader)
                .take(MAX_HEADER_BYTES as u64)
                .read_until(b'\n', &mut line)?;
            if n == 0 {
                return Err(std::io::Error::other("connection closed in headers"));
            }
            head.extend_from_slice(&line);
            if head.len() > MAX_HEADER_BYTES {
                return Err(std::io::Error::other("response headers too large"));
            }
            if line == b"\r\n" || line == b"\n" {
                break;
            }
        }
        let text = String::from_utf8_lossy(&head);
        let mut lines = text.lines();
        let status_line = lines.next().unwrap_or("");
        let mut parts = status_line.splitn(3, ' ');
        let proto = parts.next().unwrap_or("");
        if !proto.starts_with("RTSP/") {
            return Err(std::io::Error::other("not an RTSP response"));
        }
        let status = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let reason = parts.next().unwrap_or("").to_string();
        let mut headers: HashMap<String, String> = HashMap::new();
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                let k = k.trim().to_ascii_lowercase();
                let v = v.trim().to_string();
                headers
                    .entry(k)
                    .and_modify(|e| {
                        e.push('\n');
                        e.push_str(&v)
                    })
                    .or_insert(v);
            }
        }
        let len: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if len > MAX_BODY_BYTES {
            return Err(std::io::Error::other("response body too large"));
        }
        let mut body = vec![0u8; len];
        self.reader.read_exact(&mut body)?;
        Ok(Response {
            status,
            reason,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        })
    }

    /// Read one `$`-framed interleaved packet; returns (channel, payload length).
    pub fn read_interleaved(&mut self) -> std::io::Result<(u8, usize)> {
        let mut hdr = [0u8; 4];
        self.reader.read_exact(&mut hdr)?;
        if hdr[0] != b'$' {
            return Err(std::io::Error::other("expected interleaved frame"));
        }
        let len = u16::from_be_bytes([hdr[2], hdr[3]]) as usize;
        let mut sink = vec![0u8; len];
        self.reader.read_exact(&mut sink)?;
        Ok((hdr[1], len))
    }

    /// Peek whether the next item is an interleaved frame.
    pub fn next_is_frame(&mut self) -> std::io::Result<bool> {
        let buf = self.reader.fill_buf()?;
        if buf.is_empty() {
            return Err(std::io::Error::other("connection closed"));
        }
        Ok(buf[0] == b'$')
    }

    pub fn skip_response(&mut self) -> std::io::Result<()> {
        self.read_response().map(|_| ())
    }

    pub fn set_session(&mut self, s: Option<String>) {
        self.session = s.map(|v| v.split(';').next().unwrap_or("").trim().to_string());
    }
}

/// Extract per-media codec info from SDP: (control, encoding, fmtp present).
pub fn sdp_media(sdp: &str) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    for l in sdp.lines() {
        let l = l.trim();
        if let Some(m) = l.strip_prefix("m=") {
            out.push((
                m.split(' ').next().unwrap_or("").to_string(),
                String::new(),
                String::new(),
            ));
        } else if let Some(r) = l.strip_prefix("a=rtpmap:") {
            if let Some(last) = out.last_mut() {
                last.1 = r.split_once(' ').map(|x| x.1).unwrap_or(r).to_string();
            }
        } else if let Some(c) = l.strip_prefix("a=control:") {
            if let Some(last) = out.last_mut() {
                last.2 = c.to_string();
            }
        }
    }
    out
}
