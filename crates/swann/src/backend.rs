//! [`RecorderBackend`] for the Swann DVR8-4980 over the verified port-9000
//! protocol and RTSP (docs/protocol). Minimal so far: it backs Test
//! Connection; full live, search and playback integration follow in tasks
//! 6.1, 7.6 and 8.5.
//!
//! The protocol client is blocking with finite socket timeouts (5 s connect,
//! 15 s read), so every call runs on Tokio's blocking pool.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{NaiveDate, NaiveDateTime, TimeZone, Utc};
use recorder_core::backend::Result;
use recorder_core::time::{LocalTime, RecorderClock};
use recorder_core::*;

use crate::client::{self, READ_TIMEOUT};
use crate::msg::{DvrTime, RecordEntry};
use crate::{rtsp, Error};

/// Firmware on which archive search, replay and seek were verified
/// (docs/protocol/archive.md). Other firmware gets them reported unavailable.
pub const VERIFIED_FIRMWARE: &[&str] = &["8.1.0-20211216"];

#[derive(Default)]
pub struct SwannBackend {
    next_handle: AtomicU64,
    open: Mutex<HashSet<SessionHandle>>,
}

pub struct SwannSession {
    control: Arc<Mutex<client::Session>>,
    config: ConnectionConfig,
    creds: Credentials,
    clock: RecorderClock,
    firmware: Option<String>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SwannBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Live and playback handles not yet closed (leak checks).
    pub fn open_handle_count(&self) -> usize {
        lock(&self.open).len()
    }

    /// A playable source for a recording from this backend's search, on its
    /// own replay connection. Blocks briefly (TCP connect): call off the UI
    /// thread.
    pub fn replay_source(
        &self,
        s: &SwannSession,
        id: &RecordingId,
    ) -> Result<crate::replay::ReplaySource> {
        let (ch, start, end) = parse_id(id)
            .ok_or_else(|| BackendError::Protocol("not a recording of this recorder".into()))?;
        crate::replay::ReplaySource::open(s.control.clone(), u32::from(ch.get() - 1), start, end)
            .map_err(Into::into)
    }

    fn new_handle(&self) -> SessionHandle {
        let h = SessionHandle(self.next_handle.fetch_add(1, Ordering::Relaxed) + 1);
        lock(&self.open).insert(h);
        h
    }

    fn close_handle(&self, h: SessionHandle) {
        lock(&self.open).remove(&h);
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| BackendError::Protocol(format!("worker failed: {e}")))?
}

fn io_error(e: &std::io::Error, what: &str) -> BackendError {
    match e.kind() {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => BackendError::Timeout(what.into()),
        _ => BackendError::Unreachable(format!("{what}: {e}")),
    }
}

/// Login rejections (ack codes, `msg::login_ack_meaning`) as distinct errors.
fn login_error(e: Error) -> BackendError {
    match e {
        Error::Io(e) => io_error(&e, "client port"),
        Error::Ack { ack, meaning, .. } => match ack {
            1 | 11 | 12 => BackendError::InvalidCredentials,
            13 | 18 | 19 => BackendError::PermissionDenied(format!(
                "connections from this computer ({meaning})"
            )),
            3 | 10 | 14 | 15 => BackendError::PermissionDenied(format!("sign-in ({meaning})")),
            2 | 17 => BackendError::UnsupportedFirmware(meaning.into()),
            _ => BackendError::Protocol(format!("login rejected with ack {ack} ({meaning})")),
        },
        Error::Protocol(m) => BackendError::Protocol(m),
    }
}

fn query_error(e: Error, what: &str) -> BackendError {
    match e {
        Error::Io(e) => io_error(&e, what),
        other => BackendError::Protocol(format!("{what}: {other}")),
    }
}

/// `8.1.0-20211216` from login reply strings such as `SRV8.1.0-20211216`.
pub fn firmware_version(identity: &[String]) -> Option<String> {
    identity.iter().find_map(|s| {
        s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-'))
            .find_map(|token| {
                let t = token.trim_start_matches(|c: char| c.is_ascii_alphabetic());
                let (ver, date) = t.split_once('-')?;
                let parts: Vec<&str> = ver.split('.').collect();
                let ok = parts.len() == 3
                    && parts
                        .iter()
                        .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
                    && date.len() == 8
                    && date.chars().all(|c| c.is_ascii_digit());
                ok.then(|| t.to_string())
            })
    })
}

