//! Auswählen, Ziehen, Ändern und Rückgängig: alles, was Maus und Tasten am Raum tun.

use std::collections::BTreeSet;

use glam::Vec3;
use rgb_canvas::engine::{Device, Scene};
use rgb_canvas::layout::{Furniture, FurnitureKind, Kind};

use crate::view::Camera;

const UNDO_STEPS: usize = 50;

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
}

struct Snapshot {
    devices: Vec<Device>,
    furniture: Vec<Furniture>,
    removed: BTreeSet<String>,
}

#[derive(Default)]
pub struct Editor {
    pub selected: Option<Selection>,
    /// Einrichten-Modus: nur dann lassen sich Möbel anfassen.
    pub editing: bool,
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

fn move_item(scene: &mut Scene, item: Selection, delta: Vec3) {
    let room = scene.room;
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
            scene.devices = previous.devices;
            scene.furniture = previous.furniture;
            scene.removed = previous.removed;
            self.selected = None;
            self.drag = None;
            self.last = None;
        }
    }

    pub fn set_editing(&mut self, editing: bool) {
        self.editing = editing;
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
            None => {}
        }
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
        let room = scene.room;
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
