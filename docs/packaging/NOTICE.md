# Swann DVR Viewer: notices

## Licence

Swann DVR Viewer is licensed under either of the MIT licence (`LICENSE-MIT`) or the Apache
License 2.0 (`LICENSE-APACHE`), at your option.

The application includes third-party open-source components. Desktop packages include
`THIRD-PARTY-LICENSES.html`; Android displays dependency notices on its About screen.
Notable components include:

- **OpenH264** (Cisco Systems, BSD-2-Clause), compiled from source into the executable for
  H.264 video decoding.
- **retina** (MIT/Apache-2.0), RTSP client for live video.
- **egui / eframe** (MIT/Apache-2.0), desktop user interface, with the Ubuntu (Ubuntu Font Licence)
  and Noto/Hack (SIL OFL 1.1) fonts.

Components under the Mozilla Public License 2.0 are used unmodified; their source code is
available from crates.io under the names and versions listed in the dependency notices.

## H.264 patents

H.264 is covered by patents. Cisco's royalty-free patent licence for OpenH264 applies only to
the prebuilt binaries Cisco distributes, not to OpenH264 compiled from source as in this
package. Whether you need a patent licence depends on where and how you use the software.
This notice is not legal advice.

## Trademarks and affiliation

This is an independent project. It is not affiliated with, endorsed by or supported by Swann
Communications. "Swann" is a trademark of its owner and is used here only to describe the
recorders the software works with.

## Use

The viewer connects only to a recorder you choose on your local network, using your own
account, and only reads from it: it never changes recorder settings, recordings or users.
It sends no telemetry. The software is provided "as is", without warranty of any kind.
