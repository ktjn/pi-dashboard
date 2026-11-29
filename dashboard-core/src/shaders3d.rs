use macroquad::color::Color;
use macroquad::material::{
    Material, MaterialParams, gl_use_default_material, gl_use_material, load_material,
};
use macroquad::math::{Vec3, vec2, vec3};
use macroquad::models::{Mesh, Vertex, draw_mesh};
use macroquad::shapes::draw_rectangle;
use macroquad::window::miniquad::{
    BlendFactor, BlendState, BlendValue, Comparison, CullFace, Equation, PipelineParams,
    ShaderSource, UniformDesc, UniformType,
};

pub const MAT_MATTE: f32 = 0.0;
pub const MAT_METAL: f32 = 0.5;
pub const MAT_EMISSIVE: f32 = 1.0;
pub const MAT_WATER: f32 = 2.0;

pub const PBR_SURFACE_VERTEX: &str = r#"#version 100
precision highp float;

attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
attribute vec4 normal;

uniform mat4 Model;
uniform mat4 Projection;

varying vec3 v_world_pos;
varying vec3 v_normal;
varying float v_mat;
varying vec4 v_color;

void main() {
    gl_Position = Projection * Model * vec4(position, 1.0);
    v_world_pos = position;
    v_normal = normal.xyz;
    v_mat = normal.w;
    v_color = color0 / 255.0;
}
"#;

pub const PBR_SURFACE_FRAGMENT: &str = r#"#version 100
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform vec3 u_light_dir;
uniform vec3 u_camera_pos;
uniform vec3 u_light_color;
uniform vec3 u_sky_color;
uniform vec3 u_fog_color;
uniform float u_time;

varying vec3 v_world_pos;
varying vec3 v_normal;
varying float v_mat;
varying vec4 v_color;

vec3 safe_normalize(vec3 v, vec3 fallback) {
    float len = length(v);
    return len > 0.0001 ? (v / len) : fallback;
}

