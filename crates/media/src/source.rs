//! Sources of H.264 access units.

use std::time::Duration;

use crate::{AccessUnit, MediaError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Unit(AccessUnit),
    /// Nothing arrived within the timeout.
    Pending,
    End,
}

/// Live RTSP, DVR replay or a downloaded clip.
pub trait Source: Send {
    /// The next access unit. Must return within about `timeout` (with
    /// [`Next::Pending`] if nothing arrived) so pause, seek and stop stay
    /// responsive.
    fn next(&mut self, timeout: Duration) -> Result<Next, MediaError>;

    fn can_seek(&self) -> bool {
        false
    }

    /// Reposition so the next unit is the keyframe at or before `to`, or the
    /// first keyframe after it. The DVR does this by reopening the replay at
    /// the new time.
    fn seek(&mut self, _to: Duration) -> Result<(), MediaError> {
        Err(MediaError::Unsupported("seek"))
    }
}

/// Access units held in memory, e.g. a downloaded clip.
#[derive(Debug, Clone)]
pub struct MemorySource {
    units: Vec<AccessUnit>,
    pos: usize,
}

impl MemorySource {
    pub fn new(units: Vec<AccessUnit>) -> Self {
        Self { units, pos: 0 }
    }
}

impl Source for MemorySource {
    fn next(&mut self, _timeout: Duration) -> Result<Next, MediaError> {
        match self.units.get(self.pos) {
            Some(u) => {
                self.pos += 1;
                Ok(Next::Unit(u.clone()))
            }
            None => Ok(Next::End),
        }
    }

    fn can_seek(&self) -> bool {
        true
    }

    fn seek(&mut self, to: Duration) -> Result<(), MediaError> {
        let mut at_or_before = None;
        let mut after = None;
        for (i, u) in self.units.iter().enumerate().filter(|(_, u)| u.keyframe) {
            match u.pts {
                Some(p) if p <= to => at_or_before = Some(i),
                Some(_) if after.is_none() => after = Some(i),
                _ => {}
            }
        }
        self.pos = at_or_before.or(after).unwrap_or(self.units.len());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(ms: u64, keyframe: bool) -> AccessUnit {
        AccessUnit {
            data: vec![],
            keyframe,
            pts: Some(Duration::from_millis(ms)),
        }
    }

    fn next_pts(s: &mut MemorySource) -> Option<u64> {
        match s.next(Duration::ZERO).expect("next") {
            Next::Unit(u) => u.pts.map(|p| p.as_millis() as u64),
            _ => None,
        }
    }

    #[test]
    fn seek_goes_to_keyframe_at_or_before_target() {
        let mut s = MemorySource::new(vec![
            unit(1000, true),
            unit(1100, false),
            unit(1200, true),
            unit(1300, false),
        ]);
        s.seek(Duration::from_millis(1250)).expect("seek");
        assert_eq!(next_pts(&mut s), Some(1200));
        s.seek(Duration::from_millis(1200)).expect("seek");
        assert_eq!(next_pts(&mut s), Some(1200));
        s.seek(Duration::from_millis(5)).expect("seek");
        assert_eq!(next_pts(&mut s), Some(1000), "before start: first keyframe");
        s.seek(Duration::from_secs(60)).expect("seek");
        assert_eq!(next_pts(&mut s), Some(1200), "past end: last keyframe");
    }

    #[test]
    fn ends_after_last_unit() {
        let mut s = MemorySource::new(vec![unit(0, true)]);
        assert!(matches!(s.next(Duration::ZERO), Ok(Next::Unit(_))));
        assert_eq!(s.next(Duration::ZERO), Ok(Next::End));
        assert_eq!(
            MemorySource::new(vec![]).next(Duration::ZERO),
            Ok(Next::End)
        );
    }
}
