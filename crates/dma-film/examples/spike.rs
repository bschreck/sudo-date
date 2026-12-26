//! Implements 13:14:9a: the speed spike behind the date film renderer's design (13:14).
//!
//! One frame is what the design's compositor does per frame, on made-up art: a 2560x1440 working canvas (the
//! 1280x720 picture at 2x), a background plate, and two seated figures, each one quad whose fragment (GPU) or pixel
//! loop (CPU) bends the figure from its table line (5:4:21k's lean and breath), swaps a mouth cell from an atlas
//! by the frame's "audio", and tints it from a baked rim field (band and outward normal); then a 2x box downsample
//! to 1280x720 and the frame goes down a pipe to ffmpeg. The same picture is drawn two ways so the two can be
//! compared: `--backend gpu` (wgpu: Metal here, Vulkan on a cloud GPU) and `--backend cpu` (plain Rust, threads
//! over rows, drawing only the figures' boxes over an already downsampled plate).
//!
//! Run: cargo run --release -p dma-film --example spike -- --backend gpu|cpu [--frames N] [--threads T]
//!      [--encode none|x264|vt] [--no-readback] [--out FILE]

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Instant;

const W: usize = 1280;
const H: usize = 720;
const SS: usize = 2;
const CW: usize = W * SS;
const CH: usize = H * SS;
const FW: usize = 1024; // a figure's drawing
const FH: usize = 1280;
const BAND_Y: f32 = 1160.0; // the table line on the 2x canvas
const TABLE_Y: f32 = 1100.0; // the table line in the drawing
const MOUTH: [f32; 4] = [448.0, 400.0, 128.0, 64.0]; // x, y, w, h in the drawing
const CELLS: usize = 5;
const CELL_W: usize = 128;
const CELL_H: usize = 64;
const LIGHT: [f32; 2] = [1280.0, 940.0];
const RIM_RGB: [f32; 3] = [1.0, 0.69, 0.41];
const RIM_STRENGTH: f32 = 0.32;
const MARGIN: f32 = 32.0;
const REACH: f32 = 60.0;
const CHEST: f32 = 220.0;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Fig {
    bx: [f32; 4],    // the figure's box on the canvas
    place: [f32; 4], // tx, ty, scale, band y
    bend: [f32; 4],  // tan(lean), lift, flip, mouth cell
    mouth: [f32; 4],
    light: [f32; 4], // x, y, strength
    rim: [f32; 4],
    tex: [f32; 4], // drawing w, h, canvas w, h
}

fn fig(slot: usize, f: usize) -> Fig {
    let t = f as f32 / 30.0;
    let tx = if slot == 0 { 200.0 } else { 1336.0 };
    let ph = slot as f32 * 1.9;
    let lean = (1.6 * (0.7 * t + ph).sin()).to_radians().tan() * if slot == 0 { 1.0 } else { -1.0 };
    let lift = 0.0033 * (std::f32::consts::TAU * (0.215 + 0.047 * slot as f32) * t + ph).sin();
    let speaking = ((f / 120) % 2) == slot;
    let h = ((f / 2) as u32)
        .wrapping_mul(2654435761)
        .wrapping_add(slot as u32 * 97)
        >> 7;
    let cell = if speaking {
        1 + (h as usize % (CELLS - 1))
    } else {
        0
    };
    Fig {
        bx: [tx - MARGIN, 0.0, tx + FW as f32 + MARGIN, CH as f32],
        place: [tx, BAND_Y - TABLE_Y, 1.0, BAND_Y],
        bend: [lean, lift, slot as f32, cell as f32],
        mouth: MOUTH,
        light: [LIGHT[0], LIGHT[1], RIM_STRENGTH, 0.0],
        rim: [RIM_RGB[0], RIM_RGB[1], RIM_RGB[2], 0.0],
        tex: [FW as f32, FH as f32, CW as f32, CH as f32],
    }
}

// ---------------------------------------------------------------- made-up art

fn sdf(x: f32, y: f32) -> f32 {
    let head = ((x - 512.0).powi(2) + (y - 330.0).powi(2)).sqrt() - 230.0;
    let (ex, ey) = ((x - 512.0) / 330.0, (y - 900.0) / 420.0);
    let torso = ((ex * ex + ey * ey).sqrt() - 1.0) * 330.0;
    head.min(torso).max(y - TABLE_Y)
}

