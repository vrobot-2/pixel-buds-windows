//! Pixel Buds settings over the Maestro service. One blocking reader, no timers, no polling.

mod socket;
mod wire;

use std::io;
use std::sync::Arc;

/// 25e97ff7-24ce-4c4c-8951-f764a708f7b5 in Windows GUID byte order.
const SERVICE: [u8; 16] = [
    0xF7, 0x7F, 0xE9, 0x25, 0xCE, 0x24, 0x4C, 0x4C, 0x89, 0x51, 0xF7, 0x64, 0xA7, 0x08, 0xF7, 0xB5,
];

/// The service every supported model offers, whatever the Buds have been renamed to.
pub const SERVICE_UUID: u128 = 0x25e97ff7_24ce_4c4c_8951_f764a708f7b5;

/// (our peer id, bud peer id, RPC channel)
const ROUTES: [(u8, u8, u32); 4] = [(10, 3, 19), (10, 4, 21), (13, 3, 24), (13, 4, 26)];

const REQUEST: u64 = 0;
const RESPONSE: u64 = 1;
const SERVER_STREAM: u64 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Noise {
    Off = 1,
    Cancel = 2,
    Transparency = 3,
    Adaptive = 4,
}

impl Noise {
    fn from(n: u64) -> Option<Self> {
        [Self::Off, Self::Cancel, Self::Transparency, Self::Adaptive].into_iter().find(|&m| m as u64 == n)
    }
}

/// Gains in dB, low bass to upper treble.
pub type Eq = [f32; 5];

#[derive(Debug, Clone, Copy, PartialEq, ::core::cmp::Eq)]
pub struct Cell {
    pub percent: u8,
    pub charging: bool,
}

/// A part is `None` while the Buds cannot report it, such as a case that is out of range.
#[derive(Debug, Clone, Copy, Default, PartialEq, ::core::cmp::Eq)]
pub struct Battery {
    pub case: Option<Cell>,
    pub left: Option<Cell>,
    pub right: Option<Cell>,
}

/// On/off settings, numbered as the Buds number them.
#[derive(Debug, Clone, Copy, PartialEq, ::core::cmp::Eq)]
pub enum Toggle {
    InEar = 2,
    Touch = 4,
    Multipoint = 11,
    VolumeEq = 15,
    Mono = 19,
    VolumeAlerts = 21,
    Conversation = 22,
    TapToMute = 38,
}

impl Toggle {
    pub const ALL: [Self; 8] = [Self::InEar, Self::Touch, Self::Multipoint, Self::VolumeEq, Self::Mono, Self::VolumeAlerts, Self::Conversation, Self::TapToMute];
}

/// What pressing and holding a bud does. Other values are left as the phone set them.
pub const HOLD_NOISE: u8 = 5;
pub const HOLD_ASSISTANT: u8 = 6;

/// The noise modes a hold steps through, in the order cancel, off, transparency, adaptive.
#[derive(Debug, Clone, Copy, PartialEq, ::core::cmp::Eq)]
pub struct Cycle {
    pub on: [bool; 4],
    /// Only some models have an adaptive mode.
    pub has_adaptive: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Battery(Battery),
    Noise(Noise),
    Equalizer(Eq),
    Toggle(Toggle, bool),
    /// -100 (only left) to 100 (only right).
    Balance(i32),
    Hold { left: u8, right: u8 },
    Cycle(Cycle),
}

#[derive(Clone)]
pub struct Control {
    socket: Arc<socket::Rfcomm>,
    host: u8,
    bud: u8,
    channel: u32,
}

impl Control {
    fn call(&self, method: &str, payload: &[u8]) -> io::Result<()> {
        let packet = request(self.channel, method, payload);
        self.socket.send_all(&wire::frame(self.host, self.bud, &packet))
    }

    /// Writes a setting, then reads it back so the caller sees what the Buds really kept.
    fn write(&self, id: u32, setting: &[u8]) -> io::Result<()> {
        let mut payload = Vec::new();
        wire::put_bytes(&mut payload, 4, setting);
        self.call("WriteSetting", &payload)?;
        self.read(id)
    }

    fn read(&self, id: u32) -> io::Result<()> {
        let mut payload = Vec::new();
        wire::put_uint(&mut payload, 4, id.into());
        self.call("ReadSetting", &payload)
    }

