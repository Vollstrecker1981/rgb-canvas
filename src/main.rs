//! Verbindet die Slint-Oberfläche mit der Engine.

mod desk;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rgb_canvas::backend::FakeBackend;
use rgb_canvas::control::Command;
use rgb_canvas::effects::{Effect, Rgb};
use rgb_canvas::engine::{self, Scene};
use rgb_canvas::layout::default_placement;
use slint::{
    Color, ComponentHandle, Image, Model, ModelRc, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer,
    VecModel,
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
        let Rgb(r, g, b) = effect.color(x, y, t, tint);
        *pixel = Rgb8Pixel { r, g, b };
    }
    Image::from_rgb8(buffer)
}

struct Ui {
    scene: Arc<Mutex<Scene>>,
    effects: Rc<VecModel<EffectCard>>,
    devices: Rc<VecModel<DeviceView>>,
    /// Größenfaktor je Gerät, bezogen auf die Startgröße.
    sizes: RefCell<Vec<f32>>,
}

impl Ui {
    /// Aktuellen Zustand der Engine in die Modelle übertragen.
    fn refresh(&self, app: &AppWindow) {
        let scene = self.scene.lock().expect("Scene-Lock");
        if app.get_page() == 0 {
            // Nur die Vorschau des aktiven Effekts bewegt sich, der Rest steht still.
            let active = app.get_selected_effect() as usize;
            if let (Some(&effect), Some(mut card)) =
                (Effect::ALL.get(active), self.effects.row_data(active))
            {
                card.preview = preview(effect, scene.phase, scene.color);
                self.effects.set_row_data(active, card);
            }
            self.draw_desk(app, &scene);
        }
        for (i, device) in scene.devices.iter().enumerate() {
            let (left, top, width, height) = device.placement.bounds();
            let view = DeviceView {
                name: device.info.name.as_str().into(),
                led_count: scene.led_count(i) as i32,
                enabled: device.enabled,
                left,
                top,
                width,
                height,
                size: self.sizes.borrow()[i],
                rotation: device.placement.rotation,
            };
            match self.devices.row_data(i) {
                Some(old) if old != view => self.devices.set_row_data(i, view),
                Some(_) => {}
                None => self.devices.push(view),
            }
        }
    }

    fn draw_desk(&self, app: &AppWindow, scene: &Scene) {
        let pixels = app.get_desk_width() * app.window().scale_factor();
        // Begrenzt, damit das Zeichnen auch auf großen Bildschirmen flüssig bleibt.
        let width = pixels.clamp(400.0, 1600.0) as u32;
        let selected = usize::try_from(app.get_selected_device()).ok();
        if let Some(map) = desk::render(scene, width, selected) {
            let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                map.data(),
                map.width(),
                map.height(),
            );
            app.set_desk(Image::from_rgba8_premultiplied(buffer));
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let app = AppWindow::new()?;
    let scene = engine::start(Box::new(FakeBackend));

    let cards: Vec<EffectCard> = Effect::ALL
        .into_iter()
        .map(|e| EffectCard {
            name: e.name().into(),
            description: e.description().into(),
            preview: preview(e, 0.0, PALETTE[0]),
            uses_color: e.uses_color(),
        })
        .collect();
    let device_count = scene.lock().expect("Scene-Lock").devices.len();
    let ui = Rc::new(Ui {
        scene,
        effects: Rc::new(VecModel::from(cards)),
        devices: Rc::new(VecModel::default()),
        sizes: RefCell::new(vec![1.0; device_count]),
    });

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
    on!(on_move_device, |ui, app, scene, i, dx, dy| {
        if let Some(d) = scene.devices.get_mut(i as usize) {
            d.placement.move_by(dx, dy);
        }
    });
    on!(on_resize_device, |ui, app, scene, i, factor| {
        if let Some(d) = scene.devices.get_mut(i as usize) {
            let base = default_placement(i as usize);
            d.placement.width = base.width * factor;
            d.placement.height = base.height * factor;
            ui.sizes.borrow_mut()[i as usize] = factor;
        }
    });
    on!(on_rotate_device, |ui, app, scene, i, degrees| {
        if let Some(d) = scene.devices.get_mut(i as usize) {
            d.placement.rotation = degrees.round();
        }
    });
    on!(on_reset_layout, |ui, app, scene| {
        for (i, d) in scene.devices.iter_mut().enumerate() {
            d.placement = default_placement(i);
        }
        ui.sizes.borrow_mut().fill(1.0);
    });
    on!(on_enable_device, |ui, app, scene, i, on| {
        scene.apply(Command::EnableDevice(i as usize, on));
    });
    on!(on_identify_device, |ui, app, scene, i| {
        scene.apply(Command::Identify(i as usize));
    });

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

    app.run()
}