struct Art {
    bg: Vec<u8>,        // canvas size, opaque
    bg_small: Vec<u8>,  // the plate already at 1280x720 (CPU path)
    body: [Vec<u8>; 2], // premultiplied
    rim: Vec<u8>,       // band, normal x, normal y
    mouths: Vec<u8>,    // CELLS cells side by side, premultiplied
}

fn art() -> Art {
    let mut bg = vec![0u8; CW * CH * 4];
    for y in 0..CH {
        for x in 0..CW {
            let (u, v) = (x as f32 / CW as f32, y as f32 / CH as f32);
            let shelf = if ((x / 96) + (y / 160)) % 2 == 0 {
                18.0
            } else {
                0.0
            };
            let table = if (y as f32) > BAND_Y { 60.0 } else { 0.0 };
            let i = (y * CW + x) * 4;
            bg[i] = (70.0 + 90.0 * v + shelf + table) as u8;
            bg[i + 1] = (48.0 + 60.0 * u + shelf * 0.6 + table * 0.6) as u8;
            bg[i + 2] = (60.0 + 40.0 * (1.0 - v) + table * 0.3) as u8;
            bg[i + 3] = 255;
        }
    }
    let mut bg_small = vec![0u8; W * H * 4];
    for y in 0..H {
        for x in 0..W {
            for c in 0..4 {
                let s: u32 = (0..4)
                    .map(|k| bg[((y * 2 + k / 2) * CW + x * 2 + k % 2) * 4 + c] as u32)
                    .sum();
                bg_small[(y * W + x) * 4 + c] = ((s + 2) / 4) as u8;
            }
        }
    }
    let mut rim = vec![0u8; FW * FH * 4];
    let mut body = [vec![0u8; FW * FH * 4], vec![0u8; FW * FH * 4]];
    for y in 0..FH {
        for x in 0..FW {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = sdf(fx, fy);
            let a = (0.5 - d).clamp(0.0, 1.0);
            let i = (y * FW + x) * 4;
            let inner = -d;
            let band = if inner > 4.0 {
                (1.0 - (inner - 5.0) / 9.0).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (gx, gy) = (
                sdf(fx + 1.0, fy) - sdf(fx - 1.0, fy),
                sdf(fx, fy + 1.0) - sdf(fx, fy - 1.0),
            );
            let n = (gx * gx + gy * gy).sqrt().max(1e-6);
            rim[i] = (band * 255.0) as u8;
            rim[i + 1] = ((gx / n * 0.5 + 0.5) * 255.0) as u8;
            rim[i + 2] = ((gy / n * 0.5 + 0.5) * 255.0) as u8;
            rim[i + 3] = 255;
            for (s, b) in body.iter_mut().enumerate() {
                let fill = if s == 0 {
                    [214.0, 120.0, 96.0]
                } else {
                    [92.0, 132.0, 190.0]
                };
                let shade = if fx + fy * 0.6 < 900.0 { 1.0 } else { 0.82 };
                let ink = d > -10.0;
                for c in 0..3 {
                    let v = if ink { 38.0 } else { fill[c] * shade };
                    b[i + c] = (v * a) as u8;
                }
                b[i + 3] = (a * 255.0) as u8;
            }
        }
    }
    let mut mouths = vec![0u8; CELLS * CELL_W * CELL_H * 4];
    for cell in 0..CELLS {
        let (rx, ry) = [
            (46.0, 3.0),
            (30.0, 10.0),
            (50.0, 22.0),
            (20.0, 24.0),
            (40.0, 15.0),
        ][cell];
        for y in 0..CELL_H {
            for x in 0..CELL_W {
                let (ex, ey) = ((x as f32 - 64.0) / rx, (y as f32 - 32.0) / ry);
                let d: f32 = ((ex * ex + ey * ey).sqrt() - 1.0) * ry;
                let a = (0.5 - d).clamp(0.0, 1.0);
                let i = (y * CELLS * CELL_W + cell * CELL_W + x) * 4;
                let col = if d > -3.0 {
                    [38.0, 36.0, 38.0]
                } else {
                    [96.0, 40.0, 42.0]
                };
                for c in 0..3 {
                    mouths[i + c] = (col[c] * a) as u8;
                }
                mouths[i + 3] = (a * 255.0) as u8;
            }
        }
    }
    Art {
        bg,
        bg_small,
        body,
        rim,
        mouths,
    }
}

// ---------------------------------------------------------------- CPU

#[inline(always)]
fn bilinear(tex: &[u8], w: usize, h: usize, stride: usize, x0: usize, x: f32, y: f32) -> [f32; 4] {
    // texel centres at +0.5, clamped at the edges, like a clamping linear sampler
    let (fx, fy) = (
        (x - 0.5).clamp(0.0, w as f32 - 1.0),
        (y - 0.5).clamp(0.0, h as f32 - 1.0),
    );
    let (ix, iy) = (fx as usize, fy as usize);
    let (ax, ay) = (fx - ix as f32, fy - iy as f32);
    let (ix1, iy1) = ((ix + 1).min(w - 1), (iy + 1).min(h - 1));
    let p = |xx: usize, yy: usize| -> &[u8] {
        let i = (yy * stride + x0 + xx) * 4;
        &tex[i..i + 4]
    };
    let (a, b, c, d) = (p(ix, iy), p(ix1, iy), p(ix, iy1), p(ix1, iy1));
    let mut o = [0f32; 4];
    for k in 0..4 {
        let top = a[k] as f32 + (b[k] as f32 - a[k] as f32) * ax;
        let bot = c[k] as f32 + (d[k] as f32 - c[k] as f32) * ax;
        o[k] = (top + (bot - top) * ay) * (1.0 / 255.0);
    }
    o
}

/// The figure's premultiplied colour at canvas point `p`: the same arithmetic as the fragment shader below.
#[inline(always)]
fn shade(art: &Art, slot: usize, u: &Fig, px: f32, py: f32, g: f32, b: f32) -> [f32; 4] {
    let s = u.place[2];
    let mut sx = (px - u.place[0]) / s - u.bend[0] * g * SS as f32 / s;
    let sy = (py - u.place[1]) / s + u.bend[1] * b * SS as f32 / s;
    let flip = u.bend[2] > 0.5;
    if flip {
        sx = FW as f32 - sx;
    }
    if sx < 0.0 || sy < 0.0 || sx >= FW as f32 || sy >= FH as f32 {
        return [0.0; 4];
    }
    let mut c = bilinear(&art.body[slot], FW, FH, FW, 0, sx, sy);
    if c[3] <= 0.0 {
        return c;
    }
    let (mx, my) = (sx - u.mouth[0], sy - u.mouth[1]);
    if mx >= 0.0 && my >= 0.0 && mx < u.mouth[2] && my < u.mouth[3] {
        let m = bilinear(
            &art.mouths,
            CELL_W,
            CELL_H,
            CELLS * CELL_W,
            u.bend[3] as usize * CELL_W,
            mx,
            my,
        );
        for k in 0..4 {
            c[k] = m[k] + c[k] * (1.0 - m[3]);
        }
    }
    let r = bilinear(&art.rim, FW, FH, FW, 0, sx, sy);
    if r[0] > 0.0 {
        let mut nx = r[1] * 2.0 - 1.0;
        let ny = r[2] * 2.0 - 1.0;
        if flip {
            nx = -nx;
        }
        let (lx, ly) = (u.light[0] - px, u.light[1] - py);
        let ll = (lx * lx + ly * ly).sqrt().max(1e-3);
        let k = r[0] * ((nx * lx + ny * ly) / ll).clamp(0.0, 1.0) * u.light[2];
        for i in 0..3 {
            c[i] = c[i] * (1.0 - k) + u.rim[i] * k * c[3];
        }
    }
    c
}

fn cpu_frame(art: &Art, f: usize, out: &mut [u8], threads: usize) {
    out.copy_from_slice(&art.bg_small);
    let figs = [fig(0, f), fig(1, f)];
    let rows = H.div_ceil(threads);
    std::thread::scope(|sc| {
        for (ti, chunk) in out.chunks_mut(rows * W * 4).enumerate() {
            let figs = &figs;
            sc.spawn(move || {
                let y0 = ti * rows;
                for (dy, row) in chunk.chunks_mut(W * 4).enumerate() {
                    let oy = y0 + dy;
                    // how far a point this high above the table line follows a lean and a breath (5:4:21k)
                    let mut gb = [[0f32; 2]; 2];
                    for (k, v) in gb.iter_mut().enumerate() {
                        let h = ((BAND_Y - (oy * 2 + k) as f32 - 0.5) / SS as f32).max(0.0);
                        let g = h - REACH * (h / REACH).tanh();
                        *v = [g, CHEST * (g / CHEST).tanh()];
                    }
                    for (slot, u) in figs.iter().enumerate() {
                        let (x0, x1) = (
                            (u.bx[0] as usize) / 2,
                            (u.bx[2] as usize).div_ceil(2).min(W),
                        );
                        for ox in x0..x1 {
                            let mut acc = [0f32; 3];
                            let mut any = false;
                            for k in 0..4 {
                                let (cx, cy) = (ox * 2 + k % 2, oy * 2 + k / 2);
                                let c = shade(
                                    art,
                                    slot,
                                    u,
                                    cx as f32 + 0.5,
                                    cy as f32 + 0.5,
                                    gb[k / 2][0],
                                    gb[k / 2][1],
                                );
                                let bi = (cy * CW + cx) * 4;
                                any |= c[3] > 0.0;
                                for i in 0..3 {
                                    acc[i] +=
                                        c[i] + art.bg[bi + i] as f32 * (1.0 / 255.0) * (1.0 - c[3]);
                                }
                            }
                            if any {
                                for i in 0..3 {
                                    row[ox * 4 + i] = (acc[i] * 0.25 * 255.0 + 0.5) as u8;
                                }
                            }
                        }
                    }
                }
            });
        }
    });
}

// ---------------------------------------------------------------- GPU

const SHADER: &str = r#"
struct Fig { bx: vec4f, place: vec4f, bend: vec4f, mouth: vec4f, light: vec4f, rim: vec4f, tex: vec4f }
@group(0) @binding(0) var<uniform> u: Fig;
@group(0) @binding(1) var body: texture_2d<f32>;
@group(0) @binding(2) var rimf: texture_2d<f32>;
@group(0) @binding(3) var mouths: texture_2d<f32>;
@group(0) @binding(4) var smp: sampler;

@vertex fn vs_fig(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let c = vec2f(f32((i << 1u) & 2u) * 0.5, f32(i & 2u) * 0.5);
    var q = array<vec2f, 6>(vec2f(0, 0), vec2f(1, 0), vec2f(0, 1), vec2f(0, 1), vec2f(1, 0), vec2f(1, 1));
    let p = mix(u.bx.xy, u.bx.zw, q[i]) + c * 0.0;
    return vec4f(p.x / u.tex.z * 2.0 - 1.0, 1.0 - p.y / u.tex.w * 2.0, 0.0, 1.0);
}

@fragment fn fs_fig(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let p = pos.xy;
    let s = u.place.z;
    let h = max((u.place.w - p.y) / 2.0, 0.0);
    let g = h - 60.0 * tanh(h / 60.0);
    let b = 220.0 * tanh(g / 220.0);
    var src = vec2f((p.x - u.place.x) / s - u.bend.x * g * 2.0 / s, (p.y - u.place.y) / s + u.bend.y * b * 2.0 / s);
    let flip = u.bend.z > 0.5;
    if (flip) { src.x = u.tex.x - src.x; }
    if (src.x < 0.0 || src.y < 0.0 || src.x >= u.tex.x || src.y >= u.tex.y) { discard; }
    let uv = src / u.tex.xy;
    var c = textureSampleLevel(body, smp, uv, 0.0);
    if (c.a <= 0.0) { discard; }
    let m = src - u.mouth.xy;
    if (m.x >= 0.0 && m.y >= 0.0 && m.x < u.mouth.z && m.y < u.mouth.w) {
        // half a texel in from the cell's sides, so a neighbouring cell never bleeds in
        let mx = clamp(m.x, 0.5, u.mouth.z - 0.5);
        let muv = vec2f((u.bend.w * u.mouth.z + mx) / (5.0 * u.mouth.z), m.y / u.mouth.w);
        let mc = textureSampleLevel(mouths, smp, muv, 0.0);
        c = mc + c * (1.0 - mc.a);
    }
    let r = textureSampleLevel(rimf, smp, uv, 0.0);
    if (r.r > 0.0) {
        var n = r.gb * 2.0 - 1.0;
        if (flip) { n.x = -n.x; }
        let l = u.light.xy - p;
        let k = r.r * clamp(dot(n, l) / max(length(l), 0.001), 0.0, 1.0) * u.light.z;
        c = vec4f(c.rgb * (1.0 - k) + u.rim.rgb * k * c.a, c.a);
    }
    return c;
}

@group(0) @binding(0) var canvas: texture_2d<f32>;
@group(0) @binding(1) var csmp: sampler;
@vertex fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs_down(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    // the centre of each 2x2 block of the canvas: a linear sampler there is the block's mean
    return textureSampleLevel(canvas, csmp, pos.xy / vec2f(1280.0, 720.0), 0.0);
}
"#;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    bg: wgpu::Texture,
    canvas: wgpu::Texture,
    canvas_view: wgpu::TextureView,
    out: wgpu::Texture,
    out_view: wgpu::TextureView,
    fig_pipe: wgpu::RenderPipeline,
    down_pipe: wgpu::RenderPipeline,
    fig_bind: [wgpu::BindGroup; 2],
    fig_buf: [wgpu::Buffer; 2],
    down_bind: wgpu::BindGroup,
    read: wgpu::Buffer,
    name: String,
}

