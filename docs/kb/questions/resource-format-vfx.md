---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 95]
sources: ["docs/formats/vfx.md", "crates/doctor-toolkit/src/resource/doc/effect.rs", "data/gf2/vfx_fields.toml"]
tags: [question, resource-type, format]
updated: 2026-12-25
---
# Формат ресурса `vfx`: что ещё не известно

Строение известно полностью: заголовок, записи и блоки (частицы, свет, блики, звуки, кривые); все 1 468 эффектов пишутся обратно побайтно и правятся документом. Названы поля, смысл которых показывает код игры или данные.

Не известно: поля `w_…`, блоки `ais`, `aux`, `efe`, `bft`, `dtp`, `elu`, цвета бликов `flr` и `flc`, хэши звуков блока `snd` и как id ресурса связан с именем эффекта.

## Следующий шаг

Разобрать рисование бликов и чтение блока `snd` в exe.

Запланировано: [Этап 95: Эффекты](../research/stage-95.md).

## Связанное

- [Тип ресурса `vfx`](../resources/vfx.md)
- [docs/formats/vfx.md](../../formats/vfx.md)
