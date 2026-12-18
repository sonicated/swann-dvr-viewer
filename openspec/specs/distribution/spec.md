# Distribution Specification

## Purpose

Defines how the viewer is built, packaged, documented and verified so it runs portably on Windows and Linux.

## Requirements

### Requirement: Portable builds
The project SHALL produce a Windows x86-64 portable ZIP, a Linux x86-64 portable tar.gz or AppImage, and a signed Android APK for arm64-v8a and x86_64 devices. The desktop packages SHALL require no administrator rights or installer, and no build SHALL depend on Python, pyswann, Wine or the Swann application. The APK SHALL install by sideloading on Android 8.0 or later without Google Play or any vendor app, and every release SHALL be signed with the same release key so that a newer APK installs over an older one and keeps its settings.

#### Scenario: Clean machine
- **WHEN** the Windows ZIP is extracted on a clean machine and run
- **THEN** the application starts without an installer or admin rights

#### Scenario: Sideload the APK
- **WHEN** the release APK is opened on an Android 8.0 or later phone that allows installs from that source
- **THEN** the app installs and starts at the setup screen without Google Play

#### Scenario: Upgrade keeps settings
- **WHEN** a newer release APK is installed over an older one
- **THEN** the install succeeds without uninstalling and the saved profile is kept

### Requirement: Release documentation and integrity
Releases SHALL include a README (setup, ports, channel selection, limitations, supported firmware, troubleshooting, Linux runtime requirements, and Android installation, permissions and limitations), SHA-256 checksums, dependency licence notices and build instructions, and the fingerprint of the Android signing certificate. Windows builds SHOULD be signed. The APK SHALL carry the dependency licence notices viewable from the app's About screen.

#### Scenario: Checksums published
- **WHEN** a release is published
- **THEN** SHA-256 checksums accompany every artifact, including the APK

#### Scenario: Verify the APK signer
- **WHEN** a user checks the APK's signing certificate
- **THEN** its SHA-256 fingerprint matches the one published in the README

### Requirement: Continuous integration and tests
CI SHALL build and run format, clippy and automated tests on Windows and Linux, and SHALL cross-compile the shared Rust code for the Android targets, build the Android app, run its lint and unit tests, and run its user-interface tests on an emulator against the demo variant. Automated tests SHALL cover serialization, channel mapping, time conversion, search splitting, pagination, dedup, sorting, cancellation, malformed/oversized/truncated parser input, mock-backend GUI state transitions, a 10,000-row list, and the Android app's navigation, lifecycle stream closing and rotation handling. Real-hardware tests SHALL be opt-in with credentials from secure local configuration and never exposed in CI logs. The Android signing key SHALL be available only to the release workflow and never printed.

#### Scenario: Hardware tests skipped in CI
- **WHEN** CI runs without hardware configuration
- **THEN** real-device tests are skipped, not failed

#### Scenario: Android build on every push
- **WHEN** a commit is pushed
- **THEN** CI builds the Android app and runs its unit and emulator tests, and a failure fails the build

### Requirement: Runtime performance and diagnostics
The application SHALL use finite connect/read timeouts (default 5/15 s), bounded memory, queues and concurrency, rotated redacted local logs and no default telemetry, and SHALL target startup within 3 s, first results within 5 s and playback start within 5 s as measured engineering targets.

#### Scenario: Logs redacted
- **WHEN** a connection is logged
- **THEN** no password or authenticated URL appears
