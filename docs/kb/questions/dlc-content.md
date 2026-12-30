---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [82]
sources: ["docs/analysis/dlc.md", "docs/analysis/launch-flags.md", "docs/analysis/crew.md §10", "data/gf2/class_behavior.toml"]
tags: [question, dlc, multiplayer, crew, weapons]
updated: 2026-12-30
---
# Какие дополнения планировали и что из них лежит в файлах PC

**Ответ.** Платных наборов было четыре, для Xbox 360 и PS3: карты Cuba и Junkyard, пять стволов уровня 4, рекрут Jimmy Lira и всё вместе. Tommy Cipolla — подарок за предзаказ. В файлах PC лежат карта Cuba, стволы и оба рекрута; от Junkyard есть только тексты.

## Что выяснено

- Карта `mp_cuba` полная, но в списке меню её нет: запись лежит в `mp_cuba/globalfolder/mp_cuba_toc.str` ([разбор](../../analysis/dlc.md) §2). `mp_rooftops` и `mp_niceweather` — обычные карты меню.
- Стволы уровня 4 полные. Сообщение `dlc_lvl4_weapons_unlock` в данных никто не шлёт, `dlc_lvl4_weapons_give` никто не исполняет (§3).
- Флаг [UnlockCheck](../classes/UnlockCheck.md) — принятый код предзаказа. Для Jimmy Lira код PC всегда отвечает «закрыто» (§4, §5).
- Поиск скачанных наборов на PC — пустая функция `0x0056A1C0`. Прочитано в коде, запуском не проверено.
- Карта Cuba открывается в игре флагом `-stream mp_cuba mp_cuba`: улица, здания и игрок на месте, падений нет. Ходьба не подтверждена (§6).

## Следующий шаг

1. Добавить запись Cuba в список `gf2/frontend` на копии игры и посмотреть, видна ли карта в меню сетевой игры.
2. Выдать ствол уровня 4 своим [GiveItemRelay](../classes/GiveItemRelay.md) и проверить модель, имя и значок.
3. Поставить `NPC_CRW_0074` своей точкой появления и нанять.

## Связанное

- [Дополнения](../../analysis/dlc.md), [команда игрока](../systems/crew.md), [класс `MultiplayerMapInfo`](../classes/MultiplayerMapInfo.md)
