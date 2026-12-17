# Protocol Discovery Specification

## Purpose

Establishes the gate that proves, with evidence, how the DVR8-4980 exposes archive search and replay before any production backend is built on it.

## Requirements

### Requirement: Verified capability before production backend
The system's production backend SHALL be built only on archive search and replay mechanisms verified against the real recorder, and SHALL NOT be built on guessed URLs, simulated data or the live feed.

#### Scenario: Archive interface unproven
- **WHEN** no archive mechanism has been verified
- **THEN** the real backend reports recording search/replay unavailable and the blocker is documented

### Requirement: Ordered investigation with documented evidence
The investigation SHALL record exact model, firmware and ports; verify live RTSP per channel (main/sub, codecs, authentication, concurrent connections); review vendor documentation and pyswann with licence checks; check for standards-based interfaces such as ONVIF Profile G; and only then, if needed, characterize authorized local VMS traffic on the owner's computer using normal authentication and no bypass or DVR modification. Each confirmed behavior SHALL be documented with firmware version, evidence and sanitized synthetic fixtures.

#### Scenario: Findings recorded
- **WHEN** a mechanism is confirmed
- **THEN** `docs/protocol` records the firmware, transport, query semantics, paging/time limits, codec/container and seek support

### Requirement: Read-only probe proof of concept
A read-only command-line probe SHALL authenticate, list one channel's recordings for a known day, and retrieve or play one clip by a returned identifier, with results compared to the official VMS.

#### Scenario: Compare with VMS
- **WHEN** the probe lists a known day
- **THEN** channel and start/end coverage match the official VMS

### Requirement: Labelled mock backend and release gate
UI development MAY use a mock backend that is clearly labelled in the UI. Production release SHALL be blocked until the real backend passes the device acceptance tests.

#### Scenario: Mock in use
- **WHEN** the mock backend is active
- **THEN** the UI shows a persistent mock-data indicator

### Requirement: No sensitive material in repository or output
Credentials, raw private footage and private network captures SHALL NOT be committed or included in shared diagnostic output.

#### Scenario: Diagnostic export
- **WHEN** a user-initiated diagnostic capture is produced
- **THEN** secrets and authenticated URLs are redacted
