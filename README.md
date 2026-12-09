# TorEngine — кэш-ориентированный игровой движок (Rust + wgpu)

Фаза 1: окно + треугольник на Linux/Windows/macOS/iOS-либах. ECS, GPU-driven рендер,
MCP/Remote Protocol — Фазы 2–6 ниже.

## Запуск Фазы 1

```powershell
cargo run -p triangle
# или собрать все крейты:
cargo build --workspace --all-targets
```

Ожидается: окно «TorEngine // triangle», оранжевый треугольник на тёмном фоне,
в stderr строка `[gpu] adapter: ...`. На headless-CI GPU нет — там только сборка.

## Структура

```
Cargo.toml                  workspace (wgpu 27, winit 0.30)
torengine-core/             время (fixed timestep), события; ECS — Фаза 2. Зависимостей нет.
torengine-render/           wgpu: device/queue/pipeline/surface. Не знает про winit/ECS.
torengine-platform/         winit-мост; staticlib/cdylib для iOS (Swift-точка входа — Фаза 5).
examples/triangle/          вертикальный срез Фазы 1 (единственный default-member).
.github/workflows/ci.yml    matrix ubuntu/windows/macos + отдельная iOS-джоба на macos-latest.
```

Граф зависимостей (один направленный вниз): examples → platform/render/core; render ↛ core; core ↛ всё.

## iOS: подводные камни и стратегия Фазы 5

- Две цели: `aarch64-apple-ios` (устройство) и `aarch64-apple-ios-sim` (симулятор) — собираются раздельно, линкуются в Swift-пакет/Xcode-проект.
- `winit` на iOS не даёт нормального `RedrawRequested`-цикла для игрового рендера: события прилетают только от UIKit-touch/паузы. Обходной путь — Swift владеет `MTKView`, его `draw(in:)` дёргает Rust через FFI каждый кадр (60/120 Гц), Rust только рендерит в переданный `CAMetalLayer`. Точка входа уже объявлена в `torengine-platform/src/lib.rs`.
- На CI (macOS-раннер) проверяется только компиляция `staticlib`, запуск — на реальном устройстве/симуляторе локально.

## Remote Protocol / MCP (Фаза 6, только dev-сборки)

- Транспорт: JSON-RPC 2.0 поверх TCP (`127.0.0.1:<port>`, порт из env `TORENGINE_REMOTE_PORT`) и stdio для MCP.
- MCP-сервер (rmcp) — отдельный бинарь `torengine-mcp`, ходит в движок тем же Remote Protocol.
- В релизе: фича `remote-protocol` выключена по умолчанию; `cfg(feature = "remote-protocol")` гейтит сервер, `debug_assertions` дополнительно на dev-профиле. Релизный бинарь не содержит TCP-сервера вообще (не «выключен флагом в рантайме», а вырезан линкером).
