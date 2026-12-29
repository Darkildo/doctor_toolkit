---
type: research
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [96]
sources: ["план исследований: решение владельца от 2026-11-16", "docs/analysis/game-bench.md §105"]
tags: [research, characters, physics]
updated: 2026-12-29
---
# Этап 96: Персонажи, модели, физика

- Состояние: сделана часть по поручению владельца (2026-12-29); остальное — по спросу модов.
- Целевое издание: только PC 1.0.789.0.

## Что нужно выяснить и сделать

`mobface` и теги, теги скрытия NPC, новая часть на игроке; полная запись `metamodel` (состояния, переходы, операторы 4–6); `materialswaplistresource`; динамические тела, разрушаемость, `EAMaterial`; капсула игрока, коллизия воды; новые деревья.

## Закрытые вопросы

- [Значение 1 в середине `ComponentList` metamodel](../questions/metamodel-componentlist-one.md)
- [Как движок выбирает начальное состояние metamodel и применяет переходы](../questions/metamodel-initial-state-and-transitions.md)
- [Полная запись metamodel (`encode`)](../questions/metamodel-full-encode.md)
- [Капсула игрока из кода игры (прокси Havok) и её параметры](../questions/player-capsule.md)
- [Смещённые коллизии реквизита заведений и террейна](../questions/shifted-prop-collisions.md)
- [Точный центр UBYTE4N у нормалей и касательных](../questions/ubyte4n-centre.md)
- [Как игра выбирает размер ячеек сетки треугольников и использует ли сетку](../questions/triangle-grid-cell-size.md)
- [Предел палитры костей меша](../questions/bone-palette-limit.md)
- [Динамические тела: масса, инерция, разрушаемые предметы](../questions/dynamic-bodies.md)
- [Слова `EAMaterial` и поля тела 0x34–0x4C в `hkx`](../questions/eamaterial-words.md)
- [Пункты меню `mobface` и связь «пункт → теги и параметры»](../questions/mobface-menu-items.md)
- [Кто ставит теги скрытия частей у NPC](../questions/npc-hide-tags.md)

Стенд — [внешность, капсула и фильтр столкновений](../experiments/characters-and-collision-on-bench.md); адреса — [сборка персонажа](../exe/character-build.md), [фильтр столкновений](../exe/collision-filter.md).

## Открытые вопросы этапа

- [Входы хэшей 0x20 и 0x2C заголовка metamodel](../questions/metamodel-header-hashes.md)
- [Какие зоны земли держит игра; коллизия воды, машин, людей](../questions/ground-zones-and-water-collision.md)
- [Бит `0x1` флагов записи, морф-каналы `0x3A` и биты одежды материала](../questions/mesh-flag-bit-morph-cloth.md)
- [`treemodel`: последнее поле вершин листьев и сборка новых деревьев](../questions/treemodel-open.md)
- [Формат ресурса `materialswaplistresource` не разобран](../questions/resource-format-materialswaplistresource.md)

## Правила этапа

Этап обязан обновить базу знаний: вопросы получают новый статус, появляются новые заметки, у каждого утверждения есть источник. См. [как обновлять базу](../README.md) и [карту исследований](../maps/research.md).
