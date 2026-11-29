use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use dashboard_core::daylight::daylight_window;
use dashboard_core::render::{departures_card_3d_pose, standings_card_3d_pose};
use dashboard_core::scene3d::{
    Card3DPose, DioramaOrbitController, FLIP_DURATION_SECONDS, MAX_PANEL_TEXTURE_DIM,
    PANEL_FLIP_DURATION_SECONDS, PanelFlipTransition, PanelSurfaceKey, SolarPhase, SplitFlapBoard,
    SplitFlapSlot, WeatherGlyphKind, build_card_frame_mesh, build_diorama_cloud_shadow_mesh,
    build_lit_box_mesh, build_lit_cylinder_mesh, build_lit_icosphere_mesh,
    build_lit_prism_segment_mesh, build_lit_transformed_box_mesh, build_textured_card_face_mesh,
    card_3d_camera, card_3d_camera_for_viewport, classify_weather_glyph, compute_diorama_light_dir,
    compute_flap_pose, compute_solar_scene, digit_half_segment_boxes, digit_segments,
    diorama_camera, diorama_camera_with_orbit, diorama_cloud_centers, diorama_cloud_count,
    diorama_hill_base_vertices, diorama_moon_position, diorama_night_progress,
    diorama_night_sky_visibility, diorama_rain_streak_count, diorama_spire_base,
    is_card_face_visible, is_solar_arc_segment_lit, padded_card_viewport, panel_texture_dimensions,
    shade_triangle_color, solar_horizontal_scale, split_flap_camera, split_flap_layout,
    viewport_rect_to_gl, weather_glyph_camera,
};
use dashboard_core::shaders3d::{
    GLASS_CARD_FRAGMENT, GLASS_CARD_VERTEX, MAT_EMISSIVE, MAT_MATTE, MAT_METAL, MAT_WATER,
    PBR_SURFACE_FRAGMENT, PBR_SURFACE_VERTEX, SKY_BACKDROP_FRAGMENT, SKY_BACKDROP_VERTEX,
    ShaderBank, wrap_shader_time,
};
use jiff::Timestamp;
use jiff::civil::date;
use macroquad::camera::Camera3D;
use macroquad::color::Color;
use macroquad::math::{Mat4, vec3};
use time::OffsetDateTime;

const STOCKHOLM_LAT: f64 = 59.3626;
const STOCKHOLM_LON: f64 = 17.9158;
const STOCKHOLM_TZ: &str = "Europe/Stockholm";

fn offset_from_jiff(ts: Timestamp) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(ts.as_nanosecond()).expect("valid timestamp")
}

fn shift_offset(ts: Timestamp, delta_seconds: i64) -> OffsetDateTime {
    let shifted = ts.as_second() + delta_seconds;
    OffsetDateTime::from_unix_timestamp(shifted).expect("valid shifted timestamp")
}

fn assert_approx(actual: f32, expected: f32, eps: f32) {
    assert!(
        (actual - expected).abs() <= eps,
        "expected {expected} ± {eps}, got {actual}"
    );
}

#[test]
fn viewport_rect_to_gl_converts_standard_1x_dpi_with_bottom_left_y_flip() {
    let vp = viewport_rect_to_gl(24.0, 40.0, 320.0, 120.0, 600.0, 1.0);
    assert_eq!(vp, Some((24, 440, 320, 120)));

    let top_origin = viewport_rect_to_gl(0.0, 0.0, 800.0, 600.0, 600.0, 1.0);
    assert_eq!(top_origin, Some((0, 0, 800, 600)));
}

#[test]
fn viewport_rect_to_gl_scales_by_2x_hidpi() {
    let vp = viewport_rect_to_gl(10.0, 25.0, 200.0, 80.0, 480.0, 2.0);
    assert_eq!(vp, Some((20, 750, 400, 160)));
}

#[test]
fn viewport_rect_to_gl_rejects_non_positive_or_non_finite_dimensions() {
    assert_eq!(viewport_rect_to_gl(0.0, 0.0, 0.0, 100.0, 600.0, 1.0), None);
    assert_eq!(
        viewport_rect_to_gl(0.0, 0.0, -10.0, 100.0, 600.0, 1.0),
        None
    );
    assert_eq!(viewport_rect_to_gl(0.0, 0.0, 100.0, 0.0, 600.0, 1.0), None);
    assert_eq!(viewport_rect_to_gl(0.0, 0.0, 100.0, -5.0, 600.0, 1.0), None);
    assert_eq!(viewport_rect_to_gl(0.0, 0.0, 100.0, 50.0, 0.0, 1.0), None);
    assert_eq!(
        viewport_rect_to_gl(0.0, 0.0, 100.0, 50.0, -600.0, 1.0),
        None
    );
    assert_eq!(viewport_rect_to_gl(0.0, 0.0, 100.0, 50.0, 600.0, 0.0), None);
    assert_eq!(
        viewport_rect_to_gl(0.0, 0.0, 100.0, 50.0, 600.0, -2.0),
        None
    );
    assert_eq!(
        viewport_rect_to_gl(f32::NAN, 0.0, 100.0, 50.0, 600.0, 1.0),
        None
    );
    assert_eq!(
        viewport_rect_to_gl(0.0, 0.0, f32::INFINITY, 50.0, 600.0, 1.0),
        None
    );
}

#[test]
fn viewport_rect_to_gl_clamps_partially_offscreen_rect_and_rejects_fully_offscreen() {
    let clamped = viewport_rect_to_gl(-10.0, 550.0, 100.0, 100.0, 600.0, 1.0);
    assert_eq!(clamped, Some((0, 0, 90, 50)));

    let offscreen_below = viewport_rect_to_gl(10.0, 650.0, 100.0, 50.0, 600.0, 1.0);
    assert_eq!(offscreen_below, None);

    let offscreen_left = viewport_rect_to_gl(-120.0, 20.0, 100.0, 50.0, 600.0, 1.0);
    assert_eq!(offscreen_left, None);
}

#[test]
fn split_flap_board_starts_settled_with_matching_previous_and_current() {
    let board = SplitFlapBoard::new("14:32:09");
    assert!(!board.is_animating());
    assert_eq!(board.slots().len(), 8);

    let chars: Vec<char> = "14:32:09".chars().collect();
    for (slot, expected) in board.slots().iter().zip(chars) {
        assert_eq!(slot.current, expected);
        assert_eq!(slot.previous, expected);
        assert_approx(slot.progress, 1.0, 1e-6);
    }
}

#[test]
fn split_flap_board_triggers_flip_only_for_changed_slots_and_advances_to_settled() {
    let mut board = SplitFlapBoard::new("14:32:09");
    board.update("14:32:10", 0.016);

    assert!(board.is_animating());
    for unchanged in &board.slots()[..6] {
        assert_approx(unchanged.progress, 1.0, 1e-6);
    }
    assert_eq!(board.slots()[6].previous, '0');
    assert_eq!(board.slots()[6].current, '1');
    assert_approx(board.slots()[6].progress, 0.0, 1e-6);
    assert_eq!(board.slots()[7].previous, '9');
    assert_eq!(board.slots()[7].current, '0');
    assert_approx(board.slots()[7].progress, 0.0, 1e-6);

    board.update("14:32:10", FLIP_DURATION_SECONDS * 0.5);
    assert!(board.is_animating());
    assert_approx(board.slots()[6].progress, 0.5, 1e-4);
    assert_approx(board.slots()[7].progress, 0.5, 1e-4);

    board.update("14:32:10", FLIP_DURATION_SECONDS * 0.5);
    assert!(!board.is_animating());
    assert_approx(board.slots()[6].progress, 1.0, 1e-6);
    assert_approx(board.slots()[7].progress, 1.0, 1e-6);
}

#[test]
fn split_flap_board_clamps_negative_dt_and_handles_length_changes_safely() {
    let mut board = SplitFlapBoard::new("12:34");
    board.update("12:35", 0.016);
    board.update("12:35", -1.0);
    assert_approx(board.slots()[4].progress, 0.0, 1e-6);

    board.update("12:35:00", 0.05);
    assert_eq!(board.slots().len(), 8);
    assert_eq!(board.slots()[5].current, ':');
    assert_eq!(board.slots()[7].current, '0');

    board.update("99", 0.05);
    assert_eq!(board.slots().len(), 2);
    assert_eq!(board.slots()[0].previous, '1');
    assert_eq!(board.slots()[0].current, '9');
    assert_eq!(board.slots()[1].previous, '2');
    assert_eq!(board.slots()[1].current, '9');

    board.update("", 0.05);
    assert!(board.slots().is_empty());
    assert!(!board.is_animating());
}

#[test]
fn compute_flap_pose_uses_cubic_easing_and_correct_upper_lower_transition() {
    let start_slot = SplitFlapSlot {
        current: '5',
        previous: '4',
        progress: 0.0,
    };
    let start = compute_flap_pose(&start_slot);
    assert_approx(start.angle_rad, 0.0, 1e-6);
    assert!(start.is_upper_falling);
    assert_approx(start.lower_shadow_alpha, 0.0, 1e-5);

    let quarter = compute_flap_pose(&SplitFlapSlot {
        current: '5',
        previous: '4',
        progress: 0.25,
    });
    assert!(quarter.is_upper_falling);
    assert_approx(quarter.angle_rad, 0.0625 * PI, 1e-5);

    let mid = compute_flap_pose(&SplitFlapSlot {
        current: '5',
        previous: '4',
        progress: 0.5,
    });
    assert!(!mid.is_upper_falling);
    assert_approx(mid.angle_rad, FRAC_PI_2, 1e-5);

    let three_quarters = compute_flap_pose(&SplitFlapSlot {
        current: '5',
        previous: '4',
        progress: 0.75,
    });
    assert!(!three_quarters.is_upper_falling);
    assert_approx(three_quarters.angle_rad, 0.9375 * PI, 1e-5);

    let end = compute_flap_pose(&SplitFlapSlot {
        current: '5',
        previous: '4',
        progress: 1.0,
    });
    assert!(!end.is_upper_falling);
    assert_approx(end.angle_rad, PI, 1e-5);
    assert_approx(end.lower_shadow_alpha, 0.0, 1e-5);
}

#[test]
fn compute_flap_pose_peaks_lower_shadow_mid_flip() {
    let early = compute_flap_pose(&SplitFlapSlot {
        current: '8',
        previous: '7',
        progress: 0.1,
    });
    let late = compute_flap_pose(&SplitFlapSlot {
        current: '8',
        previous: '7',
        progress: 0.9,
    });
    let mid = compute_flap_pose(&SplitFlapSlot {
        current: '8',
        previous: '7',
        progress: 0.5,
    });
    assert!(mid.lower_shadow_alpha > early.lower_shadow_alpha);
    assert!(mid.lower_shadow_alpha > late.lower_shadow_alpha);
    assert!(mid.lower_shadow_alpha > 0.2);
}

#[test]
fn compute_solar_scene_produces_25_symmetric_arc_points_from_east_to_west() {
    let window = daylight_window(
        STOCKHOLM_TZ,
        STOCKHOLM_LAT,
        STOCKHOLM_LON,
        date(2026, 6, 21),
    )
    .expect("daylight window");
    let noon_secs = (window.sunrise_utc.as_second() + window.sunset_utc.as_second()) / 2;
    let noon = OffsetDateTime::from_unix_timestamp(noon_secs).expect("valid noon");

    let scene = compute_solar_scene(&window, noon, STOCKHOLM_TZ);
    assert_eq!(scene.arc_points.len(), 25);
    assert_approx(scene.arc_points[0][0], -3.2, 1e-4);
    assert_approx(scene.arc_points[0][1], 0.0, 1e-4);
    assert_approx(scene.arc_points[12][0], 0.0, 1e-4);
    assert_approx(scene.arc_points[12][1], 1.7, 1e-3);
    assert_approx(scene.arc_points[24][0], 3.2, 1e-4);
    assert_approx(scene.arc_points[24][1], 0.0, 1e-4);

    for pair in scene.arc_points.windows(2) {
        assert!(pair[1][0] > pair[0][0]);
    }
    assert!(scene.arc_points[12][2] > scene.arc_points[0][2]);
    assert_approx(scene.arc_points[0][2], scene.arc_points[24][2], 1e-5);
}

