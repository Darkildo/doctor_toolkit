---
type: exe
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [98]
sources: ["docs/formats/resource-tables.md", "research/resource_tables.py", "research/light_fields.py", "docs/analysis/game-bench.md §112"]
tags: [exe, resource-type, effects, materials, lighting]
updated: 2026-12-30
---
# Таблицы эффектов, материалов и света

| Адрес | Что делает |
|---|---|
| `0x004351D0` | Загрузка таблицы событий и поверхностей `ism` |
| `0x004352C0`, `0x00435300` | Имя события → хэш, выбор ячейки и GUID эффекта |
| `0x004354C0`, `0x00435500` | Поиск строки по событию и столбца по поверхности |
| `0x00441AE0`, `0x00441B10` | Таблица номеров материалов `mnl` и поиск по ключу |
| `0x004C4CB0` | Два запроса в `mnl`, запись номера или запасного ключа |
| `0x00890FD0` | Загрузка списков замен, привязка к потоку |
| `0x008900D0`, `0x00890E40` | Номер списка из `ZoneRenderLOD`, поиск по потоку и номеру |
| `0x0044DD50`, `0x0044DEC0` | Загрузка источников `lighttoc` и освобождение по счётчику ссылок |
| `0x0044DF10`, `0x0044E3E0` | Поля записи источника по командам EARSLight и EARSBoxLight |
| `0x004AA3B0`, `0x004AAC50` | Создание источника и расширенного источника с двумя матрицами |

[Раскладки](../../formats/resource-tables.md) и [проверка по файлам](../../analysis/game-bench.md) §112.
