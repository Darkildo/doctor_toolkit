---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 83]
sources: ["docs/formats/dialogues.md §3.1", "docs/formats/dialogues.md §8"]
tags: [question, dialogues, speech]
updated: 2026-11-16
---
# Какой `chv` говорит реплику диалога

Правило игры найдено на этапе 83 по коду; тулкит выводит по нему голос говорящего, на стенде оно не сверено.

## Что известно

- У говорящего четыре слота наборов речи — атрибуты 0–3 пакета [ChatterComponent](../classes/ChatterComponent.md) (читатель `0x006F38A0`).
- Событие ищется в слотах в порядке 3, 2, 1, 0 (`0x006F3B80`); говорит первый набор, в котором событие есть.
- Объект [SimpleChatterBox](../classes/SimpleChatterBox.md) может дать свой набор (атрибут 7): тогда событие сначала ищут в нём (`0x006F2070`).
- `chv` находится по GUID ресурса (`0x006F4680`).

- Переход «диалог → NPC → `ChatterComponent` → `chv`» построен (`Catalog::voices_of`): редактор и `dialogue --read` показывают реплику из набора персонажа, новые слова идут в него же.
- У 360 реплик 143 диалогов события нет ни в одном наборе персонажа, который диалог начинает (`dialogue-check --all`: у 322 событие есть в другом наборе — `other_voice`, у 38 нет ни в одном — `no_sound`). Догадка: задание меняет наборы — атрибуты 20–23 `ChangeNPCSettings` похожи на те же четыре слота.

## Следующий шаг

Прочитать, что `0x0070FBD0` делает с атрибутами 20–23 `ChangeNPCSettings`; сверить голос на стенде (диалог с Майклом на террасе, запись звука).

## Связанное

- [Диалоги F2F и речь](../systems/dialogues.md)
- [Класс `ChatterComponent`](../classes/ChatterComponent.md)
- [Тип ресурса `chv`](../resources/chv.md)
- [docs/formats/dialogues.md](../../formats/dialogues.md) §3.1, §8
