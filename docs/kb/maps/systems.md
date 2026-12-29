---
type: map
status: known
confidence: data
editions: ["1.0.789.0"]
stages: [72]
sources: []
tags: [map, systems]
updated: 2026-11-16
---
# Карта: системы игры

Системы The Godfather II: что о каждой известно по данным, коду и опытам. Полный список: [системы игры](../systems/index.md). Назад: [карта базы](../index.md).

## Сюжет и мир

- [Сюжет и миссии](../systems/story.md) — потоки заданий, чекпоинты, переменные сюжета; сообщение [`cp_325_start_now`](../messages/cp-325-start-now.md); вопрос: [падение `0x6E756F7B`](../questions/crash-6e756f7b.md).
- [Мир: города, зоны, время суток](../systems/world.md) — уровни, объекты, мод «Новый Нью-Йорк» как пример новой суши.
- [Сохранения](../systems/saves.md) — файл из 25 блоков объектов: контейнер разобран, блоки главных систем — тоже; просмотр `doctor-toolkit save`.
- [Ролики](../systems/cutscenes.md) и [диалоги F2F и речь](../systems/dialogues.md).

## Семья и деньги

- [Команда игрока](../systems/crew.md) — люди чести, найм, повышение, лицензии; опыт: [новый человек чести](../experiments/new-crew-member.md); вопросы: [портрет нового человека](../questions/crew-portrait-of-new-member.md), [капо `crosato_0051`](../questions/capo-crosato-0051-missing.md).
- [Экономика](../systems/economy.md) — вопросы: [доходы и цены](../questions/economy-income-and-prices.md), [деньги с убитых](../questions/npc-money-drop.md), [`Reduced Law Costs`](../questions/reduced-law-costs.md).
- [Семьи и война семей](../systems/families.md) — вопросы: [таймеры ходов](../questions/family-turn-timers.md), [сила семьи](../questions/family-strength.md).
- [Навыки и улучшения](../systems/upgrades.md) — вопрос: [остальные навыки](../questions/upgrade-remaining-skills.md).
- [Оружие](../systems/weapons.md) и [параметры игры](../systems/parameters.md) — список мастера «Изменить параметры игры».

## Город

- [Полиция и закон](../systems/police.md) — [адреса](../exe/police.md), вопрос: [параметры полиции](../questions/police-parameters.md).
- [ИИ: бой, укрытия, навигация](../systems/ai.md) — вопросы: [параметры ИИ](../questions/ai-constants.md), [укрытия](../questions/covernodetable-meaning.md), [поиск пути](../questions/pathfinding-on-navigation-graph.md).
- [Транспорт и трафик](../systems/vehicles.md) — вопросы: [физика машин](../questions/vehicle-physics-packets.md), [граф для новой суши](../questions/vehicle-graph-for-new-land.md), [новая машина](../questions/new-vehicle.md).
- [Персонажи](../systems/characters.md) — сборка из частей, внешность.
- [Взаимодействия](../systems/interactions.md) — захват, запугивание, казни, разговоры; [адреса](../exe/interactions.md), вопросы: [предел давления](../questions/pressure-hold-limit.md), [биты способа убийства](../questions/kill-method-bits.md), [непрочитанные атрибуты](../questions/interaction-attributes-unread.md).

## Чего здесь пока нет

Отдельных заметок об интерфейсе «Взгляда дона» и мультиплеере нет: в документах о них только разрозненные упоминания. Они запланированы этапами исследований — см. [карту исследований](research.md).