#[test]
fn compute_solar_scene_classifies_all_five_solar_phases_and_distinct_palettes() {
    let window = daylight_window(
        STOCKHOLM_TZ,
        STOCKHOLM_LAT,
        STOCKHOLM_LON,
        date(2026, 3, 21),
    )
    .expect("equinox daylight window");

    let dawn_ts = window
        .civil_dawn
        .in_tz(STOCKHOLM_TZ)
        .expect("dawn tz")
        .timestamp();
    let dusk_ts = window
        .civil_dusk
        .in_tz(STOCKHOLM_TZ)
        .expect("dusk tz")
        .timestamp();
    let day_len = window.sunset_utc.as_second() - window.sunrise_utc.as_second();

    let night = compute_solar_scene(&window, shift_offset(dawn_ts, -3600), STOCKHOLM_TZ);
    let civil_dawn = compute_solar_scene(
        &window,
        offset_from_jiff(
            Timestamp::from_second((dawn_ts.as_second() + window.sunrise_utc.as_second()) / 2)
                .unwrap(),
        ),
        STOCKHOLM_TZ,
    );
    let morning_golden = compute_solar_scene(
        &window,
        shift_offset(window.sunrise_utc, day_len / 20),
        STOCKHOLM_TZ,
    );
    let midday = compute_solar_scene(
        &window,
        shift_offset(window.sunrise_utc, day_len / 2),
        STOCKHOLM_TZ,
    );
    let evening_golden = compute_solar_scene(
        &window,
        shift_offset(window.sunset_utc, -day_len / 20),
        STOCKHOLM_TZ,
    );
    let civil_dusk = compute_solar_scene(
        &window,
        offset_from_jiff(
            Timestamp::from_second((window.sunset_utc.as_second() + dusk_ts.as_second()) / 2)
                .unwrap(),
        ),
        STOCKHOLM_TZ,
    );
    let late_night = compute_solar_scene(&window, shift_offset(dusk_ts, 3600), STOCKHOLM_TZ);

    assert_eq!(night.phase, SolarPhase::Night);
    assert_eq!(civil_dawn.phase, SolarPhase::CivilDawn);
    assert_eq!(morning_golden.phase, SolarPhase::GoldenHour);
    assert_eq!(midday.phase, SolarPhase::Day);
    assert_eq!(evening_golden.phase, SolarPhase::GoldenHour);
    assert_eq!(civil_dusk.phase, SolarPhase::CivilDusk);
    assert_eq!(late_night.phase, SolarPhase::Night);

    assert_ne!(night.sky_tint, midday.sky_tint);
    assert_ne!(midday.sun_color, morning_golden.sun_color);
    assert_ne!(civil_dawn.horizon_glow, civil_dusk.horizon_glow);
}

#[test]
fn compute_solar_scene_positions_sun_at_noon_peak_and_below_horizon_at_twilight_and_night() {
    let window = daylight_window(
        STOCKHOLM_TZ,
        STOCKHOLM_LAT,
        STOCKHOLM_LON,
        date(2026, 3, 21),
    )
    .expect("equinox daylight window");

    let dawn_ts = window
        .civil_dawn
        .in_tz(STOCKHOLM_TZ)
        .expect("dawn tz")
        .timestamp();
    let dusk_ts = window
        .civil_dusk
        .in_tz(STOCKHOLM_TZ)
        .expect("dusk tz")
        .timestamp();
    let noon_secs = (window.sunrise_utc.as_second() + window.sunset_utc.as_second()) / 2;

    let noon = compute_solar_scene(
        &window,
        OffsetDateTime::from_unix_timestamp(noon_secs).unwrap(),
        STOCKHOLM_TZ,
    );
    assert_approx(noon.daylight_fraction, 0.5, 1e-3);
    assert_approx(noon.sun_altitude_norm, 1.0, 1e-3);
    assert_approx(noon.sun_position[0], 0.0, 1e-2);
    assert_approx(noon.sun_position[1], 1.7, 1e-2);

    let dawn = compute_solar_scene(
        &window,
        offset_from_jiff(
            Timestamp::from_second((dawn_ts.as_second() + window.sunrise_utc.as_second()) / 2)
                .unwrap(),
        ),
        STOCKHOLM_TZ,
    );
    assert!(dawn.sun_position[1] < 0.0);
    assert!(dawn.sun_altitude_norm < 0.0);
    assert!(dawn.sun_position[0] < 0.0);

    let dusk = compute_solar_scene(
        &window,
        offset_from_jiff(
            Timestamp::from_second((window.sunset_utc.as_second() + dusk_ts.as_second()) / 2)
                .unwrap(),
        ),
        STOCKHOLM_TZ,
    );
    assert!(dusk.sun_position[1] < 0.0);
    assert!(dusk.sun_altitude_norm < 0.0);
    assert!(dusk.sun_position[0] > 0.0);

    let deep_night = compute_solar_scene(&window, shift_offset(dusk_ts, 7200), STOCKHOLM_TZ);
    assert!(deep_night.sun_position[1] < dusk.sun_position[1]);
}

#[test]
fn compute_solar_scene_clamps_daylight_fraction_before_sunrise_and_after_sunset() {
    let window = daylight_window(
        STOCKHOLM_TZ,
        STOCKHOLM_LAT,
        STOCKHOLM_LON,
        date(2026, 11, 24),
    )
    .expect("november daylight window");

    let before = compute_solar_scene(
        &window,
        shift_offset(window.sunrise_utc, -3600),
        STOCKHOLM_TZ,
    );
    assert_approx(before.daylight_fraction, 0.0, 1e-6);

    let after = compute_solar_scene(&window, shift_offset(window.sunset_utc, 3600), STOCKHOLM_TZ);
    assert_approx(after.daylight_fraction, 1.0, 1e-6);
}

fn camera_view_proj(cam: &Camera3D) -> Mat4 {
    let aspect = cam.aspect.expect("camera must set explicit aspect");
    Mat4::perspective_rh_gl(cam.fovy, aspect, cam.z_near, cam.z_far)
        * Mat4::look_at_rh(cam.position, cam.target, cam.up)
}

#[test]
fn diorama_camera_fits_entire_pedestal_pylons_and_noon_sun_inside_ndc_with_wide_coverage() {
    let window = daylight_window(
        STOCKHOLM_TZ,
        STOCKHOLM_LAT,
        STOCKHOLM_LON,
        date(2026, 6, 21),
    )
    .expect("daylight window");
    let noon_secs = (window.sunrise_utc.as_second() + window.sunset_utc.as_second()) / 2;
    let scene = compute_solar_scene(
        &window,
        OffsetDateTime::from_unix_timestamp(noon_secs).unwrap(),
        STOCKHOLM_TZ,
    );

    let orbit_samples = [0.0_f32, FRAC_PI_2 / 0.25, -FRAC_PI_2 / 0.25, PI / 0.25];

    for (width, height) in [(1160.0_f32, 174.0_f32), (1880.0_f32, 174.0_f32)] {
        let x_scale = solar_horizontal_scale(width, height);
        assert!(x_scale > 2.5);

        let plinth_rx = 3.94 * x_scale;
        let plinth_rz = 2.26;
        let east_x = scene.arc_points[0][0] * x_scale;
        let west_x = scene.arc_points[scene.arc_points.len() - 1][0] * x_scale;
        let arc_z = scene.arc_points[0][2] + 1.0;
        let noon_z = scene.sun_position[2] + 1.0;

        let test_points = [
            ("front_plinth_bottom", vec3(0.0, -0.46, plinth_rz)),
            ("back_plinth_top", vec3(0.0, 0.0, -plinth_rz)),
            ("left_plinth_bottom", vec3(-plinth_rx, -0.46, 0.0)),
            ("right_plinth_bottom", vec3(plinth_rx, -0.46, 0.0)),
            ("east_pylon_top", vec3(east_x, 0.54, arc_z)),
            ("west_pylon_top", vec3(west_x, 0.54, arc_z)),
            (
                "noon_sun_armillary_top",
                vec3(0.0, scene.sun_position[1] + 0.56, noon_z),
            ),
        ];

        for orbit_t in orbit_samples {
            let cam = diorama_camera(width, height, orbit_t);
            let vp = camera_view_proj(&cam);

            for (label, pt) in test_points {
                let ndc = vp.project_point3(pt);
                assert!(
                    ndc.x.abs() <= 0.95 && ndc.y.abs() <= 0.95,
                    "{width}x{height} t={orbit_t:.2} {label} clipped: ndc=({:.3}, {:.3})",
                    ndc.x,
                    ndc.y
                );
            }

            let ndc_left = vp.project_point3(vec3(-plinth_rx, 0.0, 0.0));
            let ndc_right = vp.project_point3(vec3(plinth_rx, 0.0, 0.0));
            let coverage = (ndc_right.x - ndc_left.x) * 0.5;
            assert!(
                coverage >= 0.60,
                "{width}x{height} t={orbit_t:.2} expected >= 60% width coverage, got {:.1}%",
                coverage * 100.0
            );
        }
    }

    assert_approx(solar_horizontal_scale(80.0, 80.0), 1.0, 1e-5);
}

#[test]
fn split_flap_camera_fits_outer_casings_and_mid_flip_flaps_inside_ndc_across_sway() {
    let slot_count = 8;
    let sway_times = [0.0_f32, FRAC_PI_2 / 0.45, -FRAC_PI_2 / 0.45];

    for (width, height) in [(300.0_f32, 66.0_f32), (680.0_f32, 190.0_f32)] {
        let layout = split_flap_layout(width, height, slot_count);
        let outer_w = layout.tile_half_w + layout.wall_t;
        let outer_h = layout.tile_half_h + layout.wall_t;

        for t in sway_times {
            let cam = split_flap_camera(width, height, t);
            let vp = camera_view_proj(&cam);

            for slot_idx in [0usize, slot_count - 1] {
                let cx = layout.start_x + (slot_idx as f32) * layout.slot_pitch_x;
                let probe_points = [
                    ("casing_front_tl", vec3(cx - outer_w, outer_h, 0.052)),
                    ("casing_front_tr", vec3(cx + outer_w, outer_h, 0.052)),
                    ("casing_front_bl", vec3(cx - outer_w, -outer_h, 0.052)),
                    ("casing_front_br", vec3(cx + outer_w, -outer_h, 0.052)),
                    ("casing_back_tl", vec3(cx - outer_w, outer_h, -0.23)),
                    ("casing_back_br", vec3(cx + outer_w, -outer_h, -0.23)),
                    (
                        "mid_flip_left_tip",
                        vec3(cx - layout.tile_half_w, 0.0, 0.018 + layout.tile_half_h),
                    ),
                    (
                        "mid_flip_right_tip",
                        vec3(cx + layout.tile_half_w, 0.0, 0.018 + layout.tile_half_h),
                    ),
                ];

                for (label, pt) in probe_points {
                    let ndc = vp.project_point3(pt);
                    assert!(
                        ndc.x.abs() <= 0.96 && ndc.y.abs() <= 0.96,
                        "{width}x{height} slot={slot_idx} t={t:.2} {label} clipped: ndc=({:.3}, {:.3})",
                        ndc.x,
                        ndc.y
                    );
                }
            }
        }
    }
}

#[test]
fn diorama_hill_bases_stay_inside_elliptical_pedestal_across_aspect_scales() {
    let pedestal_rz = 2.15_f32;
    for x_scale in [1.0_f32, 3.33, 5.40] {
        let pedestal_rx = 3.8 * x_scale;
        let vertices = diorama_hill_base_vertices(x_scale);
        assert!(!vertices.is_empty());
        for v in vertices {
            let norm = (v.x / pedestal_rx).powi(2) + (v.z / pedestal_rz).powi(2);
            assert!(
                norm <= 1.0,
                "x_scale={x_scale} hill base vertex {:?} overhangs pedestal ellipse (norm={norm:.3})",
                v
            );
        }
    }
}

