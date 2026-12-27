//! Client für den SDK-Server von OpenRGB, Protokoll bis Version 4. Neuere Server
//! sprechen dann ebenfalls diese Version.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::effects::Rgb;
use crate::layout::Kind;

pub const ADDRESS: &str = "127.0.0.1:6742";
const VERSION: u32 = 4;
const WAIT: Duration = Duration::from_secs(5);
/// Größer ist keine echte Antwort; schützt vor Unsinn auf dem Anschluss.
const LARGEST: u32 = 4 * 1024 * 1024;

const COUNT: u32 = 0;
const DATA: u32 = 1;
const PROTOCOL: u32 = 40;
const CLIENT_NAME: u32 = 50;
const LIST_UPDATED: u32 = 100;
const UPDATE_LEDS: u32 = 1050;
const CUSTOM_MODE: u32 = 1100;
const UPDATE_MODE: u32 = 1101;
/// Farbart eines Modus: eine eigene Farbe für das ganze Gerät.
const MODE_COLOR: u32 = 2;
/// Geräte, die Farben je LED teilweise verschlucken, "Static" aber zuverlässig
/// annehmen. Ihr Treiber in OpenRGB: Logitech G203 Lightsync.
const STILL_ONLY: [&str; 1] = ["G203 Lightsync"];

/// Ein Gerät, wie es die Oberfläche braucht.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// Bleibt über Neustarts gleich: Name, Seriennummer, bei Gleichen eine Nummer.
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub leds: usize,
    /// Lage jeder LED (-0.5..0.5 quer und längs), leer wenn unbekannt.
    #[serde(default)]
    pub shape: Vec<[f32; 2]>,
}

/// Was vor der Steuerung eingestellt war.
#[derive(Clone, Debug)]
pub struct Before {
    mode: i32,
    /// Die Angaben zum Modus, so wie der Server sie geschickt hat.
    data: Vec<u8>,
    /// Nur bei einem Modus mit Farben je LED.
    colors: Vec<u8>,
}

#[derive(Debug)]
pub struct Controller {
    pub found: Found,
    pub before: Option<Before>,
    /// Nur eine Farbe für das ganze Gerät, über diesen Modus.
    pub still: Option<Before>,
}

fn broken() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "Unlesbare Antwort von OpenRGB.")
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> io::Result<&'a [u8]> {
        if n > self.0.len() {
            return Err(broken());
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }

    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(self.bytes(2)?.try_into().expect("2")))
    }

    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().expect("4")))
    }

    fn text(&mut self) -> io::Result<String> {
        let length = self.u16()? as usize;
        let bytes = self.bytes(length)?;
        Ok(String::from_utf8_lossy(bytes)
            .trim_end_matches('\0')
            .to_string())
    }
}

struct Mode {
    name: String,
    color_mode: u32,
    colors: usize,
}

fn mode(r: &mut Reader, version: u32) -> io::Result<Mode> {
    let name = r.text()?;
    // Wert, Merkmale, Tempo von/bis, (Helligkeit von/bis), Farben von/bis,
    // Tempo, (Helligkeit), Richtung, Farbart.
    let fields = if version >= 3 { 12 } else { 9 };
    r.bytes((fields - 1) * 4)?;
    let color_mode = r.u32()?;
    let colors = r.u16()? as usize;
    r.bytes(colors * 4)?;
    Ok(Mode {
        name,
        color_mode,
        colors,
    })
}

fn kind(device_type: u32) -> Kind {
    match device_type {
        // Hauptplatine, Kühler, Gehäuse
        0 | 3 | 15 => Kind::Fan,
        1 => Kind::Ram,
        5 | 18 => Kind::Keyboard,
        6 => Kind::Mouse,
        11 => Kind::Bulb,
        _ => Kind::Strip,
    }
}

