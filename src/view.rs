//! Kamera, Auswahl per Mausklick und die Dreiecke, aus denen das Bild besteht.
//! Alles ohne Grafikkarte, damit es sich testen lässt.

use glam::{Mat4, Quat, Vec3, Vec4};
use rgb_canvas::effects::Rgb;
use rgb_canvas::engine::{Device, Scene};
use rgb_canvas::layout::{Kind, Room};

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
    pub fn preset(index: usize) -> Camera {
        let (yaw, pitch, distance) = match index {
            1 => (0.0, 10.0, 6.4),  // von vorne
            2 => (0.0, 88.0, 7.4),  // von oben
            _ => (22.0, 35.0, 7.7), // schräg
        };
        Camera {
            yaw,
            pitch,
            distance,
            target: Vec3::new(0.0, 0.4, 0.1),
        }
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw = (self.yaw - dx * 180.0).clamp(-85.0, 85.0);
        self.pitch = (self.pitch + dy * 120.0).clamp(2.0, 88.0);
    }

    pub fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance * factor).clamp(1.2, 10.0);
    }

    pub fn eye(&self) -> Vec3 {
        let (sy, cy) = self.yaw.to_radians().sin_cos();
        let (sp, cp) = self.pitch.to_radians().sin_cos();
        self.target + Vec3::new(sy * cp, sp, cy * cp) * self.distance
    }

    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        let projection = Mat4::perspective_rh(FOV.to_radians(), aspect, 0.05, 60.0);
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

/// Raum mit Möbeln als Orientierung. Wände vor der Kamera bleiben offen.
fn room(b: &mut Builder, room: &Room, eye: Vec3) {
    let (w, h, d) = (room.width / 2.0, room.height, room.depth / 2.0);
    let v = Vec3::new;
    let floor = [v(-w, 0.0, -d), v(w, 0.0, -d), v(w, 0.0, d), v(-w, 0.0, d)];
    b.quad(floor, Vec3::Y, gray(0.22), 0.0);
    let back = [v(-w, 0.0, -d), v(w, 0.0, -d), v(w, h, -d), v(-w, h, -d)];
    b.quad(back, Vec3::Z, gray(0.3), 0.0);
    for (x, inward) in [(-w, Vec3::X), (w, -Vec3::X)] {
        if (eye - v(x, 0.0, 0.0)).dot(inward) > 0.0 {
            let side = [v(x, 0.0, -d), v(x, 0.0, d), v(x, h, d), v(x, h, -d)];
            b.quad(side, inward, gray(0.26), 0.0);
        }
    }
    let mut block = |center: [f32; 3], size: [f32; 3], shade: f32| {
        b.cuboid(center.into(), size.into(), Quat::IDENTITY, gray(shade), 0.0);
    };
    // Schreibtisch mit Monitor und PC-Gehäuse.
    block([0.75, 0.73, -1.5], [1.9, 0.04, 0.75], 0.36);
    for x in [-0.15, 1.65] {
        block([x, 0.355, -1.5], [0.05, 0.71, 0.65], 0.2);
    }
    block([0.45, 1.14, -1.72], [0.82, 0.48, 0.03], 0.07);
    block([0.45, 0.85, -1.76], [0.06, 0.2, 0.04], 0.15);
    block([0.45, 0.755, -1.72], [0.28, 0.01, 0.18], 0.15);
    block([1.45, 0.98, -1.58], [0.24, 0.46, 0.28], 0.1);
    // Fenster mit Bank an der Rückwand.
    block([-1.05, 1.5, -1.985], [1.0, 0.9, 0.02], 0.45);
    block([-1.05, 0.91, -1.88], [1.15, 0.04, 0.22], 0.4);
    // Fernseher links.
    block([-2.47, 1.15, -0.3], [0.04, 0.68, 1.2], 0.06);
    block([-2.25, 0.25, -0.3], [0.45, 0.5, 1.5], 0.24);
    // Sofa.
    block([-0.9, 0.22, 1.25], [1.8, 0.44, 0.8], 0.3);
    block([-0.9, 0.62, 1.62], [1.8, 0.4, 0.18], 0.28);
    // Regale unter den Stimmungslichtern.
    for x in [-2.1, 2.15] {
        block([x, 0.25, -1.65], [0.4, 0.5, 0.4], 0.24);
    }
    // Klavier rechts.
    block([2.22, 0.55, 0.45], [0.45, 1.1, 1.45], 0.12);
    block([1.93, 0.72, 0.45], [0.18, 0.08, 1.35], 0.55);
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

pub fn build(scene: &Scene, camera: &Camera, selected: Option<usize>) -> Geometry {
    let eye = camera.eye();
    let forward = (camera.target - eye).normalize();
    let right = forward.cross(Vec3::Y).normalize_or(Vec3::X);
    let up = right.cross(forward);
    let mut b = Builder { out: Vec::new() };
    let mut halo = Vec::new();
    let mut lamps = Vec::new();
    room(&mut b, &scene.room, eye);
    for (i, device) in scene.devices.iter().enumerate() {
        let positions: Vec<Vec3> = scene.led_positions(i).map(Vec3::from).collect();
        let colors = &scene.frame[i];
        body(&mut b, device);
        leds(&mut b, &mut halo, device, &positions, colors, right, up);
        lights(&positions, colors, device.info.kind, &mut lamps);
        if selected == Some(i) {
            outline(&mut b, device);
        }
    }
    Geometry {
        solid: b.out,
        halo,
        lights: lamps,
    }
}

/// Weißer Drahtrahmen um das gewählte Gerät.
fn outline(b: &mut Builder, device: &Device) {
    let p = device.placement;
    let turn = turn_of(device);
    let half = Vec3::from(device.info.kind.size()) * p.scale / 2.0 + gray(0.025);
    for axis in 0..3 {
        for (i, j) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
            let mut offset = Vec3::ZERO;
            offset[(axis + 1) % 3] = half[(axis + 1) % 3] * i;
            offset[(axis + 2) % 3] = half[(axis + 2) % 3] * j;
            let mut edge = gray(0.006);
            edge[axis] = half[axis] * 2.0;
            b.cuboid(
                Vec3::from(p.position) + turn * offset,
                edge,
                turn,
                gray(0.95),
                1.0,
            );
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

    #[test]
    fn click_on_a_projected_device_picks_it() {
        let scene = scene();
        for preset in 0..3 {
            let camera = Camera::preset(preset);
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
        let camera = Camera::preset(0);
        let point = Vec3::new(0.4, 0.77, -1.2);
        let (x, y) = camera.project(point, 1.7).unwrap();
        let hit = camera.on_plane(x, y, 1.7, 0.77).unwrap();
        assert!((hit - point).length() < 1e-3, "{hit}");
    }

    #[test]
    fn dark_scene_casts_no_light() {
        let mut scene = scene();
        assert!(!build(&scene, &Camera::preset(0), None).lights.is_empty());
        scene.power = false;
        scene.advance(0.0);
        let dark = build(&scene, &Camera::preset(0), Some(0));
        assert!(dark.lights.is_empty() && dark.halo.is_empty());
    }
}