fn tex(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    w: usize,
    h: usize,
    data: Option<&[u8]>,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    let size = wgpu::Extent3d {
        width: w as u32,
        height: h as u32,
        depth_or_array_layers: 1,
    };
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: usage | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    if let Some(d) = data {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &t,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            d,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w as u32 * 4),
                rows_per_image: Some(h as u32),
            },
            size,
        );
    }
    t
}

fn gpu(art: &Art) -> anyhow::Result<Gpu> {
    use wgpu::TextureUsages as U;
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
    }))
    .ok_or_else(|| anyhow::anyhow!("no GPU adapter"))?;
    let info = adapter.get_info();
    let (device, queue) = pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: None,
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::Performance,
        },
        None,
    ))?;
    let v = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
    let bg = tex(&device, &queue, CW, CH, Some(&art.bg), U::COPY_SRC);
    let canvas = tex(
        &device,
        &queue,
        CW,
        CH,
        None,
        U::RENDER_ATTACHMENT | U::TEXTURE_BINDING,
    );
    let out = tex(
        &device,
        &queue,
        W,
        H,
        None,
        U::RENDER_ATTACHMENT | U::COPY_SRC,
    );
    let bodies = [
        tex(
            &device,
            &queue,
            FW,
            FH,
            Some(&art.body[0]),
            U::TEXTURE_BINDING,
        ),
        tex(
            &device,
            &queue,
            FW,
            FH,
            Some(&art.body[1]),
            U::TEXTURE_BINDING,
        ),
    ];
    let rim = tex(&device, &queue, FW, FH, Some(&art.rim), U::TEXTURE_BINDING);
    let mouths = tex(
        &device,
        &queue,
        CELLS * CELL_W,
        CELL_H,
        Some(&art.mouths),
        U::TEXTURE_BINDING,
    );
    let smp = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let pipe = |vs: &str, fs: &str, blend: Option<wgpu::BlendState>| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some(vs),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(fs),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        })
    };
    let fig_pipe = pipe(
        "vs_fig",
        "fs_fig",
        Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
    );
    let down_pipe = pipe("vs_full", "fs_down", None);
    let fig_buf = [0, 1].map(|_| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: std::mem::size_of::<Fig>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    });
    let (rim_v, mouth_v) = (v(&rim), v(&mouths));
    let fig_bind = [0, 1].map(|s| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &fig_pipe.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: fig_buf[s].as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&v(&bodies[s])),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&rim_v),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&mouth_v),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&smp),
                },
            ],
        })
    });
    let canvas_view = v(&canvas);
    let down_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &down_pipe.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&canvas_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&smp),
            },
        ],
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (W * H * 4) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let out_view = v(&out);
    Ok(Gpu {
        device,
        queue,
        bg,
        canvas,
        canvas_view,
        out,
        out_view,
        fig_pipe,
        down_pipe,
        fig_bind,
        fig_buf,
        down_bind,
        read,
        name: format!("{} ({:?})", info.name, info.backend),
    })
}

