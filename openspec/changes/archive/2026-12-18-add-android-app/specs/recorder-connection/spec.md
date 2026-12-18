## MODIFIED Requirements

### Requirement: Credential protection
The system SHALL persist only non-secret preferences by default. Password storage SHALL be opt-in and use the platform credential store (Windows Credential Manager, the Linux Secret Service, or on Android a password encrypted with a non-exportable Android Keystore key), prompting each session if none is available, and SHALL NOT fall back to plaintext storage. Passwords and authenticated media URLs SHALL NOT appear in logs, saved shortcuts, process arguments, application-controlled crash dumps or app backups.

#### Scenario: No credential store available
- **WHEN** the user enables password saving on a system without a usable credential store
- **THEN** the system declines to save and prompts for the password each session

#### Scenario: Android backup
- **WHEN** an Android device with a saved password is backed up to the cloud or transferred to a new device
- **THEN** neither the password nor its encryption key is included
