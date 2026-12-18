# Proposal

## Why

The Android app currently blocks connection attempts unless Wi-Fi or Ethernet is present, which prevents a user on cellular data from reaching a recorder through a VPN. Its unreachable message also assumes the user must join the recorder's Wi-Fi, even when a VPN provides a route.

## What Changes

- Allow Android connection attempts over the operating system's available routes, including a VPN over another Wi-Fi network or cellular data.
- Report connection failures based on the actual attempt, and explain that the recorder must be reachable through the local network or VPN.
- Preserve the existing restriction that the app contacts only the configured recorder address and does not provide remote access or require exposing recorder ports to the internet.
- Replace the Wi-Fi/Ethernet-specific offline test with coverage for routed VPN/cellular use and for a genuinely unreachable recorder.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `android-app`: Android connectivity must not depend on Wi-Fi/Ethernet transport; VPN-routed and cellular connections are supported when they can reach the configured recorder.

## Impact

Affected Android connectivity gating, its connection error text, the offline instrumentation test, and the `android-app` specification. No new dependency, VPN setup flow, or desktop behavior is proposed.