fn gpu_frame(g: &Gpu, f: usize, out: Option<&mut [u8]>) {
    for s in 0..2 {
        g.queue
            .write_buffer(&g.fig_buf[s], 0, bytemuck::bytes_of(&fig(s, f)));
    }
    let size = wgpu::Extent3d {
        width: CW as u32,
        height: CH as u32,
        depth_or_array_layers: 1,
    };
    let mut enc = g
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    enc.copy_texture_to_texture(g.bg.as_image_copy(), g.canvas.as_image_copy(), size);
    let pass =
        |enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView| -> wgpu::RenderPass<'static> {
            enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            })
            .forget_lifetime()
        };
    {
        let mut p = pass(&mut enc, &g.canvas_view);
        p.set_pipeline(&g.fig_pipe);
        for bind in &g.fig_bind {
            p.set_bind_group(0, bind, &[]);
            p.draw(0..6, 0..1);
        }
    }
    {
        let mut p = pass(&mut enc, &g.out_view);
        p.set_pipeline(&g.down_pipe);
        p.set_bind_group(0, &g.down_bind, &[]);
        p.draw(0..3, 0..1);
    }
    if out.is_some() {
        enc.copy_texture_to_buffer(
            g.out.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &g.read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(W as u32 * 4),
                    rows_per_image: Some(H as u32),
                },
            },
            wgpu::Extent3d {
                width: W as u32,
                height: H as u32,
                depth_or_array_layers: 1,
            },
        );
    }
    g.queue.submit([enc.finish()]);
    if let Some(out) = out {
        let slice = g.read.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
        g.device.poll(wgpu::Maintain::Wait);
        out.copy_from_slice(&slice.get_mapped_range());
        g.read.unmap();
    }
}