#[test]
fn diorama_clouds_stay_clear_of_noon_sun_and_armillary_volume() {
    let noon_sun = vec3(0.0, 1.7, 0.2);
    let min_clearance = 0.56 + 0.34;
    let pedestal_rz = 2.15_f32;
    let shadow_radius = 0.52_f32;

    for x_scale in [1.0_f32, 3.33, 5.40] {
        let pedestal_rx = 3.8 * x_scale;
        for step in 0..24 {
            let t = step as f32 * 1.5;
            let clouds = diorama_cloud_centers(85, x_scale, t);
            assert_eq!(clouds.len(), 3);
            for cloud in clouds {
                let dist = (cloud - noon_sun).length();
                assert!(
                    dist > min_clearance,
                    "cloud at {:?} overlapped noon sun/armillary volume (dist={dist:.3} <= {min_clearance:.3})",
                    cloud
                );
                for sample in 0..16 {
                    let angle = (sample as f32 / 16.0) * std::f32::consts::TAU;
                    let sx = cloud.x + shadow_radius * angle.cos();
                    let sz = cloud.z + shadow_radius * angle.sin();
                    let norm = (sx / pedestal_rx).powi(2) + (sz / pedestal_rz).powi(2);
                    assert!(
                        norm <= 1.0,
                        "x_scale={x_scale} t={t:.1} cloud shadow at ({sx:.2}, {sz:.2}) overhangs pedestal (norm={norm:.3})"
                    );
                }
            }
        }
    }
}

#[test]
fn compute_solar_scene_handles_dst_transition_dates_cleanly() {
    for transition_date in [date(2026, 3, 29), date(2026, 10, 25)] {
        let window = daylight_window(STOCKHOLM_TZ, STOCKHOLM_LAT, STOCKHOLM_LON, transition_date)
            .expect("dst transition daylight window");
        let dawn_ts = window
            .civil_dawn
            .in_tz(STOCKHOLM_TZ)
            .expect("dawn tz")
            .timestamp();
        let dusk_ts = window
            .civil_dusk
            .in_tz(STOCKHOLM_TZ)
            .expect("dusk tz")
            .timestamp();
        let noon_secs = (window.sunrise_utc.as_second() + window.sunset_utc.as_second()) / 2;

        let dawn = compute_solar_scene(
            &window,
            offset_from_jiff(
                Timestamp::from_second((dawn_ts.as_second() + window.sunrise_utc.as_second()) / 2)
                    .unwrap(),
            ),
            STOCKHOLM_TZ,
        );
        let noon = compute_solar_scene(
            &window,
            OffsetDateTime::from_unix_timestamp(noon_secs).unwrap(),
            STOCKHOLM_TZ,
        );
        let dusk = compute_solar_scene(
            &window,
            offset_from_jiff(
                Timestamp::from_second((window.sunset_utc.as_second() + dusk_ts.as_second()) / 2)
                    .unwrap(),
            ),
            STOCKHOLM_TZ,
        );

        assert_eq!(dawn.phase, SolarPhase::CivilDawn);
        assert_eq!(noon.phase, SolarPhase::Day);
        assert_eq!(dusk.phase, SolarPhase::CivilDusk);
        assert!(noon.sun_position.iter().all(|v| v.is_finite()));
        assert!(noon.sun_position[1] > 1.5);
    }
}

#[test]
fn compute_solar_scene_falls_back_gracefully_for_invalid_time_zone() {
    let window = daylight_window(
        STOCKHOLM_TZ,
        STOCKHOLM_LAT,
        STOCKHOLM_LON,
        date(2026, 3, 21),
    )
    .expect("equinox daylight window");
    let noon_secs = (window.sunrise_utc.as_second() + window.sunset_utc.as_second()) / 2;

    let dawn_fallback = compute_solar_scene(
        &window,
        shift_offset(window.sunrise_utc, -600),
        "Invalid/Timezone",
    );
    let noon_fallback = compute_solar_scene(
        &window,
        OffsetDateTime::from_unix_timestamp(noon_secs).unwrap(),
        "Invalid/Timezone",
    );
    let dusk_fallback = compute_solar_scene(
        &window,
        shift_offset(window.sunset_utc, 600),
        "Invalid/Timezone",
    );

    assert_eq!(dawn_fallback.phase, SolarPhase::CivilDawn);
    assert_eq!(noon_fallback.phase, SolarPhase::Day);
    assert_eq!(dusk_fallback.phase, SolarPhase::CivilDusk);
}

#[test]
fn compute_solar_scene_keeps_traversed_arc_lit_at_exact_sunset_and_unlit_at_sunrise_and_twilight() {
    let window = daylight_window(
        STOCKHOLM_TZ,
        STOCKHOLM_LAT,
        STOCKHOLM_LON,
        date(2026, 6, 21),
    )
    .expect("daylight window");

    let at_sunrise =
        compute_solar_scene(&window, offset_from_jiff(window.sunrise_utc), STOCKHOLM_TZ);
    assert_eq!(at_sunrise.phase, SolarPhase::GoldenHour);
    assert_approx(at_sunrise.daylight_fraction, 0.0, 1e-6);
    assert!(!is_solar_arc_segment_lit(&at_sunrise, 0.05));

    let at_sunset = compute_solar_scene(&window, offset_from_jiff(window.sunset_utc), STOCKHOLM_TZ);
    assert_eq!(at_sunset.phase, SolarPhase::GoldenHour);
    assert_approx(at_sunset.daylight_fraction, 1.0, 1e-6);
    assert_approx(at_sunset.sun_altitude_norm, 0.0, 1e-5);
    assert_approx(at_sunset.sun_position[0], 3.2, 1e-4);
    assert_approx(at_sunset.sun_position[1], 0.0, 1e-4);
    assert!(is_solar_arc_segment_lit(&at_sunset, 0.5));
    assert!(is_solar_arc_segment_lit(&at_sunset, 0.99));

    let at_dusk = compute_solar_scene(&window, shift_offset(window.sunset_utc, 600), STOCKHOLM_TZ);
    assert_eq!(at_dusk.phase, SolarPhase::CivilDusk);
    assert!(!is_solar_arc_segment_lit(&at_dusk, 0.5));
}

fn color_luminance(c: Color) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

#[test]
fn shade_triangle_color_is_strictly_brighter_for_light_facing_than_side_and_back_normals() {
    let base = Color::new(0.4, 0.6, 0.8, 0.85);
    let light_dir = vec3(0.0, 1.0, 0.0);
    let view_dir = vec3(0.0, 1.0, 0.0);

    let front = shade_triangle_color(base, vec3(0.0, 1.0, 0.0), light_dir, view_dir, 0.25, 0.35);
    let front_no_spec =
        shade_triangle_color(base, vec3(0.0, 1.0, 0.0), light_dir, view_dir, 0.25, 0.0);
    let side = shade_triangle_color(base, vec3(1.0, 0.0, 0.0), light_dir, view_dir, 0.25, 0.35);
    let back = shade_triangle_color(base, vec3(0.0, -1.0, 0.0), light_dir, view_dir, 0.25, 0.35);

    assert!(color_luminance(front) > color_luminance(front_no_spec));
    assert!(color_luminance(front_no_spec) > color_luminance(side));
    assert!(color_luminance(side) > color_luminance(back));
    assert_approx(front.a, 0.85, 1e-6);
    assert_approx(back.a, 0.85, 1e-6);
}

#[test]
fn build_lit_box_mesh_has_24_vertices_36_indices_and_distinct_lit_face_colors() {
    let center = vec3(1.0, -0.5, 0.25);
    let half_extents = vec3(0.4, 0.6, 0.2);
    let base = Color::new(0.35, 0.50, 0.70, 1.0);
    let light_dir = vec3(0.3, 0.85, 0.45).normalize();
    let view_dir = vec3(0.0, 0.3, 1.0).normalize();

    let mesh = build_lit_box_mesh(center, half_extents, base, light_dir, view_dir);
    assert_eq!(mesh.vertices.len(), 24);
    assert_eq!(mesh.indices.len(), 36);

    for v in &mesh.vertices {
        assert!(v.position.x >= center.x - half_extents.x - 1e-4);
        assert!(v.position.x <= center.x + half_extents.x + 1e-4);
        assert!(v.position.y >= center.y - half_extents.y - 1e-4);
        assert!(v.position.y <= center.y + half_extents.y + 1e-4);
        assert!(v.position.z >= center.z - half_extents.z - 1e-4);
        assert!(v.position.z <= center.z + half_extents.z + 1e-4);
    }

    let mut unique_colors = std::collections::HashSet::new();
    for v in &mesh.vertices {
        unique_colors.insert(v.color);
    }
    assert!(
        unique_colors.len() >= 4,
        "expected distinct shaded face colors, got {}",
        unique_colors.len()
    );
}

#[test]
fn build_lit_transformed_box_mesh_rotates_positions_and_face_lighting_around_hinge() {
    let origin = vec3(0.5, 0.0, 0.02);
    let pivot_offset = vec3(0.0, 0.25, 0.0);
    let half_extents = vec3(0.2, 0.25, 0.015);
    let base = Color::new(0.25, 0.35, 0.55, 1.0);
    let light_dir = vec3(0.0, 0.9, 0.43).normalize();
    let view_dir = vec3(0.0, 0.2, 1.0).normalize();

    let upright = build_lit_transformed_box_mesh(
        origin,
        half_extents,
        0.0,
        pivot_offset,
        base,
        light_dir,
        view_dir,
    );
    let horizontal = build_lit_transformed_box_mesh(
        origin,
        half_extents,
        FRAC_PI_2,
        pivot_offset,
        base,
        light_dir,
        view_dir,
    );
    let flipped = build_lit_transformed_box_mesh(
        origin,
        half_extents,
        PI,
        pivot_offset,
        base,
        light_dir,
        view_dir,
    );

    assert_eq!(upright.vertices.len(), 24);
    assert_eq!(horizontal.vertices.len(), 24);
    assert_eq!(flipped.vertices.len(), 24);

    let max_y_upright = upright
        .vertices
        .iter()
        .map(|v| v.position.y)
        .fold(f32::NEG_INFINITY, f32::max);
    let max_z_horizontal = horizontal
        .vertices
        .iter()
        .map(|v| v.position.z)
        .fold(f32::NEG_INFINITY, f32::max);
    let min_y_flipped = flipped
        .vertices
        .iter()
        .map(|v| v.position.y)
        .fold(f32::INFINITY, f32::min);

    assert_approx(max_y_upright, 0.5, 1e-4);
    assert_approx(max_z_horizontal, origin.z + 0.5, 1e-4);
    assert_approx(min_y_flipped, -0.5, 1e-4);

    let upright_colors: Vec<[u8; 4]> = upright.vertices.iter().map(|v| v.color).collect();
    let horizontal_colors: Vec<[u8; 4]> = horizontal.vertices.iter().map(|v| v.color).collect();
    assert_ne!(upright_colors, horizontal_colors);
}

#[test]
fn build_lit_icosphere_mesh_places_vertices_at_exact_radius_with_non_uniform_lighting() {
    let center = vec3(-0.7, 1.2, 0.3);
    let radius = 0.42;
    let base = Color::new(0.95, 0.72, 0.30, 1.0);
    let light_dir = vec3(0.5, 0.8, 0.3).normalize();
    let view_dir = vec3(0.0, 0.3, 1.0).normalize();

    let coarse = build_lit_icosphere_mesh(center, radius, 0, base, light_dir, view_dir, 0.0);
    assert_eq!(coarse.vertices.len(), 60);
    assert_eq!(coarse.indices.len(), 60);

    let detailed = build_lit_icosphere_mesh(center, radius, 2, base, light_dir, view_dir, 0.35);
    assert_eq!(detailed.vertices.len(), 960);
    assert_eq!(detailed.indices.len(), 960);

    let mut unique_colors = std::collections::HashSet::new();
    for v in &detailed.vertices {
        let dist = (v.position - center).length();
        assert_approx(dist, radius, 1e-4);
        unique_colors.insert(v.color);
    }
    assert!(
        unique_colors.len() >= 12,
        "expected rich faceted lighting across icosphere, got {} distinct colors",
        unique_colors.len()
    );
}

