use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hash, Hasher};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::*;
use windows_numerics::{Matrix3x2, Vector2};

use crate::icons::{Icon, Shape};
use crate::tone::smoke;

#[derive(Default, Clone, Copy)]
pub struct Fx(u64);
impl Hasher for Fx {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut b = [0u8; 8];
            b[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(b));
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn write_u32(&mut self, v: u32) {
        self.write_u64(v as u64);
    }
    fn write_u8(&mut self, v: u8) {
        self.write_u64(v as u64);
    }
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }
}
pub type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

pub fn hash_of(v: impl Hash) -> u64 {
    let mut h = Fx::default();
    v.hash(&mut h);
    h.finish()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const fn r(x: f32, y: f32, w: f32, h: f32) -> R {
    R { x, y, w, h }
}

impl R {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
    pub fn inset(&self, d: f32) -> R {
        r(self.x + d, self.y + d, self.w - 2.0 * d, self.h - 2.0 * d)
    }
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    pub fn hits(&self, o: &R) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
    pub fn shift(&self, dx: f32, dy: f32) -> R {
        r(self.x + dx, self.y + dy, self.w, self.h)
    }
    pub fn center(&self, s: f32) -> R {
        r(self.cx() - s / 2.0, self.cy() - s / 2.0, s, s)
    }
    pub fn scale(&self, k: f32) -> R {
        let (w, h) = (self.w * k, self.h * k);
        r(self.cx() - w / 2.0, self.cy() - h / 2.0, w, h)
    }
    pub fn lerp(&self, o: &R, t: f32) -> R {
        r(lerp(self.x, o.x, t), lerp(self.y, o.y, t), lerp(self.w, o.w, t), lerp(self.h, o.h, t))
    }
    pub fn clip(&self, o: &R) -> R {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        r(x, y, (self.right().min(o.right()) - x).max(0.0), (self.bottom().min(o.bottom()) - y).max(0.0))
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.right(), bottom: self.bottom() }
    }
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct C(pub f32, pub f32, pub f32, pub f32);

pub const fn hex(v: u32) -> C {
    C(
        ((v >> 16) & 255) as f32 / 255.0,
        ((v >> 8) & 255) as f32 / 255.0,
        (v & 255) as f32 / 255.0,
        1.0,
    )
}
pub const fn white(a: f32) -> C {
    C(1.0, 1.0, 1.0, a)
}
pub const fn black(a: f32) -> C {
    C(0.0, 0.0, 0.0, a)
}

impl C {
    pub fn a(self, a: f32) -> C {
        C(self.0, self.1, self.2, self.3 * a)
    }
    pub fn mix(self, o: C, t: f32) -> C {
        C(lerp(self.0, o.0, t), lerp(self.1, o.1, t), lerp(self.2, o.2, t), lerp(self.3, o.3, t))
    }
    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: self.0, g: self.1, b: self.2, a: self.3 }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Al {
    L,
    M,
    R,
}

#[derive(Clone, Copy)]
pub struct T {
    pub size: f32,
    pub weight: i32,
    pub track: f32,
}
pub const fn t(size: f32, weight: i32) -> T {
    T { size, weight, track: 0.0 }
}
impl T {
    pub const fn track(self, track: f32) -> T {
        T { track, ..self }
    }
}

struct Layout {
    layout: IDWriteTextLayout,
    width: f32,
    height: f32,
    used: u32,
}

struct Path {
    geo: ID2D1PathGeometry1,
    fill: bool,
    stroke: f32,
}

struct Shadow {
    bmp: ID2D1Bitmap1,
    side: f32,
    edge: f32,
}

pub struct Gfx {
    pub dc: ID2D1DeviceContext,
    pub alpha: f32,
    pub scale: f32,
    pub w: f32,
    pub h: f32,
    factory: ID2D1Factory1,
    swap: Option<IDXGISwapChain2>,
    context: ID3D11DeviceContext,
    target: Option<ID2D1Bitmap1>,
    pub waitable: HANDLE,
    px: (u32, u32),
    dwrite: IDWriteFactory,
    brush: ID2D1SolidColorBrush,
    img: Option<ID2D1BitmapBrush1>,
    noise: Option<ID2D1BitmapBrush1>,
    mist: Option<ID2D1Bitmap1>,
    ground: Option<ID2D1BitmapBrush1>,
    sheet: Option<ID2D1Bitmap1>,
    round: ID2D1StrokeStyle1,
    formats: FxMap<(u32, i32, bool), IDWriteTextFormat>,
    layouts: FxMap<u64, Layout>,
    icons: FxMap<usize, Vec<Path>>,
    shadows: FxMap<(u32, u32), Shadow>,
    grads: FxMap<u64, ID2D1LinearGradientBrush>,
    ellipsis: FxMap<(u32, i32, bool), IDWriteInlineObject>,
    frame: u32,
}

const SWAP_FLAGS: DXGI_SWAP_CHAIN_FLAG = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;

impl Gfx {
    pub fn new(hwnd: HWND, px: (u32, u32), dpi: f32) -> Result<Gfx> {
        unsafe {
            let mut d3d = None;
            let mut context = None;
            let mut made = Err(Error::from(E_FAIL));
            for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
                made = D3D11CreateDevice(
                    None,
                    driver,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d3d),
                    None,
                    Some(&mut context),
                );
                if made.is_ok() {
                    break;
                }
            }
            made?;
            let d3d: ID3D11Device = d3d.ok_or(E_FAIL)?;
            let context: ID3D11DeviceContext = context.ok_or(E_FAIL)?;
            let dxgi: IDXGIDevice1 = d3d.cast()?;
            let options = D2D1_FACTORY_OPTIONS::default();
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&options))?;
            let device = factory.CreateDevice(&dxgi)?;
            device.SetMaximumTextureMemory(96 * 1024 * 1024);
            let dc = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let adapter = dxgi.GetAdapter()?;
            let dxgi_factory: IDXGIFactory2 = adapter.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: px.0.max(1),
                Height: px.1.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: SWAP_FLAGS.0 as u32,
                ..Default::default()
            };
            let swap: IDXGISwapChain2 = dxgi_factory.CreateSwapChainForHwnd(&d3d, hwnd, &desc, None, None)?.cast()?;
            dxgi_factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
            swap.SetMaximumFrameLatency(1)?;
            let _ = swap.SetBackgroundColor(&DXGI_RGBA { r: 0.1, g: 0.1, b: 0.097, a: 1.0 });
            let waitable = swap.GetFrameLatencyWaitableObject();

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let brush = dc.CreateSolidColorBrush(&white(1.0).d2d(), None)?;
            let round = factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    ..Default::default()
                },
                None,
            )?;
            let mut g = Gfx {
                dc,
                alpha: 1.0,
                scale: dpi / 96.0,
                w: 0.0,
                h: 0.0,
                factory,
                swap: Some(swap),
                context,
                target: None,
                waitable,
                px,
                dwrite,
                brush,
                img: None,
                noise: None,
                mist: None,
                ground: None,
                sheet: None,
                round,
                formats: Default::default(),
                layouts: Default::default(),
                icons: Default::default(),
                shadows: Default::default(),
                grads: Default::default(),
                ellipsis: Default::default(),
                frame: 0,
            };
            g.bind()?;
            g.dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let params = g.dwrite.CreateCustomRenderingParams(
                1.8,
                0.35,
                0.0,
                DWRITE_PIXEL_GEOMETRY_FLAT,
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
            )?;
            g.dc.SetTextRenderingParams(&params);
            g.make_noise()?;
            Ok(g)
        }
    }

    fn bind(&mut self) -> Result<()> {
        unsafe {
            let surface: IDXGISurface = self.swap.as_ref().ok_or(E_FAIL)?.GetBuffer(0)?;
            let dpi = self.scale * 96.0;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let target = self.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.dc.SetTarget(&target);
            self.dc.SetDpi(dpi, dpi);
            self.target = Some(target);
            self.w = self.px.0 as f32 / self.scale;
            self.h = self.px.1 as f32 / self.scale;
            Ok(())
        }
    }

    pub fn resize(&mut self, px: (u32, u32), dpi: f32) -> Result<()> {
        let scale = dpi / 96.0;
        if px == self.px && scale == self.scale || px.0 == 0 || px.1 == 0 {
            return Ok(());
        }
        if scale != self.scale {
            self.shadows.clear();
            self.noise = None;
        }
        self.px = px;
        self.scale = scale;
        self.ground = None;
        unsafe {
            self.dc.SetTarget(None);
            self.target = None;
            self.swap.as_ref().ok_or(E_FAIL)?.ResizeBuffers(0, px.0, px.1, DXGI_FORMAT_UNKNOWN, SWAP_FLAGS)?;
        }
        self.bind()?;
        if self.noise.is_none() {
            self.make_noise()?;
        }
        Ok(())
    }

    pub fn begin(&mut self) {
        self.alpha = 1.0;
        if self.ground.is_none() {
            self.ground = self.make_ground().ok();
        }
        self.frame = self.frame.wrapping_add(1);
        unsafe {
            self.dc.BeginDraw();
            self.dc.SetTransform(&Matrix3x2::identity());
        }
    }

    pub fn end(&mut self) -> bool {
        unsafe {
            if self.dc.EndDraw(None, None).is_err() {
                return false;
            }
            let Some(swap) = &self.swap else { return false };
            let hr = swap.Present(1, DXGI_PRESENT(0));
            if self.frame % 240 == 0 {
                let now = self.frame;
                self.layouts.retain(|_, l| now.wrapping_sub(l.used) < 480);
            }
            hr.is_ok()
        }
    }

    pub fn output(&self) -> Option<IDXGIOutput> {
        unsafe { self.swap.as_ref()?.GetContainingOutput() }.ok()
    }

    pub fn detach(&mut self) {
        unsafe {
            self.dc.SetTarget(None);
            self.target = None;
            self.swap = None;
            self.context.ClearState();
            self.context.Flush();
        }
    }

    pub fn trim(&self) {
        unsafe {
            if let Ok(device) = self.dc.GetDevice() {
                device.ClearResources(0);
            }
        }
    }

    fn paint(&self, c: C) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&c.a(self.alpha).d2d()) };
        &self.brush
    }

    pub fn snap(&self, v: f32) -> f32 {
        (v * self.scale).round() / self.scale
    }

    pub fn clear(&self, c: C) {
        unsafe { self.dc.Clear(Some(&c.d2d())) }
    }

    pub fn rect(&self, b: R, c: C) {
        unsafe { self.dc.FillRectangle(&b.d2d(), self.paint(c)) }
    }

    pub fn rrect(&self, b: R, rad: f32, c: C) {
        if c.3 * self.alpha < 0.002 {
            return;
        }
        let rad = rad.min(b.w / 2.0).min(b.h / 2.0);
        let rr = D2D1_ROUNDED_RECT { rect: b.d2d(), radiusX: rad, radiusY: rad };
        unsafe { self.dc.FillRoundedRectangle(&rr, self.paint(c)) }
    }

    pub fn stroke(&self, b: R, rad: f32, c: C) {
        let px = 1.0 / self.scale;
        let b = b.inset(px / 2.0);
        let rad = rad.min(b.w / 2.0).min(b.h / 2.0);
        let rr = D2D1_ROUNDED_RECT { rect: b.d2d(), radiusX: rad, radiusY: rad };
        unsafe { self.dc.DrawRoundedRectangle(&rr, self.paint(c), px, None) }
    }

    pub fn circle(&self, x: f32, y: f32, rad: f32, c: C) {
        let e = D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: rad, radiusY: rad };
        unsafe { self.dc.FillEllipse(&e, self.paint(c)) }
    }

    pub fn line(&self, a: (f32, f32), z: (f32, f32), w: f32, c: C) {
        unsafe {
            self.dc.DrawLine(Vector2 { X: a.0, Y: a.1 }, Vector2 { X: z.0, Y: z.1 }, self.paint(c), w, &self.round)
        }
    }

    pub fn arc(&self, cx: f32, cy: f32, rad: f32, from: f32, len: f32, w: f32, c: C) {
        let steps = (len * 40.0).ceil().max(2.0) as i32;
        let at = |k: f32| {
            let a = (from + len * k) * std::f32::consts::TAU;
            (cx + rad * a.cos(), cy + rad * a.sin())
        };
        let (mut x, mut y) = at(0.0);
        for i in 1..=steps {
            let (nx, ny) = at(i as f32 / steps as f32);
            self.line((x, y), (nx, ny), w, c);
            (x, y) = (nx, ny);
        }
    }

    fn ramp(&mut self, b: R, a: C, z: C, horizontal: bool) -> Option<ID2D1LinearGradientBrush> {
        let bits = |c: C| [c.0.to_bits(), c.1.to_bits(), c.2.to_bits(), c.3.to_bits()];
        let key = hash_of((bits(a), bits(z)));
        if !self.grads.contains_key(&key) {
            if self.grads.len() > 64 {
                self.grads.clear();
            }
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: a.d2d() },
                D2D1_GRADIENT_STOP { position: 1.0, color: z.d2d() },
            ];
            let made = unsafe {
                self.dc
                    .cast::<ID2D1RenderTarget>()
                    .and_then(|rt| rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP))
                    .and_then(|c| self.dc.CreateLinearGradientBrush(&Default::default(), None, &c))
            };
            self.grads.insert(key, made.ok()?);
        }
        let brush = self.grads[&key].clone();
        unsafe {
            brush.SetOpacity(self.alpha);
            brush.SetStartPoint(Vector2 { X: b.x, Y: b.y });
            brush.SetEndPoint(if horizontal {
                Vector2 { X: b.right(), Y: b.y }
            } else {
                Vector2 { X: b.x, Y: b.bottom() }
            });
        }
        Some(brush)
    }

    pub fn grad(&mut self, b: R, a: C, z: C, horizontal: bool) {
        if let Some(brush) = self.ramp(b, a, z, horizontal) {
            unsafe { self.dc.FillRectangle(&b.d2d(), &brush) };
        }
    }

    pub fn ground(&self, b: R) {
        let Some(brush) = &self.ground else { return self.clear(smoke(0.5, 0.5)) };
        unsafe {
            brush.SetOpacity(self.alpha);
            self.dc.FillRectangle(&b.d2d(), brush);
        }
    }

    pub fn veil(&mut self, b: R, a: f32, z: f32, horizontal: bool) {
        let (Some(fade), Some(ground)) = (self.ramp(b, white(a), white(z), horizontal), &self.ground) else { return };
        unsafe {
            let Ok(shape) = self.factory.CreateRectangleGeometry(&b.d2d()) else { return };
            ground.SetOpacity(1.0);
            self.dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            self.dc.FillGeometry(&shape, ground, &fade);
            self.dc.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
    }

    fn make_mist(&self) -> Result<ID2D1Bitmap1> {
        const W: u32 = 320;
        const H: u32 = 200;
        let mut px = Vec::with_capacity((W * H * 4) as usize);
        for y in 0..H {
            for x in 0..W {
                let c = smoke(x as f32 / (W - 1) as f32, y as f32 / (H - 1) as f32);
                px.extend([c.0, c.1, c.2, 1.0].map(|v| (v * 65535.0) as u16));
            }
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_R16G16B16A16_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        unsafe { self.dc.CreateBitmap(D2D_SIZE_U { width: W, height: H }, Some(px.as_ptr().cast()), W * 8, &props) }
    }

    fn make_ground(&mut self) -> Result<ID2D1BitmapBrush1> {
        if self.mist.is_none() {
            self.mist = Some(self.make_mist()?);
        }
        let mist = self.mist.as_ref().ok_or(E_FAIL)?;
        let dpi = self.scale * 96.0;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: dpi,
            dpiY: dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            ..Default::default()
        };
        let edges = D2D1_BITMAP_BRUSH_PROPERTIES1 {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
        };
        unsafe {
            let step = |v: u32| v.max(1).next_multiple_of(256);
            let want = D2D_SIZE_U { width: step(self.px.0), height: step(self.px.1) };
            let fits = |b: &ID2D1Bitmap1| {
                let (has, mut dots) = (b.GetPixelSize(), (0.0, 0.0));
                b.GetDpi(&mut dots.0, &mut dots.1);
                let spare = has.width as u64 * has.height as u64 <= 2 * want.width as u64 * want.height as u64;
                dots.0 == dpi && has.width >= want.width && has.height >= want.height && spare
            };
            let sheet = match self.sheet.take().filter(fits) {
                Some(sheet) => sheet,
                None => self.dc.CreateBitmap(want, None, 0, &props)?,
            };
            let all = r(0.0, 0.0, self.w, self.h);
            self.dc.SetTarget(&sheet);
            self.dc.BeginDraw();
            self.dc.SetTransform(&Matrix3x2::identity());
            self.dc.Clear(Some(&smoke(0.5, 0.5).d2d()));
            self.dc.DrawBitmap(mist, Some(&all.d2d()), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
            self.grain(all, 0.0, 0.5);
            let drawn = self.dc.EndDraw(None, None);
            if let Some(target) = &self.target {
                self.dc.SetTarget(target);
            }
            drawn?;
            let brush = self.dc.CreateBitmapBrush(&sheet, Some(&edges), None);
            self.sheet = Some(sheet);
            brush
        }
    }

    pub fn clip(&self, b: R) {
        unsafe { self.dc.PushAxisAlignedClip(&b.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) }
    }
    pub fn unclip(&self) {
        unsafe { self.dc.PopAxisAlignedClip() }
    }
    pub fn zoom(&self, k: f32, cx: f32, cy: f32) {
        let m = Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: cx - k * cx, M32: cy - k * cy };
        unsafe { self.dc.SetTransform(&m) }
    }
    pub fn untransform(&self) {
        unsafe { self.dc.SetTransform(&Matrix3x2::identity()) }
    }

    fn format(&mut self, st: T, wrap: bool) -> Result<IDWriteTextFormat> {
        let key = (st.size.to_bits(), st.weight, wrap);
        if let Some(f) = self.formats.get(&key) {
            return Ok(f.clone());
        }
        let family = if st.size >= 20.0 {
            w!("Segoe UI Variable Display")
        } else if st.size >= 11.5 {
            w!("Segoe UI Variable Text")
        } else {
            w!("Segoe UI Variable Small")
        };
        unsafe {
            let f = self.dwrite.CreateTextFormat(
                family,
                None,
                DWRITE_FONT_WEIGHT(st.weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                st.size,
                w!("ru-RU"),
            )?;
            f.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP })?;
            let sign = self.dwrite.CreateEllipsisTrimmingSign(&f)?;
            self.ellipsis.insert(key, sign);
            self.formats.insert(key, f.clone());
            Ok(f)
        }
    }

    fn layout(&mut self, s: &str, st: T, w: f32, al: Al, wrap: Option<f32>) -> Option<u64> {
        let w = w.max(0.0).round();
        let key = hash_of((s, st.size.to_bits(), st.weight, w as u32, al as u8, wrap.map(|h| h as u32)));
        let frame = self.frame;
        if let Some(l) = self.layouts.get_mut(&key) {
            l.used = frame;
            return Some(key);
        }
        let format = self.format(st, wrap.is_some()).ok()?;
        let text: Vec<u16> = s.encode_utf16().take(4096).collect();
        unsafe {
            let layout = self.dwrite.CreateTextLayout(&text, &format, w, wrap.unwrap_or(10000.0)).ok()?;
            let all = DWRITE_TEXT_RANGE { startPosition: 0, length: text.len() as u32 };
            if st.track != 0.0
                && let Ok(l1) = layout.cast::<IDWriteTextLayout1>()
            {
                let _ = l1.SetCharacterSpacing(0.0, st.track, 0.0, all);
            }
            let _ = layout.SetTextAlignment(match al {
                Al::L => DWRITE_TEXT_ALIGNMENT_LEADING,
                Al::M => DWRITE_TEXT_ALIGNMENT_CENTER,
                Al::R => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let sign = self.ellipsis.get(&(st.size.to_bits(), st.weight, wrap.is_some())).cloned();
            let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            let _ = layout.SetTrimming(&trim, sign.as_ref());
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut m);
            self.layouts.insert(key, Layout { layout, width: m.widthIncludingTrailingWhitespace, height: m.height, used: frame });
        }
        Some(key)
    }

    pub fn text(&mut self, s: &str, b: R, st: T, c: C, al: Al) -> f32 {
        if s.is_empty() || b.w < 4.0 {
            return 0.0;
        }
        let Some(key) = self.layout(s, st, b.w, al, None) else { return 0.0 };
        let l = &self.layouts[&key];
        let y = self.snap(b.y + (b.h - l.height) / 2.0);
        unsafe {
            self.dc.DrawTextLayout(
                Vector2 { X: self.snap(b.x), Y: y },
                &l.layout,
                self.paint(c),
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
        l.width.min(b.w)
    }

    pub fn para(&mut self, s: &str, b: R, st: T, c: C, al: Al) -> f32 {
        let Some(key) = self.layout(s, st, b.w, al, Some(b.h)) else { return 0.0 };
        let l = &self.layouts[&key];
        unsafe {
            self.dc.DrawTextLayout(
                Vector2 { X: self.snap(b.x), Y: self.snap(b.y) },
                &l.layout,
                self.paint(c),
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
        l.height.min(b.h)
    }

    pub fn measure(&mut self, s: &str, st: T) -> f32 {
        if s.is_empty() {
            return 0.0;
        }
        match self.layout(s, st, 8000.0, Al::L, None) {
            Some(key) => self.layouts[&key].width,
            None => 0.0,
        }
    }

    pub fn caret_x(&mut self, s: &str, st: T, pos: u32) -> f32 {
        let Some(key) = self.layout(s, st, 8000.0, Al::L, None) else { return 0.0 };
        let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
        unsafe {
            let _ = self.layouts[&key].layout.HitTestTextPosition(pos, false, &mut x, &mut y, &mut m);
        }
        x
    }

    pub fn caret_at(&mut self, s: &str, st: T, x: f32) -> u32 {
        if s.is_empty() {
            return 0;
        }
        let Some(key) = self.layout(s, st, 8000.0, Al::L, None) else { return 0 };
        let (mut trail, mut inside, mut m) = (BOOL(0), BOOL(0), DWRITE_HIT_TEST_METRICS::default());
        unsafe {
            let _ = self.layouts[&key].layout.HitTestPoint(x, 4.0, &mut trail, &mut inside, &mut m);
        }
        m.textPosition + if trail.as_bool() { m.length } else { 0 }
    }

    pub fn upload(&self, w: u32, h: u32, px: &[u8]) -> Option<ID2D1Bitmap1> {
        if px.len() < (w * h * 4) as usize {
            return None;
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        unsafe {
            self.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr().cast()), w * 4, &props).ok()
        }
    }

    pub fn image(&mut self, bmp: &ID2D1Bitmap1, b: R, rad: f32, alpha: f32) {
        let a = alpha * self.alpha;
        if a < 0.003 {
            return;
        }
        unsafe {
            if self.img.is_none() {
                let bp = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                };
                self.img = self.dc.CreateBitmapBrush(bmp, Some(&bp), None).ok();
            }
            let Some(brush) = &self.img else { return };
            let size = bmp.GetSize();
            let k = (b.w / size.width).max(b.h / size.height);
            let (ox, oy) = (b.cx() - size.width * k / 2.0, b.cy() - size.height * k / 2.0);
            brush.SetBitmap(bmp);
            brush.SetTransform(&Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: ox, M32: oy });
            brush.SetOpacity(a);
            if rad <= 0.0 {
                self.dc.FillRectangle(&b.d2d(), brush);
            } else {
                let rad = rad.min(b.w / 2.0).min(b.h / 2.0);
                let rr = D2D1_ROUNDED_RECT { rect: b.d2d(), radiusX: rad, radiusY: rad };
                self.dc.FillRoundedRectangle(&rr, brush);
            }
        }
    }

    fn make_noise(&mut self) -> Result<()> {
        const N: u32 = 512;
        let n = N as usize;
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let raw: Vec<f32> = (0..n * n)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 40) as f32 / (1 << 24) as f32
            })
            .collect();
        let mut px = Vec::with_capacity(n * n * 4);
        for y in 0..n {
            for x in 0..n {
                let mut around = 0.0;
                for (dx, dy) in [(1, 0), (n - 1, 0), (0, 1), (0, n - 1), (1, 1), (n - 1, 1), (1, n - 1), (n - 1, n - 1)] {
                    around += raw[(y + dy) % n * n + (x + dx) % n];
                }
                let v = raw[y * n + x] - around / 8.0;
                let a = (v.abs() * 15.0) as u8;
                let light = if v > 0.0 { a } else { 0 };
                px.extend_from_slice(&[light, light, light, a]);
            }
        }
        let Some(bmp) = self.upload(N, N, &px) else { return Err(E_FAIL.into()) };
        let bp = D2D1_BITMAP_BRUSH_PROPERTIES1 {
            extendModeX: D2D1_EXTEND_MODE_WRAP,
            extendModeY: D2D1_EXTEND_MODE_WRAP,
            interpolationMode: D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
        };
        unsafe {
            let brush = self.dc.CreateBitmapBrush(&bmp, Some(&bp), None)?;
            let k = 1.0 / self.scale;
            brush.SetTransform(&Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: 0.0, M32: 0.0 });
            self.noise = Some(brush);
        }
        Ok(())
    }

    pub fn grain(&self, b: R, rad: f32, k: f32) {
        let Some(brush) = &self.noise else { return };
        unsafe {
            brush.SetOpacity(k * self.alpha);
            if rad <= 0.0 {
                self.dc.FillRectangle(&b.d2d(), brush);
            } else {
                let rr = D2D1_ROUNDED_RECT { rect: b.d2d(), radiusX: rad, radiusY: rad };
                self.dc.FillRoundedRectangle(&rr, brush);
            }
        }
    }

    pub fn shadow(&mut self, b: R, rad: f32, blur: f32, alpha: f32, dy: f32) {
        let key = (rad.round() as u32, blur.round() as u32);
        if !self.shadows.contains_key(&key) {
            let (rad, blur) = (key.0 as usize, key.1 as usize);
            let edge = rad + blur * 2;
            let side = edge * 2 + 2;
            let mut mask = vec![0f32; side * side];
            let (lo, hi) = (blur as f32, (side - blur) as f32);
            for y in 0..side {
                for x in 0..side {
                    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let rr = rad as f32;
                    let dx = (lo + rr - fx).max(fx - (hi - rr)).max(0.0);
                    let dy = (lo + rr - fy).max(fy - (hi - rr)).max(0.0);
                    let inside = fx >= lo && fx <= hi && fy >= lo && fy <= hi;
                    mask[y * side + x] = if inside { (rr + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0) } else { 0.0 };
                }
            }
            for _ in 0..3 {
                mask = box_blur(&mask, side, (blur / 3).max(1));
            }
            let px: Vec<u8> = mask.iter().flat_map(|m| [0, 0, 0, (m * 255.0) as u8]).collect();
            let Some(bmp) = self.upload(side as u32, side as u32, &px) else { return };
            self.shadows.insert(key, Shadow { bmp, side: side as f32, edge: edge as f32 });
        }
        let s = &self.shadows[&key];
        let blur = key.1 as f32;
        let o = r(b.x - blur, b.y - blur + dy, b.w + 2.0 * blur, b.h + 2.0 * blur);
        let e = s.edge.min(o.w / 2.0).min(o.h / 2.0);
        let xs = [o.x, o.x + e, o.right() - e, o.right()];
        let ys = [o.y, o.y + e, o.bottom() - e, o.bottom()];
        let us = [0.0, s.edge, s.side - s.edge, s.side];
        for j in 0..3 {
            for i in 0..3 {
                let dst = D2D_RECT_F { left: xs[i], top: ys[j], right: xs[i + 1], bottom: ys[j + 1] };
                if dst.right - dst.left < 0.01 || dst.bottom - dst.top < 0.01 {
                    continue;
                }
                let src = D2D_RECT_F { left: us[i], top: us[j], right: us[i + 1], bottom: us[j + 1] };
                unsafe {
                    self.dc.DrawBitmap(
                        &s.bmp,
                        Some(&dst),
                        alpha * self.alpha,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        Some(&src),
                        None,
                    );
                }
            }
        }
    }

    pub fn icon(&mut self, icon: &'static Icon, b: R, c: C) {
        let key = icon.0.as_ptr() as usize;
        if !self.icons.contains_key(&key) {
            let made = icon
                .0
                .iter()
                .filter_map(|shape| {
                    let (d, fill, stroke) = match shape {
                        Shape::Fill(d) => (*d, true, 0.0),
                        Shape::Line(d, w) => (*d, false, *w),
                        Shape::Both(d, w) => (*d, true, *w),
                    };
                    Some(Path { geo: self.path(d).ok()?, fill, stroke })
                })
                .collect();
            self.icons.insert(key, made);
        }
        unsafe {
            let mut old = Matrix3x2::default();
            self.dc.GetTransform(&mut old);
            let k = b.w / 24.0;
            self.dc.SetTransform(&(Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: b.x, M32: b.y } * old));
            let brush = self.paint(c);
            for p in &self.icons[&key] {
                if p.fill {
                    self.dc.FillGeometry(&p.geo, brush, None);
                }
                if p.stroke > 0.0 {
                    self.dc.DrawGeometry(&p.geo, brush, p.stroke, &self.round);
                }
            }
            self.dc.SetTransform(&old);
        }
    }

    fn path(&self, d: &str) -> Result<ID2D1PathGeometry1> {
        unsafe {
            let geo = self.factory.CreatePathGeometry()?;
            let sink = geo.Open()?;
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            let mut s = Svg { b: d.as_bytes(), i: 0 };
            let (mut x, mut y, mut sx, mut sy) = (0f32, 0f32, 0f32, 0f32);
            let (mut px, mut py) = (0f32, 0f32);
            let mut open = false;
            let mut cmd = b'M';
            let v = |x: f32, y: f32| Vector2 { X: x, Y: y };
            while let Some(c) = s.command(cmd) {
                let rel = c.is_ascii_lowercase();
                let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
                let up = c.to_ascii_uppercase();
                if up != b'M' && up != b'Z' && !open {
                    sink.BeginFigure(v(x, y), D2D1_FIGURE_BEGIN_FILLED);
                    open = true;
                }
                let (mut cx, mut cy) = (None, None);
                match up {
                    b'M' => {
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        }
                        (x, y) = (s.num() + ox, s.num() + oy);
                        (sx, sy) = (x, y);
                        sink.BeginFigure(v(x, y), D2D1_FIGURE_BEGIN_FILLED);
                        open = true;
                    }
                    b'L' => {
                        (x, y) = (s.num() + ox, s.num() + oy);
                        sink.AddLine(v(x, y));
                    }
                    b'H' => {
                        x = s.num() + ox;
                        sink.AddLine(v(x, y));
                    }
                    b'V' => {
                        y = s.num() + oy;
                        sink.AddLine(v(x, y));
                    }
                    b'C' | b'S' => {
                        let (x1, y1) = if up == b'C' { (s.num() + ox, s.num() + oy) } else { (2.0 * x - px, 2.0 * y - py) };
                        let (x2, y2) = (s.num() + ox, s.num() + oy);
                        (x, y) = (s.num() + ox, s.num() + oy);
                        sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: v(x1, y1), point2: v(x2, y2), point3: v(x, y) });
                        (cx, cy) = (Some(x2), Some(y2));
                    }
                    b'Q' => {
                        let (x1, y1) = (s.num() + ox, s.num() + oy);
                        (x, y) = (s.num() + ox, s.num() + oy);
                        sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: v(x1, y1), point2: v(x, y) });
                    }
                    b'A' => {
                        let (rx, ry, rot) = (s.num(), s.num(), s.num());
                        let (large, sweep) = (s.flag(), s.flag());
                        (x, y) = (s.num() + ox, s.num() + oy);
                        sink.AddArc(&D2D1_ARC_SEGMENT {
                            point: v(x, y),
                            size: D2D_SIZE_F { width: rx, height: ry },
                            rotationAngle: rot,
                            sweepDirection: if sweep { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
                            arcSize: if large { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                        });
                    }
                    _ => {
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            open = false;
                        }
                        (x, y) = (sx, sy);
                    }
                }
                (px, py) = (cx.unwrap_or(x), cy.unwrap_or(y));
                cmd = match c {
                    b'M' => b'L',
                    b'm' => b'l',
                    other => other,
                };
            }
            if open {
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
            }
            sink.Close()?;
            Ok(geo)
        }
    }
}

