//! Auswählen, Ziehen, Ändern und Rückgängig: alles, was Maus und Tasten am Raum tun.

use std::collections::BTreeSet;

use glam::Vec3;
use rgb_canvas::engine::{Device, Scene};
use rgb_canvas::ha::Light;
use rgb_canvas::layout::{Furniture, FurnitureKind, Kind, Room};
use rgb_canvas::openrgb::Found;

use crate::view::Camera;

const UNDO_STEPS: usize = 50;
/// Raster im Grundriss, in Metern.
const SNAP: f32 = 0.1;
/// So nah (in Bildpunkten) muss man eine Ecke bzw. ein Pluszeichen treffen.
const GRAB: f32 = 16.0;

fn snap(v: f32) -> f32 {
    (v / SNAP).round() * SNAP
}

/// Abbildung zwischen Metern im Grundriss und Bildpunkten der Ansicht.
#[derive(Clone, Copy, Debug)]
pub struct PlanView {
    pub center: [f32; 2],
    /// Bildpunkte je Meter.
    pub scale: f32,
    pub size: [f32; 2],
}

impl PlanView {
    pub fn fit(room: &Room, width: f32, height: f32) -> PlanView {
        let (low, high) = room.bounds();
        // Rand lassen, damit man Ecken nach außen ziehen kann.
        let scale = ((width - 160.0) / (high[0] - low[0]))
            .min((height - 120.0) / (high[1] - low[1]))
            .max(10.0);
        PlanView {
            center: [(low[0] + high[0]) / 2.0, (low[1] + high[1]) / 2.0],
            scale,
            size: [width, height],
        }
    }

    pub fn to_screen(self, [x, z]: [f32; 2]) -> [f32; 2] {
        [
            self.size[0] / 2.0 + (x - self.center[0]) * self.scale,
            self.size[1] / 2.0 + (z - self.center[1]) * self.scale,
        ]
    }

