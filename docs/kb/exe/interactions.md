---
type: exe
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [91]
sources: ["docs/analysis/interactions.md", "docs/analysis/game-bench.md §138", "docs/analysis/game-bench.md §108", "docs/analysis/game-bench.md §122", "docs/analysis/game-bench.md §143", "data/gf2/class_behavior.toml", "research/exe_dis.py"]
tags: [exe, grab, pressure, execution, f2f]
updated: 2026-12-30
---
# Захват, запугивание, казни, разговоры: адреса

Адреса — виртуальные, издание PC 1.0.789.0. Прочитаны декомпилятором Ghidra и `research/exe_dis.py`; что проверено в игре — в [опыте](../experiments/interactions-on-bench.md).

| Адрес | Что это | Источник |
|---|---|---|
| `0x006CBB00` | читатель 60 атрибутов F2FCameraGlobals, таблица переходов `0x006CC124` | interactions.md §5 |
| `0x006CC3F0` | выбор плана по ракурсу и крупности, сообщение F2FCamVFX | interactions.md §5 |
| `0x006CCAA0` | высота опорной точки персонажа для расчёта плана | interactions.md §5 |
| `0x006CDB20` | угол и смещение камеры разговора, коррекция при препятствиях | interactions.md §5 |
| `0x006CE840` | обновление камеры разговора и угол обзора | interactions.md §5 |
| `0x00735F80` | приоритет объекта NPC 1, отбор при нехватке места в `0x008EF8A0` | interactions.md §6 |
| `0x0078FF60` | атрибуты NPC 9, 17, 18 в SimNpc, вызов из `0x00791B50` | interactions.md §6 |
| `0x00790D30` | смена номера заведения в SimNpc и у NPC | interactions.md §6 |
| `0x00781415` | сообщение NPC 27 при сдаче | interactions.md §6 |
| `0x0076BA17` | сообщение NPC 28 в fightIdle | interactions.md §6 |
| `0x0074A400` | проверка расстояния до точки поиска, NPC 56 | interactions.md §6 |
| `0x0074AFD9` | шаг случайного поиска, NPC 57, порог NPC 58 в `0x0074B000` | interactions.md §6 |
| `0x007B5720` | автомат захвата игроком; условия — `0x007B3F30`, действия — `0x007B1A50` | interactions.md §2 |
| `0x007AE690` | автомат удавки | interactions.md §2 |
| `0x007C4A30` | автомат ударов о стену и прилавок; действия — `0x007C5270` | interactions.md §2 |
| `0x007C1460` | автомат броска и удержания над краем; действия — `0x007C16F0` | interactions.md §2 |
| `0x007B9AC0` | можно ли схватить; ещё `0x007B9A80`, `0x007B5430` | interactions.md §2 |
| `0x00734550` | сколько держится схваченный; время удушения — `0x00734720` | interactions.md §2 |
| `0x00733040` | слишком много ударов за захват (`CombatBehavior` 44 и 45) | interactions.md §2 |
| `0x0112AFB8` | данные: номер компонента `PressureComponent` | interactions.md §3 |
| `0x0078B4B0` | прибавить давление; за кадр удержания — `0x0078A5B0` | interactions.md §3 |
| `0x0078AF40` | давление в полосе; почти — `0x0078AFB0`, ниже — `0x0078B010`, выше — `0x0078B060` | interactions.md §3 |
| `0x0078ABB0` | полоса при появлении; сужение по биту 25 заведения | interactions.md §3 |
| `0x0078B270` | приём такого-то вида: открыть слабое место | interactions.md §3 |
| `0x0078BB50` | давление от урона; пуля по частям тела — `0x0078AD10` | interactions.md §3 |
| `0x0078B820` | сообщения `PressureComponent` | interactions.md §3 |
| `0x0078AD10` | давление от пули по части тела: `F2FPressureSettings` 35–39 | game-bench.md §138 |
| `0x00742180` | здоровье человека упало: событие вида 0 (до нуля) или 1 (до половины) для свидетелей | game-bench.md §138 |
| `0x008B9A60` | сбитый предмет ударил человека: `Destructible` 13, бит 5 флагов урона | game-bench.md §138 |
| `0x0070F950` | `ChangePressure`: новые границы и давление | interactions.md §3 |
| `0x007AB710` | цель захвата по `Player +0xFFC` | interactions.md §3 |
| `0x007BA2A0` | цель рукопашного боя по `Player +0x1C78`, сброс в `0x007BA0D0` | interactions.md §3 |
| `0x006901B0` | установка бита по номеру в массиве от Player +0x249C | interactions.md §3 |
| `0x006901E0` | сброс бита по номеру в массиве от Player +0x249C | interactions.md §3 |
| `0x007E59A0` | обновление ссылки Player +0x2528, запись в `0x007E5BA9` | interactions.md §3 |
| `0x007E6D60` | действия 0x36 и 0x37 управляют битом 23, в 0x37 очистка ссылки на цель | interactions.md §3 |
| `0x0078A880` | границы полосы согласия для расчёта косвенной прибавки | interactions.md §3 |
| `0x007D5960` | уменьшение пауз приёмов | interactions.md §3 |
| `0x007D5D10` | предел приёма подряд; вызывает `0x007D5E70` | interactions.md §3 |
| `0x006AE9F0` | давление от разбитого предмета | interactions.md §3 |
| `0x00753992` | прибавка давления при входе в StumbleSM из F2FPressureSettings 8 | interactions.md §3 |
| `0x007B2ED3` | давление при удушении из F2FPressureSettings 7 | interactions.md §3 |
| `0x00737EA0` | реакция NPC на игрока, проверка предмета перед расчётом давления в `0x0073812E` | interactions.md §3 |
| `0x00800C10` | проверка вида предмета в руках по Item 3 на 0 или 1 | interactions.md §3 |
| `0x00734A40` | давление от оружия, выбор по ссылкам на цель в +0x1C78 и +0x2528 | interactions.md §3 |
| `0x00706D8B` | запись класса оружия из Item 6 в +0x1A9 | interactions.md §3 |
| `0x00800BB0` | класс предмета в руках для расчёта давления, метод игрока +0x270 | interactions.md §3 |
| `0x00737540` | выплата за согласие; множитель — `0x007352B0` | interactions.md §3 |
| `0x00734470` | можно ли казнить; здоровье и колени — `0x007341F0`, добивание вдвоём — `0x00734340` | interactions.md §4 |
| `0x00E52E30` | данные: таблица казней, чётные — стоящего, нечётные — на коленях | interactions.md §4 |
| `0x0072C050` | поставить бит способа убийства в `+0x2188`; проверить — `0x0072C080` | interactions.md §4 |
| `0x00733080` | отметки смерти NPC, `this` равен NPC + 0x394. Бит 61 по `0x00733093` | interactions.md §4.1 |
| `0x00733223` | установка бита по текущему оружию игрока при уроне вида 2, таблица `0x007334C8` | interactions.md §4.2 |
| `0x007B230E` | выбор варианта казни в +0x1E08 жертвы по Item 2, 3, 7 и позе | interactions.md §4.2 |
| `0x007B270B` | перевод варианта казни в биты способа убийства | interactions.md §4.2 |
| `0x00733A88` | поставить бит 1 при разоружении | interactions.md §4.1 |
| `0x007C522A` | поставить бит 62 при смерти на гриле | interactions.md §4.1 |
| `0x007309D0` | очки за вид убийства; ещё `0x00731050`, `0x007316D0` | interactions.md §4 |
| `0x00737790` | подсказка у клавиши действия по виду разговора | interactions.md §5 |
| `0x0072D500` | число `NPC` 3 → маска `+0x1F98` | interactions.md §5 |
| `0x00735980` | читатель пакета `NPC`; вторая часть — `0x0072C3D0` | interactions.md §5 |
| `0x007CBCD0` | можно ли заговорить; начать — `0x007CE480` | interactions.md §5 |
| `0x00736BD0` | урон персонажу: сообщения `NPC` 45–47 | interactions.md §1 |
| `0x007320D0` | увидел драку или оружие: сообщения `NPC` 49 и 50 | interactions.md §1 |
| `0x008FF140` | случайная подсказка о человеке чести; выбор — `0x008C73A0`, открыть — `0x008FE990` | interactions.md §5 |
| `0x00731FE0` | номер заведения человеку (`+0x2134`) от запросчика | interactions.md §6 |

Поля персонажа: `+0x1F50` давление (компонент), `+0x1F54` флаги `NPC` 9, `+0x1F98` вид разговора, `+0x1FC0…+0x1FE0` сообщения разговора, `+0x20D0…+0x20F8` сообщения о событиях, `+0x2134` номер заведения, `+0x2188` биты способа убийства.

Поля `PressureComponent`: `+0x3C` флаги (бит 0 — слабое место найдено), `+0x40` давление, `+0x44` из него от игрока, `+0x4C` уровень покоя, `+0x50` полоска на экране, `+0x54` и `+0x58` границы.

## Что неизвестно

[Предел приёма подряд](../questions/pressure-hold-limit.md), [непрочитанные атрибуты](../questions/interaction-attributes-unread.md).

## Подробнее

- [Биты способа убийства](../questions/kill-method-bits.md)
- [Взаимодействия](../../analysis/interactions.md)
- [Семьи и война](family-war.md), [товары и деньги](items-and-money.md), [диалоги](dialogues.md)
