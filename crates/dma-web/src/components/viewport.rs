// Implements 5:3:1b, 6:2:1a, 6:2:1b, 6:2:1e, 6:2:1f, 6:3:1a, 6:3:2a, 8:1:1a, 8:1:2a, 13:7:5e

use crate::copy::{is_debug_mode, pretty_setting_name};
use dma_domain::{AvatarGesture, CameraMode};
use dma_proto::{AvatarFrameState, ShLightProbe};
use dma_render::{AvatarMeshData, GaussianCloud, HybridRenderer, RenderSceneAvatar, RenderSceneProp};
use js_sys::Reflect;
use leptos::html;
use leptos::prelude::*;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{HtmlCanvasElement, KeyboardEvent, MouseEvent, WheelEvent};

#[derive(Debug, Clone, PartialEq)]
pub struct ViewportAvatar {
    pub username: String,
    pub position: [f32; 3],
    pub yaw_rad: f32,
    pub gesture: Option<AvatarGesture>,
    pub is_speaking: bool,
    pub viseme_amplitude: f32,
    pub speech_bubble: Option<String>,
    pub tint_rgb: [f32; 3],
}

impl ViewportAvatar {
    #[must_use]
    pub fn from_frame(frame: &AvatarFrameState, index: usize) -> Self {
        let tint_rgb = if index == 0 {
            [0.58, 0.10, 0.14] // Tailored crimson-rose signature blazer (linear RGB)
        } else {
            [0.08, 0.20, 0.56] // Twilight sapphire signature blazer (linear RGB)
        };
        Self {
            username: frame.username.canonical_handle(),
            position: [
                frame.pose.position.x,
                frame.pose.position.y,
                frame.pose.position.z,
            ],
            yaw_rad: frame.pose.yaw_rad,
            gesture: frame.active_gesture,
            is_speaking: frame.is_speaking,
            viseme_amplitude: frame.viseme_amplitude,
            speech_bubble: frame.speech_bubble.clone(),
            tint_rgb,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpeechBubbleOverlay {
    pub username: String,
    pub text: String,
    pub x_pct: f32,
    pub y_pct: f32,
    pub is_speaking: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PropAnchorOverlay {
    pub id: String,
    pub label: String,
    pub x_pct: f32,
    pub y_pct: f32,
    pub active: bool,
}

#[derive(Default)]
struct CameraInputState {
    dragging: bool,
    last_x: f32,
    last_y: f32,
    pending_dx: f32,
    pending_dy: f32,
    pending_zoom: f32,
    keys_held: HashSet<String>,
}

fn detect_offscreen_support(canvas: &HtmlCanvasElement) -> (bool, bool) {
    let has_offscreen_ctor = web_sys::window()
        .map(|w| Reflect::has(&JsValue::from(w), &JsValue::from_str("OffscreenCanvas")).unwrap_or(false))
        .unwrap_or(false);
    let has_transfer = Reflect::has(
        &JsValue::from(canvas.clone()),
        &JsValue::from_str("transferControlToOffscreen"),
    )
    .unwrap_or(false);
    (has_offscreen_ctor, has_transfer)
}

fn parse_cloud_from_bytes(slug: &str, bytes: &[u8]) -> Option<GaussianCloud> {
    if bytes.starts_with(b"ply") {
        GaussianCloud::parse_ply(bytes).ok()
    } else if !bytes.is_empty() {
        GaussianCloud::parse_spz(bytes)
            .ok()
            .or_else(|| GaussianCloud::parse_ply(bytes).ok())
    } else {
        Some(GaussianCloud::synthetic_venue_fixture(slug))
    }
}

fn create_canvas_surface(
    instance: &wgpu::Instance,
    canvas: HtmlCanvasElement,
) -> Result<wgpu::Surface<'static>, String> {
    #[cfg(target_arch = "wasm32")]
    {
        instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(|err| err.to_string())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (instance, canvas);
        Err("Canvas surface is only supported on wasm32 targets".to_string())
    }
}

/// Interactive 3D Gaussian Splat + glTF Avatar viewport bridging `dma-render` (`wgpu` WebGPU/WebGL2)
/// with Leptos reactive signals and projected HTML/CSS speech bubble & prop affordance overlays.
#[component]
pub fn DateViewportCanvas(
    #[prop(into)] avatars: Signal<Vec<ViewportAvatar>>,
    camera_mode: RwSignal<CameraMode>,
    #[prop(into)] setting_slug: Signal<String>,
    #[prop(optional, into)] splat_bytes: Option<Signal<Option<Vec<u8>>>>,
    #[prop(optional, into)] light_probe: Option<Signal<Option<ShLightProbe>>>,
    #[prop(optional, into)] props: Option<Signal<Vec<RenderSceneProp>>>,
    #[prop(optional, into)] avatar_glb_urls: Option<Signal<[Option<String>; 2]>>,
    #[prop(optional)] canvas_ref_out: Option<NodeRef<html::Canvas>>,
) -> impl IntoView {
    let internal_ref: NodeRef<html::Canvas> = NodeRef::new();
    let canvas_ref = canvas_ref_out.unwrap_or(internal_ref);

    let renderer_status = RwSignal::new("Setting the scene…".to_string());
    let capability_badge = RwSignal::new("Detecting GPU / OffscreenCanvas...".to_string());
    let bubbles = RwSignal::new(Vec::<SpeechBubbleOverlay>::new());
    let prop_overlays = RwSignal::new(Vec::<PropAnchorOverlay>::new());
    let input_state = Rc::new(RefCell::new(CameraInputState::default()));
    let avatar_meshes: Rc<RefCell<[Option<AvatarMeshData>; 2]>> = Rc::new(RefCell::new([None, None]));
    let last_avatar_urls: Rc<RefCell<[Option<String>; 2]>> = Rc::new(RefCell::new([None, None]));

    let active_flag = RwSignal::new(true);
    on_cleanup(move || {
        active_flag.set(false);
    });

    if let Some(urls_sig) = avatar_glb_urls {
        let meshes_ref = Rc::clone(&avatar_meshes);
        let urls_ref = Rc::clone(&last_avatar_urls);
        Effect::new(move |_| {
            let urls = urls_sig.get();
            for idx in 0..2 {
                let desired = urls[idx]
                    .as_ref()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let changed = urls_ref.borrow()[idx] != desired;
                if !changed {
                    continue;
                }
                urls_ref.borrow_mut()[idx] = desired.clone();
                meshes_ref.borrow_mut()[idx] = None;
                if let Some(url) = desired {
                    let meshes_slot = Rc::clone(&meshes_ref);
                    let urls_slot = Rc::clone(&urls_ref);
                    wasm_bindgen_futures::spawn_local(async move {
                        if !active_flag.get_untracked() {
                            return;
                        }
                        if let Ok(bytes) = crate::api::fetch_binary_asset(&url).await {
                            if let Ok(mesh) = AvatarMeshData::from_glb_bytes(&bytes) {
                                if active_flag.get_untracked()
                                    && urls_slot.borrow()[idx].as_deref() == Some(url.as_str())
                                {
                                    meshes_slot.borrow_mut()[idx] = Some(mesh);
                                }
                            }
                        }
                    });
                }
            }
        });
    }

    // Mount wgpu surface + HybridRenderer + requestAnimationFrame loop once `<canvas>` is in DOM.
    let input_for_loop = Rc::clone(&input_state);
    let avatar_meshes_for_loop = Rc::clone(&avatar_meshes);
    Effect::new(move |_| {
        let Some(canvas) = canvas_ref.get() else {
            return;
        };
        let canvas_el: HtmlCanvasElement = canvas;
        let (offscreen_api, transfer_api) = detect_offscreen_support(&canvas_el);
        capability_badge.set(if offscreen_api && transfer_api {
            "OffscreenCanvas Ready • rAF 60Hz".to_string()
        } else {
            "Main-Thread rAF • WebGPU/WebGL2".to_string()
        });

        let input_for_frame = Rc::clone(&input_for_loop);
        let avatar_meshes_for_frame = Rc::clone(&avatar_meshes_for_loop);

        wasm_bindgen_futures::spawn_local(async move {
            let rect = canvas_el.get_bounding_client_rect();
            let dpr = web_sys::window()
                .map(|w| w.device_pixel_ratio())
                .unwrap_or(1.0)
                .clamp(1.0, 2.5);
            let width = ((rect.width().max(640.0)) * dpr) as u32;
            let height = ((rect.height().max(360.0)) * dpr) as u32;
            canvas_el.set_width(width);
            canvas_el.set_height(height);

            let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
                backends: wgpu::Backends::BROWSER_WEBGPU | wgpu::Backends::GL,
                ..Default::default()
            });

            let surface = match create_canvas_surface(&instance, canvas_el.clone()) {
                Ok(s) => s,
                Err(_err) => {
                    renderer_status.set(
                        "Couldn't open the 3D view on this browser, so you're seeing the live chat instead."
                            .to_string(),
                    );
                    return;
                }
            };

            let mut renderer =
                match HybridRenderer::new_with_surface(&instance, surface, width, height) {
                    Ok(r) => r,
                    Err(_err) => {
                        renderer_status.set("3D view couldn't start here — follow along in the chat!".to_string());
                        return;
                    }
                };

            let initial_slug = setting_slug.get_untracked();
            let initial_cloud = GaussianCloud::synthetic_venue_fixture(&initial_slug);
            renderer.set_splat_cloud(initial_cloud);
            renderer.set_light_probe(
                light_probe
                    .and_then(|sig| sig.get_untracked())
                    .unwrap_or_else(|| GaussianCloud::venue_light_probe(&initial_slug)),
            );
            let initial_props = props
                .map(|sig| sig.get_untracked())
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| RenderSceneProp::venue_props(&initial_slug));
            renderer.set_scene_props(initial_props.clone());
            renderer.set_camera_mode(camera_mode.get_untracked());
            renderer_status.set(pretty_setting_name(&initial_slug));

            let renderer_cell = Rc::new(RefCell::new(renderer));
            let last_slug = Rc::new(RefCell::new(initial_slug));
            let last_splat_len = Rc::new(RefCell::new(0usize));
            let last_props = Rc::new(RefCell::new(initial_props));
            let start_ms = web_sys::window()
                .and_then(|w| w.performance())
                .map(|p| p.now())
                .unwrap_or(0.0);
            let prev_ms = Rc::new(RefCell::new(start_ms));

            let raf_handle: Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>> =
                Rc::new(RefCell::new(None));
            let raf_handle_inner = Rc::clone(&raf_handle);

            let closure = Closure::wrap(Box::new(move |now_ms: f64| {
                if !active_flag.get_untracked() {
                    raf_handle_inner.borrow_mut().take();
                    return;
                }

                let dt_secs = {
                    let mut prev = prev_ms.borrow_mut();
                    let dt = ((now_ms - *prev) / 1000.0).clamp(0.001, 0.1) as f32;
                    *prev = now_ms;
                    dt
                };
                let time_secs = ((now_ms - start_ms) / 1000.0).max(0.0) as f32;

                let mut rend = renderer_cell.borrow_mut();

                // Resize surface if canvas layout changed
                let rect = canvas_el.get_bounding_client_rect();
                let dpr = web_sys::window()
                    .map(|w| w.device_pixel_ratio())
                    .unwrap_or(1.0)
                    .clamp(1.0, 2.5);
                let target_w = ((rect.width().max(320.0)) * dpr) as u32;
                let target_h = ((rect.height().max(240.0)) * dpr) as u32;
                if target_w != canvas_el.width() || target_h != canvas_el.height() {
                    canvas_el.set_width(target_w);
                    canvas_el.set_height(target_h);
                    rend.resize(target_w, target_h);
                }

                // Sync setting / splat updates
                let slug = setting_slug.get_untracked();
                if *last_slug.borrow() != slug {
                    *last_slug.borrow_mut() = slug.clone();
                    rend.set_splat_cloud(GaussianCloud::synthetic_venue_fixture(&slug));
                    if light_probe.and_then(|sig| sig.get_untracked()).is_none() {
                        rend.set_light_probe(GaussianCloud::venue_light_probe(&slug));
                    }
                    if props.map(|sig| sig.get_untracked()).is_none_or(|p| p.is_empty()) {
                        let vp = RenderSceneProp::venue_props(&slug);
                        *last_props.borrow_mut() = vp.clone();
                        rend.set_scene_props(vp);
                    }
                    renderer_status.set(pretty_setting_name(&slug));
                }
                if let Some(bytes_sig) = splat_bytes {
                    if let Some(bytes) = bytes_sig.get_untracked() {
                        if bytes.len() != *last_splat_len.borrow() {
                            *last_splat_len.borrow_mut() = bytes.len();
                            if let Some(cloud) = parse_cloud_from_bytes(&slug, &bytes) {
                                rend.set_splat_cloud(cloud);
                            }
                        }
                    }
                }
                if let Some(probe_sig) = light_probe {
                    if let Some(probe) = probe_sig.get_untracked() {
                        rend.set_light_probe(probe);
                    }
                }
                if let Some(props_sig) = props {
                    let current_props = props_sig.get_untracked();
                    if *last_props.borrow() != current_props {
                        *last_props.borrow_mut() = current_props.clone();
                        rend.set_scene_props(current_props);
                    }
                }

                // Sync camera mode + keyboard/mouse controls
                let mode = camera_mode.get_untracked();
                rend.set_camera_mode(mode);

                {
                    let mut input = input_for_frame.borrow_mut();
                    let rig = rend.camera_rig_mut();
                    if input.pending_dx.abs() > 0.001 || input.pending_dy.abs() > 0.001 {
                        rig.orbit(-input.pending_dx * 0.006, -input.pending_dy * 0.006);
                        input.pending_dx = 0.0;
                        input.pending_dy = 0.0;
                    }
                    if input.pending_zoom.abs() > 0.001 {
                        rig.zoom(-input.pending_zoom * 0.004);
                        input.pending_zoom = 0.0;
                    }
                    if mode == CameraMode::FreeFly {
                        let mut fwd = 0.0_f32;
                        let mut strafe = 0.0_f32;
                        let mut vert = 0.0_f32;
                        if input.keys_held.contains("KeyW") || input.keys_held.contains("ArrowUp") {
                            fwd += 1.0;
                        }
                        if input.keys_held.contains("KeyS") || input.keys_held.contains("ArrowDown") {
                            fwd -= 1.0;
                        }
                        if input.keys_held.contains("KeyD") || input.keys_held.contains("ArrowRight") {
                            strafe += 1.0;
                        }
                        if input.keys_held.contains("KeyA") || input.keys_held.contains("ArrowLeft") {
                            strafe -= 1.0;
                        }
                        if input.keys_held.contains("KeyE") {
                            vert += 1.0;
                        }
                        if input.keys_held.contains("KeyQ") {
                            vert -= 1.0;
                        }
                        rig.set_fly_input(fwd, strafe, vert);
                    }
                }

                let current_avatars = avatars.get_untracked();
                let loaded_meshes = avatar_meshes_for_frame.borrow();
                let to_render_avatar = |idx: usize, fallback_x: f32| -> RenderSceneAvatar {
                    let mesh_override = loaded_meshes[idx].clone();
                    match current_avatars.get(idx) {
                        None => RenderSceneAvatar {
                            position: [fallback_x, 0.0, 0.12],
                            yaw_rad: if idx == 0 { 0.85 } else { -0.85 },
                            gesture: Some(AvatarGesture::Smile),
                            is_speaking: false,
                            viseme_amplitude: 0.0,
                            tint_rgb: if idx == 0 {
                                [0.58, 0.10, 0.14]
                            } else {
                                [0.08, 0.20, 0.56]
                            },
                            mesh_override,
                        },
                        Some(a) => RenderSceneAvatar {
                            position: a.position,
                            yaw_rad: a.yaw_rad,
                            gesture: a.gesture,
                            is_speaking: a.is_speaking,
                            viseme_amplitude: a.viseme_amplitude,
                            tint_rgb: a.tint_rgb,
                            mesh_override,
                        },
                    }
                };
                let scene_avatars: [RenderSceneAvatar; 2] =
                    [to_render_avatar(0, -1.2), to_render_avatar(1, 1.2)];
                drop(loaded_meshes);

                if let Ok(projected) = rend.render_surface(&scene_avatars, dt_secs, time_secs) {
                    let mut next_bubbles = Vec::new();
                    for (avatar, anchor) in current_avatars.iter().zip(projected.iter()) {
                        if let Some(text) = &avatar.speech_bubble {
                            if !text.trim().is_empty()
                                && (0.0..=1.0).contains(&anchor[0])
                                && (0.0..=1.0).contains(&anchor[1])
                            {
                                next_bubbles.push(SpeechBubbleOverlay {
                                    username: avatar.username.clone(),
                                    text: text.clone(),
                                    x_pct: anchor[0] * 100.0,
                                    y_pct: anchor[1] * 100.0,
                                    is_speaking: avatar.is_speaking,
                                });
                            }
                        }
                    }
                    if bubbles.get_untracked() != next_bubbles {
                        bubbles.set(next_bubbles);
                    }

                    let props_snapshot = last_props.borrow();
                    let next_prop_overlays: Vec<PropAnchorOverlay> = rend
                        .project_prop_anchors()
                        .into_iter()
                        .filter(|(_, label, uv)| {
                            !label.trim().is_empty()
                                && (0.0..=1.0).contains(&uv[0])
                                && (0.0..=1.0).contains(&uv[1])
                        })
                        .map(|(id, label, uv)| {
                            let active = props_snapshot
                                .iter()
                                .find(|p| p.id == id)
                                .is_some_and(|p| p.active);
                            PropAnchorOverlay {
                                id,
                                label,
                                x_pct: uv[0] * 100.0,
                                y_pct: uv[1] * 100.0,
                                active,
                            }
                        })
                        .collect();
                    if prop_overlays.get_untracked() != next_prop_overlays {
                        prop_overlays.set(next_prop_overlays);
                    }
                }

                if let Some(window) = web_sys::window() {
                    if let Some(cb) = raf_handle_inner.borrow().as_ref() {
                        let _ = window.request_animation_frame(cb.as_ref().unchecked_ref());
                    }
                }
            }) as Box<dyn FnMut(f64)>);

            *raf_handle.borrow_mut() = Some(closure);
            if let Some(window) = web_sys::window() {
                if let Some(cb) = raf_handle.borrow().as_ref() {
                    let _ = window.request_animation_frame(cb.as_ref().unchecked_ref());
                }
            }
        });
    });

