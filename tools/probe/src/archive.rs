//! `probe archive`: read-only proof of concept for archive search and retrieval
//! (task 3.5). Logs in on port 9000, lists the month's recording days and one
//! day's recordings for one channel, and optionally downloads or replays one.
//! Downloads go to the git-ignored `captures/` directory as raw H.264.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use chrono::{Datelike, Local, NaiveDate};
use swann::client::{MediaStats, Session};
use swann::msg::DvrTime;

use crate::{local_secret, password, usage};

struct Args {
    host: String,
    port: u16,
    user: String,
    channel: u8,
    date: NaiveDate,
    download: Option<usize>,
    replay: Option<usize>,
}

fn parse() -> Args {
    let mut a = Args {
        host: recorder_core::ConnectionConfig::default().host,
        port: 9000,
        user: local_secret("user").unwrap_or_else(|| "admin".into()),
        channel: 1,
        date: Local::now().date_naive(),
        download: None,
        replay: None,
    };
    let mut it = std::env::args().skip(2);
    while let Some(flag) = it.next() {
        let v = it.next().unwrap_or_else(|| usage());
        match flag.as_str() {
            "--host" => a.host = v,
            "--port" => a.port = v.parse().unwrap_or_else(|_| usage()),
            "--user" => a.user = v,
            "--channel" => {
                a.channel = v
                    .parse()
                    .ok()
                    .filter(|c| (1..=8).contains(c))
                    .unwrap_or_else(|| usage())
            }
            "--date" => {
                a.date = NaiveDate::parse_from_str(&v, "%Y-%m-%d").unwrap_or_else(|_| usage())
            }
            "--download" => {
                a.download = Some(
                    v.parse()
                        .ok()
                        .filter(|&n| n >= 1)
                        .unwrap_or_else(|| usage()),
                )
            }
            "--replay" => {
                a.replay = Some(
                    v.parse()
                        .ok()
                        .filter(|&n| n >= 1)
                        .unwrap_or_else(|| usage()),
                )
            }
            _ => usage(),
        }
    }
    a
}

fn day_bounds(d: NaiveDate) -> (DvrTime, DvrTime) {
    let (y, m, day) = (d.year() as u16, d.month() as u8, d.day() as u8);
    (
        DvrTime::new(y, m, day, 0, 0, 0),
        DvrTime::new(y, m, day, 23, 59, 59),
    )
}

