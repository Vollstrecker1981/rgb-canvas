//! Verbindet die Slint-Oberfläche mit der Engine.

mod editor;
mod gpu;
mod view;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use editor::{Editor, PlanView, Selection};
use rgb_canvas::backend::FakeBackend;
use rgb_canvas::config::{self, Settings};
use rgb_canvas::control::Command;
use rgb_canvas::effects::{Effect, Rgb};
use rgb_canvas::engine::{self, Scene};
use rgb_canvas::layout::{FurnitureKind, Kind, Placement};
use slint::wgpu_30::WGPUConfiguration;
use slint::{
    Color, ComponentHandle, GraphicsAPI, Image, Model, ModelRc, RenderingState, Rgb8Pixel,
    SharedPixelBuffer, VecModel,
};

slint::include_modules!();

const PALETTE: [Rgb; 7] = [
    Rgb(0, 170, 255),
    Rgb(124, 108, 255),
    Rgb(255, 40, 160),
    Rgb(255, 40, 30),
    Rgb(255, 150, 0),
    Rgb(40, 230, 110),
    Rgb(255, 255, 255),
];

fn color(c: Rgb) -> Color {
    Color::from_rgb_u8(c.0, c.1, c.2)
}

fn preview(effect: Effect, t: f32, tint: Rgb) -> Image {
    let (w, h) = (160u32, 80u32);
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(w, h);
    for (i, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let x = (i as u32 % w) as f32 / w as f32;
        let y = (i as u32 / w) as f32 / h as f32;
        let Rgb(r, g, b) = effect.color([x, 1.0 - y, 0.5], t, tint);
        *pixel = Rgb8Pixel { r, g, b };
    }
    Image::from_rgb8(buffer)
}

struct Ui {
    scene: Arc<Mutex<Scene>>,
    effects: Rc<VecModel<EffectCard>>,
    devices: Rc<VecModel<DeviceView>>,
    renderer: RefCell<Option<gpu::Renderer>>,
    camera: Cell<view::Camera>,
    editor: RefCell<Editor>,
}

/// Schreibt die Einstellungen, sobald sie sich geändert haben.
struct Autosave {
    path: Option<std::path::PathBuf>,
    saved: RefCell<Option<Settings>>,
}

impl Autosave {
    fn run(&self, scene: &Mutex<Scene>) {
        let Some(path) = &self.path else { return };
        let mut saved = self.saved.borrow_mut();
        let current = Settings::capture(&scene.lock().expect("Scene-Lock"), saved.as_ref());
        if saved.as_ref() == Some(&current) {
            return;
        }
        match config::save(path, &current) {
            Ok(()) => *saved = Some(current),
            Err(error) => eprintln!("Einstellungen nicht gespeichert: {error}"),
        }
    }
}

impl Ui {
    /// Aktuellen Zustand der Engine in die Modelle übertragen.
    fn refresh(&self, app: &AppWindow) {
        let scene = self.scene.lock().expect("Scene-Lock");
        let (width, height) = (app.get_view_width(), app.get_view_height());
        let aspect = if height > 0.0 { width / height } else { 2.0 };
        let camera = self.camera.get();
        self.show_selection(app, &scene);
        let selected = self.editor.borrow().selected;
        if app.get_page() == 0 {
            // Nur die Vorschau des aktiven Effekts bewegt sich, der Rest steht still.
            let active = app.get_selected_effect() as usize;
            if let (Some(&effect), Some(mut card)) =
                (Effect::ALL.get(active), self.effects.row_data(active))
            {
                card.preview = preview(effect, scene.phase, scene.color);
                self.effects.set_row_data(active, card);
            }
            if self.editor.borrow().planning {
                self.draw_plan(app, &scene);
            } else {
                self.draw_room(app, &scene);
            }
        }
        // Von Beschriftungen, die sich überdecken würden, bleibt nur die erste stehen,
        // außer beim gewählten Gerät.
        let mut taken: Vec<(f32, f32)> = Vec::new();
        for (i, device) in scene.devices.iter().enumerate() {
            let p = device.placement;
            let below = glam::Vec3::from(p.position)
                - glam::Vec3::Y * device.info.kind.size()[1] * p.scale * 0.6;
            let label = camera.project(below, aspect);
            let (label_x, label_y) = label.unwrap_or_default();
            let line = 20.0 / height.max(1.0);
            let column = 100.0 / width.max(1.0);
            let free = !taken
                .iter()
                .any(|&(x, y)| (x - label_x).abs() < column && (y - label_y).abs() < line);
            let visible = !self.editor.borrow().planning
                && label.is_some()
                && (free || selected == Some(Selection::Device(i)));
            if visible {
                taken.push((label_x, label_y));
            }
            let view = DeviceView {
                name: device.info.name.as_str().into(),
                led_count: scene.led_count(i) as i32,
                enabled: device.enabled,
                label_x,
                label_y,
                visible,
                height: p.position[1],
                rotation: p.yaw,
                size: p.scale,
            };
            match self.devices.row_data(i) {
                Some(old) if old != view => self.devices.set_row_data(i, view),
                Some(_) => {}
                None => self.devices.push(view),
            }
        }
        while self.devices.row_count() > scene.devices.len() {
            self.devices.remove(scene.devices.len());
        }
    }