    fn write_uint(&self, id: u32, value: u64) -> io::Result<()> {
        let mut setting = Vec::new();
        wire::put_uint(&mut setting, id, value);
        self.write(id, &setting)
    }

    fn write_message(&self, id: u32, message: &[u8]) -> io::Result<()> {
        let mut setting = Vec::new();
        wire::put_bytes(&mut setting, id, message);
        self.write(id, &setting)
    }

    pub fn set_noise(&self, mode: Noise) -> io::Result<()> {
        self.write_uint(13, mode as u64)
    }

    pub fn set_toggle(&self, toggle: Toggle, on: bool) -> io::Result<()> {
        self.write_uint(toggle as u32, on.into())
    }

    pub fn set_balance(&self, balance: i32) -> io::Result<()> {
        let v = balance.clamp(-100, 100);
        // Odd numbers lean right, even numbers lean left.
        let raw = if v > 0 { (v - 1) * 2 + 1 } else { -v * 2 };
        self.write_uint(17, raw as u64)
    }

    pub fn set_hold(&self, left: u8, right: u8) -> io::Result<()> {
        let side = |target: u8| {
            let (mut kind, mut device) = (Vec::new(), Vec::new());
            wire::put_uint(&mut kind, 1, target.into());
            wire::put_bytes(&mut device, 4, &kind);
            device
        };
        let mut message = Vec::new();
        wire::put_bytes(&mut message, 1, &side(left));
        wire::put_bytes(&mut message, 2, &side(right));
        self.write_message(7, &message)
    }

    pub fn set_cycle(&self, cycle: Cycle) -> io::Result<()> {
        let mut message = Vec::new();
        for (i, on) in cycle.on.iter().enumerate().take(if cycle.has_adaptive { 4 } else { 3 }) {
            wire::put_uint(&mut message, i as u32 + 1, (*on).into());
        }
        self.write_message(12, &message)
    }

    /// Each band is clamped to the range the official app offers.
    pub fn set_equalizer(&self, bands: Eq) -> io::Result<()> {
        let mut values = Vec::new();
        for (i, gain) in bands.iter().enumerate() {
            let gain = if gain.is_finite() { gain.clamp(-6.0, 6.0) } else { 0.0 };
            wire::put_fixed32(&mut values, i as u32 + 1, gain.to_bits());
        }
        self.write_message(16, &values)
    }

    /// Ends the session and wakes the reader.
    pub fn close(&self) {
        self.socket.close();
    }
}

pub struct Session {
    control: Control,
    deframer: wire::Deframer,
    buffer: [u8; 1024],
    unread: std::ops::Range<usize>,
}

fn request(channel: u32, method: &str, payload: &[u8]) -> Vec<u8> {
    let mut p = Vec::new();
    wire::put_uint(&mut p, 1, REQUEST);
    wire::put_uint(&mut p, 2, channel.into());
    wire::put_fixed32(&mut p, 3, wire::name_hash("maestro_pw.Maestro"));
    wire::put_fixed32(&mut p, 4, wire::name_hash(method));
    if !payload.is_empty() {
        wire::put_bytes(&mut p, 5, payload);
    }
    // The call id tells replies apart; the method hash is unique enough and needs no counter.
    wire::put_uint(&mut p, 7, u64::from(wire::name_hash(method) & 0xFFFF) + payload.len() as u64 * 0x10000);
    p
}

impl Session {
    /// Connects, finds the route that answers, then subscribes to battery and settings.
    pub fn open(address: u64) -> io::Result<Self> {
        let socket = Arc::new(socket::Rfcomm::connect(address, SERVICE)?);
        // If no route answers, give up instead of blocking for ever.
        socket.set_read_timeout(8000);
        for (host, bud, channel) in ROUTES {
            socket.send_all(&wire::frame(host, bud, &request(channel, "GetSoftwareInfo", &[])))?;
        }
        let control = Control { socket, host: 0, bud: 0, channel: 0 };
        let mut session = Self { control, deframer: Default::default(), buffer: [0; 1024], unread: 0..0 };
        loop {
            let packet = session.packet()?;
            let channel = wire::int(&packet, 2) as u32;
            if wire::int(&packet, 1) == RESPONSE && wire::int(&packet, 6) == 0 {
                if let Some(&(host, bud, _)) = ROUTES.iter().find(|r| r.2 == channel) {
                    session.control = Control { host, bud, channel, ..session.control };
                    break;
                }
            }
        }
        let control = &session.control;
        control.socket.set_read_timeout(0);
        control.call("SubscribeRuntimeInfo", &[])?;
        control.call("SubscribeToSettingsChanges", &[])?;
        // A model without one of these answers with an error, which is ignored.
        for id in [13, 16, 17, 7, 12].into_iter().chain(Toggle::ALL.map(|t| t as u32)) {
            control.read(id)?;
        }
        Ok(session)
    }

