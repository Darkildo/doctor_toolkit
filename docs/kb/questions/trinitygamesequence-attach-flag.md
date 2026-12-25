---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 97]
sources: ["docs/formats/cutscenes.md §4.1", "docs/formats/cutscenes.md §9.1", "data/gf2/class_behavior.toml"]
tags: [question, cutscenes, simgroup]
updated: 2026-12-25
---
# Какой атрибут задаёт флаг привязки `TrinityGameSequence` (+0x118, бит 2)

Атрибут 12: читатель `0x00848170` кладёт его в бит 2 слова `+0x118`. С ним ключи ролика отсчитываются от матрицы объекта; в файлах игры матрицы нет ни у одного ролика. Атрибут 7 — id звука ролика в банке речи. Остальные атрибуты — в таблице формата.

## Связанное

- [Класс `TrinityGameSequence`](../classes/TrinityGameSequence.md)
- [Ролики](../systems/cutscenes.md)
- [Ролики: секвенсор Trinity](../exe/cutscenes-sequencer.md)
- [docs/formats/cutscenes.md](../../formats/cutscenes.md) §4.1, §9.1
