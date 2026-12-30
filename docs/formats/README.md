# Спецификация форматов движка EARS

Самодостаточный справочник форматов файлов движка EARS (EA Redwood Shores / Visceral):
The Godfather 1/2, Dead Space 1/2/3, Dante's Inferno, The Simpsons Game.

| Документ | Тема |
|---|---|
| `stream.md` | Stream (.str): заголовок, секции, чанки, RwStream/UStream, PlatformID |
| `toc.md` | StreamTOC: magic, Version8/10, allocation-таблицы |
| `geometry.md` | Меши MGAE V42 и вершинные дескрипторы; запись мешей (§7) |
| `simgroup.md` | SimGroup (magic `SimG`): объекты уровня, пакеты атрибутов, трансформы |
| `metamodel.md` | MetaModel (magic `MMdl`): части, состояния, свойства |
| `logic-types.md` | variabledictionary, partsdb, `covernodetable` (`0xDF14DA75`) |
| `vfx.md` | Эффекты `vfx`: заголовок, блоки (частицы, свет, блики, звуки, кривые), какие поля названы и почему |
| `treemodel.md` | Модели деревьев `treemodel` (`0xCDB9D42B`): части, полосы ствола, листья к камере, как игра их рисует |
| `bricknmortarres.md` | Заведения города `bricknmortarres`: раскладка записи, как игра находит заведение `Building`, новое заведение |
| `trb.md` | Таблица стратегической игры `trb`: доходы и охрана заведений, криминальные кольца, цена охраны |
| `score.md` | Документ счёта `score`: цены навыков, лицензий и взяток, события и действия |
| `wgi.md` | Мировая сетка `wgi`: таблица потоков, ячейки зон, пул; как игра выбирает зоны для загрузки; `ZoneStreamEnable`; новая ячейка |
| `navigation-graph.md` | Навигационный граф `graph`: заголовок, узлы, рёбра, соседние графы, свойства, R-дерево, таблица путей, видимость, флаги |
| `lua.md` | Скрипты `lua`: формат чанка Lua 5.0 с числами float, компилятор, декомпилятор, правка |
| `mission-logic.md` | Где живёт логика миссий: SimGroup и сообщения, Lua-API движка, `tob`, `get`, `score` |
| `resource-types.md` | TG4/TXD/DFF/LH2/APX/Material/Entity, обзор остальных типов, шрифты `ffn`, скрипты `lua` |
| `rig.md` | Риги `rcb` (скелеты), связь меша со скелетом, Havok `hkx` |
| `characters.md` | Сборка персонажей из `partsdb`, шейдеры и материалы одежды, `mobface`, анимации (`bnk`) |
| `anim-graph.md` | Граф анимации банков `bnk`: входы, типы узлов и их параметры, слоты, управляющие переменные игры, события клипов |
| `audio.md` | Звук: SNR/SNS, EA-XAS v1, банки `sbk`, архивы `.viv` (BIGF), импорт звука |
| `dialogues.md` | Диалоги F2F: деревья `dlg`, события речи `chv`, банки `smb`, субтитры в файлах речи `.snu`, редактор |
| `video.md` | Ролики `movies/*.vp6`: контейнер EA, VP6, звук EA-XA, проигрыватель игры, замена |
| `cutscenes.md` | Ролики на движке: `trinity_seq_master`, команды секвенсора, кривые камеры, актёры, клипы, субтитры `TOB1` в звуке |
| `save.md` | Файл сохранения The Godfather II (PC): заголовки, контейнер с CRC-32, 25 блоков объектов, переменные сюжета, деньги, семьи, здания, оружие |
| `compression-and-hash.md` | RefPack (полный алгоритм) + LZX + SDBM |
| `delta.md` | Дельта ресурса (формат тулкита, не игры): операции над `simgroup`, `lh2`, `partsdb`, `wgi` по устойчивым адресам, правило побайтной точности, наложение на изменённую базу |

## Статус проверки

Разделы, сверенные с файлами The Godfather II (PC), помечены в тексте
**«Проверено на GF2 PC»**. Остальное получено без образцов данных и требует
проверки. Протокол сверки: `docs/analysis/gf2-pc-verification.md`.

