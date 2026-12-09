//! torengine-core: время, события, ECS (bevy_ecs-обёртка), SoA-физика.
//! Зависимости core -> platform/render запрещены (граф зависимостей в README).
//! Своя ECS позже встанет сюда же: потребители ходят только через `WorldWrap`.

use bevy_ecs::prelude::*;

/// Фиксированный шаг симуляции (fixed timestep) + интерполяция рендеринга.
pub struct FixedClock {
    /// Шаг симуляции, секунды (тик). 1/60 по умолчанию.
    pub dt: f32,
    accumulator: f32,
    /// Коэффициент интерполяции [0,1) для рендера между тиками.
    pub alpha: f32,
    /// Пауза симуляции (Remote Protocol `sim_control`).
    pub paused: bool,
}

impl Default for FixedClock {
    fn default() -> Self {
        Self::new(1.0 / 60.0)
    }
}

impl FixedClock {
    pub fn new(dt: f32) -> Self {
        Self {
            dt,
            accumulator: 0.0,
            alpha: 0.0,
            paused: false,
        }
    }

    /// Накопить реальное время кадра; вернуть число шагов симуляции для этого кадра.
    /// Максимум 5 шагов — защита от «спирали смерти» (spiral of death).
    pub fn advance(&mut self, frame_dt: f32) -> u32 {
        if self.paused {
            return 0;
        }
        self.accumulator += frame_dt.min(0.25);
        let mut steps = 0u32;
        while self.accumulator >= self.dt && steps < 5 {
            self.accumulator -= self.dt;
            steps += 1;
        }
        if steps == 5 {
            self.accumulator = 0.0; // отбросить долг, не догонять бесконечно
        }
        self.alpha = self.accumulator / self.dt;
        steps
    }

    /// Один ручной шаг (для `step` из Remote Protocol / отладки).
    pub fn step_once(&mut self) -> u32 {
        self.alpha = 0.0;
        1
    }
}

// ---------------------------------------------------------------------------
// Компоненты (холодные AoS в ECS; горячие потоки — SoA-физика ниже)
// ---------------------------------------------------------------------------

/// Позиция + угол. Интерполяция рендера — между `prev` и текущей.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub pos: [f32; 3],
    pub rot_z: f32,
    pub scale: f32,
}

impl Transform {
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self {
            pos: [x, y, z],
            rot_z: 0.0,
            scale: 1.0,
        }
    }

    pub fn interpolated(&self, prev: &Transform, alpha: f32) -> [f32; 3] {
        [
            prev.pos[0] + (self.pos[0] - prev.pos[0]) * alpha,
            prev.pos[1] + (self.pos[1] - prev.pos[1]) * alpha,
            prev.pos[2] + (self.pos[2] - prev.pos[2]) * alpha,
        ]
    }
}

/// Скорость (unit/s). Интегрируется SoA-физикой, не ECS-системой.
#[derive(Component, Clone, Copy, Debug)]
pub struct Velocity {
    pub v: [f32; 3],
}

/// Рендер-маркер: спрайт (2D) или меш (3D). `mesh_id` — индекс в атласе мешей.
#[derive(Component, Clone, Copy, Debug)]
pub struct Renderable {
    pub mesh_id: u32,
    pub tint: [f32; 4],
    pub is_3d: bool,
}

/// Метка «этот Transform уже синхронизирован в SoA-физику на этом тике».
#[derive(Component, Clone, Copy, Debug)]
pub struct PhysicsBody {
    /// Индекс строки в SoA-массивах физики.
    pub slot: u32,
}

// ---------------------------------------------------------------------------
// SoA-физика: горячие потоки (Structure of Arrays), кэш-дружественно
// ---------------------------------------------------------------------------

/// Горячая физика: все тела — параллельные массивы, никаких указателей на сущность.
/// Интеграция — полунеявный Эйлер (semi-implicit Euler), гравитация отключаема на тело.
pub struct PhysicsWorld {
    pub px: Vec<f32>,
    pub py: Vec<f32>,
    pub pz: Vec<f32>,
    pub vx: Vec<f32>,
    pub vy: Vec<f32>,
    pub vz: Vec<f32>,
    /// Обратная масса (0 = неподвижное тело, immovable).
    pub inv_mass: Vec<f32>,
    /// Флаг включённости тела (sparse-remove: строки не двигаем, просто выключаем).
    pub active: Vec<bool>,
}

impl PhysicsWorld {
    pub fn new() -> Self {
        Self {
            px: Vec::new(),
            py: Vec::new(),
            pz: Vec::new(),
            vx: Vec::new(),
            vy: Vec::new(),
            vz: Vec::new(),
            inv_mass: Vec::new(),
            active: Vec::new(),
        }
    }