#[test]
fn build_lit_prism_segment_mesh_creates_non_degenerate_3d_volume_around_axis() {
    let start = vec3(-1.0, 0.2, -0.4);
    let end = vec3(1.2, 1.4, 0.6);
    let radius = 0.08;
    let base = Color::new(0.85, 0.60, 0.25, 1.0);
    let light_dir = vec3(0.2, 0.9, 0.3).normalize();
    let view_dir = vec3(0.0, 0.2, 1.0).normalize();

    let mesh = build_lit_prism_segment_mesh(start, end, radius, base, light_dir, view_dir);
    assert!(!mesh.vertices.is_empty());
    assert_eq!(mesh.indices.len() % 3, 0);

    let axis = (end - start).normalize();
    let mut saw_rim_radius = false;
    let mut unique_colors = std::collections::HashSet::new();
    for v in &mesh.vertices {
        let rel = v.position - start;
        let along = rel.dot(axis);
        let perp = (rel - axis * along).length();
        assert!(perp <= radius + 1e-4);
        if (perp - radius).abs() < 1e-3 {
            saw_rim_radius = true;
        }
        unique_colors.insert(v.color);
    }
    assert!(saw_rim_radius);
    assert!(unique_colors.len() >= 3);

    let degenerate = build_lit_prism_segment_mesh(start, start, radius, base, light_dir, view_dir);
    assert!(degenerate.vertices.is_empty());
    assert!(degenerate.indices.is_empty());
}

#[test]
fn build_lit_cylinder_mesh_builds_top_bottom_and_shaded_sides() {
    let center = vec3(0.0, -0.2, 0.0);
    let radius = 2.5;
    let height = 0.4;
    let top_color = Color::new(0.22, 0.34, 0.50, 1.0);
    let side_color = Color::new(0.10, 0.14, 0.22, 1.0);
    let light_dir = vec3(0.4, 0.8, 0.45).normalize();
    let view_dir = vec3(0.0, 0.5, 1.0).normalize();

    let mesh = build_lit_cylinder_mesh(
        center, radius, height, 16, top_color, side_color, light_dir, view_dir,
    );
    assert!(!mesh.vertices.is_empty());
    assert_eq!(mesh.indices.len() % 3, 0);

    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut unique_colors = std::collections::HashSet::new();
    for v in &mesh.vertices {
        min_y = min_y.min(v.position.y);
        max_y = max_y.max(v.position.y);
        let radial = (v.position.x * v.position.x + v.position.z * v.position.z).sqrt();
        assert!(radial <= radius + 1e-4);
        unique_colors.insert(v.color);
    }
    assert_approx(min_y, center.y - height * 0.5, 1e-4);
    assert_approx(max_y, center.y + height * 0.5, 1e-4);
    assert!(unique_colors.len() >= 5);

    let empty = build_lit_cylinder_mesh(
        center, 0.0, height, 16, top_color, side_color, light_dir, view_dir,
    );
    assert!(empty.vertices.is_empty());

    let bounded = build_lit_cylinder_mesh(
        center, radius, height, 8000, top_color, side_color, light_dir, view_dir,
    );
    assert!(bounded.vertices.len() <= usize::from(u16::MAX));
    assert!(
        bounded
            .indices
            .iter()
            .all(|&idx| usize::from(idx) < bounded.vertices.len())
    );
}

#[test]
fn digit_segments_maps_all_decimal_digits_and_partitions_cleanly_across_hinge() {
    assert_eq!(
        digit_segments('0'),
        [true, true, true, false, true, true, true]
    );
    assert_eq!(
        digit_segments('1'),
        [false, false, true, false, false, true, false]
    );
    assert_eq!(
        digit_segments('2'),
        [true, false, true, true, true, false, true]
    );
    assert_eq!(
        digit_segments('3'),
        [true, false, true, true, false, true, true]
    );
    assert_eq!(
        digit_segments('4'),
        [false, true, true, true, false, true, false]
    );
    assert_eq!(
        digit_segments('5'),
        [true, true, false, true, false, true, true]
    );
    assert_eq!(
        digit_segments('6'),
        [true, true, false, true, true, true, true]
    );
    assert_eq!(
        digit_segments('7'),
        [true, false, true, false, false, true, false]
    );
    assert_eq!(
        digit_segments('8'),
        [true, true, true, true, true, true, true]
    );
    assert_eq!(
        digit_segments('9'),
        [true, true, true, true, false, true, true]
    );
    assert_eq!(digit_segments(':'), [false; 7]);

    let upper_eight = digit_half_segment_boxes('8', true, 0.28, 0.44);
    let lower_eight = digit_half_segment_boxes('8', false, 0.28, 0.44);
    assert_eq!(upper_eight.len(), 4);
    assert_eq!(lower_eight.len(), 4);
    for (center, half) in &upper_eight {
        assert!(center.y - half.y >= 0.0);
        assert!(half.z > 0.0);
    }
    for (center, half) in &lower_eight {
        assert!(center.y + half.y <= 0.0);
        assert!(half.z > 0.0);
    }

    let upper_colon = digit_half_segment_boxes(':', true, 0.28, 0.44);
    let lower_colon = digit_half_segment_boxes(':', false, 0.28, 0.44);
    assert_eq!(upper_colon.len(), 1);
    assert_eq!(lower_colon.len(), 1);
    assert!(upper_colon[0].0.y > 0.0);
    assert!(lower_colon[0].0.y < 0.0);
}

#[test]
fn diorama_weather_and_lighting_helpers_scale_clouds_rain_and_sun_direction() {
    assert_eq!(diorama_cloud_count(0), 0);
    assert_eq!(diorama_cloud_count(9), 0);
    assert_eq!(diorama_cloud_count(10), 2);
    assert_eq!(diorama_cloud_count(35), 2);
    assert_eq!(diorama_cloud_count(40), 3);
    assert_eq!(diorama_cloud_count(100), 3);

    assert_eq!(diorama_rain_streak_count(0), 0);
    assert_eq!(diorama_rain_streak_count(19), 0);
    let light_rain = diorama_rain_streak_count(20);
    let medium_rain = diorama_rain_streak_count(60);
    let heavy_rain = diorama_rain_streak_count(100);
    assert!(light_rain >= 4);
    assert!(medium_rain > light_rain);
    assert!(heavy_rain > medium_rain);

    let window = daylight_window(
        STOCKHOLM_TZ,
        STOCKHOLM_LAT,
        STOCKHOLM_LON,
        date(2026, 6, 21),
    )
    .expect("daylight window");
    let day_len = window.sunset_utc.as_second() - window.sunrise_utc.as_second();
    let morning = compute_solar_scene(
        &window,
        shift_offset(window.sunrise_utc, day_len / 4),
        STOCKHOLM_TZ,
    );
    let afternoon = compute_solar_scene(
        &window,
        shift_offset(window.sunrise_utc, (day_len * 3) / 4),
        STOCKHOLM_TZ,
    );
    let night = compute_solar_scene(
        &window,
        shift_offset(window.sunrise_utc, -10_800),
        STOCKHOLM_TZ,
    );

    let morning_dir = compute_diorama_light_dir(&morning);
    let afternoon_dir = compute_diorama_light_dir(&afternoon);
    let night_dir = compute_diorama_light_dir(&night);

    assert_approx(morning_dir.length(), 1.0, 1e-4);
    assert_approx(afternoon_dir.length(), 1.0, 1e-4);
    assert_approx(night_dir.length(), 1.0, 1e-4);
    assert!(morning_dir.x < 0.0);
    assert!(afternoon_dir.x > 0.0);
    assert!(morning_dir.y > 0.0);
    assert!(night_dir.y > 0.0);
}

#[test]
fn classify_weather_glyph_covers_all_variants_and_threshold_boundaries() {
    assert_eq!(classify_weather_glyph(18.0, 0), WeatherGlyphKind::ClearSun);
    assert_eq!(classify_weather_glyph(-5.0, 14), WeatherGlyphKind::ClearSun);
    assert_eq!(
        classify_weather_glyph(12.0, 15),
        WeatherGlyphKind::PartlyCloudy
    );
    assert_eq!(
        classify_weather_glyph(-2.0, 34),
        WeatherGlyphKind::PartlyCloudy
    );
    assert_eq!(classify_weather_glyph(0.5, 35), WeatherGlyphKind::Snow);
    assert_eq!(classify_weather_glyph(-4.0, 80), WeatherGlyphKind::Snow);
    assert_eq!(classify_weather_glyph(0.6, 35), WeatherGlyphKind::Rain);
    assert_eq!(classify_weather_glyph(12.0, 90), WeatherGlyphKind::Rain);
}

#[test]
fn weather_glyph_camera_frames_icon_bounds_cleanly_inside_ndc() {
    let probe_points = [
        ("center", vec3(0.0, 0.0, 0.0)),
        ("top", vec3(0.0, 0.85, 0.0)),
        ("bottom", vec3(0.0, -0.85, 0.0)),
        ("left", vec3(-0.85, 0.0, 0.0)),
        ("right", vec3(0.85, 0.0, 0.0)),
        ("front_top_right", vec3(0.75, 0.75, 0.55)),
        ("front_bottom_left", vec3(-0.75, -0.75, 0.55)),
        ("back_top_left", vec3(-0.75, 0.75, -0.55)),
    ];

    for (width, height) in [
        (64.0_f32, 64.0_f32),
        (96.0_f32, 96.0_f32),
        (120.0_f32, 80.0_f32),
        (72.0_f32, 108.0_f32),
    ] {
        let cam = weather_glyph_camera(width, height);
        let vp = camera_view_proj(&cam);

        for (label, pt) in probe_points {
            let ndc = vp.project_point3(pt);
            assert!(
                ndc.x.abs() <= 0.90 && ndc.y.abs() <= 0.90,
                "{width}x{height} {label} exceeded NDC frame: ({:.3}, {:.3})",
                ndc.x,
                ndc.y
            );
        }
    }
}

#[test]
fn diorama_night_sky_visibility_matches_all_solar_phases() {
    assert_approx(diorama_night_sky_visibility(SolarPhase::Night), 1.0, 1e-6);
    assert_approx(
        diorama_night_sky_visibility(SolarPhase::CivilDawn),
        0.45,
        1e-6,
    );
    assert_approx(
        diorama_night_sky_visibility(SolarPhase::CivilDusk),
        0.45,
        1e-6,
    );
    assert_approx(diorama_night_sky_visibility(SolarPhase::Day), 0.0, 1e-6);
    assert_approx(
        diorama_night_sky_visibility(SolarPhase::GoldenHour),
        0.0,
        1e-6,
    );
}

#[test]
fn diorama_moon_position_projects_inside_ndc_bounds_across_wide_viewports() {
    let orbit_samples = [0.0_f32, FRAC_PI_2 / 0.25, -FRAC_PI_2 / 0.25, PI / 0.25];
    let fraction_samples = [0.0_f32, 0.25, 0.5, 0.75, 1.0];

    for (width, height) in [(1160.0_f32, 174.0_f32), (1880.0_f32, 174.0_f32)] {
        let x_scale = solar_horizontal_scale(width, height);
        for orbit_t in orbit_samples {
            let cam = diorama_camera(width, height, orbit_t);
            let vp = camera_view_proj(&cam);

            for frac in fraction_samples {
                let moon = diorama_moon_position(frac, x_scale);
                assert!(moon.y > 0.8);
                for offset in [
                    vec3(0.0, 0.0, 0.0),
                    vec3(0.24, 0.0, 0.0),
                    vec3(-0.24, 0.0, 0.0),
                    vec3(0.0, 0.24, 0.0),
                    vec3(0.0, -0.24, 0.0),
                ] {
                    let ndc = vp.project_point3(moon + offset);
                    assert!(
                        ndc.x.abs() <= 0.92 && ndc.y.abs() <= 0.92,
                        "{width}x{height} t={orbit_t:.2} frac={frac:.2} moon clipped: ndc=({:.3}, {:.3})",
                        ndc.x,
                        ndc.y
                    );
                }
            }
        }
    }
}

