# Python-привязки

Этап 12: модуль `doctor_toolkit` для исследовательских
ноутбуков и пакетных скриптов модов. Привязки тонкие: каждый объект оборачивает
тип библиотеки, каждый метод вызывает одну функцию библиотеки, поэтому формат
данных, проверки и сообщения об ошибках те же, что у CLI и GUI.

Код: `crates/doctor-toolkit-py/` (крейт `pyo3`, `cdylib`), пакет
`crates/doctor-toolkit-py/python/doctor_toolkit/` (реэкспорт, `testing`,
заглушки типов `_native.pyi`), тесты `crates/doctor-toolkit-py/tests/`
(pytest), примеры `examples/python/`.

## 1. Сборка

Для Windows x86-64 колесо есть среди файлов выпуска:
`pip install doctor_toolkit-<версия>-cp39-abi3-win_amd64.whl`. Для сборки
нужны Rust (тулчейн проекта) и Python ≥ 3.9. Модуль собирается `maturin` в
стабильном ABI (`abi3`): одно колесо подходит ко всем CPython от 3.9.
Заголовки Python не нужны.

```sh
python3 -m venv .venv && . .venv/bin/activate
pip install maturin pytest
cd crates/doctor-toolkit-py
maturin develop --release          # собрать и поставить в .venv (редактируемо)
maturin build --release            # колесо в target/wheels/
pytest                             # тесты на синтетической игре
EARS_GF2_DIR="/path/to/The Godfather II" pytest   # плюс тесты на файлах игры
```

Если активны и conda, и venv, `maturin` просит оставить одно: `env -u
CONDA_PREFIX maturin develop`.

Крейт входит в workspace, но не в `default-members`: `cargo build` и `cargo
test` его не собирают, `--workspace` собирает. В `.cargo/config.toml` заданы
`PYO3_BUILD_EXTENSION_MODULE=1` и `PYO3_NO_PYTHON=1`: модуль не линкуется с
`libpython` (его загружает интерпретатор) и собирается без интерпретатора,
поэтому `cargo build --workspace`, `cargo clippy --workspace` и `cargo test
--workspace` работают и на машине без Python. Rust-тестов у крейта нет
(`test = false`): тестовый бинарник не слинкуется без `libpython`; тесты
написаны на Python. `build.rs` добавляет флаги линковки модуля для macOS.

## 2. Обзор API

```python
import doctor_toolkit as dt

game = dt.Game("/path/to/The Godfather II")
game.streams                        # ['gf2/cuba', ..., 'gf2/frontend', ...]
stream = game.stream("gf2/frontend")
for r in stream:                    # Resource: key, type, ids, data_size, compressed, ...
    print(r.key, r.type, r.data_size)
data = game.read("gf2/frontend:tg4h:00000000.4802e0a7.f3d257db.9cf57f36")   # bytes
for r in game.resources("simgroup", streams=["gf2/cuba"]):
    group = r.parse()               # dict
```

Ключ ресурса — строка `поток:тип:ids` (`docs/workspace.md` §1); везде, где
нужен ключ, можно передать и `Resource`. Тип — тег (`"tg4h"`), шестнадцатеричный
id (`"0xcdb9d42b"`) или число.