    /// Was gewählt ist und wie groß es ist.
    fn show_selection(&self, app: &AppWindow, scene: &Scene) {
        let editor = self.editor.borrow();
        let device = match editor.selected {
            Some(Selection::Device(i)) if i < scene.devices.len() => Some(i),
            _ => None,
        };
        let piece = match editor.selected {
            Some(Selection::Furniture(i)) => scene.furniture.get(i),
            _ => None,
        };
        app.set_editing(editor.editing);
        app.set_planning(editor.planning);
        app.set_room_height(scene.room.height);
        let (low, high) = scene.room.bounds();
        app.set_room_width(high[0] - low[0]);
        app.set_room_depth(high[1] - low[1]);
        app.set_can_undo(editor.can_undo());
        app.set_selected_device(device.map_or(-1, |i| i as i32));
        app.set_has_furniture(piece.is_some());
        if let Some(f) = piece {
            app.set_furniture(FurnitureView {
                name: f.kind.name().into(),
                rotation: f.yaw,
                width: f.size[0],
                height: f.size[1],
                depth: f.size[2],
                elevation: f.position[1],
            });
        }
    }

    /// Grundriss von oben, in Bildpunkten der Ansicht.
    fn draw_plan(&self, app: &AppWindow, scene: &Scene) {
        let (width, height) = (app.get_view_width(), app.get_view_height());
        if width < 8.0 || height < 8.0 {
            return;
        }
        let (view, selected) = {
            let mut editor = self.editor.borrow_mut();
            let fits = editor.plan_view.is_some_and(|v| v.size == [width, height]);
            if !fits {
                editor.plan_view = Some(PlanView::fit(&scene.room, width, height));
            }
            let Some(view) = editor.plan_view else { return };
            (view, editor.corner)
        };
        let outline = |points: &[[f32; 2]]| {
            let mut path = String::new();
            for (i, &p) in points.iter().enumerate() {
                let [x, y] = view.to_screen(p);
                let command = if i == 0 { 'M' } else { 'L' };
                path += &format!("{command} {x:.1} {y:.1} ");
            }
            path + "Z "
        };
        app.set_plan_walls(outline(&scene.room.corners).into());
        let furniture: String = scene
            .furniture
            .iter()
            .map(|f| {
                let place = Placement::new(f.position, f.yaw);
                let (w, d) = (f.size[0] / 2.0, f.size[2] / 2.0);
                let corners = [[-w, -d], [w, -d], [w, d], [-w, d]].map(|[x, z]| {
                    let p = place.map([x, 0.0, z]);
                    [p[0], p[2]]
                });
                outline(&corners)
            })
            .collect();
        app.set_plan_furniture(furniture.into());
        let at = |p: [f32; 2], text: String, current: bool| {
            let [x, y] = view.to_screen(p);
            PlanMark {
                x,
                y,
                text: text.into(),
                current,
            }
        };
        let corners: Vec<PlanMark> = scene
            .room
            .corners
            .iter()
            .enumerate()
            .map(|(i, &c)| at(c, String::new(), selected == Some(i)))
            .collect();
        let walls: Vec<PlanMark> = scene
            .room
            .walls()
            .map(|(a, b)| {
                let length = (a[0] - b[0]).hypot(a[1] - b[1]);
                let middle = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
                let text = format!("{length:.2} m").replace('.', ",");
                at(middle, text, false)
            })
            .collect();
        let lamps: Vec<PlanMark> = scene
            .devices
            .iter()
            .map(|d| {
                let p = d.placement.position;
                at([p[0], p[2]], d.info.name.clone(), false)
            })
            .collect();
        app.set_plan_corners(ModelRc::new(VecModel::from(corners)));
        app.set_plan_wall_marks(ModelRc::new(VecModel::from(walls)));
        app.set_plan_devices(ModelRc::new(VecModel::from(lamps)));
        app.set_has_corner(selected.is_some());
    }

