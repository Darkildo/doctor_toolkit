---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 58, 59]
sources: ["docs/analysis/renderer.md §5", "docs/analysis/performance.md §10.3", "docs/analysis/game-bench.md §27", "docs/analysis/game-bench.md §29", "docs/analysis/game-bench.md §31.2", "docs/analysis/renderer.md §12.4", "data/gf2/tunables.toml", "research/render_commands.py", "docs/analysis/game-bench.md §113.1"]
tags: [question, render, fov, camera, bench]
updated: 2026-12-29
---
# Вертикальный угол обзора: 36,0° в покое и 41,2° на бегу?

Различие углов воспроизводится по константам. В exe переменная `0x00E51104` изначально равна 60°. При чтении единственного объекта `FollowCameraInfo` в глобальном потоке `0x006D05D2` записывает туда атрибут 0, в файле он равен 67,5°. При инициализации и обновлении камеры значение переводится в радианы и записывается по `+0x50` (`0x006D20F5`, `0x006D270F`). Точный расчёт при 16:9 — [рендер §12.4](../../analysis/renderer.md).

В [Куинсе при 800×600 и 1280×720](../../analysis/game-bench.md) §113.1 без графического модуля в покое получено 36,0°, при беге с `W` 41,2°, через 2 с после остановки снова 36,0°. Во второй копии с единственной правкой `world.follow_camera.fov` с 67,5° на 85° на бегу получено 54,5°, до и после бега те же 36,0°. В трёх парах сеансов значение в памяти во всех замерах каждой копии оставалось равным значению из файла.

## Границы проверки

Влияние атрибута подтверждено для бега пешком с `W`. Не проверены машины и другие режимы камеры. Установить режим прежнего замера 51,9° при `fov=75` по числу нельзя.

## Связанное

- [Рендер](../engine/render.md)
- [Графический модуль: проверки на стенде](../experiments/graphics-module.md)
- [docs/analysis/renderer.md](../../analysis/renderer.md) §5
- [docs/analysis/performance.md](../../analysis/performance.md) §10.3
