# Recorder Connection Specification

## Purpose

Defines how the viewer is configured for, authenticates to, and reports on a single Swann DVR, including channel selection and credential handling.

## Requirements

### Requirement: Editable connection profile
The system SHALL let the user configure the recorder address, username, password, HTTP port, client port, RTSP port and path template, and recorder time zone. The address SHALL default to an editable test value and SHALL NOT be hard-coded.

#### Scenario: Change address after DHCP change
- **WHEN** the user edits the address and saves
- **THEN** subsequent connections use the new address without reinstalling or editing files by hand

### Requirement: Test connection reports real capabilities
The system SHALL provide a Test Connection action that authenticates, reports recorder identity and firmware where available, and reports separately whether live viewing, recording search and recording replay are available. A successful live connection alone SHALL NOT be reported as a successful playback capability check.

#### Scenario: Live works but archive unverified
- **WHEN** authentication and live RTSP succeed but no archive interface is available
- **THEN** the result shows live as available and recording search/replay as unavailable with a reason

#### Scenario: Invalid credentials
- **WHEN** the DVR rejects the credentials
- **THEN** the system shows an authentication-specific message and does not retry automatically

#### Scenario: Insufficient permission
- **WHEN** the account lacks live or playback permission
- **THEN** the message names the missing permission and is distinct from invalid credentials, unreachable recorder and unsupported firmware

### Requirement: Channel configuration
The system SHALL support any subset of channels 1–8, not necessarily contiguous, defaulting to four selected in a new profile. It SHALL show device-reported labels and availability where discoverable, otherwise CH1–CH8, allow renaming, and store the selection independently of the device-reported channel count.

#### Scenario: Eight channels with some disconnected
- **WHEN** the user selects eight channels and some have no camera
- **THEN** each such channel appears with an accurate empty/offline state and none is silently ignored

### Requirement: Credential protection
The system SHALL persist only non-secret preferences by default. Password storage SHALL be opt-in and use the platform credential store (Windows Credential Manager, the Linux Secret Service, or on Android a password encrypted with a non-exportable Android Keystore key), prompting each session if none is available, and SHALL NOT fall back to plaintext storage. Passwords and authenticated media URLs SHALL NOT appear in logs, saved shortcuts, process arguments, application-controlled crash dumps or app backups.

#### Scenario: No credential store available
- **WHEN** the user enables password saving on a system without a usable credential store
- **THEN** the system declines to save and prompts for the password each session

#### Scenario: Android backup
- **WHEN** an Android device with a saved password is backed up to the cloud or transferred to a new device
- **THEN** neither the password nor its encryption key is included

### Requirement: Read-only recorder access
The system SHALL NOT change recorder configuration, schedules, storage or users, and SHALL NOT delete recordings.

#### Scenario: Viewing during scheduled recording
- **WHEN** the viewer is live-viewing or playing back
- **THEN** the DVR's own recording continues unaffected
