---
type: system
status: partial
confidence: bench
editions: ["1.0.789.0"]
stages: [91]
sources: ["docs/analysis/interactions.md", "docs/analysis/game-bench.md §108", "docs/analysis/game-bench.md §122", "docs/analysis/game-bench.md §143", "data/gf2/class_behavior.toml"]
tags: [grab, pressure, execution, f2f, npc]
updated: 2026-12-30
---
# Взаимодействия: захват, запугивание, казни, разговоры

Всё, что игрок делает с человеком вблизи: хватает, пугает, казнит, говорит. Настраивается данными.

## Что известно

- **Чего ждать от человека** — число `NPC` 3, список [talk_kind](../enums/talk_kind.md): от него подсказка у клавиши E и можно ли его запугать.
- **Запугивание** — шкала 0–100 и полоса у [PressureComponent](../classes/PressureComponent.md): ниже и выше полосы отказ. Сила приёмов, слабое место и выплата — в [F2FPressureSettings](../classes/F2FPressureSettings.md).
- **Захват** — время до побега и длительность удушения у `CombatBehavior`. При непрерывном захвате торговца без цели рукопашного боя рост давления остановился на 100 с.
- **Оружие** — [Item](../classes/Item.md) 6 задаёт класс для расчёта давления. У прямой цели пистолет и магнум используют поле 29, автомат, винтовка и дробовик используют поле 30. В §143 после отпускания кнопки прицеливания ссылка на торговца восстановилась и давление продолжило расти.
- **Казнь** стоящего солдата зависит от порога `CombatBehavior` 61. При пороге 1 на стенде прошли казни пистолетом и кулаками с полным здоровьем жертвы. Это обычное убийство со своими битами способа, список [kill_method](../enums/kill_method.md).
- **Из мода**: сломить — [ChangePressure](../classes/ChangePressure.md), сменить роль — [ChangeNPCSettings](../classes/ChangeNPCSettings.md) 26, подсказка о человеке чести — `iMsgRevealRandomIntel`.

## Что неизвестно

- [Когда приём перестаёт давить](../questions/pressure-hold-limit.md)
- [Непрочитанные атрибуты](../questions/interaction-attributes-unread.md)

## Подробнее

- [Как игра отмечает способ убийства](../questions/kill-method-bits.md)
- [Взаимодействия](../../analysis/interactions.md) — таблица «хочу — что менять»
- [Опыт на стенде](../experiments/interactions-on-bench.md), [адреса](../exe/interactions.md)
- [Семьи](families.md), [ИИ и бой](ai.md), [диалоги](dialogues.md)