#[test]
fn diorama_moon_glides_along_elevated_arc_through_dusk_night_and_dawn_inside_ndc() {
    let window = daylight_window(
        STOCKHOLM_TZ,
        STOCKHOLM_LAT,
        STOCKHOLM_LON,
        date(2026, 3, 21),
    )
    .expect("equinox daylight window");

    let dawn_ts = window
        .civil_dawn
        .in_tz(STOCKHOLM_TZ)
        .expect("dawn tz")
        .timestamp();
    let dusk_ts = window
        .civil_dusk
        .in_tz(STOCKHOLM_TZ)
        .expect("dusk tz")
        .timestamp();

    let civil_dusk = compute_solar_scene(
        &window,
        offset_from_jiff(
            Timestamp::from_second((window.sunset_utc.as_second() + dusk_ts.as_second()) / 2)
                .unwrap(),
        ),
        STOCKHOLM_TZ,
    );
    let evening_night = compute_solar_scene(&window, shift_offset(dusk_ts, 7_200), STOCKHOLM_TZ);
    let deep_night = compute_solar_scene(&window, shift_offset(dusk_ts, 21_600), STOCKHOLM_TZ);
    let morning_night = compute_solar_scene(&window, shift_offset(dawn_ts, -7_200), STOCKHOLM_TZ);
    let civil_dawn = compute_solar_scene(
        &window,
        offset_from_jiff(
            Timestamp::from_second((dawn_ts.as_second() + window.sunrise_utc.as_second()) / 2)
                .unwrap(),
        ),
        STOCKHOLM_TZ,
    );

    let p_dusk = diorama_night_progress(&civil_dusk);
    let p_evening = diorama_night_progress(&evening_night);
    let p_deep = diorama_night_progress(&deep_night);
    let p_morning = diorama_night_progress(&morning_night);
    let p_dawn = diorama_night_progress(&civil_dawn);

    assert!(p_dusk > 0.0 && p_dusk < p_evening);
    assert!(p_evening < p_deep);
    assert_approx(p_deep, 0.5, 1e-4);
    assert!(p_deep < p_morning);
    assert!(p_morning < p_dawn && p_dawn < 1.0);

    let x_scale = solar_horizontal_scale(1160.0, 174.0);
    let moon_dusk = diorama_moon_position(p_dusk, x_scale);
    let moon_evening = diorama_moon_position(p_evening, x_scale);
    let moon_deep = diorama_moon_position(p_deep, x_scale);
    let moon_morning = diorama_moon_position(p_morning, x_scale);
    let moon_dawn = diorama_moon_position(p_dawn, x_scale);

    assert!(moon_dusk.y > 1.64);
    assert!(moon_evening.y > moon_dusk.y);
    assert!(moon_deep.y > moon_evening.y);
    assert!(moon_deep.y > moon_morning.y);
    assert!(moon_morning.y > moon_dawn.y);
    assert!(moon_dawn.y > 1.64);
    assert!(moon_dusk.x < moon_evening.x);
    assert!(moon_evening.x < moon_deep.x);
    assert!(moon_deep.x < moon_morning.x);
    assert!(moon_morning.x < moon_dawn.x);

    let cam = diorama_camera(1160.0, 174.0, 0.0);
    let vp = camera_view_proj(&cam);
    for moon in [moon_dusk, moon_evening, moon_deep, moon_morning, moon_dawn] {
        for offset in [
            vec3(0.0, 0.0, 0.0),
            vec3(0.24, 0.0, 0.0),
            vec3(-0.24, 0.0, 0.0),
            vec3(0.0, 0.24, 0.0),
            vec3(0.0, -0.24, 0.0),
        ] {
            let ndc = vp.project_point3(moon + offset);
            assert!(
                ndc.x.abs() <= 0.92 && ndc.y.abs() <= 0.92,
                "moon point {:?} clipped: ndc=({:.3}, {:.3})",
                moon + offset,
                ndc.x,
                ndc.y
            );
        }
    }
}

#[test]
fn shader_sources_conform_to_strict_glsl_es_100_and_macroquad_bindings() {
    let float_suffix_re =
        regex::Regex::new(r"(?:\d+\.\d*|\.\d+)[fF]\b").expect("valid float suffix regex");
    let smoothstep_literals_re = regex::Regex::new(
        r"smoothstep\s*\(\s*(-?(?:\d+\.\d*|\.\d+|\d+))\s*,\s*(-?(?:\d+\.\d*|\.\d+|\d+))\s*,",
    )
    .expect("valid smoothstep regex");

    let all_shaders = [
        ("PBR_SURFACE_VERTEX", PBR_SURFACE_VERTEX),
        ("PBR_SURFACE_FRAGMENT", PBR_SURFACE_FRAGMENT),
        ("SKY_BACKDROP_VERTEX", SKY_BACKDROP_VERTEX),
        ("SKY_BACKDROP_FRAGMENT", SKY_BACKDROP_FRAGMENT),
        ("GLASS_CARD_VERTEX", GLASS_CARD_VERTEX),
        ("GLASS_CARD_FRAGMENT", GLASS_CARD_FRAGMENT),
    ];

    for (name, src) in all_shaders {
        assert!(
            src.starts_with("#version 100"),
            "{name} must start with #version 100"
        );
        assert!(
            src.contains("precision "),
            "{name} must declare float precision"
        );
        assert!(
            !float_suffix_re.is_match(src),
            "{name} must not contain invalid GLSL ES 1.00 f-suffixed float literals"
        );
        assert!(
            !src.contains("//") && !src.contains("/*"),
            "{name} must not contain code comments"
        );
        for cap in smoothstep_literals_re.captures_iter(src) {
            let edge0: f64 = cap[1].parse().expect("valid edge0 float");
            let edge1: f64 = cap[2].parse().expect("valid edge1 float");
            assert!(
                edge0 < edge1,
                "{name} contains invalid GLSL ES 1.00 smoothstep({edge0}, {edge1}, ...) where edge0 >= edge1"
            );
        }
    }

    for (name, src) in [
        ("PBR_SURFACE_FRAGMENT", PBR_SURFACE_FRAGMENT),
        ("SKY_BACKDROP_FRAGMENT", SKY_BACKDROP_FRAGMENT),
        ("GLASS_CARD_FRAGMENT", GLASS_CARD_FRAGMENT),
    ] {
        assert!(
            src.contains("#ifdef GL_FRAGMENT_PRECISION_HIGH"),
            "{name} must guard highp precision with GL_FRAGMENT_PRECISION_HIGH"
        );
        assert!(
            src.contains("precision highp float;") && src.contains("precision mediump float;"),
            "{name} must provide highp and mediump fallback precision"
        );
    }

    assert!(
        PBR_SURFACE_FRAGMENT.contains("smoothstep(0.0, 0.08, ndotl)")
            || PBR_SURFACE_FRAGMENT.contains("step(0.0, ndotl)"),
        "PBR_SURFACE_FRAGMENT must gate metallic specular on ndotl"
    );
    assert!(
        GLASS_CARD_FRAGMENT.contains("smoothstep(0.0, 0.08, ndotl)"),
        "GLASS_CARD_FRAGMENT must gate glass specular on ndotl"
    );

    for (name, src) in [
        ("PBR_SURFACE_VERTEX", PBR_SURFACE_VERTEX),
        ("SKY_BACKDROP_VERTEX", SKY_BACKDROP_VERTEX),
        ("GLASS_CARD_VERTEX", GLASS_CARD_VERTEX),
    ] {
        assert!(
            src.contains("color0 / 255.0"),
            "{name} must normalize color0 / 255.0"
        );
        for token in [
            "attribute vec3 position;",
            "attribute vec2 texcoord;",
            "attribute vec4 color0;",
            "uniform mat4 Model;",
            "uniform mat4 Projection;",
        ] {
            assert!(src.contains(token), "{name} missing expected token {token}");
        }
    }

    assert!(PBR_SURFACE_VERTEX.contains("attribute vec4 normal;"));
    assert!(GLASS_CARD_VERTEX.contains("attribute vec4 normal;"));
    for token in ["v_world_pos", "v_normal", "v_mat", "v_color"] {
        assert!(
            PBR_SURFACE_VERTEX.contains(token),
            "PBR_SURFACE_VERTEX missing {token}"
        );
        assert!(
            PBR_SURFACE_FRAGMENT.contains(token),
            "PBR_SURFACE_FRAGMENT missing {token}"
        );
    }
    for token in ["v_world_pos", "v_normal", "v_uv", "v_color"] {
        assert!(
            GLASS_CARD_VERTEX.contains(token),
            "GLASS_CARD_VERTEX missing {token}"
        );
        assert!(
            GLASS_CARD_FRAGMENT.contains(token),
            "GLASS_CARD_FRAGMENT missing {token}"
        );
    }
    assert!(
        GLASS_CARD_FRAGMENT.contains("uniform sampler2D Texture;"),
        "GLASS_CARD_FRAGMENT missing uniform sampler2D Texture;"
    );
    for uniform in [
        "uniform vec3 u_light_dir;",
        "uniform vec3 u_camera_pos;",
        "uniform vec3 u_specular_color;",
        "uniform vec3 u_rim_color;",
        "uniform float u_opacity;",
    ] {
        assert!(
            GLASS_CARD_FRAGMENT.contains(uniform),
            "GLASS_CARD_FRAGMENT missing {uniform}"
        );
    }
    assert!(
        !GLASS_CARD_FRAGMENT.contains("discard;"),
        "GLASS_CARD_FRAGMENT must not discard opaque FBO fragments"
    );
    assert!(
        GLASS_CARD_FRAGMENT.contains("clamp(u_opacity * v_color.a, 0.0, 1.0)"),
        "GLASS_CARD_FRAGMENT must derive output alpha from u_opacity * v_color.a"
    );

    for uniform in [
        "uniform vec3 u_light_dir;",
        "uniform vec3 u_camera_pos;",
        "uniform vec3 u_light_color;",
        "uniform vec3 u_sky_color;",
        "uniform vec3 u_fog_color;",
        "uniform float u_time;",
    ] {
        assert!(
            PBR_SURFACE_FRAGMENT.contains(uniform),
            "PBR_SURFACE_FRAGMENT missing {uniform}"
        );
    }

    for uniform in [
        "uniform vec2 u_resolution;",
        "uniform float u_time;",
        "uniform vec2 u_sun_uv;",
        "uniform vec3 u_zenith_color;",
        "uniform vec3 u_horizon_color;",
        "uniform vec3 u_sun_color;",
        "uniform float u_night_visibility;",
        "uniform float u_precip;",
    ] {
        assert!(
            SKY_BACKDROP_FRAGMENT.contains(uniform),
            "SKY_BACKDROP_FRAGMENT missing {uniform}"
        );
    }
}

#[test]
fn shader_bank_empty_and_material_tag_constants_are_consistent() {
    let bank = ShaderBank::empty();
    assert!(bank.pbr_material().is_none());
    assert!(bank.sky_material().is_none());
    assert!(bank.glass_card_material().is_none());

    assert_approx(MAT_MATTE, 0.0, 1e-6);
    assert_approx(MAT_METAL, 0.5, 1e-6);
    assert_approx(MAT_EMISSIVE, 1.0, 1e-6);
    assert_approx(MAT_WATER, 2.0, 1e-6);
}

#[test]
fn wrap_shader_time_bounds_large_uptime_and_handles_non_finite() {
    assert_approx(wrap_shader_time(0.0), 0.0, 1e-6);
    assert_approx(wrap_shader_time(123.5), 123.5, 1e-6);
    assert_approx(wrap_shader_time(4096.0), 0.0, 1e-6);
    assert_approx(wrap_shader_time(4096.25), 0.25, 1e-4);

    let thirty_days_s = 2_592_000.0_f64;
    let wrapped = wrap_shader_time(thirty_days_s);
    assert!((0.0..4096.0).contains(&wrapped));
    assert_approx(wrapped, thirty_days_s.rem_euclid(4096.0) as f32, 1e-3);

    let negative_wrapped = wrap_shader_time(-10.5);
    assert!((0.0..4096.0).contains(&negative_wrapped));
    assert_approx(negative_wrapped, 4085.5, 1e-4);

    assert_approx(wrap_shader_time(f64::NAN), 0.0, 1e-6);
    assert_approx(wrap_shader_time(f64::INFINITY), 0.0, 1e-6);
    assert_approx(wrap_shader_time(f64::NEG_INFINITY), 0.0, 1e-6);
}

#[test]
fn wrap_shader_time_preserves_subsecond_precision_at_multi_year_f64_uptime() {
    let multi_year_s = 100_000_000.25_f64;
    let expected = multi_year_s.rem_euclid(4096.0) as f32;
    let wrapped = wrap_shader_time(multi_year_s);

    assert!((0.0..4096.0).contains(&wrapped));
    assert_approx(wrapped, expected, 1e-4);
    assert_approx(wrapped.fract(), 0.25, 1e-4);
    assert_ne!(wrapped, (multi_year_s as f32).rem_euclid(4096.0));
}

