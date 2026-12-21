//! Signed-distance-field ray marching: primitives, CSG, soft shadows,
//! ambient occlusion and a small PBR-flavoured lighting model.
//!
//! A scene is a pure function `map(p) -> (distance, material)`, so the
//! renderer stays deterministic across tiles and thread counts.

use crate::color::LinearRgb;
use crate::engine::RenderContext;
use crate::noise::clamp01;

#[derive(Clone, Copy, Debug)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
    pub fn dot(self, o: Self) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(self, o: Self) -> Self {
        Self::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }
    pub fn normalize(self) -> Self {
        let l = self.length().max(1e-6);
        self * (1.0 / l)
    }
    pub fn abs(self) -> Self {
        Self::new(self.x.abs(), self.y.abs(), self.z.abs())
    }
    pub fn max_comp(self) -> f32 {
        self.x.max(self.y).max(self.z)
    }
}

impl std::ops::Add for Vec3 {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl std::ops::Sub for Vec3 {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl std::ops::Mul<f32> for Vec3 {
    type Output = Self;
    fn mul(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }
}
impl std::ops::Neg for Vec3 {
    type Output = Self;
    fn neg(self) -> Self {
        self * -1.0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Material {
    /// Position in the active palette gradient.
    pub t: f32,
    pub roughness: f32,
    pub metalness: f32,
    pub emissive: f32,
}

impl Material {
    pub const fn new(t: f32, roughness: f32, metalness: f32) -> Self {
        Self {
            t,
            roughness,
            metalness,
            emissive: 0.0,
        }
    }
    pub const fn glowing(t: f32, emissive: f32) -> Self {
        Self {
            t,
            roughness: 0.4,
            metalness: 0.0,
            emissive,
        }
    }
}

pub type Hit = (f32, Material);

pub fn union(a: Hit, b: Hit) -> Hit {
    if a.0 < b.0 { a } else { b }
}

pub fn smooth_union(a: Hit, b: Hit, k: f32) -> Hit {
    let h = clamp01(0.5 + 0.5 * (b.0 - a.0) / k);
    let d = b.0 * (1.0 - h) + a.0 * h - k * h * (1.0 - h);
    let m = if h > 0.5 { a.1 } else { b.1 };
    (d, m)
}

pub fn subtract(a: Hit, b: Hit) -> Hit {
    if -b.0 > a.0 { (-b.0, a.1) } else { a }
}

pub fn intersect(a: Hit, b: Hit) -> Hit {
    if a.0 > b.0 { a } else { b }
}

pub fn sd_sphere(p: Vec3, r: f32) -> f32 {
    p.length() - r
}

pub fn sd_box(p: Vec3, b: Vec3) -> f32 {
    let q = p.abs() - b;
    Vec3::new(q.x.max(0.0), q.y.max(0.0), q.z.max(0.0)).length() + q.max_comp().min(0.0)
}

pub fn sd_round_box(p: Vec3, b: Vec3, r: f32) -> f32 {
    sd_box(p, b) - r
}

pub fn sd_torus(p: Vec3, major: f32, minor: f32) -> f32 {
    let q = ((p.x * p.x + p.z * p.z).sqrt() - major).hypot(p.y);
    q - minor
}

pub fn sd_cylinder(p: Vec3, h: f32, r: f32) -> f32 {
    ((p.x * p.x + p.z * p.z).sqrt() - r).max(p.y.abs() - h)
}

pub fn sd_capsule(p: Vec3, a: Vec3, b: Vec3, r: f32) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp01(pa.dot(ba) / ba.dot(ba).max(1e-6));
    (pa - ba * h).length() - r
}

pub fn sd_octahedron(p: Vec3, s: f32) -> f32 {
    let p = p.abs();
    (p.x + p.y + p.z - s) * 0.577_350_27
}

pub fn sd_cone(p: Vec3, h: f32, r: f32) -> f32 {
    let q = (p.x * p.x + p.z * p.z).sqrt();
    let d1 = q - r * (1.0 - (p.y + h) / (2.0 * h));
    let d2 = p.y.abs() - h;
    d1.max(d2)
}

pub fn rotate_y(p: Vec3, angle: f32) -> Vec3 {
    let (s, c) = angle.sin_cos();
    Vec3::new(c * p.x + s * p.z, p.y, -s * p.x + c * p.z)
}

pub fn rotate_x(p: Vec3, angle: f32) -> Vec3 {
    let (s, c) = angle.sin_cos();
    Vec3::new(p.x, c * p.y - s * p.z, s * p.y + c * p.z)
}

pub fn rotate_z(p: Vec3, angle: f32) -> Vec3 {
    let (s, c) = angle.sin_cos();
    Vec3::new(c * p.x - s * p.y, s * p.x + c * p.y, p.z)
}

/// A ray-marched scene definition.
pub trait SdfSceneDef: Send + Sync {
    fn map(&self, p: Vec3) -> Hit;
    fn seed(&self) -> u64 {
        0
    }
    fn camera(&self) -> (Vec3, Vec3, f32) {
        (Vec3::new(0.0, 1.6, 5.2), Vec3::new(0.0, 0.6, 0.0), 42.0)
    }
    fn background(&self, ctx: &RenderContext, dir: Vec3) -> LinearRgb {
        let t = clamp01(0.5 + dir.y * 0.9);
        ctx.gradient(0.08 + t * 0.45)
    }
    fn fog(&self) -> f32 {
        0.012
    }
}

fn normal<S: SdfSceneDef>(scene: &S, p: Vec3) -> Vec3 {
    let e = 0.0015;
    let k1 = Vec3::new(1.0, -1.0, -1.0);
    let k2 = Vec3::new(-1.0, -1.0, 1.0);
    let k3 = Vec3::new(-1.0, 1.0, -1.0);
    let k4 = Vec3::new(1.0, 1.0, 1.0);
    (k1 * scene.map(p + k1 * e).0
        + k2 * scene.map(p + k2 * e).0
        + k3 * scene.map(p + k3 * e).0
        + k4 * scene.map(p + k4 * e).0)
        .normalize()
}

fn soft_shadow<S: SdfSceneDef>(scene: &S, origin: Vec3, dir: Vec3) -> f32 {
    let mut result = 1.0f32;
    let mut t = 0.03f32;
    for _ in 0..28 {
        let d = scene.map(origin + dir * t).0;
        if d < 0.001 {
            return 0.0;
        }
        result = result.min(14.0 * d / t);
        t += d.clamp(0.02, 0.35);
        if t > 9.0 {
            break;
        }
    }
    clamp01(result)
}

fn ambient_occlusion<S: SdfSceneDef>(scene: &S, p: Vec3, n: Vec3) -> f32 {
    let mut occlusion = 0.0;
    let mut weight = 1.0;
    for i in 1..=5 {
        let dist = 0.03 * i as f32;
        let d = scene.map(p + n * dist).0;
        occlusion += (dist - d).max(0.0) * weight;
        weight *= 0.72;
    }
    clamp01(1.0 - occlusion * 2.4)
}

/// Render one sample of an SDF scene.
pub fn render<S: SdfSceneDef>(scene: &S, ctx: &RenderContext, u: f32, v: f32) -> LinearRgb {
    let (eye, target, fov_deg) = scene.camera();
    let forward = (target - eye).normalize();
    let right = forward.cross(Vec3::new(0.0, 1.0, 0.0)).normalize();
    let up = right.cross(forward);
    let focal = 1.0 / (fov_deg.to_radians() * 0.5).tan();
    let ndc_x = (u - 0.5) * 2.0 * ctx.aspect();
    let ndc_y = (0.5 - v) * 2.0;
    let dir = (forward * focal + right * ndc_x + up * ndc_y).normalize();

    let mut t = 0.05f32;
    let mut hit: Option<Material> = None;
    for _ in 0..110 {
        let p = eye + dir * t;
        let (d, material) = scene.map(p);
        if d < 0.0012 * t.max(1.0) {
            hit = Some(material);
            break;
        }
        t += d * 0.92;
        if t > 40.0 {
            break;
        }
    }

    let background = scene.background(ctx, dir);
    let Some(material) = hit else {
        return background;
    };
    let p = eye + dir * t;
    let n = normal(scene, p);
    let albedo = ctx.gradient(material.t);
    let view = -dir;

    let light_angle = (crate::noise::hash01(7, 13, scene.seed()) - 0.5) * 0.7;
    let key_dir = rotate_y(Vec3::new(0.55, 0.85, 0.45), light_angle).normalize();
    let fill_dir = Vec3::new(-0.7, 0.25, 0.35).normalize();
    let shadow = soft_shadow(scene, p + n * 0.01, key_dir);
    let ao = ambient_occlusion(scene, p, n);

    let diffuse_key = n.dot(key_dir).max(0.0) * shadow;
    let diffuse_fill = n.dot(fill_dir).max(0.0) * 0.35;
    let sky = 0.30 + 0.30 * (n.y * 0.5 + 0.5);

    let half = (key_dir + view).normalize();
    let shininess = 8.0 + (1.0 - material.roughness) * 140.0;
    let specular = n.dot(half).max(0.0).powf(shininess)
        * shadow
        * (0.25 + material.metalness * 1.1)
        * (1.0 - material.roughness * 0.7);

    let fresnel = (1.0 - n.dot(view).max(0.0)).powf(3.0);
    let env_t = clamp01(0.35 + n.y * 0.55);
    let reflection = ctx.gradient(env_t) * fresnel * (0.15 + material.metalness * 0.85);

    let light = sky * ao + diffuse_key * 1.15 + diffuse_fill;
    let mut color = albedo * light * (1.0 - material.metalness * 0.45)
        + ctx.gradient(0.97) * specular
        + reflection
        + albedo * material.emissive;

    let fog_amount = 1.0 - (-t * scene.fog()).exp();
    color = color.lerp(background, clamp01(fog_amount));
    color
}