/// Die Antwort auf die Frage nach einem Gerät lesen.
fn controller(data: &[u8], version: u32) -> io::Result<Controller> {
    let mut r = Reader(data);
    r.u32()?; // Gesamtlänge
    let device_type = r.u32()?;
    let name = r.text()?;
    if version >= 1 {
        r.text()?; // Hersteller
    }
    r.text()?; // Beschreibung
    r.text()?; // Firmware
    let serial = r.text()?;
    r.text()?; // Anschluss: ändert sich zwischen Neustarts

    let modes = r.u16()?;
    let active = r.u32()? as i32;
    let mut current = None;
    let mut fixed = None;
    for i in 0..modes {
        let start = r.0;
        let read = mode(&mut r, version)?;
        let data = || start[..start.len() - r.0.len()].to_vec();
        if i32::from(i) == active {
            current = Some((data(), read.color_mode));
        }
        if read.name == "Static" && read.color_mode == MODE_COLOR && read.colors > 0 {
            fixed = Some(Before {
                mode: i32::from(i),
                data: data(),
                colors: Vec::new(),
            });
        }
    }

    let kind = kind(device_type);
    let zones = r.u16()?;
    let mut offset = 0;
    let mut places: Vec<(usize, [f32; 2])> = Vec::new();
    for _ in 0..zones {
        r.text()?;
        r.bytes(3 * 4)?; // Art, LEDs mindestens, höchstens
        let count = r.u32()? as usize;
        let matrix = r.u16()? as usize;
        if matrix > 0 {
            let mut m = Reader(r.bytes(matrix)?);
            let height = m.u32()? as usize;
            let width = m.u32()? as usize;
            let cells = height.checked_mul(width).ok_or_else(broken)?;
            if cells.checked_mul(4) != Some(m.0.len()) {
                return Err(broken());
            }
            for cell in 0..cells {
                let led = m.u32()? as usize;
                if led < count {
                    let x = (cell % width) as f32 + 0.5;
                    let z = (cell / width) as f32 + 0.5;
                    places.push((
                        offset + led,
                        [x / width as f32 - 0.5, z / height as f32 - 0.5],
                    ));
                }
            }
        }
        if version >= 4 {
            for _ in 0..r.u16()? {
                r.text()?;
                r.bytes(3 * 4)?;
            }
        }
        offset += count;
    }

    let leds = r.u16()?;
    for _ in 0..leds {
        r.text()?;
        r.u32()?;
    }
    let colors = r.u16()? as usize;
    let colors = r.bytes(colors * 4)?.to_vec();

    let leds = usize::from(leds);
    // Ein Raster nur für Tastaturen; LEDs außerhalb bleiben in der Mitte.
    let mut shape = Vec::new();
    if kind == Kind::Keyboard && !places.is_empty() {
        shape = vec![[0.0, 0.0]; leds];
        for (led, place) in places {
            if let Some(slot) = shape.get_mut(led) {
                *slot = place;
            }
        }
    }
    let id = if serial.trim().is_empty() {
        name.clone()
    } else {
        format!("{name} {}", serial.trim())
    };
    let still = fixed.filter(|_| STILL_ONLY.iter().any(|part| name.contains(part)));
    Ok(Controller {
        still,
        before: current.map(|(data, color_mode)| Before {
            mode: active,
            data,
            colors: if color_mode == 1 { colors } else { Vec::new() },
        }),
        found: Found {
            id,
            name,
            kind,
            leds,
            shape,
        },
    })
}

pub struct Client {
    stream: TcpStream,
    version: u32,
    /// Der Server hat eine neue Geräteliste gemeldet.
    changed: bool,
}

impl Client {
    pub fn connect(address: &str) -> io::Result<Client> {
        let address: SocketAddr = address.parse().map_err(|_| broken())?;
        let stream = TcpStream::connect_timeout(&address, WAIT)?;
        stream.set_read_timeout(Some(WAIT))?;
        stream.set_write_timeout(Some(WAIT))?;
        stream.set_nodelay(true)?;
        let mut client = Client {
            stream,
            version: 0,
            changed: false,
        };
        client.send(0, PROTOCOL, &VERSION.to_le_bytes())?;
        let answer = client.receive(PROTOCOL)?;
        client.version = Reader(&answer).u32()?.min(VERSION);
        client.send(0, CLIENT_NAME, b"rgb-canvas\0")?;
        Ok(client)
    }

    fn send(&mut self, device: u32, packet: u32, data: &[u8]) -> io::Result<()> {
        let mut out = Vec::with_capacity(16 + data.len());
        out.extend_from_slice(b"ORGB");
        for value in [device, packet, data.len() as u32] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(data);
        self.stream.write_all(&out)
    }