pub fn capabilities_for(firmware: Option<&str>) -> Capabilities {
    let verified = firmware.is_some_and(|f| VERIFIED_FIRMWARE.contains(&f));
    let mut notes = Vec::new();
    if !verified {
        notes.push(format!(
            "firmware {} is not verified (verified: {}); recording search and replay are disabled",
            firmware.unwrap_or("unknown"),
            VERIFIED_FIRMWARE.join(", ")
        ));
    }
    notes.push("recording type is not reported by this firmware; shown as Unknown".into());
    notes.push("whether a camera is connected to each channel is not reported yet".into());
    Capabilities {
        model: None,
        firmware: firmware.map(str::to_string),
        live: true,
        archive_search: verified,
        replay: verified,
        seek: verified,
        // From the calendar, verified with search (archive.md).
        archive_bounds: verified,
        event_kinds: false,
        // Main and sub verified on all channels (docs/protocol/live.md).
        verified_live_streams: if verified {
            vec![StreamQuality::Main, StreamQuality::Sub]
        } else {
            Vec::new()
        },
        is_mock: false,
        notes,
    }
}

fn dvr_time(t: NaiveDateTime) -> Result<DvrTime> {
    use chrono::{Datelike, Timelike};
    let year = u16::try_from(t.year())
        .map_err(|_| BackendError::Protocol(format!("year {} out of range", t.year())))?;
    // Month, day and time fields always fit in u8.
    Ok(DvrTime::new(
        year,
        t.month() as u8,
        t.day() as u8,
        t.hour() as u8,
        t.minute() as u8,
        t.second() as u8,
    ))
}

fn naive(t: DvrTime) -> Option<NaiveDateTime> {
    NaiveDate::from_ymd_opt(i32::from(t.year), u32::from(t.month), u32::from(t.day))?.and_hms_opt(
        u32::from(t.hour),
        u32::from(t.minute),
        u32::from(t.second),
    )
}

/// A recorder wall-clock time as UTC. The DVR sends no offset, so a time
/// repeated when clocks go back is taken as the earlier instant, and one in
/// the spring-forward gap as the first valid instant after it.
fn wall_to_utc(clock: &RecorderClock, local: NaiveDateTime) -> Timestamp {
    match clock.to_utc(local) {
        LocalTime::Unique(t) => t,
        LocalTime::Ambiguous { earlier, .. } => earlier,
        LocalTime::Nonexistent => {
            let mut t = local;
            for _ in 0..(4 * 24) {
                t += chrono::Duration::minutes(15);
                if let LocalTime::Unique(u) | LocalTime::Ambiguous { earlier: u, .. } =
                    clock.to_utc(t)
                {
                    return u;
                }
            }
            Utc.from_utc_datetime(&local)
        }
    }
}

const ID_TIME: &str = "%Y%m%dT%H%M%S";

/// Stable id: channel, DVR wall-clock start/end and the record locator
/// (docs/protocol/archive.md, composite key).
fn record_id(ch: ChannelId, e: &RecordEntry) -> Option<RecordingId> {
    Some(RecordingId(format!(
        "swann:{}:{}:{}:{}",
        ch.get(),
        naive(e.start)?.format(ID_TIME),
        naive(e.end)?.format(ID_TIME),
        e.locator()
    )))
}