void main() {
    vec3 n = safe_normalize(v_normal, vec3(0.0, 1.0, 0.0));
    vec3 l = safe_normalize(u_light_dir, vec3(0.0, 1.0, 0.0));
    vec3 view_vec = u_camera_pos - v_world_pos;
    float dist = length(view_vec);
    vec3 v = view_vec / max(dist, 0.0001);
    vec3 albedo = v_color.rgb;
    float alpha = v_color.a;
    vec3 col = albedo;

    if (v_mat > 1.5) {
        vec2 p = v_world_pos.xz;
        float ph1 = p.x * 2.6 + p.y * 1.4 + u_time * 1.85;
        float ph2 = p.x * 1.9 - p.y * 3.1 - u_time * 1.42;
        float ph3 = p.x * 5.2 + p.y * 4.4 + u_time * 2.75;
        float w1 = sin(ph1);
        float w2 = cos(ph2);
        float w3 = sin(ph3);
        float dx = cos(ph1) * 0.052 - sin(ph2) * 0.036 + cos(ph3) * 0.022;
        float dz = cos(ph1) * 0.028 + sin(ph2) * 0.056 + cos(ph3) * 0.019;
        vec3 wn = safe_normalize(vec3(n.x + dx, n.y, n.z + dz), vec3(0.0, 1.0, 0.0));
        float ndotv = clamp(dot(wn, v), 0.0, 1.0);
        float fresnel = pow(max(1.0 - ndotv, 0.0001), 3.2);
        float ndotl = max(dot(wn, l), 0.0);
        vec3 h = safe_normalize(l + v, wn);
        float ndoth = max(dot(wn, h), 0.0001);
        float spec_broad = pow(ndoth, 42.0) * 0.72;
        float spec_glitter = pow(ndoth, 160.0) * 1.40;
        float ripple_crest = (w1 * 0.40 + w2 * 0.35 + w3 * 0.25) * 0.5 + 0.5;
        vec3 deep_water = albedo * (0.58 + 0.42 * ndotl) + u_sky_color * (0.14 + 0.10 * ripple_crest);
        vec3 sky_refl = mix(u_sky_color, u_fog_color, 0.35);
        col = mix(deep_water, sky_refl, clamp(0.16 + fresnel * 0.68, 0.0, 0.85))
            + u_light_color * (spec_broad + spec_glitter);
    } else if (v_mat > 0.8) {
        float ndotv = clamp(dot(n, v), 0.0, 1.0);
        float center_boost = 0.90 + 0.26 * pow(max(ndotv, 0.0001), 1.4);
        float rim_halo = pow(max(1.0 - ndotv, 0.0001), 2.4) * 0.34;
        col = albedo * center_boost + mix(albedo, u_light_color, 0.45) * rim_halo;
    } else if (v_mat > 0.3) {
        float ndotv = clamp(dot(n, v), 0.0, 1.0);
        float ndotl = dot(n, l);
        float diffuse = max(ndotl, 0.0);
        float hemi = 0.5 + 0.5 * n.y;
        vec3 ambient = mix(u_fog_color * 0.45, u_sky_color * 0.74, hemi);
        vec3 h = safe_normalize(l + v, n);
        float spec = pow(max(dot(n, h), 0.0001), 48.0) * (0.55 + 0.45 * diffuse) * smoothstep(0.0, 0.08, ndotl);
        float fresnel = pow(max(1.0 - ndotv, 0.0001), 3.0);
        vec3 metal_refl = mix(albedo, u_sky_color, 0.52);
        col = albedo * (ambient * 0.68 + u_light_color * diffuse * 0.88)
            + mix(u_light_color, albedo, 0.30) * spec
            + metal_refl * fresnel * 0.48;
    } else {
        float ndotv = clamp(dot(n, v), 0.0, 1.0);
        float ndotl = dot(n, l);
        float wrap_diff = clamp((ndotl + 0.28) / 1.28, 0.0, 1.0);
        float hemi = 0.5 + 0.5 * n.y;
        vec3 ground_col = u_fog_color * 0.38;
        vec3 ambient = mix(ground_col, u_sky_color * 0.68, hemi);
        vec3 h = safe_normalize(l + v, n);
        float soft_spec = pow(max(dot(n, h), 0.0001), 14.0) * max(ndotl, 0.0) * 0.14;
        float rim = pow(max(1.0 - ndotv, 0.0001), 3.5) * 0.18;
        col = albedo * (ambient * 0.78 + u_light_color * wrap_diff * 0.82)
            + u_light_color * soft_spec
            + u_sky_color * rim;
    }

    float fog_t = smoothstep(10.0, 34.0, dist);
    float fog_weight = (v_mat > 0.8 && v_mat <= 1.5) ? (fog_t * 0.16) : (fog_t * 0.38);
    col = mix(col, u_fog_color, fog_weight);
    gl_FragColor = vec4(clamp(col, 0.0, 1.0), alpha);
}
"#;

pub const SKY_BACKDROP_VERTEX: &str = r#"#version 100
precision highp float;

attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;

uniform mat4 Model;
uniform mat4 Projection;

varying vec2 v_uv;
varying vec4 v_color;

void main() {
    gl_Position = Projection * Model * vec4(position, 1.0);
    v_uv = texcoord;
    v_color = color0 / 255.0;
}
"#;

pub const SKY_BACKDROP_FRAGMENT: &str = r#"#version 100
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform vec2 u_resolution;
uniform float u_time;
uniform vec2 u_sun_uv;
uniform vec3 u_zenith_color;
uniform vec3 u_horizon_color;
uniform vec3 u_sun_color;
uniform float u_night_visibility;
uniform float u_precip;

varying vec2 v_uv;
varying vec4 v_color;

