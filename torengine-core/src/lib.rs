//! torengine-core: время, события, ECS-каркас. Без окон и GPU.
//! Зависимости core -> platform/render запрещены (граф зависимостей в README).

/// Фиксированный шаг симуляции (fixed timestep) + интерполяция рендеринга.
pub struct FixedClock {
    /// Шаг симуляции, секунды (тик). 1/60 по умолчанию.
    pub dt: f32,
    accumulator: f32,
    /// Коэффициент интерполяции [0,1) для рендера между тиками.
    pub alpha: f32,
}

impl Default for FixedClock {
    fn default() -> Self {
        Self::new(1.0 / 60.0)
    }
}

impl FixedClock {
    pub fn new(dt: f32) -> Self {
        Self { dt, accumulator: 0.0, alpha: 0.0 }
    }

    /// Накопить реальное время кадра; вернуть число шагов симуляции для этого кадра.
    /// Максимум 5 шагов — защита от «спирали смерти» (spiral of death).
    pub fn advance(&mut self, frame_dt: f32) -> u32 {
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
}