    /// Добавить тело, вернуть его слот. Переиспользует первую выключенную строку.
    pub fn spawn(&mut self, pos: [f32; 3], vel: [f32; 3], inv_mass: f32) -> u32 {
        if let Some(slot) = self.active.iter().position(|&a| !a) {
            self.px[slot] = pos[0];
            self.py[slot] = pos[1];
            self.pz[slot] = pos[2];
            self.vx[slot] = vel[0];
            self.vy[slot] = vel[1];
            self.vz[slot] = vel[2];
            self.inv_mass[slot] = inv_mass;
            self.active[slot] = true;
            return slot as u32;
        }
        self.px.push(pos[0]);
        self.py.push(pos[1]);
        self.pz.push(pos[2]);
        self.vx.push(vel[0]);
        self.vy.push(vel[1]);
        self.vz.push(vel[2]);
        self.inv_mass.push(inv_mass);
        self.active.push(true);
        (self.px.len() - 1) as u32
    }

    pub fn despawn(&mut self, slot: u32) {
        if let Some(a) = self.active.get_mut(slot as usize) {
            *a = false;
        }
    }

    pub fn position(&self, slot: u32) -> Option<[f32; 3]> {
        let i = slot as usize;
        if self.active.get(i).copied().unwrap_or(false) {
            Some([self.px[i], self.py[i], self.pz[i]])
        } else {
            None
        }
    }

    /// Один фиксированный шаг. `gravity` — ускорение м/с² (обычно -9.81 по Y).
    pub fn step(&mut self, dt: f32, gravity: f32) {
        profiling::scope!("physics::step");
        for i in 0..self.px.len() {
            if !self.active[i] || self.inv_mass[i] <= 0.0 {
                continue;
            }
            self.vy[i] += gravity * dt;
            self.px[i] += self.vx[i] * dt;
            self.py[i] += self.vy[i] * dt;
            self.pz[i] += self.vz[i] * dt;
        }
    }

    pub fn active_count(&self) -> usize {
        self.active.iter().filter(|&&a| a).count()
    }
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Обёртка мира: единственная точка контакта с bevy_ecs
// ---------------------------------------------------------------------------

/// Тонкая обёртка над `bevy_ecs::World`. Remote Protocol и системы ходят только
/// сюда — замена ECS на собственную не тронет остальной движок.
pub struct WorldWrap {
    pub ecs: World,
    /// Предыдущий Transform каждой сущности для интерполяции рендера.
    pub prev_transforms: std::collections::HashMap<Entity, Transform>,
    pub physics: PhysicsWorld,
    pub tick: u64,
}

impl Default for WorldWrap {
    fn default() -> Self {
        Self::new()
    }
}

impl WorldWrap {
    pub fn new() -> Self {
        Self {
            ecs: World::new(),
            prev_transforms: std::collections::HashMap::new(),
            physics: PhysicsWorld::new(),
            tick: 0,
        }
    }

    /// Запомнить текущие Transform как «предыдущие» перед шагом физики.
    pub fn snapshot_prev(&mut self) {
        let mut q = self.ecs.query::<(Entity, &Transform)>();
        for (e, t) in q.iter(&self.ecs) {
            self.prev_transforms.insert(e, *t);
        }
    }

    /// Один тик симуляции: физика (SoA) -> обратная синхронизация в ECS -> события.
    pub fn tick(&mut self, dt: f32) {
        profiling::scope!("world::tick");
        self.snapshot_prev();
        self.physics.step(dt, -9.81);
        // Обратная связь SoA -> ECS: только позиции, дёшево и кэш-дружественно.
        let physics = &self.physics;
        let mut q = self.ecs.query::<(&mut Transform, &PhysicsBody)>();
        for (mut t, body) in q.iter_mut(&mut self.ecs) {
            if let Some(p) = physics.position(body.slot) {
                t.pos = p;
            }
        }
        self.tick += 1;
    }

    /// Интерполированная позиция сущности для рендера (alpha из FixedClock).
    pub fn render_pos(&self, e: Entity, alpha: f32) -> Option<[f32; 3]> {
        let cur = self.ecs.get::<Transform>(e)?;
        let prev = self.prev_transforms.get(&e).copied().unwrap_or(*cur);
        Some(cur.interpolated(&prev, alpha))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_clock_never_exceeds_five_steps() {
        let mut c = FixedClock::default();
        assert_eq!(c.advance(10.0), 5);
        assert_eq!(c.advance(0.0), 0);
    }

    #[test]
    fn physics_integrates_and_despawns() {
        let mut p = PhysicsWorld::new();
        let s = p.spawn([0.0, 10.0, 0.0], [1.0, 0.0, 0.0], 1.0);
        p.step(1.0 / 60.0, -9.81);
        let pos = p.position(s).expect("active");
        assert!(pos[0] > 0.0 && pos[1] < 10.0);
        p.despawn(s);
        assert!(p.position(s).is_none());
        // Слот переиспользуется.
        let s2 = p.spawn([5.0, 5.0, 5.0], [0.0; 3], 1.0);
        assert_eq!(s, s2);
    }
}
