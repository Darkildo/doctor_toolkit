---
type: question
status: known
confidence: data
editions: ["1.0.789.0"]
stages: [72, 83, 97]
sources: ["docs/formats/cutscenes.md §4.1", "docs/formats/cutscenes.md §6.1", "data/gf2/class_behavior.toml"]
tags: [question, cutscenes, audio]
updated: 2026-12-29
---
# Кто запускает дорожку `aud_*` ролика; поля `underscoreSpecialEvents`; миксы `igc_*.mix`

**Дорожку запускает менеджер роликов**: её id — атрибут 7 `TrinityGameSequence`, сама она — запись `smb` категории `IGC`. Грузится вместе с роликом (`0x00847A50`) или заранее, по сообщению атрибута 3.

**Миксы `igc_NN.mix`** ставят и снимают обработчики Lua (`ApplyMix`, `RemoveMix`) по сообщениям начала и конца. В них громкость 0 у 25–29 категорий мира (болтовня, шаги, оружие, машины, радио), `IGC` 1, `MUSIC` 0,5 или 1, переход 1 с. `igc_10` не глушит ничего. Сам менеджер мир не глушит: своему ролику нужен скрипт.

**Поля `underscoreSpecialEvents`** (`mus_underscore.lua`): 1 название, 2 есть ли метки, 3 дорожка перехода, 4 концовка, 5 режим проигрывания, 6 громкость.

## Связанное

- [Ролики](../systems/cutscenes.md)
- [Звук](../engine/audio.md)
- [Класс `TrinityGameSequence`](../classes/TrinityGameSequence.md)
- [Тип ресурса `mix`](../resources/mix.md)
- [docs/formats/cutscenes.md](../../formats/cutscenes.md) §4.1, §8
