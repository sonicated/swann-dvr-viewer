# Distribution Specification

## Purpose

Defines how the viewer is built, packaged, documented and verified so it runs portably on Windows and Linux.

## Requirements

### Requirement: Portable builds
The project SHALL produce a Windows x86-64 portable ZIP and a Linux x86-64 portable tar.gz or AppImage, requiring no administrator rights or installer, and with no dependence on Python, pyswann, Wine or the Swann application.

#### Scenario: Clean machine
- **WHEN** the Windows ZIP is extracted on a clean machine and run
- **THEN** the application starts without an installer or admin rights

### Requirement: Release documentation and integrity
Releases SHALL include a README (setup, ports, channel selection, limitations, supported firmware, troubleshooting, Linux runtime requirements), SHA-256 checksums, dependency licence notices and build instructions, and Windows builds SHOULD be signed.

#### Scenario: Checksums published
- **WHEN** a release is published
- **THEN** SHA-256 checksums accompany every artifact

### Requirement: Continuous integration and tests
CI SHALL build and run format, clippy and automated tests on Windows and Linux. Automated tests SHALL cover serialization, channel mapping, time conversion, search splitting, pagination, dedup, sorting, cancellation, malformed/oversized/truncated parser input, mock-backend GUI state transitions and a 10,000-row list. Real-hardware tests SHALL be opt-in with credentials from secure local configuration and never exposed in CI logs.

#### Scenario: Hardware tests skipped in CI
- **WHEN** CI runs without hardware configuration
- **THEN** real-device tests are skipped, not failed

### Requirement: Runtime performance and diagnostics
The application SHALL use finite connect/read timeouts (default 5/15 s), bounded memory, queues and concurrency, rotated redacted local logs and no default telemetry, and SHALL target startup within 3 s, first results within 5 s and playback start within 5 s as measured engineering targets.

#### Scenario: Logs redacted
- **WHEN** a connection is logged
- **THEN** no password or authenticated URL appears
