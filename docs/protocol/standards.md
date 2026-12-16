# Standard interfaces (task 3.3)

Recorder: Swann DVR8-4980, firmware 8.1.0-20211216. Checked 2026-12-16 from the LAN with
read-only requests: discovery, port connects, unauthenticated GETs/SOAP calls. No settings changed,
no login attempted over HTTP.

## Result: no ONVIF, no standard recording interface

| Check | Result |
|---|---|
| WS-Discovery Probe (UDP 3702, unicast and multicast) | No reply |
| Open TCP ports, 1–10000 plus common vendor ports | Only **53, 85, 554, 9000** |
| ONVIF `GetSystemDateAndTime` (needs no auth by spec) on `/onvif/device_service`, `/onvif/Device` | Port 85: HTTP 404 with a JSON body `{"error_code":"not_found"}`. Ports 80, 8000, 8080, 8899: closed |
| GET `/onvif/{device,media,recording,search,replay}…` on 85 | 404, same JSON body |
| Web UI on port 85 | Static HTML/JS. Live and playback go through a browser plugin (`application/x-surveillance-plugin*` MIME types, legacy `RSVideoOcx` ActiveX), i.e. the native client protocol, not an HTTP media API |

So **ONVIF Profile G (and Profile S) is not offered** on this recorder/firmware: there is no device
service to discover recording, search or replay services from. The `ONVIF` strings in the web UI's
JavaScript are menu labels; for an analogue DVR they most likely relate to adding IP cameras
(ONVIF client), not to an ONVIF server. If the DVR menu has an ONVIF server switch, it is off;
this project does not change recorder settings to turn it on.

Port 53 is open (DNS-like service on the recorder); it is irrelevant to viewing and was not probed.

## Consequence

The only interfaces available for this application are:

- **RTSP on 554** for live view (live.md).
- **The native RaySharp protocol on 9000** for search, replay and download (archive.md).

The `swann` backend therefore uses the native protocol for the archive. If a future firmware
exposes ONVIF, it can be added as another backend behind `RecorderBackend`; re-run this check
per firmware row in the matrix (README.md).