| Объект | Что даёт |
|---|---|
| `Game(root)` | `streams`, `tocs`, `stream(name)`, `resources(type, streams)` (ленивый итератор по потокам), `resource(key)`, `read(key)`, `toc(path)`, `index()`, `workspace()`, `init_workspace()`, `mods()`, `unpack()`, `pack()`, `integrity()`, `archive_entries()`, `archive_sound(name)` |
| `Stream` | отображённый в память файл: `len()`, индексация, итерация, `resources(type)`, `find(type, id)`, `get(key)`, `read(i)`, `textures()` |
| `Resource` | заголовок (`key`, `type`, `type_id`, `ids`, `id`, `data_size`, `stored_size`, `compressed`, `mem_policy`), `read()`, `parse()`, `texture()`, `string_table()`, `model()`, `to_dict()` |
| `Texture` | `name`, `package`, `width`, `height`, `format`, `kind`, `mip_count`, `layer_count`, `params`, `keys`; `to_png(layer)`, `to_dds()`, `rgba(layer)` → `(w, h, bytes)`, `replaced_by(png_or_dds)` |
| `StringTable` | `items(language)`, `get`/`set`, `t[hash]`, `t[hash] = text` (во всех языках), `to_dict()`, `to_bytes()`, `StringTable.parse(bytes)` |
| `Model` | `records`, `vertices(i)`, `triangles(i)` — упакованные буферы; `to_glb(index=None)`, `export(path, index=None, format=None)` — glb, fbx, obj, usd, usda, usdc, usdz |
| `Font` | `glyphs`, `metrics`, `atlas` (`Texture`), `to_dict()` |
| `Sound` | `sample_rate`, `channels`, `duration`; `to_wav()`, `pcm()`, `to_snu()` |
| `Index` | `search(query, limit)`, `count(query)`, `record(key)`, `refs(key)`, `users(keys)` (кто называет удаляемое), `keys(type, stream)`, `lookup(hash)`, `refresh()` |
| `Workspace` | `changes`, `history`, `read`/`data`/`original_data`, `set_data`, `set_many`, `import_texture`, `import_model`, `edit_states`, `export_model`, `import_animation`, `set_clip_events`, `set_animation_graph`, `string_table`, `set_string_table`, `edit_strings`, `revert`, `remove_resources(keys)`, `undo`/`redo`, `status()`, `diff()`, `apply()`, `unapply()`, `build_mod()`, `stale()` и `rebase(only=…, keep=…, take_base=…)` — правки, сделанные на прежних данных модов под ними, и их перенос на нынешние (этап 111, `docs/project.md` §0.3); уровни, логика, миссии, проверки — §4.2–4.9 |
| `ModManager` | `mods`, `install`, `install_workspace`, `uninstall`, `enable`, `move`, `sort` (порядок по зависимостям и правилам модов, этап 71), `dependents`, `conflicts`, `compare`, `disputes`, `reconcile` (сравнение двух модов и патч согласования, `docs/mods.md` §3.5–3.6), `clashes`, `check`, `status`, `apply`, `unapply`, `export`; 1.9: `variants`, `choose` и `install(variants={"группа": ["вариант"]})`, `review` (что изменит файл мода), `places` (моды на одном месте), `export_set`, `import_set` (`docs/mods.md` §1.11, §3.7–3.9) |

Функции модуля: `sdbm`, `crc32`, `fnv1a` (строка или байты), `hash_all(text)`,
`type_id(tag)`, `type_name(id)`, `lookup(hash)` (встроенные списки имён),
`parse_key(key)`, `decode(type, bytes)` (разбор данных без игры),
`sound_from_snu(bytes)`, `animation_bank(bytes)` (клипы `bnk` с событиями),
`animation_graph(bytes)` (входы и деревья узлов банка, проверки, число слотов;
`docs/formats/anim-graph.md`),
`animation_glb(...)` (клипы в glTF, `docs/formats/characters.md` §6), `mod_info(path)`,
`find_games()` (установленные копии игры), `read_save(path)` (сохранение, только
чтение), `release_check(game, mod_zip)`, `mission_example()`, `param_schemas()`,
`testing.build_sample_game(dir)`, `testing.build_level_game(dir, content)`.

Полные сигнатуры и описания — в `python/doctor_toolkit/_native.pyi`
(подхватываются IDE и `mypy`) и в docstring-ах (`help(dt.Workspace)`). Тест
`test_types.py` сверяет заглушки с модулем.

Структуры параметров (описание миссии, персонажа, диалога, связи мода) — обычные
словари; их типы лежат в `doctor_toolkit.params` (`MissionSpec`,
`CharacterSpec`, `DialogueScript`, `ModRelations`, …). Файл создаёт
`crates/doctor-toolkit-py/tools/gen_params.py` из схем библиотеки
(`dt.param_schemas()`), руками его не правят. Ключ, которого у структуры нет, —
ошибка с путём: `mission.goals[0] has no `txet`; it has: …`.

### 2.1 Разобранные ресурсы

`Resource.parse()` выбирает разбор по типу:

| Тип | Результат |
|---|---|
| `tg4h`, `tg4d` | `Texture` (пара заголовок + данные) |
| `lh2` | `StringTable` |
| `mesh` | `Model` (вместе с `meshvolatile`) |
| `ffn` | `Font` с атласом из того же потока |
| `sbk` | `list[Sound]` |
| `simgroup`, `metamodel`, `variabledictionary`, `partsdb`, `graph`, `mobface` | dict — тот же JSON, что `logic-export` |
| `rcb`, `lua`, `hkx`, `bnk`, `tob` | dict — сериализация библиотеки (`bnk`: клипы и события без кадров) |
| `material` | dict: `name`, `name_hash`, `shaders`, `shadow_shader`, `params`, `shading` (шейдер, семейство, текстуры, оттенки — `docs/formats/characters.md` §2) |
| `apx` | dict: `title`, `blocks`, `textures` (`list[Texture]`) |
| прочие | `InvalidArgumentError` «no parser» |

