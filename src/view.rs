//! Kamera, Auswahl per Mausklick und die Dreiecke, aus denen das Bild besteht.
//! Alles ohne Grafikkarte, damit es sich testen lässt.

use glam::{Mat4, Quat, Vec3, Vec4};
use rgb_canvas::effects::Rgb;
use rgb_canvas::engine::{Device, Scene};
use rgb_canvas::layout::{Furniture, FurnitureKind, Kind, Room};

use crate::editor::Selection;

pub const MAX_LIGHTS: usize = 64;
const FOV: f32 = 42.0;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    /// Oberflächenfarbe; bei Lichtschein die Farbe des Scheins.
    pub color: [f32; 3],
    /// Selbstleuchten (0 oder 1); bei Lichtschein die Deckkraft.
    pub glow: f32,
    /// Lage im Lichtschein-Rechteck, -1..1.
    pub uv: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Light {
    /// xyz Ort, w Reichweite.
    pub position: [f32; 4],
    pub color: [f32; 4],
}

pub struct Geometry {
    pub solid: Vec<Vertex>,
    /// Lichtschein um die LEDs, wird additiv darübergelegt.
    pub halo: Vec<Vertex>,
    pub lights: Vec<Light>,
}

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    /// Drehung um die Hochachse und Neigung in Grad.
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: Vec3,
}

impl Camera {
    /// Feste Blickwinkel, passend zur Größe des Raums: 0 schräg, 1 vorne, 2 oben.
    pub fn framing(preset: usize, room: &Room) -> Camera {
        let (yaw, pitch, distance) = match preset {
            1 => (0.0, 10.0, 6.4),
            2 => (0.0, 88.0, 7.4),
            _ => (22.0, 35.0, 7.7),
        };
        let (low, high) = room.bounds();
        let size = ((high[0] - low[0]) / 5.0)
            .max((high[1] - low[1]) / 4.0)
            .max(room.height / 3.0);
        Camera {
            yaw,
            pitch,
            distance: distance * size,
            target: Vec3::new(
                (low[0] + high[0]) / 2.0,
                room.height * 0.16,
                (low[1] + high[1]) / 2.0 + 0.1 * size,
            ),
        }
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw = (self.yaw - dx * 180.0 + 180.0).rem_euclid(360.0) - 180.0;
        self.pitch = (self.pitch + dy * 120.0).clamp(2.0, 88.0);
    }

