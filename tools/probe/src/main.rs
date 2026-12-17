//! Read-only diagnostic CLI for protocol discovery (development only).
//!
//! It never changes recorder settings. Passwords come from the
//! `SWANN_PASSWORD` environment variable or a no-echo prompt and are never
//! printed; RTSP URLs are built without credentials.

mod archive;
mod connect;
mod investigate;
mod save;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use recorder_core::{ChannelId, ConnectionConfig, StreamQuality};
use swann::rtsp;

struct Args {
    host: String,
    rtsp_port: u16,
    http_port: u16,
    user: String,
    seconds: u64,
    channels: Vec<ChannelId>,
}

pub(crate) fn usage() -> ! {
    eprintln!(
        "usage: probe live [--host H] [--rtsp-port 554] [--http-port 85] [--user admin]\n\
         \x20                 [--channels 1-8|1,2,3] [--seconds 10]\n\
         \x20      probe archive [--host H] [--port 9000] [--user admin] [--channel 1]\n\
         \x20                 [--date YYYY-MM-DD] [--download N] [--replay N]\n\
         \x20      probe investigate [--host H] [--port 9000] [--month YYYY-MM]\n\
         \x20      probe connect [--host H] [--port 9000] [--rtsp-port 554] [--user admin]\n\
         \x20                 [--channels 1-4]   # the viewer's Test Connection checks\n\
         \x20      probe save --channel 2 --from \"YYYY-MM-DD HH:MM:SS\" --to \"...\" --out file.h264\n\
         password: SWANN_PASSWORD env var, otherwise prompted (not echoed)"
    );
    std::process::exit(2)
}

fn parse_channels(s: &str) -> Vec<ChannelId> {
    let mut out = Vec::new();
    for part in s.split(',') {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        let (Ok(a), Ok(b)) = (a.trim().parse::<u8>(), b.trim().parse::<u8>()) else {
            usage()
        };
        out.extend((a..=b).filter_map(ChannelId::new));
    }
    out
}

fn parse_args() -> Args {
    let mut it = std::env::args().skip(2);
    let d = ConnectionConfig::default();
    let mut a = Args {
        host: d.host,
        rtsp_port: d.rtsp_port,
        http_port: d.http_port,
        user: local_secret("user").unwrap_or_else(|| "admin".into()),
        seconds: 10,
        channels: ChannelId::all().collect(),
    };
    while let Some(flag) = it.next() {
        let v = it.next().unwrap_or_else(|| usage());
        match flag.as_str() {
            "--host" => a.host = v,
            "--rtsp-port" => a.rtsp_port = v.parse().unwrap_or_else(|_| usage()),
            "--http-port" => a.http_port = v.parse().unwrap_or_else(|_| usage()),
            "--user" => a.user = v,
            "--seconds" => a.seconds = v.parse::<u64>().unwrap_or_else(|_| usage()).clamp(1, 120),
            "--channels" => a.channels = parse_channels(&v),
            _ => usage(),
        }
    }
    a
}

/// Git-ignored local secrets file read by the probe (see probe.local.toml.example).
pub(crate) const SECRETS_FILE: &str = "probe.local.toml";

/// Value of `key = "..."` from the local secrets file, if present and non-empty.
pub(crate) fn local_secret(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(SECRETS_FILE).ok()?;
    text.lines().find_map(|line| {
        let (k, v) = line.split_once('=')?;
        if k.trim() != key {
            return None;
        }
        let v = v.trim();
        let v = v
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(v);
        (!v.is_empty()).then(|| v.to_string())
    })
}

/// Password from `SWANN_PASSWORD`, then `probe.local.toml`, then a no-echo prompt.
pub(crate) fn password() -> String {
    if let Ok(p) = std::env::var("SWANN_PASSWORD") {
        return p;
    }
    if let Some(p) = local_secret("password") {
        eprintln!("(password read from {SECRETS_FILE})");
        return p;
    }
    rpassword::prompt_password("DVR password (not shown): ").unwrap_or_else(|e| {
        eprintln!("could not read password: {e}");
        std::process::exit(2)
    })
}