Объекты SimGroup в dict несут `class`, `class_name`, `guid`, `name`,
`position` (строка переноса матрицы `CMD_LoadMatrix`), `model` (id metamodel),
`packets` с атрибутами. Хэши и GUID — шестнадцатеричные строки, как в JSON CLI.

Скрипты Lua (`docs/formats/lua.md`):

```python
out = dt.lua_decompile(res.read())      # source, round_trip, detail, errors
chunk = dt.lua_compile(out["source"].replace("false", "true", 1),
                       dt.decode("lua", res.read())["source"])
ws.set_data(res.key, chunk, "Edit script")
print(dt.lua_listing(chunk))            # инструкции
```

`round_trip` — `"identical"` (перекомпиляция побайтно равна чанку),
`"same_code"` (те же инструкции, другие строки отладки) или `"different"`.
`lua_compile(source, chunk_name="=script", number_size=4)`; 8 — числа
`double` стандартного Lua.

Граф логики миссий (`docs/logic-graph.md`):

```python
g = dt.logic_graph(game, "mission:killingcastro")    # области как у logic-graph
g["overview"]["states"]                               # connected, never_sent, …
for w in g["wires"]:
    src = g["nodes"][w["from"]["node"]]
dt.logic_messages(game, "cp_737_loaded")              # senders, listeners или None
dt.logic_messages(game, "cp_737_", search=True)       # список сообщений
dt.logic_missions(game)                               # [{"name", "streams"}]
dt.logic_schema()                                     # покрытие схемы пинов
dt.message_info("boundary_fade_out")                  # группа, кто шлёт и слушает, данные, уверенность
dt.message_search("cp_325_", limit=10)                # сообщения файлов игры по части имени
dt.enum_values("family")                              # список значений: имена, хэши, источник
dt.attr_types("Building")                             # смысл атрибутов класса: Enum<city>, Ref<…>, MsgIn
dt.logic_check(game)                                  # сообщения правок: коллизии хэшей, один конец
r = dt.logic_run(game, "checkpoint:737", events=["load", "send:cp_737_loaded"], until=60)
r["journal"]                                          # кто кому послал (logic-graph.md §9)
```

`logic_graph(game, scope, hubs=True, all=False, original=False,
workspace=None)`: `hubs` — сообщения с большим числом концов через узел-хаб,
`all` — оставить объекты без сообщений, `original` — без правок рабочего
пространства. `workspace` — чьи правки видны (и ещё не записанный `batch`);
без него — рабочее пространство игры на диске. То же у `logic_messages`,
`logic_run` и `logic_check`. Новые потоки рабочего пространства читаются как
потоки игры. Индекс игры строится один раз на объект `Game`.

Визуальные скрипты (`docs/scripts.md`): `script_compile(graph)` (JSON-текст
или словарь) → `source` (Lua), `chunk` (байты для игры или `None` при ошибках)
и `diagnostics` (словари `severity`, `node`, `pin`, `message`);
`script_trial(graph_или_файл, ["send:go", "wait:2"])` прогоняет скрипт на
макете игры; `script_nodes()` — виды узлов с пинами.

### 2.2 Данные и numpy

Данные возвращаются как `bytes`. Распакованные данные ресурса — новый буфер
(RefPack и разбиение на блоки не дают отдать кусок файла без копии), копия
одна: из буфера библиотеки в `bytes`. Пиксели и вершины удобно смотреть через
numpy без ещё одной копии:

```python
w, h, rgba = texture.rgba()
img = numpy.frombuffer(rgba, numpy.uint8).reshape(h, w, 4)
v = model.vertices(0)
pos = numpy.frombuffer(v["positions"], "<f4").reshape(v["count"], 3)
tri = numpy.frombuffer(model.triangles(0), "<u4").reshape(-1, 3)
pcm = numpy.frombuffer(sound.pcm(), "<i2").reshape(-1, sound.channels)
```

Протокол буфера (memoryview поверх отображённого файла) в стабильном ABI
доступен только с Python 3.11, поэтому не используется.

### 2.3 Ошибки

Ошибки библиотеки — исключения с её сообщением:

