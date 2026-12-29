use gearbox_platform::thread;
use std::collections::HashMap;

use gearbox_packs::assets::Car;
use glam::{Mat4, Quat, Vec3};

use crate::bib::{self, Bib};
use crate::bodywork::Skeleton;
use crate::car_lights;
use crate::frame::{Frame, Lean, Wheel};
use crate::mesh::{DrawList, Instance, Mesh, MeshId, Pass, Shadows, TextureId, Vertex};
use crate::mood::{CASCADES, Cascade};
use crate::paint::paint;
use crate::panels::Panel;
use crate::pilot;
use crate::renderer::Renderer;
use crate::visual::{MatKind, MeshData, Placed, STADIUM_GRASS, SpeedDisplay, VisualWorld};

/// Grass blades fade into the flat grass under them well before this.
const GRASS_RANGE: f32 = 160.0;
/// The numbers on a gate can't be read from further away.
const PANEL_RANGE: f32 = 600.0;
/// Skip parts that would cover less than about a pixel.
const SMALLEST_ANGLE: f32 = 0.0008;
/// Skip shadows of parts smaller than this many shadow pixels.
const SMALLEST_SHADOW: f32 = 1.5;
/// How far a dynamic part may sit from its body's placement and still belong to it.
const SAME_PLACE: f32 = 0.01;

/// How a ghost is told apart from the other cars.
pub struct GhostLook {
    /// The driver's color on a car without a skin, or nothing for the player's.
    pub hue: Option<f32>,
    pub bib: Bib,
    pub opacity: f32,
}

impl GhostLook {
    /// How much of a ghost shows at this many metres from the car it could hide. Measured in pictures of
    /// the game.
    pub fn opacity(metres: f32) -> f32 {
        const MOST: f32 = 0.64;
        const FADE_METRES: f32 = 1.6;
        MOST * (metres / FADE_METRES).min(1.0)
    }
}

/// Where the game draws the body of a car that is at `car`. Only the desert car's is not right there. Its
/// files do not say so: the distances are measured in the game, to a centimetre.
fn drawn_body(model: Car, car: Mat4) -> Mat4 {
    const DESERT: Vec3 = Vec3::new(0.0, 0.05, 0.106);
    if model == Car::Desert { car * Mat4::from_translation(DESERT) } else { car }
}

pub fn body_transform(f: &Frame) -> Mat4 {
    Mat4::from_cols(
        Vec3::from(f.axis(0)).extend(0.0),
        Vec3::from(f.axis(1)).extend(0.0),
        Vec3::from(f.axis(2)).extend(0.0),
        Vec3::from(f.position()).extend(1.0),
    )
}

