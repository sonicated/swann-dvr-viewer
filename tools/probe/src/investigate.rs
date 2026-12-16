//! `probe investigate`: read-only experiments for task 3.6 (paging, boundaries,
//! record types, seek, session cleanup, start-up requirements, clocks).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, Timelike, Utc};
use swann::client::{Session, StartUp};
use swann::msg::{DvrTime, RecordEntry};

use crate::{local_secret, password, usage};

fn to_naive(t: &DvrTime) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(i32::from(t.year), u32::from(t.month), u32::from(t.day))
        .and_then(|d| d.and_hms_opt(u32::from(t.hour), u32::from(t.minute), u32::from(t.second)))
        .unwrap_or_default()
}

fn from_naive(n: NaiveDateTime) -> DvrTime {
    DvrTime::new(
        n.year() as u16,
        n.month() as u8,
        n.day() as u8,
        n.hour() as u8,
        n.minute() as u8,
        n.second() as u8,
    )
}

fn day(d: NaiveDate) -> (DvrTime, DvrTime) {
    let s = d.and_hms_opt(0, 0, 0).unwrap_or_default();
    (from_naive(s), from_naive(s + Duration::seconds(86_399)))
}

fn utc(us: u64) -> String {
    DateTime::<Utc>::from_timestamp_micros(us as i64)
        .map(|t| t.format("%Y-%m-%d %H:%M:%S%.3f UTC").to_string())
        .unwrap_or_else(|| "invalid".into())
}

fn includes(recs: &[RecordEntry], r: &RecordEntry) -> bool {
    recs.iter().any(|x| x.locator() == r.locator())
}

