//! Optional GPU compute backend (feature `gpu`, wgpu).
//!
//! Six analytic designs are ported to a WGSL compute shader with the
//! same palette-gradient contract as the CPU engine. Other designs
//! report a clear error instead of silently falling back, so a GPU
//! render is never faked by the CPU path.

use crate::color::{LinearRgb, resolve_palette};
use crate::engine::{Framebuffer, RenderSettings, find_generator};
use anyhow::{Result, bail};

pub const GPU_DESIGNS: &[&str] = &[
    "obsidian-gold",
    "emerald-aurora",
    "julia-sapphire",
    "mandelbrot-gold",
    "golden-guilloche",
    "liquid-chrome",
];

fn design_index(id: &str) -> Option<u32> {
    GPU_DESIGNS.iter().position(|d| *d == id).map(|i| i as u32)
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    width: u32,
    height: u32,
    seed: u32,
    design: u32,
    stop_count: u32,
    _pad: [u32; 3],
    stops: [[f32; 4]; 8],
}

const SHADER: &str = r#"
struct Uniforms {
    width: u32,
    height: u32,
    seed: u32,
    design: u32,
    stop_count: u32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
    stops: array<vec4<f32>, 8>,
}
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var<storage, read_write> pixels: array<vec4<f32>>;

fn hash2(x: i32, y: i32) -> f32 {
    var h = u32(x * 374761393 + y * 668265263) ^ u.seed * 2246822519u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    return f32(h ^ (h >> 16u)) / 4294967295.0;
}
fn vnoise(px: f32, py: f32) -> f32 {
    let ix = i32(floor(px)); let iy = i32(floor(py));
    let fx = px - floor(px); let fy = py - floor(py);
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash2(ix, iy); let b = hash2(ix + 1, iy);
    let c = hash2(ix, iy + 1); let d = hash2(ix + 1, iy + 1);
    return mix(mix(a, b, sx), mix(c, d, sx), sy);
}
fn fbm(px: f32, py: f32, octaves: i32) -> f32 {
    var sum = 0.0; var amp = 0.5; var x = px; var y = py;
    for (var i = 0; i < octaves; i++) {
        sum += amp * vnoise(x, y);
        x = x * 2.03 + 11.7; y = y * 2.03 + 5.3; amp *= 0.5;
    }
    return sum;
}
fn gradient(t: f32) -> vec3<f32> {
    let n = f32(u.stop_count - 1u);
    let scaled = clamp(t, 0.0, 1.0) * n;
    let i = min(u32(floor(scaled)), u.stop_count - 2u);
    let f = scaled - floor(scaled);
    return mix(u.stops[i].rgb, u.stops[i + 1u].rgb, f);
}
fn shade(uv: vec2<f32>, aspect: f32) -> vec3<f32> {
    let px = uv.x * aspect;
    if (u.design == 0u) {
        // Obsidian gold: dark stone, glowing veins.
        let warp = fbm(px * 3.0, uv.y * 3.0, 5);
        let vein = pow(1.0 - abs(sin((px * 2.2 + warp * 6.0) * 3.14159)), 24.0);
        var color = gradient(0.05 + fbm(px * 5.0, uv.y * 5.0, 4) * 0.18);
        color += gradient(0.92) * vein * 1.4;
        return color;
    }
    if (u.design == 1u) {
        // Emerald aurora curtains.
        var color = gradient(0.03 + uv.y * 0.08);
        let curtain = fbm(px * 2.4, 0.7, 4);
        let band = exp(-pow((uv.y - 0.25 - curtain * 0.35) * 4.5, 2.0));
        let rays = 0.6 + 0.4 * sin(px * 60.0 + curtain * 20.0);
        color += gradient(0.75) * band * rays * 0.9;
        let star = step(0.9985, hash2(i32(uv.x * 900.0), i32(uv.y * 900.0)));
        color += vec3<f32>(star);
        return color;
    }
    if (u.design == 2u || u.design == 3u) {
        // Julia / Mandelbrot escape time.
        var zx = (uv.x - 0.5) * aspect * 3.0;
        var zy = (uv.y - 0.5) * 3.0;
        var cx = -0.72; var cy = 0.27;
        if (u.design == 3u) {
            cx = zx - 0.55; cy = zy; zx = 0.0; zy = 0.0;
        }
        var iter = 0.0;
        for (var i = 0; i < 160; i++) {
            let xt = zx * zx - zy * zy + cx;
            zy = 2.0 * zx * zy + cy;
            zx = xt;
            if (zx * zx + zy * zy > 16.0) { break; }
            iter += 1.0;
        }
        let t = iter / 160.0;
        return gradient(0.05 + pow(t, 0.55) * 0.9);
    }
    if (u.design == 4u) {
        // Golden guilloche.
        let dx = (uv.x - 0.5) * aspect; let dy = uv.y - 0.5;
        let r = length(vec2<f32>(dx, dy));
        let a = atan2(dy, dx);
        let pattern = sin(r * 90.0 + sin(a * 12.0) * 3.0) * 0.5 + 0.5;
        return gradient(0.08 + pattern * 0.75) * (1.1 - r * 0.7);
    }
    // Liquid chrome.
    let h = fbm(px * 2.4, uv.y * 2.4, 5);
    let slope = fbm(px * 2.4 + 0.08, uv.y * 2.4, 5) - h;
    let env = clamp(0.5 + slope * 9.0 + (uv.y - 0.5) * 0.4, 0.0, 1.0);
    return gradient(env);
}
@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= u.width || gid.y >= u.height) { return; }
    let uv = vec2<f32>(
        (f32(gid.x) + 0.5) / f32(u.width),
        (f32(gid.y) + 0.5) / f32(u.height),
    );
    let aspect = f32(u.width) / f32(u.height);
    let color = shade(uv, aspect);
    pixels[gid.y * u.width + gid.x] = vec4<f32>(color, 1.0);
}
"#;