/// Read-only GET / on the HTTP port: report status line, Server header and <title>.
fn http_banner(host: &str, port: u16) {
    println!("\n## HTTP {host}:{port} (GET /, no credentials)");
    let res = (|| -> std::io::Result<String> {
        let addr = std::net::ToSocketAddrs::to_socket_addrs(&(host, port))?
            .next()
            .ok_or_else(|| std::io::Error::other("no address"))?;
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        write!(
            s,
            "GET / HTTP/1.0\r\nHost: {host}\r\nUser-Agent: swann-dvr-viewer-probe/0.1\r\n\r\n"
        )?;
        let mut buf = Vec::new();
        let _ = s.take(64 * 1024).read_to_end(&mut buf);
        Ok(String::from_utf8_lossy(&buf).into_owned())
    })();
    match res {
        Err(e) => println!("- error: {e}"),
        Ok(text) => {
            println!("- status: {}", text.lines().next().unwrap_or("(none)"));
            for l in text.lines().take_while(|l| !l.is_empty()) {
                let lower = l.to_ascii_lowercase();
                if lower.starts_with("server:")
                    || lower.starts_with("www-authenticate:")
                    || lower.starts_with("location:")
                {
                    println!("- {l}");
                }
            }
            let lower = text.to_ascii_lowercase();
            if let (Some(a), Some(b)) = (lower.find("<title>"), lower.find("</title>")) {
                if b > a {
                    println!("- title: {}", text[a + 7..b].trim());
                }
            }
        }
    }
}

fn resolve_control(base_url: &str, content_base: Option<&str>, control: &str) -> String {
    if control.starts_with("rtsp://") {
        control.to_string()
    } else if control.is_empty() || control == "*" {
        content_base.unwrap_or(base_url).to_string()
    } else {
        let base = content_base.unwrap_or(base_url);
        format!("{}/{}", base.trim_end_matches('/'), control)
    }
}

struct DescribeResult {
    status: String,
    media: Vec<(String, String, String)>,
    public: Option<String>,
    server: Option<String>,
    auth_scheme: String,
}

fn describe(a: &Args, pass: &str, path: &str) -> Result<DescribeResult, String> {
    let mut c = rtsp::Client::connect(&a.host, a.rtsp_port, &a.user, pass, Duration::from_secs(15))
        .map_err(|e| format!("connect: {e}"))?;
    let url = c.url(path);
    let opt = c
        .request("OPTIONS", &url, &[])
        .map_err(|e| format!("OPTIONS: {e}"))?;
    let r = c
        .request("DESCRIBE", &url, &[("Accept", "application/sdp".into())])
        .map_err(|e| format!("DESCRIBE: {e}"))?;
    let auth_scheme = match &c.challenged_with {
        Some(s) if r.status == 401 => format!("{s} (rejected)"),
        Some(s) => format!("{s} (accepted)"),
        None => "none requested".into(),
    };
    Ok(DescribeResult {
        status: format!("{} {}", r.status, r.reason),
        media: if r.status == 200 {
            rtsp::sdp_media(&r.body)
        } else {
            vec![]
        },
        public: opt.header("public").map(str::to_string),
        server: r
            .header("server")
            .or(opt.header("server"))
            .map(str::to_string),
        auth_scheme,
    })
}

#[derive(Default)]
struct StreamStats {
    packets: u64,
    bytes: u64,
    first_packet_ms: Option<u128>,
    error: Option<String>,
}

fn stream(host: &str, port: u16, user: &str, pass: &str, path: &str, secs: u64) -> StreamStats {
    let mut st = StreamStats::default();
    let r = (|| -> Result<(), String> {
        let mut c = rtsp::Client::connect(host, port, user, pass, Duration::from_secs(15))
            .map_err(|e| e.to_string())?;
        let url = c.url(path);
        let d = c
            .request("DESCRIBE", &url, &[("Accept", "application/sdp".into())])
            .map_err(|e| format!("DESCRIBE: {e}"))?;
        if d.status != 200 {
            return Err(format!("DESCRIBE {} {}", d.status, d.reason));
        }
        let media = rtsp::sdp_media(&d.body);
        let video = media
            .iter()
            .find(|m| m.0 == "video")
            .ok_or("no video track in SDP")?;
        let track = resolve_control(&url, d.header("content-base"), &video.2);
        let s = c
            .request(
                "SETUP",
                &track,
                &[("Transport", "RTP/AVP/TCP;unicast;interleaved=0-1".into())],
            )
            .map_err(|e| format!("SETUP: {e}"))?;
        if s.status != 200 {
            return Err(format!("SETUP {} {}", s.status, s.reason));
        }
        c.set_session(s.header("session").map(str::to_string));
        let started = Instant::now();
        let p = c
            .request("PLAY", &url, &[("Range", "npt=0.000-".into())])
            .map_err(|e| format!("PLAY: {e}"))?;
        if p.status != 200 {
            return Err(format!("PLAY {} {}", p.status, p.reason));
        }
        let deadline = started + Duration::from_secs(secs);
        while Instant::now() < deadline {
            if c.next_is_frame().map_err(|e| format!("read: {e}"))? {
                let (_ch, len) = c.read_interleaved().map_err(|e| format!("read: {e}"))?;
                st.packets += 1;
                st.bytes += len as u64;
                st.first_packet_ms
                    .get_or_insert(started.elapsed().as_millis());
            } else {
                c.skip_response().map_err(|e| format!("read: {e}"))?;
            }
        }
        let _ = c.request("TEARDOWN", &url, &[]);
        Ok(())
    })();
    st.error = r.err();
    st
}