float hash21(vec2 p) {
    p = fract(p * vec2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return fract(p.x * p.y);
}

void main() {
    vec2 uv = clamp(v_uv, 0.0, 1.0);
    float aspect = u_resolution.x / max(u_resolution.y, 1.0);
    float horizon_y = 0.72;

    float sky_t = clamp(uv.y / horizon_y, 0.0, 1.0);
    float mie_curve = pow(max(sky_t, 0.0001), 1.65);
    vec3 mid_sky = mix(u_zenith_color, u_horizon_color, 0.42);
    vec3 sky_col = mix(u_zenith_color, mid_sky, smoothstep(0.0, 0.58, sky_t));
    sky_col = mix(sky_col, u_horizon_color, smoothstep(0.45, 1.0, mie_curve));

    float sea_t = clamp((uv.y - horizon_y) / max(1.0 - horizon_y, 0.001), 0.0, 1.0);
    float depth_persp = 1.0 / max(sea_t + 0.06, 0.06);
    float wave_a = sin(uv.x * 28.0 * aspect + depth_persp * 1.4 - u_time * 1.25);
    float wave_b = cos(uv.x * 16.0 * aspect - depth_persp * 2.1 + u_time * 0.92);
    float shimmer = (0.5 + 0.5 * (wave_a * 0.60 + wave_b * 0.40)) * (1.0 - sea_t * 0.65);
    vec3 deep_slate = mix(u_zenith_color * 0.42, vec3(0.025, 0.045, 0.085), 0.62);
    vec3 sea_col = mix(u_horizon_color * 0.52, deep_slate, pow(max(sea_t, 0.0001), 0.65));
    float sun_dx = abs(uv.x - u_sun_uv.x) * aspect;
    float refl_path = exp(-sun_dx * sun_dx * 8.5) * (1.0 - sea_t * 0.55) * (0.25 + 0.75 * shimmer);
    sea_col += mix(u_horizon_color, u_sun_color, 0.65) * refl_path * 0.34;
    sea_col += u_horizon_color * shimmer * 0.055;

    float horizon_blend = smoothstep(horizon_y - 0.025, horizon_y + 0.025, uv.y);
    vec3 col = mix(sky_col, sea_col, horizon_blend);

    vec2 delta = vec2((uv.x - u_sun_uv.x) * aspect, uv.y - u_sun_uv.y);
    float sun_dist = length(delta);
    float corona = exp(-sun_dist * 7.5) * 0.52;
    float mie_halo = exp(-sun_dist * 2.1) * 0.26;
    float above_mask = 1.0 - smoothstep(horizon_y - 0.04, horizon_y + 0.14, uv.y);
    float precip_clamped = clamp(u_precip, 0.0, 1.0);
    col += u_sun_color * (corona + mie_halo) * above_mask * (1.0 - precip_clamped * 0.45);

    vec3 overcast_tint = mix(u_zenith_color, vec3(0.18, 0.24, 0.32), 0.45);
    col = mix(col, overcast_tint, precip_clamped * 0.28);

    if (u_night_visibility > 0.05 && uv.y < horizon_y) {
        vec2 star_grid = vec2(uv.x * 46.0 * aspect, uv.y * 46.0);
        vec2 cell = floor(star_grid);
        vec2 local = fract(star_grid) - 0.5;
        float rnd = hash21(cell);
        if (rnd > 0.955) {
            vec2 jitter = vec2(hash21(cell + 17.3) - 0.5, hash21(cell + 31.7) - 0.5) * 0.52;
            float d = length(local - jitter);
            float star_core = 1.0 - smoothstep(0.01, 0.14, d);
            float twinkle = 0.58 + 0.42 * sin(u_time * (1.4 + rnd * 3.2) + rnd * 42.0);
            float sky_fade = 1.0 - smoothstep(0.12, horizon_y, uv.y);
            float clear_sky = 1.0 - precip_clamped * 0.65;
            col += vec3(0.84, 0.91, 1.0) * star_core * twinkle * sky_fade * clear_sky * u_night_visibility * 0.90;
        }
    }

    gl_FragColor = vec4(clamp(col, 0.0, 1.0), v_color.a);
}
"#;

pub const GLASS_CARD_VERTEX: &str = r#"#version 100
precision highp float;

attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
attribute vec4 normal;

uniform mat4 Model;
uniform mat4 Projection;

varying vec3 v_world_pos;
varying vec3 v_normal;
varying vec2 v_uv;
varying vec4 v_color;

void main() {
    gl_Position = Projection * Model * vec4(position, 1.0);
    v_world_pos = position;
    v_normal = normal.xyz;
    v_uv = texcoord;
    v_color = color0 / 255.0;
}
"#;

pub const GLASS_CARD_FRAGMENT: &str = r#"#version 100
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D Texture;
uniform vec3 u_light_dir;
uniform vec3 u_camera_pos;
uniform vec3 u_specular_color;
uniform vec3 u_rim_color;
uniform float u_opacity;

varying vec3 v_world_pos;
varying vec3 v_normal;
varying vec2 v_uv;
varying vec4 v_color;

vec3 safe_normalize(vec3 v, vec3 fallback) {
    float len = length(v);
    return len > 0.0001 ? (v / len) : fallback;
}

void main() {
    vec4 tex = texture2D(Texture, v_uv);

    vec3 n = safe_normalize(v_normal, vec3(0.0, 0.0, 1.0));
    vec3 l = safe_normalize(u_light_dir, vec3(0.0, 0.7, 0.7));
    vec3 v = safe_normalize(u_camera_pos - v_world_pos, vec3(0.0, 0.0, 1.0));
    float ndotl = dot(n, l);
    float ndotv = clamp(dot(n, v), 0.0, 1.0);
    vec3 h = safe_normalize(l + v, n);
    float spec = pow(max(dot(n, h), 0.0001), 32.0) * smoothstep(0.0, 0.08, ndotl);
    float fresnel = pow(max(1.0 - ndotv, 0.0001), 3.0);

    vec3 base = tex.rgb * v_color.rgb;
    vec3 sheen = u_specular_color * spec * 0.22 + u_rim_color * fresnel * 0.28;
    vec3 col = clamp(base + sheen, 0.0, 1.0);
    gl_FragColor = vec4(col, clamp(u_opacity * v_color.a, 0.0, 1.0));
}
"#;

pub fn wrap_shader_time(time_s: f64) -> f32 {
    if time_s.is_finite() {
        let wrapped = time_s.rem_euclid(4096.0) as f32;
        if wrapped >= 4096.0 { 0.0 } else { wrapped }
    } else {
        0.0
    }
}

#[derive(Clone, Debug)]
pub struct ShaderBank {
    pbr: Option<Material>,
    sky: Option<Material>,
    glass_card: Option<Material>,
}

impl ShaderBank {
    pub fn load() -> Self {
        let alpha_blend = Some(BlendState::new(
            Equation::Add,
            BlendFactor::Value(BlendValue::SourceAlpha),
            BlendFactor::OneMinusValue(BlendValue::SourceAlpha),
        ));

        let pbr = match load_material(
            ShaderSource::Glsl {
                vertex: PBR_SURFACE_VERTEX,
                fragment: PBR_SURFACE_FRAGMENT,
            },
            MaterialParams {
                pipeline_params: PipelineParams {
                    depth_test: Comparison::LessOrEqual,
                    depth_write: true,
                    color_blend: alpha_blend,
                    ..Default::default()
                },
                uniforms: vec![
                    UniformDesc::new("u_light_dir", UniformType::Float3),
                    UniformDesc::new("u_camera_pos", UniformType::Float3),
                    UniformDesc::new("u_light_color", UniformType::Float3),
                    UniformDesc::new("u_sky_color", UniformType::Float3),
                    UniformDesc::new("u_fog_color", UniformType::Float3),
                    UniformDesc::new("u_time", UniformType::Float1),
                ],
                textures: Vec::new(),
            },
        ) {
            Ok(material) => Some(material),
            Err(err) => {
                macroquad::logging::error!(
                    "shaders3d: failed to compile PBR surface shader: {err}"
                );
                None
            }
        };

        let sky = match load_material(
            ShaderSource::Glsl {
                vertex: SKY_BACKDROP_VERTEX,
                fragment: SKY_BACKDROP_FRAGMENT,
            },
            MaterialParams {
                pipeline_params: PipelineParams {
                    depth_test: Comparison::Always,
                    depth_write: false,
                    color_blend: alpha_blend,
                    ..Default::default()
                },
                uniforms: vec![
                    UniformDesc::new("u_resolution", UniformType::Float2),
                    UniformDesc::new("u_time", UniformType::Float1),
                    UniformDesc::new("u_sun_uv", UniformType::Float2),
                    UniformDesc::new("u_zenith_color", UniformType::Float3),
                    UniformDesc::new("u_horizon_color", UniformType::Float3),
                    UniformDesc::new("u_sun_color", UniformType::Float3),
                    UniformDesc::new("u_night_visibility", UniformType::Float1),
                    UniformDesc::new("u_precip", UniformType::Float1),
                ],
                textures: Vec::new(),
            },
        ) {
            Ok(material) => Some(material),
            Err(err) => {
                macroquad::logging::error!(
                    "shaders3d: failed to compile sky backdrop shader: {err}"
                );
                None
            }
        };

        let glass_card = match load_material(
            ShaderSource::Glsl {
                vertex: GLASS_CARD_VERTEX,
                fragment: GLASS_CARD_FRAGMENT,
            },
            MaterialParams {
                pipeline_params: PipelineParams {
                    depth_test: Comparison::LessOrEqual,
                    depth_write: true,
                    color_blend: alpha_blend,
                    cull_face: CullFace::Back,
                    ..Default::default()
                },
                uniforms: vec![
                    UniformDesc::new("u_light_dir", UniformType::Float3),
                    UniformDesc::new("u_camera_pos", UniformType::Float3),
                    UniformDesc::new("u_specular_color", UniformType::Float3),
                    UniformDesc::new("u_rim_color", UniformType::Float3),
                    UniformDesc::new("u_opacity", UniformType::Float1),
                ],
                textures: Vec::new(),
            },
        ) {
            Ok(material) => Some(material),
            Err(err) => {
                macroquad::logging::error!("shaders3d: failed to compile glass card shader: {err}");
                None
            }
        };

        Self {
            pbr,
            sky,
            glass_card,
        }
    }

    pub fn empty() -> Self {
        Self {
            pbr: None,
            sky: None,
            glass_card: None,
        }
    }

    pub fn pbr_material(&self) -> Option<&Material> {
        self.pbr.as_ref()
    }

    pub fn sky_material(&self) -> Option<&Material> {
        self.sky.as_ref()
    }

    pub fn glass_card_material(&self) -> Option<&Material> {
        self.glass_card.as_ref()
    }

    pub fn apply_glass_card_uniforms(
        &self,
        light_dir: Vec3,
        camera_pos: Vec3,
        specular_color: Color,
        rim_color: Color,
        opacity: f32,
    ) {
        if let Some(glass_card) = &self.glass_card {
            let light = light_dir.normalize_or_zero();
            let safe_opacity = if opacity.is_finite() {
                opacity.clamp(0.0, 1.0)
            } else {
                0.86
            };
            glass_card.set_uniform("u_light_dir", [light.x, light.y, light.z]);
            glass_card.set_uniform("u_camera_pos", [camera_pos.x, camera_pos.y, camera_pos.z]);
            glass_card.set_uniform(
                "u_specular_color",
                [specular_color.r, specular_color.g, specular_color.b],
            );
            glass_card.set_uniform("u_rim_color", [rim_color.r, rim_color.g, rim_color.b]);
            glass_card.set_uniform("u_opacity", safe_opacity);
        }
    }

    pub fn apply_pbr_uniforms(
        &self,
        light_dir: Vec3,
        camera_pos: Vec3,
        light_color: Color,
        sky_color: Color,
        fog_color: Color,
        time_s: f64,
    ) {
        if let Some(pbr) = &self.pbr {
            let safe_time = wrap_shader_time(time_s);
            let light = light_dir.normalize_or_zero();
            pbr.set_uniform("u_light_dir", [light.x, light.y, light.z]);
            pbr.set_uniform("u_camera_pos", [camera_pos.x, camera_pos.y, camera_pos.z]);
            pbr.set_uniform(
                "u_light_color",
                [light_color.r, light_color.g, light_color.b],
            );
            pbr.set_uniform("u_sky_color", [sky_color.r, sky_color.g, sky_color.b]);
            pbr.set_uniform("u_fog_color", [fog_color.r, fog_color.g, fog_color.b]);
            pbr.set_uniform("u_time", safe_time);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_sky_backdrop_rect(
        &self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        time_s: f64,
        sun_uv: [f32; 2],
        zenith: Color,
        horizon: Color,
        sun: Color,
        night_visibility: f32,
        precip: f32,
    ) {
        if !x.is_finite()
            || !y.is_finite()
            || !width.is_finite()
            || !height.is_finite()
            || width <= 0.0
            || height <= 0.0
        {
            return;
        }

        if let Some(sky) = &self.sky {
            let safe_time = wrap_shader_time(time_s);
            let safe_sun_u = if sun_uv[0].is_finite() {
                sun_uv[0].clamp(0.0, 1.0)
            } else {
                0.5
            };
            let safe_sun_v = if sun_uv[1].is_finite() {
                sun_uv[1].clamp(0.0, 1.0)
            } else {
                0.5
            };
            let safe_night = if night_visibility.is_finite() {
                night_visibility.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let safe_precip = if precip.is_finite() {
                precip.clamp(0.0, 1.0)
            } else {
                0.0
            };

            sky.set_uniform("u_resolution", [width, height]);
            sky.set_uniform("u_time", safe_time);
            sky.set_uniform("u_sun_uv", [safe_sun_u, safe_sun_v]);
            sky.set_uniform("u_zenith_color", [zenith.r, zenith.g, zenith.b]);
            sky.set_uniform("u_horizon_color", [horizon.r, horizon.g, horizon.b]);
            sky.set_uniform("u_sun_color", [sun.r, sun.g, sun.b]);
            sky.set_uniform("u_night_visibility", safe_night);
            sky.set_uniform("u_precip", safe_precip);

            let white = Color::new(1.0, 1.0, 1.0, 1.0);
            let quad = Mesh {
                vertices: vec![
                    Vertex::new2(vec3(x, y, 0.0), vec2(0.0, 0.0), white),
                    Vertex::new2(vec3(x + width, y, 0.0), vec2(1.0, 0.0), white),
                    Vertex::new2(vec3(x + width, y + height, 0.0), vec2(1.0, 1.0), white),
                    Vertex::new2(vec3(x, y + height, 0.0), vec2(0.0, 1.0), white),
                ],
                indices: vec![0, 1, 2, 0, 2, 3],
                texture: None,
            };

            gl_use_material(sky);
            draw_mesh(&quad);
            gl_use_default_material();
        } else {
            draw_rectangle(x, y, width, height, zenith);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_sky_backdrop(
        &self,
        width: f32,
        height: f32,
        time_s: f64,
        sun_uv: [f32; 2],
        zenith: Color,
        horizon: Color,
        sun: Color,
        night_visibility: f32,
        precip: f32,
    ) {
        self.draw_sky_backdrop_rect(
            0.0,
            0.0,
            width,
            height,
            time_s,
            sun_uv,
            zenith,
            horizon,
            sun,
            night_visibility,
            precip,
        );
    }
}
