# TorEngine — кэш-ориентированный игровой движок (Rust + wgpu)

Фазы 1–6 реализованы: окно + треугольник (Фаза 1), ECS-мир и SoA-физика
(Фаза 2), 2D-спрайты и 3D-меши параллельно (Фаза 3), GPU-driven рендер
с compute-куллингом (Фаза 4), iOS MTKView-мост — каркас под Swift (Фаза 5),
Remote Protocol + MCP (Фаза 6, только dev-сборки).

## Запуск

```powershell
cargo run -p triangle                  # Фаза 1: треугольник
cargo run -p demo                      # Фазы 2–4: ECS + физика + 2D/3D сцена
cargo run -p demo --features remote-protocol   # + JSON-RPC сервер (dev)
cargo run -p torengine-mcp             # MCP-сервер (stdio) для ИИ-агента
```

Демо: 40 падающих тел (SoA-физики), сверху спрайты, снизу кубы. Управление:
WASD — камера вперёд/назад/влево/вправо, Q/E — вниз/вверх, V — переключатель
2D/3D вида. В stderr строка `[gpu] adapter: ...`. Сборка идёт только в
GitHub Actions (матрица ubuntu/windows/macos + iOS на macos-latest).

## Структура

```
Cargo.toml                  workspace (wgpu 27, winit 0.30, bevy_ecs 0.16, rmcp 1)
torengine-core/             FixedClock, bevy_ecs-обёртка (WorldWrap), SoA-физика.
torengine-render/           wgpu: 2D/3D пайплайны, compute-куллинг, instance-буферы.
torengine-platform/         winit-мост; staticlib/cdylib для iOS (MTKView FFI — Фаза 5).
torengine-remote/           JSON-RPC 2.0 поверх TCP — мост MCP -> ECS (dev-only).
torengine-mcp/              MCP-сервер rmcp (stdio), инструменты мира (dev-only).
examples/triangle/          вертикальный срез Фазы 1.
examples/demo/              Фазы 2–4: ECS + SoA + GPU-driven 2D/3D сцена.
.github/workflows/ci.yml    matrix ubuntu/windows/macos + iOS (device+sim) на macos-latest.
```

Граф зависимостей (один направленный вниз): examples → platform/render/core/remote;
mcp → remote (только TCP-клиент); render ↛ core; core ↛ всё; remote ↛ ядро.

## iOS: подводные камни и стратегия (Фаза 5)

- Две цели: `aarch64-apple-ios` (устройство) и `aarch64-apple-ios-sim` (симулятор) — собираются раздельно, линкуются в Swift-пакет/Xcode-проект.
- `winit` на iOS не даёт нормального `RedrawRequested`-цикла для игрового рендера: события прилетают только от UIKit-touch/паузы. Обходной путь — Swift владеет `MTKView`, его `draw(in:)` дёргает Rust через FFI каждый кадр (60/120 Гц), Rust только рендерит в переданный `CAMetalLayer`. Точка входа `torengine_platform_ios` объявлена в `torengine-platform/src/lib.rs`.
- На CI (macOS-раннер) проверяется только компиляция `staticlib/cdylib`, запуск — на реальном устройстве/симуляторе локально.

## Remote Protocol / MCP (Фаза 6, только dev-сборки)

- Транспорт: JSON-RPC 2.0 поверх TCP (`127.0.0.1:<port>`, порт из env `TORENGINE_REMOTE_PORT`, дефолт 7331) и stdio для MCP.
- MCP-сервер (rmcp) — отдельный бинарь `torengine-mcp`, ходит в движок тем же Remote Protocol и экспонирует: `world_spawn_entity`, `world_despawn_entity`, `world_query`, `component_get`, `component_set`, `entity_list`, `sim_control`, `perf_snapshot`.
- В релизе: фича `remote-protocol` выключена по умолчанию; `cfg(feature = "remote-protocol")` гейтит сервер и торengine-remote. Релизный бинарь не содержит TCP-сервера вообще (не «выключен флагом в рантайме», а вырезан линкером).
