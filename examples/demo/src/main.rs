//! TorEngine демо (Фазы 2–4): bevy_ecs-мир + SoA-физика + GPU-driven рендер
//! (2D-спрайты и 3D-кубы через compute-куллинг), fixed timestep с интерполяцией.
//! Remote Protocol включается фичей `remote-protocol` (dev-сборки, не релиз).

use std::sync::Arc;
use std::time::Instant;

use bevy_ecs::prelude::*;
use torengine_core::{FixedClock, PhysicsBody, Renderable, Transform, Velocity, WorldWrap};
use torengine_render::{Camera, InstanceData};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

#[cfg(feature = "remote-protocol")]
use torengine_remote::{port_from_env, WorldCommand};

struct App {
    window: Option<Arc<Window>>,
    surface: Option<wgpu::Surface<'static>>,
    renderer: Option<torengine_render::Renderer>,
    world: WorldWrap,
    clock: FixedClock,
    last_frame: Instant,
    keys: std::collections::HashSet<KeyCode>,
    cam_pos: [f32; 3],
    cam_angle: f32,
    view_mode_3d: bool,
    frame_ms: f32,
    #[cfg(feature = "remote-protocol")]
    remote_queue: torengine_remote::CommandQueue,
}

impl App {
    fn new() -> Self {
        let mut app = Self {
            window: None,
            surface: None,
            renderer: None,
            world: WorldWrap::new(),
            clock: FixedClock::default(),
            last_frame: Instant::now(),
            keys: std::collections::HashSet::new(),
            cam_pos: [0.0, 0.0, 8.0],
            cam_angle: 0.0,
            view_mode_3d: false,
            frame_ms: 0.0,
            #[cfg(feature = "remote-protocol")]
            remote_queue: torengine_remote::new_queue(),
        };
        app.populate_demo_scene();
        app
    }

    /// Демо-сцена: 40 падающих тел (SoA) — 2D-спрайты сверху, 3D-кубы снизу.
    fn populate_demo_scene(&mut self) {
        for i in 0..40u32 {
            let x = -4.0 + (i as f32 % 10.0) * 0.9;
            let y = 2.5 + (i as f32 / 10.0) * 0.9;
            let is_3d = i >= 20;
            let z = if is_3d { -1.0 } else { 0.0 };
            let slot =
                self.world
                    .physics
                    .spawn([x, y, z], [0.1 * ((i % 3) as f32 - 1.0), 0.0, 0.0], 1.0);
            let tint = if is_3d {
                [0.9, 0.5, 0.2, 1.0]
            } else {
                [0.3, 0.8, 0.6, 1.0]
            };
            self.world.ecs.spawn((
                Transform::new(x, y, z),
                Velocity {
                    v: [0.05 * (i as f32 - 20.0) / 10.0, 0.0, 0.0],
                },
                Renderable {
                    mesh_id: 0,
                    tint,
                    is_3d,
                },
                PhysicsBody { slot },
            ));
        }
    }

    fn camera(&self) -> Camera {
        let (w, h) = self
            .window
            .as_ref()
            .map(|win| {
                let s = win.inner_size();
                (s.width.max(1) as f32, s.height.max(1) as f32)
            })
            .unwrap_or((800.0, 600.0));
        let aspect = w / h;
        if self.view_mode_3d {
            // Перспектива: камера на cam_pos, смотрит в -Z с лёгким наклоном.
            let proj = torengine_render::perspective(aspect, 1.0, 0.1, 100.0);
            let view = torengine_render::mul(
                &torengine_render::translation(
                    -self.cam_pos[0],
                    -self.cam_pos[1],
                    -self.cam_pos[2],
                ),
                &torengine_render::rot_z(self.cam_angle),
            );
            Camera {
                view_proj: torengine_render::mul(&proj, &view),
            }
        } else {
            Camera {
                view_proj: torengine_render::ortho_2d(5.0 * aspect.max(0.6), 5.0),
            }
        }
    }