#[test]
fn wrap_shader_time_stays_strictly_below_4096_when_f64_remainder_rounds_up_to_4096() {
    let near_upper = wrap_shader_time(4095.9999_f64);
    assert!((0.0..4096.0).contains(&near_upper));
    assert_approx(near_upper, 0.0, 1e-6);

    let tiny_negative = wrap_shader_time(-1e-5_f64);
    assert!((0.0..4096.0).contains(&tiny_negative));
    assert_approx(tiny_negative, 0.0, 1e-6);
}

#[test]
fn diorama_cloud_shadow_mesh_uses_flat_unlit_dark_color_within_shadow_radius() {
    let center = vec3(1.25, 1.5, -0.8);
    let mesh = build_diorama_cloud_shadow_mesh(center);
    assert!(!mesh.vertices.is_empty());
    assert_eq!(mesh.indices.len() % 3, 0);

    let expected_color: [u8; 4] = Color::new(0.03, 0.05, 0.10, 0.38).into();
    for v in &mesh.vertices {
        assert_eq!(v.color, expected_color);
        let dx = v.position.x - center.x;
        let dz = v.position.z - center.z;
        let radial = (dx * dx + dz * dz).sqrt();
        assert!(radial <= 0.52 + 1e-4);
        assert!((v.position.y - 0.010).abs() <= 0.005);
    }
}

#[test]
fn mesh_builders_populate_unit_normals_and_smooth_radial_sphere_and_cylinder_normals() {
    let light_dir = vec3(0.3, 0.85, 0.45).normalize();
    let view_dir = vec3(0.0, 0.3, 1.0).normalize();
    let base = Color::new(0.4, 0.5, 0.6, 1.0);

    let box_mesh = build_lit_box_mesh(
        vec3(0.0, 0.0, 0.0),
        vec3(0.5, 0.5, 0.5),
        base,
        light_dir,
        view_dir,
    );
    for v in &box_mesh.vertices {
        let n = vec3(v.normal.x, v.normal.y, v.normal.z);
        assert_approx(n.length(), 1.0, 1e-4);
        assert_approx(v.normal.w, MAT_MATTE, 1e-6);
    }

    let rotated = build_lit_transformed_box_mesh(
        vec3(0.0, 0.0, 0.0),
        vec3(0.5, 0.5, 0.5),
        FRAC_PI_2,
        vec3(0.0, 0.2, 0.0),
        base,
        light_dir,
        view_dir,
    );
    let front_normal = vec3(
        rotated.vertices[0].normal.x,
        rotated.vertices[0].normal.y,
        rotated.vertices[0].normal.z,
    );
    assert_approx(front_normal.x, 0.0, 1e-4);
    assert_approx(front_normal.y, -1.0, 1e-4);
    assert_approx(front_normal.z, 0.0, 1e-4);

    let center = vec3(1.0, 2.0, -0.5);
    let radius = 0.4;
    let matte_sphere = build_lit_icosphere_mesh(center, radius, 1, base, light_dir, view_dir, 0.0);
    for v in &matte_sphere.vertices {
        let expected = (v.position - center).normalize();
        let actual = vec3(v.normal.x, v.normal.y, v.normal.z);
        assert!(
            expected.dot(actual) > 0.999,
            "expected smooth radial sphere normal {:?}, got {:?}",
            expected,
            actual
        );
        assert_approx(v.normal.w, MAT_MATTE, 1e-6);
    }

    let glowing_sphere =
        build_lit_icosphere_mesh(center, radius, 1, base, light_dir, view_dir, 0.5);
    for v in &glowing_sphere.vertices {
        assert_approx(v.normal.w, MAT_EMISSIVE, 1e-6);
    }

    let cyl = build_lit_cylinder_mesh(
        vec3(0.0, 0.0, 0.0),
        1.2,
        0.5,
        16,
        base,
        base,
        light_dir,
        view_dir,
    );
    let mut saw_top = false;
    let mut saw_bottom = false;
    let mut saw_smooth_side = false;
    for v in &cyl.vertices {
        let n = vec3(v.normal.x, v.normal.y, v.normal.z);
        assert_approx(n.length(), 1.0, 1e-4);
        if n.y > 0.99 {
            saw_top = true;
        } else if n.y < -0.99 {
            saw_bottom = true;
        } else {
            let radial = vec3(v.position.x, 0.0, v.position.z).normalize();
            assert!(
                radial.dot(n) > 0.999,
                "expected smooth radial cylinder side normal {:?}, got {:?}",
                radial,
                n
            );
            saw_smooth_side = true;
        }
    }
    assert!(saw_top && saw_bottom && saw_smooth_side);

    let prism = build_lit_prism_segment_mesh(
        vec3(-1.0, 0.0, 0.0),
        vec3(1.0, 0.5, 0.2),
        0.1,
        base,
        light_dir,
        view_dir,
    );
    for v in &prism.vertices {
        let n = vec3(v.normal.x, v.normal.y, v.normal.z);
        assert_approx(n.length(), 1.0, 1e-4);
    }
}

#[test]
fn diorama_orbit_controller_handles_drag_clamping_release_and_spring_relaxation() {
    let mut ctrl = DioramaOrbitController::new();
    assert_approx(ctrl.azimuth_offset(), 0.0, 1e-6);
    assert_approx(ctrl.pitch_offset(), 0.0, 1e-6);

    ctrl.apply_pointer(100.0, 100.0, true, false);
    ctrl.apply_pointer(240.0, 140.0, true, false);
    ctrl.update(0.1);
    assert_approx(ctrl.azimuth_offset(), 0.0, 1e-6);
    assert_approx(ctrl.pitch_offset(), 0.0, 1e-6);

    ctrl.apply_pointer(100.0, 100.0, true, true);
    ctrl.apply_pointer(180.0, 140.0, true, true);
    ctrl.update(0.05);
    assert!(ctrl.azimuth_offset() > 0.0);
    assert!(ctrl.pitch_offset() > 0.0);

    ctrl.apply_pointer(2000.0, 2000.0, true, true);
    for _ in 0..40 {
        ctrl.update(0.05);
    }
    assert!(ctrl.azimuth_offset() <= 1.1 + 1e-4);
    assert!(ctrl.azimuth_offset() > 1.0);
    assert!(ctrl.pitch_offset() <= 0.35 + 1e-4);
    assert!(ctrl.pitch_offset() > 0.30);

    ctrl.apply_pointer(-2000.0, -2000.0, true, true);
    for _ in 0..40 {
        ctrl.update(0.05);
    }
    assert!(ctrl.azimuth_offset() >= -1.1 - 1e-4);
    assert!(ctrl.azimuth_offset() < -1.0);
    assert!(ctrl.pitch_offset() >= -0.25 - 1e-4);
    assert!(ctrl.pitch_offset() < -0.20);

    ctrl.apply_pointer(f32::NAN, f32::INFINITY, true, true);
    ctrl.update(-1.0);
    ctrl.update(f32::NAN);
    assert!(ctrl.azimuth_offset().is_finite());
    assert!(ctrl.pitch_offset().is_finite());

    ctrl.apply_pointer(0.0, 0.0, false, false);
    let released_az = ctrl.azimuth_offset().abs();
    let released_pitch = ctrl.pitch_offset().abs();
    for _ in 0..10 {
        ctrl.update(0.05);
    }
    assert!(ctrl.azimuth_offset().abs() < released_az);
    assert!(ctrl.pitch_offset().abs() < released_pitch);

    for _ in 0..160 {
        ctrl.update(0.05);
    }
    assert_approx(ctrl.azimuth_offset(), 0.0, 1e-3);
    assert_approx(ctrl.pitch_offset(), 0.0, 1e-3);
}

#[test]
fn diorama_camera_with_orbit_preserves_zero_offset_and_shifts_view_when_orbited() {
    let base = diorama_camera(1160.0, 174.0, 2.5);
    let zero_orbit = diorama_camera_with_orbit(1160.0, 174.0, 2.5, (0.0, 0.0));
    assert_approx(base.position.x, zero_orbit.position.x, 1e-4);
    assert_approx(base.position.y, zero_orbit.position.y, 1e-4);
    assert_approx(base.position.z, zero_orbit.position.z, 1e-4);

    let orbited = diorama_camera_with_orbit(1160.0, 174.0, 2.5, (0.45, 0.20));
    assert!((orbited.position.x - base.position.x).abs() > 1.0);
    assert!(orbited.position.y > base.position.y + 0.5);
    assert_eq!(orbited.target, base.target);
    assert_eq!(orbited.aspect, base.aspect);
}

#[test]
fn diorama_spire_sits_on_main_island_ridge_inside_ndc_and_clear_of_noon_sun() {
    let noon_sun = vec3(0.0, 1.7, 0.2);
    for (width, height) in [(1160.0_f32, 174.0_f32), (1880.0_f32, 174.0_f32)] {
        let x_scale = solar_horizontal_scale(width, height);
        let pedestal_rx = 3.8 * x_scale;
        let pedestal_rz = 2.15_f32;
        let spire_base = diorama_spire_base(x_scale);
        let norm = (spire_base.x / pedestal_rx).powi(2) + (spire_base.z / pedestal_rz).powi(2);
        assert!(
            norm < 0.85,
            "spire base must sit comfortably inside pedestal"
        );

        let spire_beacon = spire_base + vec3(0.0, 0.56, 0.0);
        assert!(
            (spire_beacon - noon_sun).length() > 0.75,
            "spire beacon must stay clear of noon sun"
        );

        let cam = diorama_camera(width, height, 0.0);
        let vp = camera_view_proj(&cam);
        for pt in [spire_base, spire_beacon] {
            let ndc = vp.project_point3(pt);
            assert!(
                ndc.x.abs() <= 0.92 && ndc.y.abs() <= 0.92,
                "{width}x{height} spire point {:?} clipped: ndc=({:.3}, {:.3})",
                pt,
                ndc.x,
                ndc.y
            );
        }
    }
}

#[test]
fn panel_flip_transition_tracks_previous_and_active_keys_and_eased_flip_angle() {
    assert_approx(PANEL_FLIP_DURATION_SECONDS, 0.58, 1e-6);

    let mut flip = PanelFlipTransition::new("departures");
    assert_eq!(flip.previous_key(), "departures");
    assert_eq!(flip.active_key(), "departures");
    assert_approx(flip.progress(), 1.0, 1e-6);
    assert!(!flip.is_animating());
    assert_approx(flip.flip_angle_rad(), PI, 1e-5);

    flip.update("departures", 0.1);
    assert!(!flip.is_animating());
    assert_approx(flip.progress(), 1.0, 1e-6);

    flip.update("weather", 0.016);
    assert!(flip.is_animating());
    assert_eq!(flip.previous_key(), "departures");
    assert_eq!(flip.active_key(), "weather");
    assert_approx(flip.progress(), 0.0, 1e-6);
    assert_approx(flip.flip_angle_rad(), 0.0, 1e-6);

    flip.update("weather", -0.5);
    assert_approx(flip.progress(), 0.0, 1e-6);
    flip.update("weather", f32::NAN);
    assert_approx(flip.progress(), 0.0, 1e-6);
    flip.update("weather", f32::INFINITY);
    assert_approx(flip.progress(), 0.0, 1e-6);

    flip.update("weather", PANEL_FLIP_DURATION_SECONDS * 0.25);
    assert!(flip.is_animating());
    assert_approx(flip.progress(), 0.25, 1e-4);
    assert_approx(flip.flip_angle_rad(), 0.0625 * PI, 1e-4);

    flip.update("weather", PANEL_FLIP_DURATION_SECONDS * 0.25);
    assert!(flip.is_animating());
    assert_approx(flip.progress(), 0.5, 1e-4);
    assert_approx(flip.flip_angle_rad(), FRAC_PI_2, 1e-4);

    flip.update("weather", PANEL_FLIP_DURATION_SECONDS * 0.5);
    assert!(!flip.is_animating());
    assert_approx(flip.progress(), 1.0, 1e-6);
    assert_eq!(flip.previous_key(), "departures");
    assert_eq!(flip.active_key(), "weather");
    assert_approx(flip.flip_angle_rad(), PI, 1e-5);

    flip.update("standings", 0.016);
    assert_eq!(flip.previous_key(), "weather");
    assert_eq!(flip.active_key(), "standings");
    assert_approx(flip.flip_angle_rad(), 0.0, 1e-6);
}

