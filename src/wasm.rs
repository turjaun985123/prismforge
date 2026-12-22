//! WebAssembly bridge for the live playground.
//!
//! Hand-written JS glue (no wasm-bindgen): the page allocates memory
//! with `pf_alloc`, writes UTF-8 PrismScript source, calls
//! `pf_render`, then reads RGBA pixels or a diagnostics string from
//! the exported buffers. This is the real compiler + VM, compiled to
//! wasm32-unknown-unknown.

use std::collections::HashMap;
use std::sync::Mutex;

static PIXELS: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static MESSAGE: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static PARAMS: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn set_message(text: &str) {
    let mut message = MESSAGE.lock().unwrap_or_else(|e| e.into_inner());
    message.clear();
    message.extend_from_slice(text.as_bytes());
}

/// Allocate `len` bytes in WASM linear memory; returns the pointer.
#[unsafe(no_mangle)]
pub extern "C" fn pf_alloc(len: usize) -> *mut u8 {
    let mut buffer = Vec::<u8>::with_capacity(len.max(1));
    let ptr = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    ptr
}

/// Free a buffer previously returned by `pf_alloc`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pf_dealloc(ptr: *mut u8, len: usize) {
    if !ptr.is_null() && len > 0 {
        unsafe {
            drop(Vec::from_raw_parts(ptr, 0, len));
        }
    }
}

/// Compile and render PrismScript source to RGBA pixels.
/// `params` is `name=value` lines (may be empty).
/// Returns 0 on success (pixels in pf_pixels), 1 on error
/// (diagnostics in pf_message).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pf_render(
    source_ptr: *const u8,
    source_len: usize,
    params_ptr: *const u8,
    params_len: usize,
    width: u32,
    height: u32,
) -> i32 {
    unsafe {
        pf_render_frame(
            source_ptr, source_len, params_ptr, params_len, width, height, 0,
        )
    }
}

/// Like `pf_render`, at one deterministic animation frame
/// (time = frame / fps; playground time control).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pf_render_frame(
    source_ptr: *const u8,
    source_len: usize,
    params_ptr: *const u8,
    params_len: usize,
    width: u32,
    height: u32,
    frame: u32,
) -> i32 {
    let source = unsafe { std::slice::from_raw_parts(source_ptr, source_len) };
    let params_text = if params_len > 0 && !params_ptr.is_null() {
        unsafe { std::slice::from_raw_parts(params_ptr, params_len) }
    } else {
        &[]
    };
    let source = String::from_utf8_lossy(source).into_owned();
    let params_text = String::from_utf8_lossy(params_text).into_owned();
    let mut overrides = HashMap::new();
    for line in params_text.lines() {
        if let Some((name, value)) = line.split_once('=') {
            overrides.insert(name.trim().to_string(), value.trim().to_string());
        }
    }
    let width = width.clamp(16, 1920);
    let height = height.clamp(16, 1920);
    match crate::script::compile_with(&source, &overrides) {
        Ok(program) => {
            {
                let mut params = PARAMS.lock().unwrap_or_else(|e| e.into_inner());
                params.clear();
                params.extend_from_slice(crate::script::params_json(&program).as_bytes());
            }
            let fb = crate::script::render_scaled_frame(&program, width, height, frame);
            let mut pixels = PIXELS.lock().unwrap_or_else(|e| e.into_inner());
            pixels.clear();
            pixels.reserve(fb.pixels.len() * 4);
            for pixel in &fb.pixels {
                let rgb = pixel.to_srgb_u8(0.0);
                pixels.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
            set_message("");
            0
        }
        Err(error) => {
            set_message(&format!("{error:#}"));
            1
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_pixels_ptr() -> *const u8 {
    PIXELS.lock().unwrap_or_else(|e| e.into_inner()).as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_pixels_len() -> usize {
    PIXELS.lock().unwrap_or_else(|e| e.into_inner()).len()
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_message_ptr() -> *const u8 {
    MESSAGE.lock().unwrap_or_else(|e| e.into_inner()).as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_message_len() -> usize {
    MESSAGE.lock().unwrap_or_else(|e| e.into_inner()).len()
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_params_ptr() -> *const u8 {
    PARAMS.lock().unwrap_or_else(|e| e.into_inner()).as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn pf_params_len() -> usize {
    PARAMS.lock().unwrap_or_else(|e| e.into_inner()).len()
}