fn parse_id(id: &RecordingId) -> Option<(ChannelId, NaiveDateTime, NaiveDateTime)> {
    let mut p = id.0.strip_prefix("swann:")?.split(':');
    let ch = ChannelId::new(p.next()?.parse().ok()?)?;
    let start = NaiveDateTime::parse_from_str(p.next()?, ID_TIME).ok()?;
    let end = NaiveDateTime::parse_from_str(p.next()?, ID_TIME).ok()?;
    Some((ch, start, end))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// DVR records for one channel as recordings overlapping `[start, end)`.
fn to_recordings(
    clock: &RecorderClock,
    ch: ChannelId,
    entries: &[RecordEntry],
    start: Timestamp,
    end: Timestamp,
) -> Vec<Recording> {
    entries
        .iter()
        .filter_map(|e| {
            let id = record_id(ch, e)?;
            let s = wall_to_utc(clock, naive(e.start)?);
            let t = wall_to_utc(clock, naive(e.end)?).max(s);
            (s < end && t >= start).then(|| Recording {
                id,
                channel_id: ch,
                start: s,
                end: Some(t),
                kind: RecordingKind::Unknown,
                duration: (t - s).to_std().ok(),
                source_locator: hex(&e.raw),
            })
        })
        .collect()
}

/// Heartbeat interval. The recorder drops a sign-in after somewhere between
/// 5 and 20 s without one, and then refuses replays with ack 1 (measured
/// 2026-12-16, docs/protocol/archive.md "Session keepalive").
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);

