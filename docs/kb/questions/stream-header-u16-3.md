---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 84, 89]
sources: ["docs/analysis/world.md §4", "docs/analysis/game-bench.md §104", "docs/formats/stream.md §6.1"]
tags: [question, stream]
updated: 2026-12-29
---
# Смысл u16 со значением 3 в заголовке потока

Игра это поле **не читает**. Заголовок `3slo` разбирает тот же код, что и блоки (`0x004D0DB0`): незнакомый тег он пропускает и перешагивает на длину из слова `+4`, то есть на 12 байт. До `+0x08` и `+0x0A` дело не доходит.

Проверено в игре: с числами 9 и 77 вместо 2 и 3 в `queens.str`, `queens/local.str` и `globals_global.str` игра запускается и играет.

Что числа значили у сборщика — неизвестно; похоже на версию (догадка). Тулкит поток с другой версией не открывает, менять их незачем.

## Связанное

- [Потоки `.str` и их загрузка](../engine/stream-loading.md)
- [Менеджер потоков: запрос, запись, выгрузка](../exe/stream-manager.md)
- [docs/formats/stream.md](../../formats/stream.md) §6.1