    pub fn control(&self) -> Control {
        self.control.clone()
    }

    fn packet(&mut self) -> io::Result<Vec<u8>> {
        loop {
            for i in self.unread.by_ref() {
                if let Some(packet) = self.deframer.push(self.buffer[i]) {
                    return Ok(packet);
                }
            }
            let n = self.control.socket.recv(&mut self.buffer)?;
            if n == 0 {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            self.unread = 0..n;
        }
    }

    /// Sleeps until the Buds say something we understand.
    pub fn next_event(&mut self) -> io::Result<Event> {
        loop {
            let packet = self.packet()?;
            if !matches!(wire::int(&packet, 1), RESPONSE | SERVER_STREAM) || wire::int(&packet, 6) != 0 {
                continue;
            }
            // Replies name the method they answer, so no guessing from the body's shape.
            let runtime = wire::fields(&packet).any(|(field, value)| {
                matches!((field, value), (4, wire::Value::Bytes(id)) if id == wire::name_hash("SubscribeRuntimeInfo").to_le_bytes())
            });
            if let Some(event) = wire::bytes(&packet, 5).and_then(|body| event(runtime, body)) {
                return Ok(event);
            }
        }
    }
}

fn event(runtime: bool, body: &[u8]) -> Option<Event> {
    // Runtime info carries the battery in field 6; a setting value arrives in field 4.
    // (Software info also uses field 4, but holds no setting number we match.)
    if runtime {
        let battery = wire::bytes(body, 6)?;
        let cell = |field| {
            let c = wire::bytes(battery, field)?;
            let percent = u8::try_from(wire::int(c, 1)).ok().filter(|p| *p <= 100)?;
            Some(Cell { percent, charging: wire::int(c, 2) >= 2 })
        };
        return Some(Event::Battery(Battery { case: cell(1), left: cell(2), right: cell(3) }));
    }
    setting(wire::bytes(body, 4)?)
}

/// A setting value is a single field whose number says which setting it is.
fn setting(value: &[u8]) -> Option<Event> {
    let (id, value) = wire::fields(value).next()?;
    match value {
        wire::Value::Int(n) => match id {
            13 => Noise::from(n).map(Event::Noise),
            17 => {
                let half = i32::try_from(n / 2).ok().filter(|h| *h <= 100)?;
                Some(Event::Balance(if n % 2 == 1 { half + 1 } else { -half }))
            }
            _ => Toggle::ALL.into_iter().find(|&t| t as u32 == id).map(|t| Event::Toggle(t, n != 0)),
        },
        wire::Value::Bytes(message) => match id {
            7 => {
                let side = |n| {
                    let kind = wire::bytes(wire::bytes(message, n)?, 4)?;
                    u8::try_from(wire::int(kind, 1)).ok()
                };
                Some(Event::Hold { left: side(1)?, right: side(2)? })
            }
            12 => Some(Event::Cycle(Cycle {
                on: std::array::from_fn(|i| wire::int(message, i as u32 + 1) != 0),
                has_adaptive: wire::fields(message).any(|(field, _)| field == 4),
            })),
            16 => {
                let mut bands = [0.0; 5];
                for (field, value) in wire::fields(message) {
                    if let (Some(band), wire::Value::Bytes(&[a, b, c, d])) = (bands.get_mut((field as usize).wrapping_sub(1)), value) {
                        *band = f32::from_le_bytes([a, b, c, d]);
                    }
                }
                Some(Event::Equalizer(bands))
            }
            _ => None,
        },
    }
}
