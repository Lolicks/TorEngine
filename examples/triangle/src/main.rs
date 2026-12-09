//! Фаза 1: треугольник на wgpu. Окно создаёт winit (ApplicationHandler 0.30),
//! рендер — torengine-render. FixedClock уже подключён, ECS появится в Фазе 2.

use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

struct App {
    window: Option<Arc<Window>>,
    surface: Option<wgpu::Surface<'static>>,
    renderer: Option<torengine_render::Renderer>,
    clock: torengine_core::FixedClock,
    last_frame: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            surface: None,
            renderer: None,
            clock: torengine_core::FixedClock::default(),
            last_frame: Instant::now(),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        profiling::scope!("app::resumed");
        let window = Arc::new(
            event_loop
                .create_window(
                    winit::window::WindowAttributes::default().with_title("TorEngine // triangle"),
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
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let frame_dt = (now - self.last_frame).as_secs_f32();
                self.last_frame = now;
                let _steps = self.clock.advance(frame_dt); // Фаза 2: здесь будет симуляция
                if let (Some(surface), Some(renderer)) = (&self.surface, &mut self.renderer) {
                    renderer.render(surface);
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("EventLoop::new failed");
    event_loop
        .run_app(&mut App::new())
        .expect("event loop failed");
}
