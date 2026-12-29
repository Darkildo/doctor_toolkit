---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 96]
sources: ["docs/formats/metamodel.md §5", "godfather2.exe 0x004A30D0, 0x00442BD0"]
tags: [question, metamodel, hash]
updated: 2026-12-29
---
# Входы хэшей 0x20 и 0x2C заголовка metamodel

Из чего считались хэши — не найдено, но для правки это не нужно: чтения полей 0x20, 0x24, 0x28 и 0x2C в `godfather2.exe` нет. Загрузчик `0x004A30D0` сверяет магию, версию 14 и размер; ссылки по GUID ищет `0x00442BD0`. Новому metamodel годятся значения образца.

Поле 0x20 — `sdbm("metamodel")` у 8 591 ресурса; у частей рельефа значения идут подряд, как у имён с номером на конце. Приставку `0x5731CF7B` перебором до семи знаков подобрать не удалось. Поле 0x2C — 588 разных значений, 0 у 4 616 ресурсов.

## Следующий шаг

Нужен только для имён: подбирать приставку по словарю путей сборки.

## Связанное

- [Тип ресурса `metamodel`](../resources/metamodel.md)
- [Хэши имён и сжатие](../engine/hashing.md)
- [docs/formats/metamodel.md](../../formats/metamodel.md) §5
