---
type: question
status: partial
confidence: data
editions: ["1.0.789.0"]
stages: [72]
sources: ["docs/formats/resource-types.md §1", "docs/formats/logic-types.md §1", "docs/navigation.md §2", "research/resource_tables.py"]
tags: [question, hash, names]
updated: 2026-12-29
---
# Идентификаторы текстур, переменных и прочих ресурсов

В 28 246 парах `tg4h`/`tg4d` третий id — CRC-32 пакета, четвёртый — CRC-32 **пакета и имени подряд**. Например, `assets_shared_fontsbuttons` даёт `9CF57F36`. Проверка — `every_texture_parses_pairs_and_converts`, функция — `resource::tg4::texture_id`.

У `variabledictionary` нужно различать ключ записи для сохранений и SDBM имени в нижнем регистре для поиска из Lua (`0x004423F0`). Первый хранится отдельно, способ получения его из имени не установлен. Для `smb` и `sbk` известен SDBM пути сборки. У id мешей не установлен полный вход SDBM.

## Следующий шаг

Сравнить одноимённые записи словарей в разных потоках и пройти от места регистрации ключа в `0x004423F0` до поиска по имени. Для мешей сверить имена моделей и LOD с путями в исходных данных уровня.

## Связанное

- [Хэши имён и сжатие](../engine/hashing.md)
- [Тип ресурса `tg4h`](../resources/tg4h.md)
- [Тип ресурса `variabledictionary`](../resources/variabledictionary.md)
- [docs/navigation.md](../../navigation.md) §7
- [docs/formats/logic-types.md](../../formats/logic-types.md) §1, §2