    let input_down = Rc::clone(&input_state);
    let input_move = Rc::clone(&input_state);
    let input_up = Rc::clone(&input_state);
    let input_leave = Rc::clone(&input_state);
    let input_wheel = Rc::clone(&input_state);
    let input_keydown = Rc::clone(&input_state);
    let input_keyup = Rc::clone(&input_state);

    view! {
        <div class="viewport-shell">
            <canvas
                node_ref=canvas_ref
                class="viewport-canvas"
                tabindex="0"
                on:mousedown=move |ev: MouseEvent| {
                    let mut st = input_down.borrow_mut();
                    st.dragging = true;
                    st.last_x = ev.client_x() as f32;
                    st.last_y = ev.client_y() as f32;
                }
                on:mousemove=move |ev: MouseEvent| {
                    let mut st = input_move.borrow_mut();
                    if st.dragging {
                        let x = ev.client_x() as f32;
                        let y = ev.client_y() as f32;
                        st.pending_dx += x - st.last_x;
                        st.pending_dy += y - st.last_y;
                        st.last_x = x;
                        st.last_y = y;
                    }
                }
                on:mouseup=move |_ev: MouseEvent| {
                    input_up.borrow_mut().dragging = false;
                }
                on:mouseleave=move |_ev: MouseEvent| {
                    input_leave.borrow_mut().dragging = false;
                }
                on:wheel=move |ev: WheelEvent| {
                    ev.prevent_default();
                    input_wheel.borrow_mut().pending_zoom += ev.delta_y() as f32;
                }
                on:keydown=move |ev: KeyboardEvent| {
                    input_keydown.borrow_mut().keys_held.insert(ev.code());
                }
                on:keyup=move |ev: KeyboardEvent| {
                    input_keyup.borrow_mut().keys_held.remove(&ev.code());
                }
            />

            <div class="speech-bubble-layer">
                <For
                    each=move || prop_overlays.get()
                    key=|p| format!("{}:{:.1}:{:.1}:{}", p.id, p.x_pct, p.y_pct, p.active)
                    children=move |prop| {
                        let style = if prop.active {
                            format!(
                                "position: absolute; left: {:.2}%; top: {:.2}%; transform: translate(-50%, -100%); font-size: 0.72rem; padding: 0.24rem 0.62rem; border-color: rgba(240, 184, 117, 0.88); box-shadow: 0 0 14px rgba(240, 184, 117, 0.36); color: var(--accent-gold);",
                                prop.x_pct, prop.y_pct
                            )
                        } else {
                            format!(
                                "position: absolute; left: {:.2}%; top: {:.2}%; transform: translate(-50%, -100%); font-size: 0.72rem; padding: 0.24rem 0.62rem;",
                                prop.x_pct, prop.y_pct
                            )
                        };
                        view! {
                            <div class="glass-chip" style=style>
                                <span>{prop.label}</span>
                            </div>
                        }
                    }
                />
                <For
                    each=move || bubbles.get()
                    key=|b| format!("{}:{}:{:.1}:{:.1}", b.username, b.text, b.x_pct, b.y_pct)
                    children=move |bubble| {
                        let style = format!("left: {:.2}%; top: {:.2}%;", bubble.x_pct, bubble.y_pct);
                        view! {
                            <div class="speech-bubble-anchor" style=style>
                                <span class="speech-bubble-speaker">{bubble.username}</span>
                                <span>{bubble.text}</span>
                            </div>
                        }
                    }
                />
            </div>

            <div class="viewport-hud-top">
                <span class="glass-chip">{move || renderer_status.get()}</span>
                {is_debug_mode().then(|| view! { <span class="glass-chip mono">{move || capability_badge.get()}</span> })}
            </div>

            <div class="viewport-hud-bottom">
                <div class="glass-chip">
                    <span>"Drag to look around • Scroll to zoom • WASD in Free Roam"</span>
                </div>
            </div>
        </div>
    }
}