    fn collect_instances(&mut self) -> (Vec<InstanceData>, Vec<InstanceData>) {
        let mut sprites = Vec::new();
        let mut meshes = Vec::new();
        let mut q = self.world.ecs.query::<(Entity, &Transform, &Renderable)>();
        for (e, t, r) in q.iter(&self.world.ecs) {
            let pos = self.world.render_pos(e, self.clock.alpha).unwrap_or(t.pos);
            let model = torengine_render::mul(
                &torengine_render::translation(pos[0], pos[1], pos[2]),
                &torengine_render::mul(
                    &torengine_render::rot_z(t.rot_z),
                    &torengine_render::scale(t.scale, t.scale, t.scale),
                ),
            );
            let inst = InstanceData {
                model,
                tint: r.tint,
            };
            if r.is_3d {
                meshes.push(inst);
            } else {
                sprites.push(inst);
            }
        }
        (sprites, meshes)
    }

    #[cfg(feature = "remote-protocol")]
    fn drain_remote(&mut self) {
        let mut cmds = std::mem::take(&mut *self.remote_queue.lock().expect("remote queue"));
        for cmd in cmds.drain(..) {
            match cmd {
                WorldCommand::SpawnEntity { components, reply } => {
                    let _ = reply.send(self.remote_spawn(&components));
                }
                WorldCommand::DespawnEntity { entity, reply } => {
                    let _ = reply.send(self.remote_despawn(&entity));
                }
                WorldCommand::Query {
                    archetype,
                    limit,
                    reply,
                } => {
                    let _ = reply.send(self.remote_query(&archetype, limit));
                }
                WorldCommand::ComponentGet {
                    entity,
                    component,
                    reply,
                } => {
                    let _ = reply.send(self.remote_component_get(&entity, &component));
                }
                WorldCommand::ComponentSet {
                    entity,
                    component,
                    fields,
                    reply,
                } => {
                    let _ = reply.send(self.remote_component_set(&entity, &component, &fields));
                }
                WorldCommand::EntityList { filter, reply } => {
                    let _ = reply.send(self.remote_entity_list(filter.as_deref()));
                }
                WorldCommand::SimControl {
                    action,
                    fixed_dt,
                    reply,
                } => {
                    let _ = reply.send(self.remote_sim_control(&action, fixed_dt));
                }
                WorldCommand::PerfSnapshot { reply } => {
                    let _ = reply.send(Ok(serde_json::json!({
                        "tick": self.world.tick,
                        "frame_ms": self.frame_ms,
                        "fixed_dt": self.clock.dt,
                        "paused": self.clock.paused,
                        "alpha": self.clock.alpha,
                        "physics_bodies": self.world.physics.active_count(),
                        "entities": self.world.ecs.iter_entities().count(),
                    })));
                }
                WorldCommand::SerializeScene { reply } => {
                    let _ = reply.send(self.remote_serialize());
                }
                WorldCommand::DeserializeScene { data, reply } => {
                    let _ = reply.send(self.remote_deserialize(&data));
                }
            }
        }
    }

    #[cfg(feature = "remote-protocol")]
    fn entity_id_str(e: Entity) -> String {
        format!("e{}", e.to_bits())
    }

    #[cfg(feature = "remote-protocol")]
    fn find_entity(&self, id: &str) -> Option<Entity> {
        let bits: u64 = id.trim().trim_start_matches('e').parse().ok()?;
        let e = Entity::try_from_bits(bits)?;
        if self.world.ecs.get_entity(e).is_some() {
            Some(e)
        } else {
            None
        }
    }

