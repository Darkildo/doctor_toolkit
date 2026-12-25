---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [73, 83]
sources: ["docs/formats/audio.md §17", "godfather2.exe 0x005E4950, 0x005F0600", "data/gf2/attr_types.toml", "crates/doctor-toolkit/src/level_sound.rs"]
tags: [question, simgroup, audio, types]
updated: 2026-12-25
---
# Ссылки на звук в атрибутах: как GUID находит звук

У 34 атрибутов-ссылок (`Door` 19–21, `CarAudio` 3–6, 9, 11, `SimpleCarAudio`, `PlaySound` 3–4, `PlayAudioStream` 3, `Item` 25–26, `TrinityGameSequence` 7, `AmbientAudioConfiguration`) значение — слово, повторённое четыре раза, а ресурса с таким id нет.

## Ответ

- Звук банка: игра сворачивает GUID в ключ таблицы банка `sbk` — `((a·33 + b)·33 + c)·33 + d` по его словам (`0x005E4950` → `0x005F0600`). У четырёх равных слов g ключ — 37060·g. Поэтому ни имя, ни хэш имени в ссылке не видны.
- Проверено на данных: найдены все ссылки `Door`, `CarAudio`, `SimpleCarAudio`, `Item`; 7 из 7 у `PlaySound` 3 и 318 из 321 у `PlaySound` 4.
- Потоковый звук: `PlayAudioStream` 3 (135 из 138) и `TrinityGameSequence` 7 (16 из 16) — id записи банка `smb`.
- Свёртка обратима: для любого звука банка тулкит строит GUID, которым объект его назовёт (`level_sound::emitter_guid`).

## Что осталось

- Ссылки `AmbientAudioConfiguration` ни там, ни там не нашлись.

## Связанное

- [Звук](../engine/audio.md)
- [Класс `Door`](../classes/Door.md)
- [Класс `PlaySound`](../classes/PlaySound.md)
- [Этап 73](../research/stage-73.md)