pub fn render_gpu(id: &str, settings: &RenderSettings) -> Result<Framebuffer> {
    let design = match design_index(id) {
        Some(d) => d,
        None => bail!(
            "design '{id}' has no GPU port yet (GPU designs: {})",
            GPU_DESIGNS.join(", ")
        ),
    };
    let info = find_generator(id)?.info();
    let palette_spec = if settings.palette.is_empty() {
        info.default_palette
    } else {
        settings.palette.as_str()
    };
    let (_, stops) = resolve_palette(palette_spec)?;
    let mut uniform_stops = [[0.0f32; 4]; 8];
    for (i, stop) in stops.iter().take(8).enumerate() {
        uniform_stops[i] = [stop.r, stop.g, stop.b, 1.0];
    }
    let uniforms = Uniforms {
        width: settings.width,
        height: settings.height,
        seed: settings.seed as u32,
        design,
        stop_count: stops.len().min(8) as u32,
        _pad: [0; 3],
        stops: uniform_stops,
    };
    pollster::block_on(render_gpu_async(uniforms))
}

async fn render_gpu_async(uniforms: Uniforms) -> Result<Framebuffer> {
    let instance = wgpu::Instance::default();
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            ..Default::default()
        })
        .await
        .map_err(|e| anyhow::anyhow!("no GPU adapter available on this machine: {e}"))?;
    let info = adapter.get_info();
    eprintln!(
        "GPU adapter: {} ({:?}, {:?})",
        info.name, info.backend, info.device_type
    );
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("prismforge"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
            ..Default::default()
        })
        .await?;

    let pixel_count = (uniforms.width * uniforms.height) as usize;
    let buffer_size = (pixel_count * 16) as u64;
    let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("uniforms"),
        size: std::mem::size_of::<Uniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
    let output_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pixels"),
        size: buffer_size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("staging"),
        size: buffer_size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("prismforge compute"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("prismforge"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("prismforge"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output_buffer.as_entire_binding(),
            },
        ],
    });
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: None,
            timestamp_writes: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(uniforms.width.div_ceil(16), uniforms.height.div_ceil(16), 1);
    }
    encoder.copy_buffer_to_buffer(&output_buffer, 0, &staging_buffer, 0, buffer_size);
    queue.submit(Some(encoder.finish()));

    let slice = staging_buffer.slice(..);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
    receiver
        .recv()
        .map_err(|_| anyhow::anyhow!("GPU readback channel closed"))??;
    let data = slice.get_mapped_range()?;
    let floats: &[f32] = bytemuck::cast_slice(&data);
    let pixels: Vec<LinearRgb> = floats
        .chunks_exact(4)
        .map(|c| LinearRgb::new(c[0], c[1], c[2]))
        .collect();
    drop(data);
    staging_buffer.unmap();
    Ok(Framebuffer {
        width: uniforms.width,
        height: uniforms.height,
        pixels,
    })
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ScriptUniforms {
    width: u32,
    height: u32,
    seed: u32,
    _pad: u32,
}

/// Render a compiled PrismScript program on the GPU by generating
/// WGSL from its IR. Unsupported constructs error clearly; there is
/// no silent CPU fallback in explicit GPU mode.
pub fn render_script_gpu(program: &crate::script::Program) -> Result<Framebuffer> {
    let wgsl = crate::script::emit_wgsl(program)?;
    let uniforms = ScriptUniforms {
        width: program.width,
        height: program.height,
        seed: program.seed as u32,
        _pad: 0,
    };
    pollster::block_on(render_script_gpu_async(wgsl, uniforms))
}

async fn render_script_gpu_async(wgsl: String, uniforms: ScriptUniforms) -> Result<Framebuffer> {
    let instance = wgpu::Instance::default();
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            ..Default::default()
        })
        .await
        .map_err(|e| anyhow::anyhow!("no GPU adapter available on this machine: {e}"))?;
    let info = adapter.get_info();
    eprintln!(
        "GPU adapter: {} ({:?}, {:?})",
        info.name, info.backend, info.device_type
    );
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("prismforge-script"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
            ..Default::default()
        })
        .await?;
    let pixel_count = (uniforms.width * uniforms.height) as usize;
    let buffer_size = (pixel_count * 16) as u64;
    let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("script uniforms"),
        size: std::mem::size_of::<ScriptUniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
    let output_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("script pixels"),
        size: buffer_size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("script staging"),
        size: buffer_size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("prismscript compute"),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("prismscript"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("prismscript"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: output_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: uniform_buffer.as_entire_binding(),
            },
        ],
    });
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: None,
            timestamp_writes: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(uniforms.width.div_ceil(16), uniforms.height.div_ceil(16), 1);
    }
    encoder.copy_buffer_to_buffer(&output_buffer, 0, &staging_buffer, 0, buffer_size);
    queue.submit(Some(encoder.finish()));
    let slice = staging_buffer.slice(..);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
    receiver
        .recv()
        .map_err(|_| anyhow::anyhow!("GPU readback channel closed"))??;
    let data = slice.get_mapped_range()?;
    let floats: &[f32] = bytemuck::cast_slice(&data);
    let pixels: Vec<LinearRgb> = floats
        .chunks_exact(4)
        .map(|c| LinearRgb::new(c[0], c[1], c[2]))
        .collect();
    drop(data);
    staging_buffer.unmap();
    Ok(Framebuffer {
        width: uniforms.width,
        height: uniforms.height,
        pixels,
    })
}