/// Keep a sign-in alive while anything (a search, a playing recording)
/// still holds it; ends once the session is dropped.
fn spawn_keepalive(control: std::sync::Weak<Mutex<client::Session>>) {
    let spawned = std::thread::Builder::new()
        .name("dvr-keepalive".into())
        .spawn(move || {
            let step = Duration::from_millis(250);
            let mut waited = Duration::ZERO;
            loop {
                std::thread::sleep(step);
                waited += step;
                let Some(session) = control.upgrade() else {
                    return;
                };
                if waited < KEEPALIVE_INTERVAL {
                    continue;
                }
                waited = Duration::ZERO;
                let result = lock(&session).keepalive();
                if let Err(e) = result {
                    tracing::warn!("recorder heartbeat failed: {e}");
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("no recorder heartbeat thread: {e}");
    }
}

/// Months walked back looking for the oldest recording.
const MAX_CALENDAR_MONTHS: u32 = 60;
/// Empty months, after footage was found, that end the walk.
const EMPTY_MONTHS_TO_STOP: u32 = 3;

/// Every day with recordings on any channel, newest month first, walking
/// back until the archive has clearly ended.
fn calendar_days(session: &mut client::Session, today: NaiveDate) -> Result<Vec<NaiveDate>> {
    use chrono::Datelike;
    let mut days = Vec::new();
    let mut month = today.with_day(1).unwrap_or(today);
    let mut empty_run = 0;
    for _ in 0..MAX_CALENDAR_MONTHS {
        let next = month
            .checked_add_months(chrono::Months::new(1))
            .unwrap_or(month);
        let last = (next - chrono::Duration::days(1)).min(today);
        let start = dvr_time(month.and_hms_opt(0, 0, 0).unwrap_or_default())?;
        let end = dvr_time(last.and_hms_opt(23, 59, 59).unwrap_or_default())?;
        let found = session
            .calendar(0xff, start, end)
            .map_err(|e| query_error(e, "calendar"))?;
        let before = days.len();
        days.extend(found.iter().filter_map(|d| {
            NaiveDate::from_ymd_opt(i32::from(d.year), u32::from(d.month), u32::from(d.day))
        }));
        if days.len() == before {
            empty_run += 1;
            if !days.is_empty() && empty_run >= EMPTY_MONTHS_TO_STOP {
                break;
            }
        } else {
            empty_run = 0;
        }
        match month.checked_sub_months(chrono::Months::new(1)) {
            Some(m) => month = m,
            None => break,
        }
    }
    Ok(days)
}

#[async_trait]
impl RecorderBackend for SwannBackend {
    type Session = SwannSession;

    async fn connect(
        &self,
        config: &ConnectionConfig,
        creds: &Credentials,
    ) -> Result<SwannSession> {
        let clock = RecorderClock::from_name(&config.timezone).map_err(BackendError::Protocol)?;
        let (host, port) = (config.host.clone(), config.client_port);
        let c = creds.clone();
        let session = blocking(move || {
            client::Session::login(&host, port, &c.username, c.expose_password())
                .map_err(login_error)
        })
        .await?;
        let firmware = firmware_version(&session.identity);
        let control = Arc::new(Mutex::new(session));
        spawn_keepalive(Arc::downgrade(&control));
        Ok(SwannSession {
            control,
            config: config.clone(),
            creds: creds.clone(),
            clock,
            firmware,
        })
    }

    async fn get_capabilities(&self, s: &SwannSession) -> Result<Capabilities> {
        Ok(capabilities_for(s.firmware.as_deref()))
    }

    async fn list_channels(&self, _s: &SwannSession) -> Result<Vec<Channel>> {
        Ok(ChannelId::all().map(Channel::default_for).collect())
    }

    /// Checks the stream with an authenticated DESCRIBE; the media layer
    /// opens the stream itself from the returned descriptor.
    async fn open_live_stream(
        &self,
        s: &SwannSession,
        channel: ChannelId,
        quality: StreamQuality,
    ) -> Result<LiveSource> {
        let descriptor = s.config.rtsp_descriptor(channel, quality);
        let d = descriptor.clone();
        let c = s.creds.clone();
        blocking(move || {
            let mut rtsp = rtsp::Client::connect(
                &d.host,
                d.port,
                &c.username,
                c.expose_password(),
                READ_TIMEOUT,
            )
            .map_err(|e| io_error(&e, "RTSP port"))?;
            let url = rtsp.url(&d.path);
            let r = rtsp
                .request("DESCRIBE", &url, &[("Accept", "application/sdp".into())])
                .map_err(|e| io_error(&e, "RTSP DESCRIBE"))?;
            match r.status {
                200 => Ok(()),
                401 => Err(BackendError::InvalidCredentials),
                403 => Err(BackendError::PermissionDenied("live view".into())),
                404 => Err(BackendError::Unsupported(format!(
                    "RTSP path {} not found; check the path template",
                    d.path
                ))),
                code => Err(BackendError::Protocol(format!(
                    "RTSP DESCRIBE answered {code} {}",
                    r.reason
                ))),
            }
        })
        .await?;
        Ok(LiveSource {
            descriptor,
            channel_id: channel,
            quality,
            handle: self.new_handle(),
        })
    }

    async fn close_live_stream(&self, _s: &SwannSession, handle: SessionHandle) -> Result<()> {
        self.close_handle(handle);
        Ok(())
    }

    /// From the calendar (111/102), one month per request as verified
    /// (archive.md): the first day with recordings to the end of the last.
    async fn get_archive_bounds(&self, s: &SwannSession) -> Result<Option<TimeRange>> {
        let clock = s.clock;
        // Look a little past the PC's date: the recorder's clock may be ahead.
        let today = clock.to_local(Utc::now()).date() + chrono::Duration::days(2);
        let control = s.control.clone();
        let days = blocking(move || {
            let mut session = lock(&control);
            calendar_days(&mut session, today)
        })
        .await?;
        let (Some(first), Some(last)) = (days.iter().min(), days.iter().max()) else {
            return Ok(None);
        };
        Ok(Some(TimeRange {
            start: clock.start_of_day(*first),
            end: clock.day_range(*last).1,
        }))
    }

    /// One request per channel and recorder-local day; the DVR returns every
    /// match at once (no paging) with both ends inclusive.
    async fn search_recordings(
        &self,
        s: &SwannSession,
        query: &RecordingQuery,
        cursor: Option<OpaqueCursor>,
    ) -> Result<RecordingPage> {
        if !VERIFIED_FIRMWARE.contains(&s.firmware.as_deref().unwrap_or("")) {
            return Err(BackendError::UnsupportedFirmware(
                s.firmware.clone().unwrap_or_else(|| "unknown".into()),
            ));
        }
        if cursor.is_some() {
            return Err(BackendError::Protocol("this recorder does not page".into()));
        }
        if query.kind.is_some_and(|k| k != RecordingKind::Unknown) {
            return Err(BackendError::Unsupported(
                "filtering by recording type (not reported by this firmware)".into(),
            ));
        }
        if query.start >= query.end {
            return Err(BackendError::Protocol(
                "empty or inverted time range".into(),
            ));
        }
        let clock = s.clock;
        let days = clock.split_by_local_day(query.start, query.end);
        let windows: Vec<(DvrTime, DvrTime)> = days
            .iter()
            .map(|&(a, b)| {
                let last = clock.to_local(b) - chrono::Duration::seconds(1);
                Ok((
                    dvr_time(clock.to_local(a))?,
                    dvr_time(last.max(clock.to_local(a)))?,
                ))
            })
            .collect::<Result<_>>()?;
        let channels = query.channels.clone();
        let control = s.control.clone();
        let entries = blocking(move || {
            let mut session = lock(&control);
            let mut out = Vec::new();
            for ch in channels {
                for &(a, b) in &windows {
                    let found = session
                        .search(u32::from(ch.get() - 1), a, b)
                        .map_err(|e| query_error(e, "search"))?;
                    out.push((ch, found));
                }
            }
            Ok(out)
        })
        .await?;
        let mut seen = HashSet::new();
        let mut items: Vec<Recording> = entries
            .iter()
            .flat_map(|(ch, e)| to_recordings(&clock, *ch, e, query.start, query.end))
            .filter(|r| seen.insert(r.id.clone()))
            .collect();
        items.sort_by_key(|r| (r.start, r.channel_id));
        Ok(RecordingPage {
            items,
            next_cursor: None,
            completeness: Completeness::Complete,
        })
    }

    /// Checks that the DVR replays the recording (reads its first frame) and
    /// returns its descriptor; streaming it is the media layer's job.
    async fn open_recording(
        &self,
        s: &SwannSession,
        id: &RecordingId,
        offset: Duration,
    ) -> Result<PlaybackSource> {
        let (ch, start, end) = parse_id(id)
            .ok_or_else(|| BackendError::Protocol("not a recording of this recorder".into()))?;
        let from = start
            + chrono::Duration::from_std(offset)
                .map_err(|_| BackendError::Protocol("offset out of range".into()))?;
        if from > end {
            return Err(BackendError::Protocol("offset beyond the recording".into()));
        }
        let (a, b) = (dvr_time(from)?, dvr_time(end)?);
        let control = s.control.clone();
        let frames = blocking(move || {
            lock(&control)
                .replay(u32::from(ch.get() - 1), a, b, 1, |_| Ok(()))
                .map(|st| st.frames)
                .map_err(|e| query_error(e, "replay"))
        })
        .await?;
        if frames == 0 {
            return Err(BackendError::RecordingUnavailable);
        }
        Ok(PlaybackSource::Replay {
            descriptor: StreamDescriptor {
                host: s.config.host.clone(),
                port: s.config.client_port,
                path: format!("/replay/{}", id.0),
            },
            handle: self.new_handle(),
        })
    }

    async fn close_recording(&self, _s: &SwannSession, handle: SessionHandle) -> Result<()> {
        self.close_handle(handle);
        Ok(())
    }

    async fn disconnect(&self, s: SwannSession) -> Result<()> {
        if let Ok(m) = Arc::try_unwrap(s.control) {
            let session = m.into_inner().unwrap_or_else(PoisonError::into_inner);
            blocking(move || {
                session.close();
                Ok(())
            })
            .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msg;

    fn london() -> RecorderClock {
        RecorderClock::from_name("Europe/London").expect("tz")
    }

    fn entry(start: DvrTime, end: DvrTime, locator: u8) -> RecordEntry {
        let mut raw = [0u8; msg::RECORD_LEN];
        raw[28] = locator;
        RecordEntry {
            start,
            end,
            type_bytes: [0; 4],
            size: 0,
            raw,
        }
    }

    fn utc(y: i32, m: u32, d: u32, h: u32, mi: u32) -> Timestamp {
        Utc.with_ymd_and_hms(y, m, d, h, mi, 0)
            .single()
            .expect("utc")
    }

    #[test]
    fn firmware_is_found_in_the_login_reply() {
        let id = vec!["junk".to_string(), "SRV8.1.0-20211216".to_string()];
        assert_eq!(firmware_version(&id).as_deref(), Some("8.1.0-20211216"));
        assert_eq!(
            firmware_version(&["V9.0.12-20250101 build".into()]).as_deref(),
            Some("9.0.12-20250101")
        );
        assert_eq!(firmware_version(&["1.2-3".into(), "abcd".into()]), None);
        assert_eq!(firmware_version(&[]), None);
    }

    #[test]
    fn unverified_firmware_disables_archive_with_a_reason() {
        let ok = capabilities_for(Some("8.1.0-20211216"));
        assert!(ok.live && ok.archive_search && ok.replay && !ok.is_mock);
        assert_eq!(ok.verified_live_streams.len(), 2);
        for fw in [Some("9.0.0-20250101"), None] {
            let c = capabilities_for(fw);
            assert!(c.live && !c.archive_search && !c.replay && !c.seek);
            assert!(c.verified_live_streams.is_empty());
            assert!(c.notes[0].contains("not verified"), "{:?}", c.notes);
        }
    }

    #[test]
    fn login_rejections_map_to_distinct_errors() {
        let ack = |ack| Error::Ack {
            msg_type: msg::types::LOGIN,
            ack,
            meaning: msg::login_ack_meaning(ack),
        };
        assert_eq!(login_error(ack(12)), BackendError::InvalidCredentials);
        assert_eq!(login_error(ack(11)), BackendError::InvalidCredentials);
        assert!(
            matches!(login_error(ack(13)), BackendError::PermissionDenied(m) if m.contains("IP filter"))
        );
        assert!(
            matches!(login_error(ack(14)), BackendError::PermissionDenied(m) if m.contains("disabled"))
        );
        assert!(matches!(
            login_error(ack(17)),
            BackendError::UnsupportedFirmware(_)
        ));
        let refused = std::io::Error::from(ErrorKind::ConnectionRefused);
        assert!(matches!(
            login_error(Error::Io(refused)),
            BackendError::Unreachable(_)
        ));
        let slow = std::io::Error::from(ErrorKind::TimedOut);
        assert!(matches!(
            login_error(Error::Io(slow)),
            BackendError::Timeout(_)
        ));
    }

    #[test]
    fn recording_ids_round_trip() {
        let ch = ChannelId::new(3).expect("ch");
        let e = entry(
            DvrTime::new(2026, 12, 16, 9, 5, 7),
            DvrTime::new(2026, 12, 16, 9, 35, 0),
            0xab,
        );
        let id = record_id(ch, &e).expect("id");
        assert_eq!(id.0, "swann:3:20261216T090507:20261216T093500:ab0000000000");
        let (c, s, t) = parse_id(&id).expect("parse");
        assert_eq!((c, naive(e.start), naive(e.end)), (ch, Some(s), Some(t)));
        assert!(parse_id(&RecordingId("mock-1-0".into())).is_none());
    }

    #[test]
    fn wall_clock_records_become_utc_and_are_clipped_to_the_range() {
        let clock = london();
        let ch = ChannelId::new(1).expect("ch");
        let summer = entry(
            DvrTime::new(2026, 7, 1, 10, 0, 0),
            DvrTime::new(2026, 7, 1, 10, 30, 0),
            1,
        );
        let outside = entry(
            DvrTime::new(2026, 7, 1, 8, 0, 0),
            DvrTime::new(2026, 7, 1, 8, 10, 0),
            2,
        );
        let r = to_recordings(
            &clock,
            ch,
            &[summer, outside],
            utc(2026, 7, 1, 8, 30),
            utc(2026, 7, 2, 0, 0),
        );
        assert_eq!(r.len(), 1, "the 08:00 BST record ended before the range");
        assert_eq!(r[0].start, utc(2026, 7, 1, 9, 0), "BST is UTC+1");
        assert_eq!(r[0].duration, Some(Duration::from_secs(1800)));
        assert_eq!(r[0].kind, RecordingKind::Unknown);
    }

    #[test]
    fn clock_change_times_resolve_explicitly() {
        let clock = london();
        // 01:30 happens twice on 2026-10-25: the earlier (BST) instant is used.
        let t = NaiveDate::from_ymd_opt(2026, 10, 25)
            .and_then(|d| d.and_hms_opt(1, 30, 0))
            .expect("t");
        assert_eq!(wall_to_utc(&clock, t), utc(2026, 10, 25, 0, 30));
        // 01:30 never happens on 2026-03-29: the first valid instant after it.
        let gap = NaiveDate::from_ymd_opt(2026, 3, 29)
            .and_then(|d| d.and_hms_opt(1, 30, 0))
            .expect("t");
        assert_eq!(wall_to_utc(&clock, gap), utc(2026, 3, 29, 1, 0));
    }
}
