---
type: question
status: partial
confidence: data
editions: ["1.0.789.0"]
stages: [72]
sources: ["research/export_paths.py", "research/mesh_paths.py", "docs/formats/geometry.md §1", "docs/formats/resource-types.md §1", "docs/formats/logic-types.md §1", "docs/navigation.md §2", "research/resource_tables.py"]
tags: [question, hash, names]
updated: 2026-12-30
---
# Идентификаторы текстур, переменных и прочих ресурсов

В 28 246 парах `tg4h`/`tg4d` третий id — CRC-32 пакета, четвёртый — CRC-32 **пакета и имени подряд**. Например, `assets_shared_fontsbuttons` даёт `9CF57F36`. Проверка — `every_texture_parses_pairs_and_converts`, функция — `resource::tg4::texture_id`.

У `variabledictionary` 98 разных ключей записей при 89 именах.
`Bridge_test` повторяется семь раз, `Compound_Variable` четыре раза.
Из одного имени ключ записи получить нельзя. Загрузчик сверяет первое
слово (`0x00442440`), а при поиске из Lua сверяется второе, SDBM имени
в нижнем регистре (`0x00442158`).

У 25 id `mesh` (75 образов) совпал SDBM пути из каталога `treemodel`,
имени модели и расширения `.dae`. Для 24 id есть ссылки на оба ресурса
в одной метамодели. Проверка — `research/mesh_paths.py`.
С каталогами из строк материалов найдено в общей сложности 1 995 разных
id мешей из 7 128, включая предыдущие 25. У 109 из них основу пути
предположили по другим каталогам. Ещё одна проверка по парным именам
`.meta.xml` и `.dae` охватывает 141 разное поле `+0x28` метамодели,
включая 23 имени по данным деревьев. Подробности и пересечения групп —
[геометрия](../../formats/geometry.md) §1.
Для `smb` и `sbk` известен SDBM пути сборки.

## Следующий шаг

Проверить ключи одноимённых переменных с учётом пути исходного словаря.
Проверить оставшиеся пути для `belt_police`, теней машин и колёс.
Для метамоделей без прямых ссылок на меши пока не хватает имён каталогов.

## Связанное

- [Хэши имён и сжатие](../engine/hashing.md)
- [Тип ресурса `tg4h`](../resources/tg4h.md)
- [Тип ресурса `variabledictionary`](../resources/variabledictionary.md)
- [docs/navigation.md](../../navigation.md) §7
- [docs/formats/logic-types.md](../../formats/logic-types.md) §1, §2