    pub fn to_room(self, [x, y]: [f32; 2]) -> [f32; 2] {
        [
            (x - self.size[0] / 2.0) / self.scale + self.center[0],
            (y - self.size[1] / 2.0) / self.scale + self.center[1],
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    Device(usize),
    Furniture(usize),
}

/// Was die Maus gerade zieht.
#[derive(Clone)]
enum Drag {
    /// Kamera drehen; letzter Mausort.
    Camera(f32, f32),
    /// Etwas schieben; Abstand zwischen seiner Mitte und dem Griffpunkt.
    Item {
        offset: Vec3,
        height: f32,
        /// Was auf dem Möbelstück steht und mitwandert.
        carried: Vec<Selection>,
        started: bool,
    },
    /// Ecke des Grundrisses.
    Corner { started: bool },
}

struct Snapshot {
    room: Room,
    devices: Vec<Device>,
    furniture: Vec<Furniture>,
    removed: BTreeSet<String>,
}

#[derive(Default)]
pub struct Editor {
    pub selected: Option<Selection>,
    /// Einrichten-Modus: nur dann lassen sich Möbel anfassen.
    pub editing: bool,
    /// Grundriss statt 3D-Ansicht.
    pub planning: bool,
    pub corner: Option<usize>,
    /// Bleibt während des Ziehens fest, damit nichts wegspringt.
    pub plan_view: Option<PlanView>,
    drag: Option<Drag>,
    undo: Vec<Snapshot>,
    /// Art der letzten Änderung; gleichartige in Folge zählen als ein Schritt.
    last: Option<(&'static str, Option<Selection>)>,
}

fn position(scene: &Scene, item: Selection) -> Option<Vec3> {
    match item {
        Selection::Device(i) => scene.devices.get(i).map(|d| d.placement.position.into()),
        Selection::Furniture(i) => scene.furniture.get(i).map(|f| f.position.into()),
    }
}

/// Geräte und Möbel zurück in den Raum holen.
fn fit_items(scene: &mut Scene) {
    let room = scene.room.clone();
    for d in &mut scene.devices {
        d.placement.move_by([0.0; 3], &room);
    }
    for f in &mut scene.furniture {
        f.move_by([0.0; 3], &room);
    }
}

fn move_item(scene: &mut Scene, item: Selection, delta: Vec3) {
    let room = scene.room.clone();
    match item {
        Selection::Device(i) => {
            if let Some(d) = scene.devices.get_mut(i) {
                d.placement.move_by(delta.into(), &room);
            }
        }
        Selection::Furniture(i) => {
            if let Some(f) = scene.furniture.get_mut(i) {
                f.move_by(delta.into(), &room);
            }
        }
    }
}

/// Alles, was auf dem Möbelstück steht, auch Gestapeltes.
fn carried_by(scene: &Scene, base: usize) -> Vec<Selection> {
    let mut found = Vec::new();
    let mut open = vec![base];
    while let Some(i) = open.pop() {
        let support = scene.furniture[i];
        for (j, piece) in scene.furniture.iter().enumerate() {
            let item = Selection::Furniture(j);
            if j != base && !found.contains(&item) && support.carries(piece.position) {
                found.push(item);
                open.push(j);
            }
        }
        for (j, device) in scene.devices.iter().enumerate() {
            let item = Selection::Device(j);
            if !found.contains(&item) && support.carries(device.placement.position) {
                found.push(item);
            }
        }
    }
    found
}

impl Editor {
    fn snapshot(&mut self, scene: &Scene) {
        self.undo.push(Snapshot {
            room: scene.room.clone(),
            devices: scene.devices.clone(),
            furniture: scene.furniture.clone(),
            removed: scene.removed.clone(),
        });
        if self.undo.len() > UNDO_STEPS {
            self.undo.remove(0);
        }
    }

    /// Vor einer Änderung aufrufen.
    fn record(&mut self, scene: &Scene, what: &'static str) {
        let key = Some((what, self.selected));
        if self.last != key {
            self.snapshot(scene);
            self.last = key;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn undo(&mut self, scene: &mut Scene) {
        if let Some(previous) = self.undo.pop() {
            scene.room = previous.room;
            scene.devices = previous.devices;
            scene.furniture = previous.furniture;
            scene.removed = previous.removed;
            self.selected = None;
            self.drag = None;
            self.last = None;
            self.corner = None;
            self.plan_view = None;
        }
    }

    pub fn set_editing(&mut self, editing: bool) {
        self.editing = editing;
        self.set_planning(false);
    }

    pub fn set_planning(&mut self, planning: bool) {
        self.planning = planning && self.editing;
        self.corner = None;
        self.plan_view = None;
        self.select(None);
    }

    pub fn select(&mut self, item: Option<Selection>) {
        self.selected = item;
        self.drag = None;
        self.last = None;
    }

    pub fn press(&mut self, scene: &Scene, camera: &Camera, x: f32, y: f32, aspect: f32) {
        let hit = camera
            .pick(scene, x, y, aspect)
            .map(Selection::Device)
            .or_else(|| {
                self.editing
                    .then(|| camera.pick_furniture(scene, x, y, aspect))
                    .flatten()
                    .map(Selection::Furniture)
            });
        self.select(hit);
        self.drag = Some(match hit.and_then(|h| position(scene, h).map(|p| (h, p))) {
            Some((item, at)) => {
                let grip = camera.on_plane(x, y, aspect, at.y);
                Drag::Item {
                    offset: grip.map_or(Vec3::ZERO, |g| at - g),
                    height: at.y,
                    carried: match item {
                        Selection::Furniture(i) => carried_by(scene, i),
                        Selection::Device(_) => Vec::new(),
                    },
                    started: false,
                }
            }
            None => Drag::Camera(x, y),
        });
    }

    pub fn drag(&mut self, scene: &mut Scene, camera: &mut Camera, x: f32, y: f32, aspect: f32) {
        match self.drag.clone() {
            Some(Drag::Camera(last_x, last_y)) => {
                camera.orbit(x - last_x, y - last_y);
                self.drag = Some(Drag::Camera(x, y));
            }
            Some(Drag::Item {
                offset,
                height,
                carried,
                started,
            }) => {
                let Some(item) = self.selected else { return };
                let Some(at) = position(scene, item) else {
                    return;
                };
                // Bei sehr flachem Blick liegt der Schnittpunkt weit weg; der Raum begrenzt.
                let Some(hit) = camera.on_plane(x, y, aspect, height) else {
                    return;
                };
                if !started {
                    self.snapshot(scene);
                    if let Some(Drag::Item { started, .. }) = &mut self.drag {
                        *started = true;
                    }
                }
                let mut delta = hit + offset - at;
                delta.y = 0.0;
                move_item(scene, item, delta);
                // Nur so weit mitnehmen, wie sich das Möbelstück wirklich bewegt hat.
                let moved = position(scene, item).map_or(Vec3::ZERO, |now| now - at);
                for other in carried {
                    move_item(scene, other, moved);
                }
            }
            Some(Drag::Corner { .. }) | None => {}
        }
    }

    /// Maustaste im Grundriss: Ecke greifen oder auf einer Wand eine neue setzen.
    pub fn plan_press(&mut self, scene: &mut Scene, x: f32, y: f32) {
        let Some(view) = self.plan_view else { return };
        let near = |p: [f32; 2]| {
            let [px, py] = view.to_screen(p);
            (px - x).hypot(py - y)
        };
        let corner = (0..scene.room.corners.len())
            .map(|i| (i, near(scene.room.corners[i])))
            .filter(|&(_, d)| d < GRAB)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i);
        self.last = None;
        if let Some(i) = corner {
            self.corner = Some(i);
            self.drag = Some(Drag::Corner { started: false });
            return;
        }
        let wall = scene
            .room
            .walls()
            .map(|(a, b)| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0])
            .enumerate()
            .find(|&(_, middle)| near(middle) < GRAB);
        self.corner = None;
        self.drag = None;
        if let Some((i, middle)) = wall {
            let mut room = scene.room.clone();
            room.corners.insert(i + 1, middle);
            if room.is_valid() {
                self.snapshot(scene);
                scene.room = room;
                self.corner = Some(i + 1);
                self.drag = Some(Drag::Corner { started: true });
            }
        }
    }

    pub fn plan_drag(&mut self, scene: &mut Scene, x: f32, y: f32) {
        let (Some(view), Some(i), Some(Drag::Corner { started })) =
            (self.plan_view, self.corner, &self.drag)
        else {
            return;
        };
        let started = *started;
        let target = view.to_room([x, y]).map(snap);
        let mut room = scene.room.clone();
        if room.corners.get(i).is_none_or(|&c| c == target) {
            return;
        }
        room.corners[i] = target;
        // Ungültige Formen werden nicht übernommen; die Ecke bleibt stehen.
        if room.is_valid() {
            if !started {
                self.snapshot(scene);
                self.drag = Some(Drag::Corner { started: true });
            }
            scene.room = room;
        }
    }

    /// Maustaste losgelassen: nach einem Umbau alles in den Raum holen.
    pub fn release(&mut self, scene: &mut Scene) {
        if matches!(self.drag, Some(Drag::Corner { started: true })) {
            fit_items(scene);
            self.plan_view = None;
        }
        self.drag = None;
    }

    pub fn move_corner(&mut self, scene: &mut Scene, dx: f32, dz: f32) {
        let Some(i) = self.corner.filter(|&i| i < scene.room.corners.len()) else {
            return;
        };
        let mut room = scene.room.clone();
        let [x, z] = room.corners[i];
        room.corners[i] = [snap(x + dx), snap(z + dz)];
        if room.is_valid() {
            self.record(scene, "corner");
            scene.room = room;
            fit_items(scene);
        }
    }

    pub fn cycle_corner(&mut self, scene: &Scene, step: i32) {
        let n = scene.room.corners.len() as i32;
        let next = self.corner.map_or(0, |i| (i as i32 + step).rem_euclid(n));
        self.corner = Some(next as usize);
        self.last = None;
    }

    pub fn remove_corner(&mut self, scene: &mut Scene) {
        let Some(i) = self.corner.filter(|&i| i < scene.room.corners.len()) else {
            return;
        };
        let mut room = scene.room.clone();
        room.corners.remove(i);
        if room.is_valid() {
            self.snapshot(scene);
            scene.room = room;
            fit_items(scene);
            self.corner = None;
            self.plan_view = None;
            self.last = None;
        }
    }

    /// Breite (0) oder Tiefe (2) des ganzen Grundrisses strecken, oder Höhe (1) setzen.
    pub fn resize_room(&mut self, scene: &mut Scene, axis: usize, value: f32) {
        let mut room = scene.room.clone();
        let (low, high) = room.bounds();
        if axis == 1 {
            room.height = snap(value).clamp(1.8, 5.0);
        } else {
            let i = axis / 2;
            let middle = (low[i] + high[i]) / 2.0;
            let factor = snap(value) / (high[i] - low[i]);
            for corner in &mut room.corners {
                corner[i] = middle + (corner[i] - middle) * factor;
            }
        }
        if !room.is_valid() || room == scene.room {
            return;
        }
        self.record(
            scene,
            ["room width", "room height", "room depth"][axis.min(2)],
        );
        let ceiling = scene.room.height;
        scene.room = room;
        // Deckenlichter bleiben an der Decke.
        for d in &mut scene.devices {
            if d.info.kind == Kind::Ceiling && d.placement.position[1] > ceiling - 0.2 {
                d.placement.position[1] += scene.room.height - ceiling;
            }
        }
        fit_items(scene);
        self.plan_view = None;
    }

    /// Aus jeder Form wieder ein Rechteck gleicher Außenmaße machen.
    pub fn square_room(&mut self, scene: &mut Scene) {
        let (low, high) = scene.room.bounds();
        self.snapshot(scene);
        scene.room = Room::rectangle(
            [(low[0] + high[0]) / 2.0, (low[1] + high[1]) / 2.0],
            high[0] - low[0],
            high[1] - low[1],
            scene.room.height,
        );
        self.corner = None;
        self.plan_view = None;
        self.last = None;
    }

    /// Nächstes (`step` = 1) oder voriges Teil mit der Tastatur wählen.
    pub fn cycle(&mut self, scene: &Scene, step: i32) {
        let devices = scene.devices.len() as i32;
        let pieces = if self.editing {
            scene.furniture.len() as i32
        } else {
            0
        };
        let total = devices + pieces;
        if total == 0 {
            return;
        }
        let next = match self.selected {
            None => 0,
            Some(Selection::Device(i)) => (i as i32 + step).rem_euclid(total),
            Some(Selection::Furniture(i)) => (devices + i as i32 + step).rem_euclid(total),
        };
        self.select(Some(if next < devices {
            Selection::Device(next as usize)
        } else {
            Selection::Furniture((next - devices) as usize)
        }));
    }

    pub fn nudge(&mut self, scene: &mut Scene, delta: Vec3) {
        let Some(item) = self.selected else { return };
        self.record(scene, "move");
        let carried = match item {
            Selection::Furniture(i) if i < scene.furniture.len() => carried_by(scene, i),
            _ => Vec::new(),
        };
        let Some(at) = position(scene, item) else {
            return;
        };
        move_item(scene, item, delta);
        let moved = position(scene, item).map_or(Vec3::ZERO, |now| now - at);
        for other in carried {
            move_item(scene, other, moved);
        }
    }

    /// Unterkante (Möbel) bzw. Mitte (Gerät) über dem Boden.
    pub fn set_height(&mut self, scene: &mut Scene, height: f32) {
        let Some(at) = self.selected.and_then(|s| position(scene, s)) else {
            return;
        };
        self.nudge(scene, Vec3::Y * (height - at.y));
    }

    pub fn rotate(&mut self, scene: &mut Scene, degrees: f32) {
        self.record(scene, "rotate");
        let degrees = degrees.round().clamp(0.0, 360.0);
        match self.selected {
            Some(Selection::Device(i)) => {
                if let Some(d) = scene.devices.get_mut(i) {
                    d.placement.yaw = degrees;
                }
            }
            Some(Selection::Furniture(i)) => {
                if let Some(f) = scene.furniture.get_mut(i) {
                    f.yaw = degrees;
                }
            }
            None => {}
        }
    }

    pub fn resize_device(&mut self, scene: &mut Scene, factor: f32) {
        self.record(scene, "scale");
        if let Some(Selection::Device(i)) = self.selected {
            if let Some(d) = scene.devices.get_mut(i) {
                d.placement.scale = factor.clamp(0.4, 2.5);
            }
        }
    }

    /// Breite (0), Höhe (1) oder Tiefe (2) eines Möbelstücks.
    pub fn resize_furniture(&mut self, scene: &mut Scene, axis: usize, value: f32) {
        self.record(scene, ["width", "tall", "depth"][axis.min(2)]);
        let room = scene.room.clone();
        if let Some(Selection::Furniture(i)) = self.selected {
            if let Some(f) = scene.furniture.get_mut(i) {
                f.size[axis.min(2)] = value;
                f.limit(&room);
            }
        }
    }

    pub fn add_furniture(&mut self, scene: &mut Scene, kind: FurnitureKind) {
        self.snapshot(scene);
        scene.furniture.push(Furniture::new(kind, 0.0, 0.0));
        self.select(Some(Selection::Furniture(scene.furniture.len() - 1)));
    }

    pub fn add_device(&mut self, scene: &mut Scene, kind: Kind) {
        self.snapshot(scene);
        let i = scene.new_device(kind);
        self.select(Some(Selection::Device(i)));
    }

    pub fn add_lamp(&mut self, scene: &mut Scene, light: &Light) {
        self.snapshot(scene);
        scene.add_lamp(light);
        self.last = None;
    }

    pub fn add_pc(&mut self, scene: &mut Scene, found: &Found) {
        self.snapshot(scene);
        scene.add_pc(found);
        self.last = None;
    }

    /// Verbindung zur echten Lampe oder zum PC lösen; das Gerät bleibt im Raum.
    pub fn unlink(&mut self, scene: &mut Scene, device: usize) {
        if scene
            .devices
            .get(device)
            .is_some_and(|d| d.lamp.is_some() || d.pc.is_some())
        {
            self.snapshot(scene);
            scene.devices[device].lamp = None;
            scene.devices[device].pc = None;
            scene.devices[device].pc_pace = None;
            self.last = None;
        }
    }

    pub fn delete(&mut self, scene: &mut Scene) {
        if !self.editing {
            return;
        }
        match self.selected {
            Some(Selection::Device(i)) if i < scene.devices.len() => {
                self.snapshot(scene);
                scene.remove_device(i);
            }
            Some(Selection::Furniture(i)) if i < scene.furniture.len() => {
                self.snapshot(scene);
                scene.furniture.remove(i);
            }
            _ => {}
        }
        self.select(None);
    }

    pub fn clear_furniture(&mut self, scene: &mut Scene) {
        self.snapshot(scene);
        scene.furniture.clear();
        self.select(None);
    }

    pub fn rename(&mut self, scene: &mut Scene, name: &str) {
        let Some(Selection::Device(i)) = self.selected else {
            return;
        };
        self.record(scene, "rename");
        scene.rename_device(i, name);
    }

    pub fn reset_layout(&mut self, scene: &mut Scene) {
        self.snapshot(scene);
        self.last = None;
        for d in &mut scene.devices {
            d.placement = d.info.placement;
        }
        fit_items(scene);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rgb_canvas::backend::{Backend, FakeBackend};

    fn setup() -> (Editor, Scene) {
        let editor = Editor {
            editing: true,
            ..Editor::default()
        };
        (editor, Scene::new(FakeBackend.devices()))
    }

    #[test]
    fn desk_takes_its_things_along_and_undo_brings_them_back() {
        let (mut editor, mut scene) = setup();
        let before = (scene.furniture.clone(), scene.devices[0].placement);
        editor.select(Some(Selection::Furniture(0)));
        editor.nudge(&mut scene, Vec3::new(0.0, 0.0, 0.5));
        assert_eq!(scene.devices[0].placement.position[2], -1.28 + 0.5);
        assert_eq!(scene.furniture[1].position[2], -1.72 + 0.5);
        editor.undo(&mut scene);
        assert_eq!(
            (scene.furniture.clone(), scene.devices[0].placement),
            before
        );
    }

    #[test]
    fn new_corner_makes_an_l_shape_and_undo_restores_the_room() {
        let (mut editor, mut scene) = setup();
        editor.set_planning(true);
        let view = PlanView::fit(&scene.room, 1000.0, 600.0);
        editor.plan_view = Some(view);
        // Pluszeichen auf der vorderen Wand nach hinten ziehen.
        let [x, y] = view.to_screen([0.0, 2.0]);
        editor.plan_press(&mut scene, x, y);
        assert_eq!(scene.room.corners.len(), 5);
        let [x, y] = view.to_screen([0.0, 0.53]);
        editor.plan_drag(&mut scene, x, y);
        editor.release(&mut scene);
        assert!((scene.room.corners[3][1] - 0.5).abs() < 1e-4);
        assert!(scene.devices.iter().all(|d| d.placement.position[2] <= 2.0));
        editor.undo(&mut scene);
        assert_eq!(scene.room, Room::default());
    }

    #[test]
    fn shrinking_the_room_keeps_everything_inside() {
        let (mut editor, mut scene) = setup();
        editor.set_planning(true);
        editor.resize_room(&mut scene, 0, 3.0);
        editor.resize_room(&mut scene, 1, 3.0);
        assert_eq!(scene.room.bounds(), ([-1.5, -2.0], [1.5, 2.0]));
        assert!(scene
            .devices
            .iter()
            .all(|d| d.placement.position[0].abs() <= 1.5 + 1e-4));
        assert!(scene
            .furniture
            .iter()
            .all(|f| f.position[0].abs() <= 1.5 + 1e-4));
    }

    #[test]
    fn delete_only_while_editing_and_slider_steps_merge() {
        let (mut editor, mut scene) = setup();
        editor.select(Some(Selection::Furniture(0)));
        editor.resize_furniture(&mut scene, 0, 1.0);
        editor.resize_furniture(&mut scene, 0, 1.2);
        editor.undo(&mut scene);
        assert_eq!(scene.furniture[0].size[0], 1.9);
        assert!(!editor.can_undo());

        editor.set_editing(false);
        editor.select(Some(Selection::Device(0)));
        editor.delete(&mut scene);
        assert_eq!(scene.devices.len(), 10);
    }
}
