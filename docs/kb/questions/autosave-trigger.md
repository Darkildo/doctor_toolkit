---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [76, 77]
sources: ["docs/formats/save.md §17", "docs/analysis/game-bench.md §101", "data/gf2/class_behavior.toml", "godfather2.exe 0x008F1160, 0x008F6120"]
tags: [question, saves, autosave]
updated: 2026-12-29
---
# Когда срабатывает автосохранение и кто шлёт сообщение объектам AutoSave

Решают данные, а не код. Единственный [AutoSave](../classes/AutoSave.md) (`gf2/globals_global`) пишет файл по `cp_do_autosave_now`. Это сообщение шлют:

- начало 21 чекпоинта (`checkpoint_NNN_started`);
- наём человека, убийство по заказу, одолжение, гибель семьи — если переменная `autosave_recruits`, `autosave_hits`, `autosave_favors` или `autosave_family` равна 1;
- захват заведения (`autosave_venues`) — через `manual_save_after_extortion_allowed`;
- миссии, напрямую: перед этим они выключают общее правило сообщением `autosaves_<вид>_disable` и потом возвращают `…_enable`.

Проверено на стенде для убийства по заказу: при 1 `iMsgHitMissionComplete` пишет файл, при 0 — нет, в обоих порядках ([опыт](../experiments/save-state-and-spawn.md)). Остальные поводы — по файлам игры.

Сохранение не начнётся, если менеджер занят другой операцией или бит 3 слова `+0x10` снят (`0x008F3710`). Кроме `AutoSave`, автосохранение зовут три места кода; их назначение — догадка: меню настроек (`0x009757C0`), другой экран меню (`0x0096CAB0`), конец сетевой игры (`0x008A4AE0`).

Моду достаточно послать `cp_do_autosave_now`.

## Связанное

- [Сохранения](../systems/saves.md)
- [Сюжет](../systems/story.md)
- [Файл сохранения](../../formats/save.md) §17