#[test]
fn panel_texture_dimensions_scales_clamps_and_rejects_invalid_inputs() {
    assert_eq!(MAX_PANEL_TEXTURE_DIM, 2048);
    assert_eq!(
        panel_texture_dimensions(600.0, 260.0, 1.0),
        Some((600, 260))
    );
    assert_eq!(
        panel_texture_dimensions(600.0, 260.0, 2.0),
        Some((1200, 520))
    );
    assert_eq!(
        panel_texture_dimensions(1500.0, 400.0, 2.0),
        Some((MAX_PANEL_TEXTURE_DIM, 800))
    );
    assert_eq!(panel_texture_dimensions(0.1, 0.1, 1.0), Some((1, 1)));

    assert_eq!(panel_texture_dimensions(0.0, 260.0, 1.0), None);
    assert_eq!(panel_texture_dimensions(-10.0, 260.0, 1.0), None);
    assert_eq!(panel_texture_dimensions(600.0, 0.0, 1.0), None);
    assert_eq!(panel_texture_dimensions(600.0, -5.0, 1.0), None);
    assert_eq!(panel_texture_dimensions(600.0, 260.0, 0.0), None);
    assert_eq!(panel_texture_dimensions(600.0, 260.0, -1.0), None);
    assert_eq!(panel_texture_dimensions(f32::NAN, 260.0, 1.0), None);
    assert_eq!(panel_texture_dimensions(600.0, f32::INFINITY, 1.0), None);
    assert_eq!(panel_texture_dimensions(600.0, 260.0, f32::NAN), None);
}

#[test]
fn card_3d_camera_fits_wide_and_tall_cards_across_full_180_degree_flip_without_clipping() {
    let sizes = [
        (1176.0_f32, 260.0_f32),
        (776.0_f32, 260.0_f32),
        (1176.0_f32, 380.0_f32),
        (776.0_f32, 380.0_f32),
    ];
    let yaws = [0.0_f32, FRAC_PI_4, FRAC_PI_2, 3.0 * FRAC_PI_4, PI];
    let light_dir = vec3(0.3, 0.7, 0.65).normalize();

    for (w, h) in sizes {
        let (cam, half_w, half_h) = card_3d_camera(w, h);
        let vp = camera_view_proj(&cam);
        let view_dir = (cam.position - cam.target).normalize();

        let rest_pose = Card3DPose {
            pitch_rad: 0.0,
            yaw_rad: 0.0,
            depth_thickness: 0.06,
            lift_z: 0.0,
        };
        let rest_front =
            build_textured_card_face_mesh(half_w, half_h, 0.03, rest_pose, false, None);
        let mut max_rest_x = 0.0_f32;
        let mut max_rest_y = 0.0_f32;
        for v in &rest_front.vertices {
            let ndc = vp.project_point3(v.position);
            max_rest_x = max_rest_x.max(ndc.x.abs());
            max_rest_y = max_rest_y.max(ndc.y.abs());
        }
        let pad_x = (w * 0.04).clamp(8.0, 24.0).round();
        let pad_y = (h * 0.12).clamp(16.0, 36.0).round();
        let expected_ndc_x = w / (w + pad_x * 2.0);
        let expected_ndc_y = h / (h + pad_y * 2.0);
        assert_approx(max_rest_x, expected_ndc_x, 1e-3);
        assert_approx(max_rest_y, expected_ndc_y, 1e-3);

        for yaw in yaws {
            let pose = Card3DPose {
                pitch_rad: 0.0,
                yaw_rad: yaw,
                depth_thickness: 0.06,
                lift_z: 0.04,
            };
            let front = build_textured_card_face_mesh(half_w, half_h, 0.03, pose, false, None);
            let back = build_textured_card_face_mesh(half_w, half_h, 0.03, pose, true, None);
            let frame =
                build_card_frame_mesh(half_w, half_h, 0.03, pose, light_dir, view_dir, true);

            for (part, mesh) in [("front", &front), ("back", &back), ("frame", &frame)] {
                for v in &mesh.vertices {
                    let cam_depth = cam.position.z - v.position.z;
                    assert!(
                        cam_depth > cam.z_near && cam_depth < cam.z_far,
                        "{w}x{h} yaw={yaw:.3} {part} vertex {:?} clipped depth plane (cam_depth={cam_depth:.3}, z_near={:.3}, z_far={:.3})",
                        v.position,
                        cam.z_near,
                        cam.z_far
                    );
                    let ndc = vp.project_point3(v.position);
                    assert!(
                        ndc.x.abs() <= 0.98 && ndc.y.abs() <= 0.98,
                        "{w}x{h} yaw={yaw:.3} {part} vertex {:?} clipped viewport: ndc=({:.3}, {:.3})",
                        v.position,
                        ndc.x,
                        ndc.y
                    );
                }
            }
        }
    }
}

#[test]
fn build_textured_card_face_mesh_has_outward_ccw_winding_and_unmirrored_front_and_back_uvs() {
    let half_w = 2.5_f32;
    let half_h = 1.0_f32;
    let half_z = 0.04_f32;

    let pose_zero = Card3DPose {
        pitch_rad: 0.0,
        yaw_rad: 0.0,
        depth_thickness: half_z * 2.0,
        lift_z: 0.0,
    };
    let front = build_textured_card_face_mesh(half_w, half_h, half_z, pose_zero, false, None);
    assert_eq!(front.vertices.len(), 4);
    assert_eq!(front.indices.len(), 6);
    for &[i0, i1, i2] in front.indices.as_chunks::<3>().0 {
        let p0 = front.vertices[i0 as usize].position;
        let p1 = front.vertices[i1 as usize].position;
        let p2 = front.vertices[i2 as usize].position;
        let geo_n = (p1 - p0).cross(p2 - p0).normalize();
        assert!(
            geo_n.z > 0.999,
            "front face must be CCW facing +Z, got {:?}",
            geo_n
        );
    }
    for v in &front.vertices {
        assert_approx(v.normal.z, 1.0, 1e-4);
        assert_approx(v.position.z, half_z, 1e-4);
        if v.position.x < 0.0 && v.position.y > 0.0 {
            assert_approx(v.uv.x, 0.0, 1e-5);
            assert_approx(v.uv.y, 1.0, 1e-5);
        } else if v.position.x > 0.0 && v.position.y > 0.0 {
            assert_approx(v.uv.x, 1.0, 1e-5);
            assert_approx(v.uv.y, 1.0, 1e-5);
        } else if v.position.x > 0.0 && v.position.y < 0.0 {
            assert_approx(v.uv.x, 1.0, 1e-5);
            assert_approx(v.uv.y, 0.0, 1e-5);
        } else {
            assert_approx(v.uv.x, 0.0, 1e-5);
            assert_approx(v.uv.y, 0.0, 1e-5);
        }
    }

    let back_at_zero = build_textured_card_face_mesh(half_w, half_h, half_z, pose_zero, true, None);
    assert_eq!(back_at_zero.vertices.len(), 4);
    assert_eq!(back_at_zero.indices.len(), 6);
    for &[i0, i1, i2] in back_at_zero.indices.as_chunks::<3>().0 {
        let p0 = back_at_zero.vertices[i0 as usize].position;
        let p1 = back_at_zero.vertices[i1 as usize].position;
        let p2 = back_at_zero.vertices[i2 as usize].position;
        let geo_n = (p1 - p0).cross(p2 - p0).normalize();
        assert!(
            geo_n.z < -0.999,
            "back face at yaw=0 must face -Z, got {:?}",
            geo_n
        );
    }

    let pose_flipped = Card3DPose {
        pitch_rad: 0.0,
        yaw_rad: PI,
        depth_thickness: half_z * 2.0,
        lift_z: 0.0,
    };
    let back_flipped =
        build_textured_card_face_mesh(half_w, half_h, half_z, pose_flipped, true, None);
    for &[i0, i1, i2] in back_flipped.indices.as_chunks::<3>().0 {
        let p0 = back_flipped.vertices[i0 as usize].position;
        let p1 = back_flipped.vertices[i1 as usize].position;
        let p2 = back_flipped.vertices[i2 as usize].position;
        let geo_n = (p1 - p0).cross(p2 - p0).normalize();
        assert!(
            geo_n.z > 0.999,
            "back face at yaw=PI must be CCW facing +Z, got {:?}",
            geo_n
        );
    }
    for v in &back_flipped.vertices {
        assert_approx(v.normal.z, 1.0, 1e-4);
        assert!(v.position.z > 0.0);
        if v.position.x < 0.0 && v.position.y > 0.0 {
            assert_approx(v.uv.x, 0.0, 1e-5);
            assert_approx(v.uv.y, 1.0, 1e-5);
        } else if v.position.x > 0.0 && v.position.y > 0.0 {
            assert_approx(v.uv.x, 1.0, 1e-5);
            assert_approx(v.uv.y, 1.0, 1e-5);
        } else if v.position.x > 0.0 && v.position.y < 0.0 {
            assert_approx(v.uv.x, 1.0, 1e-5);
            assert_approx(v.uv.y, 0.0, 1e-5);
        } else {
            assert_approx(v.uv.x, 0.0, 1e-5);
            assert_approx(v.uv.y, 0.0, 1e-5);
        }
    }

    let invalid = build_textured_card_face_mesh(0.0, half_h, half_z, pose_zero, false, None);
    assert!(invalid.vertices.is_empty());
}

#[test]
fn build_card_frame_mesh_builds_four_metallic_outward_side_walls_that_rotate_with_pose() {
    let light_dir = vec3(0.35, 0.80, 0.48).normalize();
    let view_dir = vec3(0.0, 0.1, 1.0).normalize();
    let pose_zero = Card3DPose {
        pitch_rad: 0.0,
        yaw_rad: 0.0,
        depth_thickness: 0.08,
        lift_z: 0.0,
    };

    let cpu_frame = build_card_frame_mesh(2.0, 1.0, 0.04, pose_zero, light_dir, view_dir, false);
    assert_eq!(cpu_frame.vertices.len(), 16);
    assert_eq!(cpu_frame.indices.len(), 24);

    let mut saw_pos_y = false;
    let mut saw_neg_y = false;
    let mut saw_pos_x = false;
    let mut saw_neg_x = false;
    let mut unique_cpu_colors = std::collections::HashSet::new();

    for v in &cpu_frame.vertices {
        let n = vec3(v.normal.x, v.normal.y, v.normal.z);
        assert_approx(n.length(), 1.0, 1e-4);
        assert_approx(v.normal.w, MAT_METAL, 1e-6);
        if n.y > 0.99 {
            saw_pos_y = true;
        } else if n.y < -0.99 {
            saw_neg_y = true;
        } else if n.x > 0.99 {
            saw_pos_x = true;
        } else if n.x < -0.99 {
            saw_neg_x = true;
        }
        unique_cpu_colors.insert(v.color);
    }
    assert!(saw_pos_y && saw_neg_y && saw_pos_x && saw_neg_x);
    assert!(unique_cpu_colors.len() >= 3);

    for &[i0, i1, i2] in cpu_frame.indices.as_chunks::<3>().0 {
        let p0 = cpu_frame.vertices[i0 as usize].position;
        let p1 = cpu_frame.vertices[i1 as usize].position;
        let p2 = cpu_frame.vertices[i2 as usize].position;
        let geo_n = (p1 - p0).cross(p2 - p0).normalize();
        let stored_n = vec3(
            cpu_frame.vertices[i0 as usize].normal.x,
            cpu_frame.vertices[i0 as usize].normal.y,
            cpu_frame.vertices[i0 as usize].normal.z,
        );
        assert!(
            geo_n.dot(stored_n) > 0.999,
            "frame triangle winding must match outward normal: geo={:?}, stored={:?}",
            geo_n,
            stored_n
        );
    }

    let pose_edge = Card3DPose {
        pitch_rad: 0.0,
        yaw_rad: FRAC_PI_2,
        depth_thickness: 0.08,
        lift_z: 0.0,
    };
    let gpu_edge = build_card_frame_mesh(2.0, 1.0, 0.04, pose_edge, light_dir, view_dir, true);
    let mut saw_pos_z = false;
    let mut saw_neg_z = false;
    let mut unique_gpu_colors = std::collections::HashSet::new();
    for v in &gpu_edge.vertices {
        if v.normal.z > 0.99 {
            saw_pos_z = true;
        } else if v.normal.z < -0.99 {
            saw_neg_z = true;
        }
        unique_gpu_colors.insert(v.color);
    }
    assert!(saw_pos_z && saw_neg_z);
    assert_eq!(unique_gpu_colors.len(), 1);
}

