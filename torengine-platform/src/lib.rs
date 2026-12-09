//! torengine-platform: winit-мост. На iOS собираемся как staticlib/cdylib;
//! точка входа для Swift — `torengine_platform_ios` (Фаза 5: MTKView-мост).
//!
//! iOS-стратегия: Swift владеет `MTKView`, его `draw(in:)` дёргает Rust FFI
//! каждый кадр (60/120 Гц) — winit на iOS не даёт игрового `RedrawRequested`
//! цикла. Rust только рендерит в переданный `CAMetalLayer`. Эта заглушка
//! Фазы 1 компилируется под ios-таргетами; полная реализация — Фазы 5-6.

#[cfg(target_os = "ios")]
pub mod ios {
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle};
    // FFI-слой ниже не компилируется на не-iOS таргетах (cfg ios выше),
    // поэтому winit/wgpu/raw-window-handle остаются в зависимостях крейта
    // для desktop/triangle сборок и для будущей MTKView-реализации.

    /// Точка входа из Swift (MTKViewDelegate). Реальная реализация — в Фазе 5:
    /// Swift владеет MTKView, Rust только создаёт wgpu::Surface из CAMetalLayer.
    /// Заглушка Фазы 1: компилируется под ios-таргетами, не паникует.
    #[no_mangle]
    pub extern "C" fn torengine_platform_ios(_width: u32, _height: u32) -> i32 {
        // Связать зависимости с именем в stub, чтобы unused-dependency lint
        // не ругался на desktop сборке (на iOS winit не используется вообще).
        let _ = core::mem::size_of::<RawDisplayHandle>();
        let _ = core::mem::size_of::<wgpu::SurfaceConfiguration>();
        0
    }

    impl HasDisplayHandle for () {
        fn display_handle(
            &self,
        ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
            Err(raw_window_handle::HandleError::NotAvailable)
        }
    }

    impl HasWindowHandle for () {
        fn window_handle(
            &self,
        ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
            Err(raw_window_handle::HandleError::NotAvailable)
        }
    }
}
