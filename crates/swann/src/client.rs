//! Minimal blocking client (used by the probe; the async backend comes later).
//! Read-only: only login, heartbeat, calendar, search, replay and download.

use std::io::Write;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::frame::{read_message, write_request, Message};
use crate::media::{Frame, FrameReader};
use crate::msg::{self, types, CalendarDay, DvrTime, RecordEntry};
use crate::{proto, Error, Result};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const READ_TIMEOUT: Duration = Duration::from_secs(15);

pub struct Session {
    addr: SocketAddr,
    control: TcpStream,
    seq: Arc<AtomicU32>,
    pub session_key: u32,
    /// Printable strings from the login reply (model/firmware identity).
    pub identity: Vec<String>,
    /// (type, subtype, ack, payload length) of each start-up status reply.
    pub bootstrap: Vec<(u16, u16, u16, usize)>,
    /// Raw 890/611 reply (per-channel status; layout not yet decoded).
    pub channel_status: Option<Vec<u8>>,
}

/// What to send after login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartUp {
    /// 439 client info plus the status queries VMS sends (default).
    Full,
    /// Login only (used to test whether the extra steps are required).
    LoginOnly,
}

fn connect(addr: &SocketAddr) -> Result<TcpStream> {
    let s = TcpStream::connect_timeout(addr, CONNECT_TIMEOUT)?;
    s.set_read_timeout(Some(READ_TIMEOUT))?;
    s.set_write_timeout(Some(READ_TIMEOUT))?;
    s.set_nodelay(true)?;
    Ok(s)
}

/// Ack 0 is a result, ack 1 is "nothing found" for search and calendar
/// queries, anything else is an error.
fn classify_query_reply(m: Message, msg_type: u16) -> Result<Option<Message>> {
    match m.header.ack {
        0 => Ok(Some(m)),
        1 => Ok(None),
        ack => Err(Error::Ack {
            msg_type,
            ack,
            meaning: "request rejected",
        }),
    }
}

impl Session {
    /// Log in without the VMS start-up queries, which the DVR does not need
    /// (archive.md). Use [`Session::login_with`] and [`StartUp::Full`] to
    /// also fetch the channel status block.
    pub fn login(host: &str, port: u16, user: &str, pass: &str) -> Result<Self> {
        Self::login_with(host, port, user, pass, StartUp::LoginOnly)
    }

    pub fn login_with(
        host: &str,
        port: u16,
        user: &str,
        pass: &str,
        startup: StartUp,
    ) -> Result<Self> {
        let addr = (host, port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| Error::Protocol("address did not resolve".into()))?;
        let mut control = connect(&addr)?;
        let seq = Arc::new(AtomicU32::new(1));
        let s = seq.fetch_add(1, Ordering::Relaxed);
        write_request(
            &mut control,
            types::LOGIN,
            0,
            s,
            &msg::login_payload(user, pass)?,
        )?;
        let reply = read_message(&mut control)?;
        if reply.header.msg_type != types::LOGIN {
            return proto(format!(
                "unexpected login reply type {}",
                reply.header.msg_type
            ));
        }
        if reply.header.ack != 0 {
            return Err(Error::Ack {
                msg_type: types::LOGIN,
                ack: reply.header.ack,
                meaning: msg::login_ack_meaning(reply.header.ack),
            });
        }
        let mut session = Self {
            addr,
            control,
            seq,
            session_key: msg::session_key(&reply.payload)?,
            identity: msg::login_reply_strings(&reply.payload),
            bootstrap: Vec::new(),
            channel_status: None,
        };
        if startup == StartUp::Full {
            // VMS registers itself as a client, then sends empty status queries.
            let s = session.next_seq();
            write_request(
                &mut session.control,
                types::CLIENT_INFO,
                0,
                s,
                &msg::client_info_payload("VMS"),
            )?;
            session.bootstrap()?;
        }
        Ok(session)
    }

    fn next_seq(&self) -> u32 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    /// Send a request and return its reply whatever its ack, skipping
    /// unsolicited messages (alarm reports, heartbeat replies) in between.
    fn request_any_ack(&mut self, msg_type: u16, subtype: u16, payload: &[u8]) -> Result<Message> {
        let seq = self.next_seq();
        write_request(&mut self.control, msg_type, subtype, seq, payload)?;
        for _ in 0..64 {
            let m = read_message(&mut self.control)?;
            if m.header.msg_type == msg_type && m.header.seq == seq {
                return Ok(m);
            }
        }
        proto(format!("no reply to type {msg_type} after 64 messages"))
    }