    /// Das nächste Paket lesen.
    fn packet(&mut self) -> io::Result<(u32, Vec<u8>)> {
        let mut header = [0; 16];
        self.stream.read_exact(&mut header)?;
        let mut r = Reader(&header[4..]);
        let (_, packet, size) = (r.u32()?, r.u32()?, r.u32()?);
        if &header[..4] != b"ORGB" || size > LARGEST {
            return Err(broken());
        }
        let mut data = vec![0; size as usize];
        self.stream.read_exact(&mut data)?;
        self.changed |= packet == LIST_UPDATED;
        Ok((packet, data))
    }

    /// Auf eine bestimmte Antwort warten; andere Meldungen werden übergangen.
    fn receive(&mut self, wanted: u32) -> io::Result<Vec<u8>> {
        loop {
            let (packet, data) = self.packet()?;
            if packet == wanted {
                return Ok(data);
            }
        }
    }

    /// Ob sich die Geräteliste geändert hat. Meldet auch eine beendete Verbindung.
    pub fn changed(&mut self) -> io::Result<bool> {
        loop {
            self.stream.set_nonblocking(true)?;
            let peeked = self.stream.peek(&mut [0]);
            self.stream.set_nonblocking(false)?;
            match peeked {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(_) => {
                    self.packet()?;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        Ok(std::mem::take(&mut self.changed))
    }

    pub fn controllers(&mut self) -> io::Result<Vec<Controller>> {
        self.changed = false;
        self.send(0, COUNT, &[])?;
        let answer = self.receive(COUNT)?;
        let count = Reader(&answer).u32()?.min(256);
        let mut all: Vec<Controller> = Vec::new();
        for i in 0..count {
            let version = self.version;
            self.send(i, DATA, &version.to_le_bytes())?;
            let answer = self.receive(DATA)?;
            let mut next = controller(&answer, version)?;
            let same = all
                .iter()
                .filter(|c| c.found.id.split(" #").next() == Some(next.found.id.as_str()))
                .count();
            if same > 0 {
                next.found.id = format!("{} #{}", next.found.id, same + 1);
            }
            all.push(next);
        }
        Ok(all)
    }

    /// Das Gerät in den Modus schalten, in dem jede LED einzeln Farbe bekommt.
    pub fn take_over(&mut self, device: u32) -> io::Result<()> {
        self.send(device, CUSTOM_MODE, &[])
    }

    pub fn set_colors(&mut self, device: u32, colors: &[Rgb]) -> io::Result<()> {
        let bytes: Vec<u8> = colors.iter().flat_map(|c| [c.0, c.1, c.2, 0]).collect();
        self.send_colors(device, &bytes)
    }

    fn send_colors(&mut self, device: u32, colors: &[u8]) -> io::Result<()> {
        let mut data = (6 + colors.len() as u32).to_le_bytes().to_vec();
        data.extend_from_slice(&((colors.len() / 4) as u16).to_le_bytes());
        data.extend_from_slice(colors);
        self.send(device, UPDATE_LEDS, &data)
    }

    /// Das ganze Gerät über seinen Modus mit eigener Farbe einfärben.
    pub fn set_still(&mut self, device: u32, still: &Before, color: Rgb) -> io::Result<()> {
        let mut mode = still.clone();
        // Die Farben des Modus stehen am Ende seiner Angaben.
        if let Some(last) = mode.data.len().checked_sub(4) {
            mode.data[last..].copy_from_slice(&[color.0, color.1, color.2, 0]);
        }
        self.restore(device, &mode)
    }

    pub fn restore(&mut self, device: u32, before: &Before) -> io::Result<()> {
        let mut data = (8 + before.data.len() as u32).to_le_bytes().to_vec();
        data.extend_from_slice(&before.mode.to_le_bytes());
        data.extend_from_slice(&before.data);
        self.send(device, UPDATE_MODE, &data)?;
        if !before.colors.is_empty() {
            self.send_colors(device, &before.colors)?;
            std::thread::sleep(Duration::from_millis(150));
            self.send_colors(device, &before.colors)?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc::{self, Receiver};

    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&(value.len() as u16 + 1).to_le_bytes());
        out.extend_from_slice(value.as_bytes());
        out.push(0);
    }

    fn numbers(out: &mut Vec<u8>, values: &[u32]) {
        values
            .iter()
            .for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
    }

    fn short(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    /// Eine Tastatur mit drei LEDs in einem Raster aus zwei Spalten und zwei Zeilen.
    fn keyboard() -> Vec<u8> {
        let mut d = Vec::new();
        numbers(&mut d, &[0, 5]);
        for value in ["Testboard", "ACME", "x", "1.0", "SN7", "usb"] {
            text(&mut d, value);
        }
        short(&mut d, 2);
        numbers(&mut d, &[1]); // zweiter Modus ist aktiv
        for (name, color_mode) in [("Direct", 1), ("Wave", 0)] {
            text(&mut d, name);
            numbers(&mut d, &[0; 11]);
            numbers(&mut d, &[color_mode]);
            short(&mut d, 0);
        }
        short(&mut d, 1);
        text(&mut d, "Keys");
        numbers(&mut d, &[2, 3, 3, 3]);
        short(&mut d, 24);
        numbers(&mut d, &[2, 2, 0, 1, u32::MAX, 2]);
        short(&mut d, 0);
        short(&mut d, 3);
        for name in ["A", "B", "C"] {
            text(&mut d, name);
            numbers(&mut d, &[0]);
        }
        short(&mut d, 3);
        numbers(&mut d, &[1, 2, 3]);
        d
    }

    /// Eine G203 mit den Modi "Direct" (aktiv) und "Static".
    fn mouse() -> Vec<u8> {
        let mut d = Vec::new();
        numbers(&mut d, &[0, 6]);
        for value in ["Logitech G203 Lightsync", "Logitech", "x", "", "", "usb"] {
            text(&mut d, value);
        }
        short(&mut d, 2);
        numbers(&mut d, &[0]);
        for (name, color_mode, colors) in [("Direct", 1, 0), ("Static", 2, 1)] {
            text(&mut d, name);
            numbers(&mut d, &[0; 11]);
            numbers(&mut d, &[color_mode]);
            short(&mut d, colors);
            numbers(&mut d, &vec![0; colors as usize]);
        }
        short(&mut d, 0);
        short(&mut d, 3);
        for name in ["L", "M", "R"] {
            text(&mut d, name);
            numbers(&mut d, &[0]);
        }
        short(&mut d, 3);
        numbers(&mut d, &[7, 7, 7]);
        d
    }

    /// Ein Server mit dieser Maus. Alles, was sie ändert, kommt im Kanal an.
    pub(crate) fn server() -> (String, Receiver<(u32, Vec<u8>)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (seen, packets) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut header = [0; 16];
            while stream.read_exact(&mut header).is_ok() {
                let mut r = Reader(&header[4..]);
                let (_, packet, size) = (r.u32().unwrap(), r.u32().unwrap(), r.u32().unwrap());
                let mut data = vec![0; size as usize];
                stream.read_exact(&mut data).unwrap();
                let answer = match packet {
                    PROTOCOL => 4u32.to_le_bytes().to_vec(),
                    COUNT => 1u32.to_le_bytes().to_vec(),
                    DATA => mouse(),
                    CLIENT_NAME => continue,
                    _ => {
                        let _ = seen.send((packet, data));
                        continue;
                    }
                };
                let mut out = b"ORGB".to_vec();
                numbers(&mut out, &[0, packet, answer.len() as u32]);
                out.extend(answer);
                stream.write_all(&out).unwrap();
            }
        });
        (address, packets)
    }

    #[test]
    fn only_the_listed_mouse_uses_its_still_mode() {
        let read = controller(&mouse(), 4).unwrap();
        assert_eq!(read.still.unwrap().mode, 1);
        assert!(controller(&keyboard(), 4).unwrap().still.is_none());
    }

    #[test]
    fn reads_a_keyboard_and_remembers_its_mode() {
        let read = controller(&keyboard(), 4).unwrap();
        assert_eq!(read.found.id, "Testboard SN7");
        assert_eq!(read.found.kind, Kind::Keyboard);
        assert_eq!(read.found.leds, 3);
        assert_eq!(
            read.found.shape,
            [[-0.25, -0.25], [0.25, -0.25], [0.25, 0.25]]
        );
        let before = read.before.unwrap();
        assert_eq!(before.mode, 1);
        assert!(before.data.starts_with(&[5, 0, b'W']));
        assert!(before.colors.is_empty(), "Wave hat keine Farben je LED");
    }

    #[test]
    fn truncated_answers_are_errors() {
        let full = keyboard();
        for length in 0..full.len() {
            assert!(controller(&full[..length], 4).is_err(), "Länge {length}");
        }
    }
}
