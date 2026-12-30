---
type: question
status: partial
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 73, 74, 78]
sources: ["docs/analysis/game-bench.md §147.4", "docs/analysis/game-bench.md §116.3", "docs/analysis/message-bus.md §4.1", "docs/scripts.md §9", "docs/logic-graph.md §1", "data/gf2/messages.toml", "docs/analysis/lua-api.md §2", "docs/analysis/game-bench.md §35", "docs/analysis/message-bus.md §4", "data/gf2/bus_sites.tsv", "docs/analysis/game-bench.md §36", "godfather2.exe 0x0045CA00, 0x004C8510"]
tags: [question, lua, messages]
updated: 2026-12-30
---
# Что лежит в данных сообщения (`data`) и как читать их из Lua

Этап 74 выяснил сторону Lua. Обработчик получает `(self, имя, имяТипа, данные)`: `имяТипа` — то, что сам скрипт передал вторым аргументом `AddMessage` (движок его не сверяет), `данные` — light userdata, сырой указатель из сообщения, или `nil`. `SendMessage(имя, тип, данные)` шлёт указатель на число (`float`), на копию текста, на память userdata или сам light userdata; без строки `тип` данные не уходят. `SendMessageEx` кладёт до восьми значений в структуру `EARS::Framework::Lua::MsgData` (vtable `0xE365DC`) и возвращает то, что дописал слушатель. Читать память по указателю из Lua можно только `GetPositionValues` (три `float`), `GetImpactData` и передачей обратно в `SendMessageEx`. Всё проверено на стенде.

В слове может быть число, адрес поля или указатель на объект данных. У `iMsgOnDeleteEntity` это адрес слушателя. У `iMsgControllerConnect` это номер слота 0…15. Интерпретировать его как указатель нельзя, см. [данные сообщений](../engine/message-data.md).

- Объекты SimGroup кладут указатель на объект (таблица `0x00E31E2C`: на себя или на вошедшего в триггер) либо пересылают полученное слово; у сообщений движка — 18 своих структур.
- Имя типа в подписке (`"BasePtrMsgData*"`, `0x00473EC0`) кодом не читается.
- В типах поле `data` заполнено у 395 из 645 имён движка (у 363 — для всех найденных отправителей) и у 34 145 из 42 185 сообщений файлов игры (у 34 026 — для всех отправителей); источники — места кода (`data/gf2/bus_sites.tsv`) и таблицы `class_data` и `message` в `data/gf2/messages.toml`.
- Lua `SendMessage(имя, второй, данные)` берёт данные из третьего аргумента: число → указатель на `f32`, строка → указатель на копию строки (`exe`, проверено на стенде).

В `Checkpoint` (`0x008FC090`) и `TeamCapturableCSA` (`0x008DFDF0`, `0x008E0460`) передаётся сам объект. `GenericCSA` (`0x008DB4C0`) использует исполнителя действия из `+0x190` (`0x008DB55A`, `0x008DB057`), без него сообщение не шлёт. Два выхода `StandardDamageComponent` (`+0x54`, `+0x64`) передают владельца компонента из `+0x28` или пустую ссылку. Конструктор `0x009AF100` копирует указатель из `+0xC`, у игрока оба совпали с адресом игрока. Выход `+0x5C` отправляется без данных через секунду (`0x009AF9CC`).

В [§147.4](../../analysis/game-bench.md) прочитаны выходы ещё 31 класса. У `EnterExitTrigger` данные есть только при бите 4 атрибута 6 (34 объекта из 576), у остальных слово равно 0. В структуре урона `+0x40` — время симуляции, `+0x44` — флаги.

## Следующий шаг

Сверить GUID исполнителя `GenericCSA` и владельца `StandardDamageComponent` в `live log --messages` непосредственно при отправке. Остались слова `+0x34` и `+0x3C` структуры урона `0x00D6A7A8` и 13 классов, названных в [§147.4](../../analysis/game-bench.md).

## Связанное

- [Данные сообщения](../engine/message-data.md)
- [Lua в игре](../engine/lua.md)
- [Шина сообщений](../engine/message-bus.md)
- [Шина сообщений: имена, подписка, отправка](../exe/message-bus.md)
- [docs/scripts.md](../../scripts.md) §9
- [Lua-API движка](../../analysis/lua-api.md)
- [Функции и таблицы Lua из exe: полный список](../exe/lua-functions.md)
- [Lua-API на стенде: что проверено](../experiments/lua-api-on-bench.md)
- [Разбор шины сообщений](../../analysis/message-bus.md) §4