    /// The empty status queries VMS sends straight after login (archive.md).
    fn bootstrap(&mut self) -> Result<()> {
        let steps = [
            (types::STATUS, types::STATUS_CHANNELS),
            (types::STATUS, types::STATUS_DEVICE),
            (types::QUERY_PARAM, types::PARAM_SYSTEM_BASE),
            (types::UNKNOWN_626, 0),
        ];
        for (t, sub) in steps {
            let m = self.request_any_ack(t, sub, &[])?;
            self.bootstrap.push((t, sub, m.header.ack, m.payload.len()));
            if (t, sub) == (types::STATUS, types::STATUS_CHANNELS) {
                self.channel_status = Some(m.payload);
            }
        }
        Ok(())
    }

    pub fn heartbeat(&mut self) -> Result<()> {
        let seq = self.next_seq();
        write_request(&mut self.control, types::HEARTBEAT, 0, seq, &[])
    }

    /// Heartbeat and wait for its reply. The recorder drops a sign-in that
    /// sends none for somewhere between 5 and 20 seconds (later media
    /// requests are refused with ack 1), so call this every few seconds.
    pub fn keepalive(&mut self) -> Result<()> {
        let m = self.request_any_ack(types::HEARTBEAT, 0, &[])?;
        match m.header.ack {
            0 => Ok(()),
            ack => Err(Error::Ack {
                msg_type: types::HEARTBEAT,
                ack,
                meaning: "heartbeat rejected",
            }),
        }
    }

    /// Days with recordings. An empty result comes back as ack 1, which is
    /// returned here as an empty list (archive.md, "Empty results").
    pub fn calendar(
        &mut self,
        channel_mask: u32,
        start: DvrTime,
        end: DvrTime,
    ) -> Result<Vec<CalendarDay>> {
        let payload = msg::calendar_payload(channel_mask, start, end);
        match self.request_empty_ok(types::CALENDAR, types::CALENDAR_SUB, &payload)? {
            Some(m) => msg::parse_calendar(&m.payload),
            None => Ok(Vec::new()),
        }
    }

    /// Recordings on one channel (0-based index) overlapping `[start, end]`,
    /// both ends inclusive. No paging: the DVR returns every match at once.
    pub fn search(
        &mut self,
        channel_index: u32,
        start: DvrTime,
        end: DvrTime,
    ) -> Result<Vec<RecordEntry>> {
        self.search_with_mask(channel_index, start, end, msg::ALL_TYPES)
    }

    /// As [`Session::search`] with an explicit type mask. On firmware
    /// 8.1.0-20211216 only the default mask is accepted; other masks are
    /// rejected with ack 1, which is indistinguishable from "no records".
    pub fn search_with_mask(
        &mut self,
        channel_index: u32,
        start: DvrTime,
        end: DvrTime,
        type_mask: u32,
    ) -> Result<Vec<RecordEntry>> {
        let mut p = msg::search_payload(channel_index, start, end);
        p[20..24].copy_from_slice(&type_mask.to_le_bytes());
        match self.request_empty_ok(types::SEARCH, types::SEARCH_SUB, &p)? {
            Some(m) => msg::parse_search(&m.payload),
            None => Ok(Vec::new()),
        }
    }

    /// A request whose "nothing found" answer is ack 1: `None` for that,
    /// the reply for ack 0, an error otherwise.
    fn request_empty_ok(
        &mut self,
        msg_type: u16,
        subtype: u16,
        payload: &[u8],
    ) -> Result<Option<Message>> {
        let m = self.request_any_ack(msg_type, subtype, payload)?;
        classify_query_reply(m, msg_type)
    }

    /// Live stream over port 9000 (`stream` 0 = main, 1 = sub).
    pub fn live(
        &self,
        channel_index: u32,
        stream: u32,
        max_frames: u64,
        mut on_frame: impl FnMut(&Frame) -> Result<()>,
    ) -> Result<MediaStats> {
        let r = self.open_media(
            types::LIVE,
            &msg::live_payload(channel_index, stream, self.session_key),
        )?;
        pump(r, u64::MAX, Some(max_frames), &mut on_frame)
    }