    #[cfg(feature = "remote-protocol")]
    fn remote_spawn(
        &mut self,
        components: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let t = components.get("Transform");
        let pos = t
            .and_then(|v| v.get("pos"))
            .and_then(|v| v.as_array())
            .map(|a| {
                let g = |i: usize| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                [g(0), g(1), g(2)]
            })
            .unwrap_or([0.0, 0.0, 0.0]);
        let vel = components
            .get("Velocity")
            .and_then(|v| v.get("v"))
            .and_then(|v| v.as_array())
            .map(|a| {
                let g = |i: usize| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                [g(0), g(1), g(2)]
            })
            .unwrap_or([0.0; 3]);
        let rend = components.get("Renderable");
        let is_3d = rend
            .and_then(|v| v.get("is_3d"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let tint = rend
            .and_then(|v| v.get("tint"))
            .and_then(|v| v.as_array())
            .map(|a| {
                let g = |i: usize| a.get(i).and_then(|x| x.as_f64()).unwrap_or(1.0) as f32;
                [g(0), g(1), g(2), g(3)]
            })
            .unwrap_or([1.0, 1.0, 1.0, 1.0]);
        let mesh_id = rend
            .and_then(|v| v.get("mesh_id"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let slot = self.world.physics.spawn(pos, vel, 1.0);
        let e = self
            .world
            .ecs
            .spawn((
                Transform::new(pos[0], pos[1], pos[2]),
                Velocity { v: vel },
                Renderable {
                    mesh_id,
                    tint,
                    is_3d,
                },
                PhysicsBody { slot },
            ))
            .id();
        self.world
            .prev_transforms
            .insert(e, Transform::new(pos[0], pos[1], pos[2]));
        Ok(serde_json::json!({"entity": Self::entity_id_str(e)}))
    }

    #[cfg(feature = "remote-protocol")]
    fn remote_despawn(&mut self, entity: &str) -> Result<serde_json::Value, String> {
        let e = self
            .find_entity(entity)
            .ok_or_else(|| format!("entity not found: {entity}"))?;
        if let Some(body) = self.world.ecs.get::<PhysicsBody>(e).map(|b| *b) {
            self.world.physics.despawn(body.slot);
        }
        self.world.ecs.despawn(e);
        self.world.prev_transforms.remove(&e);
        Ok(serde_json::json!({"despawned": entity}))
    }

    #[cfg(feature = "remote-protocol")]
    fn remote_query(&mut self, archetype: &str, limit: u32) -> Result<serde_json::Value, String> {
        let want: Vec<&str> = archetype
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        let mut out = Vec::new();
        let mut q = self.world.ecs.query::<(Entity, &Transform, &Renderable)>();
        for (e, t, r) in q.iter(&self.world.ecs) {
            let has = |name: &str| match name {
                "Transform" => true,
                "Renderable" => true,
                "Velocity" => self.world.ecs.get::<Velocity>(e).is_some(),
                "PhysicsBody" => self.world.ecs.get::<PhysicsBody>(e).is_some(),
                _ => false,
            };
            if !want.iter().all(|w| has(w)) {
                continue;
            }
            out.push(serde_json::json!({
                "entity": Self::entity_id_str(e),
                "Transform": {"pos": t.pos, "rot_z": t.rot_z, "scale": t.scale},
                "Renderable": {"mesh_id": r.mesh_id, "tint": r.tint, "is_3d": r.is_3d},
            }));
            if out.len() >= limit as usize {
                break;
            }
        }
        Ok(serde_json::json!(out))
    }

    #[cfg(feature = "remote-protocol")]
    fn remote_component_get(
        &self,
        entity: &str,
        component: &str,
    ) -> Result<serde_json::Value, String> {
        let e = self
            .find_entity(entity)
            .ok_or_else(|| format!("entity not found: {entity}"))?;
        match component {
            "Transform" => {
                let t = self.world.ecs.get::<Transform>(e).ok_or("no Transform")?;
                Ok(serde_json::json!({"pos": t.pos, "rot_z": t.rot_z, "scale": t.scale}))
            }
            "Velocity" => {
                let v = self.world.ecs.get::<Velocity>(e).ok_or("no Velocity")?;
                Ok(serde_json::json!({"v": v.v}))
            }
            "Renderable" => {
                let r = self.world.ecs.get::<Renderable>(e).ok_or("no Renderable")?;
                Ok(serde_json::json!({"mesh_id": r.mesh_id, "tint": r.tint, "is_3d": r.is_3d}))
            }
            other => Err(format!("unknown component: {other}")),
        }
    }

    #[cfg(feature = "remote-protocol")]
    fn remote_component_set(
        &mut self,
        entity: &str,
        component: &str,
        fields: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let e = self
            .find_entity(entity)
            .ok_or_else(|| format!("entity not found: {entity}"))?;
        match component {
            "Transform" => {
                let (pos, rot_z, scale) = {
                    let mut t = self
                        .world
                        .ecs
                        .get_mut::<Transform>(e)
                        .ok_or("no Transform")?;
                    if let Some(p) = fields.get("pos").and_then(|v| v.as_array()) {
                        let g = |i: usize| p.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                        t.pos = [g(0), g(1), g(2)];
                    }
                    if let Some(r) = fields.get("rot_z").and_then(|v| v.as_f64()) {
                        t.rot_z = r as f32;
                    }
                    if let Some(s) = fields.get("scale").and_then(|v| v.as_f64()) {
                        t.scale = s as f32;
                    }
                    (t.pos, t.rot_z, t.scale)
                };
                Ok(serde_json::json!({"pos": pos, "rot_z": rot_z, "scale": scale}))
            }
            "Velocity" => {
                let vval = {
                    let mut v = self.world.ecs.get_mut::<Velocity>(e).ok_or("no Velocity")?;
                    if let Some(p) = fields.get("v").and_then(|v| v.as_array()) {
                        let g = |i: usize| p.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                        v.v = [g(0), g(1), g(2)];
                    }
                    v.v
                };
                Ok(serde_json::json!({"v": vval}))
            }
            other => Err(format!("unknown component: {other}")),
        }
    }

    #[cfg(feature = "remote-protocol")]
    fn remote_entity_list(&mut self, filter: Option<&str>) -> Result<serde_json::Value, String> {
        let mut out = Vec::new();
        let mut q = self.world.ecs.query::<(Entity, &Transform, &Renderable)>();
        for (e, t, r) in q.iter(&self.world.ecs) {
            let comps = "Transform,Renderable";
            if let Some(f) = filter {
                if !comps.contains(f) {
                    continue;
                }
            }
            out.push(serde_json::json!({
                "entity": Self::entity_id_str(e),
                "components": ["Transform", "Renderable"],
                "pos": t.pos, "is_3d": r.is_3d,
            }));
        }
        Ok(serde_json::json!(out))
    }

    #[cfg(feature = "remote-protocol")]
    fn remote_sim_control(
        &mut self,
        action: &str,
        fixed_dt: Option<f32>,
    ) -> Result<serde_json::Value, String> {
        match action {
            "pause" => self.clock.paused = true,
            "resume" => self.clock.paused = false,
            "step" => {
                let steps = self.clock.step_once();
                for _ in 0..steps {
                    self.world.tick(self.clock.dt);
                }
            }
            other => return Err(format!("unknown action: {other} (pause|resume|step)")),
        }
        if let Some(dt) = fixed_dt {
            if dt > 0.0 {
                self.clock.dt = dt;
            }
        }
        Ok(
            serde_json::json!({"paused": self.clock.paused, "fixed_dt": self.clock.dt, "tick": self.world.tick}),
        )
    }

    #[cfg(feature = "remote-protocol")]
    fn remote_serialize(&mut self) -> Result<serde_json::Value, String> {
        let mut entities = Vec::new();
        let mut q = self
            .world
            .ecs
            .query::<(Entity, &Transform, &Velocity, &Renderable, &PhysicsBody)>();
        for (_e, t, v, r, b) in q.iter(&self.world.ecs) {
            entities.push(serde_json::json!({
                "Transform": {"pos": t.pos, "rot_z": t.rot_z, "scale": t.scale},
                "Velocity": {"v": v.v},
                "Renderable": {"mesh_id": r.mesh_id, "tint": r.tint, "is_3d": r.is_3d},
                "PhysicsBody": {"slot": b.slot},
            }));
        }
        Ok(serde_json::json!({"version": 1, "tick": self.world.tick, "entities": entities}))
    }

    #[cfg(feature = "remote-protocol")]
    fn remote_deserialize(
        &mut self,
        data: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let arr = data
            .get("entities")
            .and_then(|v| v.as_array())
            .ok_or("no entities array")?;
        // Полная замена мира (воспроизведение багов).
        self.world = WorldWrap::new();
        for ent in arr {
            let respawn = ent.clone();
            let _ = self.remote_spawn(&respawn);
        }
        Ok(serde_json::json!({"restored": arr.len(), "tick": self.world.tick}))
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        profiling::scope!("app::resumed");
        let window = Arc::new(
            event_loop
                .create_window(
                    winit::window::WindowAttributes::default()
                        .with_title("TorEngine // demo (2D+3D, WASD+QE, V=3D, R=remote)"),
                )
                .expect("create_window failed"),
        );
        let size = window.inner_size();

        let instance = wgpu::Instance::default();
        // SAFETY: window живёт дольше surface (Arc<Window> в App, surface в том же App).
        let surface: wgpu::Surface<'static> = unsafe {
            instance
                .create_surface(window.clone())
                .expect("create_surface failed")
        };

        let mut renderer = pollster::block_on(torengine_render::Renderer::new(&surface))
            .expect("no compatible GPU adapter (проверьте драйверы / виртуализацию)");
        eprintln!(
            "[gpu] adapter: {}",
            torengine_render::backend_name(renderer.adapter_info())
        );
        renderer.configure_surface(&surface, size.width.max(1), size.height.max(1));

        #[cfg(feature = "remote-protocol")]
        {
            torengine_remote::serve(self.remote_queue.clone(), port_from_env());
            eprintln!(
                "[remote] enabled (dev-only): JSON-RPC on 127.0.0.1:{}",
                port_from_env()
            );
        }

        self.window = Some(window);
        self.surface = Some(surface);
        self.renderer = Some(renderer);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let (Some(surface), Some(renderer)) = (&self.surface, &mut self.renderer) {
                    renderer.configure_surface(surface, size.width.max(1), size.height.max(1));
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(code),
                        state,
                        ..
                    },
                ..
            } => match state {
                ElementState::Pressed => {
                    self.keys.insert(code);
                    if code == KeyCode::KeyV {
                        self.view_mode_3d = !self.view_mode_3d;
                    }
                }
                ElementState::Released => {
                    self.keys.remove(&code);
                }
            },
            WindowEvent::RedrawRequested => {
                let frame_start = Instant::now();
                profiling::scope!("app::frame");

                // Камера: WSAD + QE (вперёд/назад/влево/вправо/вверх/вниз).
                let speed = 3.0 * self.clock.dt.max(0.001);
                if self.keys.contains(&KeyCode::KeyW) {
                    self.cam_pos[2] -= speed;
                }
                if self.keys.contains(&KeyCode::KeyS) {
                    self.cam_pos[2] += speed;
                }
                if self.keys.contains(&KeyCode::KeyA) {
                    self.cam_pos[0] -= speed;
                }
                if self.keys.contains(&KeyCode::KeyD) {
                    self.cam_pos[0] += speed;
                }
                if self.keys.contains(&KeyCode::KeyQ) {
                    self.cam_pos[1] -= speed;
                }
                if self.keys.contains(&KeyCode::KeyE) {
                    self.cam_pos[1] += speed;
                }

                #[cfg(feature = "remote-protocol")]
                self.drain_remote();

                let frame_dt = (frame_start - self.last_frame).as_secs_f32();
                self.last_frame = frame_start;
                let steps = self.clock.advance(frame_dt);
                for _ in 0..steps {
                    self.world.tick(self.clock.dt);
                }

                let (sprites, meshes) = self.collect_instances();
                let camera = self.camera();
                if let (Some(surface), Some(renderer)) = (&self.surface, &mut self.renderer) {
                    renderer.render_frame(surface, &camera, &sprites, &meshes);
                }
                self.frame_ms = frame_start.elapsed().as_secs_f32() * 1000.0;

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

fn main() {
    puffin::set_scopes_on(true);
    let event_loop = EventLoop::new().expect("EventLoop::new failed");
    event_loop
        .run_app(&mut App::new())
        .expect("event loop failed");
}
