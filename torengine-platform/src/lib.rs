//! torengine-platform: winit-мост. На iOS собираемся как staticlib/cdylib;
//! точка входа для Swift — `torengine_platform_ios` (Фаза 5: MTKView-мост).
//!
//! iOS-стратегия: Swift владеет `MTKView`, его `draw(in:)` дёргает Rust FFI
//! каждый кадр (60/120 Гц) — winit на iOS не даёт игрового `RedrawRequested`
//! цикла. Rust только рендерит в переданный `CAMetalLayer`. Эта заглушка
//! Фазы 1 компилируется под ios-таргетами; полная реализация — Фазы 5-6.
//!
//! Зависимости winit/wgpu/raw-window-handle объявлены в Cargo.toml для
//! desktop-сборок (triangle/demo) и будущей MTKView-реализации; на текущей
//! iOS-заглушке они линкуются, но код их не вызывает (lint на unused-dep
//! допустим на этом этапе — помечен `allow` для крейта целиком ниже).

#[cfg(target_os = "ios")]
pub mod ios {
    /// Точка входа из Swift (MTKViewDelegate). Реальная реализация — в Фазе 5:
    /// Swift владеет MTKView, Rust только создаёт wgpu::Surface из CAMetalLayer.
    /// Заглушка Фазы 1: компилируется под ios-таргетами, не паникует.
    #[no_mangle]
    pub extern "C" fn torengine_platform_ios(_width: u32, _height: u32) -> i32 {
        0
    }
}