    fn open_media(&self, msg_type: u16, payload: &[u8]) -> Result<FrameReader<TcpStream>> {
        let ctx =
            |step: &str, e: Error| Error::Protocol(format!("media type {msg_type}: {step}: {e}"));
        let mut s = connect(&self.addr).map_err(|e| ctx("connect", e))?;
        let seq = self.next_seq();
        write_request(&mut s, msg_type, 0, seq, payload).map_err(|e| ctx("send", e))?;
        let m = read_message(&mut s).map_err(|e| ctx("awaiting ack", e))?;
        let h = m.header;
        if h.msg_type != msg_type || h.ack != 0 {
            return Err(Error::Ack {
                msg_type,
                ack: h.ack,
                meaning: "media request rejected",
            });
        }
        Ok(FrameReader::new(s))
    }

    /// Download one record, calling `on_frame` per frame. `max_bytes` bounds the transfer.
    pub fn download(
        &self,
        rec: &RecordEntry,
        context: u64,
        max_bytes: u64,
        mut on_frame: impl FnMut(&Frame) -> Result<()>,
    ) -> Result<MediaStats> {
        let r = self.open_media(
            types::DOWNLOAD,
            &msg::download_payload(self.session_key, rec, context),
        )?;
        pump(r, max_bytes, None, &mut on_frame)
    }

    /// Replay a channel from `start` for at most `max_frames` frames.
    pub fn replay(
        &self,
        channel_index: u32,
        start: DvrTime,
        end: DvrTime,
        max_frames: u64,
        mut on_frame: impl FnMut(&Frame) -> Result<()>,
    ) -> Result<MediaStats> {
        let r = self.open_replay(channel_index, start, end)?;
        pump(r, u64::MAX, Some(max_frames), &mut on_frame)
    }

    /// Open a replay of a channel from `start` to `end` on its own
    /// connection; frames are read from the returned reader.
    pub fn open_replay(
        &self,
        channel_index: u32,
        start: DvrTime,
        end: DvrTime,
    ) -> Result<FrameReader<TcpStream>> {
        let mut r = self.open_media(
            types::REPLAY,
            &msg::replay_payload(self.session_key, channel_index, start, end),
        )?;
        // The recorder sends nothing until the client starts the flow (122/121).
        let seq = self.next_seq();
        write_request(
            r.get_mut(),
            types::REPLAY_CONTROL,
            types::REPLAY_START_SUB,
            seq,
            &[],
        )?;
        Ok(r)
    }

    pub fn close(mut self) {
        let _ = self.control.flush();
        let _ = self.control.shutdown(std::net::Shutdown::Both);
    }
}

#[derive(Debug, Default, Clone)]
pub struct MediaStats {
    pub frames: u64,
    pub keyframes: u64,
    pub h264_bytes: u64,
    pub wire_bytes: u64,
    pub width: u16,
    pub height: u16,
    pub ended_by_marker: bool,
    pub dropped_frames: u64,
    pub stopped_early: bool,
}

fn pump(
    mut r: FrameReader<TcpStream>,
    max_bytes: u64,
    max_frames: Option<u64>,
    on_frame: &mut impl FnMut(&Frame) -> Result<()>,
) -> Result<MediaStats> {
    let mut st = MediaStats::default();
    while let Some(f) = r.next_frame()? {
        st.frames += 1;
        st.keyframes += u64::from(f.kind == b'I');
        st.h264_bytes += f.h264.len() as u64;
        st.width = f.width;
        st.height = f.height;
        on_frame(&f)?;
        if r.bytes_read > max_bytes || max_frames.is_some_and(|m| st.frames >= m) {
            st.stopped_early = true;
            break;
        }
    }
    st.wire_bytes = r.bytes_read;
    st.ended_by_marker = r.ended;
    st.dropped_frames = r.dropped_frames;
    Ok(st)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Header;

    fn reply(ack: u16) -> Message {
        Message {
            header: Header {
                version: 0,
                extension_words: 0,
                ack,
                msg_type: types::SEARCH,
                subtype: types::SEARCH_SUB,
                payload_len: 0,
                seq: 7,
            },
            payload: Vec::new(),
        }
    }

    #[test]
    fn query_ack_1_means_empty() {
        assert!(classify_query_reply(reply(0), types::SEARCH)
            .expect("ack 0")
            .is_some());
        assert!(classify_query_reply(reply(1), types::SEARCH)
            .expect("ack 1")
            .is_none());
        assert!(matches!(
            classify_query_reply(reply(11), types::SEARCH),
            Err(Error::Ack { ack: 11, .. })
        ));
    }
}