fn month_bounds(d: NaiveDate) -> (DvrTime, DvrTime) {
    let first = d.with_day(1).unwrap_or(d);
    let next = if d.month() == 12 {
        NaiveDate::from_ymd_opt(d.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(d.year(), d.month() + 1, 1)
    };
    let last = next.and_then(|n| n.pred_opt()).unwrap_or(d);
    (day_bounds(first).0, day_bounds(last).1)
}

fn seconds(t: &DvrTime) -> i64 {
    i64::from(t.hour) * 3600 + i64::from(t.minute) * 60 + i64::from(t.second)
}

fn print_stats(label: &str, st: &MediaStats, expected: Option<u32>) {
    println!("\n## {label}\n");
    println!(
        "- frames: {} ({} keyframes), resolution {}x{}",
        st.frames, st.keyframes, st.width, st.height
    );
    println!(
        "- H.264 bytes: {}, wire bytes: {}",
        st.h264_bytes, st.wire_bytes
    );
    if let Some(e) = expected {
        println!(
            "- record size from search: {e} (H.264/record = {:.3})",
            st.h264_bytes as f64 / f64::from(e.max(1))
        );
    }
    println!(
        "- ended by end-of-stream marker: {}; stopped early: {}; dropped partial frames: {}",
        st.ended_by_marker, st.stopped_early, st.dropped_frames
    );
}

pub fn main() {
    let a = parse();
    let pass = password();
    println!("# Archive probe report\n");
    println!(
        "- host: {}:{} user: {} channel: CH{} date: {}",
        a.host, a.port, a.user, a.channel, a.date
    );
    println!(
        "- read-only: login, calendar (111), search (112), optional download (131) / replay (121)"
    );

    let mut s = match Session::login(&a.host, a.port, &a.user, &pass) {
        Ok(s) => s,
        Err(e) => {
            println!("\nLOGIN FAILED: {e}");
            std::process::exit(1);
        }
    };
    drop(pass);
    println!(
        "\n## Login\n\n- ok; session key {:#x}; client registration (439) sent",
        s.session_key
    );
    println!(
        "- start-up status replies (type, sub, ack, bytes): {:?}",
        s.bootstrap
    );
    let ident: Vec<_> = s
        .identity
        .iter()
        .filter(|x| x.len() <= 64)
        .take(8)
        .collect();
    println!("- identity strings: {ident:?}");

    let ch_index = u32::from(a.channel - 1);
    let (ms, me) = month_bounds(a.date);
    match s.calendar(1u32 << ch_index, ms, me) {
        Ok(days) => {
            let list: Vec<String> = days
                .iter()
                .map(|d| format!("{:04}-{:02}-{:02}", d.year, d.month, d.day))
                .collect();
            println!(
                "\n## Calendar {ms} .. {me}\n\n- days with recordings ({}): {}",
                list.len(),
                list.join(", ")
            );
        }
        Err(e) => println!("\n## Calendar\n\n- FAILED: {e}"),
    }

    let (ds, de) = day_bounds(a.date);
    let recs = match s.search(ch_index, ds, de) {
        Ok(r) => r,
        Err(e) => {
            println!("\n## Search\n\n- FAILED: {e}");
            s.close();
            std::process::exit(1);
        }
    };
    println!(
        "\n## Search CH{} {ds} .. {de}: {} record(s)\n",
        a.channel,
        recs.len()
    );
    println!("| # | Start | End | Secs | Size (bytes) | Type bytes | Locator |\n|---|---|---|---|---|---|---|");
    for (i, r) in recs.iter().enumerate() {
        println!(
            "| {} | {} | {} | {} | {} | {} | {} |",
            i + 1,
            r.start,
            r.end,
            seconds(&r.end) - seconds(&r.start),
            r.size,
            r.type_bytes
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            r.locator()
        );
    }
    if recs.len() == 16 {
        println!("\nNOTE: exactly 16 records, possibly a page limit (see task 3.6).");
    }
    if let Some(last) = recs.last() {
        // Paging hint: search again starting just after the last record's start.
        let after = DvrTime {
            second: last.start.second.saturating_add(1).min(59),
            ..last.start
        };
        match s.search(ch_index, after, de) {
            Ok(more) => println!(
                "\nPaging check: searching again from {after} returned {} record(s){}.",
                more.len(),
                more.first()
                    .map(|r| format!(", first starts {}", r.start))
                    .unwrap_or_default()
            ),
            Err(e) => println!("\nPaging check failed: {e}"),
        }
    }

    if let Some(n) = a.replay {
        match recs.get(n - 1) {
            None => println!("\n--replay {n}: no such record"),
            Some(r) => match s.replay(ch_index, r.start, de, 150, |_| Ok(())) {
                Ok(st) => print_stats(
                    &format!("Replay from #{n} start {} (first 150 frames)", r.start),
                    &st,
                    None,
                ),
                Err(e) => println!("\n## Replay #{n}\n\n- FAILED: {e}"),
            },
        }
    }

    if let Some(n) = a.download {
        match recs.get(n - 1) {
            None => println!("\n--download {n}: no such record"),
            Some(r) => {
                // Bytes 76..84 are unexplained: try zero first, then a non-zero value.
                for (attempt, context) in [(1, 0u64), (2, 0x0000_0221_b647_d640u64)] {
                    let dir = PathBuf::from("captures");
                    let _ = std::fs::create_dir_all(&dir);
                    let path = dir.join(format!(
                        "clip-ch{}-{:04}{:02}{:02}-{:02}{:02}{:02}.h264",
                        a.channel,
                        r.start.year,
                        r.start.month,
                        r.start.day,
                        r.start.hour,
                        r.start.minute,
                        r.start.second
                    ));
                    let mut w = match File::create(&path) {
                        Ok(f) => BufWriter::new(f),
                        Err(e) => {
                            println!("\ncannot create {}: {e}", path.display());
                            break;
                        }
                    };
                    let cap = u64::from(r.size).saturating_mul(2).saturating_add(8 << 20);
                    let res = s.download(r, context, cap, |f| {
                        w.write_all(&f.h264).map_err(Into::into)
                    });
                    let _ = w.flush();
                    let label = format!(
                        "Download #{n} attempt {attempt} (context {context:#x}) {} .. {}",
                        r.start, r.end
                    );
                    match res {
                        Ok(st) => {
                            print_stats(&label, &st, Some(r.size));
                            if st.frames > 0 {
                                println!("- saved: {} (raw H.264; open with VLC)", path.display());
                                break;
                            }
                        }
                        Err(e) => println!("\n## {label}\n\n- FAILED: {e}"),
                    }
                }
            }
        }
    }
    let _ = s.heartbeat();
    s.close();
    println!("\nDone.");
}