fn concurrent(a: &Args, pass: &str, quality: StreamQuality, chans: &[ChannelId]) {
    let cfg = ConnectionConfig {
        host: a.host.clone(),
        rtsp_port: a.rtsp_port,
        ..Default::default()
    };
    println!(
        "\n## Concurrent {:?} streams: {} channel(s) for {} s (TCP interleaved)",
        quality,
        chans.len(),
        a.seconds
    );
    if chans.is_empty() {
        println!("- skipped: no channel returned 200 for this stream");
        return;
    }
    println!(
        "| Channel | Path | Packets | kbit/s | First packet | Result |\n|---|---|---|---|---|---|"
    );
    let handles: Vec<_> = chans
        .iter()
        .enumerate()
        .map(|(i, &ch)| {
            let path = cfg.rtsp_descriptor(ch, quality).path;
            let (host, port, user, pass, secs) = (
                a.host.clone(),
                a.rtsp_port,
                a.user.clone(),
                pass.to_string(),
                a.seconds,
            );
            std::thread::spawn(move || {
                // Bounded, staggered start rather than all at once.
                std::thread::sleep(Duration::from_millis(250 * i as u64));
                let st = stream(&host, port, &user, &pass, &path, secs);
                (ch, path, st)
            })
        })
        .collect();
    for h in handles {
        match h.join() {
            Ok((ch, path, st)) => println!(
                "| {ch} | {path} | {} | {} | {} | {} |",
                st.packets,
                st.bytes * 8 / 1000 / a.seconds.max(1),
                st.first_packet_ms
                    .map(|m| format!("{m} ms"))
                    .unwrap_or_else(|| "-".into()),
                st.error.as_deref().unwrap_or("ok")
            ),
            Err(_) => println!("| ? | ? | - | - | - | thread panicked |"),
        }
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("live") => live_main(),
        Some("archive") => archive::main(),
        Some("investigate") => investigate::main(),
        Some("connect") => connect::main(),
        Some("save") => save::main(),
        _ => usage(),
    }
}

fn live_main() {
    let a = parse_args();
    let pass = password();
    let cfg = ConnectionConfig {
        host: a.host.clone(),
        rtsp_port: a.rtsp_port,
        ..Default::default()
    };

    println!("# Live probe report\n");
    println!(
        "- host: {} (RTSP {}, HTTP {})",
        a.host, a.rtsp_port, a.http_port
    );
    println!("- user: {}", a.user);
    println!(
        "- channels: {:?}",
        a.channels.iter().map(|c| c.get()).collect::<Vec<_>>()
    );
    println!("- note: read-only; no settings changed; credentials not printed");

    http_banner(&a.host, a.http_port);

    println!("\n## RTSP DESCRIBE per channel and stream\n");
    println!("| Channel | Path | Status | Media (type: encoding) | Auth |\n|---|---|---|---|---|");
    let mut ok_main = Vec::new();
    let mut ok_sub = Vec::new();
    let mut public = None;
    let mut server = None;
    for &ch in &a.channels {
        for q in [StreamQuality::Main, StreamQuality::Sub] {
            let path = cfg.rtsp_descriptor(ch, q).path;
            match describe(&a, &pass, &path) {
                Ok(d) => {
                    let media = d
                        .media
                        .iter()
                        .map(|m| format!("{}: {}", m.0, m.1))
                        .collect::<Vec<_>>()
                        .join(", ");
                    println!(
                        "| {ch} | {path} | {} | {} | {} |",
                        d.status, media, d.auth_scheme
                    );
                    if d.status.starts_with("200") {
                        if q == StreamQuality::Main {
                            ok_main.push(ch)
                        } else {
                            ok_sub.push(ch)
                        }
                    }
                    public = public.or(d.public);
                    server = server.or(d.server);
                }
                Err(e) => println!("| {ch} | {path} | error | {e} | - |"),
            }
        }
    }
    println!(
        "\n- RTSP Server header: {}",
        server.as_deref().unwrap_or("(none)")
    );
    println!(
        "- RTSP OPTIONS Public: {}",
        public.as_deref().unwrap_or("(none)")
    );

    concurrent(&a, &pass, StreamQuality::Sub, &ok_sub);
    concurrent(&a, &pass, StreamQuality::Main, &ok_main);
    println!("\nDone.");
}