#[test]
fn card_3d_pose_flip_and_hover_keep_all_eight_slab_corners_inside_ndc_and_depth_planes() {
    let sizes = [
        (1176.0_f32, 120.0_f32),
        (1176.0_f32, 350.0_f32),
        (776.0_f32, 350.0_f32),
        (1176.0_f32, 336.0_f32),
    ];
    let light_dir = vec3(0.3, 0.7, 0.65).normalize();

    let wide_pitch_yaw_pose = Card3DPose {
        pitch_rad: 0.05,
        yaw_rad: FRAC_PI_2,
        depth_thickness: 0.068,
        lift_z: 0.14,
    };
    let wide_front =
        build_textured_card_face_mesh(9.8, 1.0, 0.034, wide_pitch_yaw_pose, false, None);
    let max_wide_y = wide_front
        .vertices
        .iter()
        .map(|v| v.position.y.abs())
        .fold(0.0_f32, f32::max);
    assert!(
        max_wide_y <= 1.02,
        "pitch-before-yaw must prevent wide card vertical blowup at yaw=PI/2, got max |y|={max_wide_y:.4}"
    );

    for (w, h) in sizes {
        let (cam, half_w, half_h) = card_3d_camera(w, h);
        let vp = camera_view_proj(&cam);
        let view_dir = (cam.position - cam.target).normalize();

        for step in 0..=16 {
            let mut flip = PanelFlipTransition::new("allsvenskan");
            flip.update("serie-a", 0.0);
            if step > 0 && step < 16 {
                flip.update(
                    "serie-a",
                    PANEL_FLIP_DURATION_SECONDS * (step as f32 / 16.0),
                );
            }
            let pose = if step == 16 {
                Card3DPose {
                    pitch_rad: 0.0,
                    yaw_rad: PI,
                    depth_thickness: 0.068,
                    lift_z: 0.0,
                }
            } else {
                standings_card_3d_pose(1.5, Some(&flip), Some((1.0, 1.0)))
            };
            let half_z = pose.depth_thickness * 0.5;
            let front = build_textured_card_face_mesh(half_w, half_h, half_z, pose, false, None);
            let back = build_textured_card_face_mesh(half_w, half_h, half_z, pose, true, None);
            let frame =
                build_card_frame_mesh(half_w, half_h, half_z, pose, light_dir, view_dir, true);

            for (part, mesh) in [("front", &front), ("back", &back), ("frame", &frame)] {
                for v in &mesh.vertices {
                    let cam_depth = cam.position.z - v.position.z;
                    assert!(
                        cam_depth > cam.z_near && cam_depth < cam.z_far,
                        "{w}x{h} standings step={step} {part} clipped depth (cam_depth={cam_depth:.3}, z_near={:.3}, z_far={:.3})",
                        cam.z_near,
                        cam.z_far
                    );
                    let ndc = vp.project_point3(v.position);
                    assert!(
                        ndc.x.abs() <= 0.98 && ndc.y.abs() <= 0.98,
                        "{w}x{h} standings step={step} yaw={:.3} {part} clipped NDC: ({:.4}, {:.4})",
                        pose.yaw_rad,
                        ndc.x,
                        ndc.y
                    );
                }
            }
        }

        for expanded in [false, true] {
            for pointer in [
                None,
                Some((-1.0, -1.0)),
                Some((1.0, -1.0)),
                Some((1.0, 1.0)),
                Some((-1.0, 1.0)),
            ] {
                for time_s in [0.0_f32, 1.2, 2.7, 4.4] {
                    let pose = departures_card_3d_pose(time_s, 0, expanded, pointer);
                    let half_z = pose.depth_thickness * 0.5;
                    let front =
                        build_textured_card_face_mesh(half_w, half_h, half_z, pose, false, None);
                    let back =
                        build_textured_card_face_mesh(half_w, half_h, half_z, pose, true, None);

                    for (part, mesh) in [("front", &front), ("back", &back)] {
                        for v in &mesh.vertices {
                            let cam_depth = cam.position.z - v.position.z;
                            assert!(
                                cam_depth > cam.z_near && cam_depth < cam.z_far,
                                "{w}x{h} departures expanded={expanded} ptr={pointer:?} {part} clipped depth"
                            );
                            let ndc = vp.project_point3(v.position);
                            assert!(
                                ndc.x.abs() <= 0.98 && ndc.y.abs() <= 0.98,
                                "{w}x{h} departures expanded={expanded} ptr={pointer:?} {part} clipped NDC: ({:.4}, {:.4})",
                                ndc.x,
                                ndc.y
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn padded_card_viewport_pads_clamps_and_rejects_invalid_or_offscreen_cards() {
    assert_eq!(
        padded_card_viewport(100.0, 200.0, 400.0, 200.0, 1200.0, 800.0),
        Some((84.0, 176.0, 432.0, 248.0))
    );

    assert_eq!(
        padded_card_viewport(12.0, 96.0, 1176.0, 350.0, 1200.0, 800.0),
        Some((0.0, 60.0, 1200.0, 422.0))
    );

    assert_eq!(
        padded_card_viewport(0.0, 700.0, 300.0, 100.0, 1200.0, 800.0),
        Some((0.0, 684.0, 312.0, 116.0))
    );

    assert_eq!(
        padded_card_viewport(0.0, 0.0, 0.0, 100.0, 1200.0, 800.0),
        None
    );
    assert_eq!(
        padded_card_viewport(0.0, 0.0, 100.0, -5.0, 1200.0, 800.0),
        None
    );
    assert_eq!(
        padded_card_viewport(f32::NAN, 0.0, 100.0, 100.0, 1200.0, 800.0),
        None
    );
    assert_eq!(
        padded_card_viewport(1300.0, 100.0, 200.0, 100.0, 1200.0, 800.0),
        None
    );
}

#[test]
fn card_3d_camera_for_viewport_projects_resting_front_face_one_to_one_within_half_pixel() {
    let cases = [
        (
            12.0_f32, 96.0_f32, 1176.0_f32, 336.0_f32, 1200.0_f32, 1080.0_f32,
        ),
        (
            12.0_f32, 540.0_f32, 1176.0_f32, 120.0_f32, 1200.0_f32, 800.0_f32,
        ),
        (
            12.0_f32, 430.0_f32, 1176.0_f32, 350.0_f32, 1200.0_f32, 800.0_f32,
        ),
        (
            12.0_f32, 120.0_f32, 776.0_f32, 350.0_f32, 800.0_f32, 600.0_f32,
        ),
        (
            0.0_f32, 0.0_f32, 400.0_f32, 240.0_f32, 1200.0_f32, 800.0_f32,
        ),
        (
            820.0_f32, 580.0_f32, 380.0_f32, 220.0_f32, 1200.0_f32, 800.0_f32,
        ),
        (
            12.0_f32, 100.0_f32, 1176.0_f32, 680.0_f32, 1200.0_f32, 900.0_f32,
        ),
    ];

    for (card_x, card_y, card_w, card_h, screen_w, screen_h) in cases {
        let (vp_x, vp_y, vp_w, vp_h) =
            padded_card_viewport(card_x, card_y, card_w, card_h, screen_w, screen_h)
                .expect("valid padded viewport");
        let (cam, half_w, half_h) =
            card_3d_camera_for_viewport(card_x, card_y, card_w, card_h, vp_x, vp_y, vp_w, vp_h);
        let view_proj = camera_view_proj(&cam);

        for half_z in [0.0275_f32, 0.031_f32, 0.034_f32] {
            let rest_pose = Card3DPose {
                pitch_rad: 0.0,
                yaw_rad: 0.0,
                depth_thickness: half_z * 2.0,
                lift_z: 0.0,
            };
            let front =
                build_textured_card_face_mesh(half_w, half_h, half_z, rest_pose, false, None);
            let expected_screen = [
                (card_x, card_y),
                (card_x, card_y + card_h),
                (card_x + card_w, card_y + card_h),
                (card_x + card_w, card_y),
            ];
            for (v, (exp_x, exp_y)) in front.vertices.iter().zip(expected_screen) {
                let ndc = view_proj.project_point3(v.position);
                let screen_x = vp_x + (ndc.x + 1.0) * 0.5 * vp_w;
                let screen_y = vp_y + (1.0 - ndc.y) * 0.5 * vp_h;
                assert!(
                    (screen_x - exp_x).abs() < 0.5 && (screen_y - exp_y).abs() < 0.5,
                    "card ({card_x},{card_y},{card_w}x{card_h}) vp ({vp_x},{vp_y},{vp_w}x{vp_h}) half_z={half_z}: expected ({exp_x:.2},{exp_y:.2}), got ({screen_x:.2},{screen_y:.2})"
                );
            }

            let row_top_y = half_h;
            let row_bot_y = half_h - 48.0 * (2.0 / card_h);
            let ndc_top = view_proj.project_point3(vec3(0.0, row_top_y, half_z));
            let ndc_bot = view_proj.project_point3(vec3(0.0, row_bot_y, half_z));
            let row_px = ((1.0 - ndc_bot.y) - (1.0 - ndc_top.y)) * 0.5 * vp_h;
            assert!(
                (row_px - 48.0).abs() < 0.5,
                "48px row must project to 48.0px within 0.5px, got {row_px:.3}"
            );
        }
    }
}

#[test]
fn is_card_face_visible_culls_back_facing_quads_and_swaps_across_midpoint() {
    let cam_pos = vec3(0.0, 0.0, 60.0);
    let half_z = 0.034_f32;

    let front_pose = Card3DPose {
        pitch_rad: 0.0,
        yaw_rad: 0.0,
        depth_thickness: half_z * 2.0,
        lift_z: 0.0,
    };
    assert!(is_card_face_visible(front_pose, false, cam_pos, half_z));
    assert!(!is_card_face_visible(front_pose, true, cam_pos, half_z));

    let pre_mid = Card3DPose {
        yaw_rad: FRAC_PI_2 - 0.05,
        ..front_pose
    };
    assert!(is_card_face_visible(pre_mid, false, cam_pos, half_z));
    assert!(!is_card_face_visible(pre_mid, true, cam_pos, half_z));

    let post_mid = Card3DPose {
        yaw_rad: FRAC_PI_2 + 0.05,
        ..front_pose
    };
    assert!(!is_card_face_visible(post_mid, false, cam_pos, half_z));
    assert!(is_card_face_visible(post_mid, true, cam_pos, half_z));

    let back_pose = Card3DPose {
        yaw_rad: PI,
        ..front_pose
    };
    assert!(!is_card_face_visible(back_pose, false, cam_pos, half_z));
    assert!(is_card_face_visible(back_pose, true, cam_pos, half_z));

    assert!(!is_card_face_visible(front_pose, false, cam_pos, -0.01));
    assert!(!is_card_face_visible(
        front_pose,
        false,
        vec3(0.0, 0.0, f32::NAN),
        half_z
    ));
}

#[test]
fn panel_surface_key_variants_are_distinct_hashable_and_copy() {
    let mut map = std::collections::HashMap::new();
    let k1 = PanelSurfaceKey::Departures {
        site_id: 9324,
        index: 0,
    };
    let k1_copy = k1;
    let k2 = PanelSurfaceKey::Departures {
        site_id: 9324,
        index: 1,
    };
    let k3 = PanelSurfaceKey::Departures {
        site_id: 9325,
        index: 0,
    };
    let k4 = PanelSurfaceKey::StandingsFront;
    let k5 = PanelSurfaceKey::StandingsBack;

    assert_eq!(k1, k1_copy);
    for (idx, key) in [k1, k2, k3, k4, k5].into_iter().enumerate() {
        map.insert(key, idx);
    }
    assert_eq!(map.len(), 5);
    assert_eq!(map.get(&k1_copy), Some(&0));
    assert_eq!(map.get(&PanelSurfaceKey::StandingsFront), Some(&3));
    assert_eq!(map.get(&PanelSurfaceKey::StandingsBack), Some(&4));
}
