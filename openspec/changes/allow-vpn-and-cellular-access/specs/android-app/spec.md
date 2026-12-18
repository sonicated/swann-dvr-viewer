# Spec Delta

## MODIFIED Requirements

### Requirement: Local network operation
The app SHALL connect only to the configured recorder address and SHALL send no data to any other host, including analytics or crash-reporting services. It SHALL use the operating system's available routes, including a VPN over Wi-Fi or cellular, without requiring Wi-Fi or Ethernet when another route reaches the recorder. If the recorder cannot be reached, the app SHALL report that and suggest checking the local network or VPN, rather than retrying silently. The app SHALL request only the permissions needed to connect to the recorder and, if the user opts in, to show download progress notifications. AndroidX's app-specific, signature-protected permission for internal broadcast receivers is also permitted; it SHALL NOT grant access to user data or devices.

#### Scenario: VPN over another Wi-Fi network
- **WHEN** the device is connected to Wi-Fi that cannot directly reach the recorder and a VPN routes the configured recorder address
- **THEN** the app connects to the recorder through the VPN without requiring the device to join the recorder's Wi-Fi

#### Scenario: VPN over cellular data
- **WHEN** the device uses cellular data and a VPN routes the configured recorder address
- **THEN** the app connects to the recorder through the VPN without requiring Wi-Fi or Ethernet

#### Scenario: No route to the recorder
- **WHEN** the device has no route to the configured recorder, including when its VPN is disconnected
- **THEN** the app reports that the recorder is unreachable, suggests checking the network or VPN, and does not retry silently

#### Scenario: Permissions at install
- **WHEN** the app is installed
- **THEN** it requests no location, camera, microphone, contacts or storage-wide permissions
