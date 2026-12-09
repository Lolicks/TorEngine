//! torengine-platform: winit-мост. На iOS собираемся как staticlib/cdylib;
//! точка входа для Swift — `torengine_platform_ios` (см. README, Фаза 5).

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
