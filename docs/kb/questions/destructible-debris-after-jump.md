---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 47, 89]
sources: ["docs/analysis/world.md §7", "docs/analysis/game-bench.md §104", "docs/analysis/live-link.md §15.5"]
tags: [question, live-link, metamodel]
updated: 2026-12-29
---
# `Destructible` показывает «обломки» после скачка на метры за кадр

Предмет ломает сам себя. Каждый такт (`0x008BA680`) он сверяет место с исходным, запомненным при появлении: сдвинут по земле больше чем на 0,71 м или наклонён больше чем на 30° — шлёт себе `iMsgDamage` на всё здоровье (`0x008B9050`). Так игра ломает ящик, который сбила машина.

Проверено чтением здоровья в игре:

- 0,65 м — цел, 0,75 м — ноль;
- 0,4 м и ещё 0,4 м — ноль: сдвиги складываются;
- вверх на 3 м — цел: высота не считается.

Вживую двигать `Destructible` можно в пределах 0,7 м. Дальше — правкой файла: после загрузки исходным станет новое место.

## Связанное

- [Модуль в игре `doctor_live` (живая связь)](../engine/live-module.md)
- [Правка мира вживую: объект, коллизия, отмена (этап 47)](../experiments/live-world-editing.md)
- [Класс `Destructible`](../classes/Destructible.md)
- [Как движок выбирает начальное состояние metamodel и применяет переходы](metamodel-initial-state-and-transitions.md)
