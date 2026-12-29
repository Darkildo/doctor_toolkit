---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 97]
sources: ["docs/formats/cutscenes.md §8", "docs/analysis/game-bench.md §107"]
tags: [question, cutscenes, zones]
updated: 2026-12-29
---
# Какое состояние интерьера и какие зоны заданий игра держит во время ролика

**Никакого особого: ролик не трогает ни интерьер, ни зоны.** Менеджер прячет людей и машины, останавливает часы и грузит только потоки кадров. Загружено то, что вокруг игрока, а вариант `venue_055` / `055b` / `055c` выбирает задание.

Стенд ([опыт](../experiments/cutscene-clips-and-proportions.md)): за время `igc16` и `igc13` к списку потоков добавились только их кадры, ни один объект интерьера не изменился.

**Следы пуль у `venue_046`** — объект зоны `bonnie/medium/zone8`, которым владеет `FuncSpawn`: игра создаёт его по сообщению `cp_627_spawn_bullet_decal`. Просмотр в редакторе `FuncSpawn` не учитывает и рисует его всегда.

## Связанное

- [Ролики](../systems/cutscenes.md)
- [Зоны мира и их подгрузка](../engine/zones.md)
- [docs/formats/cutscenes.md](../../formats/cutscenes.md) §8
