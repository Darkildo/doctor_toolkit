---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [73, 79, 85, 86]
sources: ["godfather2.exe 0x006AF820", "godfather2.exe 0x006AF7D0", "godfather2.exe 0x00E50D08", "data/gf2/enums.toml", "research/enum_values.py", "docs/formats/trb.md §2"]
tags: [question, simgroup, types, economy]
updated: 2026-12-29
---
# Имена типов зданий (`Building` 1)

Имена есть в самой игре: их возвращает `0x006AF820` по полю типа заведения (`+0xC4`).

| Тип | Имя | Что это | Зданий |
|---:|---|---|---:|
| 0 | Business | прочее заведение, вне колец | 9 |
| 1 | Racket | точка рэкета | 32 |
| 2 | Compound | укрепление семьи | 6 |
| 3 | Doctor | врач | 4 |
| 4 | Bank | банк | 4 |
| 5 | Safehouse | убежище игрока | 3 |
| 6 | Filler | здание без роли, карты мультиплеера | 23 |
| 7 | Police | участок | 3 |
| 8 | Airport | аэропорт | 3 |
| 9 | Hangout | дом человека чести | 35 |

В войне семей участвуют только 0 и 1. Номер дома человека чести стоит в атрибуте 2 его [HitMission](../classes/HitMission.md).

Состояния заведения (`+0x16C`) тоже названы, `0x006AF7D0`: 0 Open, 1 Closed, 2 Repairing, 3 Smoldering, 4 Burning. Их сравнивает [TestBuildingState](../classes/TestBuildingState.md).

Подписи на экране — тексты с именами `building_type_…`; их число и названия могут отличаться от имён в коде.

## Связанное

- [Перечисление `building_type`](../enums/building_type.md), [состояния](../enums/venue_state.md)
- [Перечисление `venue`](../enums/venue.md)
- [Класс `Building`](../classes/Building.md)
- [Экономика](../systems/economy.md), [семьи и война](../systems/families.md)
