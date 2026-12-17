//! `probe save`: replay a time range on one channel and write the H.264 to a
//! file (read-only). Replay runs at real-time speed.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::time::{Duration, Instant};

use swann::client::Session;
use swann::msg::DvrTime;

fn parse_time(s: &str) -> Option<DvrTime> {
    let t = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok()?;
    use chrono::{Datelike, Timelike};
    Some(DvrTime::new(
        u16::try_from(t.year()).ok()?,
        t.month() as u8,
        t.day() as u8,
        t.hour() as u8,
        t.minute() as u8,
        t.second() as u8,
    ))
}

fn micros(t: DvrTime) -> i64 {
    chrono::NaiveDate::from_ymd_opt(i32::from(t.year), u32::from(t.month), u32::from(t.day))
        .and_then(|d| d.and_hms_opt(u32::from(t.hour), u32::from(t.minute), u32::from(t.second)))
        .map_or(0, |n| n.and_utc().timestamp_micros())
}

pub fn main() {
    let mut host = crate::local_secret("host").unwrap_or_else(|| "192.168.1.100".into());
    let mut port = 9000u16;
    let mut user = crate::local_secret("user").unwrap_or_else(|| "admin".into());
    let (mut channel, mut from, mut to, mut out) = (None, None, None, None);
    let mut it = std::env::args().skip(2);
    while let Some(flag) = it.next() {
        let v = it.next().unwrap_or_else(|| crate::usage());
        match flag.as_str() {
            "--host" => host = v,
            "--port" => port = v.parse().unwrap_or_else(|_| crate::usage()),
            "--user" => user = v,
            "--channel" => channel = v.parse::<u32>().ok().filter(|c| (1..=8).contains(c)),
            "--from" => from = parse_time(&v),
            "--to" => to = parse_time(&v),
            "--out" => out = Some(v),
            _ => crate::usage(),
        }
    }
    let (Some(channel), Some(from), Some(to), Some(out)) = (channel, from, to, out) else {
        crate::usage()
    };
    let pass = crate::password();
    let mut s = Session::login(&host, port, &user, &pass).unwrap_or_else(|e| {
        eprintln!("login failed: {e}");
        std::process::exit(1)
    });
    let mut r = s.open_replay(channel - 1, from, to).unwrap_or_else(|e| {
        eprintln!("replay refused: {e}");
        std::process::exit(1)
    });
    let mut w = BufWriter::new(File::create(&out).unwrap_or_else(|e| {
        eprintln!("cannot create {out}: {e}");
        std::process::exit(1)
    }));
    let end_us = micros(to);
    let (mut frames, mut first, mut last) = (0u64, None, 0i64);
    let mut beat = Instant::now();
    loop {
        if beat.elapsed() >= Duration::from_secs(5) {
            let _ = s.keepalive();
            beat = Instant::now();
        }
        let f = match r.next_frame() {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => {
                eprintln!("replay stopped: {e}");
                break;
            }
        };
        let ts = i64::try_from(f.timestamp_us).unwrap_or(i64::MAX);
        if ts > end_us {
            break;
        }
        if w.write_all(&f.h264).is_err() {
            eprintln!("write failed");
            break;
        }
        frames += 1;
        first.get_or_insert(ts);
        last = ts;
    }
    let _ = w.flush();
    let span = first.map_or(0.0, |f| (last - f) as f64 / 1e6);
    let fps = if span > 0.0 {
        (frames.saturating_sub(1)) as f64 / span
    } else {
        0.0
    };
    println!("saved {out}: {frames} frames over {span:.1} s ({fps:.2} fps)");
    s.close();
}