| Исключение | Ошибка библиотеки |
|---|---|
| `DoctorToolkitError` | базовый класс всех ниже |
| `FormatError` | `BadMagic`, `UnexpectedEof`, `UnsupportedVersion`, `Malformed`, `Refpack` |
| `InvalidArgumentError` | `InvalidArgument`: неверный ключ, отказ записи (поток изменён другой программой); `NotAGame`: каталог не содержит файлов игры |
| `ModError` | `Mod`: повреждённый мод, отказ применения (мод не подходит, рабочее пространство в игре) |
| `IoError` | `Io`: сообщение содержит путь |
| `LuaSyntaxError` (подкласс `InvalidArgumentError`) | синтаксическая ошибка `lua_compile`; `args` — `(сообщение, строка)` |

Ошибки поиска по имени — стандартные: нет потока или ресурса — `KeyError`,
индекс вне потока — `IndexError`, неверный аргумент Python — `TypeError` /
`ValueError`.

### 2.4 GIL и потоки

Долгие операции отпускают GIL: открытие игры, чтение и распаковка данных,
кодирование PNG/DDS, разбор логики, экспорт glTF, построение и обновление
индекса, поиск, `apply`/`unapply` рабочего пространства и модов, установка и
сборка модов, `unpack`/`pack`, проверка целостности. Их можно запускать из
нескольких потоков Python (`concurrent.futures.ThreadPoolExecutor`). Модуль
объявлен совместимым со свободнопоточным Python. Объекты `Workspace`,
`ModManager`, `StringTable` и `Index.refresh` изменяемые: одновременный вызов
изменяющих методов одного объекта из двух потоков даёт `RuntimeError`
(«already borrowed»), а не гонку.

Рабочее пространство пишет одна программа за раз (`docs/workspace.md`,
«Один писатель»): пока его держит редактор или другая программа, пишущий
метод `Workspace`, `Project.build` и `Game.pack` поднимают `ValueError` с
именем держателя и ничего не пишут. Если другая программа записала его после
того, как скрипт его открыл, операция говорит «changed by another program»:
вызовите `reload()` и повторите.

### 2.5 Типы игры: сообщения, перечисления, смысл атрибутов (этап 73)

Данные встроены в модуль, игра для них не нужна (`docs/logic-graph.md` §2.1).

- `message_info(имя | "0x…")` — словарь: `kind` (`engine` — имя из exe,
  `game` — из файлов игры, `custom` — новое, `unknown` — хэш без имени),
  `name`, `hash`, `usage`, `senders` и `listeners` (класс, атрибут, число
  объектов по всей игре), `scope`, `streams`, `mentions`, `data` (пока
  `"unknown"`), `summary`, `sent_by`, `conf`, `source`, `collides_with` —
  сообщение игры, с которым новое имя совпало по хэшу.
- `message_search(текст, limit=40)` — сообщения файлов игры по части имени.
- `enum_values(ключ)` — список значений (`family`, `city`, `venue`,
  `building_type`, `weapon`, `crew_specialty`, `sound_category`, `emotion`);
  без ключа — все списки.
- `attr_types(класс)` — смысл атрибутов пакета класса: `MsgIn`, `MsgOut`,
  `Ref<Класс>`, `Res<тип>`, `Enum<список>`, `Seconds`, `Money`, `Bool`.
- `logic_check(game)` — проверка сообщений изменённых SimGroup рабочего
  пространства (как `doctor-toolkit logic-check`).

Модуль `doctor_toolkit.gf2_types` (чистый Python с заглушкой `.pyi`,
сгенерирован `doctor-toolkit types-gen` из `data/gf2/`) даёт те же списки для
проверки типов: `Family = Literal["innocent", …]`, `FAMILY` — кортеж значений,
`ENGINE_MESSAGES`, `ENUMS` (списки с источниками), `message_hash(имя)`.

```python
from doctor_toolkit import gf2_types

def owner(family: gf2_types.Family) -> int:
    return gf2_types.enum_hash(family)     # то, что лежит в Building 4

assert "corleone" in gf2_types.FAMILY
```

## 3. Индекс и поиск

```python
index = game.index()                # кэш в ~/.cache/doctor-toolkit/, как у CLI
index.search("type:material rust", limit=20)
index.search("text:Don Corleone")
index.refs("gf2/frontend:tg4h:00000000.4802e0a7.f3d257db.9cf57f36")
index.lookup(0x38523FC3)            # [('Entity', 'sdbm(lower)')]
model.to_glb(index)                 # glTF с материалами, текстурами и скелетом
model.export("model.fbx", index)   # или .obj, .usda, .usdc, .usdz (docs/model-formats.md)
dt.read_model("model.fbx")          # части, материалы, суставы, клипы, как их видит импорт
```

