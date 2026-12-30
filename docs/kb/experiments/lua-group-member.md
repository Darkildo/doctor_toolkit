---
type: experiment
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [74, 75]
sources: ["docs/analysis/game-bench.md §116.2", "docs/analysis/lua-api.md §3", "crates/doctor-toolkit/tests/corpus/lua_api.rs"]
tags: [bench, lua, simgroup]
updated: 2026-12-30
---
# Объект мода в группе Lua

## Через имя группы

В Гаване добавили `TriggerBox` с обычным GUID. В паре E/F поменяли только атрибут 2 пакета [Entity](../classes/Entity.md). Без него `FindGroup("r2_actor")` вернула `nil`. Со строкой `r2_actor` группа уже была в игре после загрузки зоны. Счётчик равен 1, при обходе вернулся полный GUID из SimGroup. Вызывать `RegisterGroup` и `Base(строка)` здесь не требуется.

```lua
local g = GroupManager:FindGroup("r2_actor")
if g then
    g:ForEachMember(function(o) print(tostring(o)) end)
end
```

## Через особый GUID

В двух копиях Гаваны изменили только GUID добавленного [TriggerBox](../classes/TriggerBox.md). В контроле `Base` вернула пустую ссылку. Во второй копии объект с байтами `2a0000004b0000006c0000008d000000` доступен по строке `{0000002A-004B-0000-6C00-00008D000000}`.

Пример для этого объекта после загрузки зоны. До вызова методов надо сверить полный результат поиска. Пустая ссылка сама по себе истинна, при передаче в `AddMember` она [роняет игру](../exe/known-crashes.md).

```lua
local id = "{0000002A-004B-0000-6C00-00008D000000}"
local obj = Base(id)
if tostring(obj) == id then
    local g = GroupManager:RegisterGroup("dt_grp_r2")
    g:AddMember(obj)
    g:ForEachMember(function(o) print(tostring(o)) end)
    g:RemoveMember(obj)
end
```

Счётчик членов изменился 0 → 1 → 0. При обходе непустой группы получен ровно один объект с ожидаемым GUID. `IsMember` возвращает свой аргумент и до добавления, и после. `Clear` оставляет группу непустой.

## Подробнее

- [Стенд](../../analysis/game-bench.md) §116.2
- [Почему для Base нужен особый GUID](../questions/lua-groups-and-objects.md)