    fn draw_room(&self, app: &AppWindow, scene: &Scene) {
        let scale = app.window().scale_factor();
        let width = (app.get_view_width() * scale) as u32;
        let height = (app.get_view_height() * scale) as u32;
        if width < 8 || height < 8 {
            return;
        }
        if let Some(renderer) = self.renderer.borrow_mut().as_mut() {
            let camera = self.camera.get();
            let geometry = view::build(scene, &camera, self.editor.borrow().selected);
            let texture = renderer.render(&geometry, &camera, width, height);
            match Image::try_from(texture) {
                Ok(image) => app.set_room(image),
                Err(error) => eprintln!("Bild konnte nicht übernommen werden: {error}"),
            }
        }
    }

    fn aspect(app: &AppWindow) -> f32 {
        app.get_view_width() / app.get_view_height().max(1.0)
    }
}

fn main() -> Result<(), slint::PlatformError> {
    slint::BackendSelector::new()
        .require_wgpu_30(WGPUConfiguration::default())
        .select()
        .inspect_err(|_| {
            eprintln!(
                "Keine nutzbare Grafikkarte gefunden. Prüfe, ob der Vulkan-Treiber installiert ist. \
                 Zum Ausprobieren ohne Grafikkarte: SLINT_WGPU_CPU=1 setzen."
            );
        })?;
    let app = AppWindow::new()?;
    let scene = engine::start(Box::new(FakeBackend));

    let path = config::default_path();
    let saved = path.as_deref().and_then(config::load);
    {
        let mut scene = scene.lock().expect("Scene-Lock");
        if let Some(settings) = &saved {
            settings.apply(&mut scene);
        }
        // Die Bedienelemente zeigen den geladenen Stand.
        app.set_selected_effect(
            Effect::ALL
                .iter()
                .position(|&e| e == scene.effect)
                .unwrap_or(0) as i32,
        );
        app.set_color_index(
            PALETTE
                .iter()
                .position(|&c| c == scene.color)
                .map_or(-1, |i| i as i32),
        );
        app.set_speed(scene.speed);
        app.set_brightness(scene.brightness);
        app.set_power(scene.power);
    }
    let autosave = Rc::new(Autosave {
        path,
        saved: RefCell::new(saved),
    });
    app.set_version(env!("RGB_CANVAS_VERSION").into());

    let cards: Vec<EffectCard> = Effect::ALL
        .into_iter()
        .map(|e| EffectCard {
            name: e.name().into(),
            description: e.description().into(),
            preview: preview(e, 0.0, PALETTE[0]),
            uses_color: e.uses_color(),
        })
        .collect();
    let ui = Rc::new(Ui {
        scene,
        effects: Rc::new(VecModel::from(cards)),
        devices: Rc::new(VecModel::default()),
        renderer: RefCell::new(None),
        camera: Cell::new(view::Camera::framing(0, &Default::default())),
        editor: RefCell::new(Editor::default()),
    });

    // Der gespeicherte Raum kann größer oder kleiner als das Beispiel sein.
    ui.camera.set(view::Camera::framing(
        0,
        &ui.scene.lock().expect("Scene-Lock").room,
    ));

    // Die Grafikkarte steht erst bereit, wenn Slint das Fenster angelegt hat.
    let setup = ui.clone();
    app.window()
        .set_rendering_notifier(move |state, api| {
            if let (RenderingState::RenderingSetup, GraphicsAPI::WGPU30 { device, queue, .. }) =
                (state, api)
            {
                *setup.renderer.borrow_mut() =
                    Some(gpu::Renderer::new(device.clone(), queue.clone()));
            }
        })
        .map_err(|e| slint::PlatformError::Other(e.to_string()))?;

    app.set_effects(ui.effects.clone().into());
    app.set_devices(ui.devices.clone().into());
    app.set_palette(ModelRc::new(VecModel::from(
        PALETTE.iter().map(|&c| color(c)).collect::<Vec<_>>(),
    )));
    let names = |list: Vec<&str>| {
        ModelRc::new(VecModel::from(
            list.into_iter()
                .map(slint::SharedString::from)
                .collect::<Vec<_>>(),
        ))
    };
    app.set_furniture_catalog(names(FurnitureKind::ALL.iter().map(|k| k.name()).collect()));
    app.set_device_catalog(names(Kind::ALL.iter().map(|k| k.name()).collect()));
    app.set_simulated(true);
    ui.refresh(&app);

    // Jede Aktion ändert die Szene und zeigt das Ergebnis sofort an.
    macro_rules! on {
        ($handler:ident, |$ui:ident, $app:ident, $scene:ident $(, $arg:ident)*| $body:block) => {{
            let ui = ui.clone();
            let weak = app.as_weak();
            app.$handler(move |$($arg),*| {
                let Some($app) = weak.upgrade() else { return };
                let $ui = &ui;
                {
                    let mut $scene = $ui.scene.lock().expect("Scene-Lock");
                    $body
                    $scene.advance(0.0);
                }
                $ui.refresh(&$app);
            });
        }};
    }

    on!(on_select_effect, |ui, app, scene, i| {
        if let Some(&effect) = Effect::ALL.get(i as usize) {
            scene.apply(Command::SetEffect(effect));
            app.set_selected_effect(i);
        }
    });
    on!(on_set_speed, |ui, app, scene, v| {
        scene.apply(Command::SetSpeed(v));
        app.set_speed(v);
    });
    on!(on_set_brightness, |ui, app, scene, v| {
        scene.apply(Command::SetBrightness(v));
        app.set_brightness(v);
    });
    on!(on_set_power, |ui, app, scene, on| {
        scene.apply(Command::SetPower(on));
        app.set_power(on);
    });
    on!(on_pick_color, |ui, app, scene, i| {
        if let Some(&c) = PALETTE.get(i as usize) {
            scene.apply(Command::SetColor(c));
            app.set_color_index(i);
        }
    });
    on!(on_press, |ui, app, scene, x, y| {
        let (width, height) = (app.get_view_width(), app.get_view_height());
        let mut editor = ui.editor.borrow_mut();
        if editor.planning {
            editor.plan_press(&mut scene, x * width, y * height);
        } else {
            editor.press(&scene, &ui.camera.get(), x, y, Ui::aspect(&app));
        }
    });
    on!(on_drag, |ui, app, scene, x, y| {
        let (width, height) = (app.get_view_width(), app.get_view_height());
        let mut camera = ui.camera.get();
        let mut editor = ui.editor.borrow_mut();
        if editor.planning {
            editor.plan_drag(&mut scene, x * width, y * height);
        } else {
            editor.drag(&mut scene, &mut camera, x, y, Ui::aspect(&app));
            ui.camera.set(camera);
        }
    });
    on!(on_release, |ui, app, scene| {
        ui.editor.borrow_mut().release(&mut scene);
    });
    on!(on_zoom, |ui, app, scene, factor| {
        let mut camera = ui.camera.get();
        camera.zoom(factor);
        ui.camera.set(camera);
    });
    on!(on_camera, |ui, app, scene, preset| {
        ui.camera
            .set(view::Camera::framing(preset as usize, &scene.room));
    });
    on!(on_set_editing, |ui, app, scene, editing| {
        let was_planning = ui.editor.borrow().planning;
        ui.editor.borrow_mut().set_editing(editing);
        if was_planning {
            ui.camera.set(view::Camera::framing(0, &scene.room));
        }
    });
    on!(on_set_planning, |ui, app, scene, planning| {
        ui.editor.borrow_mut().set_planning(planning);
        if !planning {
            ui.camera.set(view::Camera::framing(0, &scene.room));
        }
    });
    on!(on_resize_room, |ui, app, scene, axis, value| {
        ui.editor
            .borrow_mut()
            .resize_room(&mut scene, axis as usize, value);
    });
    on!(on_square_room, |ui, app, scene| {
        ui.editor.borrow_mut().square_room(&mut scene);
    });
    on!(on_cycle_device, |ui, app, scene, step| {
        let mut editor = ui.editor.borrow_mut();
        if editor.planning {
            editor.cycle_corner(&scene, step);
        } else {
            editor.cycle(&scene, step);
        }
    });
    on!(on_nudge_device, |ui, app, scene, x, y, z| {
        let mut editor = ui.editor.borrow_mut();
        if editor.planning {
            // Im Grundriss reichen die Pfeiltasten; das Raster ist 10 cm.
            editor.move_corner(&mut scene, x * 2.0, z * 2.0);
        } else {
            editor.nudge(&mut scene, glam::Vec3::new(x, y, z));
        }
    });
    on!(on_set_device_height, |ui, app, scene, height| {
        ui.editor.borrow_mut().set_height(&mut scene, height);
    });
    on!(on_resize_device, |ui, app, scene, factor| {
        ui.editor.borrow_mut().resize_device(&mut scene, factor);
    });
    on!(on_resize_furniture, |ui, app, scene, axis, value| {
        ui.editor
            .borrow_mut()
            .resize_furniture(&mut scene, axis as usize, value);
    });
    on!(on_rotate_device, |ui, app, scene, degrees| {
        ui.editor.borrow_mut().rotate(&mut scene, degrees);
    });
    on!(on_add_furniture, |ui, app, scene, i| {
        if let Some(&kind) = FurnitureKind::ALL.get(i as usize) {
            ui.editor.borrow_mut().add_furniture(&mut scene, kind);
        }
    });
    on!(on_add_device, |ui, app, scene, i| {
        if let Some(&kind) = Kind::ALL.get(i as usize) {
            ui.editor.borrow_mut().add_device(&mut scene, kind);
        }
    });
    on!(on_delete_selected, |ui, app, scene| {
        let mut editor = ui.editor.borrow_mut();
        if editor.planning {
            editor.remove_corner(&mut scene);
        } else {
            editor.delete(&mut scene);
        }
    });
    on!(on_clear_furniture, |ui, app, scene| {
        ui.editor.borrow_mut().clear_furniture(&mut scene);
    });
    on!(on_rename_device, |ui, app, scene, name| {
        ui.editor.borrow_mut().rename(&mut scene, &name);
    });
    on!(on_undo, |ui, app, scene| {
        ui.editor.borrow_mut().undo(&mut scene);
    });
    on!(on_deselect, |ui, app, scene| {
        ui.editor.borrow_mut().select(None);
    });
    on!(on_reset_layout, |ui, app, scene| {
        ui.editor.borrow_mut().reset_layout(&mut scene);
    });
    on!(on_enable_device, |ui, app, scene, i, on| {
        scene.apply(Command::EnableDevice(i as usize, on));
    });
    on!(on_identify_device, |ui, app, scene, i| {
        scene.apply(Command::Identify(i as usize));
    });

    let save_timer = slint::Timer::default();
    let (autosave_now, scene_to_save) = (autosave.clone(), ui.scene.clone());
    save_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(1),
        move || {
            autosave_now.run(&scene_to_save);
        },
    );
    let last_scene = ui.scene.clone();

    let timer = slint::Timer::default();
    let weak = app.as_weak();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(33),
        move || {
            if let Some(app) = weak.upgrade() {
                if app.window().is_visible() {
                    ui.refresh(&app);
                }
            }
        },
    );

    app.run()?;
    autosave.run(&last_scene);
    Ok(())
}