Синтаксис запроса — как у `doctor-toolkit search` (`docs/navigation.md` §3).
`game.index(cache=False)` строит индекс без кэша, `cache="path.bin"` —
с кэшем в указанном файле. Первое построение по всей игре читает ~1,2 ГБ;
дальше читаются только изменённые потоки. `index.refresh()` после `apply`
перечитывает изменённые потоки.

## 4. Рабочее пространство и моды

```python
ws = game.workspace()                          # <game>/_doctor_toolkit/workspace
ws.edit_strings("gf2/text/dd7d7050:lh2:...", {0x1234abcd: "Новый текст"})
ws.import_texture(texture_key, open("new.png", "rb").read())
ws.set_data(key, new_bytes, label="My change")
ws.status(); ws.diff(); ws.undo(); ws.redo()
ws.apply()                                     # запись в игру
ws.unapply()                                   # оригиналы обратно, правки остаются
ws.build_mod("my-mod.zip", "My mod", author="me")   # deltas=False — целые ресурсы, без формата 6
mods = game.mods()
mods.install("my-mod.zip"); mods.apply(); mods.unapply()
```

Правки записываются так же, как CLI: в рабочее пространство, а в игру — только
`apply()`. Проверки те же, потому что их делает библиотека:

- поток, изменённый другой программой, `apply` не перезаписывает без
  `force=True` (`InvalidArgumentError`);
- рабочее пространство не пишет в игру, пока там моды менеджера, и наоборот
  (`ModError`);
- мод, чьи оригиналы не совпадают с игрой, применяется только с
  `ignore_compatibility=True`;
- перед первой записью файл копируется в `_doctor_toolkit/backups`, файлы
  заменяются атомарно, размеры в TOC обновляются.

`set_many({key: bytes})` записывает правки каждого потока одной операцией
(одна отмена на всё — `batch`, §4.2).
`revert(["часть ключа"])` убирает правки по ключу или его части, как CLI.

Открытый `Stream` держит отображение старого файла: после `apply` он
показывает прежние данные (файл заменён атомарно, на Linux старое отображение
остаётся валидным). Для новых данных откройте поток заново или создайте новый
`Game`. На Windows открытый поток мешает замене файла — закрывайте потоки
(`del stream`) до `apply`.

### 4.1 Проект (этап 36)

Мод как папка исходников (`docs/project.md`): те же действия, что
`doctor-toolkit project new/status/build/pull/mod`.

```python
project = dt.Project.create(game, "my_mod", name="My mod",
                            streams=["gf2/frontend"], index=game.index())
project.status()            # {"entries": [{"id", "state", ...}], "to_build": 0, ...}
# … правка файлов в my_mod/src/… …
report = project.build()    # только изменённое, одной операцией рабочего пространства
report["errors"]            # ["src/…/x.json: not valid JSON: …"] — остальное собрано
report["conflicts"]         # изменённое и в файле, и в рабочем пространстве: не собрано без take_files=True
project.build_mod("my-mod.zip")   # зависимости — моды базы проекта (docs/project.md §0.2)
project = dt.Project("my_mod")                  # открыть; игра — из project.toml
dt.project_object_guid("my-mod:simgroup:00000004", "lamp")   # GUID нового объекта
```

`Project.create(..., from_workspace=True)` берёт всё, что меняет рабочее
пространство: заменённые ресурсы, добавленные ресурсы и новые потоки (этап
112); потоки `streams` приходят вместе с тем, что рабочее пространство в
них добавило. `project.pull()` переносит в файлы правки, сделанные мимо
проекта (состояние `out of sync`): все или, при ошибке, ни одной; файл,
изменённый тоже (`conflict`), — ошибка, `take_workspace=True` берёт версию
рабочего пространства. `build_mod()` отказывает, пока есть несобранные
исходники; `stale_ok=True` — собрать мод без них.

Проект как документ (`docs/project.md` §0, §7.1):

```python
project = dt.Project.create(game, "my_zone", empty=True)   # пустой, со своим рабочим пространством
ws = game.workspace(project.root / "workspace")            # его правки
ws.set_data(key, data)
project.sources(index=game.index())   # {"added": [...], "pulled": [], "removed": [], "streams": [], "notes": []}
```

`empty=True` не сочетается с `streams`, `types`, `from_workspace` и
`workspace_dir`. `sources()` пишет исходники всего, что держит собственное
рабочее пространство проекта (`project sources`); `status()` сообщает ещё
`new_streams` (поток, создан ли он в рабочем пространстве) и
`removed_streams`, состояние записи может быть `removed`.

### 4.2 Одна операция — одна отмена; `batch`