pub fn lerp_frame(a: &Frame, b: &Frame, t: f32) -> Frame {
    use glam::Mat3;
    if t >= 1.0 {
        return *b;
    }
    if t <= 0.0 || !a.continuous_with(b) {
        return *a;
    }
    let mut f = *a;
    let rot = |f: &Frame| {
        Quat::from_mat3(&Mat3::from_cols(Vec3::from(f.axis(0)), Vec3::from(f.axis(1)), Vec3::from(f.axis(2))))
            .normalize()
    };
    let m = Mat3::from_quat(rot(a).slerp(rot(b), t));
    for (k, c) in [m.x_axis, m.y_axis, m.z_axis].iter().enumerate() {
        f.body[k] = c.x;
        f.body[3 + k] = c.y;
        f.body[6 + k] = c.z;
    }
    for k in 9..22 {
        if !(12..16).contains(&k) {
            f.body[k] = a.body[k] + (b.body[k] - a.body[k]) * t;
        }
    }
    let ang = |x: f32, y: f32| {
        let d = (y - x + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        x + d * t
    };
    // Never morph the old car's wheelbase into the next car at a transform gate.
    if a.model == b.model {
        for (w, (wa, wb)) in f.wheels.iter_mut().zip(a.wheels.iter().zip(&b.wheels)) {
            w.position = std::array::from_fn(|k| wa.position[k] + (wb.position[k] - wa.position[k]) * t);
            w.travel = wa.travel + (wb.travel - wa.travel) * t;
            w.steer = ang(wa.steer, wb.steer);
            w.spin = ang(wa.spin, wb.spin);
        }
    }
    f.rpm = a.rpm + (b.rpm - a.rpm) * t;
    f.reactor_lean = a.reactor_lean.mix(b.reactor_lean, t);
    f.wheel_lean = a.wheel_lean.mix(b.wheel_lean, t);
    f.bodywork = a.bodywork.mix(b.bodywork, t);
    f.lights = a.lights.mix(b.lights, t);
    f.race_ms = a.race_ms + (10.0 * t).round() as i32;
    f
}

/// The soft dark patch under a car.
pub struct ContactShadow {
    quad: MeshId,
    blob: TextureId,
}

impl ContactShadow {
    pub fn new(renderer: &mut Renderer) -> Self {
        let quad = renderer.add_mesh(&Mesh {
            vertices: [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                .map(|(x, z)| Vertex::unlit(Vec3::new(x, 0.0, z), [255; 4]))
                .into_iter()
                .zip([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]])
                .map(|(mut v, uv)| {
                    v.uv = uv;
                    v
                })
                .collect(),
            indices: vec![0, 1, 2, 0, 2, 3],
        });
        let n = 64u32;
        let blob_px: Vec<u8> = (0..n * n)
            .flat_map(|i| {
                let (x, y) = (
                    (i % n) as f32 / (n - 1) as f32 * 2.0 - 1.0,
                    (i / n) as f32 / (n - 1) as f32 * 2.0 - 1.0,
                );
                let r = (x * x + y * y).sqrt();
                let a = ((1.0 - r) / 0.6).clamp(0.0, 1.0);
                [0, 0, 0, (a * a * (3.0 - 2.0 * a) * 255.0) as u8]
            })
            .collect();
        let blob = renderer.add_texture(&blob_px, n, n);
        Self { quad, blob }
    }

    /// Darken a width and a length of the ground around the origin of `place`.
    pub fn under(&self, place: Mat4, [width, length]: [f32; 2], opacity: f32) -> Instance {
        Instance {
            mesh: self.quad,
            texture: self.blob,
            transform: place * Mat4::from_scale(Vec3::new(width, 1.0, length)),
            tint: [1.0, 1.0, 1.0, opacity],
            pass: Pass::Decal,
        }
    }
}

struct VisualPart {
    pass: Pass,
    mesh: MeshId,
    texture: TextureId,
    tint: [f32; 4],
    transform: Mat4,
    center: Vec3,
    radius: f32,
    surroundings: bool,
    dynamic: bool,
    range: f32,
    casts_shadow: bool,
    /// Its place in the lightmap.
    light: Option<[f32; 4]>,
}

impl VisualPart {
    fn instance(&self) -> Instance {
        Instance {
            mesh: self.mesh,
            texture: self.texture,
            transform: self.transform,
            tint: self.tint,
            pass: self.pass,
        }
    }
}

/// A dynamic part and the body that carries it.
struct Carried {
    body: usize,
    offset: Mat4,
    instance: Instance,
}

/// A screen whose picture changes during the race.
struct PanelGpu {
    panel: Panel,
    frames: Vec<TextureId>,
    part: VisualPart,
}

pub struct VisualGpu {
    parts: Vec<VisualPart>,
    panels: Vec<PanelGpu>,
    /// What the screens of podiums show instead of their own picture.
    podium_picture: Option<TextureId>,
    carried: Vec<Carried>,
    initial: Car,
    cars: HashMap<Car, CarGpu>,
    paint: [f32; 3],
    /// Cars have their headlights on.
    is_night: bool,
    characters: HashMap<char, TextureId>,
}

struct CarGpu {
    body: Vec<Instance>,
    wheels: Vec<WheelGpu>,
    /// The moving parts of the body, by the joint that moves each.
    moving: Vec<(usize, Vec<Instance>)>,
    skeleton: Skeleton,
    exhaust: Option<Vec3>,
    /// The parts of the seated driver.
    driver: Vec<Instance>,
    display: SpeedDisplay,
    /// The meshes of the cells for characters, if the car has them.
    cells: Vec<Option<MeshId>>,
}

struct WheelGpu {
    pivot: Vec3,
    hubs: Vec<Instance>,
    parts: Vec<Instance>,
    reactor: Option<ReactorGpu>,
}

struct ReactorGpu {
    pivot: Vec3,
    reach: f32,
    parts: Vec<Instance>,
}

impl ReactorGpu {
    /// The disc faces away from the car. Both sides lean as mirror images.
    fn pose(&self, lean: Lean) -> Mat4 {
        let side = self.pivot.x.signum();
        Mat4::from_translation(self.pivot)
            * Mat4::from_rotation_y(side * lean.yaw)
            * Mat4::from_rotation_z(-side * lean.roll)
            * Mat4::from_translation(-self.pivot)
    }

    /// Flames leave from the middle of the disc's face. `pose` places the disc in the car.
    fn nozzle(&self, pose: Mat4) -> Nozzle {
        let outwards = Vec3::X * self.pivot.x.signum();
        Nozzle {
            at: pose.transform_point3(self.pivot + outwards * self.reach),
            towards: pose.transform_vector3(outwards),
        }
    }
}

/// Where flames leave a car, in its own frame.
#[derive(Clone, Copy, Debug)]
pub struct Nozzle {
    pub at: Vec3,
    pub towards: Vec3,
}

/// Where the parts of a wheel are, in the car's frame.
struct WheelPoses {
    hub: Mat4,
    tire: Mat4,
    reactor: Mat4,
}

impl WheelGpu {
    /// The wheel on the outside of a turn steers less.
    fn shown_steer(&self, steer: f32) -> f32 {
        const OUTSIDE: f32 = 0.75;
        if steer * self.pivot.x < 0.0 { steer * OUTSIDE } else { steer }
    }

    /// Everything steers and travels with the hub. Only the tire spins, and in
    /// the air a reactor boost leans it too.
    fn poses(&self, wheel: Wheel, tire_lean: Lean, reactor_lean: Lean) -> WheelPoses {
        let to_pivot = Mat4::from_translation(self.pivot);
        let from_pivot = Mat4::from_translation(-self.pivot);
        let hub = Mat4::from_translation(Vec3::Y * wheel.travel)
            * to_pivot
            * Mat4::from_rotation_y(self.shown_steer(wheel.steer))
            * from_pivot;
        let lean = |lean| self.reactor.as_ref().map_or(Mat4::IDENTITY, |reactor| reactor.pose(lean));
        let spin = to_pivot * Mat4::from_rotation_x(wheel.spin) * from_pivot;
        WheelPoses { hub, tire: hub * lean(tire_lean) * spin, reactor: hub * lean(reactor_lean) }
    }

    fn poses_in(&self, frame: &Frame, index: usize) -> WheelPoses {
        self.poses(frame.wheels[index], frame.wheel_lean, frame.reactor_lean)
    }
}

fn segment_lit(speed: usize, segment: usize) -> bool {
    // Top, upper left/right, middle, lower left/right, bottom.
    const DIGITS: [u8; 10] = [0x77, 0x24, 0x5d, 0x6d, 0x2e, 0x6b, 0x7b, 0x25, 0x7f, 0x6f];
    let digit = speed / [100, 10, 1][segment / 8] % 10;
    DIGITS[digit] & (1 << (segment % 8)) != 0
}

fn gameplay_tint(g: Option<u8>) -> [f32; 3] {
    match g {
        None | Some(0) => [1.0, 1.0, 1.0],
        Some(1..=3 | 10 | 11 | 16..=19) => [1.0, 0.84, 0.66],
        Some(8 | 20..=23) => [0.80, 0.96, 0.95],
        _ => [0.88, 0.84, 1.0],
    }
}

fn part_sphere(m: &MeshData, first: u32, count: u32) -> (Vec3, f32) {
    let idx = &m.indices[first as usize..(first + count) as usize];
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for &i in idx {
        let p = Vec3::from(m.vertices[i as usize].pos);
        lo = lo.min(p);
        hi = hi.max(p);
    }
    if lo.x > hi.x {
        return (Vec3::ZERO, 0.0);
    }
    ((lo + hi) * 0.5, (hi - lo).length() * 0.5)
}

impl VisualGpu {
    pub fn upload(r: &mut Renderer, v: &VisualWorld) -> Self {
        let textures: Vec<Option<TextureId>> = v
            .textures
            .iter()
            .map(|t| {
                t.as_ref().map(|t| {
                    let mips: Vec<&[u8]> = t.mips.iter().map(Vec::as_slice).collect();
                    r.add_texture_layers(t.format, [t.width, t.height], t.layers, &mips)
                })
            })
            .collect();
        let mut surfaces = HashMap::new();
        let looks: Vec<TextureId> = v
            .materials
            .iter()
            .map(|material| {
                let find = |texture: Option<usize>| texture.and_then(|t| textures.get(t).copied().flatten());
                let color = find(material.texture).unwrap_or(TextureId(0));
                let maps = [material.rough, material.bumps].map(find);
                let pattern = material.pattern.and_then(|(texture, laid)| Some((find(Some(texture))?, laid)));
                if maps == [None; 2] && pattern.is_none() {
                    return color;
                }
                let key = (color, maps, pattern.map(|(texture, _)| texture));
                *surfaces.entry(key).or_insert_with(|| r.add_surface(color, maps, pattern))
            })
            .collect();
        let mut ids: Vec<Vec<MeshId>> = Vec::with_capacity(v.meshes.len());
        let mut spheres: Vec<Vec<(Vec3, f32)>> = Vec::with_capacity(v.meshes.len());
        for m in &v.meshes {
            let parts: Vec<(u32, u32)> = m.parts.iter().map(|p| (p.0, p.1)).collect();
            spheres.push(parts.iter().map(|&(f, c)| part_sphere(m, f, c)).collect());
            ids.push(if m.indices.is_empty() {
                Vec::new()
            } else {
                r.add_mesh_parts(&m.vertices, &m.indices, &parts)
            });
        }
        // Without a mood, the light doesn't set the map apart from what is around it.
        let dim_surroundings = r.light().is_none();
        let look = |p: &Placed| -> Option<(MeshId, TextureId, [f32; 4])> {
            let mesh = *ids.get(p.mesh)?.get(p.part)?;
            let mat = v.materials.get(p.material);
            if mat.is_some_and(|m| m.kind == MatKind::Skip) {
                return None;
            }
            let tex = looks.get(p.material).copied().unwrap_or(TextureId(0));
            let base = mat.map_or([1.0; 4], |m| m.base);
            let kind = mat.map(|m| m.kind);
            let g = if matches!(kind, Some(MatKind::Holo | MatKind::Glow)) {
                [1.0; 3]
            } else {
                gameplay_tint(mat.and_then(|m| m.gameplay))
            };
            let uses_alpha = matches!(
                kind,
                Some(
                    MatKind::Glass
                        | MatKind::Water
                        | MatKind::Holo
                        | MatKind::Glow
                        | MatKind::Screen
                        | MatKind::Custom
                        | MatKind::Projected
                        | MatKind::Overlaid
                )
            );
            let mut tint = [
                base[0] * g[0],
                base[1] * g[1],
                base[2] * g[2],
                if uses_alpha || base[3] >= STADIUM_GRASS { base[3] } else { 1.0 },
            ];
            if p.surroundings && dim_surroundings {
                for c in &mut tint[..3] {
                    *c *= 0.55;
                }
            }
            Some((mesh, tex, tint))
        };
        let mut parts = Vec::with_capacity(v.placed.len());
        let mut panels = Vec::new();
        for p in &v.placed {
            let Some((mesh, texture, tint)) = look(p) else { continue };
            let (c, rad) = spheres[p.mesh][p.part];
            let scale = p
                .transform
                .x_axis
                .truncate()
                .length()
                .max(p.transform.y_axis.truncate().length())
                .max(p.transform.z_axis.truncate().length());
            let pass = match v.materials.get(p.material).map(|m| m.kind) {
                Some(MatKind::Terrain) => Pass::Terrain,
                Some(MatKind::Projected) => Pass::Projected,
                Some(MatKind::Overlaid) => Pass::Overlaid,
                Some(MatKind::Custom) => Pass::Custom,
                Some(MatKind::Screen) => Pass::Screen,
                Some(MatKind::Cutout) => Pass::Cutout,
                Some(MatKind::Decal) => Pass::Decal,
                Some(MatKind::Blades) => Pass::Blades,
                Some(MatKind::Plants) => Pass::Plants,
                Some(MatKind::Glass) => Pass::Glass,
                Some(MatKind::Water) => Pass::Water,
                Some(MatKind::Holo) => Pass::Holo,
                Some(MatKind::Glow) => Pass::Glow,
                _ => Pass::Opaque,
            };
            let mut part = VisualPart {
                casts_shadow: pass.casts_shadow(),
                pass,
                mesh,
                texture,
                tint,
                transform: p.transform,
                center: p.transform.transform_point3(c),
                radius: rad * scale,
                surroundings: p.surroundings,
                dynamic: p.dynamic,
                light: p.patch.and_then(|patch| v.light_places.get(&patch)).copied(),
                range: if matches!(pass, Pass::Blades | Pass::Plants) {
                    GRASS_RANGE
                } else {
                    rad * scale / SMALLEST_ANGLE
                },
            };
            if let Some((panel, frames)) = v.materials.get(p.material).and_then(|m| m.panel.as_ref()) {
                let frames = frames.iter().map(|&frame| textures[frame].unwrap_or(TextureId(0))).collect();
                part.range = part.range.min(PANEL_RANGE);
                panels.push(PanelGpu { panel: *panel, frames, part });
                continue;
            }
            parts.push(part);
        }
        let key = |p: &VisualPart| (p.instance().pass(), p.mesh, p.texture);
        parts.sort_by_key(key);
        let lights: Vec<_> = parts.iter().map(|part| part.light.unwrap_or_default()).collect();
        // A car alone can come while its map is shown, whose parts stay.
        if !parts.is_empty() {
            r.set_statics(&parts.iter().map(VisualPart::instance).collect::<Vec<_>>(), &lights);
        }
        let part = |p: &Placed| {
            let (mesh, texture, tint) = look(p)?;
            let pass = match v.materials[p.material].kind {
                MatKind::Paint => Pass::Paint,
                MatKind::Recolored => Pass::Recolored,
                MatKind::Metal => Pass::Metal,
                _ => Pass::Auto,
            };
            Some(Instance { mesh, texture, tint, transform: p.transform, pass })
        };
        let lamps = |p: &Placed| {
            let texture = textures.get(v.materials[p.material].lamps?).copied().flatten()?;
            Some(Instance { texture, pass: Pass::Lamps, ..part(p)? })
        };
        let all = |placed: &[Placed]| -> Vec<Instance> {
            placed.iter().flat_map(|p| [part(p), lamps(p)]).flatten().collect()
        };
        let poses = v.driver.as_ref().map(|driver| pilot::add_poses(r, driver)).unwrap_or_default();
        let cars = v
            .cars
            .iter()
            .map(|(&model, c)| {
                let body = all(&c.body);
                let wheels = c
                    .wheels
                    .iter()
                    .map(|w| WheelGpu {
                        pivot: w.pivot,
                        hubs: all(&w.hubs),
                        parts: all(&w.parts),
                        reactor: w.reactor.as_ref().map(|r| ReactorGpu {
                            pivot: r.pivot,
                            reach: r.reach,
                            parts: all(&r.parts),
                        }),
                    })
                    .collect();
                let moving = c.moving.iter().map(|(joint, parts)| (*joint, all(parts))).collect();
                let skeleton = Skeleton::new(c.joints.clone());
                let cell = |cell: &Mesh| (!cell.indices.is_empty()).then(|| r.add_mesh(cell));
                let cells = c.cells.iter().map(cell).collect();
                let pose = poses.get(usize::from(model != Car::Sport));
                let seated =
                    |seat| pose.into_iter().flatten().map(move |&part| Instance { transform: seat, ..part });
                let driver = c.seat.into_iter().flat_map(seated).collect();
                let display = c.display.clone();
                (model, CarGpu { body, wheels, moving, skeleton, exhaust: c.exhaust, driver, display, cells })
            })
            .collect();
        let characters = v
            .characters
            .iter()
            .map(|(&character, picture)| {
                let mips: Vec<&[u8]> = picture.mips.iter().map(Vec::as_slice).collect();
                let size = [picture.width, picture.height];
                (character, r.add_texture_layers(picture.format, size, picture.layers, &mips))
            })
            .collect();
        Self {
            parts,
            panels,
            podium_picture: None,
            carried: Vec::new(),
            initial: v.initial,
            cars,
            paint: paint(0.0),
            is_night: v.is_night,
            characters,
        }
    }

    /// Paint the cars without a skin in a hue from 0 to 1.
    pub fn set_hue(&mut self, hue: f32) {
        self.paint = paint(hue);
    }

    /// Hand dynamic parts over to the moving bodies at the same `placements`.
    /// From then on only [`Self::draw_carried`] draws them.
    pub fn carry(&mut self, placements: &[Mat4]) {
        let carry = |part: &mut VisualPart| {
            let body = placements.iter().position(|placement| same_place(placement, &part.transform))?;
            // The uploaded copy stays in the static buffer but is never in range.
            part.range = f32::NEG_INFINITY;
            Some(Carried {
                body,
                offset: placements[body].inverse() * part.transform,
                instance: part.instance(),
            })
        };
        self.carried = self.parts.iter_mut().filter(|part| part.dynamic).filter_map(carry).collect();
    }

    /// Show a picture that something else draws on the screens of podiums.
    pub fn show_on_podiums(&mut self, renderer: &mut Renderer, picture: &wgpu::Texture) {
        self.podium_picture = Some(renderer.add_picture(picture, self.podium_picture));
    }

    /// How many parts [`Self::carry`] matched.
    pub fn carried(&self) -> usize {
        self.carried.len()
    }

    pub fn draw_carried(&self, d: &mut DrawList, poses: &[Mat4]) {
        d.instances.extend(
            self.carried
                .iter()
                .map(|part| Instance { transform: poses[part.body] * part.offset, ..part.instance }),
        );
    }

    /// Queue the map parts inside the view, with the screens as they are at a time of the race.
    pub fn visible(&self, d: &mut DrawList, view_proj: &Mat4, eye: Vec3, surroundings: bool, race_ms: i32) {
        let planes = frustum(view_proj);
        let shown = |p: &VisualPart| {
            (surroundings || !p.surroundings)
                && p.center.distance(eye) <= p.range + p.radius
                && planes.iter().all(|pl| pl.truncate().dot(p.center) + pl.w >= -p.radius)
        };
        d.statics.extend((0u32..).zip(&self.parts).filter(|(_, p)| shown(p)).map(|(i, _)| i));
        d.instances.extend(self.panels.iter().filter(|screen| shown(&screen.part)).map(|screen| {
            Instance {
                texture: self
                    .podium_picture
                    .filter(|_| screen.panel == Panel::Podium)
                    .unwrap_or(screen.frames[screen.panel.cell(race_ms)]),
                ..screen.part.instance()
            }
        }));
    }

    /// The map parts that stay where they are and hide what is behind them, for [`Renderer::trace`].
    pub fn solid(&self) -> Vec<u32> {
        let is_solid = |part: &VisualPart| part.casts_shadow && part.range >= 0.0;
        (0u32..).zip(&self.parts).filter(|(_, part)| is_solid(part)).map(|(number, _)| number).collect()
    }

    /// Queue the shadows of the map parts around the camera.
    pub fn cast_shadows(&self, d: &mut DrawList, cascades: [Cascade; CASCADES], redraws_far: bool) {
        let is_drawn = [true, true, redraws_far];
        let statics = thread::scope(|scope| {
            std::array::from_fn(|k| is_drawn[k].then(|| scope.spawn(move || self.casters(&cascades[k]))))
                .map(|casters| casters.map(|casters| casters.join().expect("shadow culling")))
        });
        d.shadows = Some(Shadows { cascades, statics });
    }

    fn casters(&self, cascade: &Cascade) -> Vec<u32> {
        let planes = frustum(&cascade.view_proj);
        let casts = |p: &VisualPart| {
            p.casts_shadow
                && p.radius > SMALLEST_SHADOW * cascade.texel
                && p.range >= 0.0
                && planes.iter().all(|pl| pl.truncate().dot(p.center) + pl.w >= -p.radius)
        };
        (0u32..).zip(&self.parts).filter(|(_, p)| casts(p)).map(|(i, _)| i).collect()
    }

    /// Whether it has this kind of car.
    pub fn has_car(&self, model: Car) -> bool {
        self.cars.contains_key(&model)
    }

    /// Queue a car as a ghost: its outside is seen through and hides what is inside. The driver is one
    /// of `drivers`.
    pub fn draw_ghost(
        &self,
        d: &mut DrawList,
        ground: &ContactShadow,
        body: Mat4,
        frame: &Frame,
        drivers: &Self,
        look: &GhostLook,
    ) {
        let first = d.instances.len();
        self.draw_car(d, ground, body, Some(frame), None, 0.0);
        drivers.draw_driver(d, body, frame);
        self.draw_bib(d, body, frame, &look.bib, 1.0);
        let paint = look.hue.map(paint);
        let mut shapes = Vec::new();
        for part in d.instances[first..].iter_mut().filter(|part| part.pass != Pass::Lamps) {
            if let (Pass::Recolored, Some([red, green, blue])) = (part.pass, paint) {
                part.tint = [red, green, blue, 1.0];
            }
            part.tint[3] = look.opacity;
            if part.pass == Pass::Decal {
                part.pass = Pass::GhostDecal;
                continue;
            }
            part.pass = Pass::Ghost;
            shapes.push(Instance { pass: Pass::GhostShape, ..*part });
        }
        d.instances.append(&mut shapes);
    }

    /// Queue the driver in the seat of a car.
    pub fn draw_driver(&self, d: &mut DrawList, car: Mat4, frame: &Frame) {
        let parts = self.cars.get(&frame.model).map_or(&[][..], |model| &model.driver);
        let car = drawn_body(frame.model, car);
        d.instances.extend(parts.iter().map(|part| Instance { transform: car * part.transform, ..*part }));
    }

    /// Write the letters and the number on the back of a car.
    pub fn draw_bib(&self, d: &mut DrawList, car: Mat4, frame: &Frame, bib: &Bib, opacity: f32) {
        let Some(model) = self.cars.get(&frame.model) else { return };
        self.write(d, drawn_body(frame.model, car), &model.cells[..bib::BACK], &bib.characters(), opacity);
    }

    fn write(
        &self,
        d: &mut DrawList,
        car: Mat4,
        cells: &[Option<MeshId>],
        characters: &[char],
        opacity: f32,
    ) {
        for (cell, character) in cells.iter().zip(characters) {
            let (Some(mesh), Some(&texture)) = (*cell, self.characters.get(character)) else { continue };
            d.instances.push(Instance {
                mesh,
                texture,
                transform: car,
                tint: [1.0, 1.0, 1.0, opacity],
                pass: Pass::Decal,
            });
        }
    }

    /// Darken the ground under a car, and more where its wheels stand on it.
    pub fn shade_ground(
        &self,
        d: &mut DrawList,
        ground: &ContactShadow,
        place: Mat4,
        model: Car,
        shadow: f32,
        wheel_shadow: impl Fn(usize) -> f32,
    ) {
        let Some(car) = self.cars.get(&model) else { return };
        let mut contact = |x: f32, z: f32, size: [f32; 2], opacity: f32| {
            let place = place * Mat4::from_translation(Vec3::new(x, 0.045, z));
            d.instances.push(ground.under(place, size, opacity));
        };
        contact(0.0, 0.12, [1.65, 2.95], 0.79 * shadow);
        for (i, wheel) in car.wheels.iter().enumerate() {
            let shadow = wheel_shadow(i);
            if shadow > 0.0 {
                contact(wheel.pivot.x, wheel.pivot.z, [0.45, 0.58], 0.66 * shadow);
            }
        }
    }

    /// Queue a car, or return false when its model is unavailable.
    pub fn draw_car(
        &self,
        d: &mut DrawList,
        ground: &ContactShadow,
        body: Mat4,
        frame: Option<&Frame>,
        tint_rgba: Option<[f32; 4]>,
        shadow: f32,
    ) -> bool {
        let model = frame.map_or(self.initial, |f| f.model);
        let Some(v) = self.cars.get(&model).filter(|c| !c.body.is_empty()) else { return false };
        if shadow > 0.0 {
            let touches = |i: usize| frame.is_some_and(|f| f.race_ms <= 0 || f.wheels[i].contact);
            self.shade_ground(d, ground, body, model, shadow, |i| f32::from(u8::from(touches(i))));
        }
        let mix = |t: [f32; 4]| match tint_rgba {
            Some(k) => {
                [t[0] * 0.35 + k[0] * 0.65, t[1] * 0.35 + k[1] * 0.65, t[2] * 0.35 + k[2] * 0.65, k[3]]
            }
            None => t,
        };
        let [red, green, blue] = self.paint;
        let lights = car_lights::tints(frame, self.is_night);
        let color = |part: &Instance| match part.pass {
            Pass::Recolored => [red, green, blue, 1.0],
            _ => part.tint,
        };
        let shell = drawn_body(model, body);
        if tint_rgba.is_none()
            && let Some(f) = frame
        {
            let speed = f.speed_kmh().round().clamp(0.0, 999.0) as usize;
            let digits: Vec<char> = format!("{speed:>3}").chars().collect();
            self.write(d, shell, &v.cells[bib::BACK..], &digits, 1.0);
            let lit = (0..).zip(&v.display).filter(|&(index, _)| segment_lit(speed, index));
            let light = car_lights::digits(f).powf(1.0 / 2.2);
            for (corners, [red, green, blue, _]) in lit.flat_map(|(_, triangles)| triangles) {
                let [red, green, blue] =
                    (Vec3::new(*red as f32, *green as f32, *blue as f32) * light).to_array();
                let color = [red as u8, green as u8, blue as u8, 255];
                d.tris.extend(corners.map(|p| Vertex::unlit(shell.transform_point3(p), color)));
            }
        }
        let mut draw = |parts: &[Instance], pose: Mat4| {
            // A tinted car is a plain shape.
            let (lamps, parts): (Vec<_>, Vec<_>) = parts.iter().partition(|part| part.pass == Pass::Lamps);
            if tint_rgba.is_none() {
                d.instances.extend(lamps.into_iter().flat_map(|lamp: &Instance| {
                    let transform = pose * lamp.transform;
                    lights.clone().map(move |tint| Instance { transform, tint, ..*lamp })
                }));
            }
            d.instances.extend(parts.into_iter().map(|p| Instance {
                transform: pose * p.transform,
                tint: mix(color(p)),
                pass: if tint_rgba.is_some() { Pass::Glass } else { p.pass },
                ..*p
            }));
        };
        draw(&v.body, shell);
        let mut hubs = [Mat4::IDENTITY; 4];
        for (i, wheel) in v.wheels.iter().enumerate() {
            let poses = frame.map_or_else(
                || wheel.poses(Wheel::default(), Lean::default(), Lean::default()),
                |frame| wheel.poses_in(frame, i),
            );
            hubs[i] = poses.hub;
            draw(&wheel.hubs, body * poses.hub);
            draw(&wheel.parts, body * poses.tire);
            if let Some(reactor) = &wheel.reactor {
                draw(&reactor.parts, body * poses.reactor);
            }
        }
        let (bodywork, steer) = frame.map_or_else(Default::default, |f| (f.bodywork, f.wheels[0].steer));
        let poses = v.skeleton.poses(bodywork, steer, hubs);
        for (joint, parts) in &v.moving {
            draw(parts, shell * poses[*joint]);
        }
        true
    }

    pub fn reactors(&self, frame: &Frame) -> Vec<Nozzle> {
        let wheels = self.cars.get(&frame.model).map_or(&[][..], |car| &car.wheels);
        let nozzle = |(index, wheel): (usize, &WheelGpu)| {
            Some(wheel.reactor.as_ref()?.nozzle(wheel.poses_in(frame, index).reactor))
        };
        wheels.iter().enumerate().filter_map(nozzle).collect()
    }

    pub fn exhaust(&self, frame: &Frame) -> Option<Nozzle> {
        let at = self.cars.get(&frame.model)?.exhaust?;
        Some(Nozzle { at, towards: Vec3::NEG_Z })
    }
}

fn same_place(placement: &Mat4, part: &Mat4) -> bool {
    let turned = |m: &Mat4| [m.x_axis, m.y_axis, m.z_axis].map(|axis| axis.normalize_or_zero());
    placement.w_axis.distance(part.w_axis) < SAME_PLACE
        && turned(placement).iter().zip(turned(part)).all(|(a, b)| a.distance(b) < SAME_PLACE)
}

fn frustum(vp: &Mat4) -> [glam::Vec4; 5] {
    let r = [vp.row(0), vp.row(1), vp.row(2), vp.row(3)];
    let mut p = [r[3] + r[0], r[3] - r[0], r[3] + r[1], r[3] - r[1], r[3] - r[2]];
    for q in &mut p {
        *q /= q.truncate().length();
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ghost_fades_near_the_car_it_could_hide() {
        assert_eq!(GhostLook::opacity(0.0), 0.0);
        assert!(GhostLook::opacity(0.8) < GhostLook::opacity(1.6));
        assert_eq!(GhostLook::opacity(1.6), GhostLook::opacity(50.0));
    }

    #[test]
    fn parts_match_a_body_by_place_and_heading_but_not_by_scale() {
        let placement =
            Mat4::from_rotation_translation(Quat::from_rotation_y(0.7), Vec3::new(900.0, 40.0, 700.0));
        assert!(same_place(&placement, &(placement * Mat4::from_scale(Vec3::splat(2.0)))));
        assert!(!same_place(&placement, &(placement * Mat4::from_translation(Vec3::X))));
        assert!(!same_place(&placement, &(placement * Mat4::from_rotation_y(0.1))));
    }

    #[test]
    fn everything_steers_and_travels_but_only_tires_spin() {
        let pivot = Vec3::new(-0.8, 0.4, -1.4);
        let wheel = front_wheel(pivot);
        let moved =
            Wheel { travel: -0.075, steer: 0.4, spin: std::f32::consts::FRAC_PI_2, ..Default::default() };
        let WheelPoses { hub, tire, reactor } = wheel.poses(moved, Lean::default(), Lean::default());
        for pose in [hub, tire, reactor] {
            assert!(pose.transform_point3(pivot).abs_diff_eq(pivot - 0.075 * Vec3::Y, 1e-5));
        }
        assert_eq!(hub.transform_vector3(Vec3::Y), Vec3::Y);
        assert!(reactor.abs_diff_eq(hub, 1e-5));
        assert!(tire.transform_vector3(Vec3::Y).abs_diff_eq(hub.transform_vector3(Vec3::Z), 1e-5));
    }

    #[test]
    fn a_boost_up_leans_both_sides_down_and_the_gas_leans_them_back() {
        let lean = Lean { roll: 0.4, yaw: 0.4 };
        for side in [-1.0, 1.0] {
            let wheel = front_wheel(Vec3::new(0.8 * side, 0.4, 1.4));
            let poses = wheel.poses(Wheel::default(), lean, lean);
            for pose in [poses.tire, poses.reactor] {
                let outwards = pose.transform_vector3(Vec3::X * side);
                assert!(outwards.x * side > 0.5 && outwards.y < -0.3 && outwards.z < -0.3, "{outwards}");
            }
            let nozzle = wheel.reactor.as_ref().unwrap().nozzle(poses.reactor);
            assert!(nozzle.towards.y < -0.3 && nozzle.at.x * side > 0.8);
        }
    }

    fn front_wheel(pivot: Vec3) -> WheelGpu {
        let reactor = Some(ReactorGpu { pivot, reach: 0.2, parts: vec![] });
        WheelGpu { pivot, parts: vec![], hubs: vec![], reactor }
    }

    #[test]
    fn switches_keep_their_own_wheelbase_and_respawns_reset_follow() {
        use crate::camera::Car as Focus;
        let mut a = Frame { model: Car::Snow, ..crate::frame::still() };
        a.body[18] = 20.0;
        let mut b = Frame { model: Car::Rally, ..a };
        b.wheels[0].travel = 0.1;
        b.body[16] = 20.0;
        b.body[18] = 0.0;
        let half = lerp_frame(&a, &b, 0.5);
        assert_eq!(half.model, a.model);
        assert_eq!(half.wheels, a.wheels);
        assert_eq!(lerp_frame(&a, &b, 1.0).model, b.model);
        let turn = Focus::from_frame(&b).chase(&[a, b], 0.0);
        assert!(turn.forward.z > turn.forward.x && turn.forward.x > 0.0);
        b.body[9] = 100.0;
        assert_eq!(lerp_frame(&a, &b, 0.9).position(), a.position());
        let respawn = Focus::from_frame(&b).chase(&[a, b], 0.0);
        assert!(respawn.forward.abs_diff_eq(Vec3::X, 1e-5));
    }
}
