---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 95]
sources: ["docs/formats/vfx.md §4", "docs/formats/vfx.md §5", "docs/formats/vfx.md §5.1", "research/ui_effects.py", "crates/doctor-toolkit/src/resource/doc/effect.rs", "data/gf2/vfx_fields.toml"]
tags: [question, resource-type, format]
updated: 2026-12-30
---
# Формат ресурса `vfx`: что ещё не известно

Все 1 468 разных эффектов записываются обратно побайтно. Разобраны почти все поля частых блоков: `prt`, `lit`, `flc`, `flr`, `snd`, `scr`, `fnc`, `ais`, `bem`, `trl`, `imp`. **Смешивание частиц с кадром** — третий байт `w_110`: 0 свечение, 1 прозрачность, 2 затемнение, 4 умножение. Имена полей `w_…` в документах прежние, смысл — в [описании](../../formats/vfx.md) §4–5.

Что заполнить, чтобы собрать свой эффект, — [§5.1](../../formats/vfx.md). Рецепт собран по коду, целиком новый эффект в игре не запускали.

В `snd` четыре слова — один GUID. `0x005F0600` сворачивает его в ключ таблицы эмиттеров `sbk`. Все 716 блоков ссылаются на существующие ключи (311 разных). Маска 2 в первом слове (423 блока) останавливает звук вместе с блоком.

Единственный `elu` в `aud_collision` вызывает функцию `aud_havok_start` из `aud_havok_vfx.lua`.

## Виды блоков в коде

Таблицы методов, слот `+0xC` создаёт блок. Четыре вида в файлах не встречаются.

| Тег | Имя | Таблица |
|---|---|---|
| `prt` | `ParticleSystem` | `0x00E38140` |
| `lit` | `Light` | `0x00E37BB8` |
| `snd` | `Sound` | `0x00E37CC0` |
| `scr` | `Screen` | `0x00E37230` |
| `flc`, `flr` | `Corona`, `Flare` | `0x00E37FA0`, `0x00E38028` |
| `vfe`, `efe` | `VFE`, `EFE` | `0x00E37988`, `0x00E37A18` |
| `fnc`, `mot` | `Function`, `Motion` | `0x00E37D48`, `0x00E37DD0` |
| `imp`, `bem`, `trl`, `tra` | `Impact`, `Beam`, `Trail`, `Tracer` | `0x00E378F8`, `0x00E37870`, `0x00E37E60`, `0x00E375A8` |
| `ais`, `elu`, `aux` | `AISound`, `Lua`, `FXAuxRender` | `0x00E37518`, `0x00E37C38`, `0x00E37494` |
| `shp`, `lbm`, `dst`, `dtp` | `Shape`, `LightBeam`, `Distortion`, `DistortionProc` | `0x00E37EE8`, `0x00E37AA0`, `0x00E377E8`, `0x00E37758` |
| `amb`, `tmp`, `frc`, `ltg` | `ActorMotionBlur`, `Template`, `Force`, `Lightning` | `0x00E373F8`, `0x00E37634`, `0x00E376C0`, `0x00E37B30`, в файлах нет |

## Следующий шаг

Собрать новый эффект по §5.1 и показать его в игре. Осталось понять слово `w_head`, часть битов заголовка, поля шести редких блоков и связь id ресурса с именем эффекта. Для `snd` сравнить в игре замену GUID и режима, для `elu` проверить вызов при столкновении.

## Связанное

- [Тип ресурса `vfx`](../resources/vfx.md)
- [docs/formats/vfx.md](../../formats/vfx.md)