Каждый метод, который меняет рабочее пространство, записывает одну отменяемую
операцию или, при ошибке, ничего. Несколько действий соединяет `batch`:

```python
with ws.batch("Сквер у причала"):
    ws.add_stream("gf2/doctor/square", "gf2/miami")
    group = ws.add_simgroup("gf2/doctor/square")
    ws.add_object(group, sample, position=(120, 4, -35))
ws.undo()                       # отменяет всё сразу
```

Исключение внутри блока отменяет всё записанное в нём. Блоки вкладываются:
внутренний отменяется отдельно, а в истории остаётся один внешний. До конца
внешнего блока рабочее пространство занято (другая программа в него не
пишет), а `undo`, `redo`, `reload`, `apply`, `unapply`, `forget_history` в нём
отказывают. На диск журнал операций пишется один раз, в конце.

### 4.3 Объекты уровня

Объект называется `<ключ SimGroup>:<номер>` — так его отдаёт `objects`;
вместо номера годится GUID, вместо ключа — `<поток>#<номер ресурса>`. Номера
сдвигаются после удаления, GUID — нет.

```python
zone = "gf2/miami/local/bonita/high/hit34stream"
ws.zones("gf2/miami")                    # потоки с SimGroup; zone_presets() — наборы зон
rows = ws.objects(zone, filter="Destructible", near=(120, 4, -35), radius=20)
o = ws.object(rows[0]["object"])         # место, модель, атрибуты, связи
ws.set_object(o["object"], {"ZoneStreamEnable.CMD_SetName": "my_crate"})
ws.move_objects(o["object"], offset=(0, 0, 2), rotation=(0, 90, 0), on_ground=True)
copies = ws.duplicate_objects([o["object"]], offset=(1.5, 0, 0))
ws.references(copies)                    # кто называет объект во всей игре
ws.remove_objects(copies)                # вернёт оставшиеся ссылки
ws.add_object(o["object"].rsplit(":", 1)[0], o["object"], position=(1, 2, 3),
              clone_model=metamodel_key, collision="box")
ws.place_model("crate.glb", zone, (120, 4, -35), on_ground=True)
ws.ground(zone, (120, 50, -35))          # земля под точкой и чья она
ws.walk_route(zone, a, b)["outcome"]     # reached, stuck, fell, timed_out
```

Правка, от которой игра может упасть, отклоняется; `force=True` записывает её
всё равно. `ground` и `walk_route` считают по коллизии названных зон, а не
всей игры.

### 4.4 Новые потоки, SimGroup и ресурсы

`add_stream(name, parent, load=…)`, `remove_stream`, `new_streams`,
`add_simgroup(stream, copy_of=…)`, `clone_resources(keys, to=…, retarget=…)`,
`add_resource(stream, type, file)`, `import_model(key, file, new_name=…,
stream=…, placement={"scale": 0.01, "up": "z"}, new_states=True,
state_when=["damaged: health=1-50"], make_lods=["lod1=25"])` (состояния и
уровни, которых у модели нет, — `docs/model-import.md` §1.1.1),
`edit_states(key, edits)` (список состояний metamodel и их правка), `grid_cells`,
`add_grid_cell`, `remove_grid_cell`, `copy_zone`, `remove_resources`.
Добавленное читается и правится сразу, до `apply`. Что ещё называет ресурсы,
которые вы хотите удалить, говорит `game.index().users(keys)`. Клонируются и копируются (`clone_resources`,
`copy_zone`) ресурсы файлов игры: правки рабочего пространства, которые не
применены, в клоны не попадают.

Скелет другой программы (Mixamo, Unreal) `import_model` и `import_animation`
узнают сами; `skeleton={"map": …, "bones": {сустав: кость}, "pose": …}` даёт
другую карту, `rig` в ответе говорит, что получилось, `save_bone_map(rig, файл)`
пишет карту для следующих файлов (`docs/model-import.md` §2.2.1).
`animation_glb(…, data=ws.data(key))` — клипы банка, каким его держит рабочее
пространство.

### 4.5 Логика и скрипты

```python
g = dt.logic_graph(game, "stream:" + zone, all=True, workspace=ws)   # имена пинов
ws.logic_connect(f"{trigger}:send", f"{spawner}:spawn")
ws.logic_disconnect(f"{trigger}:send", f"{spawner}:spawn")           # force=True — см. ниже
ws.deploy_script(zone, graph)            # визуальный скрипт в уровень; scripts, remove_script
dt.logic_run(game, "stream:" + zone, events=["load", "wait:5"], workspace=ws)
```