fn first_frame_ts(
    s: &Session,
    ch: u32,
    start: DvrTime,
    end: DvrTime,
) -> Result<Option<u64>, String> {
    let mut ts = None;
    s.replay(ch, start, end, 1, |f| {
        ts = Some(f.timestamp_us);
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    Ok(ts)
}

pub fn main() {
    let mut host = recorder_core::ConnectionConfig::default().host;
    let mut port = 9000u16;
    let mut user = local_secret("user").unwrap_or_else(|| "admin".into());
    let mut month = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap_or_default();
    let mut it = std::env::args().skip(2);
    while let Some(f) = it.next() {
        let v = it.next().unwrap_or_else(|| usage());
        match f.as_str() {
            "--host" => host = v,
            "--port" => port = v.parse().unwrap_or_else(|_| usage()),
            "--user" => user = v,
            "--month" => {
                month = NaiveDate::parse_from_str(&format!("{v}-01"), "%Y-%m-%d")
                    .unwrap_or_else(|_| usage())
            }
            _ => usage(),
        }
    }
    let pass = password();
    println!(
        "# Investigation report (task 3.6)\n\n- host {host}:{port}, month {}",
        month.format("%Y-%m")
    );
    let mut s = match Session::login_with(&host, port, &user, &pass, StartUp::Full) {
        Ok(s) => s,
        Err(e) => {
            println!("LOGIN FAILED: {e}");
            std::process::exit(1)
        }
    };

    // A. Clocks: live frame timestamp vs this PC.
    println!("\n## A. Clocks");
    let pc_before = Utc::now();
    let mut live_ts = None;
    match s.live(0, 1, 1, |f| {
        live_ts = Some(f.timestamp_us);
        Ok(())
    }) {
        Ok(st) => {
            let pc = pc_before.timestamp_micros() as u64;
            if let Some(t) = live_ts {
                println!(
                    "- live CH1 sub frame: {} ({}x{}); PC clock {}",
                    utc(t),
                    st.width,
                    st.height,
                    utc(pc)
                );
                println!(
                    "- DVR frame clock minus PC clock: {:+.1} s",
                    (t as f64 - pc as f64) / 1e6
                );
            }
        }
        Err(e) => println!("- live over 9000 failed: {e}"),
    }

    // B. Calendar per channel.
    println!("\n## B. Calendar per channel");
    let next_month = if month.month() == 12 {
        NaiveDate::from_ymd_opt(month.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(month.year(), month.month() + 1, 1)
    }
    .unwrap_or(month);
    let (ms, _) = day(month);
    let (_, me) = day(next_month.pred_opt().unwrap_or(month));
    let mut days_by_ch: BTreeMap<u32, Vec<NaiveDate>> = BTreeMap::new();
    for ch in 0..8u32 {
        match s.calendar(1 << ch, ms, me) {
            Ok(days) => {
                let list: Vec<String> = days
                    .iter()
                    .map(|d| format!("{:02}(flags {:#010x})", d.day, d.flags))
                    .collect();
                println!("- CH{}: {} day(s) {}", ch + 1, days.len(), list.join(" "));
                days_by_ch.insert(
                    ch,
                    days.iter()
                        .filter_map(|d| {
                            NaiveDate::from_ymd_opt(
                                i32::from(d.year),
                                u32::from(d.month),
                                u32::from(d.day),
                            )
                        })
                        .collect(),
                );
            }
            Err(e) => println!("- CH{}: calendar failed: {e}", ch + 1),
        }
    }
    let all_mask: u32 = 0xff;
    if let Ok(days) = s.calendar(all_mask, ms, me) {
        println!("- all channels mask 0xff: {} day(s)", days.len());
    }

    // C. Paging: per-day counts, multi-day counts, traversal.
    println!("\n## C. Paging and search limits");
    let mut best: Option<(u32, NaiveDate, usize)> = None;
    let mut all_records: BTreeMap<u32, Vec<RecordEntry>> = BTreeMap::new();
    for (&ch, days) in &days_by_ch {
        let mut per_day = Vec::new();
        let mut union = BTreeSet::new();
        for &d in days {
            let (a, b) = day(d);
            match s.search(ch, a, b) {
                Ok(r) => {
                    per_day.push(format!("{}:{}", d.day(), r.len()));
                    if best.is_none_or(|x| r.len() > x.2) {
                        best = Some((ch, d, r.len()));
                    }
                    for x in &r {
                        union.insert(x.locator());
                    }
                    all_records.entry(ch).or_default().extend(r);
                }
                Err(e) => per_day.push(format!("{}:ERR {e}", d.day())),
            }
        }
        let span = match (days.first(), days.last()) {
            (Some(f), Some(l)) => s
                .search(ch, day(*f).0, day(*l).1)
                .map(|r| r.len())
                .map_err(|e| e.to_string()),
            _ => Ok(0),
        };
        println!(
            "- CH{}: per-day [{}], union {} unique; one search over all days -> {:?}",
            ch + 1,
            per_day.join(", "),
            union.len(),
            span
        );
    }
    // Traversal on the busiest channel across the whole month.
    if let Some((ch, _, _)) = best {
        let started = Instant::now();
        let mut seen = BTreeSet::new();
        let mut cursor = ms;
        let mut rounds = 0;
        let mut repeated = false;
        while rounds < 200 {
            rounds += 1;
            let page = match s.search(ch, cursor, me) {
                Ok(p) => p,
                Err(e) => {
                    println!("- traversal error: {e}");
                    break;
                }
            };
            let new: Vec<_> = page.iter().filter(|r| seen.insert(r.locator())).collect();
            let Some(last) = page.last() else { break };
            if new.is_empty() {
                // Only already-seen records: advance past the last start.
                let next = from_naive(to_naive(&last.start) + Duration::seconds(1));
                if next <= cursor {
                    repeated = true;
                    break;
                }
                cursor = next;
                if page.len() < 16 && page.iter().all(|r| r.start < cursor) {
                    break;
                }
                continue;
            }
            cursor = last.start;
        }
        let total = all_records
            .get(&ch)
            .map(|v| v.iter().map(|r| r.locator()).collect::<BTreeSet<_>>().len());
        println!(
            "- traversal CH{} over the month: {} unique records in {rounds} searches ({:.1} s), per-day union {:?}, stuck cursor: {repeated}",
            ch + 1,
            seen.len(),
            started.elapsed().as_secs_f64(),
            total
        );
    }

    // D. Record-type mask.
    println!("\n## D. Record-type mask (busiest channel/day)");
    if let Some((ch, d, n)) = best {
        let (a, b) = day(d);
        println!("- CH{} {d}: {n} records with mask 0xFFFFFFFF", ch + 1);
        let types: BTreeSet<String> = all_records
            .get(&ch)
            .map(|v| {
                v.iter()
                    .map(|r| r.type_bytes.iter().map(|x| format!("{x:02x}")).collect())
                    .collect()
            })
            .unwrap_or_default();
        println!("- distinct type bytes on this channel: {types:?}");
        for bit in 0..12 {
            match s.search_with_mask(ch, a, b, 1 << bit) {
                Ok(r) => println!("  - mask 1<<{bit:<2} -> {} records", r.len()),
                Err(e) => println!("  - mask 1<<{bit:<2} -> error {e}"),
            }
        }
    }

    // E. Boundaries using one record.
    println!("\n## E. Range boundaries");
    let sample = best.and_then(|(ch, d, _)| {
        let (a, b) = day(d);
        s.search(ch, a, b)
            .ok()
            .and_then(|r| r.get(r.len() / 2).cloned())
            .map(|r| (ch, r))
    });
    if let Some((ch, r)) = &sample {
        let st = to_naive(&r.start);
        let en = to_naive(&r.end);
        println!(
            "- sample CH{} {} .. {} ({})",
            ch + 1,
            r.start,
            r.end,
            r.locator()
        );
        let cases = [
            ("[start, start]", st, st),
            (
                "[start-60s, start-1s]",
                st - Duration::seconds(60),
                st - Duration::seconds(1),
            ),
            ("[start-60s, start]", st - Duration::seconds(60), st),
            (
                "[start+5s, start+6s] (inside)",
                st + Duration::seconds(5),
                st + Duration::seconds(6),
            ),
            ("[end, end+60s]", en, en + Duration::seconds(60)),
            (
                "[end+1s, end+60s]",
                en + Duration::seconds(1),
                en + Duration::seconds(60),
            ),
        ];
        for (label, a, b) in cases {
            match s.search(*ch, from_naive(a), from_naive(b)) {
                Ok(res) => println!(
                    "  - {label}: {} records, sample included: {}",
                    res.len(),
                    includes(&res, r)
                ),
                Err(e) => println!("  - {label}: error {e}"),
            }
        }
    }

    // F. Channel without a camera.
    println!("\n## F. Channel without camera (CH5)");
    let (a, b) = day(best.map(|x| x.1).unwrap_or(month));
    match s.search(4, a, b) {
        Ok(r) => println!("- CH5 search: {} records", r.len()),
        Err(e) => println!("- CH5 search error: {e}"),
    }

    // G. Seek / replay start semantics and recording-time vs frame-time.
    println!("\n## G. Replay start and seek");
    if let Some((ch, r)) = &sample {
        let st = to_naive(&r.start);
        let (_, de) = day(st.date());
        let t0 = first_frame_ts(&s, *ch, r.start, de);
        let t15 = first_frame_ts(&s, *ch, from_naive(st + Duration::seconds(15)), de);
        let gap = first_frame_ts(&s, *ch, from_naive(st - Duration::seconds(120)), de);
        match (&t0, &t15) {
            (Ok(Some(a)), Ok(Some(b))) => {
                let local_as_utc = st.and_utc().timestamp_micros() as f64;
                println!("- from record start: first frame {}", utc(*a));
                println!(
                    "- frame time minus record local time (read as UTC): {:+.1} s",
                    (*a as f64 - local_as_utc) / 1e6
                );
                println!(
                    "- from start+15s: first frame {} (delta {:+.2} s)",
                    utc(*b),
                    (*b as f64 - *a as f64) / 1e6
                );
            }
            other => println!("- replay failed: {other:?}"),
        }
        match gap {
            Ok(Some(g)) => println!(
                "- from 120 s before record (gap): first frame {} ({:+.1} s vs record start frame)",
                utc(g),
                t0.as_ref()
                    .ok()
                    .and_then(|x| *x)
                    .map(|a| (g as f64 - a as f64) / 1e6)
                    .unwrap_or(f64::NAN)
            ),
            Ok(None) => println!("- from a gap: no frames (stream ended)"),
            Err(e) => println!("- from a gap: error {e}"),
        }
    }

    // H. Session cleanup: repeated and concurrent replays.
    println!("\n## H. Session cleanup");
    if let Some((ch, r)) = &sample {
        let (_, de) = day(to_naive(&r.start).date());
        let mut ok = 0;
        let started = Instant::now();
        for _ in 0..12 {
            if s.replay(*ch, r.start, de, 5, |_| Ok(())).is_ok() {
                ok += 1;
            }
        }
        println!(
            "- 12 sequential replays (5 frames, then disconnect): {ok}/12 ok in {:.1} s",
            started.elapsed().as_secs_f64()
        );
        let s_ref = &s;
        let res: Vec<String> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..2u32)
                .map(|i| {
                    let start = r.start;
                    sc.spawn(move || {
                        s_ref
                            .replay(i, start, de, 20, |_| Ok(()))
                            .map(|st| st.frames)
                            .map_err(|e| e.to_string())
                    })
                })
                .collect();
            hs.into_iter()
                .map(|h| format!("{:?}", h.join().unwrap_or(Err("panic".into()))))
                .collect()
        });
        println!("- 2 concurrent replays (CH1, CH2, 20 frames): {res:?}");
    }

    // I. Are the start-up steps required?
    println!("\n## I. Login without 439/status queries");
    match Session::login_with(&host, port, &user, &pass, StartUp::LoginOnly) {
        Ok(mut s2) => {
            let search = s2
                .search(0, a, b)
                .map(|r| r.len())
                .map_err(|e| e.to_string());
            let replay = match &sample {
                Some((ch, r)) => s2
                    .replay(*ch, r.start, b, 5, |_| Ok(()))
                    .map(|st| st.frames)
                    .map_err(|e| e.to_string()),
                None => Err("no sample".into()),
            };
            println!("- search: {search:?}; replay 5 frames: {replay:?}");
            s2.close();
        }
        Err(e) => println!("- login-only failed: {e}"),
    }
    drop(pass);
    let _ = s.heartbeat();
    s.close();
    println!("\nDone.");
}