    pub fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance * factor).clamp(1.2, 60.0);
    }

    pub fn eye(&self) -> Vec3 {
        let (sy, cy) = self.yaw.to_radians().sin_cos();
        let (sp, cp) = self.pitch.to_radians().sin_cos();
        self.target + Vec3::new(sy * cp, sp, cy * cp) * self.distance
    }

    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        let projection = Mat4::perspective_rh(FOV.to_radians(), aspect, 0.05, 200.0);
        projection * Mat4::look_at_rh(self.eye(), self.target, Vec3::Y)
    }

    /// Bildschirmort (0..1, von links oben) eines Raumpunkts, falls vor der Kamera.
    pub fn project(&self, point: Vec3, aspect: f32) -> Option<(f32, f32)> {
        let clip = self.view_projection(aspect) * point.extend(1.0);
        (clip.w > 0.0).then(|| (0.5 + clip.x / clip.w / 2.0, 0.5 - clip.y / clip.w / 2.0))
    }

    /// Sichtstrahl durch einen Bildschirmort: (Ursprung, Richtung).
    pub fn ray(&self, x: f32, y: f32, aspect: f32) -> (Vec3, Vec3) {
        let inverse = self.view_projection(aspect).inverse();
        let far = inverse * Vec4::new(x * 2.0 - 1.0, 1.0 - y * 2.0, 1.0, 1.0);
        let eye = self.eye();
        (eye, (far.truncate() / far.w - eye).normalize())
    }

    /// Schnitt des Sichtstrahls mit der waagerechten Ebene in Höhe `height`.
    pub fn on_plane(&self, x: f32, y: f32, aspect: f32, height: f32) -> Option<Vec3> {
        let (origin, direction) = self.ray(x, y, aspect);
        let t = (height - origin.y) / direction.y;
        (t.is_finite() && t > 0.0).then(|| origin + direction * t)
    }

    /// Das vorderste Gerät unter dem Mauszeiger.
    pub fn pick(&self, scene: &Scene, x: f32, y: f32, aspect: f32) -> Option<usize> {
        let (origin, direction) = self.ray(x, y, aspect);
        scene
            .devices
            .iter()
            .enumerate()
            .filter_map(|(i, device)| {
                // Kugel um das Gerät, für kleine Geräte etwas großzügiger.
                let size = Vec3::from(device.info.kind.size()) * device.placement.scale;
                let radius = (size.max_element() * 0.55).max(0.09);
                let to = Vec3::from(device.placement.position) - origin;
                let along = to.dot(direction);
                let miss = (to - direction * along).length();
                (along > 0.0 && miss < radius).then_some((i, miss / radius, along))
            })
            // Wer am genauesten getroffen wurde, gewinnt; dann der nähere.
            .min_by(|a, b| (a.1, a.2).partial_cmp(&(b.1, b.2)).expect("endliche Werte"))
            .map(|(i, ..)| i)
    }

    /// Das vorderste Möbelstück unter dem Mauszeiger.
    pub fn pick_furniture(&self, scene: &Scene, x: f32, y: f32, aspect: f32) -> Option<usize> {
        let (origin, direction) = self.ray(x, y, aspect);
        scene
            .furniture
            .iter()
            .enumerate()
            .filter_map(|(i, piece)| {
                // Strahl in die Lage des Stücks drehen, dann gegen den Quader prüfen.
                let (center, half) = extent(piece);
                let back = Quat::from_rotation_y(-piece.yaw.to_radians());
                let (from, along) = (back * (origin - center), back * direction);
                // Dünne Stücke etwas dicker, damit man sie trifft.
                let half = half.max(Vec3::splat(0.04));
                let a = (-half - from) / along;
                let b = (half - from) / along;
                let enter = a.min(b).max_element();
                let leave = a.max(b).min_element();
                (enter <= leave && leave > 0.0).then_some((i, enter))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
}

fn linear(Rgb(r, g, b): Rgb) -> Vec3 {
    Vec3::new(r as f32, g as f32, b as f32) / 255.0
}

fn gray(v: f32) -> Vec3 {
    Vec3::splat(v)
}

struct Builder {
    out: Vec<Vertex>,
}

impl Builder {
    fn triangle(&mut self, p: [Vec3; 3], n: [Vec3; 3], color: Vec3, glow: f32) {
        for i in 0..3 {
            self.out.push(Vertex {
                position: p[i].to_array(),
                normal: n[i].to_array(),
                color: color.to_array(),
                glow,
                uv: [0.0; 2],
            });
        }
    }

    fn quad(&mut self, p: [Vec3; 4], normal: Vec3, color: Vec3, glow: f32) {
        self.triangle([p[0], p[1], p[2]], [normal; 3], color, glow);
        self.triangle([p[0], p[2], p[3]], [normal; 3], color, glow);
    }

    /// Quader um `center` mit Kantenlängen `size`, um `turn` gedreht.
    fn cuboid(&mut self, center: Vec3, size: Vec3, turn: Quat, color: Vec3, glow: f32) {
        let half = size / 2.0;
        for axis in 0..3 {
            for side in [-1.0f32, 1.0] {
                let mut n = Vec3::ZERO;
                n[axis] = side;
                let (mut a, mut b) = (Vec3::ZERO, Vec3::ZERO);
                a[(axis + 1) % 3] = half[(axis + 1) % 3];
                b[(axis + 2) % 3] = half[(axis + 2) % 3];
                let face = n * half[axis];
                let corner = |i: f32, j: f32| center + turn * (face + a * i + b * j);
                let points = [
                    corner(-1.0, -1.0),
                    corner(1.0, -1.0),
                    corner(1.0, 1.0),
                    corner(-1.0, 1.0),
                ];
                self.quad(points, turn * n, color, glow);
            }
        }
    }

    /// Ellipsoid mit Halbachsen `radius`.
    fn ball(&mut self, center: Vec3, radius: Vec3, turn: Quat, color: Vec3, glow: f32) {
        const RINGS: usize = 10;
        const SEGMENTS: usize = 16;
        let at = |ring: usize, segment: usize| {
            let theta = ring as f32 / RINGS as f32 * std::f32::consts::PI;
            let phi = segment as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
            let unit = Vec3::new(
                theta.sin() * phi.cos(),
                theta.cos(),
                theta.sin() * phi.sin(),
            );
            (center + turn * (unit * radius), turn * unit)
        };
        for ring in 0..RINGS {
            for segment in 0..SEGMENTS {
                let [a, b, c, d] = [
                    at(ring, segment),
                    at(ring + 1, segment),
                    at(ring + 1, segment + 1),
                    at(ring, segment + 1),
                ];
                self.triangle([a.0, b.0, c.0], [a.1, b.1, c.1], color, glow);
                self.triangle([a.0, c.0, d.0], [a.1, c.1, d.1], color, glow);
            }
        }
    }
}

/// Ein Vieleck ohne Überschneidungen in Dreiecke zerlegen ("Ohren abschneiden").
fn triangulate(room: &Room) -> Vec<[[f32; 2]; 3]> {
    let mut points = room.corners.clone();
    if room.signed_area() < 0.0 {
        points.reverse();
    }
    let side = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let mut triangles = Vec::new();
    while points.len() > 3 {
        let n = points.len();
        let ear = (0..n).find(|&i| {
            let (a, b, c) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
            side(a, b, c) > 1e-6
                && points.iter().all(|&p| {
                    p == a
                        || p == b
                        || p == c
                        || side(a, b, p) < 0.0
                        || side(b, c, p) < 0.0
                        || side(c, a, p) < 0.0
                })
        });
        // Ohne Ohr liegen Ecken auf einer Geraden: eine davon einfach weglassen.
        let i = ear.unwrap_or(0);
        if ear.is_some() {
            triangles.push([points[(i + n - 1) % n], points[i], points[(i + 1) % n]]);
        }
        points.remove(i);
    }
    if let [a, b, c] = points[..] {
        triangles.push([a, b, c]);
    }
    triangles
}

/// Boden und Wände. Wände vor der Kamera bleiben offen.
fn room(b: &mut Builder, room: &Room, eye: Vec3) {
    let floor = |p: [f32; 2]| Vec3::new(p[0], 0.0, p[1]);
    for triangle in triangulate(room) {
        b.triangle(triangle.map(floor), [Vec3::Y; 3], gray(0.22), 0.0);
    }
    let winding = room.signed_area().signum();
    let up = Vec3::Y * room.height;
    for (from, to) in room.walls() {
        let (a, c) = (floor(from), floor(to));
        let along = (c - a).normalize_or_zero();
        let inward = Vec3::new(-along.z, 0.0, along.x) * winding;
        if (eye - a).dot(inward) > 0.0 {
            // Seitenwände etwas dunkler als Vorder- und Rückwand.
            let shade = 0.3 - 0.04 * inward.x.abs();
            b.quad([a, c, c + up, a + up], inward, gray(shade), 0.0);
        }
    }
}

/// Ein Quader eines Möbelstücks, in Anteilen seiner Maße: Mitte (x, z -0.5..0.5,
/// y 0..1), Kantenlängen und Grauwert.
type Part = ([f32; 3], [f32; 3], f32);

/// Vorne ist +z.
fn parts(kind: FurnitureKind) -> Vec<Part> {
    use FurnitureKind as K;
    match kind {
        K::Desk => vec![
            ([0.0, 0.973, 0.0], [1.0, 0.054, 1.0], 0.36),
            ([-0.47, 0.473, 0.0], [0.027, 0.946, 0.87], 0.2),
            ([0.47, 0.473, 0.0], [0.027, 0.946, 0.87], 0.2),
        ],
        K::Table => {
            let mut parts = vec![([0.0, 0.97, 0.0], [1.0, 0.06, 1.0], 0.36)];
            for x in [-0.45, 0.45] {
                for z in [-0.43, 0.43] {
                    parts.push(([x, 0.47, z], [0.05, 0.94, 0.07], 0.2));
                }
            }
            parts
        }
        K::Sofa => vec![
            ([0.0, 0.27, 0.03], [1.0, 0.54, 0.94], 0.3),
            ([0.0, 0.755, -0.395], [1.0, 0.49, 0.21], 0.28),
        ],
        K::Bed => vec![
            ([0.0, 0.25, 0.0], [1.0, 0.5, 1.0], 0.24),
            ([0.0, 0.56, 0.02], [0.94, 0.14, 0.94], 0.42),
            ([0.0, 0.66, -0.34], [0.7, 0.08, 0.2], 0.55),
            ([0.0, 0.5, -0.48], [1.0, 1.0, 0.04], 0.2),
        ],
        K::Wardrobe => vec![
            ([0.0, 0.5, -0.02], [1.0, 1.0, 0.96], 0.24),
            ([-0.252, 0.5, 0.47], [0.49, 0.96, 0.02], 0.3),
            ([0.252, 0.5, 0.47], [0.49, 0.96, 0.02], 0.3),
        ],
        K::Shelf => {
            let mut parts = vec![
                ([-0.48, 0.5, 0.0], [0.04, 1.0, 1.0], 0.24),
                ([0.48, 0.5, 0.0], [0.04, 1.0, 1.0], 0.24),
                ([0.0, 0.5, -0.47], [1.0, 1.0, 0.06], 0.18),
            ];
            for i in 0..5 {
                let y = 0.012 + i as f32 * 0.244;
                parts.push(([0.0, y, 0.0], [0.94, 0.024, 0.96], 0.32));
            }
            parts
        }
        K::Dresser => vec![
            ([0.0, 0.5, -0.01], [1.0, 1.0, 0.98], 0.24),
            ([0.0, 0.5, 0.49], [0.94, 0.04, 0.02], 0.12),
        ],
        K::Tv => vec![([0.0, 0.5, 0.0], [1.0, 1.0, 1.0], 0.06)],
        K::Monitor => vec![
            ([0.0, 0.62, -0.02], [1.0, 0.76, 0.17], 0.07),
            ([0.0, 0.16, -0.22], [0.07, 0.32, 0.2], 0.15),
            ([0.0, 0.008, 0.0], [0.34, 0.016, 1.0], 0.15),
        ],
        K::PcCase => vec![([0.0, 0.5, 0.0], [1.0, 1.0, 1.0], 0.1)],
        K::Piano => vec![
            ([0.0, 0.5, -0.125], [1.0, 1.0, 0.75], 0.12),
            ([0.0, 0.655, 0.35], [0.93, 0.073, 0.3], 0.55),
        ],
        K::Window => vec![
            ([0.0, 0.02, 0.0], [1.0, 0.04, 1.0], 0.4),
            ([0.0, 0.575, -0.455], [0.87, 0.85, 0.09], 0.45),
        ],
        K::Door => vec![
            ([0.0, 0.5, -0.1], [1.0, 1.0, 0.8], 0.32),
            ([0.34, 0.49, 0.4], [0.1, 0.02, 0.2], 0.6),
        ],
    }
}

fn furnishing(b: &mut Builder, piece: &Furniture) {
    let turn = Quat::from_rotation_y(piece.yaw.to_radians());
    let size = Vec3::from(piece.size);
    for (center, scale, shade) in parts(piece.kind) {
        b.cuboid(
            Vec3::from(piece.position) + turn * (size * Vec3::from(center)),
            size * Vec3::from(scale),
            turn,
            gray(shade),
            0.0,
        );
    }
}

/// Mitte und halbe Maße eines Möbelstücks.
fn extent(piece: &Furniture) -> (Vec3, Vec3) {
    let half = Vec3::from(piece.size) / 2.0;
    (Vec3::from(piece.position) + Vec3::Y * half.y, half)
}

fn turn_of(device: &Device) -> Quat {
    Quat::from_rotation_y(device.placement.yaw.to_radians())
}

/// Gehäuse eines Geräts.
fn body(b: &mut Builder, device: &Device) {
    let p = device.placement;
    let (center, turn) = (Vec3::from(p.position), turn_of(device));
    let size = Vec3::from(device.info.kind.size()) * p.scale;
    let shell = gray(0.13);
    let offset = |x: f32, y: f32, z: f32| center + turn * (size * Vec3::new(x, y, z));
    match device.info.kind {
        Kind::Keyboard => b.cuboid(
            offset(0.0, -0.1, 0.0),
            size * Vec3::new(1.03, 0.8, 1.06),
            turn,
            shell,
            0.0,
        ),
        Kind::Mouse => b.ball(center, size / 2.0, turn, shell, 0.0),
        Kind::Fan => b.cuboid(
            offset(0.0, 0.0, -0.1),
            size * Vec3::new(1.0, 1.0, 0.8),
            turn,
            shell,
            0.0,
        ),
        Kind::Ram => {
            for x in [-0.25, 0.25] {
                b.cuboid(
                    offset(x, 0.0, 0.0),
                    size * Vec3::new(0.36, 1.05, 0.9),
                    turn,
                    shell,
                    0.0,
                );
            }
        }
        Kind::Strip => b.cuboid(
            offset(0.0, -0.25, 0.0),
            size * Vec3::new(1.02, 0.5, 1.0),
            turn,
            shell,
            0.0,
        ),
        // Lampen: Sockel; das Glas leuchtet in der LED-Farbe.
        Kind::Bulb | Kind::MoodLamp => b.cuboid(
            offset(0.0, -0.38, 0.0),
            size * Vec3::new(0.55, 0.24, 0.55),
            turn,
            gray(0.4),
            0.0,
        ),
        Kind::Ceiling => b.cuboid(center, size, turn, shell, 0.0),
    }
}

/// Die leuchtenden Teile eines Geräts.
fn leds(
    b: &mut Builder,
    halo: &mut Vec<Vertex>,
    device: &Device,
    positions: &[Vec3],
    colors: &[Rgb],
    right: Vec3,
    up: Vec3,
) {
    let p = device.placement;
    let turn = turn_of(device);
    let size = Vec3::from(device.info.kind.size()) * p.scale;
    let average = colors.iter().map(|&c| linear(c)).sum::<Vec3>() / colors.len().max(1) as f32;
    // Unbeleuchtet bleibt ein dunkles Glas sichtbar.
    let lit = |c: Vec3| c.max(gray(0.09));

    if matches!(device.info.kind, Kind::Bulb | Kind::MoodLamp) {
        let radius = size * Vec3::new(0.5, 0.36, 0.5);
        let center = Vec3::from(p.position) + Vec3::Y * size.y * 0.12;
        b.ball(center, radius, turn, lit(average), 1.0);
        spark(halo, center, size.y * 1.9, average, 0.55, right, up);
        return;
    }
    let (dot, spread) = match device.info.kind {
        Kind::Keyboard => (Vec3::new(0.017, 0.006, 0.018), 0.035),
        Kind::Mouse => (Vec3::splat(0.012), 0.035),
        Kind::Fan => (Vec3::new(0.014, 0.014, 0.006), 0.045),
        Kind::Ram => (Vec3::new(0.022, 0.012, 0.004), 0.035),
        Kind::Strip => (Vec3::new(0.018, 0.008, 0.014), 0.075),
        _ => (Vec3::splat(0.03), 0.1),
    };
    for (&position, &color) in positions.iter().zip(colors) {
        let color = linear(color);
        b.cuboid(position, dot * p.scale, turn, lit(color), 1.0);
        spark(halo, position, spread * p.scale, color, 0.28, right, up);
    }
}

/// Ein zur Kamera gedrehtes Rechteck mit weich auslaufendem Schein.
fn spark(
    out: &mut Vec<Vertex>,
    center: Vec3,
    radius: f32,
    color: Vec3,
    strength: f32,
    right: Vec3,
    up: Vec3,
) {
    if color.max_element() < 0.03 {
        return;
    }
    for (u, v) in [
        (-1.0, -1.0),
        (1.0, -1.0),
        (1.0, 1.0),
        (-1.0, -1.0),
        (1.0, 1.0),
        (-1.0, 1.0),
    ] {
        out.push(Vertex {
            position: (center + (right * u + up * v) * radius).to_array(),
            normal: [0.0; 3],
            color: color.to_array(),
            glow: strength,
            uv: [u, v],
        });
    }
}

/// Jedes Gerät wirft Licht; lange Geräte bekommen mehrere Lichtpunkte.
fn lights(positions: &[Vec3], colors: &[Rgb], kind: Kind, out: &mut Vec<Light>) {
    let (parts, strength, reach) = match kind {
        Kind::Bulb | Kind::MoodLamp => (1, 1.5, 2.6),
        Kind::Ceiling => (1, 2.0, 3.5),
        Kind::Strip => (5, 0.45, 1.4),
        Kind::Keyboard => (3, 0.16, 0.55),
        Kind::Fan => (1, 0.35, 0.7),
        Kind::Ram | Kind::Mouse => (1, 0.15, 0.4),
    };
    let chunk = positions.len().div_ceil(parts).max(1);
    for (p, c) in positions.chunks(chunk).zip(colors.chunks(chunk)) {
        let position = p.iter().sum::<Vec3>() / p.len() as f32;
        let color = c.iter().map(|&c| linear(c)).sum::<Vec3>() / c.len() as f32 * strength;
        if color.max_element() > 0.01 && out.len() < MAX_LIGHTS {
            out.push(Light {
                position: position.extend(reach).to_array(),
                color: color.extend(0.0).to_array(),
            });
        }
    }
}

pub fn build(scene: &Scene, camera: &Camera, selected: Option<Selection>) -> Geometry {
    let eye = camera.eye();
    let forward = (camera.target - eye).normalize();
    let right = forward.cross(Vec3::Y).normalize_or(Vec3::X);
    let up = right.cross(forward);
    let mut b = Builder { out: Vec::new() };
    let mut halo = Vec::new();
    let mut lamps = Vec::new();
    room(&mut b, &scene.room, eye);
    for (i, piece) in scene.furniture.iter().enumerate() {
        furnishing(&mut b, piece);
        if selected == Some(Selection::Furniture(i)) {
            let (center, half) = extent(piece);
            let turn = Quat::from_rotation_y(piece.yaw.to_radians());
            outline(&mut b, center, half, turn);
        }
    }
    for (i, device) in scene.devices.iter().enumerate() {
        let positions: Vec<Vec3> = scene.led_positions(i).map(Vec3::from).collect();
        let colors = &scene.frame[i];
        body(&mut b, device);
        leds(&mut b, &mut halo, device, &positions, colors, right, up);
        lights(&positions, colors, device.info.kind, &mut lamps);
        if selected == Some(Selection::Device(i)) {
            let p = device.placement;
            let half = Vec3::from(device.info.kind.size()) * p.scale / 2.0;
            outline(&mut b, p.position.into(), half, turn_of(device));
        }
    }
    Geometry {
        solid: b.out,
        halo,
        lights: lamps,
    }
}

/// Weißer Drahtrahmen um das Gewählte.
fn outline(b: &mut Builder, center: Vec3, half: Vec3, turn: Quat) {
    let half = half + gray(0.025);
    for axis in 0..3 {
        for (i, j) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
            let mut offset = Vec3::ZERO;
            offset[(axis + 1) % 3] = half[(axis + 1) % 3] * i;
            offset[(axis + 2) % 3] = half[(axis + 2) % 3] * j;
            let mut edge = gray(0.006);
            edge[axis] = half[axis] * 2.0;
            b.cuboid(center + turn * offset, edge, turn, gray(0.95), 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rgb_canvas::backend::{Backend, FakeBackend};

    fn scene() -> Scene {
        Scene::new(FakeBackend.devices())
    }

    fn camera(preset: usize) -> Camera {
        Camera::framing(preset, &Room::default())
    }

    #[test]
    fn click_on_a_projected_device_picks_it() {
        let scene = scene();
        for preset in 0..3 {
            let camera = Camera::framing(preset, &Room::default());
            // Sofalicht und Fensterbank stehen aus jedem Blickwinkel frei.
            for device in [5, 8] {
                let at = Vec3::from(scene.devices[device].placement.position);
                let (x, y) = camera.project(at, 2.0).unwrap();
                assert_eq!(camera.pick(&scene, x, y, 2.0), Some(device));
            }
        }
    }

    #[test]
    fn plane_hit_matches_projection() {
        let camera = camera(0);
        let point = Vec3::new(0.4, 0.77, -1.2);
        let (x, y) = camera.project(point, 1.7).unwrap();
        let hit = camera.on_plane(x, y, 1.7, 0.77).unwrap();
        assert!((hit - point).length() < 1e-3, "{hit}");
    }

    #[test]
    fn floor_of_any_shape_is_covered_exactly() {
        let mut room = Room {
            height: 2.5,
            corners: vec![
                [0.0, 0.0],
                [4.0, 0.0],
                [4.0, 2.0],
                [2.0, 2.0],
                [2.0, 4.0],
                [0.0, 4.0],
            ],
        };
        for _ in 0..2 {
            let area: f32 = triangulate(&room)
                .iter()
                .map(|&corners| {
                    let part = Room {
                        height: 2.5,
                        corners: corners.to_vec(),
                    };
                    part.signed_area().abs()
                })
                .sum();
            assert!((area - 12.0).abs() < 1e-4, "{area}");
            // Auch andersherum gezeichnet.
            room.corners.reverse();
        }
    }

    #[test]
    fn click_on_furniture_picks_it() {
        let scene = scene();
        let camera = camera(2);
        // Von oben: die Mitte des Sofas liegt frei.
        let (center, _) = extent(&scene.furniture[6]);
        let (x, y) = camera.project(center, 2.0).unwrap();
        assert_eq!(camera.pick_furniture(&scene, x, y, 2.0), Some(6));
        assert_eq!(camera.pick_furniture(&scene, 0.01, 0.01, 2.0), None);
    }

    #[test]
    fn dark_scene_casts_no_light() {
        let mut scene = scene();
        assert!(!build(&scene, &camera(0), None).lights.is_empty());
        scene.power = false;
        scene.advance(0.0);
        let dark = build(&scene, &camera(0), Some(Selection::Device(0)));
        assert!(dark.lights.is_empty() && dark.halo.is_empty());
    }
}
