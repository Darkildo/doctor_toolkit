---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 74, 75]
sources: ["docs/scripts.md §9", "docs/analysis/lua-api.md §3", "docs/analysis/lua-api.md §4", "docs/analysis/game-bench.md §35", "crates/doctor-toolkit/tests/corpus/types.rs", "docs/analysis/game-bench.md §110", "docs/analysis/game-bench.md §116.2"]
tags: [question, lua, simgroup]
updated: 2026-12-30
---
# Откуда скрипту Lua брать объекты игры (группы, функция `Base`)

[Проверено в игре](../experiments/lua-group-member.md) на своём `TriggerBox`. При обычном GUID задайте в `Entity.2` имя группы, например `r2_actor`. После загрузки зоны вызовите `GroupManager:FindGroup("r2_actor")`, проверьте наличие группы и обойдите её через `g:ForEachMember(fn)`. В `fn` передаётся готовая ссылка. На стенде GUID участника совпал с исходным.

Для ссылки из `Base` при создании объекта задайте уникальный GUID с байтами `XX000000 YY000000 ZZ000000 WW000000`. Из Lua после загрузки зоны вызовите `Base("{000000XX-00YY-0000-ZZ00-0000WW000000}")`. До передачи в группу сверьте `tostring(obj)` с полной ожидаемой строкой в верхнем регистре. При пустой ссылке методы с объектом [роняют игру](../exe/known-crashes.md).

У такого объекта работают `AddMember`, `GetMemberCount`, `ForEachMember`, `RemoveMember` и `RemoveFromAllGroups`. Методу добавления нужен интерфейс `Entity` (`0x38523FC3`). `IsMember` и `Clear` — заглушки.

## Ограничения

Разбор `0x0046B4D0` в `Base` сдвигает байт. Из 32 цифр остаются восемь. Другой GUID с теми же байтами 0, 4, 8 и 12 может привести к тому же объекту мода. На стенде без правки `Base` вернула пустую ссылку для 230 объектов 91 класса (§35).

Проверка всех 111 518 объектов 2 006 SimGroup не нашла GUID, у которого в каждом четырёхбайтовом слове последние три байта нулевые. Такой GUID необходим для совпадения с результатом разбора. Кроме того, в `0x0046B980` после разбора и поиска `0x00445FF0` проверяется бит `0x08000000` поля `+0x14`. Даже подходящая форма GUID не гарантирует работающую ссылку.

## Связанное

- [Lua в игре](../engine/lua.md)
- [Что лежит в данных сообщения (`data`) и как читать их из Lua](lua-message-data.md)
- [docs/scripts.md](../../scripts.md) §9
- [Lua-API движка](../../analysis/lua-api.md)
- [Функции и таблицы Lua из exe: полный список](../exe/lua-functions.md)
- [Lua-API на стенде: что проверено](../experiments/lua-api-on-bench.md)
- [Известные падения: адреса](../exe/known-crashes.md)
