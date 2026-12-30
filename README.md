# Pixel Buds for Windows

A small, native Windows tray app for Pixel Buds settings. It talks to the earbuds directly over
Bluetooth, the way the Android companion app does.

Unofficial. Not made, endorsed or supported by Google. "Pixel Buds" is a Google trademark.

| Sound | Controls | More |
|---|---|---|
| ![Sound tab](docs/sound.png) | ![Controls tab](docs/controls.png) | ![More tab](docs/more.png) |

## What it does

- Battery for the left bud, right bud and case, when the buds report it
- Noise cancellation, off and transparency (adaptive on models that report it)
- Equalizer with the six presets, five bands and left/right balance
- Touch controls, tap to mute, press-and-hold action per bud, and the noise modes a hold cycles through
- In-ear detection, conversation detection, multipoint, volume EQ, mono audio, loud volume alerts
- Pops up when the buds connect, lives in the tray, can start with Windows

It finds any paired device that offers the settings service, whatever it is named, and shows only
the settings that device reports.

Written in Rust with Direct2D. No web view, no background polling. On the test PC it used no CPU
while idle, about 8 MB of committed memory when closed and about 20 MB when open.

## Tested on

Pixel Buds 2a (firmware release 6.144) on Windows 11. Other models are untested.

Not covered: firmware updates, Find my device, the eartip fit test, head gestures and Pixel Watch
bedtime.

## Build

You need Rust (MSVC toolchain). Pair the buds in Windows first.

```powershell
git clone https://github.com/vrobot-2/pixel-buds-windows
cd pixel-buds-windows\app
cargo build --release
.\target\release\pixel-buds.exe --show
```

If linking fails with `LNK1104`, the path is too long: set `CARGO_TARGET_DIR` to a short folder.

To start it with Windows, use the tray menu, or run `pixel-buds.exe --autostart on`.

## Your own pictures

The battery rings use simple drawn icons. To use pictures, put PNGs in an `art` folder next to
`pixel-buds.exe`: `left.png`, `right.png`, `case.png`, or `bud.png` for both buds.

## Layout

| Path | Contents |
|---|---|
| `src/` | Library with no dependencies: RFCOMM, HDLC framing, the RPC calls |
| `app/` | The tray app |
| `examples/status.rs` | Prints what the buds report: `cargo run --example status -- <address>` |
| `probe/` | Read-only Python probes: `python probe.py <address>` |
| `docs/protocol.md` | Notes on the protocol |

`<address>` is the buds' Bluetooth address as 12 hex digits.

## Credits

The protocol notes lean on [qzed/hpctl](https://github.com/qzed/hpctl) (formerly `pbpctrl`,
Apache-2.0 / MIT), an open-source Linux client, alongside static reading of the Android app.

## License

[MIT](LICENSE)
