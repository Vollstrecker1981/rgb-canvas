struct Light {
    position: vec4<f32>, // xyz Ort, w Reichweite
    color: vec4<f32>,
}

struct Globals {
    view_projection: mat4x4<f32>,
    count: vec4<u32>,
    lights: array<Light, 64>,
}

@group(0) @binding(0) var<uniform> globals: Globals;

struct Input {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) glow: f32,
    @location(4) uv: vec2<f32>,
}

struct Varying {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) glow: f32,
    @location(4) uv: vec2<f32>,
}

@vertex
fn vertex(in: Input) -> Varying {
    var out: Varying;
    out.clip = globals.view_projection * vec4<f32>(in.position, 1.0);
    out.world = in.position;
    out.normal = in.normal;
    out.color = in.color;
    out.glow = in.glow;
    out.uv = in.uv;
    return out;
}

@fragment
fn surface(in: Varying) -> @location(0) vec4<f32> {
    if (in.glow > 0.5) {
        return vec4<f32>(in.color, 1.0);
    }
    let n = normalize(in.normal);
    // Schwaches Grundlicht von oben, damit der Raum auch ohne LEDs erkennbar ist.
    var light = vec3<f32>(0.34 + 0.2 * max(dot(n, normalize(vec3<f32>(0.3, 1.0, 0.5))), 0.0));
    for (var i = 0u; i < globals.count.x; i++) {
        let lamp = globals.lights[i];
        let to = lamp.position.xyz - in.world;
        let distance = length(to);
        let range = clamp(1.0 - distance / lamp.position.w, 0.0, 1.0);
        let facing = 0.25 + 0.75 * max(dot(n, to / max(distance, 0.001)), 0.0);
        light += lamp.color.rgb * range * range * facing * 2.2;
    }
    let color = in.color * light;
    // Sanft begrenzen, damit helles Licht nicht zu Weiß ausfrisst.
    return vec4<f32>(color / (1.0 + max(color - vec3<f32>(0.6), vec3<f32>(0.0))), 1.0);
}

@fragment
fn halo(in: Varying) -> @location(0) vec4<f32> {
    let fade = max(1.0 - length(in.uv), 0.0);
    return vec4<f32>(in.color * fade * fade * in.glow, 0.0);
}
