# Pixel Buds app: how it talks to the earbuds

App `com.google.android.apps.wearables.maestro.companion` 1.0.996096625, decompiled with JADX 1.5.7
(176 decompile errors). These notes began as static reading; the services used by this project were
later checked on Pixel Buds 2a (firmware release 6.144).

**Sources.** [APK] = read from this app. [repo] = `qzed/pbpctrl`, now `qzed/hpctl` (Apache-2.0 / MIT),
an open-source Linux client that lists Pixel Buds Pro and Pro 2 as supported.

## Transport
- Classic Bluetooth RFCOMM. [APK]
- UUID `25e97ff7-24ce-4c4c-8951-f764a708f7b5`: the "pigweed" socket, and the fallback. [APK]
- UUID `3a046f6d-24d2-7655-6534-0d7ecb759709`: the "default" socket. [APK]
- Pigweed RPC with protobuf messages, HDLC framed. [APK] Frame byte 0x7E, escape 0x7D, mask 0x20. [repo]
- RPC channels: 18 to 22 or 23 to 27, for case, left core, left sensor hub, right core, right sensor hub. [APK]
  The two ranges are host identities "Maestro A" and "Maestro B", derived from the HDLC address. [repo]

## Services [APK]
| Service | Methods |
|---|---|
| maestro_pw.Maestro | GetSoftwareInfo, GetHardwareInfo, SubscribeRuntimeInfo, SetWallclock, WriteSetting, ReadSetting, SubscribeToSettingsChanges, SubscribeToOobeActions |
| maestro_pw.Multipoint | SubscribeToQuietModeStatus, ForceMultipointSwitch |
| maestro_pw.EartipFitTest | StartTest, SubscribeToResults, EndTest |
| maestro_pw.HeadGesture | StartDetection, SubscribeToResults, EndDetection |
| maestro_pw.Dosimeter | FetchDailySummaries, SubscribeToLiveDb |
| maestro_pw.JitterBuffer | SetJitterBufferSizePreference |
| maestro_pw.DynamicServerConfigService | SetConfig, GetConfig, SetOverrides, GetOverrides |

Firmware update services are also present. Leave them alone: a bad write could brick the earbuds.

## Battery
`SubscribeRuntimeInfo`: field 6 is battery (case 1, left 2, right 3; each has level 1 and state 2),
field 7 is placement (right in case 1, left in case 2, low latency 3). [repo]
The app's message shapes are consistent with this. [APK]
State: 1 not charging, 2 charging, 3 wireless charging. [repo]

## Settings
`WriteSetting` field 4 holds the setting. The app calls this group "Allegro" [APK]; fields 1, 2, 3 and 5
are other groups that were not mapped, so do not assume this table fits every model.

| Field | Setting | Value | Source |
|---|---|---|---|
| 1 | automatic updates | bool | repo |
| 2 | in-ear detection | bool | repo |
| 3 | setup finished | bool | APK, repo |
| 4 | gestures enabled | bool | APK, repo |
| 5 | diagnostics | bool | repo |
| 6 | setup mode | bool | repo |
| 7 | touch and hold action, per bud | message | APK, repo |
| 11 | multipoint | bool | repo |
| 12 | noise control modes in the hold cycle | 4 bools | APK, repo |
| 13 | noise control mode | 1 off, 2 active, 3 transparency, 4 adaptive | APK, repo |
| 15 | volume EQ | bool | repo |
| 16 | equalizer | 5 floats | APK, repo |
| 17 | volume balance | integer 0 to 200; odd leans right, even leans left | APK, repo |
| 19 | mono audio | bool | APK, repo |
| 21 | volume exposure notifications | bool | repo |
| 22 | speech detection | bool | repo |
| 27 | case sounds | bool | APK, repo |
| 28 | bud return sound | bool | APK, repo |
| 29 | head gestures | int | repo |
| 36 | bedtime mode | bool | repo |
| 37 | live translate | message | repo |
| 38 | tap to mute | bool | repo |

When the app writes a balance of 50 or more either way, it also turns mono on (under one condition
it skips the mono write). [APK]

## Frame layout [APK] (`gkm`)
`7E | address | 03 | RPC packet | CRC32 (little endian) | 7E`
- address = `(source & 15) << 6 | (target & 15) << 10`, written as a varint: each byte holds 7 bits shifted
  left by one, and the low bit is 1 only on the last byte.
- Peer numbers (`hmp`): case 2, left core 3, right core 4, left sensor hub 5, right sensor hub 6,
  Maestro A 10, Maestro B 13.
- CRC32 covers address, control byte and packet. Escaping is per the [repo] constants above.

## Finding the route [APK] (`gne`)
On connect the app calls `GetSoftwareInfo` as both Maestro A and Maestro B, to both the left and right core.
The app waits for a primary route from the answers before carrying on. A client can do the same to pick
its channel.

## Equalizer [APK]
Setting 16 is five floats in dB: field 1 low bass, 2 bass, 3 mid, 4 treble, 5 upper treble.
Range -6 to +6 in steps of 0.5 (the app's built-in defaults; Google's remote config can override them).

## Other setting groups [APK]
| `WriteSetting` field | Handler | Notes |
|---|---|---|
| 1 | `gnt` | one bool: setup (OOBE) mode |
| 2 | `gpc` | 12 settings |
| 3 | `gpd` | 10 settings |
| 4 | Allegro (table above) | Allegro colour names match Pixel Buds Pro (inference) |
| 5 | `seb` | 4 fields, not mapped |

`gnt`, `gpc` and `gpd` do not send through `WriteSetting` RPC: they hand the same message to an older
transport as type 9 (write), with read requests as type 8. That socket's frame is
`type (1 byte) | code (1 byte) | length (2 bytes, big endian) | payload` (`gro`). How type 9 and 8 map onto
those header bytes was not traced.

## Not checked
- Field meanings inside groups 2, 3 and 5.
- Which retail model uses each older group.
- Any model other than the Pixel Buds 2a on real hardware.