Провод — общее имя сообщения, поэтому разрыв может снять и другие провода:
тогда ошибка перечисляет их, `force=True` соглашается.

### 4.6 Проверки

`ws.validate()` — проверки редактора; `ws.check_refs(streams)` — ссылки
потоков; `ws.release_check("My mod", relations=…)`,
`project.release_check()` и `dt.release_check(game, "mod.zip")` — можно ли
выпускать мод, с пробной установкой на временную копию игры (`trial=False` —
без неё).

### 4.7 Параметры игры и заведения

```python
ws.game_params("pistol")                           # список с текущими значениями
ws.set_game_params({"weapons.pistol.damage": 40})
ws.set_game_params({"weapons.pistol.damage": 1.5}, multiply=True)
ws.balance("weapons")                              # таблица баланса (docs/balance.md)
ws.set_balance("weapons", ["damage"], ["pistol_*"], multiply=1.5)
ws.set_balance("venues", ["income"], revert=True)
data = ws.balance_csv("weapons", lang="ru")        # байты CSV; import_balance(data) — обратно
ws.venues("gf2/queens")                            # add_venue, set_venue, remove_venue
ws.set_venue_economy(115, {"income": 700, "guards": 3})
```

### 4.8 Миссии, персонажи, диалоги

```python
mission = dt.mission_example()                     # словарь MissionSpec
ws.create_mission(mission, dry_run=True)["findings"]
ws.create_mission(mission); ws.check_mission(mission["id"])["playable"]

ws.characters("NPC_LWD"); ws.appearance("NPC_LWD_0001")
ws.create_character({"id": "sal", "base": "NPC_LWD_0001", "name": {"text": "Sal"},
                     "role": {"kind": "standing"},
                     "place": {"stream": zone, "position": [120, 4, -35]}})

car = {"id": "my_van", "base": "sedan50_01", "traffic": ["gf2/cuba"]}   # CarSpec
ws.create_car("van.glb", car); ws.check_car("my_van")["ok"]             # образцы — ws.cars()

ws.create_dialogue(script)                         # DialogueScript
ws.edit_dialogue("doctor_guard", [{"do": "option", "choice": 1, "text": "Кто здесь?", "to": 0}])
# Кто говорит (voices) и у каких реплик кому-то не хватает записи (unrecorded):
read = ws.read_dialogue("08ba5969")
# Запись своей реплики (узел 70): всем одна, одному своя
ws.edit_dialogue("08ba5969", [{"do": "record", "node": 70, "audio": "all.wav",
                               "recordings": {"NPC_CRW_0006": "sal.wav"}}])
ws.play_dialogue("doctor_guard", ["left"])         # без игры, по дереву
ws.start_dialogue("doctor_guard", {"group": key, "object": 0})
```

Поля описаны в `doctor_toolkit.params` и в руководстве (`docs/guide/`, §13 —
диалоги, §15 — миссии и персонажи). Проверка миссии и прогон диалога не
заменяют пробы в игре.

### 4.9 Ресурсы: материалы, текстуры, коллизии, одежда, строки, речь

`document(key)` и `edit_document(key, [("blocks/0/size", 0.5)])` — материал,
коллизия, эффект, укрытия документом (1.7, `docs/project.md` §4.2),
`set_material(key, {"g_TintColor0": [1, 0, 0, 1]})` (все копии материала),
`retexture(key, image)` (все копии текстуры), `import_texture(…, purpose=…)`,
`build_collision(key, "simple")`, `parts_database`, `add_outfit_part`,
`allow_outfit`, `add_string(name, text, {"fr": …})`, `add_voice_line`,
`set_subtitles`, `retime_subtitle`.

### 4.10 Мод: связи и исполняемый код

```python
ws.build_mod("my.zip", "My mod",
             relations={"depends": {"base_mod": "^1.2"}, "load_after": ["textures"]},
             native={"modules": ["my_mod.asi"], "required": True})
```

К зависимостям добавляются моды, на данных которых сделаны правки
(`suggested` в ответе). Мод с кодом менеджер ставит только после согласия
игрока; согласия из Python дать нельзя. `Project`: `base`, `record_base()`,
`check_base()`, `bring_base()` — моды, на которых сделан проект.

## 5. Тесты

`crates/doctor-toolkit-py/tests/`:

| Файл | Что проверяет |
|---|---|
| `test_sample_game.py` | хэши, ключи, потоки, ресурсы, текстура (пиксели), таблица строк, SimGroup, ошибки, индекс и поиск, вызовы из нескольких потоков — на синтетической игре |
| `test_workspace_mods.py` | запись в рабочее пространство без изменения игры, diff, undo/redo, apply/unapply, отказ при чужом изменении и `force`, импорт PNG, моды (сборка, установка, конфликты, взаимное исключение с рабочим пространством), `unpack`/`pack`, целостность, `refresh` |
| `test_project.py` | проект на синтетической игре: создание, состояние, сборка только изменённого, мод, ошибка файла с путём, GUID новых объектов; пустой проект со своим рабочим пространством и `sources()` |
| `test_level.py`, `test_zones.py`, `test_logic_edit.py`, `test_checks.py`, `test_world.py`, `test_story.py`, `test_assets.py` | §4.2–4.10 на миниатюрных уровнях `testing.build_level_game`; с `EARS_GF2_DIR` — ещё чтение настоящей игры с рабочим пространством во временном каталоге |
| `test_types.py` | заглушки `.pyi` против модуля (имена, параметры, умолчания), `params.py` против схем, `mypy`, если он есть |
| `test_examples.py` | скрипты `examples/python/` |
| `test_corpus.py` | только с `EARS_GF2_DIR`: все типы на файлах игры (текстуры, строки, логика, модель в glb с ассетами, риг, шрифт, звук, Lua, архивы `.viv`, индекс 212 544 ресурса) и запись на копиях четырёх файлов во временном каталоге; после теста проверяется, что файлы игры не изменились |

Синтетическая игра — `doctor_toolkit.testing.build_sample_game(dir)`: её
пишет Rust-код библиотеки (`StreamWriter`, `Tg4Header`, `StringTable`, `Toc`),
без данных игры. Кэш индекса в тестах уходит во временный каталог
(`DOCTOR_TOOLKIT_CACHE_DIR`).

## 6. Примеры

`examples/python/`:

| Скрипт | Что делает |
|---|---|
| `export_textures.py GAME STREAM OUT [--dds]` | все текстуры потока в PNG (по слою на файл у кубических карт) или DDS |
| `simgroup_positions.py GAME CLASS [--stream S] [--csv]` | объекты SimGroup класса (`Entity` или хэш) с позициями и моделью |
| `replace_strings.py GAME OLD NEW [--stream S] [--apply] [--dry-run]` | замена текста во всех таблицах строк через рабочее пространство |
| `row_of_objects.py GAME ZONE [--filter F] [--count N] [--mod ZIP]` | список объектов зоны; ряд копий на земле одной операцией, проверка, мод |
| `new_zone.py GAME LEVEL NAME MODEL --sample ZONE --at X Y Z` | новый поток со своей моделью, объектом и ячейкой мировой сетки |
| `new_mission.py [--example] GAME JSON [--mod ZIP]` | миссия по описанию, прогон без игры, мод |

## 7. Открытые вопросы

- Нет: связи с запущенной игрой (`doctor-toolkit live`), запуска игры, правки
  роликов на движке (`cutscene`) и видео, интерфейса Flash (`apx-import`),
  таблиц речи и микшера, наборов модов и согласия на код. Для них — CLI.
- `apply` одного мода и рабочего пространства не вложить в `batch`: это запись в
  игру, а не правка.
- Прогресс долгих операций в Python не передаётся (нет обратного вызова).

## Персонажи и анимации (этап 17)

```python
import doctor_toolkit as dt
game = dt.Game(GAME)
DB = "gf2/globalfolder/characters/allcharacters"
glb = dt.character_glb(game, DB, "wrk_male", "wrk_0014_cook",
                       choices=["wrk_0014=b_teal_blue"], lod=0)     # персонаж из partsdb
clips = dt.animation_bank(game.stream("gf2/globals_global")[2657].read())["clips"]
graph = dt.animation_graph(game.stream("gf2/globals_global")[2657].read())
idle = next(e for e in graph["entries"] if e["name"] == "idle")  # дерево узлов входа
# ws.set_animation_graph(key, {"entries": graph["entries"]})     # правка графа, одна операция
anim = dt.animation_glb(game, "gf2/globals_global", 2657, clips=["idle"],
                        database="player", set="_all")              # клип на персонаже
fbx = dt.character_glb(game, DB, "wrk_male", "wrk_0014_cook", format="fbx")  # или usdz, usda…
```

`choices` — как `--choose` у `doctor-toolkit partsdb character`:
`"слот=вариант"`, `"пресет=элемент"`, `"tag=тег"`. Обе функции строят
индекс ресурсов игры (несколько секунд). Подробности —
`docs/formats/characters.md`.
