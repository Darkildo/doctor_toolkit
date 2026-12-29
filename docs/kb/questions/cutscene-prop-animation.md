---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 93, 97]
sources: ["docs/formats/cutscenes.md §5", "docs/analysis/game-bench.md §107"]
tags: [question, cutscenes, animation]
updated: 2026-12-29
---
# Анимация предметов в роликах

**Предмет для движка — такой же актёр**, только без одежды: свой объект `Animated`, свой риг, свой банк с одним клипом. Таких 536 из 1 502 актёров.

- Клип двигает кости рига предмета: у стакана и оружия это одна `m_root`, у машины 18 костей, у самолёта 11.
- К руке предмет не прикреплён: стакан и рука просто сняты в одной сцене. Команда прикрепления `0x212` в игре не встречается.
- В `igc13` на стенде время клипа у людей и предметов одинаково до тысячных ([опыт](../experiments/cutscene-clips-and-proportions.md)).

`cutscene create` предметов пока не делает: чего не хватает — таблица в `cutscenes.md` §10.3а.

## Связанное

- [Ролики](../systems/cutscenes.md)
- [Анимация: скелеты, клипы, граф](../engine/animation.md)
- [docs/formats/cutscenes.md](../../formats/cutscenes.md) §8
