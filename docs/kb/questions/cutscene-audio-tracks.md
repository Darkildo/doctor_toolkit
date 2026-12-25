---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 83, 97]
sources: ["docs/formats/cutscenes.md §4.1", "docs/formats/cutscenes.md §8", "data/gf2/class_behavior.toml"]
tags: [question, cutscenes, audio]
updated: 2026-12-25
---
# Кто запускает дорожку `aud_*` ролика; поля `underscoreSpecialEvents`; миксы `igc_*.mix`

Дорожку запускает менеджер роликов: её id — атрибут 7 объекта `TrinityGameSequence` (четыре одинаковых слова), сама дорожка — запись банка `smb` категории `IGC`. Грузится она вместе с запуском ролика (`0x00847A50`) или заранее, по сообщению атрибута 3.

Не известно, что значат поля 2–5 записей `underscoreSpecialEvents` и что делают миксы `igc_*.mix` с громкостью речи и музыки. Этап 83: формат `mix` разобран (`docs/formats/audio.md` §14), миксы читаются командой `mix`.

Дорожку ролика называет сам объект `TrinityGameSequence`: атрибут 7 — id записи `smb` (16 из 16 нашлись, `docs/formats/audio.md` §17). Код запуска не прочитан.

## Следующий шаг

Сравнить каналы `igc_NN.mix` с `global_default.mix` командой `mix`.

## Связанное

- [Ролики](../systems/cutscenes.md)
- [Звук](../engine/audio.md)
- [Класс `TrinityGameSequence`](../classes/TrinityGameSequence.md)
- [Тип ресурса `mix`](../resources/mix.md)
- [docs/formats/cutscenes.md](../../formats/cutscenes.md) §4.1, §8