impl Drop for Gfx {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.waitable);
        }
    }
}

fn box_blur(src: &[f32], n: usize, rad: usize) -> Vec<f32> {
    let pass = |src: &[f32], step: usize, line: usize| {
        let mut out = vec![0f32; n * n];
        let k = 1.0 / (2 * rad + 1) as f32;
        for l in 0..n {
            let at = |i: isize| if i < 0 || i >= n as isize { 0.0 } else { src[l * line + i as usize * step] };
            let mut sum: f32 = (-(rad as isize)..=rad as isize).map(at).sum();
            for i in 0..n {
                out[l * line + i * step] = sum * k;
                sum += at(i as isize + rad as isize + 1) - at(i as isize - rad as isize);
            }
        }
        out
    };
    let h = pass(src, 1, n);
    pass(&h, n, 1)
}

struct Svg<'a> {
    b: &'a [u8],
    i: usize,
}
impl Svg<'_> {
    fn skip(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b',' | b'\n' | b'\t') {
            self.i += 1;
        }
    }
    fn command(&mut self, prev: u8) -> Option<u8> {
        self.skip();
        let c = *self.b.get(self.i)?;
        if c.is_ascii_alphabetic() {
            self.i += 1;
            Some(c)
        } else {
            Some(prev)
        }
    }
    fn flag(&mut self) -> bool {
        self.skip();
        let v = self.b.get(self.i) == Some(&b'1');
        self.i += 1;
        v
    }
    fn num(&mut self) -> f32 {
        self.skip();
        let start = self.i;
        let mut dot = false;
        while let Some(&c) = self.b.get(self.i) {
            let ok = c.is_ascii_digit()
                || (c == b'-' || c == b'+') && (self.i == start || matches!(self.b[self.i - 1], b'e' | b'E'))
                || c == b'.' && !dot
                || c == b'e'
                || c == b'E';
            if !ok {
                break;
            }
            dot |= c == b'.';
            self.i += 1;
        }
        let v = std::str::from_utf8(&self.b[start..self.i]).ok().and_then(|s| s.parse().ok());
        if start == self.i {
            self.i += 1;
        }
        v.unwrap_or(0.0)
    }
}
