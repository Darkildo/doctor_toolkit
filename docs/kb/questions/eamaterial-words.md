---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 96]
sources: ["docs/formats/havok.md §5"]
tags: [question, physics, havok]
updated: 2026-12-25
---
# Слова `EAMaterial` и поля тела 0x34–0x4C в `hkx`

У `EAMaterial` известны номер поверхности (слово 0) и маска слоёв столкновений (слово 1: `0x0054A2F0` кладёт материал в фильтр тела, `0x00540E60` сверяет пару). Имена слоёв и слова 2–7 — нет. Поля тела 0x34–0x4C — кэш широкой фазы во время выполнения; у новых тел там нули.

## Следующий шаг

Найти чтение слов 2–7 в exe (звук шагов, следы пуль по поверхности) и назвать биты маски по объектам.

Запланировано: [Этап 96: Персонажи, модели, физика](../research/stage-96.md).

## Связанное

- [Физика: Havok и коллизии](../engine/physics.md)
- [Тип ресурса `hkx`](../resources/hkx.md)
- [docs/formats/havok.md](../../formats/havok.md) §5