// ---------------------------------------------------------------- run

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let val = |k: &str| {
        args.iter()
            .position(|a| a == k)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let backend = val("--backend").unwrap_or_else(|| "gpu".into());
    let frames: usize = val("--frames").and_then(|v| v.parse().ok()).unwrap_or(900);
    let threads: usize = val("--threads")
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
    let encode = val("--encode").unwrap_or_else(|| "x264".into());
    let readback = !args.iter().any(|a| a == "--no-readback");
    let out = val("--out").unwrap_or_else(|| format!("target/spike/spike-{backend}.mp4"));

    let art = art();
    let g = if backend == "gpu" {
        Some(gpu(&art)?)
    } else {
        None
    };
    let what = match &g {
        Some(g) => g.name.clone(),
        None => format!("CPU, {threads} threads"),
    };

    let mut child = None;
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(8);
    let mut writer = None;
    if encode != "none" && readback {
        if let Some(d) = std::path::Path::new(&out).parent() {
            std::fs::create_dir_all(d)?;
        }
        let codec: &[&str] = if encode == "vt" {
            &["-c:v", "h264_videotoolbox", "-b:v", "4M"]
        } else {
            &["-c:v", "libx264", "-preset", "veryfast", "-crf", "20"]
        };
        let mut c = Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                "1280x720",
                "-r",
                "30",
                "-i",
                "-",
            ])
            .args(codec)
            .args(["-pix_fmt", "yuv420p", &out])
            .stdin(Stdio::piped())
            .spawn()?;
        let mut stdin = c.stdin.take().expect("stdin");
        writer = Some(std::thread::spawn(move || {
            for frame in rx {
                stdin.write_all(&frame).expect("ffmpeg pipe");
            }
        }));
        child = Some(c);
    } else {
        drop(rx);
    }

    let t0 = Instant::now();
    let mut draw = std::time::Duration::ZERO;
    for f in 0..frames {
        let mut buf = vec![0u8; W * H * 4];
        let t = Instant::now();
        match &g {
            Some(g) => gpu_frame(g, f, readback.then_some(&mut buf[..])),
            None => cpu_frame(&art, f, &mut buf, threads),
        }
        draw += t.elapsed();
        if child.is_some() {
            tx.send(buf)?;
        }
    }
    if let (Some(g), false) = (&g, readback) {
        g.device.poll(wgpu::Maintain::Wait); // every frame really drawn before the clock stops
    }
    drop(tx);
    if let Some(w) = writer {
        w.join().expect("writer");
    }
    if let Some(mut c) = child {
        anyhow::ensure!(c.wait()?.success(), "ffmpeg failed");
    }
    let secs = t0.elapsed().as_secs_f64();
    let fps = frames as f64 / secs;
    println!(
        "{what}: {frames} frames of 1280x720 (2x canvas, 2 figures) in {secs:.2} s = {fps:.0} fps = {:.1}x real time; drawing{} alone {:.2} ms a frame; encode {}",
        fps / 30.0,
        if readback { " and readback" } else { "" },
        draw.as_secs_f64() * 1000.0 / frames as f64,
        if child_was(&encode, readback) {
            format!("{encode} -> {out}")
        } else {
            "none".into()
        },
    );
    Ok(())
}

fn child_was(encode: &str, readback: bool) -> bool {
    encode != "none" && readback
}
