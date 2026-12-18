# Tasks

## 1. Android network routing

- [x] 1.1 Remove the Wi-Fi/Ethernet transport preflight from the Android connection gate while preserving the local-network permission flow; add focused coverage that a connection action is not blocked solely by transport type.
- [x] 1.2 Update unreachable-recorder messaging to mention checking the network or VPN, and replace the old Wi-Fi-specific offline test with deterministic coverage for the actual unreachable-error path; run the targeted Android test.

## 2. Documentation and device acceptance

- [x] 2.1 Update the Android README guidance to explain VPN access over other Wi-Fi and cellular data, and verify that it does not suggest exposing recorder ports to the internet.
- [ ] 2.2 On the current phone, verify recorder access over external Wi-Fi with VPN and over cellular data with VPN, then verify the disconnected-VPN error and record the results in docs/acceptance.md; do not test older phones.
