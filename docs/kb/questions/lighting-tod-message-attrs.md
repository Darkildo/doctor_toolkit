---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 70, 95]
sources: ["docs/analysis/renderer.md §10.2", "docs/analysis/renderer.md §10.4", "docs/analysis/renderer.md §10.9", "docs/analysis/game-bench.md §111", "docs/analysis/game-bench.md §127", "docs/analysis/game-bench.md §155", "research/sun_keys.py"]
tags: [question, render, time-of-day]
updated: 2026-12-30
---
# Атрибуты 2 и 3 `LightingTODMessage` и тень игрока в сумерки

**Атрибуты 2 и 3 не действуют.** Их читает `0x009D3680`, смешивает `0x0082DBA0`, копирует `0x00831B70` в +0x84 и +0x88 последовательности. Остальные методы таблицы `0x00D738E0`, обход `0x008278D0` и методы сообщения эти поля не трогают. Рендер получает только 0 (плотность тени) и 1 («обёртка» света). На стенде замена 2 и 3 не изменила ни свет, ни тень ([стенд](../../analysis/game-bench.md) §127).

**Направление солнца и тени задаёт другой класс, [EARSLightMessage](../classes/EARSLightMessage.md).** Его ключи поворачивают один источник `directional_key` из `gf2/globals_global`. Ключи 18:01 и 21:01 повёрнуты одинаково, как и ключи с 04:01 до 06:17, поэтому в сумерках тени стоят на месте. Ночью тот же источник возвращается назад и служит луной.

Источник не поворачивается, пока отличие от нового положения меньше порога в атрибуте 12 (около 0,32°). Поэтому направление в эти часы чуть зависит от того, откуда пришли часы.

Расчёт по ключам совпал с 78 замерами в трёх городах: цвет точнее 0,01 %, направление точнее 0,035° вне часов порога. Поля ключа и таблица — [рендер](../../analysis/renderer.md) §10.4, расчёт — `research/sun_keys.py`.

## Связанное

- [Время суток, свет и погода](../engine/time-of-day.md)
- [Рендер](../engine/render.md)
- [Класс `LightingTODMessage`](../classes/LightingTODMessage.md)
- [Свет, тональная кривая и таблицы цвета: код и данные](../exe/lighting-tone-lut.md)
- [docs/analysis/renderer.md](../../analysis/renderer.md) §10.9