| Раздел | Статус |
|---|---|
| UStream (`stream.md` §6) | Проверено на GF2 PC, переписан |
| StreamTOC v10 (`toc.md` §3) | Проверено на GF2 PC, переписан |
| RefPack (`compression-and-hash.md` §1) | Проверено на GF2 PC, исправлены диапазоны |
| SDBM для тегов типов | Проверено на GF2 PC |
| RwStream, TOC v8, LZX | Не проверено, образцов нет |
| TG4 (`resource-types.md` §1) | Проверено на GF2 PC, переписан |
| LH2 (`resource-types.md` §4) | Проверено на GF2 PC, переписан |
| APX (`resource-types.md` §5) | Проверено на GF2 PC, переписан |
| Геометрия и материалы (`geometry.md`) | Проверено на GF2 PC, переписан |
| Риги `rcb`, Havok `hkx` (`rig.md`) | Проверено на GF2 PC |
| Звук: `sbk`, SNR/SNS, `.viv` (`audio.md`) | Проверено на GF2 PC; импорт звука проверен в игре; `bnk` — не звук, а анимации (`characters.md` §6, все 6 115 клипов) |
| Видео `.vp6` (`video.md`) | Проверено на GF2 PC: 59 файлов, побайтная пересборка, декодер совпадает с ffmpeg; замена видна в игре |
| Шрифты `ffn` (`resource-types.md` §11), скрипты `lua` (`lua.md`) | Проверено на GF2 PC; 30 скриптов декомпилируются и компилируются обратно |
| SimGroup (`simgroup.md`) | Проверено на GF2 PC, переписан; побайтный round-trip |
| MetaModel (`metamodel.md`) | Проверено на GF2 PC (чтение) |
| variabledictionary (`logic-types.md` §1) | Проверено на GF2 PC; побайтный round-trip |
| partsdb (`logic-types.md` §2) | Проверено на GF2 PC; побайтный round-trip |
| graph (`navigation-graph.md`) | Проверено на GF2 PC: все 2 178 графов побайтно, правка и пересборка; в игре — этап 45 |
| Анимации `bnk`, `mobface`, шейдеры (`characters.md`) | Проверено на GF2 PC: клипы схем 1 и 4 декодируются все; схема 3 нет |
| Граф анимации (`anim-graph.md`) | Проверено на GF2 PC: 2 751 банк, 16 336 узлов — разбор и запись байт в байт |
| Укрытия `covernodetable` (`logic-types.md` §4) | Проверено на GF2 PC: 682 таблицы, побайтный round-trip, поля — по коду игры |
| Эффекты `vfx` (`vfx.md`) | Проверено на GF2 PC: 1 468 эффектов, побайтный round-trip; смысл — у части полей |
| `treemodel` (`treemodel.md`) | Проверено на GF2 PC: все 432 модели, побайтный round-trip, материалы и шейдеры частей |
| Entity (`resource-types.md` §7) | Неверно, см. `metamodel.md` |

## Ключевые магические числа и константы

| Значение | Смысл |
|---|---|
| `0x9CBA7B28` | StreamTOC magic (проверено на GF2; ранее ошибочно `0x9CBAB728`) |
| `0x53696D47` | SimGroup magic (`SimG`) |
| `0x4D4D646C` | MetaModel/Entity magic (`MMdl`) |
| `0x61707866` / `0x75697866` | APX magic (`apxf` / `uixf`) |
| `0x53484F43` | UStream-блок «секция» (`SHOC`) |
| `0x53484452` | UStream-блок заголовка секции (`SHDR`) |
| `0x53444154` | UStream-блок сырых данных (`SDAT`) |
| `0x5270616B` | UStream-блок RefPack (`Rpak`) |
| `0x4C5A5844` | UStream-блок LZX (`LZXD`) |
| `0xB9F0B9EC` | флаг RefPack-сжатой секции Stream |
| `0x1802FFFF` | версия чанка RenderWare (`RwChunkHeaderInfo`) |
| `0x46494C4C` | чанк `FILL` (padding) |
| `rwID_TEXDICTIONARY` | тип ресурса TXD (18 символов) |
| `tg4h` / `tg4d` / `LH2` | типы ресурсов TG4/локализации |
| `0x57E0E057 0x10C0C010` | Havok packfile (`hkx`) |
| `TNOF` | шрифт `ffn` |
| `sbnk` / `sdat` | банк звуков `sbk` |
| `BIGF` | архив `.viv` |

## Порядок чтения/записи (общая модель)

1. Stream-файл: заголовок (count/platform) → «hardcoded data» → таблица секций.
2. Каждая секция: id/флаг сжатия/размеры; при RefPack-флаге — распаковать.
3. Распакованная секция — последовательность RenderWare-чанков (type/size/version),
   диспетчеризуемых по `ChunkType` в `RwChunkHandler`.
4. Ресурсы: TG4 (текстуры), TXD (словарь текстур), DFF (модель), mesh и meshvolatile
   (геометрия GF2 PC), SimGroup (объекты), LH2 (локализация), APX (SWF), Material,
   Entity (MetaModel).

## Статус полноты

Подтверждённые поля/алгоритмы описаны таблицами смещений и псевдокодом. Закрыты
ранее неизвестные участки: UStream-layout, полный граф SimGroup, layout
геометрии GF2 PC (MGAE V42), обёртка APX/SWF, потребитель LZX, формат Entity/MetaModel.

Осталось невыводимым без образцов данных:
- геометрия версий 33 и 50. Для версии 42 см. [поля экземпляра](geometry.md) §4.3 и оставшиеся вопросы в §8.
- точная семантика безымянных полей заголовков в SimGroup.
- внутренности SWF — публичный формат Adobe (в APX хранится как сырой блок `apti`);
- байтовый порядок `guid128`/`matrix` в бинарных атрибутах SimGroup — определяется
  классами `MetaTypeDetail_*`, требует образца.
