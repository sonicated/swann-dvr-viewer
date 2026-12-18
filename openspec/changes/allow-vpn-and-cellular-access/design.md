# Design

## Context

See proposal.md for the motivation. Android's `rememberNetworkGate` currently checks all network transports for Wi-Fi or Ethernet before invoking connection actions and repeats the check after the Android 17 local-network permission prompt. Settings connection tests, save-and-connect, and password recovery use this gate. The native connection flow does not explicitly bind to a `Network`, so Android's default routing, including an active VPN, can carry its sockets. `OfflineSetupTest` currently encodes the transport restriction. Core connection errors already distinguish unreachable recorders from other failures.

## Goals / Non-Goals

**Goals:**
- Let Android's configured routing decide whether the recorder can be reached, including a VPN over Wi-Fi or cellular.
- Preserve the local-network permission prompt, configured-host-only behavior, and clear connection failures.

**Non-Goals:**
- Configure or start a VPN in the viewer.
- Add a remote-access service, direct internet exposure, or port-forwarding instructions.
- Change desktop connectivity behavior.

## Decisions

- Remove the Wi-Fi/Ethernet transport preflight from `rememberNetworkGate`; after any required local-network permission is granted, invoke the requested action. Do not bind the app's sockets to a specific network. Android's routing and VPN configuration determine the path.
- Treat connection failure as an outcome of the real recorder request. Update the unreachable error text to tell users to check the address, ports, network, or VPN route, and remove the obsolete message that tells users to join the same Wi-Fi.
- Replace `OfflineSetupTest`'s assertion that no Wi-Fi/Ethernet causes an immediate block. Add deterministic coverage that a connection action is not blocked solely by transport type, and retain coverage for presenting a genuine unreachable-recorder failure. Validate VPN routing manually over external Wi-Fi and cellular on the current phone.
- Prefer removing the transport filter over adding `TRANSPORT_VPN` and `TRANSPORT_CELLULAR` to its allowlist: an allowlist would still make behavior depend on how Android reports VPN underlay transports, while the actual socket result is authoritative.

## Risks / Trade-offs

- [The VPN may be disconnected or may not route the recorder's address] → The connection attempt fails with an actionable unreachable message; the viewer does not silently retry or contact another host.
- [Automated tests cannot prove a real VPN routes packets to the recorder] → Test the gate and error path deterministically, then verify both Wi-Fi-plus-VPN and cellular-plus-VPN on the current phone.
- [Android's local-network permission may still be denied] → Keep the existing permission request and its explicit denial message; transport support does not bypass Android permission controls.

## Migration Plan

No profile or data migration is needed. Ship the change as a normal Android app update; rollback is a prior signed release if routing or permission behavior regresses.

## Open Questions

None. This change assumes the user has configured a VPN outside the app and that it routes the configured recorder address.
