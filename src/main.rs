//! Verbindet die Slint-Oberfläche mit der Engine.

mod gpu;
mod view;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rgb_canvas::backend::FakeBackend;
use rgb_canvas::config::{self, Settings};
use rgb_canvas::control::Command;
use rgb_canvas::effects::{Effect, Rgb};
use rgb_canvas::engine::{self, Scene};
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

/// Was die Maus gerade zieht.
#[derive(Clone, Copy)]
enum Drag {
    /// Kamera drehen; letzter Mausort.
    Camera(f32, f32),
    /// Gerät schieben; Abstand zwischen Gerätemitte und Griffpunkt.
    Device(usize, glam::Vec3),
}

struct Ui {
    scene: Arc<Mutex<Scene>>,
    effects: Rc<VecModel<EffectCard>>,
    devices: Rc<VecModel<DeviceView>>,
    renderer: RefCell<Option<gpu::Renderer>>,
    camera: Cell<view::Camera>,
    selected: Cell<Option<usize>>,
    drag: Cell<Option<Drag>>,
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
        app.set_selected_device(self.selected.get().map_or(-1, |i| i as i32));
        if app.get_page() == 0 {
            // Nur die Vorschau des aktiven Effekts bewegt sich, der Rest steht still.
            let active = app.get_selected_effect() as usize;
            if let (Some(&effect), Some(mut card)) =
                (Effect::ALL.get(active), self.effects.row_data(active))
            {
                card.preview = preview(effect, scene.phase, scene.color);
                self.effects.set_row_data(active, card);
            }
            self.draw_room(app, &scene);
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
            let visible = label.is_some() && (free || self.selected.get() == Some(i));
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
            let geometry = view::build(scene, &camera, self.selected.get());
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

    fn press(&self, app: &AppWindow, scene: &Scene, x: f32, y: f32) {
        let camera = self.camera.get();
        let aspect = Self::aspect(app);
        let hit = camera.pick(scene, x, y, aspect);
        self.selected.set(hit);
        self.drag.set(Some(match hit {
            Some(i) => {
                let center = glam::Vec3::from(scene.devices[i].placement.position);
                let grip = camera.on_plane(x, y, aspect, center.y);
                Drag::Device(i, grip.map_or(glam::Vec3::ZERO, |g| center - g))
            }
            None => Drag::Camera(x, y),
        }));
    }

    fn drag(&self, app: &AppWindow, scene: &mut Scene, x: f32, y: f32) {
        let mut camera = self.camera.get();
        match self.drag.get() {
            Some(Drag::Camera(last_x, last_y)) => {
                camera.orbit(x - last_x, y - last_y);
                self.camera.set(camera);
                self.drag.set(Some(Drag::Camera(x, y)));
            }
            Some(Drag::Device(i, offset)) => {
                let room = scene.room;
                let placement = &mut scene.devices[i].placement;
                let height = placement.position[1];
                // Bei sehr flachem Blick liegt der Schnittpunkt weit weg; der Raum begrenzt.
                if let Some(hit) = camera.on_plane(x, y, Self::aspect(app), height) {
                    let delta = hit + offset - glam::Vec3::from(placement.position);
                    placement.move_by([delta.x, 0.0, delta.z], &room);
                }
            }
            None => {}
        }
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
        camera: Cell::new(view::Camera::preset(0)),
        selected: Cell::new(None),
        drag: Cell::new(None),
    });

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
        ui.press(&app, &scene, x, y);
    });
    on!(on_drag, |ui, app, scene, x, y| {
        ui.drag(&app, &mut scene, x, y);
    });
    on!(on_zoom, |ui, app, scene, factor| {
        let mut camera = ui.camera.get();
        camera.zoom(factor);
        ui.camera.set(camera);
    });
    on!(on_camera, |ui, app, scene, preset| {
        ui.camera.set(view::Camera::preset(preset as usize));
    });
    on!(on_cycle_device, |ui, app, scene, step| {
        let count = scene.devices.len() as i32;
        let next = ui
            .selected
            .get()
            .map_or(0, |i| (i as i32 + step).rem_euclid(count));
        ui.selected.set((count > 0).then_some(next as usize));
    });
    on!(on_nudge_device, |ui, app, scene, x, y, z| {
        let room = scene.room;
        if let Some(d) = ui.selected.get().and_then(|i| scene.devices.get_mut(i)) {
            d.placement.move_by([x, y, z], &room);
        }
    });
    on!(on_set_device_height, |ui, app, scene, height| {
        let room = scene.room;
        if let Some(d) = ui.selected.get().and_then(|i| scene.devices.get_mut(i)) {
            let delta = height - d.placement.position[1];
            d.placement.move_by([0.0, delta, 0.0], &room);
        }
    });
    on!(on_resize_device, |ui, app, scene, factor| {
        if let Some(d) = ui.selected.get().and_then(|i| scene.devices.get_mut(i)) {
            d.placement.scale = factor;
        }
    });
    on!(on_rotate_device, |ui, app, scene, degrees| {
        if let Some(d) = ui.selected.get().and_then(|i| scene.devices.get_mut(i)) {
            d.placement.yaw = degrees.round();
        }
    });
    on!(on_deselect, |ui, app, scene| {
        ui.selected.set(None);
    });
    on!(on_reset_layout, |ui, app, scene| {
        for d in &mut scene.devices {
            d.placement = d.info.placement;
        }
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
